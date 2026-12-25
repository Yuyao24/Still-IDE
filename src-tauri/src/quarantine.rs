//! Copies of protected files that older versions of Still kept in its own data folder: local history
//! (a copy at every save) and hot-exit backups (unsaved edits). Saving no longer keeps them (history.rs,
//! backup.rs); this moves the old copies into a quarantine folder (`history-quarantine`) beside them.
//!
//! - Matching is exact where it can be: an old history folder is named after the project folder's hash
//!   and the file's path with some characters turned into `~`, so `a/b.env` and a file literally called
//!   `a~b.env` share a folder (newer folders hold one file and record its path). A folder is moved only when exactly one current file maps to it and that
//!   file is protected. Folders several files map to, folders no current file maps to, and folders of
//!   projects no longer on the project list are only reported; Settings shows them for review first.
//! - Backups are rewritten entry by entry: the original file is moved into quarantine, then a copy
//!   without the protected entries is written back.
//! - Each move is recorded in the run's manifest before it happens, so a crash at any point leaves a
//!   state the next start can finish or report. Any error stops the run; nothing is ever deleted except
//!   by "Delete quarantined copies" in Settings, which never follows links out of the quarantine folder.
use crate::{
    backup, history,
    sensitive,
    workspace::{err, folder, Result},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

pub const QUARANTINE: &str = "history-quarantine";
/// What the last clean-up found; once `done`, it doesn't run again by itself.
const STATUS: &str = "protected-copies-v1.json";
/// A project tree walk stops after this many entries; folders of a project that wasn't walked to the
/// end are reported instead of moved (an unseen file could map to the same folder).
const WALK_LIMIT: usize = 200_000;

// ---- Private files: owner-only on Linux and macOS ----

/// Creates `dir` (and missing parents) as owner-only folders (0700 on Unix) and makes `dir` itself 0700.
pub(crate) fn private_dir(dir: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::symlink_metadata(dir).map_err(err)?;
        if meta.file_type().is_symlink() { return Err("Still's data folder holds a link where it expected a folder.".into()) }
        if meta.permissions().mode() & 0o777 != 0o700 { fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(err)?; }
    }
    Ok(())
}

/// Writes a new owner-only file (0600 on Unix; never through a link at `path`).
pub(crate) fn write_private(path: &Path, bytes: &[u8], sync: bool) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600)).map_err(err)?;
    }
    file.write_all(bytes).map_err(err)?;
    if sync { file.sync_all().map_err(err)?; }
    Ok(())
}

/// Creates a new owner-only file and writes it; fails with `AlreadyExists` instead of replacing a file
/// already at `path` (0600 on Unix; never through a link).
pub(crate) fn create_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)
}

/// Writes `temp`, flushes it to disk and moves it over `path`, so `path` is always whole.
pub(crate) fn write_atomic(path: &Path, temp: &Path, bytes: &[u8]) -> Result<()> {
    write_private(temp, bytes, true)?;
    fs::rename(temp, path).map_err(err)?;
    sync_dir(path.parent());
    Ok(())
}

