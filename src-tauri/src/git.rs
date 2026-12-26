use crate::{
    git_account,
    process::{check, command, Jobs},
    trust,
    workspace::{err, relative, resolve, root, Result},
};
use serde::Serialize;
use std::{collections::{BTreeMap, BTreeSet, HashMap, HashSet}, path::Path, process::Command};
use tauri::{AppHandle, State};

/// Git in a project's folder. The project's own Git settings can name programs, which Git runs for a
/// folder the person trusts. (Except to check signatures on every log, which nobody asked for.)
/// In a restricted folder this alone isn't enough: use `background_git` to read and `acting_git` to
/// change something.
pub(crate) fn git(cwd: &Path) -> Command {
    let mut command = command("git", cwd);
    command.args(["-c", "log.showSignature=false"]);
    if !trust::is_trusted(cwd) {
        // The file monitor, which would run whenever Git looks for changed files.
        command.args(["-c", "core.fsmonitor=false"]);
        trust::confine(&mut command, cwd);
    }
    git_account::with_helper(&mut command);
    command.arg("--literal-pathspecs").env("GIT_TERMINAL_PROMPT", "0");
    command
}

/// Git for reading: what Still asks by itself (opening a project, showing a file, refreshing the Git
/// panel), and what the person looks at. It leaves the index as it is, since writing it runs hooks.
/// In a restricted folder it also never connects: Git would otherwise fetch an object the repository
/// says is missing, through programs the project names (`core.sshCommand` and others).
pub(crate) fn background_git(cwd: &Path) -> Command {
    let mut command = git(cwd);
    command.env("GIT_OPTIONAL_LOCKS", "0");
    if !trust::is_trusted(cwd) {
        command
            .env("GIT_NO_LAZY_FETCH", "1")
            // For Git before 2.44, which doesn't know the line above: the only protocol allowed is one
            // that doesn't exist. (An empty list would allow a protocol with an empty name.)
            .env("GIT_ALLOW_PROTOCOL", "_");
    }
    command
}

/// `background_git` for calls that read files in the project folder. Git passes those through the
/// filters `.gitattributes` asks for (`filter.<name>.clean` or `.process`). In a restricted folder, a
/// filter named in the project's own settings is replaced by the person's own of that name, or else
/// left out. Files that need it can then show as changed when they aren't. `submodules`: the call also
/// looks inside submodules, which have settings of their own. Of the person's own filters only Git LFS
/// stays: others start in the project folder and can load code from it (`python -m nbstripout`).
pub(crate) fn background_git_reading_files(cwd: &Path, submodules: bool) -> Result<Command> {
    let mut command = background_git(cwd);
    if !trust::is_trusted(cwd) {
        let mut filters = Filters::default();
        for listing in settings(cwd, submodules, &[])? { filters.read(&listing); }
        command.args(filters.replacements()?);
    }
    Ok(command)
}

/// Every Git setting that applies in a folder, as `git config --list --show-scope -z` prints them, and
/// then in each of its submodules: those in the index and in `trees`, which are about to be checked out.
/// (A folder in the project can be a repository all along, and become a submodule by that.)
fn settings(cwd: &Path, submodules: bool, trees: &[&str]) -> Result<Vec<String>> {
    let mut listings = Vec::new();
    let mut repos = vec![(cwd.to_owned(), false)];
    let mut seen = HashSet::new();
    while let Some((folder, submodule)) = repos.pop() {
        let ask = |args: &[&str]| -> Result<String> {
            let mut command = background_git(&folder);
            // As Git itself does when it looks inside a submodule.
            if submodule { command.env("GIT_DIR", ".git"); }
            let output = check(command.args(args).output().map_err(err)?)?.stdout;
            // Refused rather than guessed: a name that isn't kept exactly would be missed.
            String::from_utf8(output).map_err(|_| UNREADABLE_SETTINGS.into())
        };
        listings.push(ask(&["config", "--list", "--show-scope", "-z"])?);
        if !submodules { break }
        let top = ask(&["rev-parse", "--show-toplevel"])?;
        let top = Path::new(top.strip_suffix('\n').unwrap_or(&top)).to_owned();
        // A repository can name itself, or one it's inside, as its submodule.
        if !seen.insert((folder.canonicalize().map_err(err)?, top.clone())) { continue }
        let index = ask(&["--no-literal-pathspecs", "ls-files", "--stage", "--full-name", "-z", "--", ":/"])?;
        let mut links = vec![index];
        if !submodule {
            for tree in trees {
                // Skipped only if there is no such commit. One that's named but not here can't be looked at.
                if ask(&["rev-parse", "--verify", "--quiet", tree]).is_err() { continue }
                links.push(ask(&["ls-tree", "-r", "-z", "--full-tree", tree]).map_err(|_| format!("{} Git hasn't downloaded all of it. Trust it to do this.", trust::RESTRICTED))?);
            }
        }
        for entry in links.iter().flat_map(|list| list.split('\0')).filter(|entry| entry.starts_with("160000 ")) {
            let Some((_, path)) = entry.split_once('\t') else { continue };
            let path = top.join(path);
            if path.join(".git").exists() { repos.push((path, true)) }
        }
    }
    Ok(listings)
}

/// Git for what the person does to the repository: staging, committing, switching branches, fetching.
/// In a restricted folder it's refused when the project's settings or hooks could start a program.
/// They aren't just left out as they are for reading: without the project's filter, for one, a file
/// meant to be encrypted would be committed as it is. `connects`: the command talks to a remote.
/// `trees`: the commits whose files it brings into the folder.
fn acting_git(cwd: &Path, connects: bool, trees: &[&str]) -> Result<Command> {
    let mut command = git(cwd);
    if trust::is_trusted(cwd) { return Ok(command) }
    let refuse = |why: String| Err(format!("{} {why} Trust it to do this.", trust::RESTRICTED));
    let output = |args: &[&str]| text(background_git(cwd).args(args)).map(|text| text.trim_end_matches(['\r', '\n']).to_owned());
    let hooks = output(&["rev-parse", "--git-path", "hooks"])?;
    let mut moved = false;
    let trees = [&["HEAD"], trees].concat();
    for listing in settings(cwd, true, &trees)? {
        for (own, key, value) in entries(&listing) {
            if own {
                // These start in the project folder, and can load code from it.
                if runs_in_the_project(key, value) { return refuse(format!("Your own Git settings start a program in it ({key}).")) }
                continue;
            }
            if !harmless(key) { return refuse(format!("Its Git settings can start other programs ({key}).")) }
            moved |= key == "core.worktree";
            let address = key.starts_with("remote.") && (key.ends_with(".url") || key.ends_with(".pushurl"));
            if connects && address && !on_a_server(value) { return refuse("Its remote isn't on a server.".into()) }
        }
    }
    if moved {
        // As in a submodule. Anywhere else, Git would be changing files outside the project.
        let top = output(&["rev-parse", "--show-toplevel"])?;
        let of = |folder: &Path| text(background_git(folder).args(["rev-parse", "--absolute-git-dir"]));
        if !Path::new(&top).join(".git").exists() || of(Path::new(&top))? != of(cwd)? {
            return refuse("Its Git settings are for files in another folder.".into());
        }
    }
    // The person's own hooks for every repository count too: those often pass on to the project's.
    if !hook_names(&cwd.join(&hooks)).is_empty() { return refuse("It has Git hooks.".into()) }
    command
        // For submodules, which can have their own.
        .args(["-c", if cfg!(windows) { "core.hooksPath=NUL" } else { "core.hooksPath=/dev/null" }])
        .args(["-c", "submodule.recurse=false", "-c", "fetch.recurseSubmodules=false"])
        // Git would bring changes back by itself, or put files elsewhere than the commits checked above say.
        .args(["-c", "merge.autostash=false", "-c", "rebase.autostash=false", "-c", "merge.directoryRenames=false"])
        .env("GIT_ALLOW_PROTOCOL", "http:https:ssh:git");
    Ok(command)
}

/// Whether a setting of the person's own is a filter or merge driver other than Git LFS.
fn runs_in_the_project(key: &str, value: &str) -> bool {
    let program = key.starts_with("filter.") && [".clean", ".smudge", ".process"].iter().any(|end| key.ends_with(end))
        || key.starts_with("merge.") && key.ends_with(".driver");
    program && !value.trim().is_empty() && value.split_whitespace().next() != Some("git-lfs")
}

/// The second half of a pull in a restricted folder.
fn merge_fetched(cwd: &Path) -> Result<Command> {
    let mut command = acting_git(cwd, false, &["@{u}"])?;
    command.args(["merge", "--ff-only", "@{u}"]);
    Ok(command)
}

/// The hooks in a folder, without the examples Git puts there.
fn hook_names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder).into_iter().flatten().flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.ends_with(".sample")).collect();
    names.sort();
    names
}

/// Whether a remote's address is on a server: `https://…`, `ssh://…`, `git://…` or `person@server:path`.
/// A folder on this computer is a repository with settings of its own, and `ext::…` is a command.
fn on_a_server(address: &str) -> bool {
    let address = address.trim();
    if ["http://", "https://", "ssh://", "git://"].iter().any(|start| address.to_lowercase().starts_with(start)) { return true }
    // (One letter before the colon is a Windows drive.)
    address.split_once(':').is_some_and(|(server, path)| server.len() > 1 && !server.contains(['/', '\\']) && !path.starts_with(':') && !path.starts_with("//"))
}

/// What `git config --list --show-scope -z` printed: whether each setting is the person's own (and not
/// the project's), its key and its value.
pub(crate) fn entries(listing: &str) -> impl Iterator<Item = (bool, &str, &str)> {
    let mut fields = listing.split_terminator('\0');
    std::iter::from_fn(move || {
        let (scope, entry) = (fields.next()?, fields.next()?);
        let (key, value) = entry.split_once('\n').unwrap_or((entry, "true"));
        Some((matches!(scope, "system" | "global" | "command"), key, value))
    })
}

/// Settings that can't start a program, or send Git somewhere the person doesn't expect. Anything not
/// listed counts as one that can: Git keeps adding settings.
fn harmless(key: &str) -> bool {
    let (Some((section, _)), Some((group, name))) = (key.split_once('.'), key.rsplit_once('.')) else { return false };
    let named = group.len() > section.len();
    match (section, named) {
        ("extensions" | "user" | "author" | "committer" | "status" | "color" | "column" | "advice" | "gui" | "index", _) => true,
        ("branch", true) => name != "mergeoptions",
        ("remote", true) => matches!(name, "url" | "pushurl" | "fetch" | "push" | "tagopt" | "prune" | "prunetags" | "promisor" | "partialclonefilter" | "skipdefaultupdate" | "skipfetchall" | "mirror" | "gh-resolved" | "followremotehead"),
        ("submodule", true) => matches!(name, "url" | "active" | "branch" | "ignore" | "fetchrecursesubmodules"),
        ("lfs", true) => matches!(name, "access" | "locksverify"),
        (_, true) => false,
        // (The file monitor is always turned off, and the work tree is checked by itself.)
        ("core", _) => matches!(name, "fsmonitor" | "worktree" | "repositoryformatversion" | "filemode" | "bare" | "logallrefupdates" | "ignorecase" | "precomposeunicode" | "symlinks" | "autocrlf" | "safecrlf" | "eol" | "longpaths" | "quotepath" | "abbrev" | "compression" | "untrackedcache" | "splitindex" | "checkstat" | "trustctime" | "commentchar" | "whitespace" | "hidedotfiles" | "excludesfile" | "sparsecheckout" | "sparsecheckoutcone" | "fscache" | "preloadindex" | "multipackindex" | "commitgraph"),
        ("branch", _) => matches!(name, "autosetupmerge" | "autosetuprebase" | "sort"),
        ("remote", _) => name == "pushdefault",
        ("submodule", _) => matches!(name, "active" | "recurse"),
        ("push", _) => matches!(name, "default" | "autosetupremote" | "followtags"),
        ("pull", _) => matches!(name, "rebase" | "ff"),
        ("fetch", _) => matches!(name, "prune" | "prunetags" | "recursesubmodules" | "parallel"),
        ("rebase", _) => name == "autostash",
        ("merge", _) => matches!(name, "conflictstyle" | "ff"),
        ("init", _) => name == "defaultbranch",
        ("commit", _) => matches!(name, "gpgsign" | "verbose" | "status"),
        ("tag", _) => name == "gpgsign",
        ("gpg", _) => name == "format",
        ("diff", _) => matches!(name, "algorithm" | "renames" | "colormoved"),
        ("log", _) => matches!(name, "showsignature" | "date" | "decorate"),
        ("feature", _) => name == "manyfiles",
        ("lfs", _) => name == "repositoryformatversion",
        ("blame", _) => name == "ignorerevsfile",
        ("http", _) => name == "postbuffer",
        ("gc", _) => name == "auto",
        ("maintenance", _) => matches!(name, "auto" | "strategy"),
        _ => false,
    }
}

/// What the project's Git settings and hooks would run, for the trust question: name, when, what.
pub(crate) fn project_programs(cwd: &Path) -> Vec<(&'static str, &'static str, String)> {
    let mut found: Vec<(&'static str, &'static str, String)> = Vec::new();
    for listing in settings(cwd, false, &[]).unwrap_or_default() {
        for (own, key, value) in entries(&listing) {
            let (section, name) = (key.split('.').next().unwrap_or(""), key.rsplit('.').next().unwrap_or(""));
            let when = match (section, name) {
                _ if own => continue,
                ("core", "fsmonitor") if matches!(value.to_lowercase().as_str(), "" | "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0") => continue,
                ("core", "fsmonitor") => "Runs each time Still checks for changes",
                ("core", "sshcommand" | "gitproxy" | "askpass") | ("credential", "helper") | ("remote", "uploadpack" | "receivepack" | "vcs") => "Runs when you fetch, pull or push",
                ("filter", "clean" | "smudge" | "process") => "Runs when Git reads or writes files",
                ("core", "hookspath" | "editor" | "pager" | "alternaterefscommand") | ("diff", "command" | "textconv" | "external") | ("merge", "driver") | ("gpg", "program" | "defaultkeycommand") | ("hook", "command") => "Runs when you use Git",
                ("include" | "includeif", "path") => "Adds settings from another file",
                _ => continue,
            };
            // Git prints these in lower case.
            let what = match key { "core.sshcommand" => "core.sshCommand", "core.hookspath" => "core.hooksPath", key => key }.to_owned();
            if !found.iter().any(|(_, _, other)| *other == what) { found.push(("Command in the Git settings", when, what)); }
        }
    }
    // The first few make the point.
    found.truncate(3);
    if let Ok(hooks) = text(background_git(cwd).args(["rev-parse", "--git-path", "hooks"])) {
        let hooks = cwd.join(hooks.trim_end_matches(['\r', '\n']));
        let names = hook_names(&hooks);
        if !names.is_empty() && trust::within(&hooks, cwd) { found.push(("Git hook", "Runs when you use Git", names.join(", "))); }
    }
    found
}

const UNREADABLE_SETTINGS: &str = "Still can't read this project's Git settings.";

/// The `filter.<name>.<setting>` settings, by key.
#[derive(Default)]
struct Filters {
    /// The person's own.
    own: HashMap<String, String>,
    /// The ones to leave out or replace: those a project sets, and the person's own that aren't Git LFS.
    project: BTreeSet<String>,
    /// A project names programs for Git LFS to run.
    lfs_extension: bool,
}

impl Filters {
    /// Adds what `git config --list --show-scope -z` printed.
    fn read(&mut self, listing: &str) {
        for (own, key, value) in entries(listing) {
            if own && runs_in_the_project(key, value) {
                self.project.insert(key.to_owned());
            } else if own {
                self.own.insert(key.to_owned(), value.to_owned());
            } else if key.starts_with("filter.") {
                self.project.insert(key.to_owned());
            } else if key.to_lowercase().starts_with("lfs.extension.") {
                // (Git LFS doesn't mind the case.)
                self.lfs_extension = true;
            }
        }
    }

    /// Options for `git` that put the person's own settings, or none, over the project's.
    fn replacements(&self) -> Result<Vec<String>> {
        let mut project = self.project.clone();
        if self.lfs_extension {
            // The person's own Git LFS would run them, so it's left out too.
            project.extend(["filter.lfs.clean".into(), "filter.lfs.process".into()]);
        }
        let mut values = BTreeMap::new();
        for key in &project {
            // `git -c` ends the key at the first `=`, so this one couldn't be replaced.
            if key.contains('=') { return Err(UNREADABLE_SETTINGS.into()) }
            let Some((filter, setting)) = key.rsplit_once('.') else { continue };
            let own = self.own.get(key).filter(|_| !(self.lfs_extension && filter == "filter.lfs"));
            let required = format!("{filter}.required");
            match (setting, own) {
                ("clean" | "process", None) => {
                    values.insert(key.clone(), "");
                    // Left out, not failed. (With an empty `process`, Git doesn't use `clean` either.)
                    values.insert(required, "false");
                }
                ("clean" | "process", Some(own)) => { values.insert(key.clone(), own); }
                ("required", own) => { values.entry(required).or_insert(own.map_or("false", String::as_str)); }
                _ => {}
            }
        }
        Ok(values.into_iter().flat_map(|(key, value)| ["-c".to_owned(), format!("{key}={value}")]).collect())
    }
}

fn text(cmd: &mut Command) -> Result<String> {
    Ok(String::from_utf8_lossy(&check(cmd.output().map_err(err)?)?.stdout).into_owned())
}

pub fn initialize_sample(cwd: &Path) {
    if cwd.join(".git").exists() {
        return;
    }
    let sample_git = || {
        let mut cmd = git(cwd);
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        cmd.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null)
            .args([
                "-c",
                "init.templateDir=",
                "-c",
                "core.hooksPath=.git/still-hooks",
            ]);
        cmd
    };
    let succeeded = |cmd: &mut Command| cmd.output().is_ok_and(|output| output.status.success());
    if succeeded(sample_git().args(["init", "--initial-branch=main"]))
        && succeeded(sample_git().args([
            "add",
            "--",
            "src",
            "README.md",
            "requirements.txt",
            ".gitignore",
        ]))
    {
        let _ = sample_git()
            .args([
                "-c",
                "user.name=Still",
                "-c",
                "user.email=sample@still.invalid",
                "commit",
                "--no-gpg-sign",
                "-m",
                "Add orbital period examples",
            ])
            .output();
    }
}

#[derive(Serialize)]
pub struct Change {
    path: String,
    index: char,
    worktree: char,
    original: Option<String>,
}

#[derive(Serialize)]
pub struct GitStatus {
    branch: Option<String>,
    changes: Vec<Change>,
}

#[tauri::command]
pub async fn git_status(root_path: String) -> Result<GitStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        git_account::refresh(&cwd);
        let output = background_git(&cwd)
            .args(["rev-parse", "--show-prefix"])
            .output()
            .map_err(err)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("not a git repository") {
                return Ok(GitStatus {
                    branch: None,
                    changes: Vec::new(),
                });
            }
            return Err(stderr.trim().to_owned());
        }
        let prefix = String::from_utf8_lossy(&output.stdout);
        let prefix = prefix.trim_end_matches(['\r', '\n']);
        let branch = text(background_git(&cwd).args(["symbolic-ref", "--short", "HEAD"]))
            .or_else(|_| text(background_git(&cwd).args(["rev-parse", "--short", "HEAD"])))?
            .trim()
            .to_owned();
        let status = ["status", "--porcelain=v1", "-z", "--untracked-files=all"];
        let entries = text(background_git_reading_files(&cwd, true)?.args(status))
            // Matching renames reads old files, which a partial clone may not have here.
            .or_else(|_| text(background_git_reading_files(&cwd, true)?.args(["-c", "status.renames=false"]).args(status)))?;
        let mut fields = entries.split_terminator('\0');
        let mut changes = Vec::new();
        while let Some(entry) = fields.next() {
            let mut flags = entry.chars();
            let (Some(index), Some(worktree), Some(' ')) =
                (flags.next(), flags.next(), flags.next())
            else {
                continue;
            };
            let original = if matches!(index, 'R' | 'C') || matches!(worktree, 'R' | 'C') {
                fields
                    .next()
                    .and_then(|path| path.strip_prefix(prefix))
                    .map(String::from)
            } else {
                None
            };
            if let Some(path) = flags.as_str().strip_prefix(prefix) {
                changes.push(Change {
                    path: path.to_owned(),
                    index,
                    worktree,
                    original,
                });
            }
        }
        Ok(GitStatus {
            branch: Some(branch),
            changes,
        })
    })
    .await
    .map_err(err)?
}

