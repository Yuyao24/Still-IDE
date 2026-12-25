//! Who commits are made as, whether they're signed, and where git keeps the GitHub sign-in.
//!
//! None of that has to change git for the whole computer. Still keeps the choices in a file of its own
//! (`git-account.json`, beside config.json) and hands them to the Git it runs, and through Git's
//! environment variables to its terminals. Only when the person picks "All commits" are the name and
//! signing written to git's global settings, and what was there before is put back when they switch.
use crate::{
    git::{background_git, credential, credential_kept, entries, global_git, global_value},
    process::check,
    workspace::{err, Result},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
};

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Account {
    name: String,
    email: String,
    /// The public key commits are signed with, "" for not signing, and none when never chosen here
    /// (then git's own settings count).
    signing: Option<String>,
    /// The credential helper Still gives git for github.com, when git has none.
    helper: String,
    /// "All commits": the name and signing are in git's global settings too.
    everywhere: bool,
    /// For "All commits": what Still wrote, and all the values each setting had before.
    wrote: BTreeMap<String, String>,
    before: BTreeMap<String, Vec<String>>,
}

static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static CHANGING: Mutex<()> = Mutex::new(());

/// Called once at start-up, with the path of config.json.
pub fn start(config: &Path) {
    let Some(folder) = config.parent() else { return };
    let _ = FOLDER.set(folder.to_owned());
    std::thread::spawn(|| clean_up(&folder_path().join("git")));
}

fn folder_path() -> PathBuf {
    // (Tests that give git a home folder of their own have one there.)
    let in_tests = || Some(crate::git::home_dir().join(".still-test")).filter(|folder| folder.is_dir());
    FOLDER.get().cloned().or_else(in_tests).unwrap_or_else(|| std::env::temp_dir().join(format!("still-git-{}", std::process::id())))
}

