//! Debugging Python files: breakpoints, stepping, the call stack, variables and watch
//! expressions. The program runs under a small driver built on Python's own `bdb`, so
//! nothing needs installing. Program output goes through the normal Output pane; the
//! driver and the app talk over a private local socket (JSON lines).
use crate::{
    process::{command, parse_args, plain_path, python, Jobs},
    workspace::{err, relative, resolve, root, Result},
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State};

pub const DRIVER: &str = r#"
import bdb, sys, os, json, socket, reprlib, linecache, traceback, types, re
root = os.path.realpath(os.environ.get('STILL_DEBUG_ROOT', os.getcwd()))
if os.environ.get('STILL_DEBUG_STDIO'):
    # Over SSH there is only stdin and stderr: debugger messages are marked lines on stderr, and
    # commands are marked lines on stdin, set apart from what the program itself reads.
    import io, queue, threading
    commands, typed = queue.Queue(), queue.Queue()
    real_in, real_err = sys.stdin, sys.__stderr__
    def pump():
        for line in real_in:
            if line.startswith('\x1eSTILL '): commands.put(line[7:])
            else: typed.put(line)
        commands.put(None); typed.put(None)
    threading.Thread(target=pump, daemon=True).start()
    class Typed(io.TextIOBase):
        ended = False
        def readable(self): return True
        def readline(self, size=-1):
            if self.ended: return ''
            line = typed.get()
            if line is None: self.ended = True; return ''
            return line
        def read(self, size=-1):
            out = []
            while True:
                line = self.readline()
                if not line: break
                out.append(line)
            return ''.join(out)
    sys.stdin = Typed()
    def send(message):
        real_err.write('\x1eSTILL-DEBUG ' + json.dumps(message) + '\n'); real_err.flush()
    def receive():
        line = commands.get()
        if line is None: raise SystemExit(0)
        return json.loads(line)
else:
    sock = socket.create_connection(('127.0.0.1', int(os.environ['STILL_DEBUG_PORT'])))
    reader = sock.makefile('r', encoding='utf-8'); writer = sock.makefile('w', encoding='utf-8', newline='\n')
    # Shows Still that this is the program it started. Taken out of the environment, so that the
    # program and what it starts don't get it.
    writer.write(os.environ.pop('STILL_DEBUG_TOKEN', '') + '\n'); writer.flush()
    def send(message):
        writer.write(json.dumps(message) + '\n'); writer.flush()
    def receive():
        line = reader.readline()
        if not line: raise SystemExit(0)
        return json.loads(line)
short = reprlib.Repr(); short.maxstring = 160; short.maxother = 160; short.maxlist = 12; short.maxdict = 12; short.maxlevel = 3
def rel(path):
    full = os.path.realpath(path)
    return os.path.relpath(full, root).replace(os.sep, '/') if full.startswith(root + os.sep) else full
def mine(path):
    full = os.path.realpath(path)
    return full.startswith(root + os.sep) and '/site-packages/' not in full.replace(os.sep, '/') and '/.venv/' not in full.replace(os.sep, '/')
def describe(name, value):
    kind = type(value).__name__
    try: text = short.repr(value)
    except Exception as error: text = '<unprintable: %s>' % error
    size = ''
    try:
        if isinstance(value, (list, tuple, dict, set, str, bytes)): size = str(len(value))
    except Exception: pass
    return {'name': name, 'type': kind, 'value': text, 'size': size}
def interesting(name, value):
    return not (name.startswith('__') and name.endswith('__')) and not isinstance(value, types.ModuleType) and not (isinstance(value, (types.FunctionType, type)) and getattr(value, '__module__', '') != '__main__')