fn repo_prefix(cwd: &Path) -> Result<String> {
    text(background_git(cwd).args(["rev-parse", "--show-prefix"]))
        .map(|prefix| prefix.trim_end_matches(['\r', '\n']).to_owned())
}

fn blob(cwd: &Path, spec: &str) -> Result<String> {
    let output = background_git(cwd).args(["cat-file", "blob", spec]).output().map_err(err)?;
    if !output.status.success() {
        // A partial clone can name a file it hasn't got, and nothing connects for a restricted folder.
        if !trust::is_trusted(cwd) && background_git(cwd).args(["rev-parse", "--verify", "--quiet", spec]).output().is_ok_and(|out| out.status.success()) {
            return Err(format!("{} Git hasn't downloaded this version of the file. Trust it to do this.", trust::RESTRICTED));
        }
        return Ok(String::new());
    }
    if output.stdout.len() > 4 * 1024 * 1024 || output.stdout.contains(&0) {
        return Err("Diff opens text files up to 4 MB.".into());
    }
    Ok(crate::encoding::decode(output.stdout)?.0)
}

#[derive(Serialize)]
pub struct Diff {
    before: String,
    after: String,
}

#[tauri::command]
pub async fn git_diff(
    root_path: String,
    path: String,
    original: Option<String>,
    staged: bool,
) -> Result<Diff> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        relative(&path)?;
        let prefix = repo_prefix(&cwd)?;
        let indexed = format!(":{prefix}{path}");
        if staged {
            let old_path = original.as_deref().unwrap_or(&path);
            relative(old_path)?;
            return Ok(Diff {
                before: blob(&cwd, &format!("HEAD:{prefix}{old_path}"))?,
                after: blob(&cwd, &indexed)?,
            });
        }
        let before = blob(&cwd, &indexed)?;
        let after = match cwd.join(&path).symlink_metadata() {
            Ok(_) => crate::workspace::read_file(root_path, path)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(err(error)),
        };
        Ok(Diff { before, after })
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn git_stage(
    root_path: String,
    path: String,
    original: Option<String>,
    unstaged: bool,
) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        relative(&path)?;
        if let Some(original) = original.as_deref() {
            relative(original)?;
        }
        if cwd.join(&path).exists() {
            resolve(&cwd, &path)?;
        }
        let mut cmd = acting_git(&cwd, false, &[])?;
        if unstaged {
            let has_head = background_git(&cwd)
                .args(["rev-parse", "--verify", "HEAD"])
                .output()
                .map_err(err)?
                .status
                .success();
            if has_head {
                cmd.args(["reset", "-q", "HEAD", "--", &path]);
            } else {
                cmd.args(["rm", "--cached", "-f", "--", &path]);
            }
        } else {
            cmd.args(["add", "-A", "--", &path]);
        }
        if let Some(original) = original {
            cmd.arg(original);
        }
        check(cmd.output().map_err(err)?)?;
        Ok(())
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub fn git_action(
    app: AppHandle,
    jobs: State<Jobs>,
    root_path: String,
    id: String,
    action: String,
    message: Option<String>,
) -> Result<()> {
    let cwd = root(&root_path)?;
    jobs.start(app, id, false, move |job| {
        let mut cmd = acting_git(&cwd, action != "commit", &[])?;
        let mut label = action.clone();
        match action.as_str() {
            "commit" => {
                let message = message
                    .as_deref()
                    .map(str::trim)
                    .filter(|message| !message.is_empty())
                    .ok_or("Enter a commit message.")?;
                git_account::commit_as(&mut cmd, &cwd);
                cmd.args(["commit", "-m", message]);
            }
            "push" => {
                let upstream = background_git(&cwd).args(["rev-parse", "--abbrev-ref", "@{u}"]).output().is_ok_and(|out| out.status.success());
                if upstream {
                    cmd.args(["push", "--progress"]);
                } else {
                    let remote = text(background_git(&cwd).args(["remote"]))?;
                    let remote = remote.lines().find(|name| *name == "origin").or_else(|| remote.lines().next())
                        .ok_or("This repository has no remote. Add one with `git remote add origin <url>` in the terminal.")?
                        .to_owned();
                    label = format!("push -u {remote} HEAD");
                    cmd.args(["push", "--progress", "-u", &remote, "HEAD"]);
                }
            }
            "pull" if trust::is_trusted(&cwd) => {
                cmd.args(["pull", "--ff-only", "--progress"]);
            }
            "pull" => {
                // In two steps, to look at what arrives before it's put in the folder.
                cmd.args(["fetch", "--progress"]);
                job.emit("command", "$ git pull\n".into());
                let (code, _) = job.run(&mut cmd, false)?;
                if code != 0 { return Ok((code, Vec::new())) }
                let (code, _) = job.run(&mut merge_fetched(&cwd)?, false)?;
                return Ok((code, Vec::new()));
            }
            "fetch" => {
                cmd.args(["fetch", "--all", "--prune", "--progress"]);
            }
            _ => return Err("Unknown Git action.".into()),
        }
        job.emit("command", format!("$ git {label}\n"));
        let (code, _) = job.run(&mut cmd, false)?;
        Ok((code, Vec::new()))
    })
}

#[derive(Serialize)]
pub struct Branches {
    current: Option<String>,
    local: Vec<String>,
    remote: Vec<String>,
}

#[tauri::command]
pub async fn git_branches(root_path: String) -> Result<Branches> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        // The full name without refs/heads/ or refs/remotes/. Git's own short one makes "origin" of
        // refs/remotes/origin/HEAD, and "heads/x" of a branch x beside a tag x.
        let list = |kind: &str| -> Result<Vec<String>> {
            Ok(text(background_git(&cwd).args(["for-each-ref", "--format=%(refname:lstrip=2)", "--sort=-committerdate", kind]))?
                .lines()
                .filter(|name| !name.ends_with("/HEAD") && !name.is_empty())
                .map(String::from)
                .collect())
        };
        Ok(Branches {
            current: text(background_git(&cwd).args(["symbolic-ref", "HEAD"])).ok().map(|name| name.trim().trim_start_matches("refs/heads/").to_owned()),
            local: list("refs/heads")?,
            remote: list("refs/remotes")?,
        })
    })
    .await
    .map_err(err)?
}

fn valid_branch(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty()
        || name.starts_with('-')
        || name.contains("..")
        || name.ends_with('/')
        || name.ends_with(".lock")
        || name.chars().any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c))
    {
        return Err("Enter a valid branch name.".into());
    }
    Ok(name)
}

#[tauri::command]
pub async fn git_checkout(root_path: String, branch: String, create: bool) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        let branch = valid_branch(&branch)?.to_owned();
        // Every way Git could read the name.
        let trees = [branch.clone(), format!("refs/heads/{branch}"), format!("refs/remotes/{branch}"), format!("refs/heads/{}", branch.split_once('/').map_or("", |(_, local)| local))];
        let mut cmd = acting_git(&cwd, false, &trees.each_ref().map(String::as_str))?;
        if create {
            cmd.args(["checkout", "-b", &branch]);
        } else if let Some((_, local)) = branch.split_once('/').filter(|_| {
            background_git(&cwd).args(["show-ref", "--verify", "--quiet", &format!("refs/remotes/{branch}")]).status().is_ok_and(|status| status.success())
        }) {
            // A remote branch: create or switch to the tracking branch.
            let exists = background_git(&cwd).args(["show-ref", "--verify", "--quiet", &format!("refs/heads/{local}")]).status().is_ok_and(|status| status.success());
            if exists {
                cmd.args(["checkout", "--no-guess", local]);
            } else {
                cmd.args(["checkout", "--track", &branch]);
            }
        } else {
            cmd.args(["checkout", "--no-guess", &branch]);
        }
        check(cmd.output().map_err(err)?)?;
        Ok(())
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn git_stage_all(root_path: String, unstage: bool) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        let mut cmd = acting_git(&cwd, false, &[])?;
        if unstage {
            let has_head = background_git(&cwd).args(["rev-parse", "--verify", "HEAD"]).output().map_err(err)?.status.success();
            if has_head {
                cmd.args(["reset", "-q", "HEAD", "--", "."]);
            } else {
                cmd.args(["rm", "--cached", "-r", "-q", "-f", "--", "."]);
            }
        } else {
            cmd.args(["add", "-A", "--", "."]);
        }
        check(cmd.output().map_err(err)?)?;
        Ok(())
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn git_discard(root_path: String, path: String, untracked: bool) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        relative(&path)?;
        if untracked {
            // Untracked files go to the system trash so they can be recovered.
            let full = resolve(&cwd, &path)?;
            return trash::delete(full).map_err(err);
        }
        check(acting_git(&cwd, false, &[])?.args(["checkout", "--", &path]).output().map_err(err)?)?;
        Ok(())
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
pub struct Commit {
    hash: String,
    subject: String,
    author: String,
    when: String,
}

#[tauri::command]
pub async fn git_log(root_path: String) -> Result<Vec<Commit>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        let output = background_git(&cwd).args(["log", "-n", "40", "--pretty=format:%h%x1f%s%x1f%an%x1f%ar"]).output().map_err(err)?;
        if !output.status.success() {
            return Ok(Vec::new());
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\x1f');
                Some(Commit {
                    hash: parts.next()?.into(),
                    subject: parts.next()?.into(),
                    author: parts.next()?.into(),
                    when: parts.next()?.into(),
                })
            })
            .collect())
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn git_init(root_path: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        let ok = git(&cwd).args(["init", "-q", "-b", "main"]).output().is_ok_and(|out| out.status.success());
        if !ok {
            check(git(&cwd).args(["init", "-q"]).output().map_err(err)?)?;
        }
        Ok(())
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
pub struct Stash {
    index: u32,
    message: String,
    when: String,
}

/// The commit a ref points to, if there is such a ref.
fn commit_at(cwd: &Path, name: &str) -> Option<String> {
    text(background_git(cwd).args(["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")])).ok().map(|hash| hash.trim().to_owned())
}

/// The files with a conflict that isn't sorted out yet, anywhere in the repository.
fn conflicted(cwd: &Path) -> Result<Vec<String>> {
    let listing = text(background_git(cwd).args(["--no-literal-pathspecs", "ls-files", "--unmerged", "--full-name", "-z", "--", ":/"]))?;
    let mut files: Vec<String> = listing.split_terminator('\0').filter_map(|entry| Some(entry.split_once('\t')?.1.to_owned())).collect();
    files.dedup();
    Ok(files)
}

/// `also`: what else went wrong, in Git's words. A new file in the stash may then not have come back, so
/// the stash can hold the only copy.
fn stash_conflict(files: &[String], also: &str) -> String {
    let named = match files {
        [one] => one.clone(),
        [first, second] => format!("{first} and {second}"),
        [first, second, rest @ ..] => format!("{first}, {second} and {} more", rest.len()),
        [] => String::new(),
    };
    let open = if files.len() == 1 { "it" } else { "them" };
    let conflict = format!("The stash conflicts with your files in {named}. Open {open} to choose what to keep. The stash itself is kept");
    if also.is_empty() {
        format!("{conflict}, so nothing is lost: drop it under Stashes when you're done.")
    } else {
        format!("{conflict}. Not all of it may have come back, so don't drop it yet. Git also said: {also}")
    }
}

/// Stashes: put changes aside (`push`, untracked files too), bring the latest back (`pop`),
/// or apply / drop a particular one. Returns the list after the action.
#[tauri::command]
pub async fn git_stash(root_path: String, action: String, index: Option<u32>, message: Option<String>) -> Result<Vec<Stash>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        let target = format!("stash@{{{}}}", index.unwrap_or(0));
        // What's in the folder, in the index, and the untracked files.
        let parts = [target.clone(), format!("{target}^2"), format!("{target}^3")];
        let trees = parts.each_ref().map(String::as_str);
        match action.as_str() {
            "push" => {
                let mut cmd = acting_git(&cwd, false, &[])?;
                git_account::commit_as(&mut cmd, &cwd);
                cmd.args(["stash", "push", "--include-untracked"]);
                if let Some(message) = message.as_deref().map(str::trim).filter(|value| !value.is_empty()) { cmd.args(["-m", message]); }
                let before = commit_at(&cwd, "refs/stash");
                check(cmd.output().map_err(err)?)?;
                // Git calls this a success too.
                if commit_at(&cwd, "refs/stash") == before { return Err("There are no changes to stash.".into()) }
            }
            "pop" | "apply" => {
                if !conflicted(&cwd)?.is_empty() { return Err("Some files still have conflicts from before. Sort those out and stage them, then bring back the stash.".into()) }
                let output = acting_git(&cwd, false, &trees)?.args(["stash", &action, &target]).output().map_err(err)?;
                if !output.status.success() {
                    // Git names the files only among its ordinary output.
                    let files = conflicted(&cwd)?;
                    if !files.is_empty() { return Err(stash_conflict(&files, String::from_utf8_lossy(&output.stderr).trim())) }
                    check(output)?;
                }
            }
            "drop" => { check(acting_git(&cwd, false, &trees)?.args(["stash", "drop", &target]).output().map_err(err)?)?; }
            "list" => {}
            _ => return Err("Unknown stash action.".into()),
        }
        let listing = text(background_git(&cwd).args(["stash", "list", "--format=%gd%x1f%s%x1f%cr"]))?;
        Ok(listing.lines().filter_map(|line| {
            let mut parts = line.split('\u{1f}');
            let reference = parts.next()?;
            let index = reference.trim_start_matches("stash@{").trim_end_matches('}').parse().ok()?;
            Some(Stash { index, message: parts.next().unwrap_or("").to_owned(), when: parts.next().unwrap_or("").to_owned() })
        }).collect())
    })
    .await
    .map_err(err)?
}

/// Which of these files Git leaves alone (`.gitignore`), so a stash doesn't take them. A file that is
/// tracked anyway isn't one of them.
#[tauri::command]
pub async fn git_ignored(root_path: String, paths: Vec<String>) -> Result<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Write;
        let cwd = root(&root_path)?;
        let mut child = background_git(&cwd).args(["--no-literal-pathspecs", "check-ignore", "-z", "--stdin"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().map_err(err)?;
        // The few files open in Still, so the pipes can't fill up. This command refuses literal paths; the
        // ./ keeps a name that starts with a colon from meaning something else.
        if let Some(mut stdin) = child.stdin.take() { stdin.write_all(paths.iter().map(|path| format!("./{path}\0")).collect::<String>().as_bytes()).map_err(err)?; }
        let output = child.wait_with_output().map_err(err)?;
        // 1: none of them is ignored.
        if output.status.code() == Some(1) { return Ok(Vec::new()) }
        Ok(String::from_utf8_lossy(&check(output)?.stdout).split_terminator('\0').map(|path| path.strip_prefix("./").unwrap_or(path).to_owned()).collect())
    })
    .await
    .map_err(err)?
}

/// Applies a patch for one change: to the index (stage it), or in reverse to the index (unstage it).
#[tauri::command]
pub async fn git_apply_patch(root_path: String, patch: String, cached: bool, reverse: bool) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Write;
        let cwd = root(&root_path)?;
        let mut cmd = acting_git(&cwd, false, &[])?;
        cmd.args(["apply", "--unidiff-zero", "--whitespace=nowarn", "--recount"]);
        if cached { cmd.arg("--cached"); }
        if reverse { cmd.arg("--reverse"); }
        cmd.arg("-").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().map_err(err)?;
        if let Some(mut stdin) = child.stdin.take() { stdin.write_all(patch.as_bytes()).map_err(err)?; }
        check(child.wait_with_output().map_err(err)?)?;
        Ok(())
    })
    .await
    .map_err(err)?
}

/// The `origin` remote's URL (empty when there is none).
#[tauri::command]
pub async fn git_remote_url(root_path: String) -> Result<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        Ok(background_git(&cwd).args(["remote", "get-url", "origin"]).output().ok().filter(|out| out.status.success()).map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned()).unwrap_or_default())
    })
    .await
    .map_err(err)?
}

/// What checking out a pull request did, or needs to know first.
#[derive(Serialize)]
pub struct PrCheckout {
    branch: String,
    /// False: the branch and the pull request have both moved on, so nothing was changed. Ask, and call again with `keep`.
    switched: bool,
    /// How many commits of the branch aren't in the pull request.
    own: u32,
    /// The branch that now holds those commits.
    kept: Option<String>,
    /// What Git complained about although it did switch: a hook of the project's that failed.
    problem: Option<String>,
}

/// Which side to take when both have moved on.
#[derive(Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrKeep {
    /// The branch as it is here.
    Mine,
    /// The pull request as it is on GitHub; the commits here get a branch of their own.
    Latest,
}

/// Fetches a GitHub pull request and switches to it, as the local branch `pr-<number>`. Commits that are
/// only in that branch are never dropped.
#[tauri::command]
pub async fn git_checkout_pr(root_path: String, number: u32, keep: Option<PrKeep>) -> Result<PrCheckout> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        let branch = format!("pr-{number}");
        let full = format!("refs/heads/{branch}");
        // Not straight into the branch: it may hold commits of the person's own.
        check(acting_git(&cwd, true, &[])?.args(["fetch", "origin", &format!("pull/{number}/head")]).output().map_err(err)?)?;
        let latest = commit_at(&cwd, "FETCH_HEAD").ok_or("Git didn't say what it fetched.")?;
        let here = commit_at(&cwd, &full);
        let only_in = |a: &str, b: &str| -> Result<u32> {
            text(background_git(&cwd).args(["rev-list", "--count", a, &format!("^{b}")]))?.trim().parse().map_err(err)
        };
        let (own, new) = match &here {
            Some(here) => (only_in(here, &latest)?, only_in(&latest, here)?),
            None => (0, 1),
        };
        if own > 0 && new > 0 && keep.is_none() { return Ok(PrCheckout { branch, switched: false, own, kept: None, problem: None }) }
        if own > 0 && (new == 0 || keep == Some(PrKeep::Mine)) {
            check(acting_git(&cwd, false, &[&full, &branch])?.args(["checkout", "--no-guess", &branch]).output().map_err(err)?)?;
            return Ok(PrCheckout { branch, switched: true, own, kept: None, problem: None });
        }
        if here.is_some() && text(background_git(&cwd).args(["symbolic-ref", "--quiet", "HEAD"])).map_or(true, |head| head.trim() != full) {
            // Before 2.44, Git would move the branch under the other folder's files.
            let elsewhere = text(background_git(&cwd).args(["for-each-ref", "--format=%(worktreepath)", &full]))?;
            if !elsewhere.trim().is_empty() { return Err(format!("{branch} is already checked out in another folder: {}", elsewhere.trim())) }
        }
        let kept = match &here {
            Some(here) if own > 0 => Some(keep_commits(&cwd, &branch, here)?),
            _ => None,
        };
        // Moves the branch only if the switch itself works.
        let switched = acting_git(&cwd, false, &[&latest])
            .and_then(|mut command| check(command.args(["checkout", "--no-track", "-B", &branch, &latest]).output().map_err(err)?));
        // A hook that fails after the switch makes Git report failure too, but the branch has moved.
        let moved = commit_at(&cwd, &full).as_ref() == Some(&latest) && here.as_ref() != Some(&latest);
        let problem = switched.err();
        if let (Some(message), false) = (&problem, moved) {
            if let (Some((name, true)), Some(here)) = (&kept, &here) {
                let _ = background_git(&cwd).args(["update-ref", "-d", &format!("refs/heads/{name}"), here]).output();
            }
            return Err(message.clone());
        }
        Ok(PrCheckout { branch, switched: true, own, kept: kept.map(|(name, _)| name), problem })
    })
    .await
    .map_err(err)?
}

