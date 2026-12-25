use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, Mutex},
    time::Duration,
};
use crate::encoding;
use regex::{Regex, RegexBuilder};

pub type Result<T> = std::result::Result<T, String>;

const SKIP: &[&str] = &[".git", ".venv", "node_modules", "__pycache__", ".gradle"];
pub(crate) const FILE_LIMIT: u64 = 4 * 1024 * 1024;
static SAVE_ID: AtomicU64 = AtomicU64::new(0);

/// Why a save was refused. The interface looks for these words (Ide.tsx, `changedOutside`).
pub(crate) const DISK_CHANGED: &str = "The file changed on disk since you opened it, so it wasn't saved.";
pub(crate) const DISK_DELETED: &str = "The file was deleted on disk, so it wasn't saved.";
pub(crate) const READ_ONLY: &str = "This file is read-only, so it wasn't saved. Allow changes to it in your file manager, or use Save as to keep your changes in another file.";
const TOO_LARGE: &str = "The editor opens text files up to 4 MB.";
const TAKEN: &str = "Something with this name already exists.";

/// An error for the person. What the operating system says ("File exists (os error 17)", in the
/// system's language) becomes a sentence that says what to do; anything else stays as it is.
pub fn err(error: impl std::fmt::Display) -> String {
    let text = error.to_string();
    let Some(code) = text.strip_suffix(')').and_then(|text| text.rsplit_once("(os error ")).and_then(|(_, code)| code.parse().ok()) else { return text };
    let system = std::io::Error::from_raw_os_error(code);
    match (text.strip_suffix(&system.to_string()), explain(&system)) {
        (Some(before), Some(meaning)) => format!("{before}{meaning}"),
        _ => text,
    }
}

fn explain(error: &std::io::Error) -> Option<&'static str> {
    use std::io::ErrorKind::*;
    // Windows: another program has the file, or part of it, open for itself.
    if cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)) {
        return Some("Another program is using this file or folder. Close it there, then try again.");
    }
    Some(match error.kind() {
        NotFound => "It wasn't found. It may have been moved, renamed or deleted.",
        PermissionDenied => "Access was denied. Check who may use this file or folder, and that no other program has it open.",
        AlreadyExists => TAKEN,
        StorageFull | QuotaExceeded => "There's no space left on this disk. Free some space, then try again.",
        ReadOnlyFilesystem => "This disk is read-only, so nothing can be changed on it.",
        NotADirectory => "Part of this path is a file, not a folder.",
        IsADirectory => "This is a folder, not a file.",
        DirectoryNotEmpty => "This folder isn't empty.",
        InvalidFilename => "This name can't be used here. It may be too long, or have characters that aren't allowed.",
        FileTooLarge => "The file is too large for this disk.",
        ResourceBusy | ExecutableFileBusy => "Another program is using this file or folder. Close it there, then try again.",
        _ => return None,
    })
}

/// The folders opened since Still started, as the disk spells them.
static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// A folder on this computer, opened as a project or not.
pub fn folder(path: &str) -> Result<PathBuf> {
    let path = Path::new(path).canonicalize().map_err(err)?;
    if path.is_dir() {
        Ok(path)
    } else {
        Err("Select a workspace folder.".into())
    }
}

/// The open project's folder. A folder that wasn't opened is refused, so what the page sends can't
/// reach the rest of the disk by naming another one.
pub fn root(path: &str) -> Result<PathBuf> {
    let path = folder(path)?;
    // Tests call commands on folders of their own.
    if cfg!(test) || is_open(&OPENED.lock().map_err(err)?, &path) { Ok(path) } else { Err("This folder isn't open in Still.".into()) }
}

fn is_open(opened: &[PathBuf], path: &Path) -> bool {
    opened.iter().any(|open| path.starts_with(open))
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
    /// A link (on Windows also a junction), which may lead anywhere.
    #[serde(skip)]
    link: bool,
}

