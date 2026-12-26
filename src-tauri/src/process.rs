use crate::{
    process_tree::{piped, supervise, Tree},
    workspace::{err, relative, resolve, root, Result},
};
use regex::Regex;
use serde::Serialize;
use std::{
    ffi::OsString,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Output, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, State};

/// A path as other programs expect it. Still's own project paths start with `\\?\` on Windows (that is
/// what `canonicalize` gives), and cmd, which also runs npm's scripts, can't work in such a folder: it
/// goes to C:\Windows instead. Paths too long to be written without the prefix keep it.
pub fn plain_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next() {
        use std::path::Prefix::{VerbatimDisk, VerbatimUNC};
        const LONGEST: usize = 247; // Windows' limit for a folder, without its closing zero.
        if let (VerbatimDisk(_) | VerbatimUNC(..), Some(text)) = (prefix.kind(), path.to_str()) {
            let plain = crate::projects::plain(text);
            if plain.encode_utf16().count() <= LONGEST { return PathBuf::from(plain).into() }
        }
    }
    path.into()
}

pub fn command(program: impl AsRef<std::ffi::OsStr>, cwd: &Path) -> Command {
    let mut command = Command::new(plain_path(Path::new(program.as_ref())).as_os_str());
    command.current_dir(plain_path(cwd)).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command
}

pub fn check(output: Output) -> Result<Output> {
    if output.status.success() {
        Ok(output)
    } else {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if message.is_empty() {
            format!("Command ended with {}.", output.status)
        } else {
            message
        })
    }
}

/// One of the person's own programs, by name. On Windows a program missing from the PATH given to it is
/// looked for on Still's own, so when that leads into a restricted project the full path is found here.
fn own_program(name: &str, cwd: &Path) -> Option<PathBuf> {
    let everywhere = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).count();
    if crate::trust::search_path(cwd).len() == everywhere { return Some(PathBuf::from(name)) }
    crate::tools::installed(cwd, name)
}

fn probe(program: &Path, args: &[&str], cwd: &Path) -> Option<String> {
    let mut cmd = command(program, &crate::trust::tool_dir(cwd));
    crate::trust::confine(&mut cmd, cwd);
    let mut child = cmd
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(16)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let result = child.wait_with_output().ok()?;
    if !result.status.success() {
        return None;
    }
    let bytes = if result.stdout.is_empty() {
        result.stderr
    } else {
        result.stdout
    };
    Some(
        String::from_utf8_lossy(&bytes)
            .lines()
            .next()?
            .trim()
            .to_owned(),
    )
}

fn venv_python(path: &Path) -> PathBuf {
    if cfg!(windows) {
        path.join("Scripts/python.exe")
    } else {
        path.join("bin/python")
    }
}

/// The project's Python: its virtual environment when the folder is trusted, or else the one on PATH
/// (start that with `trust::tool_dir` and `trust::confine` in a folder that may be restricted).
pub fn python(cwd: &Path) -> Option<(PathBuf, String, bool)> {
    let mut envs = vec![cwd.join(".venv"), cwd.join("venv")];
    if let Some(path) = std::env::var_os("VIRTUAL_ENV") {
        envs.push(PathBuf::from(path));
    }
    if !crate::trust::is_trusted(cwd) {
        envs.retain(|env| env.is_absolute() && !crate::trust::within(env, cwd));
    }
    for env in envs {
        let path = venv_python(&env);
        if path.is_file() {
            if let Some(version) = probe(&path, &["--version"], cwd) {
                return Some((path, version, true));
            }
        }
    }
    let names = if cfg!(windows) {
        ["python", "python3"]
    } else {
        ["python3", "python"]
    };
    for name in names {
        let Some(path) = own_program(name, cwd) else { continue };
        if let Some(version) =
            probe(&path, &["--version"], cwd).filter(|version| version.starts_with("Python 3."))
        {
            return Some((path, version, false));
        }
    }
    None
}

