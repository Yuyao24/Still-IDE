//! Language servers. Still starts one per project and language when a matching server is
//! installed (Pyright for Python, jdtls for Java, typescript-language-server for JavaScript and
//! TypeScript, rust-analyzer, gopls, clangd) and passes LSP messages between it and the editor.
//! The protocol itself (initialize, completion, hover, rename…) is handled in the frontend.
use crate::{
    process::command,
    process_tree::Tree,
    tools::find,
    workspace::{err, root, Result},
};
use serde::Serialize;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{ChildStdin, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State};

/// How often a running server is checked on.
const CHECK: Duration = Duration::from_millis(500);

struct Server {
    /// Which start this was: one started again has the same id.
    run: u64,
    stdin: Arc<Mutex<ChildStdin>>,
    /// The server and every program it started (a wrapper's node or Java, a build): dropping it stops them all.
    tree: Tree,
    name: String,
}

#[derive(Default, Clone)]
pub struct Servers(Arc<Mutex<HashMap<String, Server>>>);

impl Servers {
    /// Takes one start of a server off the list, if it is still on it (and `when` holds). Dropping what
    /// this returns stops everything the server started, so do that without holding the list.
    fn take(&self, id: &str, run: u64, when: impl FnOnce(&mut Server) -> bool) -> Option<Server> {
        let mut map = self.0.lock().ok()?;
        if map.get_mut(id).is_some_and(|server| server.run == run && when(server)) { map.remove(id) } else { None }
    }

    fn has(&self, id: &str, run: u64) -> bool {
        self.0.lock().is_ok_and(|map| map.get(id).is_some_and(|server| server.run == run))
    }

    pub fn stop_all(&self) {
        if let Ok(mut map) = self.0.lock() { map.clear(); }
    }
}

#[derive(Serialize)]
pub struct Started {
    id: String,
    name: String,
}

#[derive(Serialize, Clone)]
struct Message {
    id: String,
    message: String,
}

#[derive(Serialize, Clone)]
struct Exited {
    id: String,
    log: String,
}

/// The servers Still knows for a language, best first: (command, arguments, display name).
fn candidates(app: &AppHandle, language: &str, cwd: &Path) -> Vec<(&'static str, Vec<String>, &'static str)> {
    let stdio = || vec!["--stdio".to_owned()];
    match language {
        "python" => vec![
            ("basedpyright-langserver", stdio(), "basedpyright"),
            ("pyright-langserver", stdio(), "Pyright"),
            ("pylsp", vec![], "python-lsp-server"),
            ("jedi-language-server", vec![], "Jedi"),
        ],
        "java" => {
            // jdtls keeps its index in a data folder per project, outside the project.
            let data = app.path().app_cache_dir().map(|dir| dir.join("jdtls").join(format!("{:016x}", hash(&cwd.to_string_lossy())))).unwrap_or_else(|_| std::env::temp_dir().join("still-jdtls"));
            vec![("jdtls", vec!["-data".to_owned(), data.to_string_lossy().into_owned()], "Eclipse JDT")]
        }
        "javascript" | "typescript" => vec![("typescript-language-server", stdio(), "TypeScript")],
        "rust" => vec![("rust-analyzer", vec![], "rust-analyzer")],
        "go" => vec![("gopls", vec![], "gopls")],
        "cpp" | "c" => vec![("clangd", vec![], "clangd")],
        _ => vec![],
    }
}

fn hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Which server would run for a language in this project, if any is installed.
#[tauri::command]
pub fn lsp_available(app: AppHandle, root_path: String, language: String) -> Result<Option<String>> {
    let cwd = root(&root_path)?;
    if !crate::trust::is_trusted(&cwd) { return Ok(None) }
    Ok(candidates(&app, &language, &cwd).into_iter().find(|(program, _, _)| find(&cwd, program).is_some()).map(|(_, _, name)| name.to_owned()))
}

/// Starts the language server for a project and language (or returns the running one).
/// `None` means no server for that language is installed.
#[tauri::command]
pub fn lsp_start(app: AppHandle, servers: State<Servers>, root_path: String, language: String) -> Result<Option<Started>> {
    let cwd = root(&root_path)?;
    // Also for a server that isn't the project's own: they run its build scripts and plugins.
    crate::trust::require(&cwd)?;
    let id = format!("{language}:{}", cwd.to_string_lossy());
    {
        let mut map = servers.0.lock().map_err(err)?;
        if let Some(server) = map.get_mut(&id) {
            if !server.tree.exited() {
                return Ok(Some(Started { id, name: server.name.clone() }));
            }
            map.remove(&id);
        }
    }
    let Some((program, args, name)) = candidates(&app, &language, &cwd).into_iter().find_map(|(program, args, name)| find(&cwd, program).map(|path| (path, args, name))) else {
        return Ok(None);
    };
    let mut cmd = command(&program, &cwd);
    cmd.args(&args);
    spawn(&app, &servers, id, name, cmd, None).map(Some)
}

