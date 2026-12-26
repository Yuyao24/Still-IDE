//! SSH support built on the system OpenSSH client, so ~/.ssh/config, keys,
//! agents, jump hosts and known_hosts all behave exactly as in a terminal.
//!
//! Interactive sessions run `ssh` inside a PTY. Remote file browsing and
//! editing run short non-interactive `ssh` commands against a POSIX shell. On
//! macOS and Linux those reuse one connection (ControlMaster).
//!
//! Servers that need a password: Still asks for it once, keeps it in memory for
//! as long as the app runs (never on disk), and hands it to OpenSSH through
//! SSH_ASKPASS, with the Still executable itself acting as the askpass helper.

use crate::{
    config::{now, SshHost, Store},
    process::{command, parse_args, Jobs},
    workspace::{err, Result},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::Mutex,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State};

mod ask;
mod explain;
mod share;
use explain::{explain, no_terminal, Failed};
pub use share::{Seat, Sharing};

/// Passwords and key passphrases typed this session, by host id and what they are for (see
/// `ask::memory_key`). Memory only.
#[derive(Default)]
pub struct Passwords(Mutex<Remembered>);

#[derive(Default)]
struct Remembered {
    answers: HashMap<(String, String), String>,
    /// How often each host was forgotten, so that an answer typed before that isn't kept after it.
    forgotten: HashMap<String, u64>,
}

impl Passwords {
    fn get(&self, host: &str, key: &str) -> Option<String> {
        self.0.lock().ok()?.answers.get(&(host.to_owned(), key.to_owned())).cloned()
    }
    fn times_forgotten(&self, host: &str) -> u64 {
        self.0.lock().ok().and_then(|all| all.forgotten.get(host).copied()).unwrap_or(0)
    }
    /// Keeps an answer, unless the host was forgotten since `times_forgotten` gave `since`.
    fn keep(&self, host: &str, key: &str, value: String, since: u64) {
        let Ok(mut all) = self.0.lock() else { return };
        if all.forgotten.get(host).copied().unwrap_or(0) == since {
            all.answers.insert((host.to_owned(), key.to_owned()), value);
        }
    }
    fn drop_answer(&self, host: &str, key: &str) {
        if let Ok(mut all) = self.0.lock() { all.answers.remove(&(host.to_owned(), key.to_owned())); }
    }
    fn forget_host(&self, host: &str) {
        let Ok(mut all) = self.0.lock() else { return };
        *all.forgotten.entry(host.to_owned()).or_default() += 1;
        all.answers.retain(|(id, _), _| id != host);
    }
}

// ---- Login prompts --------------------------------------------------------------
//
// OpenSSH runs Still itself as its SSH_ASKPASS helper. The helper doesn't know any
// secrets: it sends each prompt the server shows ("Password:", "Verification code:",
// "Enter passphrase for key …") to the running app over a local socket, and prints
// whatever comes back. The app answers a password prompt with the password typed for
// that same account earlier this session (ask.rs); anything else (one-time codes, a
// password that was refused) is shown to the person, with the server's own wording.

const PORT_ENV: &str = "STILL_ASKPASS_PORT";
const TOKEN_ENV: &str = "STILL_ASKPASS_TOKEN";
const ATTEMPT_ENV: &str = "STILL_ASKPASS_ATTEMPT";
const HOST_ENV: &str = "STILL_ASKPASS_HOST";
const LABEL_ENV: &str = "STILL_ASKPASS_LABEL";
/// Set instead of the port and token when the prompt relay couldn't be started: the helper then
/// refuses every prompt, so a login that needs one fails instead of asking some other way.
const REFUSE_ENV: &str = "STILL_ASKPASS_REFUSE";

/// The listener's limits (Step 7). A request is one JSON line, read with these bounds.
const MAX_REQUEST: usize = 8 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTIONS: usize = 32;
/// Rejected connections wait here for their (throttled) reply; beyond this many the reply goes at once.
const MAX_THROTTLED: usize = 256;
/// After this long without a failure the throttle starts again from its shortest delay.
const THROTTLE_RESET: Duration = Duration::from_secs(30);
/// The one reply every rejection gets, byte for byte the same as a cancelled prompt's.
const REJECT_REPLY: &[u8] = b"{\"answer\":null}\n";
/// After its reply, a rejected connection stays open this long at most, so that what the other end
/// sent can be read and discarded before it is closed (see `Closer`).
const LINGER: Duration = Duration::from_secs(2);
/// At most this many rejected connections wait to be closed; beyond it they are closed at once.
const MAX_LINGERING: usize = 256;

#[derive(Serialize, Deserialize)]
struct PromptRequest {
    token: String,
    attempt: String,
    host: String,
    label: String,
    prompt: String,
    /// The ssh process asking (0 when unknown): with a jump host there are several.
    #[serde(default)]
    process: u32,
}

#[derive(Serialize, Deserialize)]
struct PromptReply {
    answer: Option<String>,
}

#[cfg(unix)]
fn parent_process() -> u32 {
    std::os::unix::process::parent_id()
}

#[cfg(windows)]
fn parent_process() -> u32 {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
    };
    let own = std::process::id();
    // SAFETY: the snapshot handle is checked before use and closed once, and `entry` is a plain
    // structure whose size is set as the calls require.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return 0;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = 0;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            if entry.th32ProcessID == own {
                found = entry.th32ParentProcessID;
                break;
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }
}

/// When OpenSSH runs Still as its askpass helper, relay the prompt to the app, print the
/// answer and exit before any window is created. Returns true if this process was an askpass call.
pub fn askpass_mode() -> bool {
    // OpenSSH always passes SSH_ASKPASS_REQUIRE through to the helper; requiring both keeps a
    // stray variable from making the app itself exit.
    if std::env::var_os(REFUSE_ENV).is_some() && std::env::var_os("SSH_ASKPASS_REQUIRE").is_some() {
        std::process::exit(1);
    }
    let Ok(port) = std::env::var(PORT_ENV) else { return false };
    let prompt = std::env::args().nth(1).unwrap_or_default();
    let request = PromptRequest {
        token: std::env::var(TOKEN_ENV).unwrap_or_default(),
        attempt: std::env::var(ATTEMPT_ENV).unwrap_or_default(),
        host: std::env::var(HOST_ENV).unwrap_or_default(),
        label: std::env::var(LABEL_ENV).unwrap_or_default(),
        prompt,
        process: parent_process(),
    };
    let answer = (|| -> Option<String> {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port.parse::<u16>().ok()?)).ok()?;
        let mut line = serde_json::to_string(&request).ok()?;
        line.push('\n');
        stream.write_all(line.as_bytes()).ok()?;
        let mut reply = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(stream), &mut reply).ok()?;
        serde_json::from_str::<PromptReply>(&reply).ok()?.answer
    })();
    match answer {
        Some(answer) => {
            let mut out = std::io::stdout();
            let _ = writeln!(out, "{answer}");
            let _ = out.flush();
            true
        }
        None => std::process::exit(1),
    }
}

#[derive(Default)]
struct Attempt {
    /// Prompts already answered, with the ssh that asked; seeing one again means the answer was refused.
    answered: Vec<(u32, String)>,
    cancelled: bool,
    /// A new server's key was accepted, which may have taken longer than the server waits.
    accepted_key: bool,
    asked_at: Option<Instant>,
}

#[derive(Default)]
pub struct Prompts {
    bridge: Mutex<Option<Bridge>>,
    /// Prompts on screen, with the host each is for.
    waiting: Mutex<HashMap<u64, (String, std::sync::mpsc::Sender<Option<String>>)>>,
    attempts: Mutex<HashMap<String, Attempt>>,
    /// Server keys accepted while Still runs. Held while one is on screen, so that several
    /// connections to a new server ask once.
    keys: Mutex<Vec<ask::NewKey>>,
    next: std::sync::atomic::AtomicU64,
}

/// The prompt relay of this run: its port, its token and the gate that guards it.
struct Bridge {
    port: u16,
    token: String,
    gate: std::sync::Arc<Gate>,
}

impl Prompts {
    /// Closes the relay and cancels any prompt still on screen. A later login starts a new relay
    /// with a new port and token.
    fn shut_down(&self) {
        let bridge = self.bridge.lock().ok().and_then(|mut bridge| bridge.take());
        if let Some(bridge) = bridge {
            bridge.gate.close(bridge.port);
        }
        if let Ok(mut waiting) = self.waiting.lock() {
            for (_, (_, sender)) in waiting.drain() {
                let _ = sender.send(None);
            }
        }
    }

    /// Cancels the prompts on screen for one host.
    fn cancel_host(&self, host: &str) {
        if let Ok(mut waiting) = self.waiting.lock() {
            waiting.retain(|_, (id, sender)| {
                if id != host { return true }
                let _ = sender.send(None);
                false
            });
        }
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct PromptEvent {
    request: u64,
    host: String,
    prompt: String,
    kind: &'static str,
    retry: bool,
    /// Whether Still will remember the answer until it quits.
    kept: bool,
    /// For kind "key": the new server key to compare.
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<ask::KeyQuestion>,
}

/// 32 bytes from the operating system's secure random source (through `ring`), as 64 lowercase
/// hex characters. None if the system can't provide randomness: callers then fail closed.
pub(crate) fn random_token() -> Option<String> {
    use ring::rand::SecureRandom;
    use std::fmt::Write as _;
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new().fill(&mut bytes).ok()?;
    let mut text = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    bytes.fill(0);
    Some(text)
}

/// Constant-time comparison of a presented token with the expected one. The length is public (a
/// token is always 64 characters); an empty expected token never matches.
pub(crate) fn tokens_match(given: &[u8], expected: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    !expected.is_empty() && given.len() == expected.len() && bool::from(given.ct_eq(expected))
}

/// Guards the prompt relay: who may talk to it, how much they may send and how fast they may guess.
struct Gate {
    token: Vec<u8>,
    closed: std::sync::atomic::AtomicBool,
    /// Connections still being read or checked. Authenticated ones stop counting at once.
    active: std::sync::atomic::AtomicUsize,
    throttle: std::sync::Arc<Throttle>,
}

/// Rejected connections get their reply only after a delay that grows while failures keep coming
/// (250 ms, 500 ms, 1 s, then 2 s), and resets after 30 seconds without one. They wait in a queue
/// served by one thread, so a throttled connection holds neither a connection slot nor a thread.
#[derive(Default)]
struct Throttle {
    state: Mutex<ThrottleState>,
    ready: std::sync::Condvar,
    closer: std::sync::Arc<Closer>,
}

#[derive(Default)]
struct ThrottleState {
    failures: u32,
    last: Option<Instant>,
    queue: std::collections::VecDeque<(Instant, std::net::TcpStream)>,
    serving: bool,
    closed: bool,
}

fn throttle_delay(failures: u32) -> Duration {
    Duration::from_millis(250u64 << failures.saturating_sub(1).min(3))
}

/// Sends rejection replies and closes the connections cleanly.
///
/// Closing a socket while data the other end sent is still unread (or arrives afterwards) makes
/// the system reset the connection instead of ending it normally. On Windows a reset throws away
/// data the other end has received but not yet read, so the rejection reply could be lost: a
/// connection refused at once for having no free slot is closed before its request was read.
/// So after the reply the sending side is ended (the other end sees the reply, then the end of the
/// stream, at once) and the connection waits here, without a slot or a thread of its own, until
/// the other end closes, at most LINGER and MAX_REQUEST bytes later. What it sends meanwhile is
/// read and discarded. One thread serves all of them; at most MAX_LINGERING wait, and beyond that
/// (or without a thread) a connection is closed at once, as before.
#[derive(Default)]
struct Closer {
    state: Mutex<CloserState>,
}

#[derive(Default)]
struct CloserState {
    open: Vec<(Instant, std::net::TcpStream, usize)>,
    serving: bool,
    closed: bool,
}

impl Closer {
    /// Writes the rejection reply and ends the connection. Errors are ignored: the other end may
    /// already be gone.
    fn reject_now(self: &std::sync::Arc<Self>, mut stream: std::net::TcpStream) {
        let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
        let _ = stream.write_all(REJECT_REPLY);
        if stream.shutdown(std::net::Shutdown::Write).is_err() || stream.set_nonblocking(true).is_err() {
            return;
        }
        let Ok(mut state) = self.state.lock() else { return };
        if state.closed || state.open.len() >= MAX_LINGERING {
            return;
        }
        if !state.serving {
            let closer = self.clone();
            if thread::Builder::new().spawn(move || closer.serve()).is_err() {
                return;
            }
            state.serving = true;
        }
        state.open.push((Instant::now() + LINGER, stream, 0));
    }

    fn serve(&self) {
        let mut chunk = [0u8; 1024];
        loop {
            thread::sleep(Duration::from_millis(10));
            let Ok(mut state) = self.state.lock() else { return };
            let (now, closed) = (Instant::now(), state.closed);
            state.open.retain_mut(|(until, stream, taken)| {
                if closed || now >= *until {
                    return false;
                }
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) => return false,
                        Ok(count) => {
                            *taken += count;
                            if *taken > MAX_REQUEST {
                                return false;
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return true,
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => return false,
                    }
                }
            });
            if state.open.is_empty() {
                state.serving = false;
                return;
            }
        }
    }

    fn close(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.closed = true;
        }
    }

    #[cfg(test)]
    fn lingering(&self) -> usize {
        self.state.lock().map(|state| state.open.len()).unwrap_or(0)
    }
}

impl Throttle {
    fn reject(self: &std::sync::Arc<Self>, stream: std::net::TcpStream) {
        let now = Instant::now();
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(_) => return self.closer.reject_now(stream),
        };
        if state.last.is_none_or(|last| now.duration_since(last) > THROTTLE_RESET) {
            state.failures = 0;
        }
        state.failures = state.failures.saturating_add(1);
        state.last = Some(now);
        if state.closed || state.queue.len() >= MAX_THROTTLED {
            drop(state);
            return self.closer.reject_now(stream);
        }
        if !state.serving {
            let throttle = self.clone();
            if thread::Builder::new().spawn(move || throttle.serve()).is_err() {
                // No thread to wait on: reply at once rather than hold the connection.
                drop(state);
                return self.closer.reject_now(stream);
            }
            state.serving = true;
        }
        let due = now + throttle_delay(state.failures);
        state.queue.push_back((due, stream));
        self.ready.notify_one();
    }

    fn serve(&self) {
        let Ok(mut state) = self.state.lock() else { return };
        loop {
            let Some(due) = state.queue.front().map(|(due, _)| *due) else {
                state.serving = false;
                return;
            };
            let now = Instant::now();
            if due > now && !state.closed {
                state = match self.ready.wait_timeout(state, due - now) {
                    Ok((state, _)) => state,
                    Err(_) => return,
                };
                continue;
            }
            if let Some((_, stream)) = state.queue.pop_front() {
                drop(state);
                self.closer.reject_now(stream);
                state = match self.state.lock() {
                    Ok(state) => state,
                    Err(_) => return,
                };
            }
        }
    }

    fn close(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.closed = true;
        }
        self.ready.notify_all();
        self.closer.close();
    }
}

/// Releases a connection slot when the connection is done with the gate (however it ends).
struct Slot(std::sync::Arc<Gate>);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Reads one request line, never more than MAX_REQUEST bytes, within READ_TIMEOUT in total.
/// None for a timeout, an over-long or unterminated line, or a connection that ends early.
fn read_request(stream: &mut std::net::TcpStream) -> Option<Vec<u8>> {
    let deadline = Instant::now() + READ_TIMEOUT;
    let mut line = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        stream.set_read_timeout(Some(left)).ok()?;
        let count = match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(count) => count,
        };
        let part = &chunk[..count];
        let end = part.iter().position(|byte| *byte == b'\n');
        let take = end.unwrap_or(count);
        if line.len() + take > MAX_REQUEST {
            return None;
        }
        line.extend_from_slice(&part[..take]);
        if end.is_some() {
            return Some(line);
        }
    }
}

impl Gate {
    fn new(token: &str) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Gate {
            token: token.as_bytes().to_vec(),
            closed: Default::default(),
            active: Default::default(),
            throttle: Default::default(),
        })
    }

    fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Reads and checks one request. Only a well-formed request with the right token comes back.
    fn authenticate(&self, stream: &mut std::net::TcpStream) -> Option<PromptRequest> {
        let line = read_request(stream)?;
        let request = serde_json::from_slice::<PromptRequest>(&line).ok()?;
        tokens_match(request.token.as_bytes(), &self.token).then_some(request)
    }

    /// Stops accepting: marks the gate closed and wakes the accept loop so the listener is dropped.
    fn close(&self, port: u16) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        self.throttle.close();
        let _ = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(500));
    }
}

/// Accepts connections until the gate closes. Each is read and checked within the limits above;
/// a request with the right token goes to `handle`, which owns the reply. Everything else gets
/// the same rejection reply, after the throttle's delay (or at once when every slot is busy).
fn serve<H>(listener: std::net::TcpListener, gate: std::sync::Arc<Gate>, handle: std::sync::Arc<H>)
where
    H: Fn(PromptRequest, std::net::TcpStream) + Send + Sync + 'static,
{
    use std::sync::atomic::Ordering;
    for stream in listener.incoming() {
        if gate.is_closed() {
            break;
        }
        let Ok(mut stream) = stream else {
            thread::sleep(Duration::from_millis(10));
            continue;
        };
        if gate.active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            gate.active.fetch_sub(1, Ordering::SeqCst);
            gate.throttle.closer.reject_now(stream);
            continue;
        }
        let slot = Slot(gate.clone());
        let handle = handle.clone();
        let spawned = thread::Builder::new().spawn(move || {
            let gate = slot.0.clone();
            let request = gate.authenticate(&mut stream);
            drop(slot);
            match request {
                Some(request) => {
                    let _ = stream.set_read_timeout(None);
                    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
                    handle(request, stream);
                }
                None => gate.throttle.reject(stream),
            }
        });
        if spawned.is_err() {
            // No thread for it: the closure (and its slot) was dropped with the error.
            continue;
        }
    }
}

/// Binds the relay on 127.0.0.1 and starts serving it. None if the listener or the token can't
/// be created; prompts then fail closed (see `use_prompts`).
fn start_bridge<H>(bind: impl FnOnce() -> std::io::Result<std::net::TcpListener>, handle: H) -> Option<Bridge>
where
    H: Fn(PromptRequest, std::net::TcpStream) + Send + Sync + 'static,
{
    let token = random_token()?;
    let listener = bind().ok()?;
    let port = listener.local_addr().ok()?.port();
    let gate = Gate::new(&token);
    let serving = gate.clone();
    let handle = std::sync::Arc::new(handle);
    thread::Builder::new().spawn(move || serve(listener, serving, handle)).ok()?;
    Some(Bridge { port, token, gate })
}

/// The relay for this run, started on first use. Returns its port and the secret token.
fn bridge(app: &AppHandle) -> Option<(u16, String)> {
    let prompts = app.try_state::<Prompts>()?;
    let mut bridge = prompts.bridge.lock().ok()?;
    if let Some(found) = bridge.as_ref().filter(|found| !found.gate.is_closed()) {
        return Some((found.port, found.token.clone()));
    }
    let handle = app.clone();
    let started = start_bridge(|| std::net::TcpListener::bind(("127.0.0.1", 0)), move |request, stream| answer_prompt(&handle, request, stream))?;
    let found = (started.port, started.token.clone());
    *bridge = Some(started);
    Some(found)
}

