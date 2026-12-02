//! Every file the assistant reads, searches or writes goes through here. Rust decides whether a file
//! may hold secrets (sensitive.rs) and Rust releases or changes a sensitive file only through an
//! approved operation: `agent_prepare` records exactly what will happen (which file, which operation,
//! what it will contain), the person sees it, and `agent_commit` carries it out once.
//!
//! - An operation is removed from the store before it runs, so a repeated or concurrent commit finds
//!   nothing. Operations also end on Reject, Stop, the end of a reply, New chat and a project change
//!   (the interface calls `agent_ops_drop` / `agent_ops_clear`), and after 15 minutes regardless.
//! - Files are opened first and judged by where the open file really is (safe_fs.rs), and an
//!   approved edit or write only goes ahead if the folder and the file are still the ones that were
//!   approved, by identity and contents.
//! - Errors are fixed sentences: they never contain file contents.
//!
//! Remote projects are judged by the name asked for (Step 3a adds the server's resolved path); there
//! are no open-file handles over SSH, so a process on the server could still race these operations.
//! The editor's own commands (read_file, save_file, search_workspace and the SSH ones) are unchanged:
//! they serve the person, not the assistant.
use crate::{
    config::{SshHost, Store},
    safe_fs::{self, Dir, Expect, Identity, WriteError},
    sensitive::{self, is_sensitive, relative_text, PathCheck},
    ssh,
    workspace::{self, relative, resolve, root, Result, FILE_LIMIT},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, State};

const EXPIRY: Duration = Duration::from_secs(15 * 60);

const NEEDS_APPROVAL: &str = "This file may hold secrets, so the assistant needs your approval first.";
const NO_LONGER_VALID: &str = "This approval is no longer valid.";
const CHANGED: &str = "The file changed since you saw it, so nothing was saved.";
const READ_CHANGED: &str = "The file changed since you approved reading it, so it wasn't read.";
const EXISTS: &str = "A file with this name appeared meanwhile, so nothing was saved.";
const UNSUPPORTED: &str = "This location can't be saved safely by the assistant. Apply the change yourself.";
const CANT_READ: &str = "The file couldn't be read.";
const CANT_SAVE: &str = "The file couldn't be saved.";
const DISK_CHANGED: &str = "The file changed on disk. Reopen it before saving.";

/// The open project: a local folder, or a folder on a saved SSH server.
#[derive(Deserialize, Clone)]
pub struct Target {
    root: String,
    remote: Option<String>,
}

#[allow(clippy::large_enum_variant)]
enum Place {
    Local(PathBuf),
    Remote { app: AppHandle, host: SshHost, root: String },
}

impl Place {
    fn new(app: &AppHandle, store: &Store, target: &Target) -> Result<Place> {
        match &target.remote {
            Some(id) => Ok(Place::Remote { app: app.clone(), host: ssh::find_host(store, id)?, root: target.root.clone() }),
            None => Ok(Place::Local(root(&target.root)?)),
        }
    }

    /// Which project an operation belongs to; an operation from another project is never valid.
    fn key(&self) -> String {
        match self {
            Place::Local(base) => format!("local:{}", base.display()),
            Place::Remote { host, root, .. } => format!("ssh:{}:{}", host.id, root),
        }
    }
}

// ---- Operations -----------------------------------------------------------------------------------

enum Kind {
    Read { asked: String, real: PathBuf, identity: Identity },
    Write { anchor_real: PathBuf, anchor_identity: Identity, folders: Vec<OsString>, name: OsString, expect: Expect, contents: Vec<u8> },
    RemoteRead { asked: String },
    RemoteWrite { asked: String, before: Option<[u8; 32]>, contents: String },
}

struct Op {
    project: String,
    created: Instant,
    kind: Kind,
}

/// The approved-operation store. Each operation runs at most once.
#[derive(Default, Clone)]
pub struct Ops(Arc<Mutex<HashMap<String, Op>>>);

impl Ops {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Op>> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn insert(&self, op: Op, now: Instant) -> Result<String> {
        let id = random_id()?;
        let mut ops = self.lock();
        ops.retain(|_, op| now.duration_since(op.created) < EXPIRY);
        ops.insert(id.clone(), op);
        Ok(id)
    }

    /// Removes the operation and hands it over, only if it belongs to this project and hasn't expired.
    /// It is removed either way, so it can never run twice.
    fn take(&self, id: &str, project: &str, now: Instant) -> Result<Op> {
        let op = self.lock().remove(id).ok_or(NO_LONGER_VALID)?;
        if op.project != project || now.duration_since(op.created) >= EXPIRY {
            return Err(NO_LONGER_VALID.into());
        }
        Ok(op)
    }

    fn drop_one(&self, id: &str) {
        self.lock().remove(id);
    }

    fn clear(&self) {
        self.lock().clear();
    }
}

fn random_id() -> Result<String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| "Couldn't make an approval id.".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

// ---- Checked local files --------------------------------------------------------------------------

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn verdict(by_name: bool, by_target: bool) -> PathCheck {
    match (by_name, by_target) {
        (true, _) => PathCheck { sensitive: true, matched: "name" },
        (false, true) => PathCheck { sensitive: true, matched: "target" },
        _ => PathCheck { sensitive: false, matched: "none" },
    }
}