fn java(cwd: &Path) -> Option<(PathBuf, PathBuf, String)> {
    let suffix = std::env::consts::EXE_SUFFIX;
    let path = |name: &str| format!("{name}{suffix}");
    let options = std::env::var_os("JAVA_HOME")
        .map(PathBuf::from)
        .filter(|home| crate::trust::is_trusted(cwd) || home.is_absolute() && !crate::trust::within(home, cwd))
        .into_iter()
        .map(|home| {
            (
                home.join("bin").join(path("javac")),
                home.join("bin").join(path("java")),
            )
        })
        .chain(own_program("javac", cwd).zip(own_program("java", cwd)));
    for (javac, java) in options {
        if let Some(version) = probe(&javac, &["-version"], cwd) {
            if probe(&java, &["-version"], cwd).is_some() {
                return Some((javac, java, version.replacen("javac", "Java", 1)));
            }
        }
    }
    None
}

pub fn node(cwd: &Path) -> Option<(PathBuf, String)> {
    let path = own_program("node", cwd)?;
    probe(&path, &["--version"], cwd).map(|version| (path, format!("Node {}", version.trim_start_matches('v'))))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeInfo {
    python: Option<String>,
    python_venv: bool,
    java: Option<String>,
    node: Option<String>,
    git: Option<String>,
    ssh: Option<String>,
    shell: String,
}

pub fn shell() -> OsString {
    if cfg!(windows) {
        if let Some(base) = std::env::var_os("SystemRoot") {
            return PathBuf::from(base)
                .join("System32/WindowsPowerShell/v1.0/powershell.exe")
                .into_os_string();
        }
        return "powershell.exe".into();
    }
    std::env::var_os("SHELL")
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "/bin/bash".into())
}

#[tauri::command]
pub async fn detect_runtimes(root_path: String) -> Result<RuntimeInfo> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        let interpreter = python(&cwd);
        Ok(RuntimeInfo {
            python_venv: interpreter.as_ref().is_some_and(|(_, _, venv)| *venv),
            python: interpreter.map(|(_, version, _)| version),
            java: java(&cwd).map(|(_, _, version)| version),
            node: node(&cwd).map(|(_, version)| version),
            git: probe(Path::new("git"), &["--version"], &cwd),
            ssh: probe(Path::new("ssh"), &["-V"], &cwd),
            shell: Path::new(&shell())
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        })
    })
    .await
    .map_err(err)?
}

#[derive(Clone, Serialize)]
pub struct Diagnostic {
    path: String,
    line: usize,
    column: usize,
    severity: String,
    message: String,
}

#[derive(Clone, Serialize)]
struct JobEvent {
    id: String,
    kind: &'static str,
    text: String,
    code: Option<i32>,
    diagnostics: Vec<Diagnostic>,
}

fn emit(
    app: &AppHandle,
    id: &str,
    kind: &'static str,
    text: String,
    code: Option<i32>,
    diagnostics: Vec<Diagnostic>,
) {
    let _ = app.emit(
        "job-output",
        JobEvent {
            id: id.into(),
            kind,
            text,
            code,
            diagnostics,
        },
    );
}

pub type Input = Arc<Mutex<Option<ChildStdin>>>;
type ActiveJob = Option<(String, Arc<AtomicBool>, Input)>;

#[derive(Default, Clone)]
pub struct Jobs(Arc<Mutex<ActiveJob>>);