/// Answers one authenticated request: fills in the saved password, or asks the person.
fn answer_prompt(app: &AppHandle, request: PromptRequest, mut writer: std::net::TcpStream) {
    let answer = match (app.try_state::<Prompts>(), app.try_state::<Passwords>()) {
        // Not for a server that was removed meanwhile.
        (Some(prompts), Some(passwords)) if find_host(&app.state::<Store>(), &request.host).is_ok() => answer_for(&prompts, &passwords, &request, route(app, &request.host), ask::names_askers(), &|event| {
            let _ = tauri::Emitter::emit(app, "ssh-prompt", event);
        }),
        _ => None,
    };
    let text = serde_json::to_string(&PromptReply { answer }).unwrap_or_else(|_| "{}".into());
    let _ = writer.write_all(format!("{text}\n").as_bytes());
}

fn answer_for(prompts: &Prompts, passwords: &Passwords, request: &PromptRequest, route: Option<ask::Route>, names_askers: bool, show: &dyn Fn(PromptEvent)) -> Option<String> {
    let text = request.prompt.trim().to_owned();
    // A *changed* key never gets here (ssh refuses it), nor any new one with StrictHostKeyChecking=yes.
    if let Some(key) = ask::new_key(&text) {
        return accept_key(prompts, passwords, request, key, route.as_ref(), names_askers, show).then(|| "yes".into());
    }
    let lower = text.to_lowercase();
    if lower.contains("yes/no") || lower.contains("fingerprint") {
        return None;
    }
    let question = ask::read(&text);
    let kind = question.kind;
    let key = ask::memory_key(&question, names_askers, &|| route.clone());
    let since = passwords.times_forgotten(&request.host);
    let asked = (request.process, text.clone());
    let retry;
    {
        let Ok(mut attempts) = prompts.attempts.lock() else { return None };
        let attempt = attempts.entry(request.attempt.clone()).or_default();
        if attempt.cancelled {
            return None;
        }
        // A password prompt straight after itself means the password was refused. After a code
        // prompt, the server is just starting over (the code was wrong), so the password is fine.
        retry = if kind == ask::Kind::Password { attempt.answered.last() == Some(&asked) } else { attempt.answered.contains(&asked) };
        if let Some(key) = &key {
            if retry {
                passwords.drop_answer(&request.host, key);
            } else if let Some(saved) = passwords.get(&request.host, key) {
                attempt.answered.push(asked);
                return Some(saved);
            }
        }
        attempt.asked_at = Some(Instant::now());
    }
    // Say when it isn't the server itself that asks, but one on the way there.
    let label = match (&question.asker, &route) {
        (Some(asker), Some(route)) if route.proxied && *asker != route.target => asker.clone(),
        _ => request.label.clone(),
    };
    let answer = ask_person(prompts, request, show, |request| PromptEvent { request, host: label, prompt: text, kind: kind.name(), retry, kept: key.is_some(), key: None });
    if let Ok(mut attempts) = prompts.attempts.lock() {
        let attempt = attempts.entry(request.attempt.clone()).or_default();
        attempt.asked_at = Some(Instant::now());
        match &answer {
            None => attempt.cancelled = true,
            Some(value) => {
                attempt.answered.push(asked);
                if let Some(key) = &key {
                    passwords.keep(&request.host, key, value.clone(), since);
                }
            }
        }
    }
    answer
}

/// Shows a question and waits for the answer. None if it was cancelled, or nobody waits for it any more.
fn ask_person(prompts: &Prompts, asked: &PromptRequest, show: &dyn Fn(PromptEvent), event: impl FnOnce(u64) -> PromptEvent) -> Option<String> {
    let id = prompts.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let (sender, receiver) = std::sync::mpsc::channel();
    if let Ok(mut waiting) = prompts.waiting.lock() {
        waiting.insert(id, (asked.host.clone(), sender));
    }
    show(event(id));
    let deadline = Instant::now() + Duration::from_secs(300);
    let answer = loop {
        match receiver.recv_timeout(Duration::from_millis(500)) {
            Ok(answer) => break answer,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let ended = prompts.attempts.lock().map_or(true, |attempts| attempts.get(&asked.attempt).is_some_and(|attempt| attempt.cancelled));
                if ended || Instant::now() > deadline { break None }
            }
        }
    };
    if let Ok(mut waiting) = prompts.waiting.lock() {
        waiting.remove(&id);
    }
    if answer.is_none() {
        // Takes it off the screen if it is still there.
        show(PromptEvent { request: id, host: String::new(), prompt: String::new(), kind: "closed", retry: false, kept: false, key: None });
    }
    answer
}

/// Asks the person to compare a new server's key. ssh writes an accepted one to known_hosts.
fn accept_key(prompts: &Prompts, passwords: &Passwords, request: &PromptRequest, key: ask::NewKey, route: Option<&ask::Route>, names_askers: bool, show: &dyn Fn(PromptEvent)) -> bool {
    let since = passwords.times_forgotten(&request.host);
    // Also marks the time, so that the connection isn't given up meanwhile.
    let note = |change: &dyn Fn(&mut Attempt)| {
        let Ok(mut attempts) = prompts.attempts.lock() else { return false };
        let attempt = attempts.entry(request.attempt.clone()).or_default();
        attempt.asked_at = Some(Instant::now());
        change(attempt);
        !attempt.cancelled
    };
    if !note(&|_| {}) {
        return false;
    }
    let Ok(mut accepted) = prompts.keys.lock() else { return false };
    // While this waited its turn, the server may have been removed.
    if !note(&|_| {}) || passwords.times_forgotten(&request.host) != since {
        return false;
    }
    if !accepted.contains(&key) {
        let question = ask::key_question(&key, route);
        let answer = ask_person(prompts, request, show, |id| PromptEvent { request: id, host: request.label.clone(), prompt: String::new(), kind: "key", retry: false, kept: false, key: Some(question) });
        if answer.as_deref() != Some("yes") {
            note(&|attempt| attempt.cancelled = true);
            return false;
        }
        // With an older ssh the question could be a server's own words, so it isn't taken as known.
        if names_askers {
            accepted.push(key);
        }
    }
    note(&|attempt| attempt.accepted_key = true)
}

/// The person answered (or cancelled) a login prompt.
#[tauri::command]
pub fn ssh_prompt_answer(app: AppHandle, request: u64, answer: Option<String>) -> Result<()> {
    let prompts = app.state::<Prompts>();
    if let Some((_, sender)) = prompts.waiting.lock().map_err(err)?.remove(&request) {
        let _ = sender.send(answer);
    }
    Ok(())
}

/// The accounts on the way to a server, from the SSH settings as they are now.
fn route(app: &AppHandle, id: &str) -> Option<ask::Route> {
    let host = find_host(&app.state::<Store>(), id).ok()?;
    let destination = resolve(&host)?.destination?;
    Some(ask::Route::new(&destination, &|hop| ssh_g(&["--".into(), hop.to_owned()])?.destination))
}

/// Route `cmd`'s login prompts through the app. Returns the attempt id, to check afterwards
/// whether the person cancelled or is still typing.
///
/// If the relay, the helper's path or a random attempt id isn't available, the command still
/// runs but every prompt is refused (no port or token is passed), so key and agent logins work
/// while a login that needs a password or code fails. It never falls back to asking elsewhere.
fn use_prompts(app: &AppHandle, cmd: &mut Command, host: &SshHost) -> Option<String> {
    let relay = bridge(app);
    let exe = std::env::current_exe().ok();
    apply_prompt_env(cmd, exe, relay, random_token(), host)
}

fn apply_prompt_env(cmd: &mut Command, exe: Option<PathBuf>, relay: Option<(u16, String)>, attempt: Option<String>, host: &SshHost) -> Option<String> {
    if std::env::var_os("DISPLAY").is_none() {
        cmd.env("DISPLAY", "still:0");
    }
    for name in [PORT_ENV, TOKEN_ENV, ATTEMPT_ENV, HOST_ENV, LABEL_ENV, REFUSE_ENV] {
        cmd.env_remove(name);
    }
    // "force": OpenSSH asks only through SSH_ASKPASS, never on a terminal.
    cmd.env("SSH_ASKPASS_REQUIRE", "force");
    match (exe, relay, attempt) {
        (Some(exe), Some((port, token)), Some(attempt)) => {
            cmd.env("SSH_ASKPASS", exe)
                .env(PORT_ENV, port.to_string())
                .env(TOKEN_ENV, token)
                .env(ATTEMPT_ENV, &attempt)
                .env(HOST_ENV, &host.id)
                .env(LABEL_ENV, &host.name);
            Some(attempt)
        }
        (Some(exe), _, _) => {
            // Still itself, told to refuse every prompt.
            cmd.env("SSH_ASKPASS", exe).env(REFUSE_ENV, "1");
            None
        }
        (None, _, _) => {
            // No helper to run: point at one that can't exist, so each prompt simply fails.
            cmd.env("SSH_ASKPASS", std::env::temp_dir().join("still-askpass-unavailable"));
            None
        }
    }
}

/// Refuses what an attempt still asks after its ssh was stopped: the ssh signing in to a jump host is
/// a process of its own, and only notices a little later.
fn end_attempt(app: &AppHandle, attempt: &Option<String>) {
    if let (Some(attempt), Some(prompts)) = (attempt, app.try_state::<Prompts>()) {
        if let Ok(mut attempts) = prompts.attempts.lock() {
            attempts.entry(attempt.clone()).or_default().cancelled = true;
        }
    }
}

/// Shown when a login failed while the prompt relay wasn't available.
const NO_RELAY: &str = "Still couldn't start its sign-in prompt, so it couldn't send a password or code. Restart Still and try again.";

/// True while someone is answering a prompt for this attempt (or did so in the last few minutes).
fn prompting(app: &AppHandle, attempt: &Option<String>) -> bool {
    let Some(attempt) = attempt else { return false };
    let Some(prompts) = app.try_state::<Prompts>() else { return false };
    let Ok(attempts) = prompts.attempts.lock() else { return false };
    attempts.get(attempt).and_then(|item| item.asked_at).is_some_and(|time| time.elapsed() < Duration::from_secs(300))
        || prompts.waiting.lock().map(|waiting| !waiting.is_empty()).unwrap_or(false)
}

fn cancelled(app: &AppHandle, attempt: &Option<String>) -> bool {
    let Some(attempt) = attempt else { return false };
    app.try_state::<Prompts>().and_then(|prompts| prompts.attempts.lock().ok().map(|attempts| attempts.get(attempt).is_some_and(|item| item.cancelled))).unwrap_or(false)
}

fn accepted_key(app: &AppHandle, attempt: &Option<String>) -> bool {
    let Some(attempt) = attempt else { return false };
    app.try_state::<Prompts>().and_then(|prompts| prompts.attempts.lock().ok().map(|attempts| attempts.get(attempt).is_some_and(|item| item.accepted_key))).unwrap_or(false)
}

#[tauri::command]
pub async fn ssh_set_password(app: AppHandle, id: String, password: Option<String>) -> Result<()> {
    blocking(move || {
        forget_login(&app, &id);
        if let Some(value) = password.filter(|value| !value.is_empty()) {
            if let Some(key) = route(&app, &id).as_ref().and_then(ask::target_key) {
                let passwords = app.state::<Passwords>();
                passwords.keep(&id, &key, value, passwords.times_forgotten(&id));
            }
        }
        Ok(())
    })
    .await
}

/// Ends what Still has open on a server and forgets what was typed to sign in to it.
fn forget_login(app: &AppHandle, id: &str) {
    // First, so that a request in progress sees this was on purpose and doesn't sign in again.
    if let Some(workers) = app.try_state::<Workers>() {
        workers.close_current(id);
    }
    if let Some(passwords) = app.try_state::<Passwords>() {
        passwords.forget_host(id);
    }
    if let Some(prompts) = app.try_state::<Prompts>() {
        prompts.cancel_host(id);
    }
    if let Some(sharing) = app.try_state::<Sharing>() {
        sharing.close_host(id);
    }
    if let Some(forwards) = app.try_state::<Forwards>() {
        forwards.stop_host(id);
    }
    drop_worker(app, id);
}

pub fn program() -> String {
    format!("ssh{}", std::env::consts::EXE_SUFFIX)
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

fn plain(value: &str, label: &str) -> Result<()> {
    if value.is_empty() || value.starts_with('-') || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("Enter a valid {label}."));
    }
    Ok(())
}

fn validate(host: &SshHost) -> Result<()> {
    plain(&host.host, "host name")?;
    if let Some(user) = &host.user {
        plain(user, "user name")?;
    }
    if let Some(jump) = &host.jump {
        plain(jump, "jump host")?;
    }
    for forward in &host.forwards {
        if forward.is_empty() || forward.starts_with('-') || !forward.chars().all(|c| c.is_ascii_alphanumeric() || ".:[]-_".contains(c)) {
            return Err("Port forwards look like 8080:localhost:80.".into());
        }
    }
    Ok(())
}

fn home(app: &AppHandle) -> Option<PathBuf> {
    app.path().home_dir().ok()
}

/// Concrete Host entries from ~/.ssh/config (wildcard patterns are skipped).
fn config_hosts(app: &AppHandle) -> Vec<SshHost> {
    let Some(path) = home(app).map(|home| home.join(".ssh").join("config")) else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let mut hosts: Vec<SshHost> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((key, value)) => (key.to_lowercase(), value.trim().trim_start_matches('=').trim().trim_matches('"').to_owned()),
            None => continue,
        };
        match key.as_str() {
            "host" => {
                current.clear();
                for alias in value.split_whitespace() {
                    if alias.contains(['*', '?', '!']) || hosts.iter().any(|host| host.host == alias) {
                        continue;
                    }
                    current.push(hosts.len());
                    hosts.push(SshHost {
                        id: format!("config:{alias}"),
                        name: alias.into(),
                        host: alias.into(),
                        source: "config".into(),
                        ..Default::default()
                    });
                }
            }
            "match" => current.clear(),
            // Details are display-only: ssh reads the config itself.
            "hostname" | "user" | "port" => {
                for index in &current {
                    let host = &mut hosts[*index];
                    match key.as_str() {
                        "hostname" => host.address = Some(value.clone()),
                        "user" => host.user = Some(value.clone()),
                        _ => host.port = value.parse().ok(),
                    }
                }
            }
            _ => {}
        }
    }
    hosts
}

pub fn find_host(store: &Store, id: &str) -> Result<SshHost> {
    if let Some(alias) = id.strip_prefix("config:") {
        plain(alias, "host alias")?;
        return Ok(SshHost { id: id.into(), name: alias.into(), host: alias.into(), source: "config".into(), ..Default::default() });
    }
    store.read(|config| config.ssh_hosts.iter().find(|host| host.id == id).cloned())?.ok_or_else(|| "This server is no longer saved.".into())
}

pub fn touch(store: &Store, id: &str) {
    let _ = store.update(|config| {
        if let Some(host) = config.ssh_hosts.iter_mut().find(|host| host.id == id) {
            host.last_used = Some(now());
        }
        Ok(())
    });
}

/// The effective destination for a saved or configured host: `ssh -G` with the same options a
/// launch uses (it applies the SSH configuration without connecting).
pub fn effective_destination(
    app: &AppHandle,
    host_id: &str,
) -> std::result::Result<crate::run_env::dest::Destination, crate::run_env::Block> {
    use crate::run_env::Block;
    let store = app.state::<Store>();
    let host = find_host(&store, host_id).map_err(|_| Block::new("destination-unknown"))?;
    validate(&host).map_err(|_| Block::new("destination-unknown"))?;
    resolve(&host).and_then(|resolved| resolved.destination).ok_or(Block::new("destination-unknown"))
}

/// What ssh would do for a destination, from `ssh -G`.
struct Resolved {
    destination: Option<crate::run_env::dest::Destination>,
    /// StrictHostKeyChecking=no: ssh would also go on with a changed key.
    unchecked: bool,
}

impl Resolved {
    fn proxied(&self) -> bool {
        self.destination.as_ref().is_some_and(|found| found.proxyjump.is_some() || found.proxycommand.is_some())
    }
}

fn resolve(host: &SshHost) -> Option<Resolved> {
    let mut args = host_args(host);
    args.extend(["--".into(), destination(host)]);
    ssh_g(&args)
}

fn ssh_g(args: &[String]) -> Option<Resolved> {
    let output = command(program(), &std::env::temp_dir()).arg("-G").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let unchecked = text.lines().any(|line| matches!(line.trim(), "stricthostkeychecking false" | "stricthostkeychecking no" | "stricthostkeychecking off"));
    Some(Resolved { destination: crate::run_env::dest::parse_ssh_g(&text), unchecked })
}

/// The relay's own Python, run here as the server would run it.
#[cfg(all(test, unix))]
mod relay_stop_tests {
    use super::*;
    use base64::Engine;
    use std::io::{BufRead, BufReader};

    struct Relayed {
        child: std::process::Child,
        stdin: Option<std::process::ChildStdin>,
        lines: std::sync::mpsc::Receiver<String>,
    }

    impl Relayed {
        /// None if this computer has no python3.
        fn start() -> Option<Relayed> {
            let mut child = Command::new("python3").args(["-u", "-c", RELAY_PY]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
            let stdout = child.stdout.take().unwrap();
            let (sender, lines) = std::sync::mpsc::channel();
            thread::spawn(move || for line in BufReader::new(stdout).lines().map_while(|line| line.ok()) { let _ = sender.send(line); });
            let relay = Relayed { stdin: child.stdin.take(), child, lines };
            assert_eq!(relay.line(), "STILL READY relay");
            Some(relay)
        }
        fn line(&self) -> String {
            self.lines.recv_timeout(Duration::from_secs(10)).expect("no answer")
        }
        fn send(&mut self, text: &str) {
            self.stdin.as_mut().unwrap().write_all(text.as_bytes()).unwrap();
        }
        fn ask(&mut self, id: u32, script: &str) {
            self.send(&format!("{id}\n{}\n\n", base64::engine::general_purpose::STANDARD.encode(script)));
        }
    }