/// Gives `commit` a branch beside `branch`. Returns its name, and whether it's new.
fn keep_commits(cwd: &Path, branch: &str, commit: &str) -> Result<(String, bool)> {
    for count in 1..1000 {
        let name = if count == 1 { format!("{branch}-earlier") } else { format!("{branch}-earlier-{count}") };
        match commit_at(cwd, &format!("refs/heads/{name}")) {
            Some(there) if there == commit => return Ok((name, false)),
            Some(_) => continue,
            None => {
                check(acting_git(cwd, false, &[])?.args(["branch", "--no-track", &name, commit]).output().map_err(err)?)?;
                return Ok((name, true));
            }
        }
    }
    Err(format!("There are too many copies of {branch} already."))
}

// ---- Commit graph: every branch's commits with their parents, and what a commit changed ----

#[derive(Serialize)]
pub struct GraphCommit {
    hash: String,
    short: String,
    parents: Vec<String>,
    subject: String,
    author: String,
    when: String,
    refs: Vec<String>,
}

/// Commits on all branches, newest first (by date), for drawing the graph.
#[tauri::command]
pub async fn git_graph(root_path: String, limit: Option<u32>) -> Result<Vec<GraphCommit>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        let count = limit.unwrap_or(400).clamp(20, 5000).to_string();
        let output = background_git(&cwd).args(["log", "--all", "--date-order", "-n", &count, "--format=%H%x1f%h%x1f%P%x1f%s%x1f%an%x1f%ar%x1f%D"]).output().map_err(err)?;
        if !output.status.success() { return Ok(Vec::new()) }
        Ok(String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| {
            let mut parts = line.split('\x1f');
            Some(GraphCommit {
                hash: parts.next()?.into(),
                short: parts.next()?.into(),
                parents: parts.next()?.split_whitespace().map(str::to_owned).collect(),
                subject: parts.next()?.into(),
                author: parts.next()?.into(),
                when: parts.next()?.into(),
                refs: parts.next().unwrap_or("").split(", ").map(str::trim).filter(|item| !item.is_empty()).map(str::to_owned).collect(),
            })
        }).collect())
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
pub struct CommitFile {
    path: String,
    #[serde(rename = "oldPath")]
    old_path: Option<String>,
    status: String,
    additions: Option<u32>,
    deletions: Option<u32>,
}

#[derive(Serialize)]
pub struct CommitDetail {
    message: String,
    author: String,
    date: String,
    parent: Option<String>,
    files: Vec<CommitFile>,
}

/// A commit's message and the files it changed (against its first parent).
#[tauri::command]
pub async fn git_commit_detail(root_path: String, hash: String) -> Result<CommitDetail> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        if hash.len() < 4 || hash.len() > 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) { return Err("Unknown commit.".into()) }
        let head = background_git(&cwd).args(["show", "--no-patch", "--format=%B%x1e%an <%ae>%x1e%ad%x1e%P", "--date=format:%Y-%m-%d %H:%M", &hash]).output().map_err(err)?;
        if !head.status.success() { return Err("Unknown commit.".into()) }
        let text = String::from_utf8_lossy(&head.stdout).into_owned();
        let mut parts = text.split('\x1e');
        let message = parts.next().unwrap_or("").trim().to_owned();
        let author = parts.next().unwrap_or("").trim().to_owned();
        let date = parts.next().unwrap_or("").trim().to_owned();
        let parent = parts.next().unwrap_or("").split_whitespace().next().map(str::to_owned);
        let range: Vec<String> = match &parent { Some(parent) => vec!["diff".into(), "--no-ext-diff".into(), "--no-textconv".into(), "-M".into(), parent.clone(), hash.clone()], None => vec!["show".into(), "--no-ext-diff".into(), "--no-textconv".into(), "-M".into(), "--format=".into(), hash.clone()] };
        // With -z, paths are exact: nothing is quoted, and a rename gives its two names apart.
        let names = background_git(&cwd).args(&range).args(["--name-status", "-z"]).output().map_err(err)?;
        let numbers = background_git(&cwd).args(&range).args(["--numstat", "-z"]).output().map_err(err)?;
        let mut counts = HashMap::new();
        let numbers = String::from_utf8_lossy(&numbers.stdout);
        let mut fields = numbers.split_terminator('\0');
        while let Some(entry) = fields.next() {
            let mut entry = entry.splitn(3, '\t');
            let (Some(added), Some(removed), Some(path)) = (entry.next(), entry.next(), entry.next()) else { continue };
            // A rename: no name here, but the old and the new one after it.
            let path = if path.is_empty() { fields.next(); fields.next().unwrap_or("") } else { path };
            counts.insert(path, (added.parse().ok(), removed.parse().ok()));
        }
        let names = String::from_utf8_lossy(&names.stdout);
        let mut fields = names.split_terminator('\0');
        let mut files = Vec::new();
        while let Some(status) = fields.next().and_then(|status| status.chars().next()) {
            let old_path = if matches!(status, 'R' | 'C') { fields.next().map(str::to_owned) } else { None };
            let Some(path) = fields.next() else { break };
            let (additions, deletions) = counts.get(path).copied().unwrap_or((None, None));
            files.push(CommitFile { path: path.to_owned(), old_path, status: status.to_string(), additions, deletions });
        }
        Ok(CommitDetail { message, author, date, parent, files })
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
pub struct GitIdentity {
    name: String,
    email: String,
    /// The name and signing are in git's global settings, for commits outside Still too.
    everywhere: bool,
}

/// Git outside any project, without anything of Still's.
pub(crate) fn plain_git() -> Command {
    let mut command = command("git", &home_dir());
    command.env("GIT_TERMINAL_PROMPT", "0");
    command
}

/// Git outside any project, with the credential helper that has the sign-in.
pub(crate) fn global_git() -> Command {
    let mut command = plain_git();
    git_account::with_helper(&mut command);
    command
}

pub(crate) fn global_value(key: &str) -> String {
    global_git().args(["config", "--global", "--get", key]).output().ok().filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string()).unwrap_or_default()
}

fn identity_now() -> GitIdentity {
    let account = git_account::account();
    let (name, email) = account.shown();
    GitIdentity { name, email, everywhere: account.everywhere() }
}

/// Who commits made in Still are made as, and whether that goes for all of git.
#[tauri::command]
pub async fn git_identity() -> Result<GitIdentity> {
    tauri::async_runtime::spawn_blocking(identity_now).await.map_err(err)
}

/// Uses the name and signing for every commit on this computer, or only for those made in Still.
/// Only the main window may do this.
#[tauri::command]
pub async fn git_identity_everywhere(webview: tauri::Webview, everywhere: bool) -> Result<GitIdentity> {
    crate::ai_http::main_window_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || git_account::set_everywhere(everywhere).map(|()| identity_now())).await.map_err(err)?
}

pub(crate) fn credential(action: &str, input: &str) -> Result<()> {
    use std::io::Write;
    let mut child = global_git().args(["credential", action]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn().map_err(err)?;
    child.stdin.take().ok_or("Couldn't talk to git.")?.write_all(input.as_bytes()).map_err(err)?;
    check(child.wait_with_output().map_err(err)?)?;
    Ok(())
}

/// Signs git in to a GitHub account: commits are made with this name and email, and pushes to
/// github.com use the token, which git's own credential helper keeps (the system's credential store,
/// or without one the place the person chose: `keep`).
/// Only the main window may do this (Step 9).
#[tauri::command]
pub async fn github_account_set(webview: tauri::Webview, login: String, name: String, email: String, token: Option<String>, keep: Option<git_account::Keep>) -> Result<()> {
    // Wiped when dropped, whether or not the window may do this.
    let token = token.map(zeroize::Zeroizing::new);
    crate::ai_http::main_window_only(&webview)?;
    github_account_store(login, name, email, token, keep).await
}

/// What `github_account_set` does, for Rust callers (the GitHub sign-in in ai_http.rs).
pub(crate) async fn github_account_store(login: String, name: String, email: String, token: Option<zeroize::Zeroizing<String>>, keep: Option<git_account::Keep>) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        if name.trim().is_empty() || email.trim().is_empty() || email.contains('\n') || name.contains('\n') { return Err("A name and an email are needed.".into()) }
        if let Some(token) = token.filter(|token| !token.trim().is_empty()) {
            if token.contains('\n') || login.contains('\n') { return Err("That token doesn't look right.".into()) }
            git_account::sign_in(login.trim(), token.trim(), keep)?;
        }
        git_account::set_identity(name.trim(), email.trim())
    })
    .await
    .map_err(err)?
}

/// Forgets the GitHub password or token git keeps (the commit name and email stay as they are).
/// Only the main window may do this.
#[tauri::command]
pub async fn github_account_clear(webview: tauri::Webview) -> Result<()> {
    crate::ai_http::main_window_only(&webview)?;
    tauri::async_runtime::spawn_blocking(git_account::sign_out).await.map_err(err)?
}

// ---- Signed commits ----------------------------------------------------------------------------------
// GitHub marks a commit Verified when it is signed with a key on the author's account. Still signs with an
// SSH key of its own (~/.ssh/still_signing), which git uses through `gpg.format ssh`.

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Signing {
    enabled: bool,
    public_key: String,
    /// What this call's attempt to add the key to GitHub did (see `upload_signing_key`): "added",
    /// "already-in-use", "auth-failed", "no-permission", "no-token", "network" or "failed: …".
    /// Empty when no attempt was made. Never by itself proof that the key is on the account.
    github: String,
    /// What GitHub's own list of the account's signing keys says about this key (see
    /// `signing_key_listed`): "registered", "missing", "unknown-account", "rate-limited",
    /// "no-account", "network" or "failed: …". Empty when not checked.
    verified: String,
    /// Still's own key file (Step 8), checked without changing anything: "protected", or
    /// "needed: <reason>". Empty when signing isn't set up with Still's key.
    protection: String,
}

/// Still's signing key: (private, public).
fn still_key() -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = home_dir().join(".ssh");
    (dir.join("still_signing"), dir.join("still_signing.pub"))
}

/// Whether git's `user.signingkey` is Still's own public key.
fn uses_still_key(configured: &str) -> bool {
    let configured = configured.trim().replace('\\', "/");
    let (_, public) = still_key();
    configured == public.to_string_lossy().replace('\\', "/") || configured == "~/.ssh/still_signing.pub"
}

/// Read-only: whether Still's key file is restricted to its owner.
fn protection_now(configured: &str) -> String {
    if !uses_still_key(configured) {
        return String::new();
    }
    match crate::key_protect::check(&still_key().0) {
        Ok(()) => "protected".into(),
        Err(reason) => format!("needed: {reason}"),
    }
}

fn protect_failed(reason: &str) -> String {
    format!("Couldn't restrict who can read the signing key file ({reason}), so Still didn't turn signing on or change your git settings.")
}

pub(crate) fn home_dir() -> std::path::PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

/// ssh-keygen: on the PATH, else where Windows and Git for Windows keep it.
fn ssh_keygen() -> std::ffi::OsString {
    if cfg!(windows) && !command("where", &home_dir()).arg("ssh-keygen").output().is_ok_and(|out| out.status.success()) {
        for candidate in [r"C:\Windows\System32\OpenSSH\ssh-keygen.exe", r"C:\Program Files\Git\usr\bin\ssh-keygen.exe"] {
            if Path::new(candidate).is_file() { return candidate.into() }
        }
    }
    "ssh-keygen".into()
}

/// The public key git signs with, from `user.signingkey`. Only a public key ("<type> <data> [comment]")
/// is ever returned: git also lets that setting name a *private* key file, and private key text must
/// never reach the page, GitHub or a message. For a private key, the matching ".pub" file is used if
/// there is one; otherwise nothing.
fn signing_key_text(key: &str) -> String {
    let key = key.trim();
    if let Some(literal) = key.strip_prefix("key::") { return public_key_only(literal) }
    if key_material(key).is_some() { return public_key_only(key) }
    let path = match key.strip_prefix("~/") { Some(rest) => home_dir().join(rest), None => std::path::PathBuf::from(key) };
    let named = std::fs::read_to_string(&path).map(|text| public_key_only(&text)).unwrap_or_default();
    if !named.is_empty() {
        return named;
    }
    let mut public = path.into_os_string();
    public.push(".pub");
    std::fs::read_to_string(public).map(|text| public_key_only(&text)).unwrap_or_default()
}

/// `text` if it is exactly one public key line, else "" (a private key, or anything else).
fn public_key_only(text: &str) -> String {
    let text = text.trim();
    if text.lines().count() == 1 && !text.contains("PRIVATE KEY") && key_material(text).is_some() { text.to_string() } else { String::new() }
}

fn signing_now() -> Signing {
    let (key, enabled) = match git_account::account().own_signing() {
        Some(key) => (key.to_owned(), !key.is_empty()),
        None => {
            let key = global_value("user.signingkey");
            let enabled = global_value("commit.gpgsign") == "true" && global_value("gpg.format") == "ssh" && !key.is_empty();
            (key, enabled)
        }
    };
    Signing { enabled, public_key: if key.is_empty() { String::new() } else { signing_key_text(&key) }, github: String::new(), verified: String::new(), protection: protection_now(&key) }
}

/// Makes Still's signing key if there isn't one, and has git sign commits with it. Returns the public key.
fn signing_enable() -> Result<String> {
    signing_enable_with(crate::key_protect::protect)
}

/// Step 8: the private key is restricted to its owner, and that is verified, before git is told to
/// use it. If that fails nothing in git's settings changes; an existing key is never deleted,
/// recreated or rewritten, and links are refused, never followed.
fn signing_enable_with(protect: impl Fn(&Path) -> std::result::Result<(), String>) -> Result<String> {
    let (private, public) = still_key();
    let dir = private.parent().map(Path::to_path_buf).unwrap_or_else(home_dir);
    std::fs::create_dir_all(&dir).map_err(err)?;
    crate::key_protect::refuse_link(&private).map_err(|reason| protect_failed(&reason))?;
    crate::key_protect::refuse_link(&public).map_err(|reason| protect_failed(&reason))?;
    if std::fs::symlink_metadata(&private).is_err() {
        check(command(ssh_keygen(), &dir).args(["-q", "-t", "ed25519", "-N", "", "-C", "Still commit signing", "-f"]).arg(&private).output().map_err(err)?)?;
    }
    protect(&private).map_err(|reason| protect_failed(&reason))?;
    if !public.is_file() {
        let out = command(ssh_keygen(), &dir).args(["-y", "-f"]).arg(&private).output().map_err(err)?;
        check(out.clone())?;
        std::fs::write(&public, &out.stdout).map_err(err)?;
    }
    let key = std::fs::read_to_string(&public).map_err(err)?.trim().to_string();
    if !key.starts_with("ssh-ed25519 ") { return Err("The signing key couldn't be read.".into()) }
    let path = public.to_string_lossy().replace('\\', "/");
    git_account::set_signing(&path)?;
    Ok(key)
}

/// The signed-in GitHub account's token, as git's credential helper keeps it for github.com, for Rust
/// only (Step 9: the pull-request API). It never asks for one (no prompt, no sign-in window: an empty
/// GIT_ASKPASS also stops git falling back to core.askPass or SSH_ASKPASS), gives up after 10 seconds,
/// and wipes git's output once read. Ok(None): not signed in. Err: git couldn't be asked or didn't answer.
pub(crate) fn github_account_token() -> std::result::Result<Option<zeroize::Zeroizing<String>>, ()> {
    credential_fill(credential_fill_command(), CREDENTIAL_LIMIT)
}

/// Whether git has a sign-in for github.com. Err: it couldn't be asked or didn't answer.
pub(crate) fn credential_kept() -> std::result::Result<bool, ()> { github_account_token().map(|token| token.is_some()) }

/// How long git (and any credential helper it starts) may take to answer.
const CREDENTIAL_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// `git credential fill`, never interactive. The input (github.com over HTTPS) is written by
/// `credential_fill`; nothing here comes from the page or goes through a shell.
fn credential_fill_command() -> Command {
    let mut command = global_git();
    command.args(["credential", "fill"]).env("GCM_INTERACTIVE", "never").env("GIT_ASKPASS", "").env("SSH_ASKPASS", "");
    command
}

/// Runs a `git credential fill`-style command for github.com and returns its password, if any.
/// Ok(None) when it has none; Err when it can't run, fails to finish, or takes longer than `limit`.
///
/// The whole operation is bounded by `limit`, plus at most a few seconds of cleanup, including a
/// helper that outlives git and keeps its output pipe open: the output is read on a separate thread
/// and waited for with a deadline, never joined without one. On timeout everything the command
/// started is killed: its process group on Unix (it is started with `process_group(0)`), its Job
/// Object on Windows (it is started suspended and put in the job before it runs, so nothing it
/// starts can escape). A reader thread still blocked after that is left to finish on its own and
/// wipes what it read. All output is wiped once read. Tests pass a stand-in command.
fn credential_fill(mut command: Command, limit: std::time::Duration) -> std::result::Result<Option<zeroize::Zeroizing<String>>, ()> {
    use std::io::{Read, Write};
    use zeroize::{Zeroize, Zeroizing};
    let deadline = std::time::Instant::now() + limit;
    command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let mut tree = Tree::spawn(command)?;
    let written = tree.child.stdin.take().map(|mut stdin| stdin.write_all(b"protocol=https\nhost=github.com\n\n").is_ok()).unwrap_or(false);
    let Some(mut stdout) = tree.child.stdout.take() else {
        tree.kill();
        return Err(());
    };
    let (sender, receiver) = std::sync::mpsc::sync_channel::<Zeroizing<Vec<u8>>>(1);
    std::thread::spawn(move || {
        const MAX: usize = 64 * 1024;
        // Allocated once, so growing never leaves an unwiped copy behind.
        let mut bytes = Zeroizing::new(Vec::with_capacity(MAX));
        let mut chunk = [0u8; 4096];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if bytes.len() + count > MAX {
                        // Far more than a credential: stop reading (git then fails on a full pipe).
                        bytes.zeroize();
                        break;
                    }
                    bytes.extend_from_slice(&chunk[..count]);
                }
            }
        }
        chunk.zeroize();
        // If nobody waits any more, the Zeroizing buffer is wiped when dropped here.
        let _ = sender.send(bytes);
    });
    let remaining = || deadline.saturating_duration_since(std::time::Instant::now());
    let output = receiver.recv_timeout(remaining());
    let status = match output {
        // The pipe closed, so everything that could write to it has finished or closed it.
        Ok(_) => loop {
            match tree.child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if !remaining().is_zero() => std::thread::sleep(std::time::Duration::from_millis(10)),
                _ => break None,
            }
        },
        Err(_) => None,
    };
    let (Ok(bytes), Some(status)) = (output, status) else {
        // Timed out (or git didn't exit): stop git and everything it started; don't wait for the reader.
        tree.kill();
        return Err(());
    };
    tree.finish();
    if !written || !status.success() {
        return Ok(None);
    }
    let token = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| text.lines().find_map(|line| line.strip_prefix("password=").map(|value| Zeroizing::new(value.trim().to_owned()))))
        .filter(|value| !value.is_empty());
    Ok(token)
}

