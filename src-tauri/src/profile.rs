//! Profiling Python files: the program runs as usual (output, input, the Stop button) while a
//! sampler records the main thread's call stack about every other millisecond. The stacks come back as
//! JSON for the flame graph. Sampling costs about a fifth more time and shows whole call paths.
use crate::{
    process::{command, parse_args, plain_path, python, Jobs},
    workspace::{relative, resolve, root, Result},
};
use std::{path::Path, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, State};

/// How long a stopped program gets to hand over what was recorded.
const HAND_OVER: Duration = Duration::from_secs(2);

/// Both scripts end with their result in STILL_PROFILE_OUT, written under another name first so it is
/// never read half-written. When the file STILL_PROFILE_STOP appears, Stop was pressed: they write
/// what they have so far, and Still then stops the program.
const SAMPLER: &str = r#"
import collections, json, os, runpy, sys, threading, time
target = os.path.abspath(sys.argv[1])
out = os.environ.get('STILL_PROFILE_OUT')
root = os.path.abspath(os.environ.get('STILL_PROFILE_ROOT') or os.getcwd())
sys.argv = sys.argv[1:]
sys.path.insert(0, os.path.dirname(target))
main = threading.main_thread().ident
counts = collections.Counter()
interval = 0.001
done = threading.Event()
stop_file = os.environ.get('STILL_PROFILE_STOP')
saving = threading.Lock()
saved = False
def place(filename):
    path = os.path.abspath(filename)
    if path.startswith(root + os.sep):
        return os.path.relpath(path, root).replace(os.sep, '/'), True
    return path, False
def save():
    global saved
    with saving:
        if saved or not out:
            return
        saved = True
        elapsed = time.perf_counter() - started
        frames, index, samples = [], {}, []
        for stack, count in list(counts.items()):
            ids = []
            for name, filename, line in stack:
                key = (name, filename, line)
                if key not in index:
                    path, mine = place(filename)
                    index[key] = len(frames)
                    frames.append({'name': name, 'file': path, 'line': line, 'mine': mine})
                ids.append(index[key])
            samples.append({'stack': ids, 'count': count})
        with open(out + '.part', 'w', encoding='utf-8') as handle:
            json.dump({'elapsed': elapsed, 'interval': interval, 'frames': frames, 'samples': samples}, handle)
        os.replace(out + '.part', out)
def sample():
    looked = 0
    while not done.is_set():
        now = time.monotonic()
        if stop_file and now - looked > 0.05:
            looked = now
            if os.path.exists(stop_file):
                save()
                return
        frame = sys._current_frames().get(main)
        stack = []
        while frame is not None:
            code = frame.f_code
            stack.append((code.co_name, code.co_filename, code.co_firstlineno))
            frame = frame.f_back
        stack.reverse()
        # Start at the program's own module: drop runpy and this sampler.
        for index, (name, filename, line) in enumerate(stack):
            if os.path.abspath(filename) == target:
                stack = stack[index:]
                break
        else:
            stack = []
        if stack:
            counts[tuple(stack)] += 1
        done.wait(interval)
sys.setswitchinterval(0.0005)
thread = threading.Thread(target=sample, daemon=True)
started = time.perf_counter()
thread.start()
code = 0
try:
    runpy.run_path(target, run_name='__main__')
except SystemExit as stop:
    code = stop.code if isinstance(stop.code, int) else (0 if stop.code is None else 1)
finally:
    done.set()
    thread.join(0.5)
    save()
sys.exit(code)
"#;

/// Memory: tracemalloc records where allocations happen; at the end, the lines holding the most
/// memory (and the peak) come back for a table.
const MEMORY: &str = r#"
import json, linecache, os, runpy, sys, threading, time, tracemalloc
target = os.path.abspath(sys.argv[1])
out = os.environ.get('STILL_PROFILE_OUT')
root = os.path.abspath(os.environ.get('STILL_PROFILE_ROOT') or os.getcwd())
sys.argv = sys.argv[1:]
sys.path.insert(0, os.path.dirname(target))
done = threading.Event()
stop_file = os.environ.get('STILL_PROFILE_STOP')
saving = threading.Lock()
saved = False
def save():
    global saved
    with saving:
        if saved or not out:
            return
        saved = True
        elapsed = time.perf_counter() - started
        snapshot = tracemalloc.take_snapshot()
        current, peak = tracemalloc.get_traced_memory()
        snapshot = snapshot.filter_traces([tracemalloc.Filter(False, tracemalloc.__file__), tracemalloc.Filter(False, '<frozen *>'), tracemalloc.Filter(False, '<string>'), tracemalloc.Filter(False, '<*>'), tracemalloc.Filter(False, runpy.__file__), tracemalloc.Filter(False, threading.__file__)])
        top = []
        stats = snapshot.statistics('lineno')
        # The project's own lines first, then the rest.
        stats = [stat for stat in stats if os.path.abspath(stat.traceback[0].filename).startswith(root + os.sep)][:30] + [stat for stat in stats if not os.path.abspath(stat.traceback[0].filename).startswith(root + os.sep)][:10]
        for stat in stats:
            frame = stat.traceback[0]
            path = os.path.abspath(frame.filename)
            mine = path.startswith(root + os.sep)
            top.append({'file': os.path.relpath(path, root).replace(os.sep, '/') if mine else path, 'line': frame.lineno, 'size': stat.size, 'count': stat.count, 'mine': mine, 'code': linecache.getline(frame.filename, frame.lineno).strip()[:120]})
        with open(out + '.part', 'w', encoding='utf-8') as handle:
            json.dump({'kind': 'memory', 'elapsed': elapsed, 'current': current, 'peak': peak, 'top': top}, handle)
        os.replace(out + '.part', out)
