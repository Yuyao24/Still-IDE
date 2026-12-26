//! Pseudo-terminals for local shells and SSH sessions. Several sessions can
//! run at once; each is addressed by an id chosen by the frontend.

use crate::{
    config::Store,
    process::shell,
    ssh,
    workspace::{err, root, Result},
};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use running::Running;
use serde::Serialize;
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};
use tauri::{ipc::{Channel, InvokeResponseBody}, AppHandle, Manager, State};

mod running;

struct Session {
    writer: Box<dyn Write + Send>,
    resize: Box<dyn Fn(u16, u16) -> Result<()> + Send>,
    kill: Box<dyn FnMut() + Send>,
    running: Box<dyn Fn() -> Running + Send>,
}

/// How much output the window may still have to draw before the next is held back.
const WAITING: usize = 512 * 1024;
/// The most output in one message. Every message costs the window about as much as drawing many kilobytes,
/// and Windows hands output over in pieces of at most 4 KB, so they are put together.
const PIECE: usize = 128 * 1024;
/// While the window still draws, how long a small piece waits for more to go with it.
const GATHER: Duration = Duration::from_millis(8);
/// A window that has stopped answering holds a program up no longer than this at a time.
const PATIENCE: Duration = Duration::from_secs(5);

/// Where a terminal's output goes: raw bytes, in order, then its exit code as JSON (null if it has none).
/// A thread of its own sends them, so what is printed while the window is busy goes together.
pub struct Output {
    queue: Mutex<Queue>,
    changed: Condvar,
}

#[derive(Default)]
struct Queue {
    /// Printed, but not sent yet.
    pending: Vec<u8>,
    /// Sent, but not drawn yet.
    waiting: usize,
    /// How the terminal ended, once it has.
    end: Option<Option<u32>>,
    /// Nobody looks at it any more.
    closed: bool,
}

impl Output {
    fn new(channel: Channel<InvokeResponseBody>) -> Arc<Output> {
        let output = Arc::new(Output { queue: Mutex::default(), changed: Condvar::new() });
        let sender = output.clone();
        thread::spawn(move || {
            while let Some(message) = sender.next() {
                let last = matches!(message, InvokeResponseBody::Json(_));
                let _ = channel.send(message);
                if last { break; }
            }
        });
        output
    }

    /// The next message for the window, when it is time for it. None once the terminal is closed.
    fn next(&self) -> Option<InvokeResponseBody> {
        let queue = self.queue.lock().ok()?;
        let queue = self.changed.wait_while(queue, |queue| !queue.closed && queue.pending.is_empty() && queue.end.is_none()).ok()?;
        // With nothing left to draw, output goes at once: typed letters show without a delay.
        let (queue, _) = self.changed.wait_timeout_while(queue, GATHER, |queue| {
            !queue.closed && queue.end.is_none() && queue.waiting > 0 && queue.pending.len() < PIECE
        }).ok()?;
        let (mut queue, late) = self.changed.wait_timeout_while(queue, PATIENCE, |queue| {
            !queue.closed && !queue.pending.is_empty() && queue.waiting >= WAITING
        }).ok()?;
        if queue.closed { return None; }
        // What a window that doesn't answer still has to draw is forgotten, or every next piece would wait too.
        if late.timed_out() { queue.waiting = 0; }
        if queue.pending.is_empty() {
            let code = queue.end?;
            return Some(InvokeResponseBody::Json(serde_json::json!({ "code": code }).to_string()));
        }
        let size = queue.pending.len().min(PIECE);
        let rest = queue.pending.split_off(size);
        let piece = std::mem::replace(&mut queue.pending, rest);
        queue.waiting += size;
        drop(queue);
        self.changed.notify_all();
        Some(InvokeResponseBody::Raw(piece))
    }