fn sync_dir(dir: Option<&Path>) {
    #[cfg(unix)]
    if let Some(dir) = dir { if let Ok(handle) = fs::File::open(dir) { let _ = handle.sync_all(); } }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Makes folders 0700 and files 0600 below `dir` (once per clean-up; links are left alone).
fn fix_permissions(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Ok(meta) = fs::symlink_metadata(dir) else { return Ok(()) };
        if meta.file_type().is_symlink() { return Ok(()) }
        let mode = if meta.is_dir() { 0o700 } else { 0o600 };
        if meta.permissions().mode() & 0o777 != mode { fs::set_permissions(dir, fs::Permissions::from_mode(mode)).map_err(err)?; }
        if meta.is_dir() { for entry in fs::read_dir(dir).map_err(err)? { fix_permissions(&entry.map_err(err)?.path())?; } }
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

// ---- The gate: history and backup commands wait while a clean-up runs ----

#[derive(Default, Clone)]
pub struct Gate(Arc<RwLock<()>>);

impl Gate {
    /// For saving and reading history and backups. Waits up to a minute for a clean-up to finish.
    pub fn shared(&self) -> Result<RwLockReadGuard<'_, ()>> {
        let start = Instant::now();
        loop {
            match self.0.try_read() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::Poisoned(guard)) => return Ok(guard.into_inner()),
                Err(TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(60) => std::thread::sleep(Duration::from_millis(25)),
                Err(TryLockError::WouldBlock) => return Err("Still is still moving old copies of protected files; try again in a moment.".into()),
            }
        }
    }

    fn exclusive(&self) -> RwLockWriteGuard<'_, ()> {
        self.0.write().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The gate for the app (a fresh one where there's no app, as in tests).
pub fn gate(app: &AppHandle) -> Gate {
    app.try_state::<Gate>().map(|state| state.inner().clone()).unwrap_or_default()
}

// ---- Where things are ----

pub type Hook = Box<dyn Fn(&str) -> Result<()> + Send + Sync>;

/// Still's data folder and the project folders it knows. `hook` lets tests stop a run at a named step
/// ("before-move", "after-move", "after-rewrite"), as a crash would.
pub struct Env {
    pub data: PathBuf,
    pub projects: Vec<String>,
    pub hook: Option<Hook>,
}

impl Env {
    fn history(&self) -> PathBuf { self.data.join("history") }
    fn backups(&self) -> PathBuf { self.data.join("backups") }
    fn quarantine(&self) -> PathBuf { self.data.join(QUARANTINE) }
    fn step(&self, name: &str) -> Result<()> { self.hook.as_ref().map_or(Ok(()), |hook| hook(name)) }
}

fn env_for(app: &AppHandle) -> Result<Env> {
    let data = app.path().app_data_dir().map_err(err)?;
    let mut projects = Vec::new();
    if let Some(store) = app.try_state::<crate::config::Store>() {
        let (folder, records) = store.read(|config| (config.projects_root.clone(), config.projects.clone()))?;
        projects.extend(records.into_iter().map(|record| record.path));
        // Every folder in the projects folder is a project on Home, listed or not.
        if let Some(folder) = folder {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    projects.push(entry.path().to_string_lossy().into_owned());
                    projects.push(crate::projects::canonical(&entry.path()));
                }
            }
        }
    }
    Ok(Env { data, projects, hook: None })
}

/// The ways a project folder may have been written when history was saved for it (the editor uses the
/// path without Windows' `\\?\` prefix; older paths may have it, or a trailing separator).
pub(crate) fn root_variants(path: &str) -> Vec<String> {
    let mut list = vec![path.to_owned()];
    let plain = crate::projects::plain(path);
    let trimmed = plain.trim_end_matches(['/', '\\']).to_owned();
    for candidate in [plain.clone(), trimmed.clone()] { if !list.contains(&candidate) { list.push(candidate) } }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        let verbatim = format!(r"\\?\{trimmed}");
        if !list.contains(&verbatim) { list.push(verbatim) }
    }
    list
}

/// Whether a history folder's name could be a protected file's: as written, or with `~` read as `/`
/// (without the hash newer names end with).
fn looks_protected(folder: &str) -> bool {
    let folder = folder.split('@').next().unwrap_or(folder);
    sensitive::is_sensitive(folder) || sensitive::is_sensitive(&folder.replace('~', "/"))
}

pub(crate) fn rel_text(path: &Path) -> String {
    path.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")
}

fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !is_link(&meta))
}

/// A link, or on Windows any reparse point (junctions included): never followed.
fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return true }
    }
    meta.file_type().is_symlink()
}

fn exists(path: &Path) -> bool { fs::symlink_metadata(path).is_ok() }

fn now_ms() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_millis() as u64).unwrap_or_default() }

// ---- Finding copies ----

