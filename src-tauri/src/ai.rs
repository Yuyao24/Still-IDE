//! Support for the AI chat: the API key lives in the operating system's keychain
//! (Windows Credential Manager, macOS Keychain, Linux kernel keyring), and agent
//! commands run in the project folder with a time limit and captured output.

use crate::{
    process::command,
    process_tree::{piped, supervise, Output, Tree},
    workspace::{err, Result},
};
use serde::Serialize;
use std::{
    io::Read,
    path::Path,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

const SERVICE: &str = "dev.still.editor";

fn entry(provider: &str) -> Result<keyring::Entry> {
    entry_in(SERVICE, provider)
}

/// A provider's key entry under `service`. The app always uses `SERVICE`; tests use their own
/// service, so they never touch real keys.
fn entry_in(service: &str, provider: &str) -> Result<keyring::Entry> {
    if !matches!(provider, "anthropic" | "github" | "openai" | "gemini" | "deepseek" | "kimi") {
        return Err("Unknown AI provider.".into());
    }
    keyring::Entry::new(service, &format!("{provider}-api-key")).map_err(err)
}

/// Whether a key is saved, without returning it. Only the main window may ask (Step 9).
#[tauri::command]
pub fn ai_key_status(webview: tauri::Webview, provider: String) -> Result<bool> {
    crate::ai_http::main_window_only(&webview)?;
    key_status(&entry(&provider)?)
}

fn key_status(entry: &keyring::Entry) -> Result<bool> {
    match entry.get_password() {
        Ok(value) => Ok(!value.is_empty()),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(error) => Err(err(error)),
    }
}

/// The saved key, for Rust only (Step 9): provider requests add it themselves, and there is no
/// command that returns it to the page. Errors are a fixed message, never the store's own text.
pub(crate) fn stored_key(provider: &str) -> Result<Option<zeroize::Zeroizing<String>>> {
    let entry = entry(provider)?;
    key_get(&entry).map(|key| key.filter(|value| !value.is_empty()).map(zeroize::Zeroizing::new)).map_err(|_| "The saved key couldn't be read from the system keychain.".to_string())
}

fn key_get(entry: &keyring::Entry) -> Result<Option<String>> {
    match entry.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(err(error)),
    }
}

/// Saves or removes a key. Only the main window may do this (Step 9).
#[tauri::command]
pub fn ai_key_set(webview: tauri::Webview, provider: String, key: Option<String>) -> Result<()> {
    crate::ai_http::main_window_only(&webview)?;
    key_set(&entry(&provider)?, key)
}

/// Saves a key (replacing any earlier one), or deletes it when `key` is empty; deleting a key
/// that isn't there counts as done.
fn key_set(entry: &keyring::Entry, key: Option<String>) -> Result<()> {
    match key.map(|value| value.trim().to_owned()).filter(|value| !value.is_empty()) {
        Some(value) => entry.set_password(&value).map_err(err),
        None => match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(err(error)),
        },
    }
}

#[derive(Serialize)]
pub struct CommandResult {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    timed_out: bool,
}

fn tail(text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…(earlier output cut)…\n{}", &text[start..])
}

/// The assistant's commands that are running, so that Stop in the chat and quitting can end them.
pub struct Running(Mutex<Vec<Entry>>);

struct Entry {
    /// The page's name for it, unique to each command.
    id: String,
    stop: Arc<AtomicBool>,
}

static RUNNING: Running = Running::new();

impl Running {
    pub const fn new() -> Running {
        Running(Mutex::new(Vec::new()))
    }

    fn list(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add(&self, id: Option<String>) -> Listed<'_> {
        let stop = Arc::new(AtomicBool::new(false));
        self.list().push(Entry { id: id.unwrap_or_default(), stop: stop.clone() });
        Listed { running: self, stop }
    }