impl Jobs {
    /// Stops the running job when Still quits, and waits a moment for it: its programs outlive Still
    /// if Still is gone before they are stopped.
    pub fn stop_for_quit(&self) {
        let _ = self.stop(None);
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end && self.0.lock().is_ok_and(|active| active.is_some()) {
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn stop(&self, id: Option<&str>) -> Result<()> {
        if let Some((active_id, cancelled, _)) = self.0.lock().map_err(err)?.as_ref() {
            if id.is_none() || id == Some(active_id.as_str()) {
                cancelled.store(true, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    pub fn input(&self, id: &str, text: Option<&str>) -> Result<()> {
        let input = match self.0.lock().map_err(err)?.as_ref() {
            Some((active_id, _, input)) if active_id == id => input.clone(),
            _ => return Err("The process is no longer running.".into()),
        };
        let mut slot = input.lock().map_err(err)?;
        match text {
            Some(text) => {
                let stdin = slot.as_mut().ok_or("This process does not accept input.")?;
                stdin.write_all(text.as_bytes()).and_then(|_| stdin.flush()).map_err(err)
            }
            None => {
                slot.take();
                Ok(())
            }
        }
    }

    pub fn start<F>(&self, app: AppHandle, id: String, interactive: bool, operation: F) -> Result<()>
    where
        F: FnOnce(&Job) -> Result<(i32, Vec<Diagnostic>)> + Send + 'static,
    {
        let mut active = self.0.lock().map_err(err)?;
        if active.is_some() {
            return Err("A process is already running.".into());
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let input: Input = Arc::default();
        *active = Some((id.clone(), cancelled.clone(), input.clone()));
        let state = self.clone();
        thread::spawn(move || {
            let job = Job {
                app,
                id,
                cancelled,
                interactive,
                input,
                permit: Mutex::new(None),
                dotenv: Mutex::new(Vec::new()),
            };
            let started = std::time::Instant::now();
            let (code, diagnostics) = match operation(&job) {
                Ok(result) => result,
                Err(error) => {
                    job.emit("stderr", format!("{error}\n"));
                    (1, Vec::new())
                }
            };
            if let Ok(mut active) = state.0.lock() {
                *active = None;
            }
            // How long it took, as people read it: 0.42 s, 12.3 s, 2 min 5 s.
            let elapsed = started.elapsed().as_secs_f64();
            let took = if elapsed < 10.0 { format!("{elapsed:.2} s") } else if elapsed < 60.0 { format!("{elapsed:.1} s") } else { format!("{} min {} s", (elapsed / 60.0).floor(), (elapsed % 60.0).round()) };
            let ended = if job.cancelled.load(Ordering::Relaxed) {
                format!("Process stopped after {took}.")
            } else {
                format!("Process exited with code {code} in {took}.")
            };
            emit(&job.app, &job.id, "exit", ended, Some(code), diagnostics);
        });
        Ok(())
    }
}

pub struct Job {
    app: AppHandle,
    id: String,
    cancelled: Arc<AtomicBool>,
    interactive: bool,
    input: Input,
    /// A launch's run variables: the permit redeemed from the page's ticket, and (for programs
    /// started on this computer) the folder whose `.env` file is loaded with them. Every process
    /// this job starts goes through the permit's state check while it holds one.
    permit: Mutex<Option<(crate::run_env::launch::LaunchPermit, Option<PathBuf>)>>,
    /// The project's `.env` variables for jobs without run variables (the test runner).
    dotenv: Mutex<Vec<(String, String)>>,
}

/// Variables from the project's .env file only (see `env_file`), for the test runner. Run variables never come through here: they only reach a process
/// through a launch permit (`run_env::launch`).
pub fn project_env(cwd: &Path, dotenv: bool) -> Vec<(String, String)> {
    if !dotenv { return Vec::new() }
    crate::env_file::read(cwd).map(|text| crate::env_file::parse(&text)).unwrap_or_default()
}

pub fn stream(mut reader: impl Read, job: &Job, kind: &'static str, capture: bool) -> String {
    let mut captured = String::new();
    let mut buffer = [0u8; 8192];
    let mut pending = Vec::new();
    while let Ok(size) = reader.read(&mut buffer) {
        if size == 0 {
            break;
        }
        pending.extend_from_slice(&buffer[..size]);
        // Hold an incomplete UTF-8 sequence across pipe reads.
        let end = match std::str::from_utf8(&pending) {
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => pending.len(),
        };
        let chunk = String::from_utf8_lossy(&pending[..end]);
        if !chunk.is_empty() {
            job.emit(kind, chunk.to_string());
            if capture && captured.len() < 512 * 1024 {
                captured.push_str(&chunk);
            }
        }
        pending.drain(..end);
    }
    if !pending.is_empty() {
        job.emit(kind, String::from_utf8_lossy(&pending).into_owned());
    }
    captured
}

impl Job {
    /// Where typed input for the running program goes (a runner that spawns its own process fills it).
    pub fn input_slot(&self) -> Input {
        self.input.clone()
    }

    /// Hands the job a launch permit. `env_dir` is the project folder for programs started on this
    /// computer (the variables go into their environment); None for SSH and container launches,
    /// which put them on their own command line (see `with_permit`).
    pub fn use_permit(
        &self,
        permit: crate::run_env::launch::LaunchPermit,
        env_dir: Option<PathBuf>,
    ) {
        if let Ok(mut slot) = self.permit.lock() {
            *slot = Some((permit, env_dir));
        }
    }

    /// `.env` variables for a job that has no run variables (the test runner).
    pub fn use_dotenv(&self, vars: Vec<(String, String)>) {
        if let Ok(mut slot) = self.dotenv.lock() {
            *slot = vars;
        }
    }

    /// Reads the permit's variables and `.env` setting (to build an SSH or container command line).
    pub fn with_permit<T>(&self, read: impl FnOnce(&str, bool) -> T) -> Option<T> {
        let slot = self.permit.lock().ok()?;
        slot.as_ref()
            .map(|(permit, _)| read(permit.text(), permit.dotenv()))
    }

    /// Starts a process, with what is needed to stop everything it starts. With a permit, the variables are applied and the permit's state check runs
    /// under the shared index lock, spawning while it holds; a refusal drops (zeroes) the permit.
    /// `last` drops it after a successful spawn: no later process of this job needs the variables.
    pub fn spawn_child(&self, cmd: &mut Command, last: bool) -> Result<Tree> {
        let not_found = |cmd: &Command, error: std::io::Error| match error.kind() {
            std::io::ErrorKind::NotFound => format!(
                "{} was not found. Install it or add it to PATH.",
                cmd.get_program().to_string_lossy()
            ),
            _ => err(error),
        };
        let mut slot = self.permit.lock().map_err(err)?;
        let Some((permit, env_dir)) = slot.as_ref() else {
            drop(slot);
            if let Ok(vars) = self.dotenv.lock() {
                for (key, value) in vars.iter() {
                    cmd.env(key, value);
                }
            }
            return Tree::spawn(cmd).map_err(|error| not_found(cmd, error));
        };
        let vars = env_dir
            .as_ref()
            .map(|dir| crate::run_env::launch::project_env(dir, permit.dotenv(), permit.text()))
            .unwrap_or_default();
        for (key, value) in &vars {
            cmd.env(key, value.as_str());
        }
        let mut failure = None;
        let result = permit.spawn(|| {
            Tree::spawn(cmd)
                .inspect_err(|error| failure = Some(error.kind()))
        });
        drop(vars);
        match result {
            Ok(tree) => {
                if last {
                    slot.take();
                }
                Ok(tree)
            }
            Err(block) => {
                slot.take();
                if block.code == "spawn-failed" {
                    let error = std::io::Error::from(failure.unwrap_or(std::io::ErrorKind::Other));
                    return Err(not_found(cmd, error));
                }
                Err(format!(
                    "Not started: {}",
                    crate::run_env::launch::launch_message(&block)
                ))
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn emit(&self, kind: &'static str, text: String) {
        emit(&self.app, &self.id, kind, text, None, Vec::new());
    }

    pub fn run(&self, cmd: &mut Command, capture_stderr: bool) -> Result<(i32, String)> {
        self.run_spawned(cmd, capture_stderr, false, || true)
    }

    /// Like `run`, for the last process of a launch that needs its variables.
    pub fn run_last(&self, cmd: &mut Command, capture_stderr: bool) -> Result<(i32, String)> {
        self.run_spawned(cmd, capture_stderr, true, || true)
    }

    /// Like `run_last`, for a program that gets a moment to hand something over when the person
    /// presses Stop: it is only stopped once `ready` says so.
    pub fn run_last_until(&self, cmd: &mut Command, ready: impl Fn() -> bool) -> Result<(i32, String)> {
        self.run_spawned(cmd, false, true, ready)
    }

    fn run_spawned(
        &self,
        cmd: &mut Command,
        capture_stderr: bool,
        last: bool,
        ready_to_stop: impl Fn() -> bool,
    ) -> Result<(i32, String)> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Ok((130, String::new()));
        }
        if self.interactive {
            cmd.stdin(Stdio::piped());
        }
        let mut tree = self.spawn_child(piped(cmd), last)?;
        if let (Some(stdin), Ok(mut slot)) = (tree.child.stdin.take(), self.input.lock()) {
            *slot = Some(stdin);
        }
        let ended = supervise(
            tree,
            || self.is_cancelled() && ready_to_stop(),
            || {
                if let Ok(mut slot) = self.input.lock() {
                    slot.take();
                }
            },
            |stdout| stream(stdout, self, "stdout", false),
            |stderr| stream(stderr, self, "stderr", capture_stderr),
        );
        let code = if ended.stopped { 130 } else { ended.code.unwrap_or(1) };
        Ok((code, ended.stderr))
    }
}

pub(crate) fn java_diagnostics(output: &str, cwd: &Path, active: &str) -> Vec<Diagnostic> {
    let pattern = Regex::new(r"^(.+\.java):(\d+):\s*(error|warning):\s*(.+)$")
        .expect("valid Java diagnostic pattern");
    let mut diagnostics = Vec::<Diagnostic>::new();
    for line in output.lines() {
        if let Some(found) = pattern.captures(line) {
            let source = Path::new(&found[1]);
            let source = if source.is_absolute() {
                source.strip_prefix(cwd).unwrap_or(source)
            } else {
                source
            };
            let path = if source.is_absolute() {
                active.into()
            } else {
                let path = source.to_string_lossy().replace('\\', "/");
                path.trim_start_matches("./").to_owned()
            };
            diagnostics.push(Diagnostic {
                path,
                line: found[2].parse().unwrap_or(1),
                column: 1,
                severity: found[3].into(),
                message: found[4].into(),
            });
        } else if line.trim() == "^" {
            if let Some(last) = diagnostics.last_mut() {
                last.column = line.find('^').unwrap_or(0) + 1;
            }
        }
    }
    diagnostics
}

pub struct CompiledJava {
    pub code: i32,
    pub diagnostics: Vec<Diagnostic>,
    pub class: String,
    pub source_paths: std::ffi::OsString,
    pub compiler: PathBuf,
    pub runtime: PathBuf,
}

/// Compiles a Java file (and the sources it uses) into `bin`. `debug` keeps local variable names.
pub fn compile_java(job: &Job, cwd: &Path, file: &Path, path: &str, debug: bool) -> Result<CompiledJava> {
    let (compiler, runtime, _) =
        java(cwd).ok_or("Install a JDK with both javac and java on PATH or set JAVA_HOME.")?;
    let source = std::fs::read_to_string(file).map_err(err)?;
    let uncommented = Regex::new(r"(?s)/\*.*?\*/|//[^\r\n]*")
        .unwrap()
        .replace_all(&source, "");
    let package = Regex::new(r"(?m)^\s*package\s+([\w$.]+)\s*;")
        .unwrap()
        .captures(&uncommented)
        .map(|found| found[1].to_string());
    std::fs::create_dir_all(cwd.join("bin")).map_err(err)?;
    resolve(cwd, "bin")?;
    let filename = file
        .file_stem()
        .ok_or("Java source is missing its class name.")?
        .to_string_lossy();
    let class = package
        .as_ref()
        .map_or_else(|| filename.to_string(), |pkg| format!("{pkg}.{filename}"));
    let input = relative(path)?;
    let mut source_root = input.parent().unwrap_or(Path::new(""));
    for _ in package
        .as_deref()
        .into_iter()
        .flat_map(|name| name.split('.'))
    {
        source_root = source_root.parent().unwrap_or(source_root);
    }
    let source_root = if source_root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        source_root
    };
    let source_paths = std::env::join_paths([
        source_root,
        Path::new("src"),
        Path::new("src/main/java"),
        Path::new("."),
    ])
    .map_err(err)?;
    job.emit("command", format!("$ javac{} -d bin {path}\n", if debug { " -g" } else { "" }));
    let mut cmd = command(&compiler, cwd);
    cmd.args([
        "-J-Dfile.encoding=UTF-8",
        "-J-Duser.language=en",
        "-encoding",
        "UTF-8",
        "-d",
        "bin",
        "-classpath",
        "bin",
    ]);
    if debug {
        cmd.arg("-g");
    }
    let (code, output) = job.run(cmd.arg("-sourcepath").arg(&source_paths).arg(Path::new(".").join(input)), true)?;
    let diagnostics = java_diagnostics(&output, cwd, path);
    Ok(CompiledJava { code, diagnostics, class, source_paths, compiler, runtime })
}

fn run_java(
    job: &Job,
    cwd: &Path,
    file: &Path,
    path: &str,
    build_only: bool,
    args: &[String],
) -> Result<(i32, Vec<Diagnostic>)> {
    let compiled = compile_java(job, cwd, file, path, false)?;
    if compiled.code != 0 || build_only {
        return Ok((compiled.code, compiled.diagnostics));
    }
    let class = compiled.class;
    job.emit("command", format!("$ java -cp bin {class}{}\n", display_args(args)));
    let (code, _) = job.run_last(
        command(compiled.runtime, cwd).args(["-Dfile.encoding=UTF-8", "-cp", "bin", &class]).args(args),
        false,
    )?;
    Ok((code, compiled.diagnostics))
}

fn display_args(args: &[String]) -> String {
    if args.is_empty() {
        String::new()
    } else {
        format!(" {}", shell_words::join(args))
    }
}

pub fn parse_args(args: Option<String>) -> Result<Vec<String>> {
    match args.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => shell_words::split(value).map_err(|_| "Check the quotes in the program arguments.".into()),
        None => Ok(Vec::new()),
    }
}

#[tauri::command]
pub fn run_file(
    app: AppHandle,
    jobs: State<Jobs>,
    root_path: String,
    path: String,
    id: String,
    build_only: bool,
    args: Option<String>,
    env_token: String,
    legacy_proof: Option<String>,
) -> Result<()> {
    let cwd = root(&root_path)?;
    crate::trust::require(&cwd)?;
    let file = resolve(&cwd, &path)?;
    if !file.is_file() {
        return Err("Select a source file to run.".into());
    }
    let args = parse_args(args)?;
    let op = if build_only {
        crate::run_env::launch::Op::Build
    } else {
        crate::run_env::launch::Op::Run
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
        op,
        "local",
    )?;
    let env_dir = cwd.clone();
    jobs.start(app, id, true, move |job| {
        job.use_permit(permit, Some(env_dir));
        let input = Path::new(".").join(relative(&path)?);
        let extension = file.extension().and_then(|part| part.to_str()).unwrap_or_default().to_lowercase();
        match extension.as_str() {
            "py" => {
                let (program, _, _) =
                    python(&cwd).ok_or("Python 3 was not found on PATH or in .venv.")?;
                let mut cmd = command(program, &cwd);
                cmd.env("PYTHONIOENCODING", "utf-8");
                if build_only {
                    job.emit("command", format!("$ python -m py_compile {path}\n"));
                    cmd.args(["-m", "py_compile"]);
                } else {
                    job.emit("command", format!("$ python -u {path}{}\n", display_args(&args)));
                    cmd.arg("-u");
                }
                cmd.arg(input);
                if !build_only {
                    cmd.args(&args);
                }
                let (code, _) = job.run_last(&mut cmd, false)?;
                Ok((code, Vec::new()))
            }
            "java" => run_java(job, &cwd, &file, &path, build_only, &args),
            "js" | "mjs" | "cjs" => {
                let (program, _) = node(&cwd).ok_or("Node.js was not found on PATH.")?;
                let mut cmd = command(program, &cwd);
                if build_only {
                    job.emit("command", format!("$ node --check {path}\n"));
                    cmd.arg("--check").arg(input);
                } else {
                    job.emit("command", format!("$ node {path}{}\n", display_args(&args)));
                    cmd.arg(input).args(&args);
                }
                let (code, _) = job.run_last(&mut cmd, false)?;
                Ok((code, Vec::new()))
            }
            "sh" | "bash" if !cfg!(windows) => {
                let mut cmd = command("bash", &cwd);
                if build_only {
                    job.emit("command", format!("$ bash -n {path}\n"));
                    cmd.arg("-n").arg(input);
                } else {
                    job.emit("command", format!("$ bash {path}{}\n", display_args(&args)));
                    cmd.arg(input).args(&args);
                }
                let (code, _) = job.run_last(&mut cmd, false)?;
                Ok((code, Vec::new()))
            }
            "go" => {
                let mut cmd = command("go", &cwd);
                if build_only {
                    job.emit("command", format!("$ go vet {path}\n"));
                    cmd.arg("vet").arg(input);
                } else {
                    job.emit("command", format!("$ go run {path}{}\n", display_args(&args)));
                    cmd.arg("run").arg(input).args(&args);
                }
                let (code, _) = job.run_last(&mut cmd, false)?;
                Ok((code, Vec::new()))
            }
            _ => Err("Run supports Python, Java, JavaScript, Go, and shell files.".into()),
        }
    })
}

#[tauri::command]
pub fn job_input(jobs: State<Jobs>, id: String, text: Option<String>) -> Result<()> {
    jobs.input(&id, text.as_deref())
}

#[tauri::command]
pub fn stop_job(jobs: State<Jobs>, id: String) -> Result<()> {
    jobs.stop(Some(&id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn cmd_starts_in_the_project_folder() {
        let folder = std::env::temp_dir().join(format!("still cwd {}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let cwd = root(folder.to_str().unwrap()).unwrap();
        assert!(cwd.to_str().unwrap().starts_with(r"\\?\"));
        let out = command("cmd", &cwd).args(["/d", "/c", "cd"]).output().unwrap();
        let shown = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        std::fs::write(folder.join("where.cmd"), "@echo %~dp0\r\n").unwrap();
        let script = command(cwd.join("where.cmd"), &cwd).output().unwrap();
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(shown, crate::projects::plain(cwd.to_str().unwrap()));
        assert_eq!(String::from_utf8_lossy(&script.stdout).trim(), format!(r"{shown}\"));
        for (path, plain) in [(r"\\?\C:\a b", r"C:\a b"), (r"\\?\UNC\server\share\x", r"\\server\share\x"), (r"C:\a", r"C:\a"), (r"\\?\Volume{1}\a", r"\\?\Volume{1}\a")] {
            assert_eq!(plain_path(Path::new(path)), Path::new(plain));
        }
        let long = format!(r"\\?\C:\{}", "a\\".repeat(200));
        assert_eq!(plain_path(Path::new(&long)), Path::new(&long));
    }

    #[test]
    fn javac_diagnostics_use_workspace_paths() {
        let output = ".\\src\\Main.java:4: error: cannot find symbol\n        absent();\n        ^\n./src/Helper.java:8: warning: use of deprecated API";
        let items = java_diagnostics(output, Path::new("."), "src/Main.java");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].path, "src/Main.java");
        assert_eq!(items[0].line, 4);
        assert_eq!(items[0].column, 9);
        assert_eq!(items[1].path, "src/Helper.java");
        assert_eq!(items[1].severity, "warning");
    }
}