/// One history folder or backup file, as shown in Settings. `paths` are project-relative file names.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    /// Where it is inside Still's data folder, e.g. `history/0123…/config~.env` or `backups/….json`.
    pub id: String,
    pub project: Option<String>,
    pub paths: Vec<String>,
    /// exact: one current file maps to it and it's protected. collision: more than one current file
    /// maps to it and at least one is protected. unmatched: no current file maps to it but the name
    /// looks protected. unlisted: the project isn't on the project list and the name looks protected.
    /// incomplete: the project was too large to check every file. backup: entries were removed from
    /// a backup (protected or unreadable). malformed: a backup Still couldn't read, moved whole.
    /// unavailable / unchecked: a backup left in place whose entries couldn't be checked yet.
    pub reason: String,
    pub versions: usize,
}

struct BackupFix {
    found: Found,
    /// Indexes of the entries to keep; None moves the whole file.
    keep: Option<Vec<usize>>,
}

pub struct Plan {
    pub exact: Vec<Found>,
    pub others: Vec<Found>,
    backups: Vec<BackupFix>,
    /// Backups kept in place with entries that couldn't be checked: "unavailable" (the project folder
    /// can't be found) or "unchecked" (a remote project or one Still can't place, written by a version
    /// without the flag). They're checked by Rust before they're restored.
    pub unverified: Vec<Found>,
    /// History folders of projects that aren't on the project list.
    pub unlisted: usize,
}

/// A project folder (None when it can't be found), its files by history folder name, and whether the
/// walk reached the end.
type Tree = (Option<PathBuf>, HashMap<String, Vec<String>>, bool);

/// The project-relative path of every file below `base` (links to files included; links to folders
/// aren't followed), grouped by history folder name. False when the walk stopped at the limit.
fn walk(base: &Path) -> (HashMap<String, Vec<String>>, bool) {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let mut stack = vec![PathBuf::new()];
    let mut seen = 0usize;
    while let Some(rel) = stack.pop() {
        let Ok(entries) = fs::read_dir(base.join(&rel)) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > WALK_LIMIT { return (map, false) }
            let path = rel.join(entry.file_name());
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() { stack.push(path.clone()) }
            let text = rel_text(&path);
            if !kind.is_dir() || kind.is_symlink() { map.entry(history::mangle(&text)).or_default().push(text) }
        }
    }
    (map, true)
}

/// Whether a project file is protected: by name, or where it really leads (a failed check counts).
fn protected(base: Option<&Path>, path: &str) -> bool {
    sensitive::is_sensitive(path) || base.is_none_or(|base| sensitive::check(base, path).map(|check| check.sensitive).unwrap_or(true))
}

fn version_count(dir: &Path) -> usize {
    fs::read_dir(dir).into_iter().flatten().flatten().filter(|entry| entry.path().extension().is_some_and(|ext| ext == "txt")).count()
}

#[derive(Serialize, Deserialize, Default)]
struct Meta {
    root: String,
    paths: Vec<String>,
}

pub(crate) fn read_meta(dir: &Path) -> Option<(String, Vec<String>)> {
    let meta: Meta = serde_json::from_str(&fs::read_to_string(dir.join(history::META)).ok()?).ok()?;
    Some((meta.root, meta.paths))
}