    /// Asks one command to stop, and `also` does what else that takes, again and again until it has
    /// ended (or 10 seconds have passed). Stop can overtake the command's own start, so one that isn't
    /// listed yet is waited for briefly.
    pub fn stop(&self, id: &str, also: impl Fn()) {
        let started = Instant::now();
        let mut seen = false;
        while started.elapsed() < Duration::from_secs(if seen { 10 } else { 2 }) {
            let found = self.list().iter().find(|entry| entry.id == id).map(|entry| entry.stop.store(true, Ordering::Relaxed)).is_some();
            if found {
                also();
            } else if seen {
                return;
            }
            seen |= found;
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Asks every command to stop, and waits a moment until they have: what they started outlives
    /// Still on macOS and Linux if Still is gone first. Commands started later aren't affected.
    fn stop_all(&self) {
        let asked: Vec<_> = self.list().iter().map(|entry| entry.stop.clone()).collect();
        for stop in &asked {
            stop.store(true, Ordering::Relaxed);
        }
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end && self.list().iter().any(|entry| asked.iter().any(|other| Arc::ptr_eq(&entry.stop, other))) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// One command's place in the list, for as long as it runs.
pub struct Listed<'a> {
    running: &'a Running,
    stop: Arc<AtomicBool>,
}

impl Listed<'_> {
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        self.running.list().retain(|entry| !Arc::ptr_eq(&entry.stop, &self.stop));
    }
}

/// Stops the assistant's commands when Still quits.
pub fn stop_commands() {
    RUNNING.stop_all();
}

/// Stops one of the assistant's commands and everything it started (Stop in the chat).
#[tauri::command]
pub async fn ai_stop_command(id: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || RUNNING.stop(&id, || {})).await.map_err(err)
}

/// Runs a shell command in the project folder (only after the person approved it in the chat).
#[tauri::command]
pub async fn ai_run_command(root_path: String, command_line: String, timeout_secs: Option<u64>, id: Option<String>) -> Result<CommandResult> {
    run_command(&RUNNING, root_path, command_line, timeout_secs, id).await
}

async fn run_command(running: &'static Running, root_path: String, command_line: String, timeout_secs: Option<u64>, id: Option<String>) -> Result<CommandResult> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = Path::new(&root_path);
        if !root.is_dir() {
            return Err("The project folder is missing.".to_string());
        }
        crate::trust::require(root)?;
        let mut cmd = if cfg!(windows) {
            let mut cmd = command("powershell", root);
            cmd.args(["-NoProfile", "-NonInteractive", "-Command", &command_line]);
            cmd
        } else {
            let mut cmd = command("sh", root);
            cmd.args(["-c", &command_line]);
            cmd
        };
        cmd.stdin(Stdio::null()).envs(crate::git_account::terminal_env(root));
        // The limit covers the whole command: programs it leaves behind that keep its output open are
        // waited for only until then, and are stopped with it.
        let deadline = Instant::now() + Duration::from_secs(timeout_secs.unwrap_or(120).clamp(5, 900));
        // Listed before it starts, so that nothing that stops it can miss it.
        let listed = running.add(id);
        let tree = Tree::spawn(piped(&mut cmd)).map_err(err)?;
        let read = |mut output: Output| { let mut bytes = Vec::new(); let _ = output.read_to_end(&mut bytes); bytes };
        let ended = supervise(tree, || listed.stopped() || Instant::now() > deadline, || {}, read, read);
        if ended.stopped && listed.stopped() {
            return Err("The command was stopped.".into());
        }
        Ok(CommandResult {
            code: ended.code,
            stdout: tail(String::from_utf8_lossy(&ended.stdout).into_owned(), 30000),
            stderr: tail(String::from_utf8_lossy(&ended.stderr).into_owned(), 12000),
            timed_out: ended.stopped,
        })
    })
    .await
    .map_err(err)?
}

#[cfg(all(test, unix))]
mod command_tests {
    use super::*;

    fn run(line: &str) -> (CommandResult, Duration) {
        let started = Instant::now();
        crate::trust::trust_for_test(&std::env::temp_dir());
        let root = std::env::temp_dir().to_string_lossy().into_owned();
        let result = tauri::async_runtime::block_on(ai_run_command(root, line.to_owned(), Some(5), None)).unwrap();
        (result, started.elapsed())
    }

