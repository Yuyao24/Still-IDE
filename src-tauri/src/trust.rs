//! Workspace trust. A project folder can hold programs (a virtual environment, tools in
//! node_modules, commands in its Git settings), and Still runs those only in folders the person
//! trusts. A folder they haven't answered for yet counts as restricted, so nothing depends on the
//! page asking first: every command here that would run a project's program checks for itself.
use crate::{
    config::{now, Store},
    projects::plain,
    workspace::{err, folder, Result},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
};
use tauri::State;

/// The start of every refusal, which the page looks for.
pub const RESTRICTED: &str = "This folder is restricted.";

/// The person's answer for one folder.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct Record {
    path: String,
    /// The saved server the folder is on; none for this computer.
    host: Option<String>,
    since: u64,
    /// Covers every folder inside it too.
    inside: bool,
    /// Opened restricted: known, so not asked again, but not trusted.
    restricted: bool,
}

/// Where the answers are kept. It's read again for every question, so that trust taken back in one
/// Still window counts in the others too, and none of them writes back what it remembers.
static FILE: OnceLock<PathBuf> = OnceLock::new();
static CHANGING: Mutex<()> = Mutex::new(());
/// In tests, which have no file and use folders of their own.
#[cfg(test)]
static TEST_RECORDS: Mutex<Vec<Record>> = Mutex::new(Vec::new());

/// Called once at start-up, with the path of config.json.
pub fn start(config: &Path) {
    let _ = FILE.set(config.with_file_name("trusted-folders.json"));
}

fn read(file: &Path) -> Result<Vec<Record>> {
    match fs::read(file) {
        // A damaged file: nothing is trusted, and everything is asked again.
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(err(error)),
    }
}

fn records() -> Result<Vec<Record>> {
    #[cfg(test)]
    if FILE.get().is_none() { return Ok(TEST_RECORDS.lock().map_err(err)?.clone()) }
    FILE.get().map_or_else(|| Ok(Vec::new()), |file| read(file))
}

fn change_file(file: &Path, edit: impl FnOnce(&mut Vec<Record>)) -> Result<()> {
    let mut records = read(file)?;
    edit(&mut records);
    if let Some(folder) = file.parent() { fs::create_dir_all(folder).map_err(err)?; }
    let temporary = file.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temporary, serde_json::to_vec_pretty(&records).map_err(err)?).map_err(err)?;
    fs::rename(&temporary, file).map_err(err)
}

fn change(edit: impl FnOnce(&mut Vec<Record>)) -> Result<()> {
    let _turn = CHANGING.lock().map_err(err)?;
    #[cfg(test)]
    if FILE.get().is_none() { edit(&mut *TEST_RECORDS.lock().map_err(err)?); return Ok(()) }
    change_file(FILE.get().ok_or("Still can't save this yet.")?, edit)
}

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Trusted,
    Restricted,
    /// Not asked yet. Treated as restricted.
    New,
}

/// The one way a folder is written in the records: links resolved, spelled as the disk spells it.
/// `None` when the name isn't valid text: two such folders could look the same, so none is trusted.
fn local(path: &Path) -> Option<String> {
    path.canonicalize().ok()?.to_str().map(plain)
}

fn remote(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() { "/".into() } else { trimmed.into() }
}

fn place(host: Option<&str>, path: &str) -> Option<String> {
    match host {
        Some(_) => Some(remote(path)),
        None => local(Path::new(path)),
    }
}

fn answer_in(records: &[Record], host: Option<&str>, path: &str) -> Answer {
    let here = |record: &&Record| record.host.as_deref() == host;
    if let Some(own) = records.iter().filter(here).find(|record| record.path == path) {
        return if own.restricted { Answer::Restricted } else { Answer::Trusted };
    }
    let covered = records.iter().filter(here).any(|record| record.inside && !record.restricted && Path::new(path).starts_with(&record.path));
    if covered { Answer::Trusted } else { Answer::New }
}