/// Is a server with this id still running? (Then it is reused.)
pub fn running(servers: &Servers, id: &str) -> Option<Started> {
    let mut map = servers.0.lock().ok()?;
    let server = map.get_mut(id)?;
    if !server.tree.exited() { return Some(Started { id: id.to_owned(), name: server.name.clone() }) }
    map.remove(id);
    None
}

/// Starts a server process (local, or `ssh … server` for a project on a server) and relays its messages.
/// `seat` is its place on a shared SSH connection, kept until it ends.
pub fn spawn(app: &AppHandle, servers: &Servers, id: String, name: &str, cmd: std::process::Command, seat: Option<crate::ssh::Seat>) -> Result<Started> {
    let (messages, exits) = (app.clone(), app.clone());
    let (message_id, exit_id) = (id.clone(), id.clone());
    launch(
        servers,
        &id,
        name,
        cmd,
        move |message| { let _ = messages.emit("lsp-message", Message { id: message_id.clone(), message }); },
        move |log| {
            drop(seat);
            let _ = exits.emit("lsp-exit", Exited { id: exit_id, log });
        },
    )?;
    Ok(Started { id, name: name.to_owned() })
}

/// Starts the process and calls `message` for each of its messages, then `ended` with the end of its log.
/// However it ends, what it started is stopped with it.
fn launch(servers: &Servers, id: &str, name: &str, mut cmd: std::process::Command, message: impl Fn(String) + Send + 'static, ended: impl FnOnce(String) + Send + 'static) -> Result<()> {
    static RUNS: AtomicU64 = AtomicU64::new(0);
    let run = RUNS.fetch_add(1, Ordering::Relaxed);
    let mut tree = Tree::spawn(cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())).map_err(err)?;
    let stdout = tree.child.stdout.take().ok_or("The language server has no output.")?;
    let stderr = tree.child.stderr.take();
    let stdin = Arc::new(Mutex::new(tree.child.stdin.take().ok_or("The language server takes no input.")?));
    // On the list before anything below looks for it there.
    let replaced = servers.0.lock().map_err(err)?.insert(id.to_owned(), Server { run, stdin, tree, name: name.to_owned() });
    drop(replaced);
    let log = Arc::new(Mutex::new(String::new()));
    if let Some(stderr) = stderr {
        let log = log.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(|line| line.ok()) {
                if let Ok(mut text) = log.lock() {
                    text.push_str(&line);
                    text.push('\n');
                    if text.len() > 16_000 { let cut = text.len() - 8_000; *text = text[cut..].to_owned(); }
                }
            }
        });
    }
    // Its output alone doesn't tell when a server has ended: programs it started may hold that open.
    // Stopping them closes it, and the reader below then reports the end.
    let (watched, watched_id) = (servers.clone(), id.to_owned());
    std::thread::spawn(move || {
        while watched.has(&watched_id, run) {
            if let Some(crashed) = watched.take(&watched_id, run, |server| server.tree.exited()) {
                drop(crashed);
                return;
            }
            std::thread::sleep(CHECK);
        }
    });
    let (servers, id) = (servers.clone(), id.to_owned());
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            // Headers, then a blank line, then exactly Content-Length bytes of JSON.
            let mut length: Option<usize> = None;
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => { length = None; break; }
                    Ok(_) => {}
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    if length.is_some() { break } else { continue }
                }
                if let Some((key, value)) = trimmed.split_once(':') {
                    if key.eq_ignore_ascii_case("content-length") { length = value.trim().parse().ok(); }
                }
            }
            let Some(length) = length else { break };
            let mut body = vec![0u8; length];
            if reader.read_exact(&mut body).is_err() { break }
            message(String::from_utf8_lossy(&body).into_owned());
        }
        // Without output it is of no use any more, even if it hasn't quite ended yet. Off the list
        // before the end is told, so starting it again doesn't find this one.
        drop(servers.take(&id, run, |_| true));
        let text = log.lock().map(|text| text.clone()).unwrap_or_default();
        ended(text.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
    });
    Ok(())
}

#[tauri::command]
pub fn lsp_send(servers: State<Servers>, id: String, message: String) -> Result<()> {
    let stdin = servers.0.lock().map_err(err)?.get(&id).map(|server| server.stdin.clone()).ok_or("The language server is not running.")?;
    let mut pipe = stdin.lock().map_err(err)?;
    pipe.write_all(format!("Content-Length: {}\r\n\r\n", message.len()).as_bytes()).map_err(err)?;
    pipe.write_all(message.as_bytes()).map_err(err)?;
    pipe.flush().map_err(err)
}

#[tauri::command]
pub fn lsp_stop(servers: State<Servers>, id: String) -> Result<()> {
    if let Some(server) = servers.0.lock().map_err(err)?.remove(&id) {
        // Ask politely first; the frontend has already sent shutdown/exit when it could. Then it and
        // whatever it left running are stopped.
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            drop(server);
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