/// Looks at every history folder and backup without changing anything.
pub fn scan(env: &Env) -> Result<Plan> {
    let mut plan = Plan { exact: Vec::new(), others: Vec::new(), backups: Vec::new(), unverified: Vec::new(), unlisted: 0 };
    // Which history folder belongs to which project.
    let mut by_hash: HashMap<String, String> = HashMap::new();
    let mut local_keys: HashMap<String, String> = HashMap::new();
    for project in &env.projects {
        for variant in root_variants(project) {
            by_hash.entry(history::hash_root(&variant)).or_insert_with(|| project.clone());
            local_keys.entry(backup::backup_name(&format!("|{variant}"))).or_insert_with(|| project.clone());
        }
    }
    let mut trees: HashMap<String, Tree> = HashMap::new();
    for hash_dir in fs::read_dir(env.history()).into_iter().flatten().flatten() {
        let hash_path = hash_dir.path();
        if !real_dir(&hash_path) { continue }
        let hash = hash_dir.file_name().to_string_lossy().into_owned();
        let project = by_hash.get(&hash).cloned();
        if project.is_none() { plan.unlisted += 1 }
        for folder in fs::read_dir(&hash_path).into_iter().flatten().flatten() {
            let path = folder.path();
            if !real_dir(&path) { continue }
            let name = folder.file_name().to_string_lossy().into_owned();
            let id = format!("history/{hash}/{name}");
            let versions = version_count(&path);
            let meta_paths = read_meta(&path).map(|(_, paths)| paths).unwrap_or_default();
            let found = |reason: &str, paths: Vec<String>| Found { id: id.clone(), project: project.clone(), paths, reason: reason.into(), versions };
            let Some(project) = &project else {
                if looks_protected(&name) || meta_paths.iter().any(|path| sensitive::is_sensitive(path)) { plan.others.push(found("unlisted", meta_paths)) }
                continue;
            };
            let (base, tree, complete) = trees.entry(project.clone()).or_insert_with(|| {
                let base = crate::workspace::folder(project).ok();
                let (tree, complete) = base.as_deref().map(walk).unwrap_or_default();
                (base, tree, complete)
            });
            // Every file that maps to this folder now, plus any a newer Still recorded in it.
            let mut candidates: Vec<String> = tree.get(&name).cloned().unwrap_or_default();
            for path in meta_paths { if !candidates.contains(&path) { candidates.push(path) } }
            candidates.sort();
            let protected_any = candidates.iter().any(|path| protected(base.as_deref(), path));
            if protected_any && candidates.len() == 1 && *complete {
                plan.exact.push(found("exact", candidates));
            } else if protected_any && candidates.len() > 1 {
                plan.others.push(found("collision", candidates));
            } else if protected_any {
                plan.others.push(found("incomplete", candidates));
            } else if looks_protected(&name) {
                // The name looks protected but no current file that is maps here: a deleted or
                // renamed file's history, or an ordinary file whose name happens to look the same.
                plan.others.push(found("unmatched", candidates));
            }
        }
    }
    for entry in fs::read_dir(env.backups()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let partial = name.ends_with(".json.partial");
        if !partial && !name.ends_with(".json") { continue }
        let project = local_keys.get(name.trim_end_matches(".partial")).cloned();
        let id = format!("backups/{name}");
        let whole = |reason: &str| BackupFix { found: Found { id: id.clone(), project: project.clone(), paths: Vec::new(), reason: reason.into(), versions: 0 }, keep: None };
        let meta = fs::symlink_metadata(entry.path()).map_err(err)?;
        if !meta.is_file() { plan.backups.push(whole("malformed")); continue }
        let Some(list) = fs::read_to_string(entry.path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).and_then(|value| value.as_array().cloned()) else {
            plan.backups.push(whole("malformed"));
            continue;
        };
        // A known local project is judged by where each file really leads; one whose folder can't be
        // found right now, and backups Still can't tie to a project, by name and flag, unverified.
        let found = project.as_deref().map(|project| folder(project).ok());
        let base = match &found {
            Some(Some(path)) => backup::Base::Local(path),
            Some(None) => backup::Base::Unavailable,
            None => backup::Base::Remote,
        };
        let judged = backup::judge(base, &list);
        let unverified: Vec<String> = judged.unverified.iter().filter_map(|index| list[*index]["path"].as_str().map(String::from)).collect();
        if !unverified.is_empty() {
            let reason = if matches!(base, backup::Base::Unavailable) { "unavailable" } else { "unchecked" };
            plan.unverified.push(Found { id: id.clone(), project: project.clone(), paths: unverified, reason: reason.into(), versions: 0 });
        }
        if judged.dropped.is_empty() { continue }
        let found = Found { id: id.clone(), project: project.clone(), paths: judged.dropped.into_iter().map(|dropped| dropped.path).collect(), reason: "backup".into(), versions: 0 };
        // A leftover partial write is stale (a later write replaced it): moved whole. Otherwise the
        // checked and the unverified entries are written back; only the dropped ones stay in quarantine.
        plan.backups.push(BackupFix { found, keep: if partial { None } else { Some(judged.keep) } });
    }
    plan.others.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(plan)
}