class Driver(bdb.Bdb):
    def __init__(self):
        bdb.Bdb.__init__(self)
        self.started = False; self.watches = []; self.frames = []; self.logs = {}; self.pause_on = 'uncaught'
    def user_line(self, frame):
        if not self.started:
            self.started = True
            if not self.entry: self.set_continue(); return
        if not mine(frame.f_code.co_filename): self.set_step(); return
        where = (self.canonic(frame.f_code.co_filename), frame.f_lineno)
        hit = self.get_breaks(*where)
        # A logpoint prints its message (with {expressions} filled in) and carries on.
        if hit and where in self.logs:
            def fill(match):
                try: return describe('', eval(match.group(1), frame.f_globals, frame.f_locals))['value'].strip("'")
                except Exception as error: return '<%s>' % type(error).__name__
            sys.stdout.write(re.sub(r'\{([^{}]+)\}', fill, self.logs[where]) + '\n'); sys.stdout.flush()
            # Only stop here if you were stepping onto this line anyway.
            if not self.stop_here(frame): return
            self.pause(frame, 'step'); return
        self.pause(frame, 'breakpoint' if hit else 'step')
    def user_exception(self, frame, info):
        # 'all' pauses where any exception is raised; 'uncaught' waits to see if it escapes (see the end).
        if self.pause_on != 'all' or not mine(frame.f_code.co_filename): return
        kind, value, _ = info
        if kind in (StopIteration, GeneratorExit, KeyboardInterrupt, SystemExit): return
        self.pause(frame, 'exception', '%s: %s' % (kind.__name__, value))
    def pause(self, frame, reason, detail=''):
        stack, index = self.get_stack(frame, None)
        self.frames = [entry for entry in stack if mine(entry[0].f_code.co_filename)]
        self.report(len(self.frames) - 1, reason, detail)
        while True:
            command = receive()
            op = command.get('op')
            if op == 'continue': self.set_continue(); return
            if op == 'next': self.set_next(frame); return
            if op == 'step': self.set_step(); return
            if op == 'out': self.set_return(frame); return
            if op == 'stop': self.set_quit(); return
            if op == 'frame': self.report(int(command.get('index', 0)), reason, detail)
            elif op == 'breakpoints': self.breakpoints(command.get('items', []))
            elif op == 'watches': self.watches = list(command.get('items', [])); self.report(self.selected, reason, detail)
            elif op == 'eval':
                target = self.frames[self.selected][0] if self.frames else frame
                try:
                    try: result = eval(command.get('expression', ''), target.f_globals, target.f_locals); value = describe('', result)['value']
                    except SyntaxError: exec(command.get('expression', ''), target.f_globals, target.f_locals); value = ''
                    send({'event': 'eval', 'expression': command.get('expression', ''), 'value': value, 'ok': True})
                except Exception as error:
                    send({'event': 'eval', 'expression': command.get('expression', ''), 'value': '%s: %s' % (type(error).__name__, error), 'ok': False})
    def report(self, index, reason, detail):
        index = max(0, min(index, len(self.frames) - 1)) if self.frames else 0
        self.selected = index
        if not self.frames: return
        frame, line = self.frames[index]
        local = [describe(name, value) for name, value in frame.f_locals.items() if interesting(name, value)]
        globs = [] if frame.f_globals is frame.f_locals else [describe(name, value) for name, value in frame.f_globals.items() if interesting(name, value)]
        watched = []
        for expression in self.watches:
            try: watched.append(dict(describe(expression, eval(expression, frame.f_globals, frame.f_locals)), ok=True))
            except Exception as error: watched.append({'name': expression, 'type': '', 'value': '%s: %s' % (type(error).__name__, error), 'size': '', 'ok': False})
        top = self.frames[-1]
        send({'event': 'stopped', 'reason': reason, 'detail': detail, 'file': rel(top[0].f_code.co_filename), 'line': top[1],
              'frame': index, 'frameFile': rel(frame.f_code.co_filename), 'frameLine': line,
              'stack': [{'name': entry[0].f_code.co_name if entry[0].f_code.co_name != '<module>' else '(module)', 'file': rel(entry[0].f_code.co_filename), 'line': entry[1]} for entry in self.frames],
              'locals': local[:300], 'globals': globs[:300], 'watches': watched})
    def breakpoints(self, items):
        self.clear_all_breaks(); self.logs = {}
        for item in items:
            path = self.canonic(os.path.join(root, item['file']) if not os.path.isabs(item['file']) else item['file'])
            line = int(item['line'])
            self.set_break(path, line, cond=(item.get('condition') or None))
            if item.get('log'): self.logs[(path, line)] = item['log']
    def post_mortem(self, tb, detail):
        # The program stopped with an uncaught exception: show where, and let the frames be explored.
        stack, _ = self.get_stack(None, tb)
        self.frames = [entry for entry in stack if mine(entry[0].f_code.co_filename)]
        if not self.frames: return
        self.report(len(self.frames) - 1, 'exception', detail)
        while True:
            command = receive()
            op = command.get('op')
            if op in ('continue', 'next', 'step', 'out', 'stop'): return
            if op == 'frame': self.report(int(command.get('index', 0)), 'exception', detail)
            elif op == 'watches': self.watches = list(command.get('items', [])); self.report(self.selected, 'exception', detail)
            elif op == 'eval':
                target = self.frames[self.selected][0]
                try:
                    try: value = describe('', eval(command.get('expression', ''), target.f_globals, target.f_locals))['value']
                    except SyntaxError: exec(command.get('expression', ''), target.f_globals, target.f_locals); value = ''
                    send({'event': 'eval', 'expression': command.get('expression', ''), 'value': value, 'ok': True})
                except Exception as error:
                    send({'event': 'eval', 'expression': command.get('expression', ''), 'value': '%s: %s' % (type(error).__name__, error), 'ok': False})