fn answer(host: Option<&str>, path: &str) -> Answer {
    let Some(path) = place(host, path) else { return Answer::New };
    records().map_or(Answer::New, |records| answer_in(&records, host, &path))
}

/// Has the person answered for this folder?
pub fn answered(folder: &Path) -> bool {
    folder.to_str().is_some_and(|path| answer(None, path) != Answer::New)
}

/// May programs from this folder on this computer run?
pub fn is_trusted(folder: &Path) -> bool {
    folder.to_str().is_some_and(|path| answer(None, path) == Answer::Trusted)
}

/// Refuses unless the folder is trusted.
pub fn require(folder: &Path) -> Result<()> {
    if is_trusted(folder) { Ok(()) } else { Err(format!("{RESTRICTED} Trust it to run programs from it.")) }
}

/// The same for a folder on a server.
pub fn require_remote(host: &str, path: &str) -> Result<()> {
    if answer(Some(host), path) == Answer::Trusted { Ok(()) } else { Err(format!("{RESTRICTED} Trust it to run programs from it.")) }
}

// ---- Running the person's own tools for a restricted folder ----

/// Where to start one of the person's own tools: in the project when it's trusted, and otherwise in an
/// empty folder. Tools read settings and load code from the folder they start in, and the home folder
/// won't do either: a project in it named `pip` would be what `python -m pip` runs.
pub fn tool_dir(cwd: &Path) -> PathBuf {
    if is_trusted(cwd) { return cwd.to_owned() }
    let empty = FILE.get().map_or_else(|| std::env::temp_dir().join(format!("still-empty-{}", std::process::id())), |file| file.with_file_name("empty"));
    let usable = fs::create_dir_all(&empty).is_ok() && fs::read_dir(&empty).is_ok_and(|mut entries| entries.next().is_none());
    if usable { empty } else { cwd.ancestors().last().unwrap_or(cwd).to_owned() }
}

/// Is `path` the project folder, or something in it?
pub fn within(path: &Path, cwd: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    path.starts_with(cwd) || real(path).starts_with(real(cwd))
}

/// The folders on PATH, without any that lead into a restricted project (an activated virtual
/// environment, or a relative entry such as `node_modules/.bin`).
pub fn search_path(cwd: &Path) -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let trusted = is_trusted(cwd);
    // The home folder, or the whole disk, opened as a project: what's on PATH in it is still the person's own.
    let everything = cwd.parent().is_none() || crate::projects::dirs_home().is_some_and(|home| within(&home, cwd));
    std::env::split_paths(&path).filter(|dir| trusted || dir.is_absolute() && (everything || !within(dir, cwd))).collect()
}

/// Makes `command`, and what it starts, look for programs only in `search_path`, and for code nowhere
/// in a restricted project.
pub fn confine(command: &mut Command, cwd: &Path) {
    if is_trusted(cwd) { return }
    if let Ok(path) = std::env::join_paths(search_path(cwd)) { command.env("PATH", path); }
    for name in ["PYTHONPATH", "NODE_PATH", "CLASSPATH"] {
        let Some(value) = std::env::var_os(name) else { continue };
        let outside = std::env::split_paths(&value).filter(|dir| dir.is_absolute() && !within(dir, cwd));
        match std::env::join_paths(outside) {
            Ok(value) if !value.is_empty() => command.env(name, value),
            _ => command.env_remove(name),
        };
    }
    // Python 3.11 and later: don't load modules from the folder it starts in.
    command.env("PYTHONSAFEPATH", "1");
}

// ---- The records ----

fn set(records: &mut Vec<Record>, host: Option<&str>, path: String, inside: bool, restricted: bool) {
    let host = host.map(String::from);
    records.retain(|record| record.host != host || record.path != path
        // "Every folder in it" also covers those opened restricted before.
        && !(inside && record.restricted && Path::new(&record.path).starts_with(&path)));
    records.push(Record { path, host, since: now(), inside, restricted });
}