    /// Takes output to send. `wait`: first lets the window catch up, so a program that prints faster than
    /// it can draw is slowed down instead of filling the memory.
    fn send(&self, bytes: &[u8], wait: bool) {
        let Ok(queue) = self.queue.lock() else { return };
        let Ok(mut queue) = self.changed.wait_while(queue, |queue| wait && !queue.closed && queue.pending.len() >= PIECE) else { return };
        if queue.closed { return; }
        queue.pending.extend_from_slice(bytes);
        drop(queue);
        self.changed.notify_all();
    }

    fn change(&self, change: impl FnOnce(&mut Queue)) {
        if let Ok(mut queue) = self.queue.lock() { change(&mut queue); }
        self.changed.notify_all();
    }

    fn drew(&self, size: usize) {
        self.change(|queue| queue.waiting = queue.waiting.saturating_sub(size));
    }

    fn ended(&self, code: Option<u32>) {
        self.change(|queue| queue.end = Some(code));
    }

    /// Nobody reads the rest: a program waiting to print it goes on, and ends.
    fn close(&self) {
        self.change(|queue| { queue.closed = true; queue.pending = Vec::new(); });
    }
}

#[derive(Default, Clone)]
pub struct TerminalState {
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    /// Kept apart from the sessions: a server's output can come before its session is ready, and the
    /// window must be able to say what it has drawn while a session is busy writing.
    outputs: Arc<Mutex<HashMap<String, Arc<Output>>>>,
}

fn dimensions(cols: u16, rows: u16) -> PtySize {
    PtySize { cols: cols.max(2), rows: rows.max(2), pixel_width: 0, pixel_height: 0 }
}

impl TerminalState {
    pub fn stop(&self, id: Option<&str>) -> Result<()> {
        if let Ok(mut outputs) = self.outputs.lock() {
            match id {
                Some(id) => if let Some(output) = outputs.remove(id) { output.close(); },
                // When all are stopped the window stays, and is told that they ended.
                None => outputs.values().for_each(|output| output.drew(usize::MAX)),
            }
        }
        let mut sessions = self.sessions.lock().map_err(err)?;
        let ids: Vec<String> = match id {
            Some(id) => vec![id.to_owned()],
            None => sessions.keys().cloned().collect(),
        };
        for id in ids {
            if let Some(mut session) = sessions.remove(&id) {
                (session.kill)();
            }
        }
        Ok(())
    }

    fn output(&self, id: &str) -> Option<Arc<Output>> {
        self.outputs.lock().ok()?.get(id).cloned()
    }

    /// Output from a terminal on a server. It never waits: the connection carries other things too.
    pub fn relayed(&self, id: &str, bytes: Vec<u8>) {
        if let Some(output) = self.output(id) {
            output.send(&bytes, false);
        }
    }

    /// A terminal has ended by itself, or with its connection.
    pub fn ended(&self, id: &str, code: Option<u32>) {
        if let Ok(mut sessions) = self.sessions.lock() { sessions.remove(id); }
        let output = self.outputs.lock().ok().and_then(|mut outputs| outputs.remove(id));
        if let Some(output) = output {
            output.ended(code);
        }
    }
}

#[derive(Serialize)]
pub struct ShellOption {
    name: String,
    path: String,
}