setup = receive()
driver = Driver()
driver.entry = bool(setup.get('stopOnEntry'))
driver.pause_on = setup.get('pauseOn') or 'uncaught'
driver.breakpoints(setup.get('breakpoints', []))
driver.watches = list(setup.get('watches', []))
target = os.path.abspath(sys.argv[1])
sys.argv = sys.argv[1:]
sys.path.insert(0, os.path.dirname(target))
source = open(target, 'rb').read()
code = compile(source, target, 'exec')
scope = {'__name__': '__main__', '__file__': target, '__builtins__': __builtins__}
send({'event': 'started'})
try:
    driver.run(code, scope)
except bdb.BdbQuit:
    pass
except SystemExit:
    raise
except BaseException as error:
    traceback.print_exc()
    if driver.pause_on == 'uncaught':
        try: driver.post_mortem(sys.exc_info()[2], '%s: %s (uncaught)' % (type(error).__name__, error))
        except SystemExit: pass
    sys.exit(1)
finally:
    try: send({'event': 'ended'})
    except Exception: pass
"#;

/// Each running debug session takes commands from the panel through a channel: the Python driver
/// gets them over its socket, the Java session turns them into jdb commands.
#[derive(Default, Clone)]
pub struct Debuggers(pub Arc<Mutex<HashMap<String, mpsc::Sender<serde_json::Value>>>>);

/// How long a connection may take to show the token.
const TOKEN_WAIT: Duration = Duration::from_secs(10);
/// Connections checked at the same time; more than this are closed at once.
const MOST_CHECKED: usize = 32;

/// Waits for the driver's connection: the one that sends `token` as its first line. Any program on this
/// computer can connect to the port, also another person's, and the driver runs whatever it is told.
/// Others get nothing and don't hold it up. None once `ended` is set.
fn accept_driver(listener: TcpListener, token: &str, ended: &AtomicBool) -> Option<BufReader<TcpStream>> {
    listener.set_nonblocking(true).ok()?;
    let (found, driver) = mpsc::channel();
    let checking = Arc::new(());
    while !ended.load(Ordering::Relaxed) {
        while let Ok((stream, _)) = listener.accept() {
            if Arc::strong_count(&checking) > MOST_CHECKED { continue }
            let (found, token, checking) = (found.clone(), token.to_owned(), checking.clone());
            thread::spawn(move || {
                if let Some(reader) = check_driver(stream, &token) { let _ = found.send(reader); }
                drop(checking);
            });
        }
        if let Ok(reader) = driver.recv_timeout(Duration::from_millis(20)) { return Some(reader) }
    }
    None
}

/// The connection, ready to read messages from, if it sends `token` as its first line in time.
fn check_driver(stream: TcpStream, token: &str) -> Option<BufReader<TcpStream>> {
    // On Windows and macOS it is non-blocking like the listener it came from.
    stream.set_nonblocking(false).ok()?;
    let end = Instant::now() + TOKEN_WAIT;
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    // One byte more than it needs: the end of the line.
    while line.len() <= token.len() {
        let left = end.checked_duration_since(Instant::now()).filter(|left| !left.is_zero())?;
        reader.get_ref().set_read_timeout(Some(left)).ok()?;
        let mut byte = [0u8];
        reader.read_exact(&mut byte).ok()?;
        if byte[0] == b'\n' { break }
        line.push(byte[0]);
    }
    if !crate::ssh::tokens_match(&line, token.as_bytes()) { return None }
    reader.get_ref().set_read_timeout(None).ok()?;
    Some(reader)
}

#[derive(Deserialize)]
pub struct Breakpoint {
    file: String,
    line: u32,
    #[serde(default)]
    condition: Option<String>,
    #[serde(default)]
    log: Option<String>,
}