/// Trusts a folder Still has just made itself.
pub fn trust_created(folder: &Path) -> Result<()> {
    let path = local(folder).ok_or("Still can't trust a folder with this name.")?;
    change(|records| set(records, None, path, false, false))
}

/// Forgets the answer for a folder that's gone, or about to be filled with something else.
/// `path` is as `local` wrote it, since the folder may no longer be there to resolve.
pub fn forget(path: &str) -> Result<()> {
    let path = plain(path);
    if !records()?.iter().any(|record| record.host.is_none() && record.path == path) { return Ok(()) }
    change(|records| records.retain(|record| record.host.is_some() || record.path != path))
}

/// Forgets the answers for a server's folders: it was removed, or its address is another machine now.
pub fn forget_host(host: &str) -> Result<()> {
    if !records()?.iter().any(|record| record.host.as_deref() == Some(host)) { return Ok(()) }
    change(|records| records.retain(|record| record.host.as_deref() != Some(host)))
}

/// Something in a folder that Still, or Git, would run.
#[derive(Serialize, PartialEq, Debug)]
pub struct Finding {
    name: &'static str,
    when: &'static str,
    what: String,
}

fn findings(cwd: &Path) -> Vec<Finding> {
    let mut found = Vec::new();
    let mut add = |name, when, what: String| found.push(Finding { name, when, what });
    let bin = if cfg!(windows) { "Scripts" } else { "bin" };
    let tool = |dirs: &[PathBuf], names: &[&str]| names.iter().find_map(|name| dirs.iter().find_map(|dir| {
        let path = crate::tools::executable(&cwd.join(dir), name)?;
        Some(path.strip_prefix(cwd).ok()?.to_string_lossy().into_owned())
    }));
    let envs = [PathBuf::from(".venv").join(bin), PathBuf::from("venv").join(bin)];
    let all = [envs[0].clone(), envs[1].clone(), PathBuf::from("node_modules").join(".bin")];
    if let Some(what) = tool(&envs, &["python"]) { add("Python environment", "Runs when the project opens", what); }
    if let Some(what) = tool(&all, &["ruff"]) { add("Code checker", "Runs while you edit", what); }
    if let Some(what) = tool(&all, &["typescript-language-server", "basedpyright-langserver", "pyright-langserver", "pylsp", "jedi-language-server"]) {
        add("Completion tool", "Runs while you edit", what);
    }
    if let Some(what) = tool(&all, &["prettier", "black"]) { add("Formatter", "Runs when a file is formatted", what); }
    for (name, when, what) in crate::git::project_programs(cwd) { add(name, when, what); }
    let wrappers: &[&str] = if cfg!(windows) { &["gradlew.bat", "mvnw.cmd"] } else { &["gradlew", "mvnw"] };
    if let Some(what) = wrappers.iter().find(|name| cwd.join(name).is_file()) { add("Build tool", "Runs with tests and packages", (*what).into()); }
    if let Some(what) = [".devcontainer/devcontainer.json", ".devcontainer.json"].iter().find(|name| cwd.join(name).is_file()) {
        add("Dev container", "Runs when you start it", (*what).into());
    }
    found
}

#[derive(Serialize)]
pub struct Check {
    state: Answer,
    /// The folder this one is in, which can be trusted with it.
    parent: Option<String>,
    found: Vec<Finding>,
}

/// The answer for a folder, and what the question shows.
#[tauri::command]
pub async fn trust_check(root_path: String, host: Option<String>) -> Result<Check> {
    tauri::async_runtime::spawn_blocking(move || {
        if host.is_some() {
            return Ok(Check { state: answer(host.as_deref(), &root_path), parent: None, found: Vec::new() });
        }
        let cwd = folder(&root_path)?;
        let state = answer(None, &root_path);
        let parent = cwd.parent().and_then(Path::to_str).map(plain);
        Ok(Check { state, parent, found: if state == Answer::New { findings(&cwd) } else { Vec::new() } })
    })
    .await
    .map_err(err)?
}