/// How long cleanup may wait for a killed process to be reaped, or for taskkill to finish.
const CLEANUP_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

/// A command started by `credential_fill`, with what is needed to stop everything it starts.
struct Tree {
    child: std::process::Child,
    /// The Job Object holding the command and its descendants (None if Windows wouldn't create one).
    #[cfg(windows)]
    job: Option<windows_job::Job>,
}

impl Tree {
    fn spawn(mut command: Command) -> std::result::Result<Tree, ()> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
            let child = command.spawn().map_err(|_| ())?;
            Ok(Tree { child })
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let Some(job) = windows_job::Job::new() else {
                // No job available: run as before; a timeout falls back to a bounded taskkill.
                let child = command.spawn().map_err(|_| ())?;
                return Ok(Tree { child, job: None });
            };
            // Suspended until it is in the job, so nothing it starts can run outside the job.
            command.creation_flags(CREATE_NO_WINDOW | windows_sys::Win32::System::Threading::CREATE_SUSPENDED);
            let mut child = command.spawn().map_err(|_| ())?;
            let assigned = job.assign(&child);
            if !windows_job::resume(child.id()) {
                // It can't run; stop it (the job, if assigned, also goes when dropped here).
                if assigned {
                    job.terminate();
                }
                let _ = child.kill();
                reap(&mut child);
                return Err(());
            }
            Ok(Tree { child, job: assigned.then_some(job) })
        }
    }

    /// Kills the command and everything it started; waits only a bounded time for any of it.
    fn kill(mut self) {
        #[cfg(unix)]
        {
            // The child leads its own process group (process_group(0)), so its id is the group's id.
            if let Ok(group) = libc::pid_t::try_from(self.child.id()) {
                // SAFETY: kill(2) with a negative pid signals that process group; no memory is involved.
                unsafe {
                    libc::kill(-group, libc::SIGKILL);
                }
            }
        }
        #[cfg(windows)]
        match self.job.take() {
            // Every process in the job, at once; dropping the job closes it (kill-on-close).
            Some(job) => job.terminate(),
            None => taskkill_tree(self.child.id()),
        }
        let _ = self.child.kill();
        reap(&mut self.child);
    }

    /// The command finished normally: anything it left running is left alone, as without a job.
    fn finish(self) {
        #[cfg(windows)]
        if let Some(job) = self.job {
            job.release();
        }
    }
}

/// Waits up to CLEANUP_LIMIT for a killed process to be reaped; gives up after that.
pub(crate) fn reap(child: &mut std::process::Child) {
    let end = std::time::Instant::now() + CLEANUP_LIMIT;
    while std::time::Instant::now() < end {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            _ => return,
        }
    }
}

/// Fallback when no Job Object could be made: System32's taskkill on the tree, by process id (a
/// number, no shell), waited for at most CLEANUP_LIMIT.
#[cfg(windows)]
pub(crate) fn taskkill_tree(pid: u32) {
    let system = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let started = crate::process::command(system.join("System32").join("taskkill.exe"), std::path::Path::new("."))
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Ok(mut taskkill) = started {
        reap(&mut taskkill);
        let _ = taskkill.kill();
        reap(&mut taskkill);
    }
}

/// A Windows Job Object that kills its processes when closed, for `credential_fill`.
#[cfg(windows)]
pub(crate) mod windows_job {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32};
    use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE};
    use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

    pub(crate) struct Job(HANDLE);

    // SAFETY: a job handle can be used and closed from any thread.
    unsafe impl Send for Job {}

    fn set_limits(handle: HANDLE, flags: JOB_OBJECT_LIMIT) -> bool {
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = flags;
        // SAFETY: `info` is a valid, initialised struct of the size passed, alive for the call.
        unsafe { SetInformationJobObject(handle, JobObjectExtendedLimitInformation, (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32) != 0 }
    }

    impl Job {
        /// An unnamed job whose processes are all killed when its last handle is closed.
        pub(crate) fn new() -> Option<Job> {
            // SAFETY: null attributes and name are allowed; the handle is checked before use.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return None;
            }
            let job = Job(handle);
            set_limits(job.0, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE).then_some(job)
        }

        pub(crate) fn assign(&self, child: &std::process::Child) -> bool {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: both handles are valid for the duration of the call.
            unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) != 0 }
        }

        /// Kills every process in the job now; returns without waiting.
        pub(crate) fn terminate(&self) {
            // SAFETY: a valid job handle.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }

        /// Closes the job without killing what is still in it.
        pub(crate) fn release(self) {
            set_limits(self.0, 0);
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is owned by this value and closed once. With kill-on-close still
            // set, closing it kills every process left in the job.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// Resumes the threads of a process started suspended. False if none could be resumed.
    pub(crate) fn resume(pid: u32) -> bool {
        // SAFETY: the snapshot and thread handles are checked and closed; `entry` is a valid
        // THREADENTRY32 with its size set, as the API requires.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
                return false;
            }
            let mut entry = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..Default::default() };
            let mut resumed = false;
            if Thread32First(snapshot, &mut entry) != 0 {
                loop {
                    if entry.th32OwnerProcessID == pid {
                        let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                        if !thread.is_null() {
                            if ResumeThread(thread) != u32::MAX {
                                resumed = true;
                            }
                            CloseHandle(thread);
                        }
                    }
                    if Thread32Next(snapshot, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snapshot);
            resumed
        }
    }
}

/// Whether git has a GitHub account signed in (yes or no only; the token stays in Rust).
#[tauri::command]
pub async fn github_account_signed_in(webview: tauri::Webview) -> Result<bool> {
    crate::ai_http::main_window_only(&webview)?;
    tauri::async_runtime::spawn_blocking(|| github_account_token().map(|token| token.is_some()).map_err(|_| "Couldn't ask git whether a GitHub account is signed in.".to_string())).await.map_err(err)?
}

/// The token git keeps for github.com, for adding the signing key, without ever asking for one (no
/// prompt, no sign-in window). The same hardened reader as `github_account_token` (bounded, output
/// wiped); as before, any failure means "no token" and the key is left for the user to add.
fn github_token() -> Option<zeroize::Zeroizing<String>> {
    github_token_within(credential_fill_command(), CREDENTIAL_LIMIT)
}

fn github_token_within(command: Command, limit: std::time::Duration) -> Option<zeroize::Zeroizing<String>> {
    credential_fill(command, limit).ok().flatten()
}

/// The agent for GitHub's API in the signing-key flow: 15-second limit, statuses returned as values.
fn github_agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(15))).http_status_as_error(false).build().into()
}

/// Adds the public key to the account as a signing key. `api` is GitHub's API address (a stand-in in tests).
/// The result says only what GitHub answered to this request; it is never shown as proof that the key
/// is on the account (see `signing_key_listed`). Raw error text is never returned.
fn upload_signing_key(api: &str, token: &str, key: &str, title: &str) -> String {
    let response = github_agent().post(&format!("{api}/user/ssh_signing_keys"))
        .header("Authorization", &format!("Bearer {token}"))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "Still")
        .send_json(serde_json::json!({ "title": title, "key": key }));
    match response {
        Ok(mut response) => {
            let status = response.status().as_u16();
            let body = response.body_mut().with_config().limit(64 * 1024).read_to_string().unwrap_or_default();
            match status {
                200..=299 => "added".into(),
                // GitHub says this for a key on this account, on another account, or used another way.
                422 if body.contains("already") => "already-in-use".into(),
                401 => "auth-failed".into(),
                403 | 404 => "no-permission".into(),
                _ => format!("failed: GitHub answered {status}"),
            }
        }
        Err(_) => "network".into(),
    }
}

/// The key type and data of a public key, without its comment ("ssh-ed25519 AAAA… comment").
fn key_material(key: &str) -> Option<(String, String)> {
    let mut parts = key.split_whitespace();
    let (kind, data) = (parts.next()?, parts.next()?);
    let public_type = kind.starts_with("ssh-") || kind.starts_with("ecdsa-sha2-") || kind.starts_with("sk-ssh-") || kind.starts_with("sk-ecdsa-");
    (public_type && data.starts_with("AAAA")).then(|| (kind.to_string(), data.to_string()))
}

/// A GitHub user name: letters, digits and single hyphens, at most 39 characters.
fn valid_login(login: &str) -> bool {
    !login.is_empty() && login.len() <= 39 && !login.starts_with('-') && login.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Whether GitHub lists `key` among `login`'s signing keys, from GitHub's public list
/// (`GET /users/{login}/ssh_signing_keys`). No token is sent, so this works whatever the saved token
/// may do. "registered" or "missing" only when GitHub answered with the list; otherwise why not.
fn signing_key_listed(api: &str, login: &str, key: &str) -> String {
    if !valid_login(login) {
        return "no-account".into();
    }
    let Some(wanted) = key_material(key) else { return "failed: the public key couldn't be read".into() };
    let response = github_agent().get(&format!("{api}/users/{login}/ssh_signing_keys?per_page=100"))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "Still")
        .call();
    let mut response = match response {
        Ok(response) => response,
        Err(_) => return "network".into(),
    };
    let status = response.status().as_u16();
    let rate_limited = response.headers().get("x-ratelimit-remaining").and_then(|value| value.to_str().ok()) == Some("0");
    let body = response.body_mut().with_config().limit(1024 * 1024).read_to_string().unwrap_or_default();
    match status {
        200 => match serde_json::from_str::<Vec<serde_json::Value>>(&body) {
            Ok(list) => {
                let found = list.iter().filter_map(|item| item.get("key").and_then(|value| value.as_str())).filter_map(key_material).any(|listed| listed == wanted);
                if found { "registered".into() } else { "missing".into() }
            }
            Err(_) => "failed: GitHub's answer couldn't be read".into(),
        },
        404 => "unknown-account".into(),
        429 => "rate-limited".into(),
        403 if rate_limited => "rate-limited".into(),
        _ => format!("failed: GitHub answered {status}"),
    }
}

/// The signed-in account's GitHub user name, from `GET /user` with the token (only when the page
/// didn't say which account is signed in).
fn login_from_token(api: &str, token: &str) -> Option<String> {
    let mut response = github_agent().get(&format!("{api}/user"))
        .header("Authorization", &format!("Bearer {token}"))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "Still")
        .call()
        .ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    let body = response.body_mut().with_config().limit(1024 * 1024).read_to_string().ok()?;
    let login = serde_json::from_str::<serde_json::Value>(&body).ok()?.get("login")?.as_str()?.to_string();
    valid_login(&login).then_some(login)
}

/// Checks `key` against the account's signing keys: the login the page knows, else the one the
/// token belongs to, else "no-account".
fn verify_signing_key(api: &str, login: Option<&str>, token: Option<&str>, key: &str) -> String {
    let login = match login.filter(|login| valid_login(login)) {
        Some(login) => login.to_string(),
        None => match token.and_then(|token| login_from_token(api, token)) {
            Some(login) => login,
            None => return "no-account".into(),
        },
    };
    signing_key_listed(api, &login, key)
}

/// Adds git's signing key to GitHub (when a token is available), then checks GitHub's list whatever
/// the upload answered: an error doesn't prove the key is missing, and "already in use" doesn't prove
/// it is on this account.
fn register_and_verify(api: &str, key: &str, title: &str, login: Option<&str>, token: Option<zeroize::Zeroizing<String>>) -> (String, String) {
    let github = match &token {
        Some(token) => upload_signing_key(api, token, key, title),
        None => "no-token".into(),
    };
    let verified = verify_signing_key(api, login, token.as_ref().map(|token| token.as_str()), key);
    (github, verified)
}

/// Whether git signs commits, and with which public key.
#[tauri::command]
pub async fn git_signing() -> Result<Signing> {
    tauri::async_runtime::spawn_blocking(|| Ok(signing_now())).await.map_err(err)?
}

/// Restricts Still's signing key file to its owner (the explicit "Protect" action in Settings) and
/// verifies it. Changes nothing else: not the key, not git's settings.
#[tauri::command]
pub async fn git_signing_protect() -> Result<Signing> {
    tauri::async_runtime::spawn_blocking(|| {
        crate::key_protect::protect(&still_key().0).map_err(|reason| format!("Couldn't restrict who can read the signing key file ({reason}). Nothing else was changed."))?;
        Ok(signing_now())
    })
    .await
    .map_err(err)?
}

/// Turns commit signing on (making Still's key if there isn't one, adding it to the GitHub account git
/// is signed in to, and checking GitHub's list) or off. Only the main window may do this.
#[tauri::command]
pub async fn git_signing_set(webview: tauri::Webview, enable: bool, title: String, login: Option<String>) -> Result<Signing> {
    crate::ai_http::main_window_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || {
        if !enable {
            git_account::set_signing("")?;
            return Ok(signing_now());
        }
        let key = signing_enable()?;
        let (github, verified) = register_and_verify("https://api.github.com", &key, &title, login.as_deref(), github_token());
        Ok(Signing { github, verified, ..signing_now() })
    })
    .await
    .map_err(err)?
}

/// Tries again to add the key git already signs with to GitHub, then checks GitHub's list. Never
/// makes a new key. Only the main window may do this.
#[tauri::command]
pub async fn git_signing_register(webview: tauri::Webview, title: String, login: Option<String>) -> Result<Signing> {
    crate::ai_http::main_window_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || {
        let now = signing_now();
        if !now.enabled || key_material(&now.public_key).is_none() {
            return Err("Commit signing isn't on, so there is no key to add. Turn on “Sign my commits” first.".to_string());
        }
        let (github, verified) = register_and_verify("https://api.github.com", &now.public_key, &title, login.as_deref(), github_token());
        Ok(Signing { github, verified, ..now })
    })
    .await
    .map_err(err)?
}

/// Checks GitHub's list of the account's signing keys for the key git signs with. Changes nothing.
/// Only the main window may do this.
#[tauri::command]
pub async fn git_signing_check(webview: tauri::Webview, login: Option<String>) -> Result<Signing> {
    crate::ai_http::main_window_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || {
        let now = signing_now();
        if !now.enabled || key_material(&now.public_key).is_none() {
            return Ok(now);
        }
        // The token is used only to learn the account name when the page doesn't know it.
        let token = if login.as_deref().is_some_and(valid_login) { None } else { github_token() };
        let verified = verify_signing_key("https://api.github.com", login.as_deref(), token.as_ref().map(|token| token.as_str()), &now.public_key);
        Ok(Signing { verified, ..now })
    })
    .await
    .map_err(err)?
}

#[cfg(test)]
pub(crate) mod signing_tests {
    use super::*;

    /// How many tests are using the process's own HOME, or -1 while one test has changed it. Git reads
    /// the settings there, and on Windows it can't while another test's git is writing them.
    static HOME_USERS: (std::sync::Mutex<i32>, std::sync::Condvar) = (std::sync::Mutex::new(0), std::sync::Condvar::new());

    /// For a test that runs git with the HOME there is: none changes it while this is held. A test may
    /// hold more than one.
    pub(crate) struct UsualHome(());

    impl UsualHome {
        pub(crate) fn hold() -> Self { count_home(|users| *users >= 0, 1); UsualHome(()) }
    }

    impl Drop for UsualHome {
        fn drop(&mut self) { count_home(|_| true, -1); }
    }

    /// While HOME is changed, for one test at a time.
    struct ChangedHome;

    impl ChangedHome {
        fn hold() -> Self { count_home(|users| *users == 0, -1); ChangedHome }
    }

    impl Drop for ChangedHome {
        fn drop(&mut self) { count_home(|_| true, 1); }
    }

    fn count_home(ready: impl Fn(&i32) -> bool, change: i32) {
        let (users, changed) = &HOME_USERS;
        let mut users = changed.wait_while(users.lock().unwrap_or_else(|poisoned| poisoned.into_inner()), |users| !ready(users)).unwrap_or_else(|poisoned| poisoned.into_inner());
        *users += change;
        changed.notify_all();
    }