/// Shells installed on this computer, for the terminal settings.
#[tauri::command]
pub fn detect_shells() -> Vec<ShellOption> {
    let mut found = Vec::new();
    let mut add = |name: &str, path: PathBuf| {
        if path.is_file() && !found.iter().any(|item: &ShellOption| item.path == path.to_string_lossy()) {
            found.push(ShellOption { name: name.into(), path: path.to_string_lossy().into_owned() });
        }
    };
    if cfg!(windows) {
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let programs = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        add("PowerShell 7", programs.join(r"PowerShell\7\pwsh.exe"));
        add("Windows PowerShell", system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
        add("Command Prompt", system.join(r"System32\cmd.exe"));
        add("Git Bash", programs.join(r"Git\bin\bash.exe"));
        add("WSL", system.join(r"System32\wsl.exe"));
    } else {
        let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
        for line in listed.lines().map(str::trim).filter(|line| line.starts_with('/')) {
            let path = PathBuf::from(line);
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            if ["zsh", "bash", "fish", "sh", "nu", "pwsh", "tcsh", "ksh"].contains(&name.as_str()) {
                add(&name, path);
            }
        }
    }
    found
}

fn local_shell(preferred: Option<String>) -> CommandBuilder {
    let program = preferred.filter(|path| !path.trim().is_empty() && PathBuf::from(path).is_file()).map(Into::into).unwrap_or_else(shell);
    let name = PathBuf::from(&program).file_stem().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut cmd = CommandBuilder::new(&program);
    if name.contains("powershell") || name == "pwsh" {
        cmd.arg("-NoLogo");
    } else if cfg!(target_os = "macos") && ["zsh", "bash", "fish"].contains(&name.as_str()) {
        // macOS terminals start login shells so the user's profile loads.
        cmd.arg("-l");
    }
    cmd
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn terminal_start(
    app: AppHandle,
    state: State<'_, TerminalState>,
    store: State<'_, Store>,
    root_path: Option<String>,
    id: String,
    cols: u16,
    rows: u16,
    shell: Option<String>,
    ssh_host: Option<String>,
    remote_path: Option<String>,
    container: Option<bool>,
    output: Channel<InvokeResponseBody>,
) -> Result<()> {
    let state = state.inner().clone();
    let store = store.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = match root_path.filter(|path| !path.is_empty()) {
            Some(path) => root(&path)?,
            None => app.path().home_dir().map_err(err)?,
        };
        let output = Output::new(output);
        {
            let mut outputs = state.outputs.lock().map_err(err)?;
            if outputs.contains_key(&id) {
                return Err("This terminal session is already open.".into());
            }
            outputs.insert(id.clone(), output.clone());
        }
        start(&app, &state, &store, &id, cwd, (cols, rows), shell, ssh_host, remote_path, container.unwrap_or(false), output).inspect_err(|_| {
            if let Some(output) = state.outputs.lock().ok().and_then(|mut outputs| outputs.remove(&id)) { output.close(); }
        })
    })
    .await
    .map_err(err)?
}