/// Runs a Python or Java file under the debugger. Output streams to the Output pane like a normal run;
/// pauses, stacks and variables arrive as `debug-event`s.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn debug_start(
    app: AppHandle,
    jobs: State<Jobs>,
    root_path: String,
    path: String,
    id: String,
    breakpoints: Vec<Breakpoint>,
    watches: Vec<String>,
    stop_on_entry: bool,
    args: Option<String>,
    env_token: String,
    legacy_proof: Option<String>,
    pause_on: Option<String>,
) -> Result<()> {
    let cwd = root(&root_path)?;
    crate::trust::require(&cwd)?;
    let file = resolve(&cwd, &path)?;
    relative(&path)?;
    let args = parse_args(args)?;
    let debugger = crate::run_env::launch::debugger_for(&path)
        .ok_or("The debugger works with Python and Java files.")?;
    let target = crate::run_env::FileRef {
        root: root_path.clone(),
        host_id: None,
        path: path.clone(),
    };
    let permit = crate::run_env::launch::redeem_for(
        &app,
        &env_token,
        legacy_proof.as_deref(),
        &target,
        crate::run_env::launch::Op::Debug(debugger),
        "local",
    )?;
    let env_dir = cwd.clone();
    let pause_on = pause_on.unwrap_or_else(|| "uncaught".into());
    if path.ends_with(".java") {
        let (sender, commands) = mpsc::channel();
        app.state::<Debuggers>().0.lock().map_err(err)?.insert(id.clone(), sender);
        let setup = serde_json::json!({
            "breakpoints": breakpoints.iter().map(|item| serde_json::json!({ "file": item.file, "line": item.line, "condition": item.condition, "log": item.log })).collect::<Vec<_>>(),
            "watches": watches,
            "stopOnEntry": stop_on_entry,
            "pauseOn": pause_on,
        });
        let events = app.clone();
        let sessions = app.state::<Debuggers>().inner().clone();
        let session_id = id.clone();
        return jobs.start(app, id, true, move |job| {
            job.use_permit(permit, Some(env_dir));
            let result = crate::jdebug::run(job, events, session_id.clone(), &cwd, &file, &path, setup, &args, commands);
            if let Ok(mut map) = sessions.0.lock() { map.remove(&session_id); }
            result
        });
    }
    if !path.ends_with(".py") {
        return Err("The debugger works with Python and Java files.".into());
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(err)?;
    let port = listener.local_addr().map_err(err)?.port();
    let setup = serde_json::json!({
        "breakpoints": breakpoints.iter().map(|item| serde_json::json!({ "file": item.file, "line": item.line, "condition": item.condition, "log": item.log })).collect::<Vec<_>>(),
        "watches": watches,
        "stopOnEntry": stop_on_entry,
        "pauseOn": pause_on,
    });
    let token = crate::ssh::random_token().ok_or("The debugger couldn't be started safely. Try again.")?;
    let ended = Arc::new(AtomicBool::new(false));
    // The driver connects back once; its messages become events for the window.
    let sessions = app.state::<Debuggers>().inner().clone();
    let events = app.clone();
    let session_id = id.clone();
    let (expected, over) = (token.clone(), ended.clone());
    thread::spawn(move || {
        let Some(reader) = accept_driver(listener, &expected, &over) else { return };
        let Ok(mut writer) = reader.get_ref().try_clone() else { return };
        let _ = writer.write_all(format!("{setup}\n").as_bytes());
        let (sender, commands) = mpsc::channel::<serde_json::Value>();
        if let Ok(mut map) = sessions.0.lock() {
            map.insert(session_id.clone(), sender);
        }
        thread::spawn(move || {
            for command in commands {
                if writer.write_all(format!("{command}\n").as_bytes()).is_err() { break }
            }
        });
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&line) {
                value["id"] = serde_json::Value::String(session_id.clone());
                let _ = events.emit("debug-event", value);
            }
        }
        if let Ok(mut map) = sessions.0.lock() {
            map.remove(&session_id);
        }
        let _ = events.emit("debug-event", serde_json::json!({ "id": session_id, "event": "ended" }));
    });
    let root_for_driver = plain_path(&cwd).into_owned();
    let over = ended.clone();
    let started = jobs.start(app, id, true, move |job| {
        // However it ends, nothing more is waited for.
        let _over = Over(over);
        job.use_permit(permit, Some(env_dir));
        let (program, _, _) = python(&cwd).ok_or("Python 3 was not found on PATH or in .venv.")?;
        let mut cmd = command(program, &cwd);
        cmd.env("PYTHONIOENCODING", "utf-8")
            .env("STILL_DEBUG_PORT", port.to_string())
            .env("STILL_DEBUG_TOKEN", &token)
            .env("STILL_DEBUG_ROOT", &root_for_driver)
            .args(["-u", "-c", DRIVER])
            .arg(plain_path(&file).as_ref())
            .args(&args);
        job.emit("command", format!("$ debug {path}\n"));
        let (code, _) = job.run_last(&mut cmd, false)?;
        Ok((code, Vec::new()))
    });
    if started.is_err() { ended.store(true, Ordering::Relaxed); }
    started
}