// ---- The manifest ----

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// Recorded; about to move.
    Pending,
    /// A backup's original is in quarantine; its rewritten copy isn't written yet.
    Moved,
    Done,
    /// Recovery found the move never happened.
    NotMoved,
    /// Recovery found something it can't settle by itself (both copies exist, or one is missing).
    Conflict,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub found: Found,
    /// Inside the run folder, e.g. `items/3`.
    pub dest: String,
    pub state: State,
    /// For backups: the indexes of the entries written back.
    #[serde(default)]
    pub keep: Option<Vec<usize>>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub version: u32,
    pub started: u64,
    pub items: Vec<Item>,
}

fn save_manifest(run: &Path, manifest: &Manifest) -> Result<()> {
    write_atomic(&run.join("manifest.json"), &run.join("manifest.json.partial"), &serde_json::to_vec_pretty(manifest).map_err(err)?)
}

fn load_manifest(run: &Path) -> Option<Manifest> {
    serde_json::from_str(&fs::read_to_string(run.join("manifest.json")).ok()?).ok()
}

/// The source path inside the data folder for an id, refusing anything that isn't a plain
/// `history/<hash>/<folder>` or `backups/<file>` path.
fn source(env: &Env, id: &str) -> Result<PathBuf> {
    let parts: Vec<&str> = id.split('/').collect();
    let plain = |part: &&str| !part.is_empty() && *part != "." && *part != ".." && !part.contains('\\');
    let ok = match parts.as_slice() {
        ["history", _, _] | ["backups", _] => parts.iter().all(plain),
        _ => false,
    };
    if !ok { return Err("Unknown copy.".into()) }
    Ok(parts.iter().fold(env.data.clone(), |path, part| path.join(part)))
}

/// Writes a backup back without the dropped entries (nothing is written when no entry is kept).
fn rewrite(env: &Env, item: &Item, run: &Path) -> Result<()> {
    let Some(keep) = item.keep.as_ref().filter(|keep| !keep.is_empty()) else { return Ok(()) };
    let original: Vec<Value> = serde_json::from_str(&fs::read_to_string(run.join(&item.dest)).map_err(err)?).map_err(err)?;
    let kept: Vec<&Value> = keep.iter().filter_map(|index| original.get(*index)).collect();
    let target = source(env, &item.found.id)?;
    write_atomic(&target, &target.with_extension("json.partial"), &serde_json::to_vec(&kept).map_err(err)?)
}

fn expected(item: &Item, run: &Path) -> Option<Vec<Value>> {
    let original: Vec<Value> = serde_json::from_str(&fs::read_to_string(run.join(&item.dest)).ok()?).ok()?;
    Some(item.keep.as_ref()?.iter().filter_map(|index| original.get(*index).cloned()).collect())
}

/// Moves each copy into a new run folder, recording it first. Stops at the first error.
fn apply(env: &Env, items: Vec<(Found, Option<Vec<usize>>)>) -> Result<Vec<Found>> {
    if items.is_empty() { return Ok(Vec::new()) }
    private_dir(&env.quarantine())?;
    let mut run = env.quarantine().join(format!("{}-{}", now_ms(), std::process::id()));
    while exists(&run) { run = PathBuf::from(format!("{}x", run.to_string_lossy())) }
    private_dir(&run.join("items"))?;
    let mut manifest = Manifest { version: 1, started: now_ms(), items: Vec::new() };
    let mut moved = Vec::new();
    for (index, (found, keep)) in items.into_iter().enumerate() {
        let from = source(env, &found.id)?;
        if !exists(&from) { continue }
        manifest.items.push(Item { found: found.clone(), dest: format!("items/{index}"), state: State::Pending, keep });
        save_manifest(&run, &manifest)?;
        env.step("before-move")?;
        let last = manifest.items.len() - 1;
        if let Err(error) = fs::rename(&from, run.join(&manifest.items[last].dest)) {
            manifest.items[last].state = State::NotMoved;
            save_manifest(&run, &manifest)?;
            return Err(format!("Couldn't move {}: {error}", found.id));
        }
        sync_dir(from.parent());
        env.step("after-move")?;
        if manifest.items[last].keep.is_some() {
            manifest.items[last].state = State::Moved;
            save_manifest(&run, &manifest)?;
            rewrite(env, &manifest.items[last], &run)?;
            env.step("after-rewrite")?;
        }
        manifest.items[last].state = State::Done;
        save_manifest(&run, &manifest)?;
        moved.push(found);
    }
    Ok(moved)
}