pub(crate) fn account() -> Account {
    fs::read(folder_path().join("git-account.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn save(account: &Account) -> Result<()> {
    let file = folder_path().join("git-account.json");
    fs::create_dir_all(folder_path()).map_err(err)?;
    let temporary = file.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temporary, serde_json::to_vec_pretty(account).map_err(err)?).map_err(err)?;
    fs::rename(&temporary, &file).map_err(err)
}

impl Account {
    fn identity(&self) -> Vec<(&'static str, String)> {
        [("user.name", &self.name), ("user.email", &self.email)].into_iter().filter(|(_, value)| !value.is_empty()).map(|(key, value)| (key, value.clone())).collect()
    }

    fn signing(&self) -> Vec<(&'static str, String)> {
        match self.signing.as_deref() {
            None => Vec::new(),
            Some("") => vec![("commit.gpgsign", "false".into())],
            Some(key) => vec![("gpg.format", "ssh".into()), ("user.signingkey", key.into()), ("commit.gpgsign", "true".into())],
        }
    }

    pub(crate) fn everywhere(&self) -> bool { self.everywhere }

    /// The key Still signs with ("": it doesn't), or none when git's global settings say.
    pub(crate) fn own_signing(&self) -> Option<&str> { if self.everywhere { None } else { self.signing.as_deref() } }

    /// The name and email Still commits with, unless the project has its own.
    pub(crate) fn shown(&self) -> (String, String) {
        let or_global = |own: &str, key| if own.is_empty() || self.everywhere { global_value(key) } else { own.to_owned() };
        (or_global(&self.name, "user.name"), or_global(&self.email, "user.email"))
    }
}

/// Changes the account, and with "All commits" git's global settings to match.
fn change(edit: impl FnOnce(&mut Account)) -> Result<()> {
    let _turn = CHANGING.lock().map_err(err)?;
    let mut account = account();
    edit(&mut account);
    if account.everywhere {
        let values = [account.identity(), account.signing()].concat();
        for (key, _) in &values {
            if !account.wrote.contains_key(*key) { account.before.insert((*key).into(), global_values(key)?); }
        }
        // First on the disk, so what was there can be put back whatever happens next.
        account.wrote.extend(values.iter().map(|(key, value)| ((*key).to_owned(), value.clone())));
        save(&account)?;
        for (key, value) in &values {
            check(global_git().args(["config", "--global", "--replace-all", key, value]).output().map_err(err)?)?;
        }
    } else {
        // A setting that was changed since isn't Still's any more.
        for (key, value) in std::mem::take(&mut account.wrote) {
            let before = account.before.remove(&key).unwrap_or_default();
            if global_values(&key)? != [value] { continue }
            check(global_git().args(["config", "--global", "--unset-all", &key]).output().map_err(err)?)?;
            for value in before { check(global_git().args(["config", "--global", "--add", &key, &value]).output().map_err(err)?)?; }
        }
        save(&account)?;
    }
    refresh_terminals();
    Ok(())
}

fn global_values(key: &str) -> Result<Vec<String>> {
    let output = global_git().args(["config", "--global", "-z", "--get-all", key]).output().map_err(err)?;
    // (1: it isn't set.)
    if output.status.code() == Some(1) { return Ok(Vec::new()) }
    Ok(String::from_utf8_lossy(&check(output)?.stdout).split_terminator('\0').map(String::from).collect())
}

pub(crate) fn set_identity(name: &str, email: &str) -> Result<()> { change(|account| { account.name = name.into(); account.email = email.into() }) }

/// Signs commits with this public key file, or with "" doesn't sign them.
pub(crate) fn set_signing(key: &str) -> Result<()> { change(|account| account.signing = Some(key.into())) }

/// "Commits in Still" or "All commits".
pub(crate) fn set_everywhere(everywhere: bool) -> Result<()> { change(|account| account.everywhere = everywhere) }

// ---- Before Still is uninstalled ----

/// What uninstalling takes back, for the plan: git's global settings, and the sign-in when only Still's
/// own helper has it. A sign-in in the person's own password store is Git's, for other programs too.
pub(crate) fn describe_uninstall() -> (Vec<String>, bool) {
    let account = account();
    let mut undone = Vec::new();
    if account.everywhere { undone.push("The name and signing Still set in Git for all commits. Git gets back what it had before".to_owned()) }
    if !account.helper.is_empty() { undone.push("Your GitHub sign-in, which only Still uses".to_owned()) }
    (undone, account.helper.is_empty())
}

/// Takes it back. Git's settings matter most: they can name a signing key that goes with Still's folder,
/// and then no commit would work any more.
pub(crate) fn before_uninstall() -> Result<()> {
    let account = account();
    if account.everywhere { set_everywhere(false)?; }
    if !account.helper.is_empty() { sign_out()?; }
    Ok(())
}

// ---- Commits made in Still ----

/// What Still's choices come to in a project. A project with a name or key of its own keeps it, whether
/// that's in its own settings or in a file the person's settings include for its folder.
fn overrides(cwd: &Path) -> Vec<(&'static str, String)> {
    let account = account();
    if account.everywhere || (account.identity().is_empty() && account.signing().is_empty()) { return Vec::new() }
    let list = |mut command: Command| command.args(["config", "--list", "--show-scope", "-z"]).output().map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default();
    let (here, usual) = (list(background_git(cwd)), list(global_git()));
    let its_own = |key: &str| {
        let mine = |listing: &str| entries(listing).filter(|(own, name, _)| *own && *name == key).last().map(|(_, _, value)| value.to_owned());
        entries(&here).any(|(own, name, _)| !own && name == key) || mine(&here) != mine(&usual)
    };
    let mut values: Vec<_> = account.identity().into_iter().filter(|(key, _)| !its_own(key)).collect();
    // These belong together: a key of one kind doesn't work with the other's format.
    if !["gpg.format", "user.signingkey", "commit.gpgsign"].into_iter().any(its_own) { values.extend(account.signing()); }
    values
}

/// For a command that makes a commit.
pub(crate) fn commit_as(command: &mut Command, cwd: &Path) {
    for (key, value) in overrides(cwd) { command.args(["-c", &format!("{key}={value}")]); }
}

// ---- The sign-in ----

const HELPER_KEY: &str = "credential.https://github.com.helper";

/// The helper for a sign-in that ends with Still: git's own cache, which keeps it in memory.
static UNTIL_CLOSED: Mutex<Option<String>> = Mutex::new(None);

fn helper() -> Option<String> {
    let session = UNTIL_CLOSED.lock().ok().and_then(|helper| helper.clone());
    session.or_else(|| Some(account().helper).filter(|helper| !helper.is_empty()))
}

/// Gives git the helper that has the sign-in, when git has none of its own.
pub(crate) fn with_helper(command: &mut Command) {
    if let Some(helper) = helper() { command.args(["-c", &format!("{HELPER_KEY}={helper}")]); }
}

/// Whether the person has a credential helper that git uses for github.com.
fn has_helper() -> bool {
    crate::git::plain_git().args(["config", "--get-urlmatch", "credential.helper", "https://github.com"]).output()
        .is_ok_and(|output| output.status.success() && !String::from_utf8_lossy(&output.stdout).trim().is_empty())
}

/// Where to keep the sign-in when this computer has no password store for git.
#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Keep { Session, File }

/// Whether the person has to say where the sign-in is kept, before signing in.
#[tauri::command]
pub async fn github_sign_in_asks() -> Result<bool> {
    tauri::async_runtime::spawn_blocking(|| cfg!(target_os = "linux") && !has_helper()).await.map_err(err)
}

/// Hands git the token, and checks that it was kept.
pub(crate) fn sign_in(login: &str, token: &str, keep: Option<Keep>) -> Result<()> {
    let helper = if has_helper() { String::new() } else if cfg!(windows) { "manager".into() } else if cfg!(target_os = "macos") { "osxkeychain".into() } else {
        match keep {
            None => return Err("Git has no password store on this computer. Choose where to keep the sign-in first.".into()),
            Some(Keep::File) => "store".into(),
            Some(Keep::Session) => String::new(),
        }
    };
    sign_out()?;
    #[cfg(unix)]
    if keep == Some(Keep::Session) && !has_helper() {
        let socket = session_folder()?.join("s").to_string_lossy().replace('\'', r"'\''");
        *UNTIL_CLOSED.lock().map_err(err)? = Some(format!("cache --timeout=604800 --socket='{socket}'"));
    }
    change(|account| account.helper = helper)?;
    let input = zeroize::Zeroizing::new(format!("protocol=https\nhost=github.com\nusername={login}\npassword={token}\n\n"));
    let kept = credential("approve", &input).and_then(|()| {
        // (No answer in time isn't a no: a password store may be waiting for the person.)
        if credential_kept() == Ok(false) { Err("Git didn't keep the sign-in: its credential helper isn't working or isn't installed.".into()) } else { Ok(()) }
    });
    if kept.is_err() { let _ = sign_out(); }
    kept
}

pub(crate) fn sign_out() -> Result<()> {
    let forgotten = credential("reject", "protocol=https\nhost=github.com\n\n");
    end_cache();
    change(|account| account.helper.clear())?;
    forgotten
}

/// Stops git's cache, and with it forgets a sign-in that was only until Still closes.
fn end_cache() {
    if UNTIL_CLOSED.lock().ok().and_then(|mut helper| helper.take()).is_none() { return }
    if let Ok(folder) = session_folder() { stop_cache(&folder) }
}

fn stop_cache(folder: &Path) {
    let socket = folder.join("s");
    if socket.exists() { let _ = crate::git::plain_git().args(["credential-cache", "--socket"]).arg(&socket).arg("exit").output(); }
}

/// Still is closing.
pub fn shut_down() {
    end_cache();
    if let Some(folder) = SESSION.get() { let _ = fs::remove_dir_all(folder); }
}

// ---- Files for as long as Still is open ----

static SESSION: OnceLock<PathBuf> = OnceLock::new();

/// A folder only this person can read, for git's cache and for what the terminals include.
fn session_folder() -> Result<PathBuf> {
    static MAKING: Mutex<()> = Mutex::new(());
    let _turn = MAKING.lock().map_err(err)?;
    if let Some(folder) = SESSION.get().filter(|folder| folder.is_dir()) { return Ok(folder.clone()) }
    let folder = SESSION.get().cloned().unwrap_or_else(|| folder_path().join("git").join(std::process::id().to_string()));
    fs::create_dir_all(&folder).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).map_err(err)?;
    }
    let _ = SESSION.set(folder.clone());
    Ok(folder)
}