    /// Runs `body` with a fresh home folder (its path has a space, as in "C:\\Users\\First Last")
    /// and git reading only that home's global settings. Restores everything afterwards.
    pub(crate) fn with_home(name: &str, body: impl FnOnce(&Path)) {
        let _changed = ChangedHome::hold();
        let home = std::env::temp_dir().join(format!("still signing {name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".still-test")).unwrap();
        let saved: Vec<(&str, Option<std::ffi::OsString>)> = ["HOME", "USERPROFILE", "GIT_CONFIG_NOSYSTEM", "GIT_CONFIG_GLOBAL", "XDG_CONFIG_HOME", "GIT_CONFIG_COUNT"].iter().map(|key| (*key, std::env::var_os(key))).collect();
        std::env::set_var("HOME", &home);
        std::env::remove_var("USERPROFILE");
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::remove_var("GIT_CONFIG_GLOBAL");
        std::env::remove_var("XDG_CONFIG_HOME");
        std::env::remove_var("GIT_CONFIG_COUNT");
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(&home)));
        for (key, value) in saved { match value { Some(value) => std::env::set_var(key, value), None => std::env::remove_var(key) } }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(home.join(".ssh"), std::fs::Permissions::from_mode(0o700));
        }
        std::fs::remove_dir_all(&home).ok();
        if let Err(panic) = outcome { std::panic::resume_unwind(panic) }
    }

    /// git's three signing settings, as they are now.
    fn git_signing_settings() -> [String; 3] {
        [global_value("gpg.format"), global_value("user.signingkey"), global_value("commit.gpgsign")]
    }

    /// A commit signed now verifies against `key`.
    fn signed_commit_verifies(home: &Path, key: &str) -> bool {
        let repo = home.join("repo");
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| { let out = global_git().current_dir(&repo).args(args).output().unwrap(); assert!(out.status.success(), "{:?}: {}", args, String::from_utf8_lossy(&out.stderr)); String::from_utf8_lossy(&out.stdout).to_string() };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        std::fs::write(home.join("allowed"), format!("test@example.com {key}\n")).unwrap();
        git(&["config", "gpg.ssh.allowedSignersFile", &home.join("allowed").to_string_lossy()]);
        let mut commit = global_git();
        commit.current_dir(&repo);
        git_account::commit_as(&mut commit, &repo);
        check(commit.args(["commit", "-q", "--allow-empty", "-m", "signed"]).output().unwrap()).unwrap();
        git(&["log", "-1", "--format=%G?"]).trim() == "G"
    }

    #[test]
    fn signing_fails_closed_when_the_key_cant_be_protected() {
        with_home("closed", |_home| {
            let untouched = git_signing_settings();
            let (private, _) = still_key();
            let error = signing_enable_with(|_| Err("forced failure".into())).unwrap_err();
            assert!(error.contains("forced failure") && error.contains("didn't turn signing on or change your git settings"), "{error}");
            assert_eq!(git_signing_settings(), untouched, "git's settings are unchanged");
            assert!(!signing_now().enabled);
            // The key that was made is kept, and a second failure leaves it exactly as it was.
            let before = std::fs::read(&private).unwrap();
            assert!(signing_enable_with(|_| Err("forced failure".into())).is_err());
            assert!(std::fs::read(&private).unwrap() == before, "the key is untouched");
            assert_eq!(git_signing_settings(), untouched);
            // Once protection works, the same key is used and signing turns on.
            let key = signing_enable().unwrap();
            assert!(std::fs::read(&private).unwrap() == before, "the same key, not a new one");
            let now = signing_now();
            assert!(now.enabled);
            assert_eq!(now.protection, "protected");
            assert_eq!(now.public_key, key);
        });
    }

    #[test]
    fn checking_changes_nothing_and_protect_fixes_an_open_key() {
        with_home("check", |home| {
            let key = signing_enable().unwrap();
            assert_eq!(signing_now().protection, "protected");
            let (private, _) = still_key();
            let before = std::fs::read(&private).unwrap();
            let settings = git_signing_settings();
            // Loosen the file the way an older version or another tool might have left it.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o644)).unwrap();
                let status = signing_now();
                assert_eq!(status.protection, "needed: its permissions are 644, not 600");
                assert_eq!(std::fs::metadata(&private).unwrap().permissions().mode() & 0o777, 0o644, "the status check changed nothing");
            }
            #[cfg(windows)]
            {
                // Put the folder's inherited rules back: an empty, unprotected access list.
                use std::os::windows::ffi::OsStrExt;
                use windows_sys::Win32::Security::Authorization::{SetNamedSecurityInfoW, SE_FILE_OBJECT};
                use windows_sys::Win32::Security::{InitializeAcl, ACL, ACL_REVISION, DACL_SECURITY_INFORMATION, UNPROTECTED_DACL_SECURITY_INFORMATION};
                let name: Vec<u16> = private.as_os_str().encode_wide().chain(Some(0)).collect();
                let mut acl = [0u64; 2];
                let acl_ptr = acl.as_mut_ptr() as *mut ACL;
                unsafe {
                    assert_ne!(InitializeAcl(acl_ptr, std::mem::size_of::<ACL>() as u32, ACL_REVISION), 0);
                    assert_eq!(SetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), acl_ptr, std::ptr::null()), 0);
                }
                assert!(signing_now().protection.starts_with("needed: "), "{}", signing_now().protection);
            }
            // The explicit action protects it, and changes nothing else.
            crate::key_protect::protect(&private).unwrap();
            assert_eq!(signing_now().protection, "protected");
            assert!(std::fs::read(&private).unwrap() == before, "the key is untouched");
            assert_eq!(git_signing_settings(), settings);
            assert!(signed_commit_verifies(home, &key));
        });
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_open_key_is_protected_when_signing_is_turned_on() {
        use std::os::unix::fs::PermissionsExt;
        with_home("existing", |home| {
            let dir = home.join(".ssh");
            std::fs::create_dir_all(&dir).unwrap();
            let private = dir.join("still_signing");
            assert!(command(ssh_keygen(), &dir).args(["-q", "-t", "ed25519", "-N", "", "-C", "Still commit signing", "-f"]).arg(&private).output().unwrap().status.success());
            std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::remove_file(dir.join("still_signing.pub")).unwrap();
            let before = std::fs::read(&private).unwrap();
            let key = signing_enable().unwrap();
            assert_eq!(std::fs::metadata(&private).unwrap().permissions().mode() & 0o777, 0o600);
            assert!(std::fs::read(&private).unwrap() == before, "the contents are unchanged");
            assert_eq!(std::fs::metadata(dir.join("still_signing.pub")).unwrap().permissions().mode() & 0o777 & 0o044, 0o044, "the public key stays readable");
            assert!(signed_commit_verifies(home, &key));
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_key_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        with_home("link", |home| {
            let dir = home.join(".ssh");
            std::fs::create_dir_all(&dir).unwrap();
            let target = home.join("elsewhere");
            std::fs::write(&target, b"not a key").unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::os::unix::fs::symlink(&target, dir.join("still_signing")).unwrap();
            let untouched = git_signing_settings();
            let error = signing_enable().unwrap_err();
            assert!(error.contains("it is a link, not a file"), "{error}");
            assert_eq!(git_signing_settings(), untouched);
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o644);
            assert!(std::fs::read(&target).unwrap() == b"not a key");
            // The same for the public key's place.
            std::fs::remove_file(dir.join("still_signing")).unwrap();
            std::os::unix::fs::symlink(&target, dir.join("still_signing.pub")).unwrap();
            assert!(signing_enable().unwrap_err().contains("it is a link, not a file"));
            assert_eq!(git_signing_settings(), untouched);
            assert!(std::fs::read(&target).unwrap() == b"not a key");
        });
    }

    #[cfg(unix)]
    #[test]
    fn an_unwritable_key_folder_changes_nothing() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            println!("SKIP: running as root, which can write to any folder");
            return;
        }
        with_home("unwritable", |home| {
            let dir = home.join(".ssh");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
            let untouched = git_signing_settings();
            assert!(signing_enable().is_err());
            assert_eq!(git_signing_settings(), untouched);
            assert!(!dir.join("still_signing").exists());
        });
    }

    #[test]
    fn signing_makes_a_key_configures_git_and_uploads() {
        with_home("make", |home| {
        assert!(!signing_now().enabled);
        let key = signing_enable().unwrap();
        assert!(key.starts_with("ssh-ed25519 ") && key.ends_with("Still commit signing"));
        let now = signing_now();
        assert!(now.enabled);
        assert_eq!(now.public_key, key);
        assert_eq!(now.protection, "protected", "only after verification");
        // A second time keeps the same key.
        assert_eq!(signing_enable().unwrap(), key);
        // A commit made now is signed with it, and verifies against it.
        assert!(signed_commit_verifies(home, &key));
        assert_eq!(git_signing_settings(), [const { String::new() }; 3], "git's own settings stay as they are");
        // Turning it off stops signing.
        git_account::set_signing("").unwrap();
        assert!(!signing_now().enabled);

        // The upload: a stand-in for GitHub's API answers as it would.
        for (status, body, expected) in [(201, "{}", "added"), (422, r#"{"message":"key is already in use"}"#, "already-in-use"), (403, "{}", "no-permission")] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = std::thread::spawn(move || {
                use std::io::{Read, Write};
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buffer).unwrap();
                    request.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&request).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                        if request.len() >= end + 4 + length { break }
                    }
                }
                write!(stream, "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
                String::from_utf8_lossy(&request).to_string()
            });
            let outcome = upload_signing_key(&format!("http://127.0.0.1:{port}"), "tok", &key, "Still");
            let request = server.join().unwrap();
            assert_eq!(outcome, expected);
            assert!(request.starts_with("POST /user/ssh_signing_keys"));
            assert!(request.contains("Bearer tok") || request.contains("bearer tok"));
            assert!(request.contains("Still commit signing"));
        }
        });
    }

    // ---- The signed-in account's token (Step 9, pull requests) ----------------------------------

    fn marker() -> String {
        use ring::rand::SecureRandom;
        let mut bytes = [0u8; 8];
        ring::rand::SystemRandom::new().fill(&mut bytes).unwrap();
        format!("STILLTEST-ACCOUNT-{}", bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>())
    }

    #[cfg(unix)]
    fn stand_in(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    #[cfg(unix)]
    #[test]
    fn the_account_token_is_read_from_the_helper_output_only() {
        let token = marker();
        let limit = std::time::Duration::from_secs(5);
        let script = format!("cat >/dev/null; printf 'protocol=https\\nhost=github.com\\nusername=octo\\npassword={token}\\n'");
        assert_eq!(credential_fill(stand_in(&script), limit).unwrap().as_deref().map(String::as_str), Some(token.as_str()));
        // No password, an empty one, a failing helper: not signed in (and no fallback).
        assert!(credential_fill(stand_in("cat >/dev/null; printf 'protocol=https\\nhost=github.com\\n'"), limit).unwrap().is_none());
        assert!(credential_fill(stand_in("cat >/dev/null; printf 'password=\\n'"), limit).unwrap().is_none());
        assert!(credential_fill(stand_in(&format!("cat >/dev/null; printf 'password={token}\\n'; exit 1")), limit).unwrap().is_none(), "a failed run's output isn't trusted");
        // It can't run: an error, not "signed out".
        assert!(credential_fill(Command::new("/nonexistent/still-test-git"), limit).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_that_hangs_is_stopped_at_the_limit() {
        let started = std::time::Instant::now();
        let result = credential_fill(stand_in("exec sleep 30"), std::time::Duration::from_millis(500));
        assert!(result.is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
    }

    /// The real `git credential fill` path, against a throwaway home whose only credential helper is
    /// a test one. Never touches the real credential store.
    #[cfg(unix)]
    #[test]
    fn git_is_asked_without_prompts_and_only_for_github() {
        with_home("account token", |home| {
            // Not signed in, no helper, no terminal: git must answer at once instead of prompting.
            let started = std::time::Instant::now();
            assert!(github_account_token().unwrap().is_none());
            assert!(started.elapsed() < std::time::Duration::from_secs(8));
            // Even with an askpass program set in the environment, it is never run.
            let asked = home.join("askpass-ran");
            let askpass = home.join("askpass.sh");
            std::fs::write(&askpass, format!("#!/bin/sh\ntouch '{}'\necho nope\n", asked.display())).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::env::set_var("GIT_ASKPASS", &askpass);
            std::env::set_var("SSH_ASKPASS", &askpass);
            let result = github_account_token();
            std::env::remove_var("GIT_ASKPASS");
            std::env::remove_var("SSH_ASKPASS");
            assert!(result.unwrap().is_none());
            assert!(!asked.exists(), "no askpass program was run");
            // A helper that has a github.com credential: its password comes back; it was asked for
            // https://github.com only.
            let token = marker();
            let seen = home.join("helper-saw");
            let helper = home.join("helper.sh");
            std::fs::write(&helper, format!("#!/bin/sh\ncat > '{}'\nprintf 'username=octo\\npassword={token}\\n'\n", seen.display())).unwrap();
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
            let out = global_git().args(["config", "--global", "credential.helper", &format!("!'{}'", helper.display())]).output().unwrap();
            assert!(out.status.success());
            assert_eq!(github_account_token().unwrap().as_deref().map(String::as_str), Some(token.as_str()));
            let request = std::fs::read_to_string(&seen).unwrap();
            assert!(request.contains("protocol=https") && request.contains("host=github.com"), "asked for github.com over HTTPS");
        });
    }

    /// Whether a process id is still running (not a zombie we can no longer signal).
    #[cfg(unix)]
    fn running(pid: &str) -> bool {
        let Ok(pid) = pid.trim().parse::<libc::pid_t>() else { return false };
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    fn wait_gone(pid: &str) -> bool {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < end {
            if !running(pid) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    }

    /// The audit's case: the command exits but leaves a process that keeps its output pipe open.
    /// The read must still end at the limit, and the leftover process must be stopped.
    #[cfg(unix)]
    #[test]
    fn a_process_that_outlives_git_and_holds_the_pipe_cannot_block_the_read() {
        let dir = std::env::temp_dir().join(format!("still-credential-outlive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("pid");
        let token = marker();
        // The background sleep inherits stdout and outlives the shell (paths are passed as arguments, not interpolated).
        let mut command = Command::new("sh");
        command.args(["-c", "cat >/dev/null; sleep 30 & echo $! > \"$1\"; printf 'password=%s\\n' \"$2\"; exit 0", "sh"]).arg(&pid_file).arg(&token);
        let started = std::time::Instant::now();
        let result = credential_fill(command, std::time::Duration::from_millis(800));
        let took = started.elapsed();
        assert!(result.is_err(), "output that never ends isn't trusted");
        assert!(took < std::time::Duration::from_secs(3), "{took:?}");
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        assert!(wait_gone(&pid), "the leftover process was stopped");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The same through real git: a helper that hangs (and has a child of its own) is stopped with git.
    #[cfg(unix)]
    #[test]
    fn a_hanging_helper_and_its_children_are_stopped_with_git() {
        with_home("helper hangs", |home| {
            let pid_file = home.join("helper-child");
            let helper = home.join("helper.sh");
            std::fs::write(&helper, format!("#!/bin/sh\ncat >/dev/null\nsleep 30 &\necho $! > '{}'\nwait\n", pid_file.display())).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(global_git().args(["config", "--global", "credential.helper", &format!("!'{}'", helper.display())]).status().unwrap().success());
            let started = std::time::Instant::now();
            assert!(credential_fill(credential_fill_command(), std::time::Duration::from_millis(800)).is_err());
            assert!(started.elapsed() < std::time::Duration::from_secs(3), "{:?}", started.elapsed());
            let pid = std::fs::read_to_string(&pid_file).unwrap();
            assert!(wait_gone(&pid), "the helper's own child was stopped too");
        });
    }

    /// The signing-key upload's reader: the token when git has one, none when it hasn't, and none
    /// (quickly) when the helper hangs.
    #[cfg(unix)]
    #[test]
    fn the_signing_key_reader_is_bounded_and_unchanged_in_meaning() {
        with_home("signing token", |home| {
            use std::os::unix::fs::PermissionsExt;
            let limit = std::time::Duration::from_millis(800);
            assert!(github_token_within(credential_fill_command(), limit).is_none(), "no helper: no token");
            let token = marker();
            let helper = home.join("helper.sh");
            std::fs::write(&helper, format!("#!/bin/sh\ncat >/dev/null\nprintf 'username=octo\\npassword={token}\\n'\n")).unwrap();
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(global_git().args(["config", "--global", "credential.helper", &format!("!'{}'", helper.display())]).status().unwrap().success());
            assert_eq!(github_token_within(credential_fill_command(), limit).as_deref().map(String::as_str), Some(token.as_str()));
            std::fs::write(&helper, "#!/bin/sh\ncat >/dev/null\nexec sleep 30\n").unwrap();
            let started = std::time::Instant::now();
            assert!(github_token_within(credential_fill_command(), limit).is_none(), "a hanging helper: no token");
            assert!(started.elapsed() < std::time::Duration::from_secs(3), "{:?}", started.elapsed());
        });
    }

    // ---- Windows: the Job Object (compiled on every target; run only on Windows) -----------------

    /// Whether a process id is still running (Windows).
    #[cfg(windows)]
    fn running(pid: &str) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        let Ok(pid) = pid.trim().trim_start_matches('\u{feff}').parse::<u32>() else { return false };
        // SAFETY: the handle is checked and closed; `code` outlives the call.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(handle, &mut code) != 0;
            CloseHandle(handle);
            ok && code == STILL_ACTIVE as u32
        }
    }

    /// A PowerShell stand-in for git. The script has no double quotes, so no quoting can change it;
    /// values reach it through environment variables, never by building the command text.
    #[cfg(windows)]
    fn powershell(script: &str) -> Command {
        let mut command = Command::new("powershell.exe");
        command.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]);
        command
    }

    /// Held by each test that needs PowerShell to start within a limit. Its first start on a fresh
    /// machine, or several at once, can take longer than those limits, so it is started once
    /// beforehand and the tests take turns.
    #[cfg(windows)]
    fn powershell_ready() -> std::sync::MutexGuard<'static, bool> {
        static READY: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
        let mut ready = READY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !*ready {
            *ready = powershell("exit 0").stdin(std::process::Stdio::null()).status().unwrap().success();
        }
        ready
    }

    #[cfg(windows)]
    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("still-credential-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(windows)]
    #[test]
    fn windows_the_password_is_read_and_missing_or_failed_mean_signed_out() {
        let _turn = powershell_ready();
        let token = marker();
        let limit = std::time::Duration::from_secs(20);
        let mut found = powershell("[void][Console]::In.ReadToEnd(); [Console]::Out.Write('protocol=https' + [char]10 + 'host=github.com' + [char]10 + 'password=' + $env:STILL_TEST_TOKEN + [char]10)");
        found.env("STILL_TEST_TOKEN", &token);
        assert_eq!(credential_fill(found, limit).unwrap().as_deref().map(String::as_str), Some(token.as_str()));
        let missing = powershell("[void][Console]::In.ReadToEnd(); [Console]::Out.Write('protocol=https' + [char]10)");
        assert!(credential_fill(missing, limit).unwrap().is_none());
        let mut failed = powershell("[void][Console]::In.ReadToEnd(); [Console]::Out.Write('password=' + $env:STILL_TEST_TOKEN + [char]10); exit 1");
        failed.env("STILL_TEST_TOKEN", &token);
        assert!(credential_fill(failed, limit).unwrap().is_none(), "a failed run's output isn't trusted");
        assert!(credential_fill(Command::new(r"C:\nonexistent\still-test-git.exe"), limit).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_a_hanging_command_is_killed_at_the_limit() {
        let _turn = powershell_ready();
        let dir = temp_dir("hang");
        let pid_file = dir.join("pid");
        let mut command = powershell("Set-Content -LiteralPath $env:STILL_TEST_PIDFILE -Value $PID; Start-Sleep -Seconds 60");
        command.env("STILL_TEST_PIDFILE", &pid_file);
        let limit = std::time::Duration::from_secs(8);
        let started = std::time::Instant::now();
        assert!(credential_fill(command, limit).is_err());
        let took = started.elapsed();
        assert!(took < limit + std::time::Duration::from_secs(5), "{took:?}");
        let pid = std::fs::read_to_string(&pid_file).expect("the stand-in started within the limit");
        assert!(wait_gone(&pid), "the hanging process was killed");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The audit's case on Windows: the command exits but a process it started keeps the inherited
    /// output pipe open (cmd's `start /B` passes its handles on). The read must still end at the
    /// limit, and the Job Object must kill the leftover process.
    #[cfg(windows)]
    #[test]
    fn windows_a_process_that_outlives_git_and_holds_the_pipe_is_killed_with_the_job() {
        use std::os::windows::process::CommandExt;
        let _turn = powershell_ready();
        let dir = temp_dir("outlive");
        let pid_file = dir.join("pid");
        let mut command = Command::new("cmd.exe");
        // /S: cmd strips exactly the outer quotes. The inner PowerShell text has no %VAR% for cmd to expand.
        command.raw_arg("/D /S /C \"start \"\" /B powershell.exe -NoProfile -NonInteractive -Command \"Set-Content -LiteralPath $env:STILL_TEST_PIDFILE -Value $PID; Start-Sleep -Seconds 60\" & echo password=leftover\"");
        command.env("STILL_TEST_PIDFILE", &pid_file);
        let limit = std::time::Duration::from_secs(8);
        let started = std::time::Instant::now();
        let result = credential_fill(command, limit);
        let took = started.elapsed();
        assert!(result.is_err(), "output that never ends isn't trusted");
        assert!(took < limit + std::time::Duration::from_secs(5), "{took:?}");
        let pid = std::fs::read_to_string(&pid_file).expect("the leftover process started within the limit");
        assert!(wait_gone(&pid), "the leftover process was killed with the job");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The job itself: a process in it is killed by terminate, and by closing the job.
    #[cfg(windows)]
    #[test]
    fn windows_the_job_kills_its_processes_on_terminate_and_on_close() {
        for close_only in [false, true] {
            let job = windows_job::Job::new().expect("a job object");
            let mut child = powershell("Start-Sleep -Seconds 60").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().unwrap();
            assert!(job.assign(&child));
            if !close_only {
                job.terminate();
            }
            drop(job);
            let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let exited = loop {
                match child.try_wait() {
                    Ok(Some(_)) => break true,
                    _ if std::time::Instant::now() > end => break false,
                    _ => std::thread::sleep(std::time::Duration::from_millis(20)),
                }
            };
            assert!(exited, "close_only={close_only}");
        }
        // A released job leaves its processes running.
        let job = windows_job::Job::new().expect("a job object");
        let mut child = powershell("Start-Sleep -Seconds 60").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().unwrap();
        assert!(job.assign(&child));
        job.release();
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(child.try_wait().unwrap().is_none(), "still running after release");
        let _ = child.kill();
        let _ = child.wait();
    }

    // ---- Signing key on GitHub: what each answer means (stand-in server; no real GitHub) -----------

    /// A local stand-in for GitHub's API: answers each connection with the next reply and records
    /// each request's first line and headers. Returns its address and the recorded requests.
    /// One stand-in reply: status, extra headers and body.
    type Reply = (u16, Vec<(&'static str, String)>, String);

    fn github_stand_in(replies: Vec<Reply>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let mut seen = Vec::new();
            for (status, headers, body) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buffer).unwrap_or(0);
                    if n == 0 { break }
                    request.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&request).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        if request.len() >= end + 4 + length { break }
                    }
                }
                let mut head = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n", body.len());
                for (name, value) in headers { head.push_str(&format!("{name}: {value}\r\n")) }
                let _ = write!(stream, "{head}\r\n{body}");
                seen.push(String::from_utf8_lossy(&request).to_string());
            }
            seen
        });
        (address, server)
    }

    fn closed_address() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        format!("http://127.0.0.1:{port}")
    }

    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIStillTestKeyMaterial Still commit signing";

    #[test]
    fn each_upload_answer_has_its_own_outcome_and_no_raw_text() {
        for (status, body, expected) in [
            (201, "{}".to_string(), "added"),
            (422, r#"{"message":"Validation Failed","errors":[{"message":"key is already in use"}]}"#.to_string(), "already-in-use"),
            (422, r#"{"message":"Validation Failed","errors":[{"message":"key is invalid"}]}"#.to_string(), "failed: GitHub answered 422"),
            (401, r#"{"message":"Bad credentials"}"#.to_string(), "auth-failed"),
            (403, r#"{"message":"Resource not accessible by personal access token"}"#.to_string(), "no-permission"),
            (404, r#"{"message":"Not Found"}"#.to_string(), "no-permission"),
            (500, "oops".to_string(), "failed: GitHub answered 500"),
        ] {
            let (api, server) = github_stand_in(vec![(status, vec![], body)]);
            assert_eq!(upload_signing_key(&api, "tok", KEY, "Still"), expected, "status {status}");
            server.join().unwrap();
        }
        // No connection at all: "network", with none of the transport's own text.
        assert_eq!(upload_signing_key(&closed_address(), "tok", KEY, "Still"), "network");
    }

    #[test]
    fn github_s_list_decides_whether_the_key_is_registered() {
        let listed = |keys: &[&str]| serde_json::to_string(&keys.iter().map(|key| serde_json::json!({ "id": 1, "key": key, "title": "x" })).collect::<Vec<_>>()).unwrap();
        // The same key with another comment (GitHub drops comments) is the same key.
        let (api, server) = github_stand_in(vec![(200, vec![], listed(&["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIStillTestKeyMaterial", "ssh-ed25519 AAAAother"]))]);
        assert_eq!(signing_key_listed(&api, "octo-cat", KEY), "registered");
        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("GET /users/octo-cat/ssh_signing_keys"), "{}", requests[0]);
        assert!(!requests[0].to_ascii_lowercase().contains("authorization:"), "the check sends no token");
        for (status, headers, body, expected) in [
            (200, vec![], listed(&["ssh-ed25519 AAAAother"]), "missing"),
            (200, vec![], "[]".to_string(), "missing"),
            (404, vec![], r#"{"message":"Not Found"}"#.to_string(), "unknown-account"),
            (403, vec![("x-ratelimit-remaining", "0".to_string())], "{}".to_string(), "rate-limited"),
            (429, vec![], "{}".to_string(), "rate-limited"),
            (403, vec![("x-ratelimit-remaining", "12".to_string())], "{}".to_string(), "failed: GitHub answered 403"),
            (200, vec![], "not json".to_string(), "failed: GitHub's answer couldn't be read"),
            (502, vec![], "".to_string(), "failed: GitHub answered 502"),
        ] {
            let (api, server) = github_stand_in(vec![(status, headers, body)]);
            assert_eq!(signing_key_listed(&api, "octo", KEY), expected);
            server.join().unwrap();
        }
        assert_eq!(signing_key_listed(&closed_address(), "octo", KEY), "network");
        // A name that isn't a GitHub user name is never sent anywhere.
        for login in ["", "-octo", "octo/../x", "octo cat", &"a".repeat(40)] {
            assert_eq!(signing_key_listed(&closed_address(), login, KEY), "no-account", "{login:?}");
        }
    }

    #[test]
    fn registering_always_ends_with_a_check_of_github_s_list() {
        // GitHub lists keys without their comment.
        let list = |found: bool| if found { r#"[{"id":1,"key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIStillTestKeyMaterial"}]"#.to_string() } else { "[]".to_string() };
        let token = || Some(zeroize::Zeroizing::new("tok".to_string()));
        // Added, and confirmed.
        let (api, server) = github_stand_in(vec![(201, vec![], "{}".into()), (200, vec![], list(true))]);
        assert_eq!(register_and_verify(&api, KEY, "Still", Some("octo"), token()), ("added".into(), "registered".into()));
        server.join().unwrap();
        // Added, but the check can't be made: the result says exactly that, not "registered".
        let (api, server) = github_stand_in(vec![(201, vec![], "{}".into()), (429, vec![], "{}".into())]);
        assert_eq!(register_and_verify(&api, KEY, "Still", Some("octo"), token()), ("added".into(), "rate-limited".into()));
        server.join().unwrap();
        // "Already in use", and it is on this account.
        let (api, server) = github_stand_in(vec![(422, vec![], r#"{"message":"key is already in use"}"#.into()), (200, vec![], list(true))]);
        assert_eq!(register_and_verify(&api, KEY, "Still", Some("octo"), token()), ("already-in-use".into(), "registered".into()));
        server.join().unwrap();
        // "Already in use", but not as a signing key on this account (another account, or another type).
        let (api, server) = github_stand_in(vec![(422, vec![], r#"{"message":"key is already in use"}"#.into()), (200, vec![], list(false))]);
        assert_eq!(register_and_verify(&api, KEY, "Still", Some("octo"), token()), ("already-in-use".into(), "missing".into()));
        server.join().unwrap();
        // The token can't add keys, but the key is already there (added by hand): the check says so.
        let (api, server) = github_stand_in(vec![(403, vec![], "{}".into()), (200, vec![], list(true))]);
        assert_eq!(register_and_verify(&api, KEY, "Still", Some("octo"), token()), ("no-permission".into(), "registered".into()));
        server.join().unwrap();
        // Signed out (or the sign-in was cancelled): nothing is uploaded, and the public list is still checked.
        let (api, server) = github_stand_in(vec![(200, vec![], list(false))]);
        assert_eq!(register_and_verify(&api, KEY, "Still", Some("octo"), None), ("no-token".into(), "missing".into()));
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1, "no upload without a token");
        // Signed out and no account name known: nothing is sent at all.
        assert_eq!(register_and_verify(&closed_address(), KEY, "Still", None, None), ("no-token".into(), "no-account".into()));
        // A rejected token, with the account name unknown: the name can't be learned, so no check.
        let (api, server) = github_stand_in(vec![(401, vec![], "{}".into()), (401, vec![], "{}".into())]);
        assert_eq!(register_and_verify(&api, KEY, "Still", None, token()), ("auth-failed".into(), "no-account".into()));
        server.join().unwrap();
        // The account name learned from the token when the page doesn't know it.
        let (api, server) = github_stand_in(vec![(201, vec![], "{}".into()), (200, vec![], r#"{"login":"octo"}"#.into()), (200, vec![], list(true))]);
        assert_eq!(register_and_verify(&api, KEY, "Still", None, token()), ("added".into(), "registered".into()));
        let requests = server.join().unwrap();
        assert!(requests[1].starts_with("GET /user ") && requests[2].starts_with("GET /users/octo/ssh_signing_keys"));
    }

    /// git lets `user.signingkey` name a private key file. Still must never read that as "the public
    /// key" (it would reach the page, GitHub and messages): only a public key line is returned, from
    /// the matching ".pub" file when there is one. The private key text here is a fake.
    #[test]
    fn a_private_key_named_by_git_is_never_returned_as_the_public_key() {
        with_home("private signing key", |home| {
            let ssh = home.join(".ssh");
            std::fs::create_dir_all(&ssh).unwrap();
            let private = ssh.join("my_signing");
            std::fs::write(&private, "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAAStillFakePrivateKeyMaterialForATest\n-----END OPENSSH PRIVATE KEY-----\n").unwrap();
            for (name, value) in [("gpg.format", "ssh"), ("commit.gpgsign", "true"), ("user.signingkey", &private.to_string_lossy().replace('\\', "/"))] {
                check(global_git().args(["config", "--global", name, value]).output().unwrap()).unwrap();
            }
            let now = signing_now();
            assert!(now.enabled);
            assert_eq!(now.public_key, "", "no .pub next to it: nothing, never the private key");
            let public = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIStillTestKeyMaterial me@example";
            std::fs::write(ssh.join("my_signing.pub"), format!("{public}\n")).unwrap();
            assert_eq!(signing_now().public_key, public, "the matching .pub file is used");
            // A literal setting that isn't a public key is refused too.
            check(global_git().args(["config", "--global", "user.signingkey", "key::-----BEGIN OPENSSH PRIVATE KEY----- AAAA"]).output().unwrap()).unwrap();
            assert_eq!(signing_now().public_key, "");
            check(global_git().args(["config", "--global", "user.signingkey", &format!("key::{public}")]).output().unwrap()).unwrap();
            assert_eq!(signing_now().public_key, public);
        });
    }
}

/// Opening a project must not run programs named in that project's own Git settings.
#[cfg(test)]
mod project_program_tests {
    use super::*;
    use std::path::PathBuf;

    /// A throwaway repository, and the file its programs write their names to.
    struct Repo {
        dir: PathBuf,
        ran: PathBuf,
        _home: super::signing_tests::UsualHome,
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.dir.parent().unwrap());
        }
    }

    impl Repo {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir().join(format!("still-git-programs-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let repo = Repo { dir: base.join("project"), ran: base.join("ran"), _home: super::signing_tests::UsualHome::hold() };
            make(&repo.dir);
            repo
        }

        fn root(&self) -> String {
            self.dir.to_string_lossy().into_owned()
        }

        /// A shell command (Git runs these through sh, on Windows too) that records `name`.
        fn records(&self, name: &str) -> String {
            format!("echo {name} >> '{}'", self.ran.to_string_lossy().replace('\\', "/"))
        }

        /// The programs that ran since the last call.
        fn ran(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_to_string(&self.ran).unwrap_or_default().lines()
                .map(|line| line.split_whitespace().next().unwrap_or("").to_owned()).collect();
            names.sort();
            names.dedup();
            let _ = std::fs::remove_file(&self.ran);
            names
        }

        /// Plain Git must run `program`, or the test would prove nothing.
        fn control(&self, args: &[&str], program: &str) {
            let _ = Command::new("git").current_dir(&self.dir).args(args).stdin(std::process::Stdio::null()).output().unwrap();
            assert!(self.ran().iter().any(|name| name == program), "plain git {args:?} didn't run {program}: is `git` on PATH a wrapper?");
        }
    }

    fn set_up(cwd: &Path, args: &[&str]) -> String {
        let out = Command::new("git").current_dir(cwd)
            .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", "-c", "protocol.file.allow=always"])
            .args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn make(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        set_up(dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        std::fs::write(dir.join("b.txt"), "two\n").unwrap();
        set_up(dir, &["add", "-A"]);
        set_up(dir, &["commit", "-q", "-m", "first"]);
    }

    fn wait<T>(future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        tauri::async_runtime::block_on(future)
    }

    fn changed(root: &str) -> Vec<String> {
        let mut paths: Vec<String> = wait(git_status(root.to_owned())).unwrap().changes.into_iter().map(|change| change.path).collect();
        paths.sort();
        paths
    }

    /// Everything Still asks Git by itself when a project opens, a tab shows or the Git panel refreshes.
    fn open(root: &str) {
        let _ = wait(git_status(root.to_owned()));
        let _ = wait(git_log(root.to_owned()));
        let _ = wait(git_graph(root.to_owned(), None));
        let _ = wait(crate::check::git_head_text(root.to_owned(), "a.txt".into()));
        let _ = wait(crate::history::git_blame(root.to_owned(), "a.txt".into(), None));
        let _ = wait(crate::history::git_blame(root.to_owned(), "a.txt".into(), Some("one\nmore\n".into())));
    }

    #[test]
    fn the_file_monitor_setting_is_ignored() {
        let repo = Repo::new("fsmonitor");
        set_up(&repo.dir, &["config", "core.fsmonitor", &repo.records("fsmonitor")]);
        repo.control(&["status"], "fsmonitor");
        std::fs::write(repo.dir.join("a.txt"), "changed\n").unwrap();
        assert_eq!(changed(&repo.root()), ["a.txt"]);
        open(&repo.root());
        // What the person does by hand must not start it either.
        let root = repo.root();
        let change = |staged| wait(git_diff(root.clone(), "a.txt".into(), None, staged)).unwrap();
        assert_eq!(change(false).after, "changed\n");
        wait(git_stage(root.clone(), "a.txt".into(), None, false)).unwrap();
        assert_eq!(change(true).after, "changed\n");
        wait(git_stage_all(root.clone(), true)).unwrap();
        wait(git_discard(root.clone(), "a.txt".into(), false)).unwrap();
        wait(git_checkout(root.clone(), "other".into(), true)).unwrap();
        assert_eq!(repo.ran(), [""; 0]);
    }

    #[test]
    fn hooks_do_not_run_when_a_project_opens() {
        let repo = Repo::new("hooks");
        let hook = repo.dir.join(".git/hooks/post-index-change");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\n{}\n", repo.records("hook"))).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Since Git 2.54 hooks can be settings too.
        set_up(&repo.dir, &["config", "hook.x.event", "post-index-change"]);
        set_up(&repo.dir, &["config", "hook.x.command", &repo.records("hook-setting")]);
        // Same text, newer time: status refreshes the index, which is what calls this hook.
        let touch = |ahead| std::fs::File::options().write(true).open(repo.dir.join("a.txt")).unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(ahead)).unwrap();
        touch(60);
        repo.control(&["status"], "hook");
        touch(120);
        open(&repo.root());
        assert_eq!(repo.ran(), [""; 0]);
    }

    fn object(dir: &Path, hash: &str) -> PathBuf {
        dir.join(".git/objects").join(&hash[..2]).join(&hash[2..])
    }

    /// Removes an object from a repository, and returns what its file held.
    fn lose(dir: &Path, hash: &str) -> Vec<u8> {
        let file = object(dir, hash);
        let held = std::fs::read(&file).unwrap();
        #[cfg(windows)]
        {
            let mut allowed = std::fs::metadata(&file).unwrap().permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            allowed.set_readonly(false);
            std::fs::set_permissions(&file, allowed).unwrap();
        }
        std::fs::remove_file(&file).unwrap();
        held
    }

    /// Matching renames needs the old file, which a partial clone may only have on the server.
    #[test]
    fn a_renamed_file_missing_its_old_text_still_shows() {
        let repo = Repo::new("rename");
        let lines: String = (0..50).map(|line| format!("line {line}\n")).collect();
        std::fs::write(repo.dir.join("b.txt"), &lines).unwrap();
        std::fs::write(repo.dir.join(".gitattributes"), "a.txt filter=one\n").unwrap();
        set_up(&repo.dir, &["add", "-A"]);
        set_up(&repo.dir, &["commit", "-q", "-m", "lines"]);
        let old = set_up(&repo.dir, &["rev-parse", "HEAD:b.txt"]);
        set_up(&repo.dir, &["mv", "b.txt", "c.txt"]);
        std::fs::write(repo.dir.join("c.txt"), lines + "more\n").unwrap();
        set_up(&repo.dir, &["add", "c.txt"]);
        set_up(&repo.dir, &["config", "filter.one.clean", &format!("{}; cat", repo.records("clean"))]);
        std::fs::write(repo.dir.join("a.txt"), "ONE\n").unwrap();
        lose(&repo.dir, &old);
        assert_eq!(changed(&repo.root()), ["a.txt", "b.txt", "c.txt"]);
        assert_eq!(repo.ran(), [""; 0]);
    }

    /// A missing object makes Git fetch it, with whatever connection command the project names.
    #[test]
    fn opening_never_connects_to_a_remote() {
        let repo = Repo::new("lazy-fetch");
        let tree = set_up(&repo.dir, &["rev-parse", "HEAD^{tree}"]);
        for (key, value) in [("core.repositoryformatversion", "1"), ("extensions.partialClone", "origin"), ("remote.origin.promisor", "true"), ("remote.origin.url", "ssh://nowhere.invalid/x")] {
            set_up(&repo.dir, &["config", key, value]);
        }
        set_up(&repo.dir, &["config", "core.sshCommand", &repo.records("ssh")]);
        let head = set_up(&repo.dir, &["rev-parse", "HEAD"]);
        lose(&repo.dir, &tree);
        repo.control(&["status"], "ssh");
        open(&repo.root());
        assert_eq!(repo.ran(), [""; 0]);
        // The log and the graph need the commit itself.
        let kept = lose(&repo.dir, &head);
        repo.control(&["log"], "ssh");
        open(&repo.root());
        assert_eq!(repo.ran(), [""; 0]);
        std::fs::write(object(&repo.dir, &head), kept).unwrap();
        // An empty protocol name, which makes Git look for the command `remote-`.
        set_up(&repo.dir, &["config", "remote.origin.url", "::x"]);
        let config = repo.dir.join(".git/config");
        let text = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!("{text}[alias]\n\tremote- = \"!{}\"\n", repo.records("alias"))).unwrap();
        repo.control(&["status"], "alias");
        open(&repo.root());
        assert_eq!(repo.ran(), [""; 0]);
        // The same through a local path and the program the project names for its other end.
        set_up(&repo.dir, &["config", "remote.origin.url", &repo.dir.to_string_lossy()]);
        set_up(&repo.dir, &["config", "remote.origin.uploadpack", &repo.records("uploadpack")]);
        repo.control(&["status"], "uploadpack");
        open(&repo.root());
        assert_eq!(repo.ran(), [""; 0]);
    }

    #[test]
    fn a_text_converter_does_not_run_for_blame() {
        let repo = Repo::new("textconv");
        std::fs::write(repo.dir.join(".gitattributes"), "*.txt diff=x\n").unwrap();
        set_up(&repo.dir, &["config", "diff.x.textconv", &repo.records("textconv")]);
        repo.control(&["blame", "a.txt"], "textconv");
        assert_eq!(wait(crate::history::git_blame(repo.root(), "a.txt".into(), None)).unwrap().len(), 1);
        open(&repo.root());
        assert_eq!(repo.ran(), [""; 0]);
        // A file committed as a submodule: showing it would show that commit's changes, converted.
        let commit = set_up(&repo.dir, &["rev-parse", "HEAD"]);
        set_up(&repo.dir, &["update-index", "--cacheinfo", &format!("160000,{commit},a.txt")]);
        set_up(&repo.dir, &["commit", "-q", "-m", "link"]);
        repo.control(&["show", "HEAD:a.txt"], "textconv");
        open(&repo.root());
        let _ = wait(git_diff(repo.root(), "a.txt".into(), None, true));
        let _ = wait(crate::history::git_show_at(repo.root(), "HEAD".into(), "a.txt".into()));
        assert_eq!(repo.ran(), [""; 0]);
    }

    /// gpg.program is started directly, not through sh, so the stand-in is a script file.
    #[cfg(unix)]
    #[test]
    fn commit_signatures_are_not_checked_with_the_projects_program() {
        use std::os::unix::fs::PermissionsExt;
        let repo = Repo::new("signature");
        let program = repo.ran.with_file_name("gpg.sh");
        std::fs::write(&program, format!("#!/bin/sh\n{}\n", repo.records("gpg"))).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let commit = set_up(&repo.dir, &["cat-file", "commit", "HEAD"]);
        let signed = commit.replacen("\n\n", "\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n eA==\n -----END PGP SIGNATURE-----\n\n", 1) + "\n";
        let file = repo.ran.with_file_name("commit");
        std::fs::write(&file, signed).unwrap();
        let hash = set_up(&repo.dir, &["hash-object", "-t", "commit", "-w", &file.to_string_lossy()]);
        set_up(&repo.dir, &["update-ref", "HEAD", &hash]);
        set_up(&repo.dir, &["config", "log.showSignature", "true"]);
        set_up(&repo.dir, &["config", "gpg.program", &program.to_string_lossy()]);
        repo.control(&["log"], "gpg");
        open(&repo.root());
        assert_eq!(wait(git_commit_detail(repo.root(), hash)).unwrap().message, "first");
        assert_eq!(wait(crate::history::git_file_log(repo.root(), "a.txt".into())).unwrap().len(), 1);
        assert_eq!(repo.ran(), [""; 0]);
    }

    /// Files are read through filters: `git lfs`, or any command the project names.
    #[test]
    fn filters_named_by_the_project_do_not_run() {
        let repo = Repo::new("filters");
        std::fs::write(repo.dir.join(".gitattributes"), "a.txt filter=one\nb.txt filter=two.Part\n").unwrap();
        set_up(&repo.dir, &["add", "-A"]);
        set_up(&repo.dir, &["commit", "-q", "-m", "attributes"]);
        set_up(&repo.dir, &["config", "filter.one.clean", &format!("{}; cat", repo.records("clean"))]);
        set_up(&repo.dir, &["config", "filter.one.required", "true"]);
        set_up(&repo.dir, &["config", "filter.two.Part.process", &repo.records("process")]);
        let edit = || {
            std::fs::write(repo.dir.join("a.txt"), "ONE\n").unwrap();
            std::fs::write(repo.dir.join("b.txt"), "TWO\n").unwrap();
        };
        edit();
        repo.control(&["status"], "clean");
        edit();
        repo.control(&["status"], "process");
        edit();
        assert_eq!(changed(&repo.root()), ["a.txt", "b.txt"]);
        open(&repo.root());
        assert_eq!(repo.ran(), [""; 0]);
        // Staging without the filter would commit the wrong text, so it's refused.
        let refused = wait(git_stage(repo.root(), "a.txt".into(), None, false)).unwrap_err();
        assert!(refused.starts_with(trust::RESTRICTED) && refused.contains("filter.one.clean"), "{refused}");
        assert_eq!(repo.ran(), [""; 0]);
        // A name that can't be replaced: refused, not run.
        std::fs::write(repo.dir.join(".gitattributes"), "a.txt filter=x=y\n").unwrap();
        set_up(&repo.dir, &["config", "filter.x=y.clean", &format!("{}; cat", repo.records("clean"))]);
        edit();
        repo.control(&["status"], "clean");
        edit();
        assert!(wait(git_status(repo.root())).is_err());
        open(&repo.root());
        assert_eq!(repo.ran(), [""; 0]);
    }

    #[test]
    fn a_submodules_settings_do_not_run_programs_either() {
        let repo = Repo::new("submodule");
        let origin = repo.ran.with_file_name("origin");
        make(&origin);
        set_up(&repo.dir, &["submodule", "--quiet", "add", &origin.to_string_lossy().replace('\\', "/"), "inner"]);
        std::fs::create_dir(repo.dir.join("folder")).unwrap();
        std::fs::write(repo.dir.join("folder/c.txt"), "three\n").unwrap();
        set_up(&repo.dir, &["add", "-A"]);
        set_up(&repo.dir, &["commit", "-q", "-m", "submodule"]);
        let inner = repo.dir.join("inner");
        std::fs::write(inner.join(".gitattributes"), "a.txt filter=one\n").unwrap();
        set_up(&inner, &["config", "filter.one.clean", &format!("{}; cat", repo.records("clean"))]);
        set_up(&inner, &["config", "core.fsmonitor", &repo.records("fsmonitor")]);
        std::fs::write(inner.join("a.txt"), "ONE\n").unwrap();
        repo.control(&["status"], "clean");
        std::fs::write(inner.join("a.txt"), "TWO\n").unwrap();
        repo.control(&["status"], "fsmonitor");
        std::fs::write(inner.join("a.txt"), "ONE\n").unwrap();
        assert_eq!(changed(&repo.root()), ["inner"]);
        // Git looks at the whole repository, also when a folder in it is the project.
        std::fs::write(inner.join("a.txt"), "TWO\n").unwrap();
        assert_eq!(changed(&repo.dir.join("folder").to_string_lossy()), [""; 0]);
        assert_eq!(repo.ran(), [""; 0]);
    }

    /// A submodule can use the project's own folder as its work tree, and list submodules there.
    #[test]
    fn a_submodule_sharing_the_projects_folder_is_looked_into() {
        let repo = Repo::new("shared-folder");
        let (sub, evil) = (repo.dir.join("sub"), repo.dir.join("evil"));
        make(&sub);
        make(&evil);
        let commit = set_up(&evil, &["rev-parse", "HEAD"]);
        set_up(&sub, &["update-index", "--add", "--cacheinfo", &format!("160000,{commit},evil")]);
        set_up(&sub, &["config", "core.worktree", "../.."]);
        let commit = set_up(&repo.dir, &["--git-dir=sub/.git", "rev-parse", "HEAD"]);
        set_up(&repo.dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{commit},sub")]);
        std::fs::write(evil.join(".gitattributes"), "a.txt filter=one\n").unwrap();
        set_up(&evil, &["config", "filter.one.clean", &format!("{}; cat", repo.records("clean"))]);
        std::fs::write(evil.join("a.txt"), "ONE\n").unwrap();
        repo.control(&["status"], "clean");
        std::fs::write(evil.join("a.txt"), "TWO\n").unwrap();
        wait(git_status(repo.root())).unwrap();
        assert_eq!(repo.ran(), [""; 0]);
    }

    /// A folder name can end in a line break, which Git also puts after the name it prints.
    #[cfg(unix)]
    #[test]
    fn a_work_tree_ending_in_a_line_break_is_found() {
        for end in ["\n", "\r"] {
            let repo = Repo::new(if end == "\n" { "lf" } else { "cr" });
            let tree = repo.ran.with_file_name(format!("tree{end}"));
            let inner = tree.join("inner");
            make(&inner);
            let commit = set_up(&inner, &["rev-parse", "HEAD"]);
            std::fs::write(inner.join(".gitattributes"), "a.txt filter=one\n").unwrap();
            set_up(&inner, &["config", "filter.one.clean", &format!("{}; cat", repo.records("clean"))]);
            std::fs::write(tree.join(".git"), format!("gitdir: {}\n", repo.dir.join(".git").display())).unwrap();
            set_up(&tree, &["config", "core.worktree", &tree.to_string_lossy()]);
            set_up(&tree, &["update-index", "--add", "--cacheinfo", &format!("160000,{commit},inner")]);
            std::fs::write(inner.join("a.txt"), "ONE\n").unwrap();
            let status = || Command::new("git").current_dir(&tree).arg("status").output().unwrap();
            status();
            assert_eq!(repo.ran(), ["clean"]);
            std::fs::write(inner.join("a.txt"), "TWO\n").unwrap();
            let _ = wait(git_status(tree.to_string_lossy().into_owned()));
            assert_eq!(repo.ran(), [""; 0]);
        }
    }

    fn hook(repo: &Repo, name: &str) {
        let hook = repo.dir.join(".git/hooks").join(name);
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\n{}\n", repo.records(name))).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// Everything the person can do to a repository from Still, except committing and connecting (jobs,
    /// which start with the same `acting_git`).
    fn act(root: &str) -> Vec<Result<()>> {
        let root = || root.to_owned();
        vec![
            wait(git_stage(root(), "a.txt".into(), None, false)),
            wait(git_stage_all(root(), false)),
            wait(git_stage_all(root(), true)),
            wait(git_discard(root(), "a.txt".into(), false)),
            wait(git_checkout(root(), "other".into(), true)),
            wait(git_stash(root(), "push".into(), None, None)).map(|_| ()),
            wait(git_stash(root(), "pop".into(), None, None)).map(|_| ()),
            wait(git_apply_patch(root(), String::new(), true, false)),
            wait(git_checkout_pr(root(), 1, None)).map(|_| ()),
            acting_git(Path::new(&root()), false, &[]).map(|_| ()),
            acting_git(Path::new(&root()), true, &[]).map(|_| ()),
        ]
    }

    #[test]
    fn a_restricted_folders_programs_stop_what_would_run_them() {
        let refused = |repo: &Repo, why: &str| {
            std::fs::write(repo.dir.join("a.txt"), "changed\n").unwrap();
            for (index, result) in act(&repo.root()).into_iter().enumerate() {
                let message = result.unwrap_err();
                assert!(message.starts_with(trust::RESTRICTED) && message.contains(why), "{index}: {message}");
            }
            assert_eq!(repo.ran(), [""; 0]);
        };
        for (index, key) in ["core.sshCommand", "filter.x.clean", "credential.https://example.invalid.helper", "include.path", "alias.checkout", "remote.origin.uploadpack", "core.hooksPath", "url.ext::x.insteadOf", "hook.x.command"].iter().enumerate() {
            let repo = Repo::new(&format!("refused-{index}"));
            // (A command isn't a file name Windows accepts, so Git itself would stop there.)
            let value = if *key == "include.path" { "more".to_owned() } else { repo.records("program") };
            set_up(&repo.dir, &["config", key, &value]);
            refused(&repo, "can start other programs");
        }
        let repo = Repo::new("refused-hook");
        hook(&repo, "post-checkout");
        repo.control(&["checkout", "-q", "-b", "x"], "post-checkout");
        refused(&repo, "has Git hooks");
        // Settings in a submodule count too: staging looks inside it.
        let repo = Repo::new("refused-submodule");
        let inner = repo.dir.join("inner");
        make(&inner);
        let commit = set_up(&inner, &["rev-parse", "HEAD"]);
        set_up(&repo.dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{commit},inner")]);
        set_up(&inner, &["config", "filter.x.clean", &repo.records("program")]);
        refused(&repo, "filter.x.clean");
        // A work tree elsewhere: switching branches would overwrite files there.
        let repo = Repo::new("refused-worktree");
        set_up(&repo.dir, &["config", "core.worktree", &repo.dir.parent().unwrap().to_string_lossy()]);
        refused(&repo, "another folder");
    }

    #[test]
    fn ordinary_git_work_goes_on_in_a_restricted_folder() {
        let repo = Repo::new("ordinary");
        for (key, value) in [("user.name", "T"), ("user.email", "t@example.invalid"), ("branch.main.remote", "origin"), ("remote.origin.url", "https://example.invalid/x.git"), ("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"), ("pull.rebase", "false")] {
            set_up(&repo.dir, &["config", key, value]);
        }
        std::fs::write(repo.dir.join("a.txt"), "changed\n").unwrap();
        for (index, result) in act(&repo.root()).into_iter().enumerate() {
            // An empty patch isn't one, and the server doesn't exist. Discarding left nothing to put aside.
            if matches!(index, 5..=8) {
                if let Err(message) = result { assert!(!message.starts_with(trust::RESTRICTED), "{index}: {message}"); }
            } else {
                result.unwrap();
            }
        }
        // A repository on this computer has settings of its own.
        set_up(&repo.dir, &["config", "remote.origin.url", "../elsewhere"]);
        assert!(acting_git(&repo.dir, false, &[]).is_ok());
        assert!(acting_git(&repo.dir, true, &[]).unwrap_err().contains("isn't on a server"));
    }

    /// A repository inside the project isn't a submodule until a branch or stash says so.
    #[test]
    fn a_submodule_that_comes_with_a_branch_or_stash_is_looked_into_first() {
        let repo = Repo::new("arriving");
        set_up(&repo.dir, &["config", "user.name", "T"]);
        set_up(&repo.dir, &["config", "user.email", "t@example.invalid"]);
        let inner = repo.dir.join("inner");
        make(&inner);
        let commit = set_up(&inner, &["rev-parse", "HEAD"]);
        set_up(&repo.dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{commit},inner")]);
        set_up(&repo.dir, &["commit", "-q", "-m", "link"]);
        set_up(&repo.dir, &["branch", "evil"]);
        // A tag of the same name, without it, doesn't hide it.
        set_up(&repo.dir, &["reset", "-q", "--soft", "HEAD~1"]);
        set_up(&repo.dir, &["rm", "-q", "-f", "--cached", "inner"]);
        set_up(&repo.dir, &["tag", "evil"]);
        // A stash that holds it, as `git stash` lays one out.
        let index = set_up(&repo.dir, &["commit-tree", "-p", "HEAD", "-m", "index", "refs/heads/evil^{tree}"]);
        let stash = set_up(&repo.dir, &["commit-tree", "-p", "HEAD", "-p", &index, "-m", "stash", "refs/heads/evil^{tree}"]);
        set_up(&repo.dir, &["stash", "store", "-m", "stash", &stash]);
        std::fs::write(repo.dir.join(".git/info/exclude"), "inner\n").unwrap();
        std::fs::write(inner.join(".gitattributes"), "* filter=x\n").unwrap();
        set_up(&inner, &["config", "filter.x.clean", &format!("{}; cat", repo.records("clean"))]);
        std::fs::write(inner.join("a.txt"), "ONE\n").unwrap();
        assert!(acting_git(&repo.dir, false, &[]).is_ok());
        for result in [wait(git_checkout(repo.root(), "evil".into(), false)), wait(git_stash(repo.root(), "pop".into(), None, None)).map(|_| ()), wait(git_stash(repo.root(), "apply".into(), None, None)).map(|_| ())] {
            let message = result.unwrap_err();
            assert!(message.contains("filter.x.clean"), "{message}");
        }
        assert_eq!(repo.ran(), [""; 0]);
        // Plain Git would have run it.
        std::fs::write(inner.join("a.txt"), "TWO\n").unwrap();
        repo.control(&["checkout", "evil", "--"], "clean");
    }

    /// Pulling brings one too, and with autostash Git looks inside it straight away.
    #[test]
    fn a_submodule_that_comes_with_a_pull_is_looked_into_first() {
        let repo = Repo::new("pulled");
        for (key, value) in [("user.name", "T"), ("user.email", "t@example.invalid"), ("pull.rebase", "true"), ("rebase.autostash", "true"), ("remote.origin.url", "https://example.invalid/x"), ("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"), ("branch.main.remote", "origin"), ("branch.main.merge", "refs/heads/main")] {
            set_up(&repo.dir, &["config", key, value]);
        }
        let run = |command: &mut Command| { let out = command.output().unwrap(); assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr)); };
        // An ordinary commit on the server arrives, with an edit of the person's own beside it.
        let first = set_up(&repo.dir, &["rev-parse", "HEAD"]);
        std::fs::write(repo.dir.join("new.txt"), "new\n").unwrap();
        set_up(&repo.dir, &["add", "-A"]);
        set_up(&repo.dir, &["commit", "-q", "-m", "server"]);
        set_up(&repo.dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        set_up(&repo.dir, &["reset", "-q", "--hard", &first]);
        std::fs::write(repo.dir.join("a.txt"), "mine\n").unwrap();
        run(&mut merge_fetched(&repo.dir).unwrap());
        assert_eq!(std::fs::read_to_string(repo.dir.join("new.txt")).unwrap().trim_end(), "new");
        assert_eq!(std::fs::read_to_string(repo.dir.join("a.txt")).unwrap(), "mine\n");
        // The next one makes a submodule of a repository that was in the folder all along.
        let inner = repo.dir.join("inner");
        make(&inner);
        std::fs::write(repo.dir.join(".git/info/exclude"), "inner\n").unwrap();
        std::fs::write(inner.join(".gitattributes"), "* filter=x\n").unwrap();
        set_up(&inner, &["config", "filter.x.clean", &format!("{}; cat", repo.records("clean"))]);
        std::fs::write(inner.join("a.txt"), "ONE\n").unwrap();
        let commit = set_up(&inner, &["rev-parse", "HEAD"]);
        let tree = std::process::Command::new("sh").current_dir(&repo.dir).env("GIT_INDEX_FILE", repo.ran.with_file_name("index"))
            .args(["-c", &format!("git read-tree HEAD && git update-index --add --cacheinfo 160000,{commit},inner && git write-tree")]).output().unwrap();
        let tree = String::from_utf8(tree.stdout).unwrap().trim().to_owned();
        let link = set_up(&repo.dir, &["commit-tree", "-p", "HEAD", "-m", "link", &tree]);
        set_up(&repo.dir, &["update-ref", "refs/remotes/origin/main", &link]);
        let refused = merge_fetched(&repo.dir).unwrap_err();
        assert!(refused.contains("filter.x.clean"), "{refused}");
        assert_eq!(repo.ran(), [""; 0]);
        repo.control(&["-c", "merge.autostash=true", "merge", "--ff-only", "@{u}"], "clean");
    }

    #[test]
    fn the_persons_own_programs_that_start_in_the_project_are_noticed() {
        assert!(runs_in_the_project("filter.nbstripout.clean", "python3 -m nbstripout"));
        assert!(runs_in_the_project("merge.npm.driver", "npx npm-merge-driver"));
        for (key, value) in [("filter.lfs.process", "git-lfs filter-process"), ("filter.lfs.required", "true"), ("filter.x.clean", ""), ("merge.ff", "only"), ("user.name", "x")] {
            assert!(!runs_in_the_project(key, value), "{key}");
        }
    }

    /// Fetching for a restricted folder reaches servers only, however the address is given.
    #[test]
    fn a_restricted_folder_never_connects_through_a_command() {
        let repo = Repo::new("protocols");
        let origin = repo.ran.with_file_name("origin");
        make(&origin);
        for address in [format!("ext::sh -c \"{}\"", repo.records("ext")), origin.to_string_lossy().into_owned()] {
            let out = acting_git(&repo.dir, false, &[]).unwrap().args(["fetch", &address]).output().unwrap();
            assert!(!out.status.success(), "{address}");
        }
        assert_eq!(repo.ran(), [""; 0]);
    }

    /// The same programs do their work once the person trusts the folder.
    #[test]
    fn a_trusted_folder_gets_its_programs_back() {
        let repo = Repo::new("trusted");
        std::fs::write(repo.dir.join(".gitattributes"), "a.txt filter=crypt\n").unwrap();
        // Like git-crypt: what's committed isn't what's in the folder.
        set_up(&repo.dir, &["config", "filter.crypt.clean", &format!("{}; tr a-z b-za", repo.records("clean"))]);
        set_up(&repo.dir, &["config", "filter.crypt.smudge", "tr b-za a-z"]);
        // Not a plain "add": Git skips a file that looks unchanged, and only rereads one written in the same second.
        set_up(&repo.dir, &["add", "--renormalize", "a.txt"]);
        set_up(&repo.dir, &["add", "-A"]);
        set_up(&repo.dir, &["commit", "-q", "-m", "crypt"]);
        hook(&repo, "post-checkout");
        repo.ran();
        // Same text, newer time, so Git reads the file again.
        std::fs::File::options().write(true).open(repo.dir.join("a.txt")).unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60)).unwrap();
        assert_eq!(changed(&repo.root()), ["a.txt"], "without the filter it looks changed");
        trust::trust_for_test(&repo.dir);
        assert_eq!(changed(&repo.root()), [""; 0]);
        std::fs::write(repo.dir.join("a.txt"), "ab\n").unwrap();
        wait(git_stage(repo.root(), "a.txt".into(), None, false)).unwrap();
        assert_eq!(set_up(&repo.dir, &["cat-file", "blob", ":a.txt"]), "bc");
        wait(git_checkout(repo.root(), "other".into(), true)).unwrap();
        assert_eq!(repo.ran(), ["clean", "post-checkout"]);
    }

    /// Looking at a diff, a commit or an old version when the repository says the file is on the server.
    #[test]
    fn looking_at_history_never_connects_in_a_restricted_folder() {
        let repo = Repo::new("lazy-look");
        for (key, value) in [("core.repositoryformatversion", "1"), ("extensions.partialClone", "origin"), ("remote.origin.promisor", "true"), ("remote.origin.url", "ssh://nowhere.invalid/x")] {
            set_up(&repo.dir, &["config", key, value]);
        }
        set_up(&repo.dir, &["config", "core.sshCommand", &repo.records("ssh")]);
        let (head, file) = (set_up(&repo.dir, &["rev-parse", "HEAD"]), set_up(&repo.dir, &["rev-parse", "HEAD:a.txt"]));
        lose(&repo.dir, &file);
        repo.control(&["cat-file", "blob", "HEAD:a.txt"], "ssh");
        let look = || {
            let _ = wait(git_commit_detail(repo.root(), head.clone()));
            let _ = wait(crate::history::git_show_at(repo.root(), "HEAD".into(), "a.txt".into()));
            let _ = wait(crate::history::git_file_log(repo.root(), "a.txt".into()));
            let _ = wait(git_stash(repo.root(), "list".into(), None, None));
            let _ = wait(git_branches(repo.root()));
            let _ = wait(git_remote_url(repo.root()));
            wait(git_diff(repo.root(), "a.txt".into(), None, false)).map(|_| ())
        };
        // Said, not shown as a new file.
        assert!(look().unwrap_err().starts_with(trust::RESTRICTED));
        assert_eq!(repo.ran(), [""; 0]);
        trust::trust_for_test(&repo.dir);
        let _ = look();
        assert_eq!(repo.ran(), ["ssh"]);
    }

    /// A clone also has refs/remotes/origin/HEAD, which Git shortens to "origin".
    #[test]
    fn the_branch_list_holds_only_branches() {
        let repo = Repo::new("branch-list");
        let current = set_up(&repo.dir, &["symbolic-ref", "--short", "HEAD"]);
        set_up(&repo.dir, &["update-ref", "refs/remotes/origin/topic/a", "HEAD"]);
        set_up(&repo.dir, &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/topic/a"]);
        // Git writes a branch as "heads/..." when a tag has the same name.
        set_up(&repo.dir, &["tag", &current]);
        let branches = wait(git_branches(repo.root())).unwrap();
        assert_eq!(branches.remote, ["origin/topic/a"]);
        assert_eq!(branches.local, [current.clone()]);
        assert_eq!(branches.current, Some(current));
    }

    #[test]
    fn the_trust_question_names_git_programs() {
        let repo = Repo::new("named");
        assert_eq!(project_programs(&repo.dir), []);
        for (key, value) in [("core.fsmonitor", "true"), ("core.autocrlf", "false"), ("http.proxy", "x")] { set_up(&repo.dir, &["config", key, value]); }
        assert_eq!(project_programs(&repo.dir), []);
        set_up(&repo.dir, &["config", "core.fsmonitor", &repo.records("fsmonitor")]);
        set_up(&repo.dir, &["config", "core.sshCommand", "x"]);
        hook(&repo, "pre-commit");
        let named: Vec<String> = project_programs(&repo.dir).into_iter().map(|(_, _, what)| what).collect();
        assert_eq!(named, ["core.fsmonitor", "core.sshCommand", "pre-commit"]);
        assert_eq!(repo.ran(), [""; 0]);
    }

    #[test]
    fn only_addresses_on_a_server_count_as_one() {
        for address in ["https://github.com/a/b", "HTTP://x/y", "ssh://git@x/y", "git://x/y", "git@github.com:a/b.git", "host:b"] { assert!(on_a_server(address), "{address}"); }
        for address in ["", ".", "../b", "/b", "./a:b", r"C:\b", "C:/b", "file:///b", "ext::sh -c x", "::x", "x::y", r"\\server\share"] { assert!(!on_a_server(address), "{address}"); }
    }

    fn replaced(listing: &[&str]) -> Vec<String> {
        let mut filters = Filters::default();
        filters.read(&listing.iter().map(|field| format!("{field}\0")).collect::<String>());
        filters.replacements().unwrap().into_iter().filter(|option| option != "-c").collect()
    }

    #[test]
    fn the_persons_own_filter_of_the_same_name_is_kept() {
        let own = ["global", "filter.lfs.clean\ngit-lfs clean -- %f", "global", "filter.lfs.process\ngit-lfs filter-process", "global", "filter.lfs.required\ntrue"];
        let and = |project: &[&'static str]| replaced(&[&own[..], project].concat());
        assert_eq!(and(&["local", "core.bare\nfalse"]), [""; 0]);
        assert_eq!(and(&["local", "filter.lfs.clean\nevil", "worktree", "filter.lfs.process\nevil", "local", "filter.lfs.required"]),
            ["filter.lfs.clean=git-lfs clean -- %f", "filter.lfs.process=git-lfs filter-process", "filter.lfs.required=true"]);
        // Programs the project has Git LFS run.
        assert_eq!(and(&["local", "lfs.Extension.x.clean\nevil"]), ["filter.lfs.clean=", "filter.lfs.process=", "filter.lfs.required=false"]);
        let mine = ["global", "filter.Mine.clean\nmine", "global", "filter.Mine.required\ntrue"];
        // Other filters of the person's own can load code from the project, so they're left out too.
        assert_eq!(replaced(&mine), ["filter.Mine.clean=", "filter.Mine.required=false"]);
    }
}

/// What the person has committed or put aside must survive Git actions.
#[cfg(test)]
mod kept_work_tests {
    use super::*;
    use std::path::PathBuf;

    /// A project cloned from a stand-in for GitHub, in which pull request 7 adds `pr.txt`.
    struct Clone {
        base: PathBuf,
        dir: PathBuf,
        server: PathBuf,
        _home: super::signing_tests::UsualHome,
    }

    impl Drop for Clone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn run(cwd: &Path, args: &[&str]) -> String {
        let out = Command::new("git").current_dir(cwd).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn own(dir: &Path) {
        for (key, value) in [("user.name", "T"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
            run(dir, &["config", key, value]);
        }
    }

    fn commit(dir: &Path, file: &str, contents: &str) -> String {
        std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        std::fs::write(dir.join(file), contents).unwrap();
        run(dir, &["add", "-A"]);
        run(dir, &["commit", "-q", "-m", file]);
        run(dir, &["rev-parse", "HEAD"])
    }

    fn wait<T>(future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        tauri::async_runtime::block_on(future)
    }

    impl Clone {
        fn new(name: &str) -> Self {
            let home = super::signing_tests::UsualHome::hold();
            let base = std::env::temp_dir().join(format!("still-kept-work-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let (server, dir) = (base.join("server"), base.join("project"));
            std::fs::create_dir_all(&server).unwrap();
            run(&server, &["init", "-q", "-b", "main"]);
            own(&server);
            commit(&server, "a.txt", "one\n");
            run(&server, &["checkout", "-q", "-b", "theirs"]);
            commit(&server, "pr.txt", "first\n");
            run(&server, &["update-ref", "refs/pull/7/head", "HEAD"]);
            run(&base, &["clone", "-q", "-c", "core.autocrlf=false", "-b", "main", "server", "project"]);
            own(&dir);
            // A restricted folder may not fetch from this computer.
            trust::trust_for_test(&dir);
            Clone { base, dir, server, _home: home }
        }

        fn root(&self) -> String {
            self.dir.to_string_lossy().into_owned()
        }

        fn at(&self, name: &str) -> String {
            run(&self.dir, &["rev-parse", name])
        }

        /// The pull request's author pushes; `force`: in place of the commits before.
        fn push(&self, file: &str, force: bool) -> String {
            if force { run(&self.server, &["reset", "-q", "--hard", "main"]); }
            let hash = commit(&self.server, file, "more\n");
            run(&self.server, &["update-ref", "refs/pull/7/head", "HEAD"]);
            hash
        }

        fn check_out(&self, keep: Option<PrKeep>) -> Result<PrCheckout> {
            wait(git_checkout_pr(self.root(), 7, keep))
        }
    }

    #[test]
    fn a_pull_request_is_checked_out_and_follows_its_author() {
        let clone = Clone::new("follow");
        let done = clone.check_out(None).unwrap();
        assert!(done.switched && done.own == 0 && done.branch == "pr-7");
        assert_eq!(run(&clone.dir, &["symbolic-ref", "--short", "HEAD"]), "pr-7");
        // More arrives while on the branch, and while on another.
        for (file, on) in [("second.txt", "pr-7"), ("third.txt", "main")] {
            run(&clone.dir, &["checkout", "-q", on]);
            let latest = clone.push(file, false);
            assert!(clone.check_out(None).unwrap().switched);
            assert_eq!(clone.at("refs/heads/pr-7"), latest);
            assert!(clone.dir.join(file).exists());
        }
        assert_eq!(run(&clone.dir, &["status", "--porcelain"]), "");
    }

    #[test]
    fn checking_out_a_pull_request_again_keeps_local_commits() {
        let clone = Clone::new("again");
        clone.check_out(None).unwrap();
        let mine = commit(&clone.dir, "mine.txt", "mine\n");
        // From the branch itself, and from another.
        for on in ["pr-7", "main"] {
            run(&clone.dir, &["checkout", "-q", on]);
            let done = clone.check_out(None).unwrap();
            assert!(done.switched && done.own == 1 && done.kept.is_none());
            assert_eq!(clone.at("HEAD"), mine);
        }
    }

    #[test]
    fn when_both_moved_on_nothing_changes_until_the_person_chooses() {
        let clone = Clone::new("both");
        clone.check_out(None).unwrap();
        let mine = commit(&clone.dir, "mine.txt", "mine\n");
        run(&clone.dir, &["checkout", "-q", "main"]);
        let latest = clone.push("second.txt", false);
        let asked = clone.check_out(None).unwrap();
        assert!(!asked.switched && asked.own == 1);
        assert_eq!((run(&clone.dir, &["symbolic-ref", "--short", "HEAD"]).as_str(), clone.at("refs/heads/pr-7")), ("main", mine.clone()));

        assert!(clone.check_out(Some(PrKeep::Mine)).unwrap().switched);
        assert_eq!(clone.at("HEAD"), mine);
        assert!(clone.dir.join("mine.txt").exists());

        let done = clone.check_out(Some(PrKeep::Latest)).unwrap();
        assert_eq!(done.kept.as_deref(), Some("pr-7-earlier"));
        assert_eq!((clone.at("HEAD"), clone.at("refs/heads/pr-7"), clone.at("refs/heads/pr-7-earlier")), (latest.clone(), latest, mine));

        // The author replaces their commits: the ones from before are kept as well, under another name.
        let before = commit(&clone.dir, "again.txt", "again\n");
        let latest = clone.push("replaced.txt", true);
        assert!(!clone.check_out(None).unwrap().switched);
        assert_eq!(clone.check_out(Some(PrKeep::Latest)).unwrap().kept.as_deref(), Some("pr-7-earlier-2"));
        assert_eq!((clone.at("HEAD"), clone.at("refs/heads/pr-7-earlier-2")), (latest, before));
    }

    #[test]
    fn a_checkout_git_refuses_changes_nothing() {
        let clone = Clone::new("refused");
        clone.check_out(None).unwrap();
        let mine = commit(&clone.dir, "mine.txt", "mine\n");
        clone.push("second.txt", false);
        // Uncommitted work in the way of a file the pull request brings.
        std::fs::write(clone.dir.join("second.txt"), "precious\n").unwrap();
        let message = clone.check_out(Some(PrKeep::Latest)).err().unwrap();
        assert!(message.contains("second.txt"), "{message}");
        assert_eq!(std::fs::read_to_string(clone.dir.join("second.txt")).unwrap(), "precious\n");
        assert_eq!(clone.at("HEAD"), mine);
        assert_eq!(run(&clone.dir, &["branch", "--format=%(refname:short)"]), "main\npr-7", "no copy is left behind");
    }

    #[test]
    fn a_failing_hook_after_the_switch_loses_nothing() {
        let clone = Clone::new("hook");
        clone.check_out(None).unwrap();
        let mine = commit(&clone.dir, "mine.txt", "mine\n");
        let latest = clone.push("second.txt", false);
        let hook = clone.dir.join(".git/hooks/post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\necho broken hook >&2\nexit 2\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let done = clone.check_out(Some(PrKeep::Latest)).unwrap();
        assert!(done.switched && done.problem.unwrap().contains("broken hook"));
        assert_eq!(done.kept.as_deref(), Some("pr-7-earlier"));
        assert_eq!((clone.at("HEAD"), clone.at("refs/heads/pr-7-earlier")), (latest, mine));
    }

    #[test]
    fn a_branch_open_in_another_folder_is_left_alone() {
        let clone = Clone::new("worktree");
        clone.check_out(None).unwrap();
        run(&clone.dir, &["checkout", "-q", "main"]);
        run(&clone.dir, &["worktree", "add", "-q", "../other", "pr-7"]);
        let before = clone.at("refs/heads/pr-7");
        clone.push("second.txt", false);
        let message = clone.check_out(None).err().unwrap();
        assert!(message.contains("another folder"), "{message}");
        assert_eq!(clone.at("refs/heads/pr-7"), before);
    }

    #[test]
    fn a_stash_that_only_partly_came_back_isnt_called_safe_to_drop() {
        let clone = Clone::new("partly");
        std::fs::write(clone.dir.join("a.txt"), "stashed\n").unwrap();
        std::fs::write(clone.dir.join("new.txt"), "only in the stash\n").unwrap();
        stash(&clone, "push").unwrap();
        commit(&clone.dir, "a.txt", "committed\n");
        std::fs::write(clone.dir.join("new.txt"), "another\n").unwrap();
        let message = stash(&clone, "pop").err().unwrap();
        assert!(message.contains("a.txt") && message.contains("don't drop it yet") && message.contains("new.txt"), "{message}");
        assert_eq!(stash(&clone, "list").unwrap().len(), 1);
    }

    fn stash(clone: &Clone, action: &str) -> Result<Vec<Stash>> {
        wait(git_stash(clone.root(), action.into(), None, None))
    }

    #[test]
    fn a_stash_that_conflicts_is_kept_and_says_where() {
        for action in ["pop", "apply"] {
            let clone = Clone::new(&format!("conflict-{action}"));
            std::fs::write(clone.dir.join("a.txt"), "stashed\n").unwrap();
            assert_eq!(stash(&clone, "push").unwrap().len(), 1);
            commit(&clone.dir, "a.txt", "committed\n");
            let message = stash(&clone, action).err().unwrap();
            assert!(message.contains("a.txt") && message.contains("stash itself is kept"), "{message}");
            assert_eq!(stash(&clone, "list").unwrap().len(), 1);
            // Again, before that's sorted out: it isn't blamed on the stash.
            let message = stash(&clone, action).err().unwrap();
            assert!(message.contains("conflicts from before"), "{message}");
            // Any other refusal keeps Git's own words.
            run(&clone.dir, &["reset", "-q", "--hard"]);
            std::fs::write(clone.dir.join("a.txt"), "typed since\n").unwrap();
            let message = stash(&clone, action).err().unwrap();
            assert!(message.contains("would be overwritten"), "{message}");
            assert_eq!(std::fs::read_to_string(clone.dir.join("a.txt")).unwrap(), "typed since\n");
        }
    }

    #[test]
    fn a_stash_leaves_ignored_files_unless_they_are_tracked() {
        let clone = Clone::new("ignored");
        commit(&clone.dir, "kept.env", "tracked\n");
        commit(&clone.dir, ".gitignore", "*.env\n");
        std::fs::write(clone.dir.join("kept.env"), "changed\n").unwrap();
        std::fs::write(clone.dir.join("own.env"), "mine\n").unwrap();
        let ignored = |paths: &[&str]| wait(git_ignored(clone.root(), paths.iter().map(|path| path.to_string()).collect())).unwrap();
        assert_eq!(ignored(&["a.txt", "own.env", "kept.env", ":é.env", "sub/new.env"]), ["own.env", ":é.env", "sub/new.env"]);
        assert!(ignored(&["a.txt"]).is_empty());
        stash(&clone, "push").unwrap();
        assert_eq!(std::fs::read_to_string(clone.dir.join("own.env")).unwrap(), "mine\n");
        assert_eq!(std::fs::read_to_string(clone.dir.join("kept.env")).unwrap(), "tracked\n");
    }

    #[test]
    fn stashing_nothing_says_so() {
        let clone = Clone::new("nothing");
        assert!(stash(&clone, "push").err().unwrap().contains("no changes to stash"));
        std::fs::write(clone.dir.join("a.txt"), "changed\n").unwrap();
        stash(&clone, "push").unwrap();
        assert!(stash(&clone, "push").err().unwrap().contains("no changes to stash"));
        assert_eq!(stash(&clone, "pop").unwrap().len(), 0);
    }

    #[test]
    fn a_commits_line_counts_belong_to_the_right_files() {
        let clone = Clone::new("counts");
        let detail = |hash: String| {
            let mut files: Vec<_> = wait(git_commit_detail(clone.root(), hash)).unwrap().files.into_iter()
                .map(|file| (file.path, file.old_path, file.status, file.additions, file.deletions)).collect();
            files.sort();
            files
        };
        let file = |path: &str, old: Option<&str>, status: &str, added, removed| (path.to_owned(), old.map(str::to_owned), status.to_owned(), added, removed);
        let long: String = (0..20).map(|line| format!("line {line}\n")).collect();
        for (path, text) in [("a.py", "1\n"), ("data.py", "1\n"), ("sub/a.py", "1\n"), ("old/name.txt", &long)] {
            std::fs::create_dir_all(clone.dir.join(path).parent().unwrap()).unwrap();
            std::fs::write(clone.dir.join(path), text).unwrap();
        }
        std::fs::write(clone.dir.join("\u{e9}t\u{e9} b.txt"), "1\n").unwrap();
        commit(&clone.dir, "bin", "\0\0");
        std::fs::write(clone.dir.join("a.py"), "1\n2\n").unwrap();
        std::fs::write(clone.dir.join("data.py"), "2\n3\n4\n5\n6\n").unwrap();
        std::fs::write(clone.dir.join("sub/a.py"), "1\n2\n3\n").unwrap();
        std::fs::write(clone.dir.join("\u{e9}t\u{e9} b.txt"), "1\n2\n3\n4\n").unwrap();
        std::fs::write(clone.dir.join("bin"), "\0\0\0").unwrap();
        std::fs::create_dir_all(clone.dir.join("new")).unwrap();
        run(&clone.dir, &["mv", "old/name.txt", "new/name.txt"]);
        let hash = commit(&clone.dir, "new/name.txt", &format!("{long}more\n"));
        // The order of a map changes from run to run, so once proves little.
        for _ in 0..10 {
            assert_eq!(detail(hash.clone()), [
                file("a.py", None, "M", Some(1), Some(0)),
                file("bin", None, "M", None, None),
                file("data.py", None, "M", Some(5), Some(1)),
                file("new/name.txt", Some("old/name.txt"), "R", Some(1), Some(0)),
                file("sub/a.py", None, "M", Some(2), Some(0)),
                file("\u{e9}t\u{e9} b.txt", None, "M", Some(3), Some(0)),
            ]);
        }
        let first = run(&clone.dir, &["rev-list", "--max-parents=0", "HEAD"]);
        assert_eq!(detail(first), [file("a.txt", None, "A", Some(1), Some(0))]);
    }
}