    impl Drop for Relayed {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// A script that starts another program and writes that program's id to a file, and that id.
    fn started(relay: &mut Relayed, name: &str) -> String {
        let file = std::env::temp_dir().join(format!("still-relay-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        relay.ask(1, &format!("#still-stop {name}\nsleep 25 & echo $! > '{}'; wait", file.display()));
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let pid = std::fs::read_to_string(&file).unwrap_or_default();
            if pid.ends_with('\n') {
                let _ = std::fs::remove_file(&file);
                return pid.trim().to_owned();
            }
            assert!(Instant::now() < end, "the command didn't start");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn assert_gone(pid: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let state = Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap().stdout;
            let state = String::from_utf8_lossy(&state).trim().to_owned();
            if state.is_empty() || state.starts_with('Z') { return }
            assert!(Instant::now() < end, "process {pid} is still running ({state})");
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn stop_ends_the_named_command_and_the_connection_goes_on() {
        let Some(mut relay) = Relayed::start() else { eprintln!("SKIPPED: no python3"); return };
        let child = started(&mut relay, "one");
        relay.send("T stop other\nT stop one\n");
        assert!(relay.line().starts_with("STILL 1 -9 "));
        assert_gone(&child);
        relay.ask(2, "echo hi; exit 3");
        assert!(relay.line().starts_with("STILL 2 3 aGkK"));
        // Stopped before it began: it never runs.
        relay.send("T stop two\n");
        relay.ask(3, "#still-stop two\necho hi");
        assert!(relay.line().starts_with("STILL 3 127 "));
    }

    #[test]
    fn a_command_ends_with_the_connection() {
        let Some(mut relay) = Relayed::start() else { eprintln!("SKIPPED: no python3"); return };
        let child = started(&mut relay, "closing");
        relay.stdin.take();
        assert_gone(&child);
    }
}

#[cfg(test)]
mod destination_tests {
    /// The prefix is built in one zeroed buffer without reallocating (a debug assertion checks the
    /// capacity), and quotes exactly like `quote`.
    #[test]
    fn env_prefix_quotes_like_quote_and_fits_its_buffer() {
        let text =
            "A=1\nexport B = 'two words'\n# comment\nC=\"x\"\nbad-name=1\n1X=2\nD=it's\nE=''''\nF=";
        let expected = format!(
            "export A={} B={} C={} D={} E={} F={}; ",
            super::quote("1"),
            super::quote("two words"),
            super::quote("x"),
            super::quote("it's"),
            super::quote("''"),
            super::quote("")
        );
        assert_eq!(super::env_prefix(Some(text), false).as_str(), expected);
        assert!(super::env_prefix(Some(text), true).starts_with("if [ -f .env ]"));
        assert_eq!(super::env_prefix(None, false).as_str(), "");
        // The rules of `env_file`: comments after a value, and quoted values over several lines.
        assert_eq!(
            super::env_prefix(Some("A=\"x y\" # note\nB='1' # it's one\nC=z # note\nD=\"C:\\new\"\nE=\"one\ntwo\"\nF=\"a\\nb\""), false).as_str(),
            "export A='x y' B='1' C='z' D='C:\\new' E='one\ntwo' F='a\nb'; "
        );
        // Worst cases for the buffer size: many tiny lines, and values made only of quotes.
        for text in [
            "A=\n".repeat(200),
            format!("A={}", "'".repeat(500)),
            "A=''\n".repeat(100),
            "X=\nY='\n".repeat(50),
            "A".repeat(10) + "=" + &"'".repeat(3),
        ] {
            let _ = super::env_prefix(Some(&text), true);
        }
        assert_eq!(super::joined(&["a", "bc", "", "d"]).as_str(), "abcd");
    }
}

/// The pinned destination for a launch: recomputed now, and refused unless it is exactly the one
/// the launch's ticket was resolved and redeemed for.
///
/// D4: the launch only shares a connection that was opened with the same pins (`Sharing::join`), so
/// one opened for another destination is never reused. When it can't share, it says so to ssh, so
/// that a ControlPath in the person's own settings isn't used either.
fn pinned(app: &AppHandle, host_id: &str, permit_destination: &str) -> Result<(Vec<String>, Option<Seat>)> {
    let destination = effective_destination(app, host_id)
        .map_err(|block| format!("Not started: RUNENV:{}", block.code))?;
    if destination.digest() != permit_destination {
        return Err("Not started: RUNENV:destination-changed".into());
    }
    let mut options = destination.pin_options();
    let seat = match join(app, host_id, &destination.digest(), true) {
        Some((shared, seat)) => { options.extend(shared); Some(seat) }
        None => {
            if !cfg!(windows) { options.extend(["-o", "ControlMaster=no", "-o", "ControlPath=none"].map(String::from)); }
            None
        }
    };
    Ok((options, seat))
}

fn join(app: &AppHandle, host_id: &str, digest: &str, pinned: bool) -> Option<(Vec<String>, Seat)> {
    app.try_state::<Sharing>()?.join(app.path().app_cache_dir().ok(), host_id, digest, pinned)
}

/// A command's ssh options, and its place on a shared connection: keep that while the ssh runs.
struct Link {
    args: Vec<String>,
    seat: Option<Seat>,
    /// Another server (or a proxy command) is in between.
    proxied: bool,
}

/// Options for a command that shares the server's signed-in connection when it can.
fn shared_link(app: &AppHandle, host: &SshHost) -> Result<Link> {
    validate(host)?;
    let resolved = resolve(host);
    let mut link = Link { args: connect_args(host, resolved.as_ref()), seat: None, proxied: resolved.as_ref().is_some_and(Resolved::proxied) };
    if let Some((shared, seat)) = resolved.and_then(|found| found.destination).and_then(|found| join(app, &host.id, &found.digest(), false)) {
        link.args.splice(0..0, shared);
        link.seat = Some(seat);
    }
    Ok(link)
}

/// Options for a command with a connection of its own (or one that pins its own sharing).
fn own_args(host: &SshHost) -> Result<Vec<String>> {
    validate(host)?;
    Ok(connect_args(host, resolve(host).as_ref()))
}

fn connect_args(host: &SshHost, resolved: Option<&Resolved>) -> Vec<String> {
    let mut args = Vec::new();
    let mut option = |text: String| args.extend(["-o".to_owned(), text]);
    // Keep idle connections alive through routers and firewalls, and notice dead ones quickly.
    for text in ["ServerAliveInterval=15", "ServerAliveCountMax=4", "TCPKeepAlive=yes", "NumberOfPasswordPrompts=3"] {
        option(text.into());
    }
    // Behind a jump host this time also covers signing in there, which can mean comparing a key or typing a password.
    option(format!("ConnectTimeout={}", if resolved.is_some_and(Resolved::proxied) { 310 } else { 12 }));
    // ssh asks about a new server's key, which Still shows (`accept_key`), and refuses a changed one.
    // Someone who turned the check off isn't asked, but a changed key is refused for them too.
    if resolved.is_some_and(|found| found.unchecked) {
        option("StrictHostKeyChecking=accept-new".into());
    }
    args.extend(host_args(host));
    args
}

/// Where the connection goes, for a saved server.
fn host_args(host: &SshHost) -> Vec<String> {
    let mut args = Vec::new();
    if host.source != "config" {
        if let Some(port) = host.port {
            args.extend(["-p".into(), port.to_string()]);
        }
        if let Some(identity) = host.identity_file.as_deref().filter(|value| !value.trim().is_empty()) {
            args.extend(["-i".into(), identity.trim().into()]);
        }
        if let Some(jump) = &host.jump {
            args.extend(["-J".into(), jump.clone()]);
        }
    }
    args
}

fn destination(host: &SshHost) -> String {
    match (&host.user, host.source.as_str()) {
        (Some(user), "saved") => format!("{user}@{}", host.host),
        _ => host.host.clone(),
    }
}

pub fn session_args(app: &AppHandle, host: &SshHost, remote_path: Option<&str>) -> Result<(Vec<String>, Option<Seat>)> {
    let Link { mut args, seat, .. } = shared_link(app, host)?;
    for forward in &host.forwards {
        args.extend(["-L".into(), forward.clone()]);
    }
    let start = remote_path.or(host.remote_path.as_deref()).filter(|path| !path.trim().is_empty());
    if start.is_some() {
        args.push("-t".into());
    }
    args.push("--".into());
    args.push(destination(host));
    if let Some(path) = start {
        args.push(format!("cd {} 2>/dev/null; exec \"${{SHELL:-/bin/sh}}\" -l", cd_target(path)));
    }
    Ok((args, seat))
}

fn cd_target(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() || path == "~" {
        "\"$HOME\"".into()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("\"$HOME\"/{}", quote(rest))
    } else {
        format!("-- {}", quote(path))
    }
}

// ---- One connection per server --------------------------------------------------
//
// Starting ssh for every file operation means a full handshake (and, without connection
// sharing on Windows, a fresh login) each time. Instead Still keeps one ssh process per
// server running a tiny shell loop: each request is a script (plus optional stdin), each
// reply carries the exit code, stdout and stderr, all base64 so any bytes pass through.
// If that connection drops, the next request starts a new one; if it can't, Still falls
// back to a one-off ssh command.

const WORKER_LOOP: &str = r#"d=$(mktemp -d 2>/dev/null || echo /tmp/still.$$); mkdir -p "$d"; trap 'rm -rf "$d"' EXIT
b64d() { if command -v base64 >/dev/null 2>&1; then base64 -d 2>/dev/null || base64 -D; else openssl base64 -d -A; fi; }
b64e() { if command -v base64 >/dev/null 2>&1; then base64 | tr -d '\n'; else openssl base64 -A; fi; }
echo "STILL READY"
while IFS= read -r id && IFS= read -r body && IFS= read -r input; do
  printf '%s' "$body" | b64d > "$d/s"
  if [ -n "$input" ]; then printf '%s' "$input" | b64d > "$d/i"; else : > "$d/i"; fi
  sh "$d/s" < "$d/i" > "$d/o" 2> "$d/e"; c=$?
  printf 'STILL %s %s %s %s
' "$id" "$c" "$(b64e < "$d/o")" "$(b64e < "$d/e")"
done"#;

// When the server has python3 (most do), the connection runs this relay instead of the
// shell loop: it answers the same requests and also carries terminals (a pty per
// session), so a terminal reuses the connection you already signed in on — no second
// password or verification code. Standard library only; works with Python 3.5+.
const RELAY_PY: &str = r#"
import os, sys, pty, select, struct, fcntl, termios, signal, base64, threading, subprocess, tempfile, tty
# The connection has a terminal (so SSH sends keystrokes at once); make it a plain byte pipe.
if os.isatty(0):
    try: tty.setraw(0)
    except Exception: pass
out_lock = threading.Lock()
def send(line):
    with out_lock:
        sys.stdout.buffer.write((line + '\n').encode()); sys.stdout.buffer.flush()
b64 = lambda data: base64.b64encode(data).decode()
work = tempfile.mkdtemp(prefix='still.')
runs, stopped, runs_lock = {}, set(), threading.Lock()
def run(rid, body, data):
    path = os.path.join(work, 's' + rid)
    with open(path, 'wb') as handle: handle.write(body)
    # A script that starts with this mark can be stopped, with everything it started, by its name.
    first = body.split(b'\n', 1)[0].decode('utf-8', 'replace')
    name = first[len('#still-stop '):] if first.startswith('#still-stop ') else ''
    try:
        with runs_lock:
            if name and name in stopped: raise RuntimeError('The command was stopped.')
            proc = subprocess.Popen(['sh', path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=bool(name))
            if name: runs[name] = proc
        out, errs = proc.communicate(data)
        send('STILL %s %d %s %s' % (rid, proc.returncode, b64(out), b64(errs)))
    except Exception as error:
        send('STILL %s 127 %s %s' % (rid, '', b64(str(error).encode())))
    finally:
        with runs_lock: runs.pop(name, None)
        try: os.unlink(path)
        except OSError: pass
def stop(name):
    with runs_lock:
        stopped.add(name)
        proc = runs.get(name)
        if proc and proc.returncode is None:
            try: os.killpg(proc.pid, signal.SIGKILL)
            except OSError: pass
terms = {}
def size(fd, cols, rows):
    try: fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
    except OSError: pass
def opened(sid, cols, rows, cwd):
    pid, fd = pty.fork()
    if pid == 0:
        try: os.chdir(os.path.expanduser(cwd) if cwd else os.path.expanduser('~'))
        except OSError: os.chdir(os.path.expanduser('~'))
        env = dict(os.environ, TERM='xterm-256color', COLORTERM='truecolor', TERM_PROGRAM='Still')
        shell = env.get('SHELL') or '/bin/sh'
        try: os.execvpe(shell, [shell, '-l'], env)
        except OSError: os.execvpe('/bin/sh', ['/bin/sh', '-l'], env)
    size(fd, cols, rows)
    terms[sid] = (pid, fd)
def finish(sid):
    pid, fd = terms.pop(sid)
    try: os.close(fd)
    except OSError: pass
    code = 0
    try:
        _, status = os.waitpid(pid, 0)
        code = os.WEXITSTATUS(status) if os.WIFEXITED(status) else 1
    except OSError: pass
    send('STILLT exit %s %d' % (sid, code))
buffer = b''
pending = []
send('STILL READY relay')
while True:
    fds = [0] + [fd for _, fd in terms.values()]
    try: ready, _, _ = select.select(fds, [], [], 30)
    except InterruptedError: continue
    for fd in ready:
        if fd == 0:
            chunk = os.read(0, 65536)
            if not chunk:
                for sid in list(terms): os.kill(terms[sid][0], signal.SIGHUP)
                for name in list(runs): stop(name)
                sys.exit(0)
            buffer += chunk
            while b'\n' in buffer:
                line, buffer = buffer.split(b'\n', 1)
                text = line.decode('utf-8', 'replace')
                if pending or not text.startswith('T '):
                    pending.append(text)
                    if len(pending) == 3:
                        rid, body, data = pending; pending = []
                        threading.Thread(target=run, args=(rid, base64.b64decode(body), base64.b64decode(data) if data else b''), daemon=True).start()
                    continue
                parts = text.split(' ')
                kind, sid = parts[1], parts[2] if len(parts) > 2 else ''
                try:
                    if kind == 'open': opened(sid, int(parts[3]), int(parts[4]), base64.b64decode(parts[5]).decode() if len(parts) > 5 else '')
                    elif kind == 'stop': stop(sid)
                    elif kind == 'in' and sid in terms: os.write(terms[sid][1], base64.b64decode(parts[3]))
                    elif kind == 'resize' and sid in terms: size(terms[sid][1], int(parts[3]), int(parts[4]))
                    elif kind == 'close' and sid in terms: os.kill(terms[sid][0], signal.SIGHUP)
                except Exception as error:
                    if kind == 'open': send('STILLT exit %s 127' % sid)
        else:
            sid = next((key for key, value in terms.items() if value[1] == fd), None)
            if sid is None: continue
            try: data = os.read(fd, 65536)
            except OSError: data = b''
            if data: send('STILLT data %s %s' % (sid, b64(data)))
            else: finish(sid)
"#;

/// Terminals carried over a server's relay connection, by host id.
#[derive(Default)]
pub struct Relays(Mutex<HashMap<String, Relay>>);
#[derive(Clone)]
struct Relay {
    stdin: std::sync::Arc<Mutex<std::process::ChildStdin>>,
    sessions: std::sync::Arc<Mutex<std::collections::HashSet<String>>>,
}

struct Worker {
    child: Tracked,
    stdin: std::sync::Arc<Mutex<std::process::ChildStdin>>,
    replies: std::sync::mpsc::Receiver<String>,
    next: u64,
    _seat: Option<Seat>,
}

/// A running ssh process, also listed in `Workers::live` so quitting can stop it without waiting
/// for whoever is using it. Only ever locked briefly (to poll, kill or reap), never across a request.
struct Tracked {
    id: u64,
    child: std::sync::Arc<Mutex<std::process::Child>>,
}

impl Tracked {
    fn try_wait(&self) -> Option<std::process::ExitStatus> {
        self.child.lock().ok().and_then(|mut child| child.try_wait().ok().flatten())
    }

    /// Stops the process, reaps it and takes it off the list.
    fn end(self, workers: Option<&Workers>) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(workers) = workers {
            workers.untrack(self.id);
        }
    }
}

/// One connection per server (`slots`), plus every ssh process started for them, including
/// one-off commands (`live`). `stopping` is set when the app quits, so nothing new starts.
#[derive(Default)]
pub struct Workers {
    slots: Mutex<HashMap<String, std::sync::Arc<Mutex<Option<Worker>>>>>,
    live: Mutex<HashMap<u64, std::sync::Arc<Mutex<std::process::Child>>>>,
    next: std::sync::atomic::AtomicU64,
    stopping: std::sync::atomic::AtomicBool,
    /// By server: its connection's process, and how often its connection was closed on purpose.
    current: Mutex<HashMap<String, Current>>,
}

#[derive(Default)]
struct Current {
    closings: u64,
    child: Option<std::sync::Arc<Mutex<std::process::Child>>>,
}

impl Workers {
    fn is_stopping(&self) -> bool {
        self.stopping.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Lists a freshly started process. If the app started quitting meanwhile, the process is
    /// stopped at once and None comes back.
    fn track(&self, child: std::process::Child) -> Option<Tracked> {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let child = std::sync::Arc::new(Mutex::new(child));
        let tracked = Tracked { id, child: child.clone() };
        let listed = self.live.lock().map(|mut live| {
            // Checked under the lock that stop_all drains, so no process slips past it.
            if self.is_stopping() { false } else { live.insert(id, child); true }
        });
        if !matches!(listed, Ok(true)) {
            tracked.end(None);
            return None;
        }
        Some(tracked)
    }

    fn untrack(&self, id: u64) {
        if let Ok(mut live) = self.live.lock() {
            live.remove(&id);
        }
    }

    /// How often this server's connection was closed on purpose.
    fn closings(&self, host: &str) -> u64 {
        self.current.lock().ok().and_then(|map| map.get(host).map(|entry| entry.closings)).unwrap_or(0)
    }

    /// Notes a server's new connection. False when it was closed since `closings` gave `before`.
    fn set_current(&self, host: &str, child: &Tracked, before: u64) -> bool {
        let Ok(mut map) = self.current.lock() else { return false };
        let entry = map.entry(host.to_owned()).or_default();
        if entry.closings != before { return false }
        entry.child = Some(child.child.clone());
        true
    }

    /// Stops a server's connection without waiting for the request that is using it.
    fn close_current(&self, host: &str) {
        let child = self.current.lock().ok().and_then(|mut map| {
            let entry = map.entry(host.to_owned()).or_default();
            entry.closings += 1;
            entry.child.take()
        });
        let Some(child) = child else { return };
        if let Ok(mut child) = child.lock() {
            // Reaped by whoever holds it.
            let _ = child.kill();
        };
    }

    /// Kills and reaps every listed ssh process. It never takes a server's slot lock, so it
    /// returns promptly even while a request (or a login prompt) is holding one; that request
    /// then just sees its connection close.
    pub fn stop_all(&self) {
        let children: Vec<_> = self.live.lock().map(|mut live| live.drain().map(|(_, child)| child).collect()).unwrap_or_default();
        for child in children {
            if let Ok(mut child) = child.lock() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    /// For the app quitting: refuse new ssh processes, then stop the running ones.
    pub fn shut_down(&self) {
        if let Ok(_live) = self.live.lock() {
            self.stopping.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.stop_all();
    }
}

fn worker_slot(app: &AppHandle, id: &str) -> Option<std::sync::Arc<Mutex<Option<Worker>>>> {
    let state = app.try_state::<Workers>()?;
    let mut map = state.slots.lock().ok()?;
    Some(map.entry(id.to_owned()).or_default().clone())
}

/// Stops Still's SSH helpers: the per-server connections and one-off commands, the relays riding
/// on them, and the prompt relay (cancelling any prompt on screen). With `quitting`, nothing new
/// may start afterwards. Never waits for a busy connection or a login in progress.
fn stop_helpers(app: &AppHandle, quitting: bool) {
    if let Some(workers) = app.try_state::<Workers>() {
        if quitting { workers.shut_down() } else { workers.stop_all() }
    }
    if let Some(relays) = app.try_state::<Relays>() {
        if let Ok(mut map) = relays.0.lock() { map.clear(); }
    }
    if let Some(prompts) = app.try_state::<Prompts>() {
        prompts.shut_down();
    }
    // Last, so that nothing above is still opening one.
    if let Some(sharing) = app.try_state::<Sharing>() {
        sharing.close_all(quitting);
    }
}

/// Called when the whole app quits (`RunEvent::Exit`).
pub fn shut_down(app: &AppHandle) {
    stop_helpers(app, true);
}

/// The same before an update, but new connections are still allowed: if installing fails, Still keeps
/// working as before.
pub fn before_update(app: &AppHandle) {
    stop_helpers(app, false);
}

const CLOSED: &str = "The connection to this server was closed.";

/// Why a server's connection couldn't be started.
enum NotStarted {
    /// Signing in or connecting failed: trying again right away wouldn't help.
    Failed(Failed),
    /// The connection works, but not for this: use one-off commands.
    Unavailable,
    /// The server gave up while the person compared its key, which is known now.
    KeyTookLong,
}

/// `before`: `Workers::closings` when the request came. If the connection is closed on purpose while
/// it starts, it isn't started again.
fn start_worker(app: &AppHandle, host: &SshHost, before: u64) -> std::result::Result<Worker, NotStarted> {
    // With a terminal, OpenSSH sends each keystroke and each echo at once (TCP_NODELAY and
    // low-delay QoS); without one it may hold small packets back, which makes terminals riding
    // on this connection feel slow. The remote end switches the terminal to raw bytes first.
    let first = match start_worker_mode(app, host, true, before) {
        Err(NotStarted::KeyTookLong) => start_worker_mode(app, host, true, before),
        other => other,
    };
    match first {
        Err(NotStarted::Unavailable) => start_worker_mode(app, host, false, before),
        other => other,
    }
}

fn start_worker_mode(app: &AppHandle, host: &SshHost, tty: bool, before: u64) -> std::result::Result<Worker, NotStarted> {
    let failed = |message: String| NotStarted::Failed(Failed::connection(message));
    let workers = app.try_state::<Workers>().ok_or(NotStarted::Unavailable)?;
    if workers.is_stopping() {
        return Err(NotStarted::Unavailable);
    }
    let link = shared_link(app, host).map_err(failed)?;
    let mut cmd: Command = command(program(), &std::env::temp_dir());
    let launch = format!("{}if command -v python3 >/dev/null 2>&1; then exec python3 -u -c {}; else exec sh -c {}; fi", if tty { "stty raw -echo -opost 2>/dev/null; " } else { "" }, quote(RELAY_PY), quote(WORKER_LOOP));
    cmd.args(&link.args).arg(if tty { "-tt" } else { "-T" }).arg("--").arg(destination(host)).arg(format!("sh -c {}", quote(&launch)));
    let attempt = use_prompts(app, &mut cmd, host);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|error| failed(not_spawned(error)))?;
    let stdin = std::sync::Arc::new(Mutex::new(child.stdin.take().unwrap()));
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let Some(child) = workers.track(child) else { return Err(NotStarted::Unavailable) };
    if !workers.set_current(&host.id, &child, before) {
        end_attempt(app, &attempt);
        child.end(Some(&workers));
        return Err(failed(CLOSED.into()));
    }
    let sessions: std::sync::Arc<Mutex<std::collections::HashSet<String>>> = Default::default();
    let terminal_app = app.clone();
    let open_sessions = sessions.clone();
    let (sender, replies) = std::sync::mpsc::channel::<String>();
    thread::spawn(move || {
        use base64::Engine;
        use std::io::BufRead;
        for line in std::io::BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            // A terminal that kept its line endings adds \r; the protocol doesn't use it.
            let line = line.trim_end_matches('\r').to_owned();
            // Terminal traffic from the relay goes straight to the terminal in the window.
            if let Some(rest) = line.strip_prefix("STILLT ") {
                let mut parts = rest.splitn(3, ' ');
                let (kind, id, value) = (parts.next().unwrap_or(""), parts.next().unwrap_or("").to_owned(), parts.next().unwrap_or(""));
                if kind == "data" {
                    let bytes = base64::engine::general_purpose::STANDARD.decode(value.trim()).unwrap_or_default();
                    terminal_app.state::<crate::terminal::TerminalState>().relayed(&id, bytes);
                } else if kind == "exit" {
                    if let Ok(mut open) = open_sessions.lock() { open.remove(&id); }
                    terminal_app.state::<crate::terminal::TerminalState>().ended(&id, value.trim().parse().ok());
                }
                continue;
            }
            // Anything a login script prints is ignored; only protocol lines count.
            if line.starts_with("STILL ") && sender.send(line).is_err() {
                break;
            }
        }
        // The connection ended: close the terminals that were riding on it.
        let ids: Vec<String> = open_sessions.lock().map(|open| open.iter().cloned().collect()).unwrap_or_default();
        for id in ids {
            terminal_app.state::<crate::terminal::TerminalState>().ended(&id, None);
        }
    });
    let errors = std::sync::Arc::new(Mutex::new(String::new()));
    let sink = errors.clone();
    thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        while let Ok(count) = stderr.read(&mut buffer) {
            if count == 0 { break }
            if let Ok(mut text) = sink.lock() {
                text.push_str(&String::from_utf8_lossy(&buffer[..count]));
                if text.len() > 16000 { let cut = text.len() - 8000; text.drain(..cut); }
            }
        }
    });
    // Wait for the shell loop to start. While someone is typing a password or code, keep waiting.
    let started = Instant::now();
    let mut relay = false;
    let mut timed_out = false;
    let ready = loop {
        match replies.recv_timeout(Duration::from_millis(400)) {
            Ok(line) if line == "STILL READY" => break true,
            Ok(line) if line == "STILL READY relay" => { relay = true; break true }
            Ok(_) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break false,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                timed_out = (started.elapsed() > Duration::from_secs(30) && !prompting(app, &attempt)) || started.elapsed() > Duration::from_secs(330);
                if timed_out || child.try_wait().is_some() {
                    break false;
                }
            }
        }
    };
    if ready {
        if let Some(relays) = app.try_state::<Relays>() {
            if let Ok(mut map) = relays.0.lock() {
                if relay { map.insert(host.id.clone(), Relay { stdin: stdin.clone(), sessions }); } else { map.remove(&host.id); }
            }
        }
        return Ok(Worker { child, stdin, replies, next: 1, _seat: link.seat });
    }
    let was_cancelled = cancelled(app, &attempt);
    let accepted_key = accepted_key(app, &attempt);
    end_attempt(app, &attempt);
    child.end(Some(&workers));
    if workers.closings(&host.id) != before {
        return Err(failed(CLOSED.into()));
    }
    let stderr = errors.lock().map(|text| text.clone()).unwrap_or_default();
    if accepted_key && !was_cancelled && !workers.is_stopping() && cause_is_waiting(&stderr, started.elapsed()) {
        Err(NotStarted::KeyTookLong)
    } else if was_cancelled {
        Err(failed("Login cancelled.".into()))
    } else if workers.is_stopping() {
        Err(NotStarted::Unavailable)
    } else if attempt.is_none() && stderr.contains("Permission denied") {
        Err(failed(NO_RELAY.into()))
    } else if !ask::can_ask() && (timed_out || stderr.trim() == "Host key verification failed.") {
        Err(failed("The server didn't let Still in. If it is new to this computer or needs a password, Still can only ask you about that with OpenSSH 8.4 or newer. Update OpenSSH and try again.".into()))
    } else if timed_out && link.proxied {
        Err(failed("The server took too long to answer through the jump host.".into()))
    } else if no_terminal(&stderr) {
        Err(NotStarted::Unavailable)
    } else {
        Err(NotStarted::Failed(explain(&stderr)))
    }
}

/// A server ends a sign-in that takes too long, usually after two minutes. ssh says no more than that
/// the connection closed.
fn cause_is_waiting(stderr: &str, took: Duration) -> bool {
    took > Duration::from_secs(30) && !explain(stderr).message.contains("didn't accept") && ["closed", "reset", "Broken pipe", "timed out", "disconnect"].iter().any(|word| stderr.contains(word))
}

fn not_spawned(error: std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "The ssh command was not found. Install OpenSSH and try again.".to_string(),
        _ => err(error),
    }
}

fn ask_worker(worker: &mut Worker, script: &str, input: Option<&[u8]>, timeout: u64) -> std::result::Result<std::result::Result<Vec<u8>, String>, String> {
    use base64::Engine;
    let engine = base64::engine::general_purpose::STANDARD;
    let id = worker.next;
    worker.next += 1;
    let request = format!("{id}\n{}\n{}\n", engine.encode(script), input.map(|bytes| engine.encode(bytes)).unwrap_or_default());
    {
        let mut stdin = worker.stdin.lock().map_err(|error| error.to_string())?;
        stdin.write_all(request.as_bytes()).and_then(|_| stdin.flush()).map_err(|error| error.to_string())?;
    }
    let deadline = Instant::now() + Duration::from_secs(timeout);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("timeout".into());
        }
        let line = worker.replies.recv_timeout(left).map_err(|error| error.to_string())?;
        let mut parts = line.splitn(5, ' ');
        let (_, got, code, out, errs) = (parts.next(), parts.next(), parts.next(), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if got != Some(&id.to_string()) {
            continue; // a late reply to a request that already timed out
        }
        let out = engine.decode(out.trim()).unwrap_or_default();
        let errs = String::from_utf8_lossy(&engine.decode(errs.trim()).unwrap_or_default()).into_owned();
        return Ok(if code == Some("0") {
            Ok(out)
        } else {
            Err(errs.lines().rfind(|line| !line.trim().is_empty()).unwrap_or("The remote command failed.").trim().to_owned())
        });
    }
}

/// Run a short script on the server and return its standard output.
pub(crate) fn exec(app: &AppHandle, host: &SshHost, script: &str, input: Option<Vec<u8>>, timeout: u64) -> Result<Vec<u8>> {
    exec_or(app, host, script, input, timeout).map_err(|failed| failed.message)
}

fn exec_or(app: &AppHandle, host: &SshHost, script: &str, input: Option<Vec<u8>>, timeout: u64) -> std::result::Result<Vec<u8>, Failed> {
    let closings = || app.try_state::<Workers>().map(|workers| workers.closings(&host.id)).unwrap_or(0);
    let before = closings();
    if let Some(slot) = worker_slot(app, &host.id) {
        let mut guard = slot.lock().map_err(|error| Failed::command(err(error)))?;
        for _ in 0..2 {
            if closings() != before {
                // Removed or signed out meanwhile: don't sign in again behind the person's back.
                return Err(Failed::connection(CLOSED));
            }
            if guard.is_none() {
                match start_worker(app, host, before) {
                    Ok(worker) => *guard = Some(worker),
                    Err(NotStarted::Failed(failed)) => return Err(failed),
                    Err(NotStarted::Unavailable) => break,
                    Err(NotStarted::KeyTookLong) => return Err(Failed::connection("The server stopped waiting. Try again.")),
                }
            }
            let worker = guard.as_mut().unwrap();
            match ask_worker(worker, script, input.as_deref(), timeout) {
                Ok(result) => return result.map_err(Failed::command),
                Err(reason) => {
                    // The connection broke (or hung): drop it and try once more on a new one.
                    if let Some(dead) = guard.take() {
                        dead.child.end(app.try_state::<Workers>().as_deref());
                    }
                    if reason == "timeout" {
                        return Err(Failed::command("The server took too long to answer."));
                    }
                }
            }
        }
    }
    if closings() != before {
        return Err(Failed::connection(CLOSED));
    }
    exec_once(app, host, script, input, timeout, before)
}

/// Forget a server's connection (after a password change or when it is removed).
pub fn drop_worker(app: &AppHandle, id: &str) {
    if let Some(relays) = app.try_state::<Relays>() {
        if let Ok(mut map) = relays.0.lock() { map.remove(id); }
    }
    if let Some(workers) = app.try_state::<Workers>() {
        workers.close_current(id);
    }
    if let Some(slot) = worker_slot(app, id) {
        if let Ok(mut guard) = slot.lock() {
            if let Some(worker) = guard.take() {
                worker.child.end(app.try_state::<Workers>().as_deref());
            }
        }
    }
}

/// Run a short script on the server with a one-off ssh command.
fn exec_once(app: &AppHandle, host: &SshHost, script: &str, input: Option<Vec<u8>>, timeout: u64, before: u64) -> std::result::Result<Vec<u8>, Failed> {
    let closing = || Failed::connection("Still is closing.");
    let workers = app.try_state::<Workers>().ok_or_else(closing)?;
    if workers.is_stopping() {
        return Err(closing());
    }
    let link = shared_link(app, host).map_err(Failed::connection)?;
    let mut cmd: Command = command(program(), &std::env::temp_dir());
    cmd.args(&link.args).arg("--").arg(destination(host)).arg(script);
    let attempt = use_prompts(app, &mut cmd, host);
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|error| Failed::connection(not_spawned(error)))?;
    if let (Some(mut stdin), Some(bytes)) = (child.stdin.take(), input) {
        thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let Some(child) = workers.track(child) else { return Err(closing()) };
    let out = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let errors = thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let status = loop {
        if let Some(status) = child.try_wait() {
            break status;
        }
        let closed = workers.closings(&host.id) != before;
        if closed || workers.is_stopping() || (Instant::now() > deadline && !prompting(app, &attempt)) {
            end_attempt(app, &attempt);
            let stopping = workers.is_stopping();
            child.end(Some(&workers));
            return Err(if stopping { closing() } else if closed { Failed::connection(CLOSED) } else { Failed::command("The server took too long to answer.") });
        }
        thread::sleep(Duration::from_millis(15));
    };
    child.end(Some(&workers));
    let was_cancelled = cancelled(app, &attempt);
    end_attempt(app, &attempt);
    let bytes = out.join().unwrap_or_default();
    let stderr = errors.join().unwrap_or_default();
    match status.code() {
        Some(0) => Ok(bytes),
        Some(255) if was_cancelled => Err(Failed::connection("Login cancelled.")),
        Some(255) if attempt.is_none() && stderr.contains("Permission denied") => Err(Failed::connection(NO_RELAY)),
        Some(255) => Err(explain(&stderr)),
        _ => Err(Failed::command(stderr.lines().rfind(|line| !line.trim().is_empty()).unwrap_or("The remote command failed.").trim())),
    }
}

pub(crate) fn remote_path(root: &str, path: &str) -> Result<String> {
    if path.is_empty() {
        return Ok(root.to_owned());
    }
    if path.starts_with('/') || path.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
        return Err("Expected a path inside the remote folder.".into());
    }
    Ok(if root == "/" { format!("/{path}") } else { format!("{}/{path}", root.trim_end_matches('/')) })
}

async fn blocking<T: Send + 'static>(task: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(task).await.map_err(err)?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshOverview {
    saved: Vec<SshHost>,
    imported: Vec<SshHost>,
    client: Option<String>,
}

#[tauri::command]
pub async fn ssh_hosts(app: AppHandle, store: State<'_, Store>) -> Result<SshOverview> {
    let store = store.inner().clone();
    blocking(move || {
        let mut saved = store.read(|config| config.ssh_hosts.clone())?;
        saved.sort_by(|a, b| b.last_used.cmp(&a.last_used).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let client = command(program(), &std::env::temp_dir())
            .arg("-V")
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).trim().to_owned());
        Ok(SshOverview { saved, imported: config_hosts(&app), client })
    })
    .await
}