/// Removes what a Still that didn't close normally left behind, and stops its cache.
fn clean_up(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else { continue };
        if pid == std::process::id() || running(pid) { continue }
        stop_cache(&entry.path());
        let _ = fs::remove_dir_all(entry.path());
    }
}

#[cfg(unix)]
fn running(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let found = unsafe { libc::kill(pid as libc::pid_t, 0) == 0 };
    found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn running(pid: u32) -> bool {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}};
    // SAFETY: the handle is only opened to see that the process exists, and closed.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() { return false }
        CloseHandle(handle);
        true
    }
}

// ---- Terminals ----

/// The project of each terminal opened, and the file its Git includes.
static TERMINALS: Mutex<BTreeMap<PathBuf, PathBuf>> = Mutex::new(BTreeMap::new());

/// A Git settings file with these settings.
fn settings_file(values: &[(&str, String)]) -> String {
    let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"").replace(['\n', '\r'], " ");
    values.iter().filter_map(|(key, value)| {
        let ((section, _), (group, name)) = (key.split_once('.')?, key.rsplit_once('.')?);
        let part = group.get(section.len() + 1..).map(|part| format!(" \"{}\"", quoted(part))).unwrap_or_default();
        Some(format!("[{section}{part}]\n\t{name} = \"{}\"\n", quoted(value)))
    }).collect()
}