/// Saves the person's answer. `parent`: also trust every folder in the one this is in.
/// `project`: put it on Home's list, as opening it does (not for a single file's folder).
#[tauri::command]
pub fn trust_answer(store: State<Store>, root_path: String, host: Option<String>, trusted: bool, parent: bool, project: bool) -> Result<()> {
    if project && host.is_none() { crate::projects::record_open(&store, &crate::projects::canonical(&folder(&root_path)?))?; }
    let path = place(host.as_deref(), &root_path).ok_or("Still can't trust a folder with this name.")?;
    let above = if parent && trusted && host.is_none() {
        Some(Path::new(&path).parent().and_then(Path::to_str).ok_or("This folder isn't in another one.")?.to_owned())
    } else {
        None
    };
    change(|records| match above {
        Some(above) => {
            records.retain(|record| record.host.is_some() || record.path != path);
            set(records, None, above, true, false);
        }
        None => set(records, host.as_deref(), path, false, !trusted),
    })
}

#[derive(Serialize)]
pub struct Trusted {
    path: String,
    host: Option<String>,
    since: u64,
    inside: bool,
}

/// The trusted folders, newest first (Settings → Projects).
#[tauri::command]
pub fn trust_list() -> Result<Vec<Trusted>> {
    let mut list: Vec<Trusted> = records()?.iter().filter(|record| !record.restricted)
        .map(|record| Trusted { path: record.path.clone(), host: record.host.clone(), since: record.since, inside: record.inside }).collect();
    list.sort_by(|a, b| b.since.cmp(&a.since));
    Ok(list)
}

/// Trusts a folder picked in Settings, with every folder inside it.
#[tauri::command]
pub fn trust_add(path: String) -> Result<()> {
    let path = local(&folder(&path)?).ok_or("Still can't trust a folder with this name.")?;
    change(|records| set(records, None, path, true, false))
}

/// Stops trusting a folder. Still asks again when it's next opened, unless the folder it's in is trusted
/// with everything inside: then this one is restricted from now on.
#[tauri::command]
pub fn trust_remove(path: String, host: Option<String>) -> Result<()> {
    change(|records| stop(records, host.as_deref(), path))
}

fn stop(records: &mut Vec<Record>, host: Option<&str>, path: String) {
    records.retain(|record| record.host.as_deref() != host || record.path != path);
    if answer_in(records, host, &path) == Answer::Trusted { set(records, host, path, false, true); }
}