def watch():
    while not done.wait(0.05):
        if os.path.exists(stop_file):
            save()
            return
tracemalloc.start(1)
started = time.perf_counter()
if stop_file:
    threading.Thread(target=watch, daemon=True).start()
code = 0
# The program's variables stay alive until the snapshot, so what it holds at the end counts.
namespace = {'__name__': '__main__', '__file__': target, '__builtins__': __builtins__}
try:
    with open(target, 'rb') as handle:
        source = handle.read()
    exec(compile(source, target, 'exec'), namespace)
except SystemExit as stop:
    code = stop.code if isinstance(stop.code, int) else (0 if stop.code is None else 1)
finally:
    done.set()
    save()
sys.exit(code)
"#;

/// Runs a Python file under the sampler; when it ends, sends `profile-result` with the stacks.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn profile_start(
    app: AppHandle,
    jobs: State<Jobs>,
    id: String,
    root_path: String,
    path: String,
    args: Option<String>,
    env_token: String,
    legacy_proof: Option<String>,
    memory: Option<bool>,
) -> Result<()> {
    let script = if memory.unwrap_or(false) {
        MEMORY
    } else {
        SAMPLER
    };
    let cwd = root(&root_path)?;
    crate::trust::require(&cwd)?;
    let file = resolve(&cwd, &path)?;
    if !path.ends_with(".py") || !file.is_file() {
        return Err("Profiling works with Python files.".into());
    }
    let args = parse_args(args)?;
    let mode = if memory.unwrap_or(false) {
        crate::run_env::launch::ProfileMode::Memory
    } else {
        crate::run_env::launch::ProfileMode::Cpu
    };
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
        crate::run_env::launch::Op::Profile(mode),
        "local",
    )?;
    let env_dir = cwd.clone();
    let out = std::env::temp_dir().join(format!("still-profile-{}.json", std::process::id()));
    let stop = out.with_extension("stop");
    let events = app.clone();
    let session = id.clone();
    jobs.start(app, id, true, move |job| {
        job.use_permit(permit, Some(env_dir));
        let (program, _, _) = python(&cwd).ok_or("Python 3 was not found on PATH or in .venv.")?;
        let clean = || for file in [&out, &stop, &out.with_extension("json.part")] { let _ = std::fs::remove_file(file); };
        clean();
        job.emit("command", format!("$ profile {}{path}\n", if script == MEMORY { "memory: " } else { "" }));
        let mut cmd = command(program, &cwd);
        cmd.env("PYTHONIOENCODING", "utf-8").env("STILL_PROFILE_OUT", &out).env("STILL_PROFILE_STOP", &stop).env("STILL_PROFILE_ROOT", plain_path(&cwd).as_ref())
            .args(["-u", "-c", script]).arg(Path::new(".").join(relative(&path)?)).args(&args);
        let ran = job.run_last_until(&mut cmd, hand_over(&out, &stop, HAND_OVER));
        let data = std::fs::read_to_string(&out);
        clean();
        let (code, _) = ran?;
        match data {
            Ok(data) => {
                if job.is_cancelled() { job.emit("stdout", "Stopped. The profile shows what was recorded until then.\n".to_owned()); }
                let _ = events.emit("profile-result", serde_json::json!({ "id": session, "path": path, "data": data }));
            }
            Err(_) if job.is_cancelled() => job.emit("stderr", "Stopped before the profiler could save anything.\n".to_owned()),
            Err(_) => job.emit("stderr", "The profiler didn't record anything (the program may have stopped before it started).\n".to_owned()),
        }
        Ok((code, Vec::new()))
    })
}

