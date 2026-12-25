use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use regex::{Regex, RegexBuilder};

pub type Result<T> = std::result::Result<T, String>;

const SKIP: &[&str] = &[
    ".git",
    ".venv",
    "node_modules",
    "target",
    "__pycache__",
    "bin",
    ".gradle",
];
pub(crate) const FILE_LIMIT: u64 = 4 * 1024 * 1024;
static SAVE_ID: AtomicU64 = AtomicU64::new(0);

/// Why a save was refused. The interface looks for these words (Ide.tsx, `changedOutside`).
pub(crate) const DISK_CHANGED: &str = "The file changed on disk since you opened it, so it wasn't saved.";
pub(crate) const DISK_DELETED: &str = "The file was deleted on disk, so it wasn't saved.";

pub fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub fn root(path: &str) -> Result<PathBuf> {
    let path = Path::new(path).canonicalize().map_err(err)?;
    if path.is_dir() {
        Ok(path)
    } else {
        Err("Select a workspace folder.".into())
    }
}

pub fn relative(path: &str) -> Result<&Path> {
    let path = Path::new(path);
    if !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        Ok(path)
    } else {
        Err("Expected a path inside the workspace.".into())
    }
}

pub fn resolve(root: &Path, path: &str) -> Result<PathBuf> {
    let full = root.join(relative(path)?).canonicalize().map_err(err)?;
    if full.starts_with(root) {
        Ok(full)
    } else {
        Err("The path points outside the workspace.".into())
    }
}

#[derive(Serialize)]
pub struct WorkspaceInfo {
    pub root: String,
    pub name: String,
}

#[derive(Serialize)]
pub struct Entry {
    name: String,
    pub(crate) path: String,
    pub(crate) directory: bool,
}

fn list(base: &Path, folder: &Path) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(folder).map_err(err)? {
        let Ok(item) = item else { continue };
        let Ok(kind) = item.file_type() else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        if name == ".still-initialized"
            || (!kind.is_file() && !kind.is_dir())
            || (kind.is_dir() && SKIP.contains(&name.as_str()))
        {
            continue;
        }
        let path = item.path();
        let path = path
            .strip_prefix(base)
            .map_err(err)?
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        entries.push(Entry {
            name,
            path,
            directory: kind.is_dir(),
        });
    }
    entries.sort_by_cached_key(|entry| (!entry.directory, entry.name.to_lowercase()));
    Ok(entries)
}

#[tauri::command]
pub fn workspace_info(path: String) -> Result<WorkspaceInfo> {
    let path = root(&path)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    Ok(WorkspaceInfo {
        name: name.unwrap_or_else(|| path.display().to_string()),
        root: crate::projects::canonical(&path),
    })
}

#[tauri::command]
pub fn list_directory(root_path: String, path: String) -> Result<Vec<Entry>> {
    let base = root(&root_path)?;
    let folder = if path.is_empty() {
        base.clone()
    } else {
        resolve(&base, &path)?
    };
    list(&base, &folder)
}

/// Where a walk through the project stopped, so it can go on from there later.
#[derive(Serialize, Deserialize, Default)]
pub struct Rest {
    /// The file to go on with; its folder is only partly done.
    file: Option<String>,
    /// Folders still to do, the next one last.
    folders: Vec<String>,
}

/// Goes through the project's files, folder by folder, without following links.
struct Walk {
    base: PathBuf,
    pending: Vec<PathBuf>,
    entries: std::vec::IntoIter<Entry>,
}

impl Walk {
    fn new(base: &Path, from: &Path) -> Self {
        Walk { base: base.to_path_buf(), pending: vec![from.to_path_buf()], entries: Vec::new().into_iter() }
    }

    /// Goes on where an earlier walk stopped. Folders that are gone by now are passed over.
    fn resume(base: &Path, rest: Rest) -> Result<Self> {
        let place = |folder: &str| -> Option<PathBuf> {
            if folder.is_empty() { return Some(base.to_path_buf()) }
            resolve(base, folder).ok().map(|_| base.join(folder))
        };
        let mut entries = Vec::new();
        if let Some(file) = &rest.file {
            relative(file)?;
            let (folder, name) = file.rsplit_once('/').unwrap_or(("", file));
            if let Some(folder) = place(folder) {
                entries = list(base, &folder).unwrap_or_default();
                // Its folders are already waiting.
                entries.retain(|entry| !entry.directory);
                let name = name.to_lowercase();
                let at = entries.iter().position(|entry| entry.path == *file)
                    .or_else(|| entries.iter().position(|entry| entry.name.to_lowercase() > name))
                    .unwrap_or(entries.len());
                entries.drain(..at);
            }
        }
        Ok(Walk { base: base.to_path_buf(), pending: rest.folders.iter().filter_map(|folder| place(folder)).collect(), entries: entries.into_iter() })
    }