    #[test]
    fn the_time_limit_holds_when_a_program_left_behind_keeps_the_output_open() {
        // `sleep` inherits the output and outlives the shell.
        let (result, took) = run("echo started; sleep 25 & echo $!");
        assert!(took < Duration::from_secs(9), "took {took:?}");
        assert!(result.timed_out);
        assert_child_gone(&result.stdout);
    }

    #[test]
    fn the_time_limit_stops_what_the_command_started() {
        let (result, took) = run("sleep 25 & echo $!; wait");
        assert!(took < Duration::from_secs(9), "took {took:?}");
        assert!(result.timed_out && result.code.is_none());
        assert_child_gone(&result.stdout);
    }

    #[test]
    fn a_finished_command_returns_its_output_and_code() {
        let (result, took) = run("echo out; echo problem >&2; exit 4");
        assert!(took < Duration::from_secs(4), "took {took:?}");
        assert_eq!((result.code, result.timed_out, result.stdout.as_str(), result.stderr.as_str()), (Some(4), false, "out\n", "problem\n"));
    }

    /// Runs a command that starts another program, stops it with `stop` once that runs, and checks
    /// that both are gone.
    fn stopped_by(running: &'static Running, name: &str, stop: impl FnOnce()) {
        crate::trust::trust_for_test(&std::env::temp_dir());
        let file = std::env::temp_dir().join(format!("still-ai-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let line = format!("sleep 25 & echo $! > '{}'; wait", file.display());
        let root = std::env::temp_dir().to_string_lossy().into_owned();
        let id = Some(name.to_owned());
        let command = std::thread::spawn(move || tauri::async_runtime::block_on(run_command(running, root, line, Some(60), id)));
        let end = Instant::now() + Duration::from_secs(10);
        let child = loop {
            let pid = std::fs::read_to_string(&file).unwrap_or_default();
            if pid.ends_with('\n') { break pid }
            assert!(Instant::now() < end, "the command didn't start");
            std::thread::sleep(Duration::from_millis(20));
        };
        let asked = Instant::now();
        stop();
        assert!(asked.elapsed() < Duration::from_secs(3), "gave up waiting");
        assert_child_gone(&child);
        assert!(command.join().unwrap().is_err_and(|error| error.contains("stopped")));
        assert!(running.list().is_empty());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn quitting_stops_a_running_command_and_what_it_started() {
        // Its own list, so the commands of tests running at the same time are left alone.
        static HERE: Running = Running::new();
        stopped_by(&HERE, "quit", || HERE.stop_all());
        // With nothing running there is nothing to wait for.
        let asked = Instant::now();
        HERE.stop_all();
        assert!(asked.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn stop_ends_only_the_command_it_names() {
        static HERE: Running = Running::new();
        let other = HERE.add(Some("other".into()));
        HERE.stop("missing", || {});
        assert!(!other.stopped());
        drop(other);
        stopped_by(&HERE, "stop", || HERE.stop("stop", || {}));
    }

    #[test]
    fn stop_reaches_a_command_that_is_only_just_starting() {
        static HERE: Running = Running::new();
        std::thread::scope(|scope| {
            let stop = scope.spawn(|| HERE.stop("late", || {}));
            std::thread::sleep(Duration::from_millis(200));
            let listed = HERE.add(Some("late".into()));
            let end = Instant::now() + Duration::from_secs(2);
            while !listed.stopped() { assert!(Instant::now() < end, "never asked to stop"); std::thread::sleep(Duration::from_millis(10)); }
            drop(listed);
            stop.join().unwrap();
        });
    }

    /// The last line printed is the child's process id.
    fn assert_child_gone(stdout: &str) {
        let pid = stdout.lines().last().unwrap().trim();
        // A killed orphan may wait a moment for init to reap it; a zombie is gone too.
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            let state = std::process::Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap().stdout;
            let state = String::from_utf8_lossy(&state).trim().to_owned();
            if state.is_empty() || state.starts_with('Z') { return }
            assert!(Instant::now() < end, "process {pid} is still running ({state})");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Windows Credential Manager checks. They work only on their own disposable entries under a
/// separate service name, so real provider keys are never read, changed or deleted, and they
/// never print a stored value (failures say what went wrong, not what was stored).
#[cfg(all(test, windows))]
mod credential_manager_tests {
    use super::{entry_in, key_get, key_set, key_status};

    const TEST_SERVICE: &str = "dev.still.editor.test";

    /// A service name used by one test entry only: unique to this process and this entry.
    ///
    /// Credential Manager is shared by every process of the Windows user, and entries are named
    /// "<user>.<service>". With one fixed service, two test runs at once (a second terminal, an IDE's
    /// test runner, another worktree) shared "openai-api-key.dev.still.editor.test": one run's
    /// cleanup or save landed between the other's deletes and its final read ("nothing should be
    /// left"). The provider part still goes through `entry_in`, as in the app.
    fn unique_service() -> String {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
        format!("{TEST_SERVICE}.{}.{n}.{nanos:x}", std::process::id())
    }

    /// The test's own entry, deleted when the test ends, whether it passed or failed.
    struct Disposable {
        entry: keyring::Entry,
        service: String,
    }

    impl Disposable {
        fn new(provider: &str) -> Self {
            let service = unique_service();
            let entry = entry_in(&service, provider).expect("make the test entry");
            // A name nobody else uses can't hold anything yet; cleared anyway, to be sure.
            let _ = entry.delete_credential();
            Disposable { entry, service }
        }
    }

    impl Drop for Disposable {
        fn drop(&mut self) {
            let _ = self.entry.delete_credential();
        }
    }

    fn marker(label: &str) -> String {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
        format!("STILLTEST-{label}-{}-{nanos:x}", std::process::id())
    }

    #[test]
    fn save_read_update_delete() {
        let test = Disposable::new("anthropic");
        assert!(!key_status(&test.entry).expect("status before saving"), "the test entry should start empty");
        let first = marker("first");
        key_set(&test.entry, Some(first.clone())).expect("save");
        assert!(key_status(&test.entry).expect("status after saving"), "a saved key should report as saved");
        assert!(key_get(&test.entry).expect("read").as_deref() == Some(first.as_str()), "the saved value didn't read back unchanged");
        let second = marker("second");
        key_set(&test.entry, Some(second.clone())).expect("update");
        assert!(key_get(&test.entry).expect("read after update").as_deref() == Some(second.as_str()), "the update didn't replace the first value");
        key_set(&test.entry, None).expect("delete");
        assert!(key_get(&test.entry).expect("read after delete").is_none(), "the entry is still there after deleting it");
        assert!(!key_status(&test.entry).expect("status after delete"), "a deleted key should report as not saved");
    }

    #[test]
    fn deleting_twice_is_fine() {
        let test = Disposable::new("openai");
        key_set(&test.entry, Some(marker("delete"))).expect("save");
        key_set(&test.entry, None).expect("first delete");
        key_set(&test.entry, None).expect("deleting a key that's already gone counts as done");
        assert!(key_get(&test.entry).expect("read").is_none(), "nothing should be left");
    }

    /// Windows keeps at most 2,560 bytes (CRED_MAX_CREDENTIAL_BLOB_SIZE) and keyring stores text
    /// as UTF-16, so the limit is 1,280 UTF-16 units.
    #[test]
    fn longest_key_is_1280_utf16_units() {
        let test = Disposable::new("gemini");
        let longest = "a".repeat(1280);
        key_set(&test.entry, Some(longest.clone())).expect("1,280 units should fit");
        assert!(key_get(&test.entry).expect("read").as_deref() == Some(longest.as_str()), "the longest value didn't read back unchanged");
        assert!(key_set(&test.entry, Some("a".repeat(1281))).is_err(), "1,281 units should be refused");
        assert!(key_get(&test.entry).expect("read after refusal").as_deref() == Some(longest.as_str()), "a refused value must leave the saved one alone");
    }

    /// Characters outside the Basic Multilingual Plane are two UTF-16 units each.
    #[test]
    fn emoji_count_as_two_units() {
        let test = Disposable::new("deepseek");
        let fits = "\u{1F600}".repeat(640);
        assert_eq!(fits.encode_utf16().count(), 1280);
        key_set(&test.entry, Some(fits.clone())).expect("640 emoji (1,280 units) should fit");
        assert!(key_get(&test.entry).expect("read").as_deref() == Some(fits.as_str()), "the emoji value didn't read back unchanged");
        assert!(key_set(&test.entry, Some("\u{1F600}".repeat(641))).is_err(), "641 emoji (1,282 units) should be refused");
    }

    /// The cause of the old flaky failure, made deterministic: another run's entry for the same
    /// provider (another process, or another test) is a different Credential Manager entry, so its
    /// saves and deletes never reach this one. With the old fixed name both were
    /// "openai-api-key.dev.still.editor.test" and this test failed.
    #[test]
    fn another_runs_entry_for_the_same_provider_is_separate() {
        let ours = Disposable::new("openai");
        let theirs = Disposable::new("openai");
        assert_ne!(ours.service, theirs.service, "each test entry has its own service name");
        assert!(ours.service.starts_with(TEST_SERVICE) && ours.service.contains(&std::process::id().to_string()));
        let kept = marker("ours");
        key_set(&ours.entry, Some(kept.clone())).expect("save ours");
        // The other run saves, deletes twice and saves again, as deleting_twice_is_fine and Disposable do.
        key_set(&theirs.entry, Some(marker("theirs"))).expect("save theirs");
        key_set(&theirs.entry, None).expect("delete theirs");
        key_set(&theirs.entry, None).expect("delete theirs again");
        assert!(key_get(&ours.entry).expect("read ours").as_deref() == Some(kept.as_str()), "the other entry's deletes reached ours");
        key_set(&theirs.entry, Some(marker("theirs-again"))).expect("save theirs again");
        key_set(&ours.entry, None).expect("delete ours");
        key_set(&ours.entry, None).expect("delete ours again");
        assert!(key_get(&ours.entry).expect("read ours after deleting").is_none(), "the other entry's save reached ours");
        assert!(key_get(&theirs.entry).expect("read theirs").is_some(), "ours deleted theirs");
    }

    /// Reports how Windows persists the test entry (read-only: nothing about the entry is changed).
    #[test]
    fn credential_persistence() {
        use windows_sys::Win32::Security::Credentials::{
            CredFree, CredReadW, CREDENTIALW, CRED_PERSIST_ENTERPRISE, CRED_PERSIST_LOCAL_MACHINE, CRED_PERSIST_SESSION, CRED_TYPE_GENERIC,
        };
        let test = Disposable::new("kimi");
        key_set(&test.entry, Some(marker("persist"))).expect("save");
        // keyring names Windows entries "<user>.<service>".
        let target: Vec<u16> = format!("kimi-api-key.{}", test.service).encode_utf16().chain(std::iter::once(0)).collect();
        let mut found: *mut CREDENTIALW = std::ptr::null_mut();
        let read = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) };
        assert!(read != 0 && !found.is_null(), "the test entry wasn't found under the expected name");
        let persist = unsafe { (*found).Persist };
        unsafe { CredFree(found as *const core::ffi::c_void) };
        let name = match persist {
            CRED_PERSIST_SESSION => "session",
            CRED_PERSIST_LOCAL_MACHINE => "local machine",
            CRED_PERSIST_ENTERPRISE => "enterprise",
            _ => "unknown",
        };
        println!("Credential Manager persistence for Still's test entry: {persist} ({name})");
        assert!(name != "unknown", "unexpected persistence value {persist}");
    }
}