/// Finishes or reports what a run that was cut short left behind. Never deletes anything.
pub fn recover(env: &Env) -> Result<Vec<String>> {
    let mut conflicts = Vec::new();
    for run in fs::read_dir(env.quarantine()).into_iter().flatten().flatten() {
        let run = run.path();
        if !real_dir(&run) { continue }
        let Some(mut manifest) = load_manifest(&run) else { continue };
        let mut changed = false;
        for index in 0..manifest.items.len() {
            let item = manifest.items[index].clone();
            if !matches!(item.state, State::Pending | State::Moved) { continue }
            let from = source(env, &item.found.id)?;
            let to = run.join(&item.dest);
            let state = match (item.state, exists(&from), exists(&to)) {
                (State::Pending, true, false) => State::NotMoved,
                (State::Pending, false, false) => State::NotMoved,
                (_, true, true) if item.keep.is_some() && expected(&item, &run).is_some_and(|kept| {
                    fs::read_to_string(&from).ok().and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok()).is_some_and(|now| now == kept)
                }) => State::Done,
                (_, true, true) => State::Conflict,
                (_, false, true) => { rewrite(env, &item, &run)?; State::Done }
                (State::Moved, _, false) => State::Conflict,
                _ => State::Conflict,
            };
            if state == State::Conflict { conflicts.push(item.found.id.clone()) }
            manifest.items[index].state = state;
            changed = true;
        }
        if changed { save_manifest(&run, &manifest)?; }
    }
    Ok(conflicts)
}

// ---- Clean-up runs ----

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub time: u64,
    pub done: bool,
    pub error: Option<String>,
    pub moved: Vec<Found>,
    pub others: Vec<Found>,
    #[serde(default)]
    pub unverified: Vec<Found>,
    pub unlisted: usize,
    pub conflicts: Vec<String>,
}

fn write_status(env: &Env, summary: &Summary) -> Result<()> {
    write_atomic(&env.data.join(STATUS), &env.data.join(format!("{STATUS}.partial")), &serde_json::to_vec_pretty(summary).map_err(err)?)
}

fn read_status(env: &Env) -> Option<Summary> {
    serde_json::from_str(&fs::read_to_string(env.data.join(STATUS)).ok()?).ok()
}

/// Recovery, then every exact match and every backup with protected entries. On error the run stops
/// and isn't marked done, so it runs again next time.
pub fn migrate(env: &Env) -> Summary {
    let mut summary = Summary { time: now_ms(), ..Summary::default() };
    let result = (|| -> Result<()> {
        for dir in [env.history(), env.backups(), env.quarantine()] { fix_permissions(&dir)?; }
        summary.conflicts = recover(env)?;
        let plan = scan(env)?;
        summary.others = plan.others.clone();
        summary.unverified = plan.unverified.clone();
        summary.unlisted = plan.unlisted;
        let mut items: Vec<(Found, Option<Vec<usize>>)> = plan.exact.into_iter().map(|found| (found, None)).collect();
        items.extend(plan.backups.into_iter().map(|fix| (fix.found, fix.keep)));
        summary.moved = apply(env, items)?;
        Ok(())
    })();
    summary.done = result.is_ok();
    summary.error = result.err();
    let _ = write_status(env, &summary);
    summary
}

/// Moves copies picked in Settings; each must be one the scan reports right now.
pub fn quarantine_ids(env: &Env, ids: &[String]) -> Result<Vec<Found>> {
    let plan = scan(env)?;
    let mut items = Vec::new();
    for id in ids {
        let Some(found) = plan.others.iter().find(|found| &found.id == id) else { return Err(format!("{id} isn't one of the copies listed for review.")) };
        items.push((found.clone(), None));
    }
    let moved = apply(env, items)?;
    if let Some(mut summary) = read_status(env) {
        summary.moved.extend(moved.iter().cloned());
        summary.others.retain(|found| !ids.contains(&found.id));
        let _ = write_status(env, &summary);
    }
    Ok(moved)
}