fn write_if_new(file: &Path, text: &str) -> Result<()> {
    if fs::read_to_string(file).is_ok_and(|old| old == text) { return Ok(()) }
    let temporary = file.with_extension("tmp");
    fs::write(&temporary, text).map_err(err)?;
    fs::rename(&temporary, file).map_err(err)
}

fn write_helper(folder: &Path) -> Result<()> {
    write_if_new(&folder.join("sign-in"), &settings_file(&helper().map(|helper| (HELPER_KEY, helper)).into_iter().collect::<Vec<_>>()))
}

/// Brings the files of open terminals up to date with a project's own settings.
pub(crate) fn refresh(cwd: &Path) {
    let file = TERMINALS.lock().ok().and_then(|terminals| terminals.get(cwd).cloned());
    if let Some(file) = file { let _ = write_if_new(&file, &settings_file(&overrides(cwd))); }
}

fn refresh_terminals() {
    let folders: Vec<PathBuf> = TERMINALS.lock().map(|terminals| terminals.keys().cloned().collect()).unwrap_or_default();
    if folders.is_empty() { return }
    if let Ok(folder) = session_folder() { let _ = write_helper(&folder); }
    for cwd in folders { refresh(&cwd); }
}

/// Environment variables for a terminal (or a command of the assistant's) in a project. The Git run there
/// includes two files of Still's: the sign-in, and for this project's repository the name and signing.
/// (Git takes these over a repository's own settings, so other repositories are left to the person's.)
pub(crate) fn terminal_env(cwd: &Path) -> Vec<(String, String)> {
    let made = || -> Result<Vec<(String, String)>> {
        let folder = session_folder()?;
        let number = {
            let mut terminals = TERMINALS.lock().map_err(err)?;
            let next = folder.join(format!("project-{}", terminals.len()));
            terminals.entry(cwd.to_owned()).or_insert(next).clone()
        };
        refresh(cwd);
        write_helper(&folder)?;
        let found = background_git(cwd).args(["rev-parse", "--absolute-git-dir"]).output().ok().filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim_end_matches(['\r', '\n']).to_owned());
        // One that may be made here later.
        let repository = found.unwrap_or_else(|| cwd.join(".git").to_string_lossy().into_owned());
        let slashes = |path: &str| if cfg!(windows) { crate::projects::plain(path).replace('\\', "/") } else { path.to_owned() };
        let mut pattern = String::new();
        for char in slashes(&repository).chars() {
            if "*?[]\\".contains(char) { pattern.push('\\'); }
            pattern.push(char);
        }
        let condition = if cfg!(windows) { "gitdir/i" } else { "gitdir" };
        let includes = [("include.path".to_owned(), folder.join("sign-in")), (format!("includeIf.{condition}:{pattern}.path"), number)];
        // After any the person's own environment has.
        let first: usize = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|count| count.parse().ok()).unwrap_or(0);
        let mut env = vec![("GIT_CONFIG_COUNT".to_owned(), (first + includes.len()).to_string())];
        for (index, (key, file)) in includes.into_iter().enumerate() {
            env.push((format!("GIT_CONFIG_KEY_{}", first + index), key));
            env.push((format!("GIT_CONFIG_VALUE_{}", first + index), slashes(&file.to_string_lossy())));
        }
        Ok(env)
    };
    made().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::signing_tests::with_home;

    fn run(folder: &Path, args: &[&str]) -> String {
        let output = global_git().current_dir(folder).args(args).output().unwrap();
        String::from_utf8_lossy(&check(output).unwrap_or_else(|error| panic!("{args:?}: {error}")).stdout).trim().to_owned()
    }

    fn repository(home: &Path, name: &str) -> PathBuf {
        let folder = home.join(name);
        fs::create_dir_all(&folder).unwrap();
        run(&folder, &["init", "-q"]);
        folder.canonicalize().unwrap()
    }

    /// Who a commit made in Still's Git panel is by.
    fn author(folder: &Path) -> String {
        let mut command = background_git(folder);
        commit_as(&mut command, folder);
        check(command.args(["commit", "-q", "--allow-empty", "-m", "x"]).output().unwrap()).unwrap();
        run(folder, &["log", "-1", "--format=%an <%ae>"])
    }

    /// Who git says it is in a terminal opened for `project`, in `folder`.
    fn in_terminal(env: &[(String, String)], folder: &Path) -> String {
        let output = Command::new("git").current_dir(folder).envs(env.iter().cloned()).args(["config", "--get", "user.email"]).output().unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[test]
    fn commits_in_still_leave_git_alone() {
        with_home("still only", |home| {
            run(home, &["config", "--global", "user.name", "Everyone"]);
            run(home, &["config", "--global", "user.email", "everyone@example.invalid"]);
            let before = fs::read_to_string(home.join(".gitconfig")).unwrap();
            // (A folder name that would mean something in a pattern. Windows allows no star in one.)
            let name = if cfg!(windows) { "my [project]" } else { "my [pro*ject]" };
            let (project, other) = (repository(home, name), repository(home, "other"));
            let env = terminal_env(&project);
            assert_eq!(author(&project), "Everyone <everyone@example.invalid>", "nothing chosen yet");
            set_identity("Me \"O'Neil\" = \\x", "me@example.invalid").unwrap();
            assert_eq!(fs::read_to_string(home.join(".gitconfig")).unwrap(), before);
            assert_eq!(author(&project), "Me \"O'Neil\" = \\x <me@example.invalid>");
            // In a terminal that was already open too, but not for other repositories.
            assert_eq!(in_terminal(&env, &project), "me@example.invalid");
            assert_eq!(in_terminal(&env, &other), "everyone@example.invalid");
            // A name the project has of its own stays, set here or by a file for its folder.
            run(&project, &["config", "user.email", "project@example.invalid"]);
            refresh(&project);
            assert!(author(&project).ends_with("<project@example.invalid>"));
            assert_eq!(in_terminal(&env, &project), "project@example.invalid");
            fs::write(home.join("work"), "[user]\n\temail = work@example.invalid\n").unwrap();
            let there = other.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/");
            run(home, &["config", "--global", &format!("includeIf.gitdir:{there}/.path"), &home.join("work").to_string_lossy()]);
            assert!(author(&other).ends_with("<work@example.invalid>"));
        });
    }

    #[test]
    fn a_repository_made_in_the_terminal_later_counts() {
        with_home("made later", |home| {
            let project = home.join("new");
            fs::create_dir_all(&project).unwrap();
            let project = project.canonicalize().unwrap();
            set_identity("Me", "me@example.invalid").unwrap();
            let env = terminal_env(&project);
            run(&project, &["init", "-q"]);
            assert_eq!(in_terminal(&env, &project), "me@example.invalid");
        });
    }

    #[test]
    fn all_commits_and_back_restores_what_was_there() {
        with_home("everywhere", |home| {
            run(home, &["config", "--global", "user.name", "Before"]);
            run(home, &["config", "--global", "--add", "user.name", "Before, twice"]);
            run(home, &["config", "--global", "gpg.format", "openpgp"]);
            set_identity("Me", "me@example.invalid").unwrap();
            set_signing("/keys/still.pub").unwrap();
            set_everywhere(true).unwrap();
            let now = |key| global_values(key).unwrap();
            assert_eq!((now("user.name"), now("user.email"), now("gpg.format"), now("commit.gpgsign")), (vec!["Me".into()], vec!["me@example.invalid".into()], vec!["ssh".into()], vec!["true".into()]));
            // Another account and no signing: still the first values to go back to.
            set_identity("Me again", "me@example.invalid").unwrap();
            set_signing("").unwrap();
            assert_eq!((now("user.name"), now("commit.gpgsign")), (vec!["Me again".into()], vec!["false".into()]));
            // Changed outside Still meanwhile: left as it is.
            run(home, &["config", "--global", "user.email", "new@example.invalid"]);
            set_everywhere(false).unwrap();
            assert_eq!(now("user.name"), ["Before", "Before, twice"]);
            assert_eq!(now("user.email"), ["new@example.invalid"]);
            assert_eq!(now("gpg.format"), ["openpgp"]);
            assert!(now("commit.gpgsign").is_empty() && now("user.signingkey").is_empty());
            assert_eq!(account().shown().0, "Me again", "Still goes on using it");
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn uninstalling_puts_git_back_and_forgets_only_stills_own_sign_in() {
        with_home("uninstall", |home| {
            run(home, &["config", "--global", "user.name", "Before"]);
            assert_eq!(describe_uninstall(), (Vec::new(), true));
            set_identity("Me", "me@example.invalid").unwrap();
            set_signing("/keys/still.pub").unwrap();
            set_everywhere(true).unwrap();
            sign_in("octo", "marker-1", Some(Keep::File)).unwrap();
            assert_eq!((describe_uninstall().0.len(), describe_uninstall().1), (2, false));
            before_uninstall().unwrap();
            assert_eq!(global_values("user.name").unwrap(), ["Before"]);
            assert!(global_values("commit.gpgsign").unwrap().is_empty() && global_values("user.signingkey").unwrap().is_empty());
            let written = home.join(".git-credentials");
            assert!(!fs::read_to_string(&written).unwrap_or_default().contains("marker"));
            // In the person's own store it stays.
            run(home, &["config", "--global", "credential.helper", "store"]);
            sign_in("octo", "marker-2", None).unwrap();
            before_uninstall().unwrap();
            assert!(fs::read_to_string(&written).unwrap().contains("marker-2"));
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_sign_in_without_a_password_store_is_kept_where_the_person_says() {
        use crate::git::github_account_token;
        with_home("sign-in", |home| {
            let token = |expected: Option<&str>| assert_eq!(github_account_token().unwrap().as_deref().map(String::as_str), expected);
            let written = home.join(".git-credentials");
            assert!(sign_in("octo", "marker-1", None).is_err() && !written.exists(), "never without asking");
            sign_in("octo", "marker-1", Some(Keep::Session)).unwrap();
            token(Some("marker-1"));
            assert!(!written.exists());
            // Closing Still.
            end_cache();
            token(None);
            sign_in("octo", "marker-2", Some(Keep::File)).unwrap();
            token(Some("marker-2"));
            assert!(fs::read_to_string(&written).unwrap().contains("marker-2"));
            // Signing in again without it, and signing out.
            sign_in("octo", "marker-3", Some(Keep::Session)).unwrap();
            token(Some("marker-3"));
            assert!(!fs::read_to_string(&written).unwrap_or_default().contains("marker"));
            sign_out().unwrap();
            token(None);
            assert!(global_value("credential.helper").is_empty() && !home.join(".gitconfig").exists(), "git's settings weren't touched");
            // A helper of the person's own is used, and one that doesn't work is noticed.
            run(home, &["config", "--global", "credential.helper", "nowhere"]);
            assert!(has_helper() && sign_in("octo", "marker-4", None).is_err());
            run(home, &["config", "--global", "credential.helper", "store"]);
            sign_in("octo", "marker-5", None).unwrap();
            token(Some("marker-5"));
            assert!(account().helper.is_empty());
        });
    }
}