/// What a build or a tool made, and can make again: left out of the tree, Quick open and search.
/// `bin` and `target` are also ordinary names (Rust's `src/bin`), so those are looked into.
fn generated(folder: &Path, name: &str) -> bool {
    let beside = |names: &[&str]| names.iter().any(|name| folder.with_file_name(name).exists());
    match name {
        "target" => folder.join("CACHEDIR.TAG").exists() || beside(&["Cargo.toml", "pom.xml", "build.sbt"]),
        "bin" => beside(&[".classpath"]) || is_dotnet(folder.parent()) || holds_classes(folder),
        _ => SKIP.contains(&name),
    }
}

fn is_dotnet(folder: Option<&Path>) -> bool {
    folder.and_then(|folder| fs::read_dir(folder).ok()).is_some_and(|items| items.flatten()
        .any(|item| Path::new(&item.file_name()).extension().is_some_and(|kind| kind == "csproj" || kind == "fsproj" || kind == "vbproj")))
}

/// Whether Java was compiled into this folder, as running a Java file in Still does. Looks at the first items only.
fn holds_classes(folder: &Path) -> bool {
    let (mut folders, mut left) = (vec![folder.to_path_buf()], 200);
    while let Some(folder) = folders.pop() {
        for item in fs::read_dir(folder).into_iter().flatten().flatten() {
            if left == 0 { return false }
            left -= 1;
            let path = item.path();
            if path.extension().is_some_and(|kind| kind == "class") { return true }
            if item.file_type().is_ok_and(|kind| kind.is_dir()) { folders.push(path) }
        }
    }
    false
}

/// What's in `folder`, which the project calls `shown` (through a link, that isn't where it is).
fn list(folder: &Path, shown: &str) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(folder).map_err(err)? {
        let Ok(item) = item else { continue };
        let Ok(kind) = item.file_type() else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        let link = kind.is_symlink();
        // What the link leads to; one that leads nowhere is shown as a file.
        let target = if link { fs::metadata(item.path()).ok().map(|meta| meta.file_type()) } else { Some(kind) };
        let directory = target.is_some_and(|kind| kind.is_dir());
        if name == ".still-initialized"
            || target.is_some_and(|kind| !kind.is_file() && !kind.is_dir())
            || (directory && generated(&item.path(), &name))
        {
            continue;
        }
        if kind.is_file() && unfinished_save(&name) {
            clear_unfinished(item.path());
            continue;
        }
        let path = if shown.is_empty() { name.clone() } else { format!("{shown}/{name}") };
        entries.push(Entry { name, path, directory, link });
    }
    entries.sort_by_cached_key(|entry| (!entry.directory, entry.name.to_lowercase()));
    Ok(entries)
}

#[tauri::command]
pub fn workspace_info(path: String) -> Result<WorkspaceInfo> {
    let path = folder(&path)?;
    let mut opened = OPENED.lock().map_err(err)?;
    if !opened.contains(&path) { opened.push(path.clone()) }
    drop(opened);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    Ok(WorkspaceInfo {
        name: name.unwrap_or_else(|| path.display().to_string()),
        root: crate::projects::canonical(&path),
    })
}

/// The name a save gives the new text until it takes the file's place.
fn unfinished_name() -> String {
    format!(".still-save-{}-{}", std::process::id(), SAVE_ID.fetch_add(1, Ordering::Relaxed))
}

fn unfinished_save(name: &str) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    name.strip_prefix(".still-save-").and_then(|rest| rest.split_once('-')).is_some_and(|(process, count)| number(process) && number(count))
}

/// Removes what a save left behind when Still was ended in the middle of it; the file itself still has its
/// old text. A save takes far less than a minute, so a newer one may still be going on in another window.
fn clear_unfinished(path: PathBuf) {
    let old = |path: &Path| fs::symlink_metadata(path).and_then(|meta| meta.modified()).is_ok_and(|time| time.elapsed().is_ok_and(|age| age > UNFINISHED));
    if old(&path) { let _ = fs::remove_file(path); }
}
const UNFINISHED: Duration = Duration::from_secs(60);