#[tauri::command]
pub async fn ssh_save_host(app: AppHandle, store: State<'_, Store>, host: SshHost) -> Result<SshHost> {
    let store = store.inner().clone();
    blocking(move || save_host(&app, &store, host)).await
}

fn save_host(app: &AppHandle, store: &Store, mut host: SshHost) -> Result<SshHost> {
    host.source = "saved".into();
    host.host = host.host.trim().to_owned();
    host.name = if host.name.trim().is_empty() { host.host.clone() } else { host.name.trim().to_owned() };
    host.user = host.user.map(|user| user.trim().to_owned()).filter(|user| !user.is_empty());
    host.jump = host.jump.map(|jump| jump.trim().to_owned()).filter(|jump| !jump.is_empty());
    host.identity_file = host.identity_file.map(|path| path.trim().to_owned()).filter(|path| !path.is_empty());
    host.remote_path = host.remote_path.map(|path| path.trim().to_owned()).filter(|path| !path.is_empty());
    host.forwards = host.forwards.into_iter().map(|item| item.trim().to_owned()).filter(|item| !item.is_empty()).collect();
    validate(&host)?;
    if host.id.is_empty() || host.id.starts_with("config:") {
        host.id = format!("host-{}", now());
    }
    let saved = host.clone();
    // Its folders were trusted, and its password typed, for the machine it was.
    let mut moved = false;
    let machine = |host: &SshHost| (host.host.clone(), host.user.clone(), host.port, host.jump.clone());
    if store.read(|config| config.ssh_hosts.iter().any(|item| item.id == host.id && machine(item) != machine(&host)))? {
        crate::trust::forget_host(&host.id)?;
        moved = true;
    }
    store.update(|config| {
        match config.ssh_hosts.iter_mut().find(|item| item.id == host.id) {
            Some(existing) => *existing = host,
            None => config.ssh_hosts.push(host),
        }
        Ok(())
    })?;
    if moved { forget_login(app, &saved.id); }
    Ok(saved)
}