    /// What is left to do, or None at the end of the project.
    fn rest(mut self) -> Option<Rest> {
        let file = self.next()?.path;
        let folders = self.pending.iter().filter_map(|folder| folder.strip_prefix(&self.base).ok())
            .map(|folder| folder.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")).collect();
        Some(Rest { file: Some(file), folders })
    }
}

impl Iterator for Walk {
    type Item = Entry;

    fn next(&mut self) -> Option<Entry> {
        loop {
            for entry in self.entries.by_ref() {
                if !entry.directory { return Some(entry) }
                self.pending.push(self.base.join(&entry.path));
            }
            let folder = self.pending.pop()?;
            self.entries = list(&self.base, &folder).unwrap_or_default().into_iter();
        }
    }
}

/// The project's first files. The interface takes a full list as a sign that there may be more (see find_files).
pub(crate) const LISTED: usize = 4000;

#[tauri::command]
pub async fn list_files(root_path: String) -> Result<Vec<Entry>> {
    tauri::async_runtime::spawn_blocking(move || {
        let base = root(&root_path)?;
        Ok(Walk::new(&base, &base).take(LISTED).collect())
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
pub struct Found {
    files: Vec<String>,
    rest: Option<Rest>,
}

/// The project's files, `limit` at a time: pass back `rest` for the next ones.
#[tauri::command]
pub async fn find_files(root_path: String, rest: Option<Rest>, limit: usize) -> Result<Found> {
    tauri::async_runtime::spawn_blocking(move || find_in(&root(&root_path)?, rest, limit)).await.map_err(err)?
}

fn find_in(base: &Path, rest: Option<Rest>, limit: usize) -> Result<Found> {
    let mut walk = match rest { Some(rest) => Walk::resume(base, rest)?, None => Walk::new(base, base) };
    let files = walk.by_ref().take(limit).map(|entry| entry.path).collect();
    Ok(Found { files, rest: walk.rest() })
}

#[tauri::command]
pub fn read_file(root_path: String, path: String) -> Result<String> {
    let path = resolve(&root(&root_path)?, &path)?;
    let metadata = path.metadata().map_err(err)?;
    if !metadata.is_file() || metadata.len() > FILE_LIMIT {
        return Err("The editor opens text files up to 4 MB.".into());
    }
    let contents = fs::read_to_string(path).map_err(err)?;
    if contents.contains('\0') {
        return Err("This file contains binary data.".into());
    }
    Ok(contents)
}

/// A quick look at a file on disk, to notice outside changes without reading it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stamp {
    /// "file", "missing" (certainly not there), or "unknown" (couldn't tell, or not a regular file).
    pub(crate) state: &'static str,
    /// When it was last changed, in milliseconds since 1970.
    pub(crate) modified: Option<u64>,
    pub(crate) size: u64,
}

impl Stamp {
    pub(crate) fn no_file(state: &'static str) -> Self {
        Stamp { state, modified: None, size: 0 }
    }
}

fn stamp(base: &Path, path: &str) -> Stamp {
    use std::io::ErrorKind;
    let Ok(path) = relative(path) else { return Stamp::no_file("unknown") };
    let full = base.join(path);
    // The link itself, not where it leads: a link to nowhere is still there.
    match fs::symlink_metadata(&full) {
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Stamp::no_file("missing"),
        Err(_) => return Stamp::no_file("unknown"),
        Ok(_) => {}
    }
    match full.metadata() {
        Ok(meta) if meta.is_file() => Stamp {
            state: "file",
            modified: meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|time| time.as_millis() as u64),
            size: meta.len(),
        },
        _ => Stamp::no_file("unknown"),
    }
}

/// Looks at several files at once. Fails as a whole when the project folder itself can't be reached
/// (an unplugged drive), so its files don't count as deleted.
#[tauri::command]
pub async fn file_stamps(root_path: String, paths: Vec<String>) -> Result<Vec<Stamp>> {
    tauri::async_runtime::spawn_blocking(move || {
        let base = root(&root_path)?;
        Ok(paths.iter().map(|path| stamp(&base, path)).collect())
    })
    .await
    .map_err(err)?
}

/// Saves an open file, but only if the disk still holds `previous`. The check and the write happen
/// under the project-write lock, so a racing save or assistant write can't slip in between them.
#[tauri::command]
pub fn save_file(
    root_path: String,
    path: String,
    contents: String,
    previous: String,
) -> Result<()> {
    crate::write_lock::with_project_writes(|held| save_locked(held, &root_path, &path, contents, &previous))
}

pub(crate) fn save_locked(_held: &crate::write_lock::Held, root_path: &str, path: &str, contents: String, previous: &str) -> Result<()> {
    let base = root(root_path)?;
    if stamp(&base, path).state == "missing" {
        return Err(DISK_DELETED.into());
    }
    let full = resolve(&base, path)?;
    // The file was text when it was opened, so if it isn't now, it changed.
    let on_disk = fs::read_to_string(&full).map_err(|error| match error.kind() {
        std::io::ErrorKind::InvalidData => DISK_CHANGED.to_string(),
        _ => err(error),
    })?;
    if on_disk.replace("\r\n", "\n").replace('\r', "\n") != previous {
        return Err(DISK_CHANGED.into());
    }
    let metadata = full.metadata().map_err(err)?;
    let contents = if on_disk.contains("\r\n") {
        contents.replace('\n', "\r\n")
    } else {
        contents
    };
    let mut temporary = full.clone();
    temporary.set_file_name(format!(
        ".still-save-{}-{}",
        std::process::id(),
        SAVE_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(err)?;
    let written = file
        .write_all(contents.as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    let saved = written
        .and_then(|_| fs::set_permissions(&temporary, metadata.permissions()))
        .and_then(|_| fs::rename(&temporary, full));
    if saved.is_err() {
        let _ = fs::remove_file(temporary);
    }
    saved.map_err(err)
}

#[tauri::command]
pub fn create_file(root_path: String, path: String) -> Result<()> {
    let base = root(&root_path)?;
    let path = relative(&path)?;
    let parent = path.parent().ok_or("Enter a file name.")?;
    // Folders in the path that don't exist yet are created, as in other editors. The deepest
    // folder that does exist is checked first, so a link can't lead the new ones outside.
    let mut existing = base.join(parent);
    let mut missing = Vec::new();
    while !existing.exists() {
        missing.push(existing.file_name().ok_or("Enter a file name.")?.to_owned());
        if !existing.pop() { break }
    }
    let mut parent = existing.canonicalize().map_err(err)?;
    if !parent.starts_with(&base) {
        return Err("The folder points outside the workspace.".into());
    }
    for folder in missing.into_iter().rev() {
        parent.push(folder);
        std::fs::create_dir(&parent).map_err(err)?;
    }
    let name = path.file_name().ok_or("Enter a file name.")?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(parent.join(name))
        .map_err(err)?;
    Ok(())
}

fn inside(base: &Path, path: &str) -> Result<PathBuf> {
    let path = relative(path)?;
    let parent = path.parent().unwrap_or(Path::new(""));
    let parent = base.join(parent).canonicalize().map_err(err)?;
    if !parent.starts_with(base) {
        return Err("The folder points outside the workspace.".into());
    }
    Ok(parent.join(path.file_name().ok_or("Enter a name.")?))
}

#[tauri::command]
pub fn create_folder(root_path: String, path: String) -> Result<()> {
    let base = root(&root_path)?;
    let target = inside(&base, &path)?;
    if target.exists() {
        return Err("Something with this name already exists.".into());
    }
    fs::create_dir_all(target).map_err(err)
}

/// Renames or moves a file or folder; its local history goes with it.
#[tauri::command]
pub async fn rename_path(app: tauri::AppHandle, root_path: String, from: String, to: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::history::renaming(&app, &root_path, &from, &to, || rename_item(&root_path, &from, &to))
    }).await.map_err(err)?
}

pub(crate) fn rename_item(root_path: &str, from: &str, to: &str) -> Result<()> {
    let base = root(root_path)?;
    let source = resolve(&base, from)?;
    if source == base {
        return Err("The workspace folder itself cannot be renamed here.".into());
    }
    let target = inside(&base, to)?;
    if target.exists() {
        return Err("Something with this name already exists.".into());
    }
    fs::rename(source, target).map_err(err)
}

/// Copies a file or folder to a new place in the project. Nothing is ever overwritten, and a copy that
/// fails partway is taken away again.
#[tauri::command]
pub async fn copy_path(root_path: String, from: String, to: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || copy_in(&root(&root_path)?, &from, &to)).await.map_err(err)?
}

fn copy_in(base: &Path, from: &str, to: &str) -> Result<()> {
    let source = inside(base, from)?;
    let target = inside(base, to)?;
    let kind = fs::symlink_metadata(&source).map_err(err)?.file_type();
    if fs::symlink_metadata(&target).is_ok() {
        return Err("Something with this name already exists.".into());
    }
    if kind.is_dir() && target.starts_with(&source) {
        return Err("A folder can’t be copied into itself.".into());
    }
    if kind.is_dir() {
        fs::create_dir(&target).map_err(err)?;
        copy_contents(&source, &target).inspect_err(|_| { let _ = fs::remove_dir_all(&target); })
    } else {
        copy_entry(&source, &target, kind)
    }
}

fn copy_contents(source: &Path, target: &Path) -> Result<()> {
    for item in fs::read_dir(source).map_err(err)? {
        let item = item.map_err(err)?;
        let kind = item.file_type().map_err(err)?;
        let to = target.join(item.file_name());
        if kind.is_dir() {
            fs::create_dir(&to).map_err(err)?;
            copy_contents(&item.path(), &to)?;
        } else {
            copy_entry(&item.path(), &to, kind)?;
        }
    }
    // Last, so a folder that can't be written to still gets its contents.
    fs::set_permissions(target, fs::metadata(source).map_err(err)?.permissions()).map_err(err)
}

/// One file, or a link (copied as a link, never followed).
fn copy_entry(source: &Path, target: &Path, kind: fs::FileType) -> Result<()> {
    if kind.is_file() {
        // Claims the name first: fs::copy alone would overwrite a file made in the meantime.
        OpenOptions::new().write(true).create_new(true).open(target).map_err(err)?;
        return fs::copy(source, target).map(|_| ()).map_err(err).inspect_err(|_| { let _ = fs::remove_file(target); });
    }
    #[cfg(unix)]
    if kind.is_symlink() {
        return std::os::unix::fs::symlink(fs::read_link(source).map_err(err)?, target).map_err(err);
    }
    Err(format!("“{}” is a link or a special file, which Still can’t copy.", source.file_name().unwrap_or_default().to_string_lossy()))
}

#[cfg(test)]
mod copy_tests {
    use super::{copy_in, search_from};
    use std::{fs, path::PathBuf};

    fn project(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
        let base = std::env::temp_dir().join(format!("still-copy-{name}-{}-{nanos:x}", std::process::id()));
        fs::create_dir_all(base.join("src/deep")).unwrap();
        fs::write(base.join("src/app.py"), "x = 1\n").unwrap();
        fs::write(base.join("src/deep/more.py"), "x = 2\n").unwrap();
        fs::write(base.join("top.py"), "x = 3\n").unwrap();
        base.canonicalize().unwrap()
    }

    #[test]
    fn copies_files_and_folders_without_overwriting() {
        let base = project("plain");
        copy_in(&base, "src/app.py", "src/app copy.py").unwrap();
        assert_eq!(fs::read_to_string(base.join("src/app copy.py")).unwrap(), "x = 1\n");
        copy_in(&base, "src", "other").unwrap();
        assert_eq!(fs::read_to_string(base.join("other/deep/more.py")).unwrap(), "x = 2\n");
        assert!(copy_in(&base, "src/app.py", "top.py").is_err());
        assert!(copy_in(&base, "src", "other").is_err());
        assert_eq!(fs::read_to_string(base.join("top.py")).unwrap(), "x = 3\n");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn refuses_a_folder_into_itself_and_anything_outside() {
        let base = project("refuse");
        assert!(copy_in(&base, "src", "src/deep/src").is_err());
        assert!(!base.join("src/deep/src").exists());
        assert!(copy_in(&base, "src/app.py", "../app.py").is_err());
        assert!(copy_in(&base, "../anything", "app.py").is_err());
        assert!(copy_in(&base, "", "copy").is_err());
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_are_copied_as_links_and_never_lead_outside() {
        let base = project("links");
        let outside = project("links-outside");
        std::os::unix::fs::symlink(&outside, base.join("src/out")).unwrap();
        copy_in(&base, "src", "other").unwrap();
        assert!(fs::symlink_metadata(base.join("other/out")).unwrap().file_type().is_symlink());
        assert!(copy_in(&base, "top.py", "src/out/top2.py").is_err());
        assert!(!outside.join("top2.py").exists());
        assert!(search_from(&base, "src/out").is_err());
        fs::remove_dir_all(base).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_that_fails_leaves_nothing_behind() {
        let base = project("partial");
        assert!(std::process::Command::new("mkfifo").arg(base.join("src/deep/pipe")).status().unwrap().success());
        assert!(copy_in(&base, "src", "other").unwrap_err().contains("pipe"));
        assert!(!base.join("other").exists());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_search_can_stay_in_one_folder() {
        let base = project("search");
        let paths = |folder: &str| {
            let from = search_from(&base, folder).unwrap();
            let mut found: Vec<String> = super::search_in(&base, &from, "x = ", false, false, false, &mut |_, full| fs::read_to_string(full).ok()).unwrap().matches.into_iter().map(|item| item.path).collect();
            found.sort();
            found
        };
        assert_eq!(paths(""), ["src/app.py", "src/deep/more.py", "top.py"]);
        assert_eq!(paths("src"), ["src/app.py", "src/deep/more.py"]);
        assert_eq!(paths("src/deep"), ["src/deep/more.py"]);
        assert!(search_from(&base, "../").is_err());
        fs::remove_dir_all(base).unwrap();
    }
}

/// Deleting moves the item to the system trash, so it can be restored. Its local history notes when.
#[tauri::command]
pub async fn delete_path(app: tauri::AppHandle, root_path: String, path: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || crate::history::deleting(&app, &root_path, &path, || {
        let base = root(&root_path)?;
        let target = resolve(&base, &path)?;
        if target == base {
            return Err("The workspace folder itself cannot be deleted here.".into());
        }
        trash::delete(target).map_err(err)
    }))
    .await
    .map_err(err)?
}

#[derive(Serialize)]
pub struct Match {
    pub(crate) path: String,
    pub(crate) line: usize,
    column: usize,
    pub(crate) preview: String,
    /// How many characters of the line come before the preview.
    skipped: usize,
}

#[derive(Serialize, Default)]
pub struct SearchResult {
    pub(crate) matches: Vec<Match>,
    files: usize,
    /// Something was left out: the search stopped early, or found too much.
    pub(crate) truncated: bool,
    /// How many files it went through.
    scanned: usize,
    /// Where to go on, if it stopped before the end of the project.
    rest: Option<Rest>,
    /// Text files left out because of their size.
    large: Vec<String>,
}

/// A search goes through this many files, then asks before going on.
const SEARCHED: usize = 20_000;
const MAX_MATCHES: usize = 2000;
/// Larger files are only searched when asked to.
const LARGE: u64 = 1024 * 1024;

/// `rest`: go on where an earlier search stopped. `only`: search just these files, whatever their size.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn search_workspace(
    root_path: String,
    query: String,
    regex: bool,
    case_sensitive: bool,
    whole_word: bool,
    folder: Option<String>,
    rest: Option<Rest>,
    only: Option<Vec<String>>,
) -> Result<SearchResult> {
    tauri::async_runtime::spawn_blocking(move || {
        let base = root(&root_path)?;
        if query.is_empty() {
            return Ok(SearchResult::default());
        }
        let matcher = matcher(&query, regex, case_sensitive, whole_word)?;
        if let Some(only) = only {
            return Ok(search_large(&base, &only, &matcher));
        }
        let walk = match rest {
            Some(rest) => Walk::resume(&base, rest)?,
            None => Walk::new(&base, &search_from(&base, folder.as_deref().unwrap_or(""))?),
        };
        Ok(search_project(&base, walk, &matcher, SEARCHED))
    })
    .await
    .map_err(err)?
}

/// Your Search panel's search: files over 1 MB are left out, and named in the result.
fn search_project(base: &Path, walk: Walk, matcher: &Regex, limit: usize) -> SearchResult {
    let mut large = Vec::new();
    let result = search_walk(base, walk, matcher, limit, &mut |path, full| {
        if full.metadata().ok()?.len() > LARGE {
            if looks_like_text(full) { large.push(path.to_string()) }
            return None;
        }
        fs::read_to_string(full).ok()
    });
    SearchResult { large, ..result }
}

/// Pictures, archives and the like are never searched, so there is no need to mention them.
fn looks_like_text(path: &Path) -> bool {
    let mut start = Vec::new();
    fs::File::open(path).and_then(|file| file.take(8192).read_to_end(&mut start)).is_ok() && !start.contains(&0)
}

/// Where a search starts: the whole project, or one folder in it.
fn search_from(base: &Path, folder: &str) -> Result<PathBuf> {
    if folder.is_empty() { Ok(base.to_path_buf()) } else { resolve(base, folder) }
}

fn matcher(query: &str, regex: bool, case_sensitive: bool, whole_word: bool) -> Result<Regex> {
    let mut pattern = if regex { query.to_string() } else { regex::escape(query) };
    if whole_word {
        pattern = format!(r"\b(?:{pattern})\b");
    }
    RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .size_limit(1 << 20)
        .build()
        .map_err(|_| "This regular expression is not valid.".to_string())
}

/// The search loop shared by your Search panel and the assistant's search. `from` is the project's
/// folder, or one inside it. `read` gets each file's
/// project-relative path and full path, and returns its text, or None to skip it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn search_in(
    base: &Path,
    from: &Path,
    query: &str,
    regex: bool,
    case_sensitive: bool,
    whole_word: bool,
    read: &mut dyn FnMut(&str, &Path) -> Option<String>,
) -> Result<SearchResult> {
    if query.is_empty() {
        return Ok(SearchResult::default());
    }
    Ok(search_walk(base, Walk::new(base, from), &matcher(query, regex, case_sensitive, whole_word)?, SEARCHED, read))
}

fn search_walk(base: &Path, mut walk: Walk, matcher: &Regex, limit: usize, read: &mut dyn FnMut(&str, &Path) -> Option<String>) -> SearchResult {
    let mut result = SearchResult::default();
    for entry in walk.by_ref().take(limit) {
        result.scanned += 1;
        let Some(text) = read(&entry.path, &base.join(&entry.path)) else { continue };
        if text.contains('\0') {
            continue;
        }
        let before = result.matches.len();
        for (index, line) in text.lines().enumerate() {
            let Some(found) = match_in(matcher, &entry.path, index + 1, line) else { continue };
            result.matches.push(found);
            if result.matches.len() >= MAX_MATCHES {
                return SearchResult { files: result.files + 1, truncated: true, ..result };
            }
        }
        if result.matches.len() > before {
            result.files += 1;
        }
    }
    let rest = walk.rest();
    SearchResult { truncated: rest.is_some(), rest, ..result }
}

fn match_in(matcher: &Regex, path: &str, number: usize, line: &str) -> Option<Match> {
    let hit = matcher.find(line)?;
    let start = line[..hit.start()].chars().count();
    // Far along a long line, the preview starts shortly before the match.
    let skipped = if start > 200 { start - 40 } else { 0 };
    let preview = line.trim_end().chars().skip(skipped).take(240).collect();
    Some(Match { path: path.to_string(), line: number, column: start + 1, preview, skipped })
}

/// Searches large files piece by piece, so they never have to fit in memory. A line longer than a
/// piece is searched in parts.
fn search_large(base: &Path, paths: &[String], matcher: &Regex) -> SearchResult {
    const PIECE: u64 = 16 * 1024 * 1024;
    let mut result = SearchResult::default();
    for path in paths {
        let Ok(file) = resolve(base, path).and_then(|full| fs::File::open(full).map_err(err)) else { continue };
        result.scanned += 1;
        let mut reader = BufReader::with_capacity(1 << 16, file);
        let (mut number, mut matched, mut piece) = (1, 0, Vec::new());
        loop {
            piece.clear();
            if !matches!(reader.by_ref().take(PIECE).read_until(b'\n', &mut piece), Ok(size) if size > 0) { break }
            let ended = piece.ends_with(b"\n");
            if let Some(found) = match_in(matcher, path, number, String::from_utf8_lossy(&piece).trim_end_matches(['\n', '\r'])) {
                // One result a line, also for a line in parts.
                if result.matches.last().is_none_or(|last| last.path != *path || last.line != number) {
                    result.matches.push(found);
                    matched += 1;
                }
            }
            if result.matches.len() >= MAX_MATCHES {
                return SearchResult { files: result.files + 1, truncated: true, ..result };
            }
            if ended { number += 1 }
        }
        if matched > 0 {
            result.files += 1;
        }
    }
    result
}

#[cfg(test)]
mod walk_tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str, files: &[&str]) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
            let path = std::env::temp_dir().join(format!("still-walk-{name}-{}-{nanos:x}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            let folder = Folder(path.canonicalize().unwrap());
            for file in files { folder.write(file, "word\n") }
            folder
        }
        fn write(&self, path: &str, text: &str) {
            fs::create_dir_all(self.0.join(path).parent().unwrap()).unwrap();
            fs::write(self.0.join(path), text).unwrap();
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    const FILES: &[&str] = &["a/1.txt", "a/2.txt", "a/b/3.txt", "a/b/4.txt", "c/5.txt", "c/d/6.txt", "7.txt", "8.txt", "9.txt"];

    fn sorted(mut paths: Vec<String>) -> Vec<String> { paths.sort(); paths }

    #[test]
    fn every_file_is_found_once_however_often_the_walk_stops() {
        let folder = Folder::new("pages", FILES);
        fs::create_dir_all(folder.0.join("empty/deeper")).unwrap();
        for limit in 1..=FILES.len() + 1 {
            let (mut found, mut rest) = (Vec::new(), None);
            loop {
                let page = find_in(&folder.0, rest, limit).unwrap();
                assert!(page.files.len() <= limit && !page.files.is_empty());
                found.extend(page.files);
                rest = page.rest;
                if rest.is_none() { break }
                assert!(found.len() < FILES.len(), "says it's done when it is");
            }
            assert_eq!(sorted(found), sorted(FILES.iter().map(|path| path.to_string()).collect()), "limit {limit}");
        }
    }

    #[test]
    fn a_walk_goes_on_after_files_and_folders_are_deleted() {
        let folder = Folder::new("deleted", FILES);
        let first = find_in(&folder.0, None, 1).unwrap();
        assert_eq!(first.files, ["7.txt"]);
        fs::remove_file(folder.0.join("8.txt")).unwrap();
        fs::remove_dir_all(folder.0.join("a")).unwrap();
        assert_eq!(sorted(find_in(&folder.0, first.rest, 100).unwrap().files), ["9.txt", "c/5.txt", "c/d/6.txt"]);
    }

    #[test]
    fn a_walk_never_goes_on_outside_the_project() {
        let folder = Folder::new("outside", &["project/a.txt", "secret/b.txt"]);
        let base = folder.0.join("project");
        let rest = |file: Option<&str>, folders: &[&str]| Some(Rest { file: file.map(str::to_string), folders: folders.iter().map(|path| path.to_string()).collect() });
        assert!(find_in(&base, rest(Some("../secret/b.txt"), &[]), 10).is_err());
        assert!(find_in(&base, rest(None, &["../secret", "/"]), 10).unwrap().files.is_empty());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(folder.0.join("secret"), base.join("link")).unwrap();
            assert!(find_in(&base, rest(Some("link/b.txt"), &["link"]), 10).unwrap().files.is_empty());
            let matcher = matcher("word", false, false, false).unwrap();
            assert!(search_large(&base, &["link/b.txt".into(), "../secret/b.txt".into()], &matcher).matches.is_empty());
        }
    }

    #[test]
    fn a_search_that_stops_says_so_and_goes_on() {
        let folder = Folder::new("search", FILES);
        let matcher = matcher("word", false, false, false).unwrap();
        let first = search_project(&folder.0, Walk::new(&folder.0, &folder.0), &matcher, 4);
        assert_eq!((first.matches.len(), first.files, first.scanned, first.truncated), (4, 4, 4, true));
        let second = search_project(&folder.0, Walk::resume(&folder.0, first.rest.unwrap()).unwrap(), &matcher, 5);
        assert_eq!((second.matches.len(), second.scanned, second.truncated), (5, 5, false));
        assert!(second.rest.is_none());
        let paths = first.matches.iter().chain(&second.matches).map(|item| item.path.clone()).collect();
        assert_eq!(sorted(paths), sorted(FILES.iter().map(|path| path.to_string()).collect()));
    }

    #[test]
    fn large_text_files_are_named_and_searched_when_asked() {
        let folder = Folder::new("large", &["small.txt"]);
        let filler = "filler line\n".repeat(100_000);
        folder.write("log.txt", &format!("{filler}the word\r\n{filler}another word"));
        folder.write("picture.bin", &format!("\0{filler}word"));
        folder.write("one-line.js", &format!("{}word{}", "é".repeat(700_000), "x".repeat(1000)));
        let matcher = matcher("word", false, false, false).unwrap();
        let first = search_project(&folder.0, Walk::new(&folder.0, &folder.0), &matcher, 100);
        assert_eq!(first.matches.len(), 1);
        assert_eq!(first.large, ["log.txt", "one-line.js"], "only text files");
        assert!(!first.truncated && first.scanned == 4);
        let more = search_large(&folder.0, &first.large, &matcher);
        assert_eq!(more.matches.iter().map(|item| (item.path.as_str(), item.line, item.column)).collect::<Vec<_>>(), [("log.txt", 100_001, 5), ("log.txt", 200_002, 9), ("one-line.js", 1, 700_001)]);
        assert_eq!(more.matches[0].preview, "the word");
        assert_eq!(more.files, 2);
        let long = &more.matches[2];
        assert_eq!(long.preview.chars().skip(long.column - 1 - long.skipped).take(4).collect::<String>(), "word", "the preview shows the match");
    }

    #[test]
    fn too_many_results_are_cut_and_said() {
        let folder = Folder::new("many", &[]);
        folder.write("a.txt", &"word\n".repeat(MAX_MATCHES + 5));
        let matcher = matcher("word", false, false, false).unwrap();
        for result in [search_project(&folder.0, Walk::new(&folder.0, &folder.0), &matcher, 100), search_large(&folder.0, &["a.txt".into()], &matcher)] {
            assert_eq!((result.matches.len(), result.files, result.truncated), (MAX_MATCHES, 1, true));
        }
    }
}

#[cfg(test)]
mod save_tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
            let path = std::env::temp_dir().join(format!("still-save-{name}-{}-{nanos:x}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Folder(path)
        }
        fn root(&self) -> String { self.0.display().to_string() }
        fn save(&self, path: &str, contents: &str, previous: &str) -> Result<()> { save_file(self.root(), path.into(), contents.into(), previous.into()) }
    }
    impl Drop for Folder {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn a_save_never_replaces_an_outside_change() {
        let folder = Folder::new("changed");
        let file = folder.0.join("a.txt");
        fs::write(&file, "one\r\n").unwrap();
        folder.save("a.txt", "two\n", "one\n").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "two\r\n", "line endings are kept");
        fs::write(&file, "outside\n").unwrap();
        assert_eq!(folder.save("a.txt", "mine\n", "two\n").unwrap_err(), DISK_CHANGED);
        assert_eq!(fs::read_to_string(&file).unwrap(), "outside\n");
        fs::write(&file, b"\xff\xfe").unwrap();
        assert_eq!(folder.save("a.txt", "mine\n", "two\n").unwrap_err(), DISK_CHANGED, "no longer text");
        assert_eq!(fs::read(&file).unwrap(), b"\xff\xfe");
    }

    #[test]
    fn a_save_says_the_file_was_deleted_and_does_not_bring_it_back() {
        let folder = Folder::new("deleted");
        assert_eq!(folder.save("a.txt", "mine\n", "one\n").unwrap_err(), DISK_DELETED);
        assert_eq!(folder.save("gone/a.txt", "mine\n", "one\n").unwrap_err(), DISK_DELETED);
        assert!(!folder.0.join("a.txt").exists());
    }

    #[test]
    fn stamps_tell_files_missing_files_and_the_rest_apart() {
        let folder = Folder::new("stamps");
        fs::create_dir(folder.0.join("sub")).unwrap();
        fs::write(folder.0.join("a.txt"), "four").unwrap();
        let states = |paths: &[&str]| -> Vec<Stamp> { paths.iter().map(|path| stamp(&folder.0, path)).collect() };
        let found = states(&["a.txt", "b.txt", "gone/b.txt", "a.txt/b", "sub", "../a.txt"]);
        assert_eq!(found.iter().map(|item| item.state).collect::<Vec<_>>(), ["file", "missing", "missing", "missing", "unknown", "unknown"]);
        assert_eq!(found[0].size, 4);
        assert!(found[0].modified.is_some());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("nowhere", folder.0.join("link")).unwrap();
            assert_eq!(stamp(&folder.0, "link").state, "unknown");
        }
    }