#[tauri::command(async)]
pub fn list_directory(root_path: String, path: String) -> Result<Vec<Entry>> {
    let base = root(&root_path)?;
    let folder = if path.is_empty() {
        base.clone()
    } else {
        resolve(&base, &path)?
    };
    list(&folder, &path)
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
pub(crate) struct Walk {
    base: PathBuf,
    pending: Vec<PathBuf>,
    entries: std::vec::IntoIter<Entry>,
}

impl Walk {
    pub(crate) fn new(base: &Path, from: &Path) -> Self {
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
                entries = list(&folder, &shown(base, &folder)).unwrap_or_default();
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
        let folders = self.pending.iter().map(|folder| shown(&self.base, folder)).collect();
        Some(Rest { file: Some(file), folders })
    }
}

/// A folder's path in the project.
fn shown(base: &Path, folder: &Path) -> String {
    folder.strip_prefix(base).unwrap_or(folder).to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")
}

impl Iterator for Walk {
    type Item = Entry;

    fn next(&mut self) -> Option<Entry> {
        loop {
            for entry in self.entries.by_ref() {
                // A linked file is somewhere else too, or outside the project; a linked folder could go in circles.
                if entry.link { continue }
                if !entry.directory { return Some(entry) }
                self.pending.push(self.base.join(&entry.path));
            }
            let folder = self.pending.pop()?;
            self.entries = list(&folder, &shown(&self.base, &folder)).unwrap_or_default().into_iter();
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

#[tauri::command(async)]
pub fn read_file(root_path: String, path: String) -> Result<String> {
    let path = resolve(&root(&root_path)?, &path)?;
    let metadata = path.metadata().map_err(err)?;
    if !metadata.is_file() || metadata.len() > FILE_LIMIT {
        return Err(TOO_LARGE.into());
    }
    Ok(encoding::decode(fs::read(path).map_err(err)?)?.0)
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
#[tauri::command(async)]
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
    let (on_disk, encoding) = encoding::decode(fs::read(&full).map_err(err)?).map_err(|_| DISK_CHANGED.to_string())?;
    if on_disk.replace("\r\n", "\n").replace('\r', "\n") != previous {
        return Err(DISK_CHANGED.into());
    }
    let metadata = full.metadata().map_err(err)?;
    if read_only(&full, &metadata) {
        return Err(READ_ONLY.into());
    }
    let contents = if on_disk.contains("\r\n") {
        contents.replace('\n', "\r\n")
    } else {
        contents
    };
    let contents = encoding::encode(contents, encoding)?;
    let temporary = full.with_file_name(unfinished_name());
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(err)?;
    let written = file
        .write_all(&contents)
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

/// A save puts a new file in the old one's place, which only needs the folder to allow it. So whether the
/// file itself may be changed is checked first.
pub(crate) fn read_only(path: &Path, metadata: &fs::Metadata) -> bool {
    use std::io::ErrorKind;
    metadata.permissions().readonly()
        || OpenOptions::new().write(true).open(path).is_err_and(|error| matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem))
}

#[tauri::command(async)]
pub fn create_file(root_path: String, path: String) -> Result<()> {
    let place = Place::new(&root(&root_path)?, &path)?;
    place.with_folders(|full| OpenOptions::new().write(true).create_new(true).open(full).map(|_| ()))
}

/// Where a new file or folder goes. Folders in its path that don't exist yet are made, as in other
/// editors. The deepest one that does exist is checked first, so a link can't lead the new ones outside.
struct Place {
    existing: PathBuf,
    missing: Vec<std::ffi::OsString>,
    name: std::ffi::OsString,
}

impl Place {
    fn new(base: &Path, path: &str) -> Result<Self> {
        let path = relative(path)?;
        let name = path.file_name().ok_or("Enter a name.")?.to_owned();
        let mut existing = base.join(path.parent().unwrap_or(Path::new("")));
        let mut missing = Vec::new();
        while !existing.exists() {
            missing.push(existing.file_name().ok_or("Enter a name.")?.to_owned());
            if !existing.pop() { break }
        }
        missing.reverse();
        let existing = existing.canonicalize().map_err(err)?;
        if !existing.starts_with(base) {
            return Err("The folder points outside the workspace.".into());
        }
        if !existing.is_dir() {
            return Err(format!("“{}” is a file, not a folder.", existing.file_name().unwrap_or_default().to_string_lossy()));
        }
        Ok(Place { existing, missing, name })
    }

    fn full(&self) -> PathBuf {
        self.missing.iter().fold(self.existing.clone(), |path, folder| path.join(folder)).join(&self.name)
    }

    /// Makes the missing folders, then does `make` there. If anything fails, the new folders go again.
    fn with_folders(&self, make: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<()> {
        let mut made = Vec::new();
        let mut folder = self.existing.clone();
        let done = self.missing.iter().try_for_each(|name| {
            folder.push(name);
            fs::create_dir(&folder)?;
            made.push(folder.clone());
            Ok(())
        }).and_then(|_| make(&folder.join(&self.name)));
        if done.is_err() {
            for folder in made.iter().rev() { let _ = fs::remove_dir(folder); }
        }
        done.map_err(err)
    }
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

#[tauri::command(async)]
pub fn create_folder(root_path: String, path: String) -> Result<()> {
    let place = Place::new(&root(&root_path)?, &path)?;
    place.with_folders(|full| fs::create_dir(full))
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
    // The item itself: of a link, not what it leads to.
    let source = inside(&base, from)?;
    fs::symlink_metadata(&source).map_err(err)?;
    let place = Place::new(&base, to)?;
    let target = place.full();
    if target != source && target.starts_with(&source) {
        return Err("A folder can’t move inside itself.".into());
    }
    if fs::symlink_metadata(&target).is_ok() && !only_case_differs(&source, &target) {
        return Err(TAKEN.into());
    }
    place.with_folders(|target| fs::rename(&source, target))
}

/// Whether `target` is `source` under a name that differs only in upper and lower case, on a disk where
/// both name the same item (Windows and macOS), rather than another item beside it.
fn only_case_differs(source: &Path, target: &Path) -> bool {
    let lower = |path: &Path| path.file_name().map(|name| name.to_string_lossy().to_lowercase());
    source.parent() == target.parent() && lower(source) == lower(target)
        && target.parent().and_then(|folder| fs::read_dir(folder).ok()).is_some_and(|items| !items.flatten().any(|item| Some(item.file_name().as_os_str()) == target.file_name()))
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
        return Err(TAKEN.into());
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
        // The item itself: of a link, not what it leads to.
        let target = inside(&base, &path)?;
        fs::symlink_metadata(&target).map_err(err)?;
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
        encoding::read(full)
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

/// Windows junctions are folder links any user can make. The tree shows them like symlinks, but nothing
/// goes through one to a folder outside the project.
#[cfg(all(test, windows))]
mod junction_tests {
    use super::{list, resolve, Walk};

    #[test]
    fn junctions_are_listed_but_never_followed_outside() {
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
        let names: Vec<String> = list(&project, "").map(|entries| entries.into_iter().map(|entry| entry.name).collect()).unwrap_or_default();
        let walked: Vec<String> = Walk::new(&project, &project).map(|entry| entry.path).collect();
        let followed = resolve(&project, "linked");
        let _ = std::fs::remove_dir_all(&base);
        assert!(made.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&made.stderr));
        assert_eq!(names, ["linked", "app.py"]);
        assert_eq!(walked, ["app.py"]);
        assert!(followed.is_err());
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
            let path = std::env::temp_dir().join(format!("still-files-{name}-{}-{nanos:x}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Folder(path.canonicalize().unwrap())
        }
        fn root(&self) -> String { self.0.display().to_string() }
        fn write(&self, path: &str, text: impl AsRef<[u8]>) {
            fs::create_dir_all(self.0.join(path).parent().unwrap()).unwrap();
            fs::write(self.0.join(path), text).unwrap();
        }
        fn names(&self, path: &str) -> Vec<String> { list_directory(self.root(), path.into()).unwrap().into_iter().map(|entry| entry.path).collect() }
        fn walked(&self) -> Vec<String> { let mut paths: Vec<_> = Walk::new(&self.0, &self.0).map(|entry| entry.path).collect(); paths.sort(); paths }
    }
    impl Drop for Folder {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn system_errors_become_sentences() {
        let missing = fs::read("no/such/file/at all").unwrap_err();
        assert!(!err(&missing).contains("os error"), "{}", err(&missing));
        assert!(err(&missing).starts_with("It wasn't found"));
        assert_eq!(err(format!("app.py: {missing}")), format!("app.py: {}", err(&missing)));
        assert_eq!(err("the program said (os error 2)"), "the program said (os error 2)", "not the system's own words");
        assert_eq!(err("something else"), "something else");
    }

    #[test]
    fn only_opened_folders_count_as_projects() {
        let opened = [PathBuf::from("/work/app")];
        assert!(is_open(&opened, Path::new("/work/app")) && is_open(&opened, Path::new("/work/app/part")));
        assert!(!is_open(&opened, Path::new("/work")) && !is_open(&opened, Path::new("/work/app2")) && !is_open(&[], Path::new("/work/app")));
        let folder = Folder::new("opened");
        workspace_info(folder.root()).unwrap();
        assert!(OPENED.lock().unwrap().contains(&folder.0));
    }

    #[test]
    fn source_folders_called_bin_or_target_are_shown_and_builds_are_not() {
        let folder = Folder::new("builds");
        for path in ["Cargo.toml", "src/bin/tool.rs", "src/target/mod.rs", "target/debug/app", "java/bin/com/x/Main.class", "java/src/Main.java",
            "net/app.csproj", "net/bin/app.dll", "node/bin/cli.js", "cached/target/CACHEDIR.TAG", "node_modules/x/index.js"] { folder.write(path, "x\n") }
        assert_eq!(folder.walked(), ["Cargo.toml", "java/src/Main.java", "net/app.csproj", "node/bin/cli.js", "src/bin/tool.rs", "src/target/mod.rs"]);
        assert_eq!(folder.names("src"), ["src/bin", "src/target"]);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_shown_and_renamed_as_links() {
        use std::os::unix::fs::symlink;
        let (folder, outside) = (Folder::new("links"), Folder::new("links-outside"));
        folder.write("real/a.txt", "a\n");
        outside.write("secret.txt", "s\n");
        symlink("real", folder.0.join("inner")).unwrap();
        symlink("real/a.txt", folder.0.join("b.txt")).unwrap();
        symlink("nowhere", folder.0.join("broken")).unwrap();
        symlink(&outside.0, folder.0.join("out")).unwrap();
        symlink("..", folder.0.join("real/up")).unwrap();
        assert_eq!(folder.names(""), ["inner", "out", "real", "b.txt", "broken"]);
        assert_eq!(folder.names("inner"), ["inner/up", "inner/a.txt"], "named by the link");
        assert!(list_directory(folder.root(), "out".into()).is_err());
        assert_eq!(folder.walked(), ["real/a.txt"], "each file once, nothing outside, no circles");
        rename_item(&folder.root(), "b.txt", "c.txt").unwrap();
        rename_item(&folder.root(), "broken", "still-broken").unwrap();
        assert_eq!(fs::read_link(folder.0.join("c.txt")).unwrap(), Path::new("real/a.txt"));
        assert!(folder.0.join("real/a.txt").exists());
        folder.write("d.txt", "d\n");
        assert_eq!(rename_item(&folder.root(), "d.txt", "still-broken").unwrap_err(), TAKEN, "a broken link is there too");
    }

    #[test]
    fn a_rename_can_change_only_the_case() {
        let folder = Folder::new("case");
        folder.write("readme.md", "x\n");
        folder.write("docs/a.txt", "x\n");
        rename_item(&folder.root(), "readme.md", "README.md").unwrap();
        rename_item(&folder.root(), "docs", "Docs").unwrap();
        assert_eq!(folder.names(""), ["Docs", "README.md"]);
        folder.write("other.txt", "y\n");
        assert_eq!(rename_item(&folder.root(), "other.txt", "README.md").unwrap_err(), TAKEN);
        // Where the disk tells them apart, both can be there, and neither is replaced.
        folder.write("OTHER.txt", "z\n");
        if folder.names("").len() == 4 {
            assert_eq!(rename_item(&folder.root(), "other.txt", "OTHER.txt").unwrap_err(), TAKEN);
            assert_eq!(fs::read_to_string(folder.0.join("OTHER.txt")).unwrap(), "z\n");
        }
    }

    #[test]
    fn missing_folders_are_made_and_taken_back_if_it_fails() {
        let folder = Folder::new("nested");
        create_folder(folder.root(), "a/b/c".into()).unwrap();
        assert!(folder.0.join("a/b/c").is_dir());
        assert_eq!(create_folder(folder.root(), "a/b".into()).unwrap_err(), TAKEN);
        folder.write("x.txt", "x\n");
        rename_item(&folder.root(), "x.txt", "new/deep/y.txt").unwrap();
        assert!(folder.0.join("new/deep/y.txt").is_file());
        assert!(create_file(folder.root(), "new/deep/y.txt/z.txt".into()).unwrap_err().contains("“y.txt” is a file"));
        assert!(rename_item(&folder.root(), "a", "a/new/a").is_err());
        assert!(!folder.0.join("a/new").exists());
        let place = Place::new(&folder.0, "p/q/r.txt").unwrap();
        assert!(place.with_folders(|_| Err(std::io::ErrorKind::Other.into())).is_err());
        assert!(!folder.0.join("p").exists());
        assert!(create_folder(folder.root(), "../out/x".into()).is_err());
    }

    #[test]
    fn a_windows_1252_file_opens_and_keeps_its_encoding() {
        let folder = Folder::new("encoding");
        folder.write("old.txt", b"caf\xe9 \x80\r\n");
        assert_eq!(read_file(folder.root(), "old.txt".into()).unwrap(), "café €\r\n");
        let save = |text: &str, previous: &str| save_file(folder.root(), "old.txt".into(), text.into(), previous.into());
        save("cafés €\n", "café €\n").unwrap();
        assert_eq!(fs::read(folder.0.join("old.txt")).unwrap(), b"caf\xe9s \x80\r\n");
        assert!(save("→\n", "cafés €\n").unwrap_err().contains("Windows-1252"));
        assert_eq!(fs::read(folder.0.join("old.txt")).unwrap(), b"caf\xe9s \x80\r\n");
        let found = search_project(&folder.0, Walk::new(&folder.0, &folder.0), &matcher("cafés", false, true, false).unwrap(), 10);
        assert_eq!(found.matches.len(), 1);
    }

    #[test]
    fn a_read_only_file_is_not_saved() {
        let folder = Folder::new("read-only");
        folder.write("a.txt", "one\n");
        let file = folder.0.join("a.txt");
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        let before = permissions.clone();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions).unwrap();
        assert_eq!(save_file(folder.root(), "a.txt".into(), "two\n".into(), "one\n".into()).unwrap_err(), READ_ONLY);
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\n");
        fs::set_permissions(&file, before).unwrap();
        save_file(folder.root(), "a.txt".into(), "two\n".into(), "one\n".into()).unwrap();
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1, "nothing is left behind");
    }

    #[test]
    fn what_an_interrupted_save_left_is_hidden_and_removed() {
        let folder = Folder::new("leftover");
        for name in ["a.txt", ".still-save-12-0", ".still-save-12-1", ".still-save-notes", ".still-agent-ab12.tmp"] { folder.write(name, "x\n") }
        let old = std::time::SystemTime::now() - Duration::from_secs(120);
        fs::File::options().write(true).open(folder.0.join(".still-save-12-0")).unwrap().set_modified(old).unwrap();
        assert_eq!(folder.names(""), [".still-agent-ab12.tmp", ".still-save-notes", "a.txt"]);
        assert!(!folder.0.join(".still-save-12-0").exists());
        assert!(folder.0.join(".still-save-12-1").exists(), "this one may still be being written");
        assert!(folder.0.join(".still-save-notes").exists());
        assert!(unfinished_save(&unfinished_name()));
    }
}