#[tauri::command]
pub async fn ssh_delete_host(app: AppHandle, store: State<'_, Store>, id: String) -> Result<()> {
    let store = store.inner().clone();
    blocking(move || {
        crate::trust::forget_host(&id)?;
        store.update(|config| {
            config.ssh_hosts.retain(|host| host.id != id);
            Ok(())
        })?;
        forget_login(&app, &id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn ssh_test(app: AppHandle, store: State<'_, Store>, id: String) -> Result<String> {
    let host = find_host(&store, &id)?;
    blocking(move || {
        let out = exec(&app, &host, "printf '%s@%s · ' \"$(id -un 2>/dev/null || whoami)\" \"$(hostname)\"; uname -sr 2>/dev/null || echo connected", None, 20)?;
        Ok(String::from_utf8_lossy(&out).trim().to_owned())
    })
    .await
}

#[tauri::command]
pub async fn ssh_resolve(app: AppHandle, store: State<'_, Store>, id: String, path: String) -> Result<String> {
    let host = find_host(&store, &id)?;
    touch(&store, &id);
    blocking(move || {
        let out = exec(&app, &host, &format!("cd {} && pwd", cd_target(&path)), None, 25)?;
        let resolved = String::from_utf8_lossy(&out).lines().last().unwrap_or("").trim().to_owned();
        if !resolved.starts_with('/') {
            return Err("Remote folders need a POSIX shell (Linux, macOS, or BSD) on the server.".into());
        }
        Ok(resolved)
    })
    .await
}

#[derive(Serialize)]
pub struct RemoteListing {
    path: String,
    home: String,
    entries: Vec<RemoteEntry>,
}

/// Connects (if needed) and lists one folder on the server, for picking a folder to open.
/// `~` and `~/…` are expanded on the server; `..` is allowed so the user can walk up.
#[tauri::command]
pub async fn ssh_browse(app: AppHandle, store: State<'_, Store>, id: String, path: String) -> Result<RemoteListing> {
    let host = find_host(&store, &id)?;
    touch(&store, &id);
    blocking(move || {
        let script = format!(
            "cd {} 2>/dev/null || {{ echo 'STILL-NO-DIR' >&2; exit 3; }}; printf '%s\\n%s\\n' \"$(pwd)\" \"$HOME\"; LC_ALL=C ls -1Ap 2>/dev/null",
            cd_target(&path)
        );
        let out = exec(&app, &host, &script, None, 25).map_err(|error| {
            if error.contains("STILL-NO-DIR") { format!("{path} is not a folder you can open.") } else { error }
        })?;
        let text = String::from_utf8_lossy(&out);
        let mut lines = text.lines();
        let path = lines.next().unwrap_or("").trim().to_owned();
        let home = lines.next().unwrap_or("").trim().to_owned();
        if !path.starts_with('/') {
            return Err("Remote folders need a POSIX shell (Linux, macOS, or BSD) on the server.".into());
        }
        let mut entries: Vec<RemoteEntry> = lines
            .filter(|line| !line.is_empty() && *line != "./" && *line != "../")
            .map(|line| {
                let directory = line.ends_with('/');
                let name = line.trim_end_matches('/').to_owned();
                let full = if path == "/" { format!("/{name}") } else { format!("{path}/{name}") };
                RemoteEntry { name, path: full, directory }
            })
            .collect();
        entries.sort_by_cached_key(|entry| (!entry.directory, entry.name.starts_with('.'), entry.name.to_lowercase()));
        Ok(RemoteListing { path, home, entries })
    })
    .await
}

#[derive(Serialize)]
pub struct RemoteEntry {
    name: String,
    path: String,
    directory: bool,
}

#[tauri::command]
pub async fn ssh_list(app: AppHandle, store: State<'_, Store>, id: String, root: String, path: String) -> Result<Vec<RemoteEntry>> {
    let host = find_host(&store, &id)?;
    blocking(move || {
        // The folder is resolved on the server and must be inside the project (remote_fs.rs).
        let out = crate::remote_fs::list(&crate::remote_fs::Ssh { app: &app, host: &host }, &root, &path)?;
        let mut entries: Vec<RemoteEntry> = String::from_utf8_lossy(&out)
            .lines()
            .filter(|line| !line.is_empty() && *line != "./" && *line != "../" && *line != ".git/")
            .map(|line| {
                let directory = line.ends_with('/');
                let name = line.trim_end_matches('/').to_owned();
                let path = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
                RemoteEntry { name, path, directory }
            })
            .collect();
        entries.sort_by_cached_key(|entry| (!entry.directory, entry.name.to_lowercase()));
        Ok(entries)
    })
    .await
}

#[tauri::command]
pub async fn ssh_files(app: AppHandle, store: State<'_, Store>, id: String, root: String) -> Result<Vec<RemoteEntry>> {
    let host = find_host(&store, &id)?;
    blocking(move || Ok(files_remote(&crate::remote_fs::Ssh { app: &app, host: &host }, &root)?.into_iter().map(|path| RemoteEntry { name: path.rsplit('/').next().unwrap_or(&path).into(), path, directory: false }).collect())).await
}

/// More of the project's files: `limit` of them after the first `skip`, and whether there are still more.
#[tauri::command]
pub async fn ssh_find_files(app: AppHandle, store: State<'_, Store>, id: String, root: String, skip: usize, limit: usize) -> Result<(Vec<String>, bool)> {
    let host = find_host(&store, &id)?;
    blocking(move || find_remote(&crate::remote_fs::Ssh { app: &app, host: &host }, &root, skip, limit)).await
}

/// The project's first files (names only; `find` doesn't follow links).
pub(crate) fn files_remote(runner: &dyn crate::remote_fs::Runner, root: &str) -> Result<Vec<String>> {
    Ok(find_remote(runner, root, 0, crate::workspace::LISTED)?.0)
}

pub(crate) fn find_remote(runner: &dyn crate::remote_fs::Runner, root: &str, skip: usize, limit: usize) -> Result<(Vec<String>, bool)> {
    let script = format!(
        // `target` is also an ordinary name: only a build's is left out, as in workspace.rs.
        "cd -- {} && find . \\( -name .git -o -name node_modules -o -name .venv -o -name __pycache__ -o -name target -type d -exec sh -c 'for f in \"$1/CACHEDIR.TAG\" \"${{1%/*}}/Cargo.toml\" \"${{1%/*}}/pom.xml\" \"${{1%/*}}/build.sbt\"; do [ -e \"$f\" ] && exit 0; done; exit 1' sh {{}} \\; \\) -prune -o -type f -print 2>/dev/null | tail -n +{} | head -n {}",
        quote(root), skip + 1, limit + 1
    );
    let out = runner.run(&script, None, 60)?;
    let text = String::from_utf8_lossy(&out);
    let more = text.lines().count() > limit;
    Ok((text.lines().take(limit).filter_map(|line| line.strip_prefix("./")).map(str::to_owned).collect(), more))
}

#[tauri::command]
pub async fn ssh_read(app: AppHandle, store: State<'_, Store>, id: String, root: String, path: String) -> Result<String> {
    let host = find_host(&store, &id)?;
    blocking(move || read_remote(&app, &host, &root, &path)).await
}

/// Reads a remote text file inside the project, resolved on the server (remote_fs.rs).
pub(crate) fn read_remote(app: &AppHandle, host: &SshHost, root: &str, path: &str) -> Result<String> {
    let (bytes, _) = crate::remote_fs::read(&crate::remote_fs::Ssh { app, host }, root, path, false, None)?;
    Ok(crate::encoding::decode(bytes)?.0)
}

/// Saves a remote text file only if the server still has `previous`: in place, with a protected backup
/// (remote_fs.rs).
#[tauri::command]
pub async fn ssh_write(app: AppHandle, store: State<'_, Store>, id: String, root: String, path: String, contents: String, previous: String) -> Result<()> {
    let host = find_host(&store, &id)?;
    blocking(move || crate::remote_fs::save(&crate::remote_fs::Ssh { app: &app, host: &host }, &root, &path, &contents, &previous)).await
}

/// Looks at open remote files, to notice changes made on the server.
#[tauri::command]
pub async fn ssh_stamps(app: AppHandle, store: State<'_, Store>, id: String, root: String, paths: Vec<String>) -> Result<Vec<crate::workspace::Stamp>> {
    let host = find_host(&store, &id)?;
    blocking(move || {
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        crate::remote_fs::stamps(&crate::remote_fs::Ssh { app: &app, host: &host }, &root, &paths)
    })
    .await
}

#[tauri::command]
pub async fn ssh_fs(
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    root: String,
    op: String,
    path: String,
    target: Option<String>,
) -> Result<()> {
    let host = find_host(&store, &id)?;
    blocking(move || {
        if path.is_empty() {
            return Err("Expected a path inside the remote folder.".into());
        }
        if !matches!(op.as_str(), "mkdir" | "touch" | "rename" | "copy" | "delete") {
            return Err("Unknown remote file operation.".into());
        }
        // Every parent is resolved on the server and must be inside the project (remote_fs.rs).
        crate::remote_fs::file_op(&crate::remote_fs::Ssh { app: &app, host: &host }, &root, &op, &path, target.as_deref().filter(|_| matches!(op.as_str(), "rename" | "copy")))
    })
    .await
}

#[derive(Serialize)]
pub struct RemoteMatch {
    pub(crate) path: String,
    pub(crate) line: usize,
    column: usize,
    pub(crate) preview: String,
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn ssh_search(
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    root: String,
    query: String,
    regex: bool,
    case_sensitive: bool,
    whole_word: bool,
    folder: Option<String>,
) -> Result<serde_json::Value> {
    let host = find_host(&store, &id)?;
    blocking(move || {
        let runner = crate::remote_fs::Ssh { app: &app, host: &host };
        let (found, truncated) = search_remote(&runner, &root, folder.as_deref().filter(|folder| !folder.is_empty()), &query, regex, case_sensitive, whole_word, &[])?;
        let matches: Vec<RemoteMatch> = found.into_iter().map(|(item, _)| item).collect();
        let files = matches.iter().map(|item| item.path.as_str()).collect::<std::collections::HashSet<_>>().len();
        Ok(serde_json::json!({ "matches": matches, "files": files, "truncated": truncated }))
    })
    .await
}

/// Searches a remote folder with grep, then resolves every matching file on the server and keeps
/// only those inside the project (each with its resolved project-relative path, so agent.rs can
/// also drop sensitive ones). `excludes` are extra grep excludes (the agent passes the sensitive ones).
#[allow(clippy::too_many_arguments)]
pub(crate) fn search_remote(runner: &dyn crate::remote_fs::Runner, root: &str, folder: Option<&str>, query: &str, regex: bool, case_sensitive: bool, whole_word: bool, excludes: &[String]) -> Result<(Vec<(RemoteMatch, String)>, bool)> {
    let out = crate::remote_fs::grep(runner, root, folder, query, regex, case_sensitive, whole_word, excludes)?;
    let text = String::from_utf8_lossy(&out);
    let mut matches = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("./") else { continue };
        let mut parts = rest.splitn(3, ':');
        let (Some(path), Some(number), Some(preview)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let Ok(number) = number.parse() else { continue };
        let column = if case_sensitive { preview.find(query) } else { preview.to_lowercase().find(&query.to_lowercase()) }.map(|at| preview[..at].chars().count() + 1).unwrap_or(1);
        matches.push(RemoteMatch { path: path.into(), line: number, column, preview: preview.chars().take(240).collect() });
    }
    let truncated = matches.len() > 2000;
    matches.truncate(2000);
    let mut paths: Vec<&str> = matches.iter().map(|item| item.path.as_str()).collect();
    paths.sort_unstable();
    paths.dedup();
    if paths.is_empty() {
        return Ok((Vec::new(), truncated));
    }
    // One round trip; any path that is outside, unresolved or not a regular file is dropped, and if
    // the batch fails, every match is dropped.
    let places = crate::remote_fs::resolve_many(runner, root, &paths).unwrap_or_default();
    let mut resolved = std::collections::HashMap::new();
    for (path, place) in paths.iter().zip(places) {
        if let crate::remote_fs::Place::File(found) = place {
            resolved.insert(path.to_string(), found.rel);
        }
    }
    Ok((matches.into_iter().filter_map(|item| resolved.get(&item.path).cloned().map(|rel| (item, rel))).collect(), truncated))
}

#[tauri::command(async)] // off the window's thread: it asks ssh for its settings
#[allow(clippy::too_many_arguments)]
pub fn ssh_run(
    app: AppHandle,
    store: State<Store>,
    jobs: State<Jobs>,
    id: String,
    host_id: String,
    root: String,
    path: String,
    args: Option<String>,
    env_token: String,
    legacy_proof: Option<String>,
) -> Result<()> {
    let host = find_host(&store, &host_id)?;
    crate::trust::require_remote(&host_id, &root)?;
    let full = remote_path(&root, &path)?;
    let args = parse_args(args)?;
    let target = crate::run_env::FileRef {
        root: root.clone(),
        host_id: Some(host_id.clone()),
        path: path.clone(),
    };
    let permit = crate::run_env::launch::redeem_for(
        &app,
        &env_token,
        legacy_proof.as_deref(),
        &target,
        crate::run_env::launch::Op::Run,
        "ssh",
    )?;
    let (pins, seat) = pinned(&app, &host_id, permit.target_digest())?;
    let extension = path.rsplit_once('.').map(|(_, ext)| ext.to_lowercase()).unwrap_or_default();
    let runner = match extension.as_str() {
        "py" => "python3 -u",
        "js" | "mjs" | "cjs" => "node",
        "sh" | "bash" => "bash",
        "java" => "java",
        "go" => "go run",
        "rb" => "ruby",
        _ => return Err("Remote run supports Python, JavaScript, shell, Java, Go, and Ruby files.".into()),
    };
    let mut ssh_args = own_args(&host)?;
    ssh_args.extend(pins);
    ssh_args.push("--".into());
    ssh_args.push(destination(&host));
    let quoted_args: String = args.iter().map(|arg| format!(" {}", quote(arg))).collect();
    let label = format!("$ ssh {} {runner} {path}{}\n", host.name, quoted_args);
    let prompts_app = app.clone();
    jobs.start(app, id, true, move |job| {
        let _seat = seat;
        job.use_permit(permit, None);
        job.emit("command", label);
        // The variables go on the remote command line (documented); the permit checks the spawn.
        let prefix = job
            .with_permit(|text, dotenv| env_prefix(Some(text), dotenv))
            .unwrap_or_default();
        let mut cmd = command(program(), &std::env::temp_dir());
        let remote = joined(&[
            "cd -- ",
            &quote(&root),
            " && ",
            &prefix,
            runner,
            " ",
            &quote(&full),
            &quoted_args,
        ]);
        drop(prefix);
        cmd.args(&ssh_args).arg(remote.as_str());
        drop(remote);
        use_prompts(&prompts_app, &mut cmd, &host);
        let (code, _) = job.run_last(&mut cmd, false)?;
        Ok((code, Vec::new()))
    })
}

/// Runs a shell command in the remote project folder (only after the person approved it in the chat).
#[tauri::command]
pub async fn ssh_command(app: AppHandle, store: State<'_, Store>, id: String, root: String, command_line: String, stop_id: Option<String>) -> Result<String> {
    let host = find_host(&store, &id)?;
    crate::trust::require_remote(&id, &root)?;
    blocking(move || {
        // The name goes into the script's first line, so it can only be a plain word.
        let name = stop_id.filter(|name| is_plain(name));
        let listed = COMMANDS.add(name.clone());
        let mark = name.map(|name| format!("#still-stop {name}\n")).unwrap_or_default();
        let script = format!("{mark}cd -- {} && {{ {}\n}} 2>&1; echo \"[exit $?]\"", quote(&root), command_line);
        if listed.stopped() {
            return Err("The command was stopped.".into());
        }
        let out = exec(&app, &host, &script, None, 300);
        if listed.stopped() {
            return Err("The command was stopped.".into());
        }
        Ok(String::from_utf8_lossy(&out?).into_owned())
    })
    .await
}

/// The assistant's commands running on servers.
static COMMANDS: crate::ai::Running = crate::ai::Running::new();

fn is_plain(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|char| char.is_ascii_alphanumeric() || char == '-')
}

/// Stops one of the assistant's commands on a server and everything it started (Stop in the chat). It
/// goes over the connection the command runs on, which the command itself keeps busy for everything
/// else. That needs python3 on the server; without it the command runs on until it ends.
#[tauri::command]
pub async fn ssh_stop_command(app: AppHandle, id: String, stop_id: String) -> Result<()> {
    if !is_plain(&stop_id) {
        return Err("That isn't a command of the assistant.".into());
    }
    blocking(move || {
        COMMANDS.stop(&stop_id, || {
            let relay = app.try_state::<Relays>().and_then(|relays| relays.0.lock().ok().and_then(|map| map.get(&id).cloned()));
            if let Some(relay) = relay {
                let _ = relay_send(&relay, &format!("T stop {stop_id}"));
            }
        });
        Ok(())
    })
    .await
}

// ---- Terminals over the relay -------------------------------------------------------

fn relay_send(relay: &Relay, line: &str) -> Result<()> {
    let mut stdin = relay.stdin.lock().map_err(err)?;
    stdin.write_all(line.as_bytes()).and_then(|_| stdin.write_all(b"\n")).and_then(|_| stdin.flush()).map_err(err)
}

/// Keystrokes for one relay terminal.
pub struct RelayWriter { relay: Relay, id: String }
impl Write for RelayWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        use base64::Engine;
        relay_send(&self.relay, &format!("T in {} {}", self.id, base64::engine::general_purpose::STANDARD.encode(buffer))).map_err(std::io::Error::other)?;
        Ok(buffer.len())
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

pub struct RelayTerminal {
    pub writer: RelayWriter,
    pub resize: Box<dyn Fn(u16, u16) -> Result<()> + Send>,
    pub close: Box<dyn FnMut() + Send>,
}

/// Opens a terminal on the server over the connection that is already signed in (starting it,
/// and signing in, if needed). Fails without `connection` when a plain ssh terminal may still work,
/// for example because the server has no python3.
pub fn relay_terminal(app: &AppHandle, store: &Store, host_id: &str, id: &str, cols: u16, rows: u16, path: Option<&str>) -> std::result::Result<RelayTerminal, Failed> {
    use base64::Engine;
    let host = find_host(store, host_id).map_err(Failed::connection)?;
    let existing = || app.try_state::<Relays>().and_then(|relays| relays.0.lock().ok().and_then(|map| map.get(host_id).cloned()));
    let relay = match existing() {
        Some(relay) => relay,
        None => {
            // Start (and sign in to) the connection with a harmless request.
            exec_or(app, &host, "true", None, 30)?;
            existing().ok_or_else(|| Failed::command("The server has no python3."))?
        }
    };
    relay.sessions.lock().map_err(|error| Failed::command(err(error)))?.insert(id.to_owned());
    let start = path.or(host.remote_path.as_deref()).unwrap_or("");
    relay_send(&relay, &format!("T open {id} {} {} {}", cols.max(2), rows.max(2), base64::engine::general_purpose::STANDARD.encode(start))).map_err(Failed::command)?;
    let (resize_relay, close_relay) = (relay.clone(), relay.clone());
    let (resize_id, close_id) = (id.to_owned(), id.to_owned());
    Ok(RelayTerminal {
        writer: RelayWriter { relay, id: id.to_owned() },
        resize: Box::new(move |cols, rows| relay_send(&resize_relay, &format!("T resize {resize_id} {} {}", cols.max(2), rows.max(2)))),
        close: Box::new(move || { let _ = relay_send(&close_relay, &format!("T close {close_id}")); }),
    })
}

/// Login prompts for an interactive ssh in a terminal go through the app too, so a saved
/// password is filled in for you.
/// If the relay isn't available these settings refuse every prompt (see `use_prompts`), as for
/// every other SSH command.
pub fn prompt_env(app: &AppHandle, host: &SshHost) -> Vec<(String, String)> {
    let mut probe = Command::new("ssh");
    use_prompts(app, &mut probe, host);
    probe.get_envs().filter_map(|(key, value)| Some((key.to_string_lossy().into_owned(), value?.to_string_lossy().into_owned()))).collect()
}

// ---- Debugging Python on the server --------------------------------------------------

/// Runs a Python file on the server under Still's debugger. The driver is the same one used
/// locally; over SSH its messages travel as marked lines on stderr and its commands as marked
/// lines on stdin, so no port needs forwarding.
#[tauri::command(async)] // off the window's thread: it asks ssh for its settings
#[allow(clippy::too_many_arguments)]
pub fn ssh_debug_start(
    app: AppHandle,
    store: State<Store>,
    jobs: State<Jobs>,
    id: String,
    host_id: String,
    root: String,
    path: String,
    breakpoints: Vec<serde_json::Value>,
    watches: Vec<String>,
    stop_on_entry: bool,
    args: Option<String>,
    pause_on: Option<String>,
    env_token: String,
    legacy_proof: Option<String>,
) -> Result<()> {
    use base64::Engine;
    let debugger = crate::run_env::launch::debugger_for(&path)
        .ok_or("Debugging on a server works with Python and Java files.")?;
    let host = find_host(&store, &host_id)?;
    crate::trust::require_remote(&host_id, &root)?;
    let full = remote_path(&root, &path)?;
    let args = parse_args(args)?;
    let target = crate::run_env::FileRef {
        root: root.clone(),
        host_id: Some(host_id.clone()),
        path: path.clone(),
    };
    let permit = crate::run_env::launch::redeem_for(
        &app,
        &env_token,
        legacy_proof.as_deref(),
        &target,
        crate::run_env::launch::Op::Debug(debugger),
        "ssh",
    )?;
    let (pins, seat) = pinned(&app, &host_id, permit.target_digest())?;
    if path.ends_with(".java") {
        let setup = serde_json::json!({ "breakpoints": breakpoints, "watches": watches, "stopOnEntry": stop_on_entry, "pauseOn": pause_on.unwrap_or_else(|| "uncaught".into()) });
        let (sender, commands) = std::sync::mpsc::channel::<serde_json::Value>();
        app.state::<crate::debug::Debuggers>().0.lock().map_err(err)?.insert(id.clone(), sender);
        let events = app.clone();
        let session_id = id.clone();
        return jobs.start(app, id, true, move |job| {
            let _seat = seat;
            job.use_permit(permit, None);
            let result = java_debug(
                job,
                &events,
                &host,
                &root,
                &path,
                &args,
                &pins,
                setup,
                commands,
                session_id.clone(),
            );
            if let Ok(mut map) = events.state::<crate::debug::Debuggers>().0.lock() {
                map.remove(&session_id);
            }
            result
        });
    }
    let driver = base64::engine::general_purpose::STANDARD.encode(crate::debug::DRIVER);
    let quoted_args: String = args.iter().map(|arg| format!(" {}", quote(arg))).collect();
    let mut ssh_args = own_args(&host)?;
    ssh_args.extend(pins);
    ssh_args.push("--".into());
    ssh_args.push(destination(&host));
    let remote_tail = format!(
        "STILL_DEBUG_STDIO=1 STILL_DEBUG_ROOT={root} PYTHONIOENCODING=utf-8 python3 -u -c {code} {file}{quoted_args}",
        root = quote(&root),
        code = quote(&format!("import base64;exec(compile(base64.b64decode('{driver}'),'<still-debug>','exec'))")),
        file = quote(&full),
    );
    let setup = serde_json::json!({ "breakpoints": breakpoints, "watches": watches, "stopOnEntry": stop_on_entry, "pauseOn": pause_on.unwrap_or_else(|| "uncaught".into()) });
    let (sender, commands) = std::sync::mpsc::channel::<serde_json::Value>();
    app.state::<crate::debug::Debuggers>().0.lock().map_err(err)?.insert(id.clone(), sender);
    let label = format!("$ ssh {} debug {path}{}\n", host.name, quoted_args);
    let events = app.clone();
    let prompts_app = app.clone();
    let session_id = id.clone();
    jobs.start(app, id, true, move |job| {
        let _seat = seat;
        job.use_permit(permit, None);
        job.emit("command", label);
        let prefix = job
            .with_permit(|text, dotenv| env_prefix(Some(text), dotenv))
            .unwrap_or_default();
        let mut cmd = command(program(), &std::env::temp_dir());
        let remote = joined(&["cd -- ", &quote(&root), " && ", &prefix, &remote_tail]);
        drop(prefix);
        cmd.args(&ssh_args).arg(remote.as_str());
        drop(remote);
        use_prompts(&prompts_app, &mut cmd, &host);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut tree = job.spawn_child(&mut cmd, true)?;
        let slot = job.input_slot();
        if let Ok(mut input) = slot.lock() { *input = tree.child.stdin.take(); }
        let send = |slot: &crate::process::Input, line: String| {
            if let Ok(mut input) = slot.lock() {
                if let Some(stdin) = input.as_mut() { let _ = stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush()); }
            }
        };
        send(&slot, format!("\x1eSTILL {setup}\n"));
        let forward = slot.clone();
        thread::spawn(move || { for command in commands { send(&forward, format!("\x1eSTILL {command}\n")); } });
        let ended = crate::process_tree::supervise(
            tree,
            || job.is_cancelled(),
            || {},
            |stdout| { crate::process::stream(stdout, job, "stdout", false); },
            |mut stderr| {
                let mut buffer = [0u8; 8192];
                let mut pending = String::new();
                let mut bytes = Vec::new();
                let marker = "\x1eSTILL-DEBUG ";
                loop {
                    let size = match stderr.read(&mut buffer) { Ok(0) | Err(_) => break, Ok(size) => size };
                    bytes.extend_from_slice(&buffer[..size]);
                    let end = match std::str::from_utf8(&bytes) { Err(error) if error.error_len().is_none() => error.valid_up_to(), _ => bytes.len() };
                    pending.push_str(&String::from_utf8_lossy(&bytes[..end]));
                    bytes.drain(..end);
                    while let Some(at) = pending.find('\n') {
                        let line: String = pending.drain(..=at).collect();
                        match line.find(marker) {
                            Some(start) => {
                                if start > 0 { job.emit("stderr", line[..start].to_owned()); }
                                if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(line[start + marker.len()..].trim()) {
                                    value["id"] = serde_json::Value::String(session_id.clone());
                                    let _ = events.emit("debug-event", value);
                                }
                            }
                            None => job.emit("stderr", line),
                        }
                    }
                    // Show a prompt without a newline right away, unless it may be the start of a marker.
                    if !pending.is_empty() && !pending.contains('\x1e') { job.emit("stderr", std::mem::take(&mut pending)); }
                }
                if !pending.is_empty() { job.emit("stderr", pending); }
            },
        );
        let code = if ended.stopped { 130 } else { ended.code.unwrap_or(1) };
        if let Ok(mut input) = slot.lock() { input.take(); }
        if let Ok(mut map) = events.state::<crate::debug::Debuggers>().0.lock() { map.remove(&session_id); }
        let _ = events.emit("debug-event", serde_json::json!({ "id": session_id, "event": "ended" }));
        Ok((code, Vec::new()))
    })
}

/// Joins parts into one buffer allocated at its final size (no reallocation, so no stray copy of a
/// part that holds variables); zeroed when dropped.
fn joined(parts: &[&str]) -> zeroize::Zeroizing<String> {
    let mut text = zeroize::Zeroizing::new(String::with_capacity(
        parts.iter().map(|part| part.len()).sum(),
    ));
    let capacity = text.capacity();
    for part in parts {
        text.push_str(part);
    }
    debug_assert_eq!(text.capacity(), capacity, "never reallocates");
    text
}

/// Shell lines that set a run's environment on the server: the project's .env file (optional, read
/// by the server's own shell) and the run configuration's NAME=value lines.
fn env_prefix(env: Option<&str>, dotenv: bool) -> zeroize::Zeroizing<String> {
    const DOTENV: &str = "if [ -f .env ]; then set -a; . ./.env; set +a; fi; ";
    let env = env.unwrap_or("");
    // Built in one buffer sized for the worst case (every byte a quote, which becomes 4 bytes), so
    // it never reallocates and leaves no unzeroed copy of a value behind; zeroed when dropped.
    let capacity = DOTENV.len() + 16 + env.len() * 5;
    let mut prefix = zeroize::Zeroizing::new(String::with_capacity(capacity));
    if dotenv {
        prefix.push_str(DOTENV);
    }
    let mut first = true;
    // Read as the variables of a run on this computer are.
    for (name, value) in crate::env_file::parse(env) {
        let value = zeroize::Zeroizing::new(value);
        // A shell can't take a name that starts with a digit, and would run nothing at all.
        if name.starts_with(|char: char| char.is_ascii_digit()) {
            continue;
        }
        prefix.push_str(if first { "export " } else { " " });
        first = false;
        // The same quoting as `quote`, written straight into the buffer.
        prefix.push_str(&name);
        prefix.push_str("='");
        for char in value.chars() {
            if char == '\'' {
                prefix.push_str(r"'\''");
            } else {
                prefix.push(char);
            }
        }
        prefix.push('\'');
    }
    if !first {
        prefix.push_str("; ");
    }
    debug_assert_eq!(prefix.capacity(), capacity, "never reallocates");
    prefix
}

/// Debugs a Java file on the server: compile it there with -g, then drive jdb over SSH with the
/// same code that drives it locally.
#[allow(clippy::too_many_arguments)]
fn java_debug(
    job: &crate::process::Job,
    app: &AppHandle,
    host: &SshHost,
    root: &str,
    path: &str,
    args: &[String],
    pins: &[String],
    setup: serde_json::Value,
    commands: std::sync::mpsc::Receiver<serde_json::Value>,
    id: String,
) -> Result<(i32, Vec<crate::process::Diagnostic>)> {
    let full = remote_path(root, path)?;
    let source = String::from_utf8_lossy(&exec(app, host, &format!("cat -- {}", quote(&full)), None, 30)?).into_owned();
    let uncommented = regex::Regex::new(r"(?s)/\*.*?\*/|//[^\r\n]*").unwrap().replace_all(&source, "").into_owned();
    let package = regex::Regex::new(r"(?m)^\s*package\s+([\w$.]+)\s*;").unwrap().captures(&uncommented).map(|found| found[1].to_owned());
    let stem = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".java").to_owned();
    let class = package.as_ref().map_or(stem.clone(), |package| format!("{package}.{stem}"));
    // The source root: the file's folder, up one level per package part.
    let mut folders: Vec<&str> = path.split('/').collect();
    folders.pop();
    for _ in package.as_deref().into_iter().flat_map(|name| name.split('.')) { folders.pop(); }
    let source_root = if folders.is_empty() { ".".to_owned() } else { folders.join("/") };
    let source_path = format!("{source_root}:src:src/main/java:.");
    job.emit("command", format!("$ ssh {} javac -g -d bin {path}\n", host.name));
    let script = format!(
        // The compile doesn't get the run variables (it doesn't need them).
        "cd -- {root} && mkdir -p bin && javac -J-Duser.language=en -encoding UTF-8 -g -d bin -classpath bin -sourcepath {sp} {file} 2>&1; echo \"STILL-EXIT $?\"",
        root = quote(root), sp = quote(&source_path), file = quote(path),
    );
    let output = String::from_utf8_lossy(&exec(app, host, &script, None, 300)?).into_owned();
    let (text, code) = match output.trim_end().rsplit_once("STILL-EXIT ") {
        Some((text, code)) => (text.to_owned(), code.trim().parse().unwrap_or(1)),
        None => (output.clone(), 1),
    };
    if !text.trim().is_empty() { job.emit("stderr", text.clone()); }
    let diagnostics = crate::process::java_diagnostics(&text, std::path::Path::new(root), path);
    if code != 0 {
        if text.contains("javac: command not found") || text.contains("javac: not found") { job.emit("stderr", "javac was not found on the server. Install a JDK there (for example openjdk-17-jdk).\n".to_owned()); }
        let _ = app.emit("debug-event", serde_json::json!({ "id": id, "event": "ended" }));
        return Ok((code, diagnostics));
    }
    // The project's Java files, for turning classes back into files.
    let listing = exec(app, host, &format!("cd -- {} && find . -name '*.java' -not -path '*/.*' -not -path './bin/*' -not -path './target/*' -not -path './build/*' -not -path '*/node_modules/*' 2>/dev/null | head -n 20000", quote(root)), None, 60)?;
    let sources = String::from_utf8_lossy(&listing).lines().map(|line| line.trim().trim_start_matches("./").to_owned()).filter(|line| !line.is_empty()).collect();
    let cache = std::sync::Mutex::new(std::collections::HashMap::<String, String>::new());
    let (read_app, read_host, read_root) = (app.clone(), host.clone(), root.to_owned());
    let read = move |file: &str| -> String {
        if let Some(text) = cache.lock().ok().and_then(|map| map.get(file).cloned()) { return text }
        let text = remote_path(&read_root, file).ok().and_then(|full| exec(&read_app, &read_host, &format!("cat -- {}", quote(&full)), None, 30).ok()).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
        if let Ok(mut map) = cache.lock() { map.insert(file.to_owned(), text.clone()); }
        text
    };
    let quoted_args: String = args.iter().map(|arg| format!(" {}", quote(arg))).collect();
    job.emit("command", format!("$ ssh {} jdb {class}{quoted_args}\n", host.name));
    let mut ssh_args = own_args(host)?;
    ssh_args.extend(pins.iter().cloned());
    ssh_args.push("--".into());
    ssh_args.push(destination(host));
    let prefix = job
        .with_permit(|text, dotenv| env_prefix(Some(text), dotenv))
        .unwrap_or_default();
    let tail = format!(
        "command -v jdb >/dev/null 2>&1 || {{ echo 'jdb was not found on the server. It comes with the JDK.' >&2; exit 127; }}; exec jdb -J-Dfile.encoding=UTF-8 -J-Duser.language=en -classpath bin -sourcepath {sp} {class}{quoted_args}",
        sp = quote(&source_path), class = quote(&class),
    );
    ssh_args.push(std::mem::take(&mut *joined(&[
        "cd -- ",
        &quote(root),
        " && ",
        &prefix,
        &tail,
    ])));
    drop(prefix);
    let mut cmd = command(program(), &std::env::temp_dir());
    cmd.args(&ssh_args);
    // The last argument holds the variables: zeroed, not just cleared.
    zeroize::Zeroize::zeroize(&mut ssh_args);
    use_prompts(app, &mut cmd, host);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let tree = job.spawn_child(&mut cmd, true)?;
    crate::jdebug::follow(job, app.clone(), id, crate::jdebug::Launch { tree, class, sources, read: Box::new(read), diagnostics }, setup, commands)
}

/// A binary file on the server (a PDF or an image), as base64.
#[tauri::command]
pub async fn ssh_read_binary(app: AppHandle, store: State<'_, Store>, id: String, root: String, path: String) -> Result<String> {
    let host = find_host(&store, &id)?;
    blocking(move || {
        use base64::Engine;
        let (bytes, _) = crate::remote_fs::read(&crate::remote_fs::Ssh { app: &app, host: &host }, &root, &path, true, None)?;
        Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
    })
    .await
}

// ---- Port forwarding: a port on the server, reachable on this computer ----

struct Forward {
    child: std::process::Child,
    host_id: String,
    host_name: String,
    remote_port: u16,
    local_port: u16,
}

#[derive(Default)]
pub struct Forwards(std::sync::Mutex<HashMap<String, Forward>>);

impl Forwards {
    fn stop_host(&self, host_id: &str) {
        if let Ok(mut map) = self.0.lock() {
            map.retain(|_, forward| {
                if forward.host_id != host_id { return true }
                let _ = forward.child.kill();
                let _ = forward.child.wait();
                false
            });
        }
    }

    pub fn stop_all(&self) {
        if let Ok(mut map) = self.0.lock() {
            for (_, mut forward) in map.drain() { let _ = forward.child.kill(); let _ = forward.child.wait(); }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardInfo {
    id: String,
    host_id: String,
    host_name: String,
    remote_port: u16,
    local_port: u16,
}

fn forward_info(id: &str, forward: &Forward) -> ForwardInfo {
    ForwardInfo { id: id.to_owned(), host_id: forward.host_id.clone(), host_name: forward.host_name.clone(), remote_port: forward.remote_port, local_port: forward.local_port }
}

/// The wanted local port if it's free, otherwise any free one.
fn free_port(wanted: u16) -> Result<u16> {
    if let Ok(listener) = std::net::TcpListener::bind(("127.0.0.1", wanted)) { drop(listener); return Ok(wanted) }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(err)?;
    Ok(listener.local_addr().map_err(err)?.port())
}

/// Forwards a port on the server to localhost here (`ssh -L`), on its own connection so it can be
/// stopped on its own. Returns the local port, which is the same number when that one is free.
#[tauri::command]
pub async fn ssh_forward_start(app: AppHandle, store: State<'_, Store>, host_id: String, remote_port: u16, local_port: Option<u16>) -> Result<ForwardInfo> {
    let host = find_host(&store, &host_id)?;
    blocking(move || {
        let forwards = app.state::<Forwards>();
        let workers = app.state::<Workers>();
        let before = workers.closings(&host_id);
        {
            let mut map = forwards.0.lock().map_err(err)?;
            map.retain(|_, forward| matches!(forward.child.try_wait(), Ok(None)));
            if let Some((id, forward)) = map.iter().find(|(_, forward)| forward.host_id == host_id && forward.remote_port == remote_port) {
                return Ok(forward_info(id, forward));
            }
        }
        let local = free_port(local_port.unwrap_or(remote_port))?;
        // A connection of its own, so that it can be stopped on its own.
        let args = own_args(&host)?;
        let mut cmd = command(program(), &std::env::temp_dir());
        cmd.args(&args).args(["-N", "-o", "ExitOnForwardFailure=yes", "-L", &format!("127.0.0.1:{local}:127.0.0.1:{remote_port}"), "--"]).arg(destination(&host));
        let attempt = use_prompts(&app, &mut cmd, &host);
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(err)?;
        // Ready once the local end accepts connections (the login may ask for a password first).
        let started = std::time::Instant::now();
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                end_attempt(&app, &attempt);
                let mut text = String::new();
                if let Some(mut stderr) = child.stderr.take() { let _ = stderr.read_to_string(&mut text); }
                return Err(format!("Could not forward port {remote_port}: {}", explain(&text).message));
            }
            if workers.closings(&host_id) != before {
                end_attempt(&app, &attempt);
                let _ = child.kill();
                let _ = child.wait();
                return Err(CLOSED.into());
            }
            if std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], local)), Duration::from_millis(200)).is_ok() { break }
            if started.elapsed() > Duration::from_secs(90) && !prompting(&app, &attempt) { end_attempt(&app, &attempt); let _ = child.kill(); let _ = child.wait(); return Err("The server took too long to answer.".into()) }
            thread::sleep(Duration::from_millis(150));
        }
        let id = format!("{}:{remote_port}", host.id);
        let mut forward = Forward { child, host_id: host.id.clone(), host_name: host.name.clone(), remote_port, local_port: local };
        let info = forward_info(&id, &forward);
        let mut map = forwards.0.lock().map_err(err)?;
        // `forget_login` counts the closing before it stops the forwards on this list.
        if workers.closings(&host_id) != before {
            let _ = forward.child.kill();
            let _ = forward.child.wait();
            return Err(CLOSED.into());
        }
        map.insert(id, forward);
        Ok(info)
    })
    .await
}