    #[test]
    fn an_unreachable_project_folder_is_an_error_not_missing_files() {
        let folder = Folder::new("unplugged");
        let root = folder.0.join("drive").display().to_string();
        assert!(tauri::async_runtime::block_on(file_stamps(root, vec!["a.txt".into()])).is_err());
    }
}

/// Windows junctions are folder links any user can make. Listing (and so search, which walks the same
/// listing) must skip them like symlinks, or it could wander into folders outside the project.
#[cfg(all(test, windows))]
mod junction_tests {
    use super::list;

    #[test]
    fn listing_skips_junctions() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
        let base = std::env::temp_dir().join(format!("still-junction-{}-{nanos:x}", std::process::id()));
        let project = base.join("project");
        let outside = base.join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "outside\n").unwrap();
        std::fs::write(project.join("app.py"), "x = 1\n").unwrap();
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(project.join("linked")).arg(&outside).output().unwrap();
        let project = project.canonicalize().unwrap();
        let names: Vec<String> = list(&project, &project).map(|entries| entries.into_iter().map(|entry| entry.name).collect()).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&base);
        assert!(made.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&made.stderr));
        assert!(names.contains(&"app.py".to_string()), "the ordinary file should be listed: {names:?}");
        assert!(!names.contains(&"linked".to_string()), "the junction must not be listed: {names:?}");
    }
}