/// For tests: trusts a folder without a config file. Each test uses folders of its own.
#[cfg(test)]
pub fn trust_for_test(folder: &Path) {
    set(&mut TEST_RECORDS.lock().unwrap(), None, local(folder).unwrap(), false, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Folder {
            let path = std::env::temp_dir().join(format!("still-trust-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Folder(path.canonicalize().unwrap())
        }
        fn make(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(&path).unwrap();
            path
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    fn record(path: &str, inside: bool, restricted: bool) -> Record {
        Record { path: path.into(), host: None, since: 0, inside, restricted }
    }

    #[test]
    fn a_folder_is_new_until_answered_and_new_means_restricted() {
        let base = Folder::new("new");
        let project = base.make("project");
        assert_eq!(answer(None, project.to_str().unwrap()), Answer::New);
        assert!(require(&project).unwrap_err().starts_with(RESTRICTED));
        trust_for_test(&project);
        require(&project).unwrap();
        // Another spelling of the same folder, but not its neighbours or what's in it.
        assert!(is_trusted(&project.join("..").join("project")));
        assert!(!is_trusted(&base.make("project2")));
        assert!(!is_trusted(&base.make("project/inner")));
        assert!(!is_trusted(&base.0));
        assert!(!is_trusted(&base.0.join("missing")));
    }

    #[test]
    fn a_parent_covers_its_folders_except_those_answered_for() {
        let records = [record("/p", true, false), record("/p/no", false, true), record("/q", false, false)];
        let of = |path| answer_in(&records, None, path);
        assert_eq!([of("/p"), of("/p/a"), of("/p/a/b")], [Answer::Trusted; 3]);
        assert_eq!(of("/p/no"), Answer::Restricted);
        assert_eq!([of("/pp"), of("/"), of("/q/a")], [Answer::New; 3]);
        assert_eq!(answer_in(&records, Some("server"), "/p/a"), Answer::New);
        // Trusting the parent afterwards covers a folder opened restricted before.
        let mut records = vec![record("/p/no", false, true), record("/pp/no", false, true)];
        set(&mut records, None, "/p".into(), true, false);
        assert_eq!(answer_in(&records, None, "/p/no"), Answer::Trusted);
        assert_eq!(answer_in(&records, None, "/pp/no"), Answer::Restricted);
    }

    #[test]
    fn a_folder_no_longer_trusted_is_not_trusted_through_its_parent() {
        let mut records = vec![record("/p/a", false, false), record("/p", true, false)];
        stop(&mut records, None, "/p/a".into());
        assert_eq!([answer_in(&records, None, "/p/a"), answer_in(&records, None, "/p/b")], [Answer::Restricted, Answer::Trusted]);
        stop(&mut records, None, "/p".into());
        assert_eq!(answer_in(&records, None, "/p/b"), Answer::New);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_a_trusted_parent_does_not_trust_where_it_leads() {
        let base = Folder::new("link");
        let (parent, outside) = (base.make("parent"), base.make("outside"));
        std::os::unix::fs::symlink(&outside, parent.join("link")).unwrap();
        set(&mut TEST_RECORDS.lock().unwrap(), None, local(&parent).unwrap(), true, false);
        assert!(is_trusted(&parent.join(".")));
        assert!(!is_trusted(&parent.join("link")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_name_that_is_not_text_is_never_trusted() {
        use std::os::unix::ffi::OsStrExt;
        let base = Folder::new("bytes");
        let odd = base.0.join(std::ffi::OsStr::from_bytes(b"a\xff"));
        fs::create_dir(&odd).unwrap();
        trust_for_test(&base.make("a\u{fffd}"));
        assert!(!is_trusted(&odd));
    }

    #[test]
    fn answers_are_read_from_the_file_each_time_and_a_failed_save_does_not_count() {
        let base = Folder::new("saved");
        let file = base.0.join("config/trusted-folders.json");
        assert_eq!(read(&file).unwrap(), []);
        change_file(&file, |records| set(records, None, "/p".into(), false, false)).unwrap();
        change_file(&file, |records| set(records, Some("server"), "/p".into(), false, true)).unwrap();
        let saved = read(&file).unwrap();
        assert_eq!((answer_in(&saved, None, "/p"), answer_in(&saved, Some("server"), "/p")), (Answer::Trusted, Answer::Restricted));
        // Another window took it back meanwhile: saving something else doesn't bring it back.
        change_file(&file, |records| records.retain(|record| record.path != "/p")).unwrap();
        change_file(&file, |records| set(records, None, "/q".into(), false, false)).unwrap();
        assert_eq!(answer_in(&read(&file).unwrap(), None, "/p"), Answer::New);
        // A damaged file trusts nothing, and one that can't be read isn't replaced.
        fs::write(&file, "[{").unwrap();
        assert_eq!(read(&file).unwrap(), []);
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(change_file(&file, |records| set(records, None, "/p".into(), false, false)).is_err());
    }

    #[test]
    fn a_created_folder_is_trusted_until_forgotten() {
        let base = Folder::new("created");
        let project = base.make("project");
        trust_created(&project).unwrap();
        assert!(is_trusted(&project));
        forget(&local(&project).unwrap()).unwrap();
        assert!(!answered(&project));
    }

    #[test]
    fn a_servers_answers_go_with_it() {
        change(|records| set(records, Some("host-test"), "/app".into(), false, false)).unwrap();
        require_remote("host-test", "/app/").unwrap();
        assert!(require_remote("host-other", "/app").is_err());
        forget_host("host-test").unwrap();
        assert!(require_remote("host-test", "/app").is_err());
    }

    #[test]
    fn a_restricted_folders_tools_start_in_an_empty_one_without_its_code() {
        let base = Folder::new("neutral");
        let project = base.make("project");
        let dir = tool_dir(&project);
        assert!(!within(&dir, &project) && fs::read_dir(&dir).unwrap().next().is_none());
        let mut command = Command::new("x");
        confine(&mut command, &project);
        assert!(command.get_envs().any(|(name, value)| name == "PYTHONSAFEPATH" && value.is_some()));
        trust_for_test(&project);
        assert_eq!(tool_dir(&project), project);
    }

    #[cfg(unix)]
    fn program(path: &Path, ran: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("#!/bin/sh\necho \"$0\" >> '{}'\necho 'Python 3.99.0'\n", ran.display())).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What opening a project and editing in it starts, with a stand-in for each program it could hold.
    #[cfg(unix)]
    #[test]
    fn nothing_from_a_restricted_folder_runs() {
        use tauri::async_runtime::block_on;
        let base = Folder::new("programs");
        let project = base.make("project");
        let ran = base.0.join("ran");
        for name in ["python", "ruff", "black", "pyright-langserver"] { program(&project.join(".venv/bin").join(name), &ran); }
        for name in ["prettier", "typescript-language-server"] { program(&project.join("node_modules/.bin").join(name), &ran); }
        for name in ["ruff", "black", "pip", "pyflakes"] {
            fs::write(project.join(format!("{name}.py")), format!("open({:?}, 'a').write('{name}\\n')\n", ran)).unwrap();
        }
        let path = project.to_string_lossy().into_owned();
        let open = || {
            let _ = block_on(crate::process::detect_runtimes(path.clone()));
            let _ = block_on(crate::packages::package_state(path.clone()));
            let _ = block_on(crate::check::check_python(path.clone(), "import os\n".into(), Some("a.py".into()), Some(true)));
            let _ = block_on(crate::tools::tools_status(Some(path.clone())));
            for file in ["a.py", "a.ts", "a.rs"] { let _ = block_on(crate::tools::format_code(path.clone(), file.into(), "x = 1\n".into(), None)); }
            let _ = block_on(crate::ai::ai_run_command(path.clone(), format!("echo assistant >> '{}'", ran.display()), None, None));
        };
        open();
        assert_eq!(fs::read_to_string(&ran).unwrap_or_default(), "");
        assert_eq!(crate::tools::find(&project, "prettier").filter(|found| found.starts_with(&project)), None);
        // The same calls do run them once the folder is trusted, or this would prove nothing.
        trust_for_test(&project);
        open();
        let ran = fs::read_to_string(&ran).unwrap();
        for name in [".venv/bin/python", ".venv/bin/ruff", ".bin/prettier", "assistant"] { assert!(ran.contains(name), "{name} didn't run when trusted: {ran}"); }
    }

    #[test]
    fn the_question_lists_what_would_run() {
        let base = Folder::new("findings");
        let project = base.make("project");
        assert_eq!(findings(&project), []);
        let (python, prettier) = if cfg!(windows) { (r".venv\Scripts\python.exe", r"node_modules\.bin\prettier.cmd") } else { (".venv/bin/python", "node_modules/.bin/prettier") };
        for file in [python, prettier, ".devcontainer.json"] {
            fs::create_dir_all(project.join(file).parent().unwrap()).unwrap();
            fs::write(project.join(file), "").unwrap();
        }
        let list: Vec<(&str, String)> = findings(&project).into_iter().map(|item| (item.name, item.what)).collect();
        assert_eq!(list, [("Python environment", python.to_owned()), ("Formatter", prettier.to_owned()), ("Dev container", ".devcontainer.json".to_owned())]);
    }
}