#[tauri::command]
pub fn ssh_forward_stop(forwards: State<Forwards>, id: String) -> Result<()> {
    if let Some(mut forward) = forwards.0.lock().map_err(err)?.remove(&id) { let _ = forward.child.kill(); let _ = forward.child.wait(); }
    Ok(())
}

#[tauri::command]
pub fn ssh_forward_list(forwards: State<Forwards>) -> Result<Vec<ForwardInfo>> {
    let mut map = forwards.0.lock().map_err(err)?;
    map.retain(|_, forward| matches!(forward.child.try_wait(), Ok(None)));
    let mut list: Vec<ForwardInfo> = map.iter().map(|(id, forward)| forward_info(id, forward)).collect();
    list.sort_by_key(|item| item.remote_port);
    Ok(list)
}

#[derive(Serialize)]
pub struct ListeningPort {
    port: u16,
    process: String,
}

/// TCP ports something listens on, on the server (to offer forwarding a dev server's port).
#[tauri::command]
pub async fn ssh_listening_ports(app: AppHandle, store: State<'_, Store>, id: String) -> Result<Vec<ListeningPort>> {
    let host = find_host(&store, &id)?;
    blocking(move || {
        // ss on most Linux servers, netstat on older ones, lsof on macOS; /proc/net/tcp when none is installed.
        let out = exec(&app, &host, "(ss -ltnpH 2>/dev/null || netstat -ltnp 2>/dev/null || lsof -iTCP -sTCP:LISTEN -nP 2>/dev/null) | head -n 300; echo STILL-PROC; cat /proc/net/tcp /proc/net/tcp6 2>/dev/null | head -n 2000; exit 0", None, 20)?;
        let all = String::from_utf8_lossy(&out).into_owned();
        let (text, proc_net) = all.split_once("STILL-PROC").unwrap_or((all.as_str(), ""));
        let port = regex::Regex::new(r"(?:\d+\.\d+\.\d+\.\d+|\*|\[[^\]]*\]|::|0\.0\.0\.0|127\.0\.0\.1|localhost):(\d+)\s").unwrap();
        let name = regex::Regex::new(r#"\(\("([^"]+)"|\d+/([\w.\-]+)"#).unwrap();
        let mut found: Vec<ListeningPort> = Vec::new();
        for line in text.lines() {
            let Some(number) = port.captures(line).and_then(|found| found[1].parse::<u16>().ok()) else { continue };
            // SSH itself, and system ports, are not what people forward.
            if number == 22 || number < 1024 && number != 80 { continue }
            if found.iter().any(|item| item.port == number) { continue }
            let process = name.captures(line).and_then(|found| found.get(1).or(found.get(2))).map(|found| found.as_str().to_owned())
                .or_else(|| line.contains("(LISTEN)").then(|| line.split_whitespace().next().unwrap_or("").to_owned()))
                .unwrap_or_default();
            found.push(ListeningPort { port: number, process });
        }
        // /proc/net/tcp: "sl local_address rem_address st …", state 0A is LISTEN, the port is hex.
        for line in proc_net.lines() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 4 || fields[3] != "0A" { continue }
            let Some(number) = fields[1].rsplit(':').next().and_then(|hex| u16::from_str_radix(hex, 16).ok()) else { continue };
            if number == 22 || number < 1024 && number != 80 || found.iter().any(|item| item.port == number) { continue }
            found.push(ListeningPort { port: number, process: String::new() });
        }
        found.sort_by_key(|item| item.port);
        Ok(found)
    })
    .await
}