/// Where an open file really is, relative to the project, or an error if that's outside it.
fn inside<'a>(base: &Path, real: &'a Path) -> Result<&'a Path> {
    real.strip_prefix(base).map_err(|_| "The path points outside the workspace.".to_string())
}

/// Opens an existing project file and judges it by the name asked for and by where the open file
/// really is. The usual boundary checks run first, with their usual errors.
fn open_checked(base: &Path, asked: &str) -> Result<(safe_fs::Opened, PathCheck)> {
    let full = resolve(base, asked)?;
    let opened = safe_fs::open_file(&full, false).map_err(|_| CANT_READ.to_string())?;
    let check = verdict(is_sensitive(asked), is_sensitive(&relative_text(inside(base, &opened.real)?)));
    Ok((opened, check))
}

fn text_of(bytes: Vec<u8>) -> Result<String> {
    if bytes.contains(&0) {
        return Err("This file contains binary data.".into());
    }
    String::from_utf8(bytes).map_err(|_| "This file is not UTF-8 text.".into())
}

fn read_opened(opened: &mut safe_fs::Opened) -> Result<String> {
    let bytes = safe_fs::read_all(&mut opened.file, FILE_LIMIT).map_err(|_| "The editor opens text files up to 4 MB.".to_string())?;
    text_of(bytes)
}

/// Whether a file (existing or about to be created) may hold secrets. For an existing file, the open
/// file itself is judged too.
fn check_local(base: &Path, asked: &str) -> Result<PathCheck> {
    let by_path = sensitive::check(base, asked)?;
    if by_path.sensitive {
        return Ok(by_path);
    }
    match base.join(relative(asked)?).symlink_metadata() {
        Ok(_) => Ok(open_checked(base, asked)?.1),
        Err(_) => Ok(by_path),
    }
}

/// Where a write would go, checked: the folder that exists (opened and judged by its identity), the
/// folders still to create, the file name, and what is there now.
struct WritePlan {
    anchor: Dir,
    folders: Vec<OsString>,
    name: OsString,
    expect: Expect,
    /// The current text (normalized), for an existing file.
    current: Option<String>,
    crlf: bool,
    check: PathCheck,
}

fn plan_write(base: &Path, asked: &str) -> Result<WritePlan> {
    let path = relative(asked)?;
    let full = base.join(path);
    if full.symlink_metadata().is_ok() {
        // An existing file: judged and hashed through the open file, in the folder it really is in.
        let (mut opened, check) = open_checked(base, asked)?;
        let bytes = safe_fs::read_all(&mut opened.file, FILE_LIMIT).map_err(|_| "The editor opens text files up to 4 MB.".to_string())?;
        let hash = safe_fs::sha256(&bytes);
        let text = text_of(bytes)?;
        let parent = opened.real.parent().ok_or(CANT_SAVE)?;
        let anchor = safe_fs::open_dir(parent).map_err(|_| CANT_SAVE.to_string())?;
        if anchor.real != parent {
            return Err(CHANGED.into());
        }
        inside(base, &anchor.real)?;
        let name = opened.real.file_name().ok_or(CANT_SAVE)?.to_os_string();
        return Ok(WritePlan {
            anchor,
            folders: Vec::new(),
            name,
            expect: Expect::Existing { identity: opened.identity, hash },
            crlf: text.contains("\r\n"),
            current: Some(normalize(&text)),
            check,
        });
    }
    // A new file: the nearest folder that exists, resolved and inside the project, plus the rest.
    let check = sensitive::check(base, asked)?;
    let mut rest: Vec<OsString> = Vec::new();
    let mut existing = full.clone();
    let anchor_path = loop {
        let name = existing.file_name().ok_or("Expected a path inside the workspace.")?.to_os_string();
        rest.push(name);
        existing = existing.parent().ok_or("Expected a path inside the workspace.")?.to_path_buf();
        if let Ok(found) = existing.canonicalize() {
            break found;
        }
    };
    let anchor = safe_fs::open_dir(&anchor_path).map_err(|_| CANT_SAVE.to_string())?;
    inside(base, &anchor.real)?;
    rest.reverse();
    let name = rest.pop().ok_or("Expected a path inside the workspace.")?;
    // Judge where it would really land: the opened folder plus the names still to create.
    let mut target = inside(base, &anchor.real)?.to_path_buf();
    for folder in &rest {
        target.push(folder);
    }
    target.push(&name);
    let check = if check.sensitive { check } else { verdict(false, is_sensitive(&relative_text(&target))) };
    Ok(WritePlan { anchor, folders: rest, name, expect: Expect::Absent, current: None, crlf: false, check })
}

fn write_error(base: &Path, error: WriteError) -> String {
    match error {
        WriteError::Changed => CHANGED.into(),
        WriteError::Exists => EXISTS.into(),
        WriteError::Unsupported => UNSUPPORTED.into(),
        WriteError::Kept(path) => {
            let shown = path.strip_prefix(base).map(relative_text).unwrap_or_else(|_| path.display().to_string());
            format!("Something else replaced the file while saving. Nothing was overwritten: Still kept it at {shown}.")
        }
        WriteError::Io(_) => CANT_SAVE.into(),
    }
}