/// Deletes everything in the quarantine folder after checking it is the real folder inside Still's data
/// folder. Links (and Windows junctions) inside are removed themselves; what they lead to is untouched.
pub fn delete_quarantine(env: &Env) -> Result<usize> {
    let folder = env.quarantine();
    let meta = match fs::symlink_metadata(&folder) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(err(error)),
    };
    if is_link(&meta) || !meta.is_dir() { return Err("The quarantine folder isn't a plain folder, so Still won't delete anything in it.".into()) }
    let canonical = folder.canonicalize().map_err(err)?;
    if canonical != env.data.canonicalize().map_err(err)?.join(QUARANTINE) {
        return Err("The quarantine folder isn't where Still expects it, so Still won't delete anything in it.".into());
    }
    let mut removed = 0;
    for entry in fs::read_dir(&canonical).map_err(err)? {
        let path = entry.map_err(err)?.path();
        if path.parent() != Some(canonical.as_path()) { return Err("Unexpected path in the quarantine folder.".into()) }
        remove_tree(&path)?;
        removed += 1;
    }
    Ok(removed)
}

fn remove_tree(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(err)?;
    if is_link(&meta) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            // A directory link or junction is removed as a folder entry; its target is untouched.
            if meta.file_attributes() & 0x10 != 0 { return fs::remove_dir(path).map_err(err) }
        }
        return fs::remove_file(path).map_err(err);
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path).map_err(err)? { remove_tree(&entry.map_err(err)?.path())?; }
        return fs::remove_dir(path).map_err(err);
    }
    fs::remove_file(path).map_err(err)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub last: Option<Summary>,
    /// Copies in quarantine (moved and not deleted).
    pub quarantined: usize,
    pub others: Vec<Found>,
    pub unverified: Vec<Found>,
    pub unlisted: usize,
}

pub fn status(env: &Env) -> Result<Status> {
    let mut quarantined = 0;
    for run in fs::read_dir(env.quarantine()).into_iter().flatten().flatten() {
        if let Some(manifest) = load_manifest(&run.path()) {
            quarantined += manifest.items.iter().filter(|item| matches!(item.state, State::Done | State::Moved | State::Conflict)).count();
        }
    }
    let plan = scan(env)?;
    Ok(Status { last: read_status(env), quarantined, others: plan.others, unverified: plan.unverified, unlisted: plan.unlisted })
}

/// At start: finishes an interrupted run, and the first time, cleans up old copies (in the background;
/// history and backup commands wait for it).
pub fn startup(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let gate = gate(&app);
        let _guard = gate.exclusive();
        let Ok(env) = env_for(&app) else { return };
        if read_status(&env).is_some_and(|summary| summary.done) {
            let _ = recover(&env);
        } else {
            let _ = migrate(&env);
        }
    });
}

async fn blocking<T: Send + 'static>(app: AppHandle, job: impl FnOnce(&Env) -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let gate = gate(&app);
        let _guard = gate.exclusive();
        job(&env_for(&app)?)
    }).await.map_err(err)?
}

#[tauri::command]
pub async fn quarantine_status(app: AppHandle) -> Result<Status> { blocking(app, status).await }

#[tauri::command]
pub async fn quarantine_run(app: AppHandle) -> Result<Summary> {
    blocking(app, |env| { let summary = migrate(env); summary.error.clone().map_or(Ok(summary), Err) }).await
}

#[tauri::command]
pub async fn quarantine_more(app: AppHandle, ids: Vec<String>) -> Result<Vec<Found>> {
    blocking(app, move |env| quarantine_ids(env, &ids)).await
}

#[tauri::command]
pub async fn quarantine_delete(app: AppHandle, confirm: String) -> Result<usize> {
    if confirm.trim().to_lowercase() != "delete" { return Err("Type delete to confirm.".into()) }
    blocking(app, delete_quarantine).await
}

#[cfg(test)]
mod tests;