// ---- Language servers and tests for projects on a server ----

/// Starts the language server for a language on the server, over SSH; it reads and writes LSP
/// on stdin/stdout like a local one. If none is installed there, it exits at once with NOSERVER.
#[tauri::command(async)] // off the window's thread: it asks ssh for its settings
pub fn ssh_lsp_start(app: AppHandle, store: State<Store>, servers: State<crate::lsp::Servers>, id: String, root: String, language: String) -> Result<crate::lsp::Started> {
    let host = find_host(&store, &id)?;
    crate::trust::require_remote(&id, &root)?;
    let key = format!("{language}:{}:{root}", host.id);
    if let Some(started) = crate::lsp::running(&servers, &key) { return Ok(started) }
    let choices = match language.as_str() {
        "python" => "basedpyright-langserver:--stdio pyright-langserver:--stdio pylsp: jedi-language-server:",
        "java" => "jdtls:",
        "typescript" => "typescript-language-server:--stdio",
        "rust" => "rust-analyzer:",
        "go" => "gopls:",
        "cpp" => "clangd:",
        _ => return Err("No language server for that language.".into()),
    };
    let script = format!(
        "cd -- {root} && PATH=\"$HOME/.local/bin:$HOME/.npm-global/bin:$HOME/go/bin:$HOME/.cargo/bin:$PATH\"; for choice in {choices}; do program=${{choice%%:*}}; option=${{choice#*:}}; if command -v \"$program\" >/dev/null 2>&1; then exec \"$program\" $option; fi; done; echo NOSERVER >&2; exit 3",
        root = quote(&root), choices = choices,
    );
    let Link { args: mut ssh_args, seat, .. } = shared_link(&app, &host)?;
    ssh_args.push("--".into());
    ssh_args.push(destination(&host));
    ssh_args.push(script);
    let mut cmd = command(program(), &std::env::temp_dir());
    cmd.args(&ssh_args);
    use_prompts(&app, &mut cmd, &host);
    crate::lsp::spawn(&app, &servers, key, &format!("{language} server on {}", host.name), cmd, seat)
}

/// Runs pytest on the server; its output streams to the Output pane and the JUnit report comes
/// back after a marker line, to fill the Tests panel.
#[tauri::command(async)] // off the window's thread: it asks ssh for its settings
pub fn ssh_tests_run(app: AppHandle, store: State<Store>, jobs: State<Jobs>, id: String, host_id: String, root: String, target: Option<String>) -> Result<()> {
    let host = find_host(&store, &host_id)?;
    crate::trust::require_remote(&host_id, &root)?;
    let target = target.filter(|value| !value.trim().is_empty());
    if target.as_deref().is_some_and(|value| value.starts_with('-')) { return Err("Unknown test.".into()) }
    let report = format!("/tmp/still-junit-{}.xml", std::process::id());
    let script = format!(
        "cd -- {root} && python3 -m pytest -q --tb=short -o junit_family=xunit1 -p no:cacheprovider --junitxml={report}{target}; code=$?; printf '\\036STILL-JUNIT\\n'; cat {report} 2>/dev/null; rm -f {report}; exit $code",
        root = quote(&root), report = quote(&report),
        target = target.as_deref().map(|value| value.split_whitespace().map(|part| format!(" {}", quote(part))).collect::<String>()).unwrap_or_default(),
    );
    let Link { args: mut ssh_args, seat, .. } = shared_link(&app, &host)?;
    ssh_args.push("--".into());
    ssh_args.push(destination(&host));
    ssh_args.push(script);
    let events = app.clone();
    let prompts_app = app.clone();
    let label = format!("$ ssh {} python3 -m pytest{}\n", host.name, target.as_deref().map(|value| format!(" {value}")).unwrap_or_default());
    let report_id = id.clone();
    jobs.start(app, id, true, move |job| {
        let _seat = seat;
        job.emit("command", label);
        let mut cmd = command(program(), &std::env::temp_dir());
        cmd.args(&ssh_args);
        use_prompts(&prompts_app, &mut cmd, &host);
        let tree = crate::process_tree::Tree::spawn(crate::process_tree::piped(&mut cmd)).map_err(err)?;
        let marker = "\u{1e}STILL-JUNIT\n";
        let ended = crate::process_tree::supervise(
            tree,
            || job.is_cancelled(),
            || {},
            |mut stdout| {
                let mut buffer = [0u8; 8192];
                let mut seen = String::new();
                let mut xml = String::new();
                let mut after = false;
                loop {
                    let size = match stdout.read(&mut buffer) { Ok(0) | Err(_) => break, Ok(size) => size };
                    let chunk = String::from_utf8_lossy(&buffer[..size]).into_owned();
                    if after { xml.push_str(&chunk); continue }
                    seen.push_str(&chunk);
                    if let Some(at) = seen.find(marker) {
                        if at > 0 { job.emit("stdout", seen[..at].to_owned()); }
                        xml.push_str(&seen[at + marker.len()..]);
                        after = true;
                    } else if !seen.contains('\u{1e}') || seen.len() > 64 * 1024 {
                        job.emit("stdout", std::mem::take(&mut seen));
                    }
                }
                if !after && !seen.is_empty() { job.emit("stdout", seen); }
                xml
            },
            |stderr| { crate::process::stream(stderr, job, "stderr", false); },
        );
        let code = if ended.stopped { 130 } else { ended.code.unwrap_or(1) };
        let xml = ended.stdout;
        let mut results = Vec::new();
        crate::tests::parse_junit(&xml, &mut results);
        crate::tests::emit_report(&events, report_id, "pytest".into(), results, None);
        Ok((code, Vec::new()))
    })
}

// ---- Step 7: the prompt relay's token, gate and clean-up ------------------------------------