/// Carries out a write into an approved folder: the folder must still be the same folder (identity
/// and place), any missing folders are made inside it without following links, and the file is only
/// replaced if it is still the approved file.
fn run_write(base: &Path, anchor_real: &Path, anchor_identity: Identity, folders: &[OsString], name: &OsString, expect: &Expect, contents: &[u8]) -> Result<()> {
    let anchor = safe_fs::open_dir(anchor_real).map_err(|_| CHANGED.to_string())?;
    if anchor.identity != anchor_identity || anchor.real != anchor_real {
        return Err(CHANGED.into());
    }
    inside(base, &anchor.real)?;
    let mut dir = anchor;
    for folder in folders {
        dir = dir.child(folder, true).map_err(|_| CANT_SAVE.to_string())?;
    }
    safe_fs::write_in(&dir, name, contents, expect).map_err(|error| write_error(base, error))
}

fn with_line_endings(text: String, crlf: bool) -> Vec<u8> {
    if crlf { text.replace('\n', "\r\n").into_bytes() } else { text.into_bytes() }
}

// ---- Shared logic (testable without the app) ------------------------------------------------------

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Prepared {
    /// The operation to commit, or None when there's nothing to approve (an edit whose text doesn't match).
    id: Option<String>,
    /// "ready", "not_found" (the agent's text isn't in the file) or "ambiguous" (it's there more than once).
    status: &'static str,
    /// For the person's card only: the file before and after. Never returned to the model.
    before: Option<String>,
    after: Option<String>,
    sensitive: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Payload {
    old_text: Option<String>,
    new_text: Option<String>,
    contents: Option<String>,
}

fn edit_text(before: &str, payload: &Payload) -> (&'static str, Option<String>) {
    let (Some(old), Some(new)) = (payload.old_text.as_deref(), payload.new_text.as_deref()) else { return ("not_found", None) };
    match if old.is_empty() { 0 } else { before.matches(old).count() } {
        0 => ("not_found", None),
        1 => ("ready", Some(before.replacen(old, new, 1))),
        _ => ("ambiguous", None),
    }
}

fn prepare_local(ops: &Ops, base: &Path, project: String, op: &str, asked: &str, payload: &Payload, now: Instant) -> Result<Prepared> {
    match op {
        "read" => {
            let (opened, check) = open_checked(base, asked)?;
            let kind = Kind::Read { asked: asked.to_string(), real: opened.real, identity: opened.identity };
            let id = ops.insert(Op { project, created: now, kind }, now)?;
            Ok(Prepared { id: Some(id), status: "ready", before: None, after: None, sensitive: check.sensitive })
        }
        "edit" | "write" => {
            let plan = plan_write(base, asked)?;
            let before = plan.current.clone();
            let (status, after) = if op == "edit" {
                match &before {
                    Some(text) => edit_text(text, payload),
                    None => ("not_found", None),
                }
            } else {
                ("ready", Some(normalize(payload.contents.as_deref().ok_or("The new contents are missing.")?)))
            };
            let Some(after) = after else {
                return Ok(Prepared { id: None, status, before, after: None, sensitive: plan.check.sensitive });
            };
            let kind = Kind::Write {
                anchor_real: plan.anchor.real.clone(),
                anchor_identity: plan.anchor.identity,
                folders: plan.folders,
                name: plan.name,
                expect: plan.expect,
                contents: with_line_endings(after.clone(), plan.crlf),
            };
            let id = ops.insert(Op { project, created: now, kind }, now)?;
            Ok(Prepared { id: Some(id), status, before: Some(before.unwrap_or_default()), after: Some(after), sensitive: plan.check.sensitive })
        }
        _ => Err("Unknown operation.".into()),
    }
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Committed {
    /// The file's text, for an approved read.
    contents: Option<String>,
}

fn commit_local(ops: &Ops, base: &Path, project: &str, id: &str, now: Instant) -> Result<Committed> {
    let op = ops.take(id, project, now)?;
    match op.kind {
        Kind::Read { asked, real, identity } => {
            let (mut opened, _) = open_checked(base, &asked).map_err(|_| READ_CHANGED.to_string())?;
            if opened.real != real || opened.identity != identity {
                return Err(READ_CHANGED.into());
            }
            Ok(Committed { contents: Some(normalize(&read_opened(&mut opened)?)) })
        }
        Kind::Write { anchor_real, anchor_identity, folders, name, expect, contents } => {
            run_write(base, &anchor_real, anchor_identity, &folders, &name, &expect, &contents)?;
            Ok(Committed { contents: None })
        }
        Kind::RemoteRead { .. } | Kind::RemoteWrite { .. } => Err(NO_LONGER_VALID.into()),
    }
}

fn read_local(base: &Path, asked: &str) -> Result<String> {
    let (mut opened, check) = open_checked(base, asked)?;
    if check.sensitive {
        return Err(NEEDS_APPROVAL.into());
    }
    Ok(normalize(&read_opened(&mut opened)?))
}

fn write_local(base: &Path, asked: &str, contents: String, previous: Option<String>) -> Result<()> {
    let plan = plan_write(base, asked)?;
    if plan.check.sensitive {
        return Err(NEEDS_APPROVAL.into());
    }
    if let (Some(previous), Some(current)) = (&previous, &plan.current) {
        if normalize(previous) != *current {
            return Err(DISK_CHANGED.into());
        }
    }
    let bytes = with_line_endings(normalize(&contents), plan.crlf);
    run_write(base, &plan.anchor.real.clone(), plan.anchor.identity, &plan.folders, &plan.name, &plan.expect, &bytes)
}

fn search_local(base: &Path, query: &str) -> Result<workspace::SearchResult> {
    workspace::search_in(base, query, false, false, false, &mut |asked, full| {
        // Opened without following links, judged by where the open file really is; sensitive files
        // (and any that can't be checked) are skipped without being read.
        if is_sensitive(asked) {
            return None;
        }
        let mut opened = safe_fs::open_file(full, false).ok()?;
        let real = opened.real.strip_prefix(base).ok()?;
        if is_sensitive(&relative_text(real)) {
            return None;
        }
        let bytes = safe_fs::read_all(&mut opened.file, 1024 * 1024).ok()?;
        String::from_utf8(bytes).ok()
    })
}

// ---- Commands -------------------------------------------------------------------------------------

async fn blocking<T: Send + 'static>(task: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(task).await.map_err(|_| "The task stopped unexpectedly.".to_string())?
}

/// Whether a file may hold secrets. The interface treats an error as "sensitive".
#[tauri::command]
pub async fn agent_check(app: AppHandle, store: State<'_, Store>, target: Target, path: String) -> Result<PathCheck> {
    let place = Place::new(&app, &store, &target)?;
    blocking(move || match place {
        Place::Local(base) => check_local(&base, &path),
        Place::Remote { root, .. } => {
            ssh::remote_path(&root, &path)?;
            Ok(verdict(is_sensitive(&path), false))
        }
    })
    .await
}

/// A file's text for the assistant, if it isn't sensitive (a sensitive file needs an approved read).
#[tauri::command]
pub async fn agent_read(app: AppHandle, store: State<'_, Store>, target: Target, path: String) -> Result<String> {
    let place = Place::new(&app, &store, &target)?;
    blocking(move || match place {
        Place::Local(base) => read_local(&base, &path),
        Place::Remote { app, host, root } => {
            ssh::remote_path(&root, &path)?;
            if is_sensitive(&path) {
                return Err(NEEDS_APPROVAL.into());
            }
            Ok(normalize(&ssh::read_remote(&app, &host, &root, &path)?))
        }
    })
    .await
}

/// Saves a file the assistant changed, if it isn't sensitive (a sensitive file needs an approved write).
#[tauri::command]
pub async fn agent_write(app: AppHandle, store: State<'_, Store>, target: Target, path: String, contents: String, previous: Option<String>) -> Result<()> {
    let place = Place::new(&app, &store, &target)?;
    blocking(move || match place {
        Place::Local(base) => write_local(&base, &path, contents, previous),
        Place::Remote { app, host, root } => {
            ssh::remote_path(&root, &path)?;
            if is_sensitive(&path) {
                return Err(NEEDS_APPROVAL.into());
            }
            ssh::write_remote(&app, &host, &root, &path, contents)
        }
    })
    .await
}

#[allow(clippy::too_many_arguments)]
fn prepare_remote(ops: &Ops, app: &AppHandle, host: &SshHost, root: &str, project: String, op: &str, asked: &str, payload: &Payload, now: Instant) -> Result<Prepared> {
    ssh::remote_path(root, asked)?;
    let sensitive = is_sensitive(asked);
    let (kind, prepared) = match op {
        "read" => (Kind::RemoteRead { asked: asked.to_string() }, Prepared { id: None, status: "ready", before: None, after: None, sensitive }),
        "edit" | "write" => {
            let current = ssh::read_remote(app, host, root, asked).ok().map(|text| normalize(&text));
            let (status, after) = if op == "edit" {
                match &current {
                    Some(text) => edit_text(text, payload),
                    None => ("not_found", None),
                }
            } else {
                ("ready", Some(normalize(payload.contents.as_deref().ok_or("The new contents are missing.")?)))
            };
            let Some(after) = after else {
                return Ok(Prepared { id: None, status, before: current, after: None, sensitive });
            };
            let before = current.as_deref().map(|text| safe_fs::sha256(text.as_bytes()));
            (Kind::RemoteWrite { asked: asked.to_string(), before, contents: after.clone() }, Prepared { id: None, status, before: Some(current.unwrap_or_default()), after: Some(after), sensitive })
        }
        _ => return Err("Unknown operation.".into()),
    };
    let id = ops.insert(Op { project, created: now, kind }, now)?;
    Ok(Prepared { id: Some(id), ..prepared })
}

fn commit_remote(ops: &Ops, app: &AppHandle, host: &SshHost, root: &str, project: &str, id: &str, now: Instant) -> Result<Committed> {
    let op = ops.take(id, project, now)?;
    match op.kind {
        Kind::RemoteRead { asked } => {
            ssh::remote_path(root, &asked)?;
            Ok(Committed { contents: Some(normalize(&ssh::read_remote(app, host, root, &asked)?)) })
        }
        Kind::RemoteWrite { asked, before, contents } => {
            ssh::remote_path(root, &asked)?;
            let current = ssh::read_remote(app, host, root, &asked).ok().map(|text| safe_fs::sha256(normalize(&text).as_bytes()));
            if current != before {
                return Err(CHANGED.into());
            }
            ssh::write_remote(app, host, root, &asked, contents)?;
            Ok(Committed { contents: None })
        }
        Kind::Read { .. } | Kind::Write { .. } => Err(NO_LONGER_VALID.into()),
    }
}

/// Records an operation for the person to approve, and returns what their card shows.
#[tauri::command]
pub async fn agent_prepare(app: AppHandle, store: State<'_, Store>, ops: State<'_, Ops>, target: Target, op: String, path: String, payload: Option<Payload>) -> Result<Prepared> {
    let place = Place::new(&app, &store, &target)?;
    let project = place.key();
    let ops = ops.inner().clone();
    let payload = payload.unwrap_or_default();
    blocking(move || {
        let now = Instant::now();
        match place {
            Place::Local(base) => prepare_local(&ops, &base, project, &op, &path, &payload, now),
            Place::Remote { app, host, root } => prepare_remote(&ops, &app, &host, &root, project, &op, &path, &payload, now),
        }
    })
    .await
}

/// Carries out an approved operation, once.
#[tauri::command]
pub async fn agent_commit(app: AppHandle, store: State<'_, Store>, ops: State<'_, Ops>, target: Target, id: String) -> Result<Committed> {
    let place = Place::new(&app, &store, &target)?;
    let project = place.key();
    let ops = ops.inner().clone();
    blocking(move || {
        let now = Instant::now();
        match place {
            Place::Local(base) => commit_local(&ops, &base, &project, &id, now),
            Place::Remote { app, host, root } => commit_remote(&ops, &app, &host, &root, &project, &id, now),
        }
    })
    .await
}

/// Forgets one operation (the person rejected it).
#[tauri::command]
pub fn agent_ops_drop(ops: State<'_, Ops>, id: String) {
    ops.drop_one(&id);
}

/// Forgets every operation (Stop, the end of a reply, New chat, a project change, the chat closing).
#[tauri::command]
pub fn agent_ops_clear(ops: State<'_, Ops>) {
    ops.clear();
}

#[derive(Serialize)]
pub struct AgentSearch {
    matches: Vec<AgentMatch>,
    truncated: bool,
}

#[derive(Serialize)]
pub struct AgentMatch {
    path: String,
    line: usize,
    preview: String,
}

/// The assistant's project search: sensitive files are never opened or searched.
#[tauri::command]
pub async fn agent_search(app: AppHandle, store: State<'_, Store>, target: Target, query: String) -> Result<AgentSearch> {
    let place = Place::new(&app, &store, &target)?;
    blocking(move || match place {
        Place::Local(base) => {
            let result = search_local(&base, &query)?;
            Ok(AgentSearch { truncated: result.truncated, matches: result.matches.into_iter().map(|item| AgentMatch { path: item.path, line: item.line, preview: item.preview }).collect() })
        }
        Place::Remote { app, host, root } => {
            let (matches, truncated) = ssh::search_remote(&app, &host, &root, &query, false, false, false)?;
            Ok(AgentSearch {
                truncated,
                matches: matches.into_iter().filter(|item| !is_sensitive(&item.path)).map(|item| AgentMatch { path: item.path, line: item.line, preview: item.preview }).collect(),
            })
        }
    })
    .await
}

#[derive(Serialize)]
pub struct CheckedText {
    contents: String,
    sensitive: bool,
}

/// Opens a file for an editor tab, with the sensitivity verdict taken from the same open file (so a
/// link swapped after opening can't make the tab look harmless).
#[tauri::command]
pub async fn read_file_checked(root_path: String, path: String) -> Result<CheckedText> {
    blocking(move || {
        let base = root(&root_path)?;
        let (mut opened, check) = open_checked(&base, &path)?;
        Ok(CheckedText { contents: read_opened(&mut opened)?, sensitive: check.sensitive })
    })
    .await
}

/// The same for a remote file (judged by name until Step 3a adds the server's resolved path).
#[tauri::command]
pub async fn ssh_read_checked(app: AppHandle, store: State<'_, Store>, id: String, root: String, path: String) -> Result<CheckedText> {
    let host = ssh::find_host(&store, &id)?;
    blocking(move || {
        let contents = ssh::read_remote(&app, &host, &root, &path)?;
        Ok(CheckedText { contents, sensitive: is_sensitive(&path) })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const MARKER: &str = "STILLTEST-AGENT-MARKER-7f3a";

    /// A throwaway project folder (with a sibling folder outside it), removed when the test ends.
    struct Project(PathBuf);
    impl Project {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
            let path = std::env::temp_dir().join(format!("still-agent-{name}-{}-{nanos:x}", std::process::id()));
            fs::create_dir_all(path.join("project")).unwrap();
            fs::create_dir_all(path.join("outside")).unwrap();
            Project(path)
        }
        fn base(&self) -> PathBuf { self.0.join("project").canonicalize().unwrap() }
        fn path(&self, relative: &str) -> PathBuf { self.0.join("project").join(relative) }
        fn outside(&self) -> PathBuf { self.0.join("outside") }
        fn file(&self, relative: &str, text: &str) -> PathBuf {
            let path = self.path(relative);
            if let Some(parent) = path.parent() { fs::create_dir_all(parent).unwrap() }
            fs::write(&path, text).unwrap();
            path
        }
        fn read(&self, relative: &str) -> String { fs::read_to_string(self.path(relative)).unwrap() }
        fn key(&self) -> String { format!("local:{}", self.base().display()) }
    }
    impl Drop for Project {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    fn link_file(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        { std::os::unix::fs::symlink(target, link).is_ok() }
        #[cfg(windows)]
        { std::os::windows::fs::symlink_file(target, link).is_ok() }
    }
    fn link_dir(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        { std::os::unix::fs::symlink(target, link).is_ok() }
        #[cfg(windows)]
        { std::os::windows::fs::symlink_dir(target, link).is_ok() }
    }

    fn payload_edit(old: &str, new: &str) -> Payload { Payload { old_text: Some(old.into()), new_text: Some(new.into()), contents: None } }
    fn payload_write(contents: &str) -> Payload { Payload { old_text: None, new_text: None, contents: Some(contents.into()) } }

    fn prepare(project: &Project, ops: &Ops, op: &str, path: &str, payload: &Payload) -> Result<Prepared> {
        prepare_local(ops, &project.base(), project.key(), op, path, payload, Instant::now())
    }
    fn commit(project: &Project, ops: &Ops, id: &str) -> Result<Committed> {
        commit_local(ops, &project.base(), &project.key(), id, Instant::now())
    }

    #[test]
    fn sensitive_files_are_never_read_or_written_without_approval() {
        let project = Project::new("noapproval");
        project.file(".env", &format!("KEY={MARKER}\n"));
        project.file(".env.example", "KEY=\n");
        project.file("notes.txt", "hello\n");
        let base = project.base();
        assert_eq!(read_local(&base, ".env").unwrap_err(), NEEDS_APPROVAL);
        assert_eq!(read_local(&base, ".env.example").unwrap(), "KEY=\n");
        assert_eq!(read_local(&base, "notes.txt").unwrap(), "hello\n");
        assert_eq!(write_local(&base, ".env", "X=1\n".into(), None).unwrap_err(), NEEDS_APPROVAL);
        assert_eq!(write_local(&base, "config/.env", "X=1\n".into(), None).unwrap_err(), NEEDS_APPROVAL);
        assert!(project.read(".env").contains(MARKER), "untouched");
        assert!(!project.path("config").exists(), "no folder made for a refused write");
        if link_file(&project.path(".env"), &project.path("link.txt")) {
            assert_eq!(read_local(&base, "link.txt").unwrap_err(), NEEDS_APPROVAL);
            assert_eq!(write_local(&base, "link.txt", "X=1\n".into(), None).unwrap_err(), NEEDS_APPROVAL);
            assert!(check_local(&base, "link.txt").unwrap().sensitive);
        } else {
            println!("SKIPPED link checks: this machine doesn't allow creating symlinks");
        }
        // The usual boundary checks still run first, with their usual errors.
        assert_eq!(read_local(&base, "../outside/x").unwrap_err(), "Expected a path inside the workspace.");
    }

    #[test]
    fn an_approved_read_runs_once() {
        let project = Project::new("readonce");
        project.file(".env", &format!("KEY={MARKER}\r\n"));
        let ops = Ops::default();
        let prepared = prepare(&project, &ops, "read", ".env", &Payload::default()).unwrap();
        assert!(prepared.sensitive && prepared.before.is_none());
        let id = prepared.id.unwrap();
        assert_eq!(commit(&project, &ops, &id).unwrap().contents.as_deref(), Some(format!("KEY={MARKER}\n").as_str()));
        assert_eq!(commit(&project, &ops, &id).unwrap_err(), NO_LONGER_VALID);
    }

    #[test]
    fn concurrent_commits_run_an_operation_exactly_once() {
        let project = Project::new("concurrent");
        project.file(".env", "COUNT=0\n");
        let ops = Ops::default();
        let id = prepare(&project, &ops, "edit", ".env", &payload_edit("COUNT=0", "COUNT=1")).unwrap().id.unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(16));
        let (base, key) = (project.base(), project.key());
        let results: Vec<Result<Committed>> = (0..16)
            .map(|_| {
                let (ops, barrier, base, key, id) = (ops.clone(), barrier.clone(), base.clone(), key.clone(), id.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    commit_local(&ops, &base, &key, &id, Instant::now())
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1, "exactly one commit runs");
        assert!(results.iter().filter_map(|result| result.as_ref().err()).all(|error| error == NO_LONGER_VALID));
        assert_eq!(project.read(".env"), "COUNT=1\n");
    }

    #[test]
    fn reject_clear_expiry_and_other_projects_end_an_operation() {
        let project = Project::new("lifecycle");
        let other = Project::new("lifecycle-other");
        project.file(".env", "A=1\n");
        other.file(".env", "B=2\n");
        let ops = Ops::default();
        let id = prepare(&project, &ops, "read", ".env", &Payload::default()).unwrap().id.unwrap();
        ops.drop_one(&id);
        assert_eq!(commit(&project, &ops, &id).unwrap_err(), NO_LONGER_VALID, "after Reject");
        let first = prepare(&project, &ops, "read", ".env", &Payload::default()).unwrap().id.unwrap();
        let second = prepare(&project, &ops, "edit", ".env", &payload_edit("A=1", "A=2")).unwrap().id.unwrap();
        ops.clear();
        assert_eq!(commit(&project, &ops, &first).unwrap_err(), NO_LONGER_VALID, "after clear");
        assert_eq!(commit(&project, &ops, &second).unwrap_err(), NO_LONGER_VALID, "after clear");
        let id = prepare(&project, &ops, "read", ".env", &Payload::default()).unwrap().id.unwrap();
        let later = Instant::now() + EXPIRY;
        assert_eq!(commit_local(&ops, &project.base(), &project.key(), &id, later).unwrap_err(), NO_LONGER_VALID, "after 15 minutes");
        let id = prepare(&project, &ops, "read", ".env", &Payload::default()).unwrap().id.unwrap();
        assert_eq!(commit_local(&ops, &other.base(), &other.key(), &id, Instant::now()).unwrap_err(), NO_LONGER_VALID, "another project");
        assert_eq!(commit(&project, &ops, &id).unwrap_err(), NO_LONGER_VALID, "and it's gone afterwards");
        // Expired operations are swept when new ones are prepared.
        let old = Op { project: project.key(), created: Instant::now(), kind: Kind::RemoteRead { asked: "x".into() } };
        ops.insert(old, Instant::now()).unwrap();
        ops.insert(Op { project: project.key(), created: Instant::now(), kind: Kind::RemoteRead { asked: "y".into() } }, Instant::now() + EXPIRY).unwrap();
        assert_eq!(ops.lock().len(), 1);
        assert_eq!(project.read(".env"), "A=1\n");
    }

    #[test]
    fn edits_that_dont_match_give_nothing_to_approve() {
        let project = Project::new("editmatch");
        project.file(".env", "A=1\nA=1\nB=2\r\n");
        let ops = Ops::default();
        let missing = prepare(&project, &ops, "edit", ".env", &payload_edit("C=3", "C=4")).unwrap();
        assert_eq!((missing.status, missing.id.is_none()), ("not_found", true));
        let twice = prepare(&project, &ops, "edit", ".env", &payload_edit("A=1", "A=9")).unwrap();
        assert_eq!((twice.status, twice.id.is_none()), ("ambiguous", true));
        assert!(ops.lock().is_empty());
        let ready = prepare(&project, &ops, "edit", ".env", &payload_edit("B=2", "B=3")).unwrap();
        assert_eq!(ready.after.as_deref(), Some("A=1\nA=1\nB=3\n"));
        commit(&project, &ops, &ready.id.unwrap()).unwrap();
        assert_eq!(project.read(".env"), "A=1\r\nA=1\r\nB=3\r\n", "Windows line endings are kept");
    }

    #[test]
    fn a_file_changed_or_swapped_after_preparing_is_never_written() {
        let project = Project::new("swapped");
        let ops = Ops::default();
        // Contents changed.
        project.file(".env", "A=1\n");
        let id = prepare(&project, &ops, "edit", ".env", &payload_edit("A=1", "A=2")).unwrap().id.unwrap();
        project.file(".env", "A=1\nEXTRA=1\n");
        assert_eq!(commit(&project, &ops, &id).unwrap_err(), CHANGED);
        assert_eq!(project.read(".env"), "A=1\nEXTRA=1\n");
        // A different file with the same contents.
        project.file(".env", "A=1\n");
        let id = prepare(&project, &ops, "edit", ".env", &payload_edit("A=1", "A=2")).unwrap().id.unwrap();
        project.file("copy", "A=1\n");
        fs::rename(project.path("copy"), project.path(".env")).unwrap();
        assert_eq!(commit(&project, &ops, &id).unwrap_err(), CHANGED);
        assert_eq!(project.read(".env"), "A=1\n");
        // Replaced by a link to another sensitive file.
        project.file("secrets/id_ed25519", &format!("{MARKER}\n"));
        let id = prepare(&project, &ops, "write", ".env", &payload_write("NEW=1\n")).unwrap().id.unwrap();
        fs::remove_file(project.path(".env")).unwrap();
        if link_file(&project.path("secrets/id_ed25519"), &project.path(".env")) {
            assert_eq!(commit(&project, &ops, &id).unwrap_err(), CHANGED);
            assert!(project.read("secrets/id_ed25519").contains(MARKER), "the link's target is untouched");
        } else {
            println!("SKIPPED link checks: this machine doesn't allow creating symlinks");
        }
    }

    #[test]
    fn a_folder_replaced_after_preparing_is_never_written_into() {
        let project = Project::new("folder");
        let ops = Ops::default();
        project.file("config/.env", "A=1\n");
        // Renamed away and replaced by a new folder with the same name: a different identity.
        let id = prepare(&project, &ops, "write", "config/.env", &payload_write("A=2\n")).unwrap().id.unwrap();
        fs::rename(project.path("config"), project.path("config-old")).unwrap();
        project.file("config/.env", "A=1\n");
        assert_eq!(commit(&project, &ops, &id).unwrap_err(), CHANGED);
        assert_eq!(project.read("config/.env"), "A=1\n");
        assert_eq!(project.read("config-old/.env"), "A=1\n");
        // Swapped for a link that leads out of the project.
        fs::write(project.outside().join(".env"), "OUTSIDE=1\n").unwrap();
        let id = prepare(&project, &ops, "write", "config/.env", &payload_write("A=3\n")).unwrap().id.unwrap();
        fs::rename(project.path("config"), project.path("config-older")).unwrap();
        if link_dir(&project.outside(), &project.path("config")) {
            assert_eq!(commit(&project, &ops, &id).unwrap_err(), CHANGED);
            assert_eq!(fs::read_to_string(project.outside().join(".env")).unwrap(), "OUTSIDE=1\n");
        } else {
            println!("SKIPPED link checks: this machine doesn't allow creating symlinks");
        }
        // An approved read whose file is swapped for a link.
        project.file("data/.env", "D=1\n");
        let id = prepare(&project, &ops, "read", "data/.env", &Payload::default()).unwrap().id.unwrap();
        fs::remove_file(project.path("data/.env")).unwrap();
        if link_file(&project.outside().join(".env"), &project.path("data/.env")) {
            let error = commit(&project, &ops, &id).unwrap_err();
            assert!(error == READ_CHANGED || error == "The path points outside the workspace.", "{error}");
        }
    }

    #[test]
    fn new_files_are_created_once_and_never_replace_one_that_appeared() {
        let project = Project::new("newfile");
        let ops = Ops::default();
        let prepared = prepare(&project, &ops, "write", "config/deep/.env", &payload_write("A=1\n")).unwrap();
        assert!(prepared.sensitive);
        assert!(!project.path("config").exists(), "nothing is made before approval");
        commit(&project, &ops, &prepared.id.unwrap()).unwrap();
        assert_eq!(project.read("config/deep/.env"), "A=1\n");
        let id = prepare(&project, &ops, "write", "config/.env.local", &payload_write("B=2\n")).unwrap().id.unwrap();
        project.file("config/.env.local", "INTRUDER=1\n");
        assert_eq!(commit(&project, &ops, &id).unwrap_err(), EXISTS);
        assert_eq!(project.read("config/.env.local"), "INTRUDER=1\n");
    }

    #[test]
    fn the_assistants_search_never_opens_sensitive_files() {
        let project = Project::new("search");
        project.file(".env", &format!("KEY={MARKER}\n"));
        project.file("deploy/.ssh/config", &format!("# {MARKER}\n"));
        project.file("src/app.py", &format!("print('{MARKER}')\n"));
        let base = project.base();
        let found = search_local(&base, MARKER).unwrap();
        let paths: Vec<&str> = found.matches.iter().map(|item| item.path.as_str()).collect();
        assert_eq!(paths, vec!["src/app.py"]);
        // Your own search is unchanged and still finds them.
        let yours = workspace::search_in(&base, MARKER, false, false, false, &mut |_, full| fs::read_to_string(full).ok()).unwrap();
        assert_eq!(yours.matches.len(), 3);
    }

    #[test]
    fn errors_never_contain_file_contents() {
        let project = Project::new("errors");
        project.file(".env", &format!("KEY={MARKER}\n"));
        let base = project.base();
        let ops = Ops::default();
        let mut errors = vec![
            read_local(&base, ".env").unwrap_err(),
            write_local(&base, ".env", "X\n".into(), None).unwrap_err(),
            commit(&project, &ops, "0123456789abcdef0123456789abcdef").unwrap_err(),
        ];
        let id = prepare(&project, &ops, "edit", ".env", &payload_edit("KEY=", "KEY=x")).unwrap().id.unwrap();
        project.file(".env", &format!("KEY={MARKER}\nMORE\n"));
        errors.push(commit(&project, &ops, &id).unwrap_err());
        let id = prepare(&project, &ops, "read", ".env", &Payload::default()).unwrap().id.unwrap();
        assert!(!id.contains(MARKER) && id.len() == 32);
        fs::remove_file(project.path(".env")).unwrap();
        errors.push(commit(&project, &ops, &id).unwrap_err());
        let missing = prepare(&project, &ops, "edit", "nothing/.env", &payload_edit(MARKER, "x")).unwrap();
        assert!(missing.id.is_none());
        for error in errors {
            assert!(!error.contains(MARKER), "an error contained file contents");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_spellings_and_junctions_need_approval() {
        let project = Project::new("winagent");
        project.file(".env", &format!("KEY={MARKER}\n"));
        let base = project.base();
        for spelling in [".ENV", ".env.", ".env::$DATA"] {
            match read_local(&base, spelling) {
                Err(error) => assert!(!error.contains(MARKER), "{spelling}: an error contained file contents"),
                Ok(_) => panic!("{spelling} was read without approval"),
            }
        }
        fs::create_dir_all(project.outside().join(".aws")).unwrap();
        fs::write(project.outside().join(".aws").join("credentials"), MARKER).unwrap();
        let junction = project.path("cloud");
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&junction).arg(project.outside().join(".aws")).output().map(|out| out.status.success()).unwrap_or(false);
        assert!(made, "couldn't create a junction on this runner");
        match read_local(&base, "cloud/credentials") {
            Err(error) => assert!(!error.contains(MARKER)),
            Ok(_) => panic!("a file behind a junction leading out of the project was read"),
        }
        assert!(search_local(&base, MARKER).unwrap().matches.is_empty(), "neither .env nor the junction's file is searched");
    }
}