#[allow(clippy::too_many_arguments)]
fn start(
    app: &AppHandle,
    state: &TerminalState,
    store: &Store,
    id: &str,
    cwd: PathBuf,
    (cols, rows): (u16, u16),
    shell: Option<String>,
    ssh_host: Option<String>,
    remote_path: Option<String>,
    container: bool,
    output: Arc<Output>,
) -> Result<()> {
    let elsewhere = ssh_host.is_some() || container;
    // The terminal's place on a shared SSH connection, kept until it ends.
    let mut seat = None;
    let mut cmd = match ssh_host {
        Some(host) => {
            // Prefer the connection that is already signed in (no second password or code).
            match ssh::relay_terminal(app, store, &host, id, cols, rows, remote_path.as_deref()) {
                Ok(relay) => {
                    let mut close = relay.close;
                    let mut sessions = state.sessions.lock().map_err(err)?;
                    // Closed while it was being opened, or ended at once.
                    if state.output(id).is_none() { close(); return Ok(()); }
                    sessions.insert(id.to_owned(), Session { writer: Box::new(relay.writer), resize: relay.resize, kill: Box::new(move || close()), running: Box::new(|| Running::Unknown) });
                    drop(sessions);
                    ssh::touch(store, &host);
                    return Ok(());
                }
                // Nothing to connect to, or a refused or cancelled login: don't try (or ask) again.
                Err(failed) if failed.connection => return Err(failed.message),
                Err(_) => {}
            }
            let host = ssh::find_host(store, &host)?;
            let mut cmd = CommandBuilder::new(ssh::program());
            let (args, place) = ssh::session_args(app, &host, remote_path.as_deref())?;
            seat = place;
            cmd.args(args);
            for (key, value) in ssh::prompt_env(app, &host) {
                cmd.env(key, value);
            }
            ssh::touch(store, &host.id);
            cmd
        }
        // A shell inside the project's dev container.
        None if container => {
            let (docker, args) = crate::container::terminal_command(&cwd)?;
            let mut cmd = CommandBuilder::new(docker);
            cmd.args(args);
            cmd
        }
        None => {
            let mut cmd = local_shell(shell);
            for (key, value) in crate::git_account::terminal_env(&cwd) { cmd.env(key, value); }
            cmd
        }
    };
    cmd.cwd(crate::process::plain_path(&cwd).as_os_str());
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "Still");

    let pty = native_pty_system().openpty(dimensions(cols, rows)).map_err(err)?;
    let mut reader = pty.master.try_clone_reader().map_err(err)?;
    let writer = pty.master.take_writer().map_err(err)?;
    let mut child = pty.slave.spawn_command(cmd).map_err(err)?;
    drop(pty.slave);
    let mut killer = child.clone_killer();
    let shell = child.process_id();
    let master = Arc::new(Mutex::new(pty.master));
    let sized = master.clone();
    #[cfg(unix)]
    let look = move || running::running(shell, master.lock().ok().and_then(|master| master.process_group_leader()));
    #[cfg(windows)]
    let look = move || { let _keep = &master; running::running(shell) };
    state.sessions.lock().map_err(err)?.insert(id.to_owned(), Session {
        writer,
        resize: Box::new(move |cols, rows| sized.lock().map_err(err)?.resize(dimensions(cols, rows)).map_err(err)),
        kill: Box::new(move || { let _ = killer.kill(); }),
        running: Box::new(move || if elsewhere { Running::Unknown } else { look() }),
    });

    let reader = thread::spawn(move || {
        let mut buffer = vec![0u8; 64 * 1024];
        while let Ok(size) = reader.read(&mut buffer) {
            if size == 0 {
                break;
            }
            output.send(&buffer[..size], true);
        }
    });
    let (state, id) = (state.clone(), id.to_owned());
    thread::spawn(move || {
        let _seat = seat;
        let code = child.wait().ok().map(|status| status.exit_code());
        // Closes the terminal itself, which on Windows is what ends the output.
        if let Ok(mut sessions) = state.sessions.lock() {
            sessions.remove(&id);
        }
        let _ = reader.join();
        state.ended(&id, code);
    });
    Ok(())
}

#[tauri::command]
pub async fn terminal_write(state: State<'_, TerminalState>, id: String, data: String) -> Result<()> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(session) = state.sessions.lock().map_err(err)?.get_mut(&id) {
            session.writer.write_all(data.as_bytes()).and_then(|_| session.writer.flush()).map_err(err)?;
        }
        Ok(())
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub fn terminal_resize(state: State<TerminalState>, id: String, cols: u16, rows: u16) -> Result<()> {
    if let Some(session) = state.sessions.lock().map_err(err)?.get(&id) {
        (session.resize)(cols, rows)?;
    }
    Ok(())
}

#[tauri::command]
pub fn terminal_stop(state: State<TerminalState>, id: String) -> Result<()> {
    state.stop(Some(&id))
}

/// The window has drawn this much of a terminal's output.
#[tauri::command]
pub fn terminal_drew(state: State<TerminalState>, id: String, size: usize) {
    if let Some(output) = state.output(&id) {
        output.drew(size);
    }
}

/// What runs in each open terminal, by its id.
#[tauri::command]
pub async fn terminal_running(state: State<'_, TerminalState>) -> Result<HashMap<String, Running>> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        Ok(state.sessions.lock().map_err(err)?.iter().map(|(id, session)| (id.clone(), (session.running)())).collect())
    })
    .await
    .map_err(err)?
}

#[cfg(all(test, unix))]
mod tests;