#[cfg(test)]
mod step7_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    const OK_REPLY: &[u8] = b"{\"answer\":\"ok\"}\n";

    /// A relay whose handler answers every authenticated request with "ok".
    fn relay() -> Bridge {
        start_bridge(
            || TcpListener::bind(("127.0.0.1", 0)),
            |_request, mut stream: TcpStream| {
                let _ = stream.write_all(OK_REPLY);
            },
        )
        .expect("relay starts")
    }

    fn request(token: &str, prompt: &str) -> Vec<u8> {
        let mut line = serde_json::to_vec(&serde_json::json!({ "token": token, "attempt": "a", "host": "h", "label": "l", "prompt": prompt })).unwrap();
        line.push(b'\n');
        line
    }

    /// Sends `bytes` and reads until the relay closes. Returns the reply and how long it took.
    fn ask(port: u16, bytes: &[u8]) -> (Vec<u8>, Duration) {
        let started = Instant::now();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let _ = stream.write_all(bytes);
        let mut reply = Vec::new();
        let _ = stream.read_to_end(&mut reply);
        (reply, started.elapsed())
    }

    #[test]
    fn tokens_are_64_lowercase_hex_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..10_000 {
            let token = random_token().expect("system randomness");
            assert_eq!(token.len(), 64);
            assert!(token.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)), "{token}");
            assert!(seen.insert(token), "duplicate token");
        }
    }

    #[test]
    fn token_comparison() {
        let token = random_token().unwrap();
        assert!(tokens_match(token.as_bytes(), token.as_bytes()));
        let mut other = token.clone().into_bytes();
        other[63] = if other[63] == b'0' { b'1' } else { b'0' };
        assert!(!tokens_match(&other, token.as_bytes()));
        assert!(!tokens_match(&token.as_bytes()[..63], token.as_bytes()));
        assert!(!tokens_match(format!("{token}0").as_bytes(), token.as_bytes()));
        assert!(!tokens_match(b"", token.as_bytes()));
        assert!(!tokens_match(b"", b""), "an empty expected token never matches");
        assert!(!tokens_match(b"x", b""));
    }

    #[test]
    fn the_rejection_reply_matches_a_cancelled_prompt() {
        let cancelled = format!("{}\n", serde_json::to_string(&PromptReply { answer: None }).unwrap());
        assert_eq!(cancelled.as_bytes(), REJECT_REPLY);
    }

    #[test]
    fn a_request_with_the_right_token_is_answered_at_once() {
        let bridge = relay();
        let (reply, took) = ask(bridge.port, &request(&bridge.token, "Password:"));
        assert_eq!(reply, OK_REPLY);
        assert!(took < Duration::from_millis(200), "{took:?}");
    }

    #[test]
    fn every_bad_request_gets_the_same_reply_and_a_closed_connection() {
        let bridge = relay();
        let wrong = random_token().unwrap();
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("wrong token", request(&wrong, "Password:")),
            ("empty token", request("", "Password:")),
            ("short token", request(&bridge.token[..32], "Password:")),
            ("missing token", b"{\"attempt\":\"a\",\"host\":\"h\",\"label\":\"l\",\"prompt\":\"Password:\"}\n".to_vec()),
            ("broken JSON", b"{\"token\": \n".to_vec()),
            ("not JSON", b"hello\n".to_vec()),
            ("empty line", b"\n".to_vec()),
            ("no newline before closing", request(&bridge.token, "Password:").split_last().unwrap().1.to_vec()),
        ];
        for (name, bytes) in cases {
            let mut stream = TcpStream::connect(("127.0.0.1", bridge.port)).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            stream.write_all(&bytes).unwrap();
            if name == "no newline before closing" {
                stream.shutdown(std::net::Shutdown::Write).unwrap();
            }
            let mut reply = Vec::new();
            stream.read_to_end(&mut reply).unwrap();
            assert_eq!(reply, REJECT_REPLY, "{name}");
        }
    }

    #[test]
    fn the_size_limit_is_enforced_while_reading() {
        let bridge = relay();
        // Exactly MAX_REQUEST bytes before the newline is accepted.
        let base = request(&bridge.token, "").len() - 1;
        let fits = request(&bridge.token, &"p".repeat(MAX_REQUEST - base));
        assert_eq!(fits.len(), MAX_REQUEST + 1);
        assert_eq!(ask(bridge.port, &fits).0, OK_REPLY);
        // One more byte is refused.
        let over = request(&bridge.token, &"p".repeat(MAX_REQUEST - base + 1));
        assert_eq!(ask(bridge.port, &over).0, REJECT_REPLY);
        // A line that never ends is refused as soon as it passes the limit, without waiting for a
        // newline, the end of the stream or the read timeout.
        let mut stream = TcpStream::connect(("127.0.0.1", bridge.port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let started = Instant::now();
        let _ = stream.write_all(&vec![b'x'; MAX_REQUEST + 2048]);
        let mut reply = Vec::new();
        let _ = stream.read_to_end(&mut reply);
        assert_eq!(reply, REJECT_REPLY);
        assert!(started.elapsed() < READ_TIMEOUT, "{:?}", started.elapsed());
    }

    #[test]
    fn an_idle_connection_is_closed_after_the_read_timeout() {
        let bridge = relay();
        let (reply, took) = ask(bridge.port, b"");
        assert_eq!(reply, REJECT_REPLY);
        assert!(took >= READ_TIMEOUT && took < READ_TIMEOUT + Duration::from_secs(3), "{took:?}");
        // A connection that sends part of a line and then stalls is also closed on time.
        let (reply, took) = ask(bridge.port, b"{\"token\":");
        assert_eq!(reply, REJECT_REPLY);
        assert!(took >= READ_TIMEOUT && took < READ_TIMEOUT + Duration::from_secs(3), "{took:?}");
    }

    #[test]
    fn failed_tokens_are_throttled_with_a_growing_delay_up_to_two_seconds() {
        let bridge = relay();
        let wrong = request(&random_token().unwrap(), "Password:");
        let floor = Duration::from_millis(20);
        for expected in [250u64, 500, 1000, 2000, 2000] {
            let (reply, took) = ask(bridge.port, &wrong);
            assert_eq!(reply, REJECT_REPLY);
            let expected = Duration::from_millis(expected);
            assert!(took + floor >= expected && took < expected + Duration::from_millis(600), "expected about {expected:?}, took {took:?}");
        }
        assert_eq!(throttle_delay(1), Duration::from_millis(250));
        assert_eq!(throttle_delay(100), Duration::from_millis(2000));
    }

    #[test]
    fn a_correct_request_is_not_slowed_by_failures() {
        let bridge = relay();
        // Many failures in flight at once, more than there are connection slots.
        let wrong = request(&random_token().unwrap(), "Password:");
        let mut pending = Vec::new();
        for _ in 0..(MAX_CONNECTIONS + 8) {
            let mut stream = TcpStream::connect(("127.0.0.1", bridge.port)).unwrap();
            stream.write_all(&wrong).unwrap();
            pending.push(stream);
        }
        thread::sleep(Duration::from_millis(200));
        // Throttled connections hold no slot, so the correct request gets in, and isn't delayed.
        let (reply, took) = ask(bridge.port, &request(&bridge.token, "Password:"));
        assert_eq!(reply, OK_REPLY);
        assert!(took < Duration::from_millis(200), "{took:?}");
        // The failures all get the rejection reply in the end.
        for mut stream in pending {
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let mut reply = Vec::new();
            stream.read_to_end(&mut reply).unwrap();
            assert_eq!(reply, REJECT_REPLY);
        }
    }

    #[test]
    fn at_most_32_connections_are_read_at_once_and_slots_come_back() {
        let bridge = relay();
        // Fill every slot with a connection that sends nothing.
        let idle: Vec<TcpStream> = (0..MAX_CONNECTIONS).map(|_| TcpStream::connect(("127.0.0.1", bridge.port)).unwrap()).collect();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(bridge.gate.active.load(std::sync::atomic::Ordering::SeqCst), MAX_CONNECTIONS);
        // One more is refused at once with the same reply, even with the right token.
        let (reply, took) = ask(bridge.port, &request(&bridge.token, "Password:"));
        assert_eq!(reply, REJECT_REPLY);
        assert!(took < Duration::from_millis(500), "{took:?}");
        // The idle ones are dropped after the read timeout, which frees their slots.
        thread::sleep(READ_TIMEOUT + Duration::from_millis(500));
        assert_eq!(bridge.gate.active.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(ask(bridge.port, &request(&bridge.token, "Password:")).0, OK_REPLY);
        drop(idle);
    }

    /// A connection refused at once (no free slot) is never read, so the relay used to close it
    /// with its request unread, or before the request arrived. The system then resets the
    /// connection, and on Windows a reset discards the reply the other end hasn't read yet: the
    /// refused client saw an empty answer. Now the reply is followed by a normal end of stream and
    /// the connection is only closed once the other end is done, so no reset is sent. (On Linux
    /// and macOS the reply survives a reset, so the reset itself is what is checked here: it shows
    /// up as a pending error on the client's socket.)
    #[test]
    fn a_refused_connection_ends_normally_whenever_its_request_arrives() {
        let bridge = relay();
        let idle: Vec<TcpStream> = (0..MAX_CONNECTIONS).map(|_| TcpStream::connect(("127.0.0.1", bridge.port)).unwrap()).collect();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(bridge.gate.active.load(std::sync::atomic::Ordering::SeqCst), MAX_CONNECTIONS);
        // The request sent at once, and sent only after the relay has already answered.
        for wait in [Duration::ZERO, Duration::from_millis(200)] {
            let started = Instant::now();
            let mut stream = TcpStream::connect(("127.0.0.1", bridge.port)).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            thread::sleep(wait);
            stream.write_all(&request(&bridge.token, "Password:")).unwrap();
            let mut reply = Vec::new();
            stream.read_to_end(&mut reply).expect("the reply, then a normal end of stream");
            assert_eq!(reply, REJECT_REPLY, "waited {wait:?}");
            assert!(started.elapsed() < wait + Duration::from_millis(500), "{:?}", started.elapsed());
            thread::sleep(Duration::from_millis(200));
            assert!(stream.take_error().unwrap().is_none(), "the relay reset the connection (waited {wait:?})");
        }
        drop(idle);
    }

    /// Rejected connections waiting to be closed are bounded: at most MAX_LINGERING of them, each
    /// for at most LINGER, and one that keeps sending is closed once it has sent MAX_REQUEST bytes.
    #[test]
    fn rejected_connections_wait_to_close_within_bounds() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let closer = Arc::new(Closer::default());
        // Clients that never close their side.
        let mut clients = Vec::new();
        for _ in 0..(MAX_LINGERING + 20) {
            clients.push(TcpStream::connect(("127.0.0.1", port)).unwrap());
            closer.reject_now(listener.accept().unwrap().0);
        }
        assert_eq!(closer.lingering(), MAX_LINGERING);
        for client in &mut clients {
            client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut reply = Vec::new();
            client.read_to_end(&mut reply).unwrap();
            assert_eq!(reply, REJECT_REPLY);
        }
        thread::sleep(LINGER + Duration::from_millis(500));
        assert_eq!(closer.lingering(), 0, "closed after LINGER even though the clients stayed open");
        // A client that keeps sending is closed as soon as it passes MAX_REQUEST bytes.
        let mut talker = TcpStream::connect(("127.0.0.1", port)).unwrap();
        closer.reject_now(listener.accept().unwrap().0);
        assert_eq!(closer.lingering(), 1);
        let _ = talker.write_all(&vec![b'x'; MAX_REQUEST + 2048]);
        let started = Instant::now();
        while closer.lingering() > 0 && started.elapsed() < LINGER {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(closer.lingering(), 0);
        assert!(started.elapsed() < LINGER / 2, "{:?}", started.elapsed());
        // After the relay closes, nothing more waits.
        let _client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        closer.close();
        closer.reject_now(listener.accept().unwrap().0);
        assert_eq!(closer.lingering(), 0);
    }

    #[test]
    fn closing_the_gate_stops_the_listener() {
        let bridge = relay();
        assert_eq!(ask(bridge.port, &request(&bridge.token, "Password:")).0, OK_REPLY);
        bridge.gate.close(bridge.port);
        assert!(bridge.gate.is_closed());
        let deadline = Instant::now() + Duration::from_secs(3);
        while TcpStream::connect(("127.0.0.1", bridge.port)).is_ok() {
            assert!(Instant::now() < deadline, "the old port still accepts connections");
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn each_relay_has_its_own_port_and_token() {
        let first = relay();
        let second = relay();
        assert_ne!(first.port, second.port);
        assert_ne!(first.token, second.token);
        // One relay's token is useless on the other.
        assert_eq!(ask(second.port, &request(&first.token, "Password:")).0, REJECT_REPLY);
    }

    fn envs(cmd: &Command) -> HashMap<String, Option<String>> {
        cmd.get_envs().map(|(key, value)| (key.to_string_lossy().into_owned(), value.map(|value| value.to_string_lossy().into_owned()))).collect()
    }

    fn host() -> SshHost {
        SshHost { id: "saved:1".into(), name: "Test".into(), host: "example.invalid".into(), source: "saved".into(), ..Default::default() }
    }

    #[test]
    fn a_failed_bind_starts_no_relay() {
        let started = start_bridge(|| Err(std::io::Error::other("bind refused")), |_request, _stream: TcpStream| {});
        assert!(started.is_none());
    }

    #[test]
    fn without_a_relay_prompts_are_refused_and_no_secret_is_passed() {
        let exe = PathBuf::from("/opt/still/still-ide");
        for (relay, attempt) in [(None, random_token()), (Some((1234u16, random_token().unwrap())), None), (None, None)] {
            let mut cmd = Command::new("ssh");
            cmd.env(TOKEN_ENV, "inherited").env(PORT_ENV, "1");
            assert_eq!(apply_prompt_env(&mut cmd, Some(exe.clone()), relay, attempt, &host()), None);
            let env = envs(&cmd);
            for name in [PORT_ENV, TOKEN_ENV, ATTEMPT_ENV, HOST_ENV, LABEL_ENV] {
                assert_eq!(env.get(name), Some(&None), "{name} must be removed");
            }
            assert_eq!(env.get(REFUSE_ENV), Some(&Some("1".into())));
            assert_eq!(env.get("SSH_ASKPASS_REQUIRE"), Some(&Some("force".into())));
            assert_eq!(env.get("SSH_ASKPASS"), Some(&Some(exe.to_string_lossy().into_owned())));
        }
        // Without Still's own path, the helper points at one that can't exist.
        let mut cmd = Command::new("ssh");
        assert_eq!(apply_prompt_env(&mut cmd, None, Some((1234, random_token().unwrap())), random_token(), &host()), None);
        let env = envs(&cmd);
        assert_eq!(env.get(TOKEN_ENV), Some(&None));
        assert_eq!(env.get("SSH_ASKPASS_REQUIRE"), Some(&Some("force".into())));
        let helper = env.get("SSH_ASKPASS").cloned().flatten().unwrap();
        assert!(helper.ends_with("still-askpass-unavailable") && !std::path::Path::new(&helper).exists());
    }

    #[test]
    fn with_a_relay_the_helper_gets_its_port_and_token() {
        let token = random_token().unwrap();
        let attempt = random_token().unwrap();
        let mut cmd = Command::new("ssh");
        cmd.env(REFUSE_ENV, "1");
        let got = apply_prompt_env(&mut cmd, Some(PathBuf::from("/opt/still/still-ide")), Some((4321, token.clone())), Some(attempt.clone()), &host());
        assert_eq!(got, Some(attempt.clone()));
        let env = envs(&cmd);
        assert_eq!(env.get(PORT_ENV), Some(&Some("4321".into())));
        assert_eq!(env.get(TOKEN_ENV), Some(&Some(token)));
        assert_eq!(env.get(ATTEMPT_ENV), Some(&Some(attempt)));
        assert_eq!(env.get(HOST_ENV), Some(&Some("saved:1".into())));
        assert_eq!(env.get(REFUSE_ENV), Some(&None));
        assert_eq!(env.get("SSH_ASKPASS_REQUIRE"), Some(&Some("force".into())));
    }

    /// A harmless local process standing in for ssh: it just waits.
    fn fake_child() -> std::process::Child {
        #[cfg(windows)]
        let mut cmd = {
            let mut cmd = Command::new("ping");
            cmd.args(["-n", "60", "127.0.0.1"]);
            cmd
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut cmd = Command::new("sleep");
            cmd.arg("60");
            cmd
        };
        cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("fake child starts")
    }

    fn fake_worker(workers: &Workers) -> Worker {
        let mut child = fake_child();
        let stdin = Arc::new(Mutex::new(child.stdin.take().unwrap()));
        let (_sender, replies) = std::sync::mpsc::channel();
        Worker { child: workers.track(child).unwrap(), stdin, replies, next: 1, _seat: None }
    }

    #[test]
    fn a_connection_closed_while_it_starts_is_noticed() {
        let workers = Workers::default();
        let before = workers.closings("h");
        workers.close_current("h");
        let child = workers.track(fake_child()).unwrap();
        assert!(!workers.set_current("h", &child, before));
        assert!(workers.set_current("h", &child, workers.closings("h")));
        workers.close_current("h");
        assert!(!workers.set_current("h", &child, before + 1));
        child.end(Some(&workers));
    }

    #[test]
    fn stop_all_returns_promptly_while_a_request_holds_the_worker_lock() {
        let workers = Arc::new(Workers::default());
        let worker = fake_worker(&workers);
        let handle = worker.child.child.clone();
        let slot: Arc<Mutex<Option<Worker>>> = Arc::new(Mutex::new(Some(worker)));
        workers.slots.lock().unwrap().insert("host".into(), slot.clone());
        // A "request" (or a login prompt) holds the server's lock for a long time.
        let (held, holding) = std::sync::mpsc::channel();
        let busy = slot.clone();
        let holder = thread::spawn(move || {
            let _guard = busy.lock().unwrap();
            held.send(()).unwrap();
            thread::sleep(Duration::from_secs(8));
        });
        holding.recv().unwrap();
        let started = Instant::now();
        workers.stop_all();
        assert!(started.elapsed() < Duration::from_secs(2), "stop_all waited {:?}", started.elapsed());
        assert!(handle.lock().unwrap().try_wait().unwrap().is_some(), "the worker's process was stopped");
        assert!(workers.live.lock().unwrap().is_empty());
        holder.join().unwrap();
    }

    #[test]
    fn shut_down_stops_every_process_and_refuses_new_ones() {
        let workers = Workers::default();
        let one = fake_worker(&workers);
        let two = workers.track(fake_child()).unwrap();
        let (a, b) = (one.child.child.clone(), two.child.clone());
        workers.shut_down();
        assert!(workers.is_stopping());
        assert!(a.lock().unwrap().try_wait().unwrap().is_some());
        assert!(b.lock().unwrap().try_wait().unwrap().is_some());
        // A process started after quitting began is stopped straight away.
        let late = fake_child();
        let pid = late.id();
        assert!(workers.track(late).is_none());
        assert!(workers.live.lock().unwrap().is_empty());
        #[cfg(unix)]
        {
            let alive = Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().map(|status| status.success()).unwrap_or(false);
            assert!(!alive, "the late process is gone");
        }
        let _ = pid;
    }

    #[test]
    fn stop_all_without_quitting_still_allows_new_connections() {
        let workers = Workers::default();
        let one = workers.track(fake_child()).unwrap();
        workers.stop_all();
        assert!(!workers.is_stopping());
        assert!(one.try_wait().is_some());
        let two = workers.track(fake_child()).expect("new processes are still allowed");
        two.end(Some(&workers));
        assert!(workers.live.lock().unwrap().is_empty());
    }

    #[test]
    fn ending_a_process_takes_it_off_the_list() {
        let workers = Workers::default();
        let tracked = workers.track(fake_child()).unwrap();
        assert_eq!(workers.live.lock().unwrap().len(), 1);
        tracked.end(Some(&workers));
        assert!(workers.live.lock().unwrap().is_empty());
    }

    #[test]
    fn shutting_down_the_prompts_closes_the_relay_and_cancels_waiting_prompts() {
        let prompts = Prompts::default();
        let bridge = relay();
        let (port, gate) = (bridge.port, bridge.gate.clone());
        *prompts.bridge.lock().unwrap() = Some(bridge);
        let (sender, receiver) = std::sync::mpsc::channel();
        prompts.waiting.lock().unwrap().insert(1, ("h".into(), sender));
        prompts.shut_down();
        assert!(gate.is_closed());
        assert_eq!(receiver.recv_timeout(Duration::from_secs(1)).unwrap(), None);
        assert!(prompts.bridge.lock().unwrap().is_none());
        assert!(prompts.waiting.lock().unwrap().is_empty());
        let deadline = Instant::now() + Duration::from_secs(3);
        while TcpStream::connect(("127.0.0.1", port)).is_ok() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::*;
    use crate::run_env::dest::Destination;
    use std::cell::RefCell;

    struct World {
        prompts: Prompts,
        passwords: Passwords,
        route: ask::Route,
        shown: RefCell<Vec<PromptEvent>>,
    }

    impl World {
        fn new(jump: Option<&str>) -> World {
            let to = |user: &str, host: &str, jump: Option<&str>| Destination { user: user.into(), hostname: host.into(), port: 22, proxyjump: jump.map(str::to_owned), proxycommand: None, hostkeyalias: None };
            let route = ask::Route::new(&to("ann", "db", jump), &|_| Some(to("gus", "gate", None)));
            World { prompts: Prompts::default(), passwords: Passwords::default(), route, shown: RefCell::default() }
        }

        /// One prompt of a sign-in; the person, if asked, types `typed`.
        fn ask(&self, attempt: &str, process: u32, prompt: &str, typed: Option<&str>) -> Option<String> {
            let request = PromptRequest { token: String::new(), attempt: attempt.into(), host: "host-1".into(), label: "Database".into(), prompt: prompt.into(), process };
            answer_for(&self.prompts, &self.passwords, &request, Some(self.route.clone()), true, &|event| {
                if event.kind == "closed" { return }
                let (_, sender) = self.prompts.waiting.lock().unwrap().remove(&event.request).unwrap();
                sender.send(typed.map(str::to_owned)).unwrap();
                self.shown.borrow_mut().push(event);
            })
        }

        fn shown(&self) -> Vec<(String, &'static str, bool, bool)> {
            self.shown.borrow_mut().drain(..).map(|event| (event.host, event.kind, event.retry, event.kept)).collect()
        }
    }

    #[test]
    fn each_server_only_gets_the_password_typed_for_it() {
        let world = World::new(Some("gate"));
        assert_eq!(world.ask("1", 7, "gus@gate's password: ", Some("gate-pw")).as_deref(), Some("gate-pw"));
        assert_eq!(world.ask("1", 6, "ann@db's password: ", Some("db-pw")).as_deref(), Some("db-pw"));
        assert_eq!(world.shown(), [("gus@gate".into(), "password", false, true), ("Database".into(), "password", false, true)], "the dialog names the jump host");
        // The next connection fills in both, each in its own place.
        assert_eq!(world.ask("2", 9, "(gus@gate) Password: ", None).as_deref(), Some("gate-pw"));
        assert_eq!(world.ask("2", 8, "ann@db's password: ", None).as_deref(), Some("db-pw"));
        assert!(world.shown().is_empty());
        // Nobody named: asked, and not remembered.
        assert_eq!(world.ask("3", 8, "Password: ", Some("x")).as_deref(), Some("x"));
        assert_eq!(world.shown(), [("Database".into(), "password", false, false)]);
        world.passwords.forget_host("host-1");
        assert_eq!(world.ask("4", 8, "ann@db's password: ", None), None);
        assert_eq!(world.shown().len(), 1);
    }

    #[test]
    fn forgetting_a_server_cancels_its_prompt_and_what_is_typed_there_is_not_kept() {
        let world = World::new(None);
        let request = PromptRequest { token: String::new(), attempt: "1".into(), host: "host-1".into(), label: "Database".into(), prompt: "ann@db's password:".into(), process: 1 };
        let answer = |typed: bool| answer_for(&world.prompts, &world.passwords, &request, Some(world.route.clone()), true, &|event| {
            if event.kind == "closed" { return }
            world.passwords.forget_host("host-1");
            if typed {
                let (_, sender) = world.prompts.waiting.lock().unwrap().remove(&event.request).unwrap();
                sender.send(Some("late".into())).unwrap();
            }
            world.prompts.cancel_host("other");
            world.prompts.cancel_host("host-1");
        });
        assert_eq!(answer(true).as_deref(), Some("late"));
        assert!(world.passwords.0.lock().unwrap().answers.is_empty());
        assert_eq!(answer(false), None);
    }

    #[test]
    fn a_refused_password_is_asked_again_and_not_reused() {
        let world = World::new(None);
        world.ask("1", 5, "ann@db's password: ", Some("wrong"));
        assert_eq!(world.ask("1", 5, "ann@db's password: ", None), None, "cancelled the second time");
        assert_eq!(world.shown(), [("Database".into(), "password", false, true), ("Database".into(), "password", true, true)]);
        assert_eq!(world.ask("1", 5, "ann@db's password: ", Some("x")), None, "cancelling ends the attempt");
        world.ask("2", 5, "ann@db's password: ", Some("right"));
        assert_eq!(world.shown().len(), 1, "the wrong one was forgotten");
    }

    #[test]
    fn a_passphrase_is_kept_as_the_dialog_says_and_works_for_every_hop() {
        let world = World::new(Some("gate"));
        let prompt = "Enter passphrase for key '/h/.ssh/id_codesign': ";
        assert_eq!(world.ask("1", 7, prompt, Some("open")).as_deref(), Some("open"));
        assert_eq!(world.shown(), [("Database".into(), "passphrase", false, true)]);
        assert_eq!(world.ask("1", 6, prompt, None).as_deref(), Some("open"), "the same key for the next server");
        assert_eq!(world.ask("2", 6, prompt, None).as_deref(), Some("open"));
        assert_eq!(world.ask("2", 6, prompt, Some("typed")).as_deref(), Some("typed"), "the same ssh again: it was wrong");
        assert_eq!(world.shown(), [("Database".into(), "passphrase", true, true)]);
    }

    #[test]
    fn codes_are_never_kept() {
        let world = World::new(None);
        world.ask("1", 5, "(ann@db) Verification code: ", Some("123456"));
        world.ask("2", 5, "(ann@db) Verification code: ", Some("654321"));
        assert_eq!(world.shown().iter().map(|event| (event.1, event.3)).collect::<Vec<_>>(), [("code", false), ("code", false)]);
        assert_eq!(world.ask("3", 5, "Accept updated hostkeys? (yes/no): ", None), None);
        assert!(world.shown().is_empty());
    }

    fn new_key(host: &str, print: &str) -> String {
        format!("The authenticity of host '{host} (1.2.3.4)' can't be established.\nED25519 key fingerprint is SHA256:{print}.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ")
    }

    #[test]
    fn a_new_key_is_only_accepted_by_the_person() {
        let world = World::new(Some("gate"));
        assert_eq!(world.ask("1", 7, &new_key("gate", "aaaa"), Some("yes")).as_deref(), Some("yes"));
        assert_eq!(world.ask("1", 6, &new_key("db", "bbbb"), None), None);
        let shown: Vec<_> = world.shown.borrow_mut().drain(..).map(|event| (event.kind, event.key.unwrap())).collect();
        assert_eq!(shown.iter().map(|(kind, key)| (*kind, key.server.as_str(), key.fingerprint.as_str())).collect::<Vec<_>>(), [("key", "gate", "SHA256:aaaa"), ("key", "db", "SHA256:bbbb")]);
        assert_eq!(world.ask("1", 6, "ann@db's password: ", Some("x")), None, "cancelling ends the sign-in");
        // Another connection asks again only about what wasn't accepted, or has another key.
        assert_eq!(world.ask("2", 7, &new_key("gate", "aaaa"), None).as_deref(), Some("yes"));
        assert!(world.shown().is_empty());
        assert_eq!(world.ask("3", 7, &new_key("gate", "cccc"), None), None);
        assert_eq!(world.ask("4", 6, &new_key("db", "bbbb"), None), None);
        assert_eq!(world.shown().len(), 2);
    }

    #[test]
    fn a_question_goes_when_its_sign_in_ends_and_an_old_ssh_is_asked_every_time() {
        let world = World::new(None);
        let ask = |attempt: &str, names_askers: bool, typed: Option<&str>| {
            let request = PromptRequest { token: String::new(), attempt: attempt.into(), host: "host-1".into(), label: "Database".into(), prompt: new_key("db", "aaaa"), process: 1 };
            let kinds = RefCell::new(Vec::new());
            let answer = answer_for(&world.prompts, &world.passwords, &request, Some(world.route.clone()), names_askers, &|event| {
                kinds.borrow_mut().push(event.kind);
                match typed {
                    Some(typed) => world.prompts.waiting.lock().unwrap().remove(&event.request).unwrap().1.send(Some(typed.into())).unwrap(),
                    None => world.prompts.attempts.lock().unwrap().get_mut(attempt).unwrap().cancelled = true,
                }
            });
            (answer, kinds.into_inner())
        };
        assert_eq!(ask("1", true, None), (None, vec!["key", "closed"]));
        assert_eq!(ask("2", false, Some("yes")), (Some("yes".into()), vec!["key"]));
        assert_eq!(ask("3", false, Some("yes")).1, ["key"]);
        assert_eq!(ask("4", true, Some("yes")).1, ["key"]);
        assert!(ask("5", true, None).1.is_empty());
    }
}