/// Says that the program has ended when it goes away.
struct Over(Arc<AtomicBool>);
impl Drop for Over {
    fn drop(&mut self) { self.0.store(true, Ordering::Relaxed); }
}

/// Sends a command to a paused program: continue, next, step, out, stop, frame, eval, watches, breakpoints.
#[tauri::command]
pub fn debug_send(state: State<Debuggers>, id: String, command: serde_json::Value) -> Result<()> {
    let map = state.0.lock().map_err(err)?;
    if let Some(sender) = map.get(&id) {
        let _ = sender.send(command);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listen() -> (TcpListener, u16) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }

    #[test]
    fn only_the_program_with_the_token_becomes_the_debugger() {
        let (listener, port) = listen();
        // Connected first, as another person's program would: one says nothing, others guess.
        let silent = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut wrong = TcpStream::connect(("127.0.0.1", port)).unwrap();
        wrong.write_all(b"not-it\n{\"event\":\"started\"}\n").unwrap();
        let mut long = TcpStream::connect(("127.0.0.1", port)).unwrap();
        long.write_all(b"the-token-and-more\n").unwrap();
        let mut right = TcpStream::connect(("127.0.0.1", port)).unwrap();
        right.write_all(b"the-token\nhello\n").unwrap();
        let started = Instant::now();
        let reader = accept_driver(listener, "the-token", &AtomicBool::new(false)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(5), "the silent one held it up");
        assert_eq!(reader.get_ref().peer_addr().unwrap(), right.local_addr().unwrap());
        assert_eq!(reader.lines().next().unwrap().unwrap(), "hello");
        // The ones that failed were closed without being told anything.
        for mut other in [wrong, long] {
            other.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut got = Vec::new();
            let _ = other.read_to_end(&mut got);
            assert!(got.is_empty());
        }
        drop(silent);
    }

    #[test]
    fn stops_waiting_when_the_program_ends() {
        let (listener, port) = listen();
        assert!(accept_driver(listener, "the-token", &AtomicBool::new(true)).is_none());
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "the port is still open");
    }

    /// The real driver: it is let in, runs the program, and the program can't see the token.
    #[test]
    fn the_driver_shows_the_token_and_hides_it_from_the_program() {
        let folder = std::env::temp_dir().join(format!("still-debug-token-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("seen.py");
        std::fs::write(&file, "import os\nprint('token' if 'STILL_DEBUG_TOKEN' in os.environ else 'nothing')\n").unwrap();
        let Some((program, _, _)) = python(&folder) else { return };
        let (listener, port) = listen();
        let child = command(program, &folder)
            .env("STILL_DEBUG_PORT", port.to_string()).env("STILL_DEBUG_TOKEN", "the-token").env("STILL_DEBUG_ROOT", &folder)
            .args(["-u", "-c", DRIVER]).arg(&file)
            .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        let ended = Arc::new(AtomicBool::new(false));
        let limit = ended.clone();
        thread::spawn(move || { thread::sleep(Duration::from_secs(30)); limit.store(true, Ordering::Relaxed); });
        let reader = accept_driver(listener, "the-token", &ended).expect("the driver connects");
        reader.get_ref().try_clone().unwrap().write_all(b"{\"breakpoints\":[]}\n").unwrap();
        let events: Vec<String> = reader.lines().map_while(|line| line.ok()).collect();
        let output = child.wait_with_output().unwrap();
        let _ = std::fs::remove_dir_all(&folder);
        assert!(events[0].contains("started"), "{events:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "nothing", "{}", String::from_utf8_lossy(&output.stderr));
    }
}