/// Asks a stopped program for what was recorded, and says when it can be ended: once that is there, or
/// when it takes too long.
fn hand_over<'a>(out: &'a Path, stop: &'a Path, limit: Duration) -> impl Fn() -> bool + 'a {
    let asked = std::cell::Cell::new(None::<Instant>);
    move || match asked.get() {
        Some(at) => out.exists() || at.elapsed() > limit,
        None => {
            asked.set(Some(Instant::now()));
            std::fs::write(stop, "").is_err()
        }
    }
}

#[cfg(test)]
mod check {
    use super::*;
    use crate::process_tree::{piped, supervise, Output, Tree};
    use std::io::Read;

    /// Runs a program under a profiler script and presses Stop once it has printed something (or lets
    /// it end). Returns the result, if any, and how long stopping took.
    fn profile(name: &str, script: &str, source: &str, press_stop: bool) -> Option<(Option<serde_json::Value>, Duration)> {
        let python = ["python3", "python"].into_iter().find(|name| command(name, Path::new(".")).args(["-c", "import sys; sys.exit(sys.version_info < (3, 8))"]).output().is_ok_and(|out| out.status.success()))?;
        let dir = std::env::temp_dir().join(format!("still-profile-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // As `root` gives it to the app: on macOS the temporary folder is behind a link.
        let dir = dir.canonicalize().unwrap();
        std::fs::write(dir.join("main.py"), source).unwrap();
        let (out, stop) = (dir.join("out.json"), dir.join("out.stop"));
        let mut cmd = command(python, &dir);
        cmd.env("STILL_PROFILE_OUT", &out).env("STILL_PROFILE_STOP", &stop).env("STILL_PROFILE_ROOT", plain_path(&dir).as_ref()).args(["-u", "-c", script, "main.py"]);
        let printed = std::sync::Mutex::new(None::<Instant>);
        let ready = hand_over(&out, &stop, HAND_OVER);
        let read = |mut output: Output| {
            let mut byte = [0u8; 256];
            while output.read(&mut byte).is_ok_and(|size| size > 0) { printed.lock().unwrap().get_or_insert_with(Instant::now); }
        };
        let pressed = || press_stop && printed.lock().unwrap().is_some_and(|at| at.elapsed() > Duration::from_millis(300));
        supervise(Tree::spawn(piped(&mut cmd)).unwrap(), || pressed() && ready(), || {}, read, |mut output: Output| { let mut text = String::new(); let _ = output.read_to_string(&mut text); eprint!("{text}"); });
        let took = printed.lock().unwrap().unwrap().elapsed();
        let data = std::fs::read_to_string(&out).ok().map(|text| serde_json::from_str(&text).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        Some((data, took))
    }

    /// Line 5 always holds some memory, whenever it's stopped.
    const BUSY: &str = "def busy():\n    kept = []\n    print('on')\n    while True:\n        kept.append(bytes(100))\n        if len(kept) > 5000: del kept[10:]\nbusy()\n";

    #[test]
    fn stopping_keeps_the_samples_so_far() {
        let Some((data, _)) = profile("cpu", SAMPLER, BUSY, true) else { println!("SKIPPED: no Python"); return };
        let data = data.expect("the samples were handed over");
        assert!(data["frames"].as_array().unwrap().iter().any(|frame| frame["name"] == "busy" && frame["file"] == "main.py" && frame["mine"] == true), "{data}");
        assert!(data["samples"].as_array().unwrap().iter().map(|sample| sample["count"].as_u64().unwrap()).sum::<u64>() > 5, "{data}");
    }

    #[test]
    fn stopping_keeps_the_memory_so_far() {
        let Some((data, _)) = profile("memory", MEMORY, BUSY, true) else { println!("SKIPPED: no Python"); return };
        let data = data.expect("the snapshot was handed over");
        assert_eq!(data["kind"], "memory");
        assert!(data["top"].as_array().unwrap().iter().any(|line| line["file"] == "main.py" && line["line"] == 5), "{data}");
    }

    #[test]
    fn a_program_that_ends_by_itself_is_recorded_as_before() {
        for (name, script) in [("cpu-end", SAMPLER), ("memory-end", MEMORY)] {
            let Some((data, _)) = profile(name, script, "import time\nprint('on')\nkept = 'x' * 100000\ntime.sleep(0.2)\nraise SystemExit(3)\n", false) else { return };
            assert!(data.expect("a result")["elapsed"].as_f64().unwrap() >= 0.2);
        }
    }

    #[test]
    fn a_program_that_never_answers_is_still_stopped() {
        let source = "print('on')\nimport time\nwhile True: time.sleep(1)\n";
        let Some((data, took)) = profile("deaf", "import runpy, sys; runpy.run_path(sys.argv[1])", source, true) else { return };
        assert!(data.is_none());
        assert!(took >= HAND_OVER && took < HAND_OVER * 4, "{took:?}");
    }
}
