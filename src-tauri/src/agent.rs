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
    encoding::{self, Encoding},
    remote_fs::{self, Runner},
    safe_fs::{self, Dir, Expect, Identity, WriteError},
    sensitive::{self, is_sensitive, is_still_file, relative_text, PathCheck},
    ssh,
    workspace::{self, relative, resolve, root, Result, DISK_CHANGED, DISK_DELETED, FILE_LIMIT, READ_ONLY},
    write_lock::{self, Held},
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
    RemoteRead { asked: String, resolved: remote_fs::Resolved },
    /// `expect`: the approved file's SHA-256, resolved path and identity (None for a new file).
    RemoteWrite { asked: String, expect: Option<(String, String, String)>, contents: Vec<u8> },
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

fn read_opened(opened: &mut safe_fs::Opened) -> Result<String> {
    let bytes = safe_fs::read_all(&mut opened.file, FILE_LIMIT).map_err(|_| "The editor opens text files up to 4 MB.".to_string())?;
    Ok(encoding::decode(bytes)?.0)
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
    encoding: Encoding,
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
        let (text, encoding) = encoding::decode(bytes)?;
        if opened.file.metadata().is_ok_and(|metadata| workspace::read_only(&opened.real, &metadata)) {
            return Err(READ_ONLY.into());
        }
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
            encoding,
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
    Ok(WritePlan { anchor, folders: rest, name, expect: Expect::Absent, current: None, crlf: false, encoding: Encoding::Utf8, check })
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
/// Replaces the file. Runs under the project-write lock (`_held`), which the caller took.
fn run_write(_held: &Held, base: &Path, anchor_real: &Path, anchor_identity: Identity, folders: &[OsString], name: &OsString, expect: &Expect, contents: &[u8]) -> Result<()> {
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

/// The new text as the file is stored: its own line endings and encoding.
fn stored(text: String, crlf: bool, encoding: Encoding) -> Result<Vec<u8>> {
    encoding::encode(if crlf { text.replace('\n', "\r\n") } else { text }, encoding)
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
                contents: stored(after.clone(), plan.crlf, plan.encoding)?,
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
    // The lock is taken before the operation is used up, so an approval survives a lock that can't
    // be had. Nothing below takes it again: run_write is handed the proof instead.
    write_lock::with_project_writes(|held| commit_locked(held, ops, base, project, id, now))
}

fn commit_locked(held: &Held, ops: &Ops, base: &Path, project: &str, id: &str, now: Instant) -> Result<Committed> {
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
            run_write(held, base, &anchor_real, anchor_identity, &folders, &name, &expect, &contents)?;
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

/// The assistant's write. Reading the current text, comparing it with `previous` and writing all
/// happen under the project-write lock, the same one the editor's save takes.
fn write_local(base: &Path, asked: &str, contents: String, previous: Option<String>) -> Result<()> {
    write_lock::with_project_writes(|held| write_locked(held, base, asked, contents, previous))
}

fn write_locked(held: &Held, base: &Path, asked: &str, contents: String, previous: Option<String>) -> Result<()> {
    let plan = plan_write(base, asked)?;
    if plan.check.sensitive {
        return Err(NEEDS_APPROVAL.into());
    }
    if let (Some(previous), Some(current)) = (&previous, &plan.current) {
        if normalize(previous) != *current {
            return Err(DISK_CHANGED.into());
        }
    }
    // The assistant changed a file that was there; if it's gone, that's not a reason to make it again.
    if plan.current.is_none() && previous.as_deref().is_some_and(|text| !text.is_empty()) {
        return Err(DISK_DELETED.into());
    }
    let bytes = stored(normalize(&contents), plan.crlf, plan.encoding)?;
    run_write(held, base, &plan.anchor.real.clone(), plan.anchor.identity, &plan.folders, &plan.name, &plan.expect, &bytes)
}

fn search_local(base: &Path, query: &str) -> Result<workspace::SearchResult> {
    workspace::search_in(base, base, query, false, false, false, &mut |asked, full| {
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
        Some(encoding::decode(bytes).ok()?.0)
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
        Place::Remote { app, host, root } => Ok(remote_judge(&remote_fs::Ssh { app: &app, host: &host }, &root, &path)?.0),
    })
    .await
}

/// A file's text for the assistant, if it isn't sensitive (a sensitive file needs an approved read).
#[tauri::command]
pub async fn agent_read(app: AppHandle, store: State<'_, Store>, target: Target, path: String) -> Result<String> {
    let place = Place::new(&app, &store, &target)?;
    blocking(move || match place {
        Place::Local(base) => read_local(&base, &path),
        Place::Remote { app, host, root } => remote_read(&remote_fs::Ssh { app: &app, host: &host }, &root, &path),
    })
    .await
}

/// Saves a file the assistant changed, if it isn't sensitive (a sensitive file needs an approved write).
#[tauri::command]
pub async fn agent_write(app: AppHandle, store: State<'_, Store>, target: Target, path: String, contents: String, previous: Option<String>) -> Result<()> {
    let place = Place::new(&app, &store, &target)?;
    blocking(move || match place {
        Place::Local(base) => write_local(&base, &path, contents, previous),
        Place::Remote { app, host, root } => remote_write(&remote_fs::Ssh { app: &app, host: &host }, &root, &path, contents, previous),
    })
    .await
}

// ---- Remote projects (resolved on the server; see remote_fs.rs) -------------------------------------

fn remote_judge(runner: &dyn Runner, root: &str, path: &str) -> Result<(PathCheck, remote_fs::Place)> {
    remote_fs::judge(runner, root, path)
}

fn resolved_file(place: remote_fs::Place) -> Result<remote_fs::Resolved> {
    match place {
        remote_fs::Place::File(found) => Ok(found),
        remote_fs::Place::Unresolved => Err("Still couldn't work out where this path really leads on the server, so it was refused.".into()),
        _ => Err(CANT_READ.into()),
    }
}

/// A remote file's text for the assistant, if it isn't sensitive: judged first, then read only if
/// it is still the same resolved file.
fn remote_read(runner: &dyn Runner, root: &str, path: &str) -> Result<String> {
    let (check, place) = remote_judge(runner, root, path)?;
    if check.sensitive {
        return Err(NEEDS_APPROVAL.into());
    }
    let found = resolved_file(place)?;
    let (bytes, _) = remote_fs::read(runner, root, path, false, Some(&found))?;
    Ok(normalize(&encoding::decode(bytes)?.0))
}

fn remote_write(runner: &dyn Runner, root: &str, path: &str, contents: String, previous: Option<String>) -> Result<()> {
    let (check, place) = remote_judge(runner, root, path)?;
    if check.sensitive {
        return Err(NEEDS_APPROVAL.into());
    }
    // A file that's already there is replaced only if it still holds what the assistant saw.
    if let (Some(previous), remote_fs::Place::File(_)) = (&previous, &place) {
        return remote_fs::save(runner, root, path, &contents, previous);
    }
    if matches!(place, remote_fs::Place::New(_)) && previous.as_deref().is_some_and(|text| !text.is_empty()) {
        return Err(DISK_DELETED.into());
    }
    remote_fs::write(runner, root, path, contents.as_bytes(), None)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[allow(clippy::too_many_arguments)]
fn prepare_remote(ops: &Ops, runner: &dyn Runner, root: &str, project: String, op: &str, asked: &str, payload: &Payload, now: Instant) -> Result<Prepared> {
    let (check, place) = remote_judge(runner, root, asked)?;
    let sensitive = check.sensitive;
    let (kind, prepared) = match op {
        "read" => {
            let resolved = resolved_file(place)?;
            (Kind::RemoteRead { asked: asked.to_string(), resolved }, Prepared { id: None, status: "ready", before: None, after: None, sensitive })
        }
        "edit" | "write" => {
            let (current, expect, crlf, encoding) = match place {
                remote_fs::Place::File(found) => {
                    let (bytes, resolved) = remote_fs::read(runner, root, asked, false, Some(&found))?;
                    let sha = hex(&safe_fs::sha256(&bytes));
                    let (text, encoding) = encoding::decode(bytes)?;
                    (Some(normalize(&text)), Some((sha, resolved.path, resolved.ident)), text.contains("\r\n"), encoding)
                }
                remote_fs::Place::New(_) => (None, None, false, Encoding::Utf8),
                remote_fs::Place::Unresolved => return Err("Still couldn't work out where this path really leads on the server, so it was refused.".into()),
                _ => return Err(CANT_SAVE.into()),
            };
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
            (Kind::RemoteWrite { asked: asked.to_string(), expect, contents: stored(after.clone(), crlf, encoding)? }, Prepared { id: None, status, before: Some(current.unwrap_or_default()), after: Some(after), sensitive })
        }
        _ => return Err("Unknown operation.".into()),
    };
    let id = ops.insert(Op { project, created: now, kind }, now)?;
    Ok(Prepared { id: Some(id), ..prepared })
}

fn commit_remote(ops: &Ops, runner: &dyn Runner, root: &str, project: &str, id: &str, now: Instant) -> Result<Committed> {
    let op = ops.take(id, project, now)?;
    match op.kind {
        Kind::RemoteRead { asked, resolved } => {
            let (bytes, _) = remote_fs::read(runner, root, &asked, false, Some(&resolved)).map_err(|_| READ_CHANGED.to_string())?;
            Ok(Committed { contents: Some(normalize(&encoding::decode(bytes)?.0)) })
        }
        Kind::RemoteWrite { asked, expect, contents } => {
            let expect = expect.as_ref().map(|(sha256, resolved, ident)| remote_fs::Expect { sha256, resolved, ident });
            remote_fs::write(runner, root, &asked, &contents, expect)?;
            Ok(Committed { contents: None })
        }
        Kind::Read { .. } | Kind::Write { .. } => Err(NO_LONGER_VALID.into()),
    }
}

/// The assistant's remote search: sensitive names are excluded on the server where grep allows, and
/// every result is dropped unless its resolved path is inside the project and not sensitive.
fn remote_search(runner: &dyn Runner, root: &str, query: &str) -> Result<AgentSearch> {
    let (found, truncated) = ssh::search_remote(runner, root, None, query, false, false, false, &remote_fs::sensitive_excludes())?;
    Ok(AgentSearch {
        truncated,
        matches: found
            .into_iter()
            .filter(|(item, resolved)| !is_sensitive(&item.path) && !is_sensitive(resolved))
            .map(|(item, _)| AgentMatch { path: item.path, line: item.line, preview: item.preview })
            .collect(),
    })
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
            Place::Remote { app, host, root } => prepare_remote(&ops, &remote_fs::Ssh { app: &app, host: &host }, &root, project, &op, &path, &payload, now),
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
            Place::Remote { app, host, root } => commit_remote(&ops, &remote_fs::Ssh { app: &app, host: &host }, &root, &project, &id, now),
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
        Place::Remote { app, host, root } => remote_search(&remote_fs::Ssh { app: &app, host: &host }, &root, &query),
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

/// The same for a remote file: read inside the project, and judged by the name asked for and by the
/// resolved path the server reported for the file that was read.
#[tauri::command]
pub async fn ssh_read_checked(app: AppHandle, store: State<'_, Store>, id: String, root: String, path: String) -> Result<CheckedText> {
    let host = ssh::find_host(&store, &id)?;
    blocking(move || {
        let (bytes, resolved) = remote_fs::read(&remote_fs::Ssh { app: &app, host: &host }, &root, &path, false, None)?;
        Ok(CheckedText { contents: encoding::decode(bytes)?.0, sensitive: is_sensitive(&path) || is_sensitive(&resolved.rel) })
    })
    .await
}

#[derive(Serialize)]
pub struct AgentList {
    files: Vec<String>,
    /// The project has more files than the list holds.
    more: bool,
}

/// The assistant's list stops here.
const LISTED: usize = 100_000;

/// The project's files for the assistant's list_files: names only, without Still's own temporary
/// and backup copies (the editor still shows those, labelled, so they can be recovered).
#[tauri::command]
pub async fn agent_list(app: AppHandle, store: State<'_, Store>, target: Target) -> Result<AgentList> {
    let place = Place::new(&app, &store, &target)?;
    blocking(move || {
        let (all, more) = match place {
            Place::Local(base) => files_local(&base, LISTED),
            Place::Remote { app, host, root } => ssh::find_remote(&remote_fs::Ssh { app: &app, host: &host }, &root, 0, LISTED)?,
        };
        Ok(AgentList { files: visible_to_agent(all), more })
    })
    .await
}

fn files_local(base: &Path, limit: usize) -> (Vec<String>, bool) {
    let mut walk = workspace::Walk::new(base, base);
    let files = walk.by_ref().take(limit).map(|entry| entry.path).collect();
    (files, walk.next().is_some())
}

fn visible_to_agent(paths: Vec<String>) -> Vec<String> {
    paths.into_iter().filter(|path| !is_still_file(path)).collect()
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

    fn placeholder() -> remote_fs::Resolved {
        remote_fs::Resolved { path: "/x".into(), rel: "x".into(), ident: "0:0".into() }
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
    fn the_assistant_keeps_a_files_encoding_and_leaves_read_only_files_alone() {
        let project = Project::new("encoding");
        let base = project.path("").canonicalize().unwrap();
        let file = base.join("old.txt");
        fs::write(&file, b"caf\xe9\n").unwrap();
        assert_eq!(read_local(&base, "old.txt").unwrap(), "café\n");
        write_local(&base, "old.txt", "cafés\n".into(), Some("café\n".into())).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"caf\xe9s\n");
        assert_eq!(search_local(&base, "cafés").unwrap().matches.len(), 1);
        let before = fs::metadata(&file).unwrap().permissions();
        let mut permissions = before.clone();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions).unwrap();
        assert_eq!(write_local(&base, "old.txt", "x\n".into(), Some("cafés\n".into())).unwrap_err(), READ_ONLY);
        assert_eq!(fs::read(&file).unwrap(), b"caf\xe9s\n");
        fs::set_permissions(&file, before).unwrap();
    }

    #[test]
    fn the_assistants_list_says_when_it_is_not_complete() {
        let project = Project::new("list");
        let base = project.path("").canonicalize().unwrap();
        for name in ["a.py", "b.py", "c.py"] { fs::write(base.join(name), "").unwrap() }
        let all = files_local(&base, 100).0.len();
        assert_eq!((files_local(&base, all).1, files_local(&base, all - 1).1), (false, true));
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
        let old = Op { project: project.key(), created: Instant::now(), kind: Kind::RemoteRead { asked: "x".into(), resolved: placeholder() } };
        ops.insert(old, Instant::now()).unwrap();
        ops.insert(Op { project: project.key(), created: Instant::now(), kind: Kind::RemoteRead { asked: "y".into(), resolved: placeholder() } }, Instant::now() + EXPIRY).unwrap();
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
        let yours = workspace::search_in(&base, &base, MARKER, false, false, false, &mut |_, full| fs::read_to_string(full).ok()).unwrap();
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

    #[test]
    fn still_backups_are_never_exposed_to_the_assistant_locally() {
        let project = Project::new("stillbackups");
        for name in [".still-backup-0011-credentials.json", ".still-backup-0011-.npmrc", ".still-backup-0011-notes.txt", ".npmrc.still-4242", ".still-agent-00ff.tmp"] {
            project.file(name, &format!("TOKEN={MARKER}\n"));
        }
        project.file("src/app.py", "print('hello')\n");
        let base = project.base();
        for name in [".still-backup-0011-credentials.json", ".still-backup-0011-.npmrc", ".still-backup-0011-notes.txt", ".npmrc.still-4242", ".still-agent-00ff.tmp"] {
            assert_eq!(read_local(&base, name).unwrap_err(), NEEDS_APPROVAL, "{name}");
            assert!(check_local(&base, name).unwrap().sensitive, "{name}");
        }
        assert!(search_local(&base, MARKER).unwrap().matches.is_empty(), "search never opens them");
        let listed = visible_to_agent(vec![".still-backup-0011-notes.txt".into(), ".npmrc.still-4242".into(), "src/app.py".into(), ".still-save-1-2".into()]);
        assert_eq!(listed, vec!["src/app.py".to_string()], "list_files omits them");
    }

    #[cfg(unix)]
    #[test]
    fn a_remote_backup_left_by_an_interrupted_write_is_never_exposed() {
        use crate::remote_fs::tests::{variants, Case};
        for v in variants() {
            let c = Case::new("leftover", &v);
            c.file("notes.txt", &format!("TOKEN={MARKER}\n"));
            c.file("src/app.py", "print('hello')\n");
            // Leave a real backup behind: kill -9 during the copy.
            std::fs::write(c.dir.join("hook.sh"), r#"[ "$STAGE" = COPY ] && : > "$STILLFS_FLAGS/cat-kill""#).unwrap();
            let runner = c.runner();
            let root = c.root();
            assert!(remote_fs::write(&runner, &root, "notes.txt", b"0123456789 replacement\n", None).is_err());
            std::fs::remove_file(c.dir.join("hook.sh")).unwrap();
            let runner = c.runner();
            let backup = std::fs::read_dir(&c.root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).find(|n| n.starts_with(".still-backup-")).expect("a backup was left");
            assert!(std::fs::read_to_string(c.root.join(&backup)).unwrap().contains(MARKER), "{}: it holds the original", v.name);
            // Search, listing and reads never expose it.
            let found = remote_search(&runner, &root, MARKER).unwrap();
            assert!(found.matches.iter().all(|m| !m.path.contains(".still-backup") && !m.preview.contains(MARKER)), "{}: search", v.name);
            let listed = visible_to_agent(ssh::files_remote(&runner, &root).unwrap());
            assert!(listed.iter().all(|p| !p.contains(".still-backup")), "{}: list_files", v.name);
            assert!(listed.iter().any(|p| p == "src/app.py"));
            assert_eq!(remote_read(&runner, &root, &backup).unwrap_err(), NEEDS_APPROVAL, "{}: read", v.name);
            assert!(remote_judge(&runner, &root, &backup).unwrap().0.sensitive, "{}: check", v.name);
            let ops = Ops::default();
            let prepared = prepare_remote(&ops, &runner, &root, "p".into(), "read", &backup, &Payload::default(), Instant::now()).unwrap();
            assert!(prepared.sensitive && prepared.id.is_some(), "{}: an approved read needs a card first", v.name);
            // A link to it is just as protected.
            std::os::unix::fs::symlink(c.root.join(&backup), c.root.join("innocent.txt")).unwrap();
            assert_eq!(remote_read(&runner, &root, "innocent.txt").unwrap_err(), NEEDS_APPROVAL, "{}: link", v.name);
            for error in [remote_read(&runner, &root, &backup).unwrap_err(), remote_write(&runner, &root, &backup, "x".into(), None).unwrap_err()] {
                assert!(!error.contains(MARKER));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn remote_agent_routes_use_resolved_paths() {
        use crate::remote_fs::tests::{variants, Case};
        for v in variants() {
            let c = Case::new("remoteagent", &v);
            c.file(".env", &format!("KEY={MARKER}\n"));
            c.file("src/app.py", "x = 1\n");
            std::os::unix::fs::symlink(c.root.join(".env"), c.root.join("notes.txt")).unwrap();
            std::fs::write(c.outside.join("passwd"), "root:x:0:0\n").unwrap();
            std::os::unix::fs::symlink(c.outside.join("passwd"), c.root.join("passwd")).unwrap();
            let runner = c.runner();
            let root = c.root();
            assert_eq!(remote_read(&runner, &root, "notes.txt").unwrap_err(), NEEDS_APPROVAL, "{}: a link to .env", v.name);
            assert_eq!(remote_read(&runner, &root, "passwd").unwrap_err(), "The path points outside the workspace.", "{}", v.name);
            assert_eq!(remote_read(&runner, &root, "src/app.py").unwrap(), "x = 1\n");
            assert_eq!(remote_write(&runner, &root, "notes.txt", "X=1\n".into(), None).unwrap_err(), NEEDS_APPROVAL);
            assert_eq!(remote_write(&runner, &root, "src/gone.py", "y\n".into(), Some("x\n".into())).unwrap_err(), DISK_DELETED, "{}", v.name);
            assert!(!c.root.join("src/gone.py").exists());
            remote_write(&runner, &root, "src/new.py", "y\n".into(), Some(String::new())).unwrap();
            assert!(remote_search(&runner, &root, MARKER).unwrap().matches.is_empty(), "{}: search", v.name);
            // An approved read and write of .env, once each.
            let ops = Ops::default();
            let id = prepare_remote(&ops, &runner, &root, "p".into(), "read", ".env", &Payload::default(), Instant::now()).unwrap().id.unwrap();
            assert!(commit_remote(&ops, &runner, &root, "p", &id, Instant::now()).unwrap().contents.unwrap().contains(MARKER));
            assert_eq!(commit_remote(&ops, &runner, &root, "p", &id, Instant::now()).unwrap_err(), NO_LONGER_VALID);
            let id = prepare_remote(&ops, &runner, &root, "p".into(), "edit", ".env", &payload_edit(&format!("KEY={MARKER}"), "KEY=rotated"), Instant::now()).unwrap().id.unwrap();
            commit_remote(&ops, &runner, &root, "p", &id, Instant::now()).unwrap();
            assert_eq!(std::fs::read_to_string(c.root.join(".env")).unwrap(), "KEY=rotated\n");
            // A change after preparing is refused.
            let id = prepare_remote(&ops, &runner, &root, "p".into(), "write", ".env", &payload_write("KEY=again\n"), Instant::now()).unwrap().id.unwrap();
            std::fs::write(c.root.join(".env"), "KEY=changed\n").unwrap();
            assert!(commit_remote(&ops, &runner, &root, "p", &id, Instant::now()).is_err(), "{}", v.name);
            assert_eq!(std::fs::read_to_string(c.root.join(".env")).unwrap(), "KEY=changed\n");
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

    type Racer = fn(&Path, &Ops, Option<&str>) -> Result<()>;

    /// Runs `first` and `second` at the same moment, many times over, starting from "start\n". Each time
    /// exactly one must succeed, and the file must hold that one's text. `setup` runs before the race
    /// starts (to prepare an approval against "start\n") and its id is handed to both.
    fn race(name: &str, setup: fn(&Path, &Ops) -> Option<String>, first: Racer, second: Racer, texts: [&str; 2]) {
        use std::sync::{Arc, Barrier};
        let project = Project::new(name);
        for round in 0..20 {
            project.file("notes.txt", "start\n");
            let ops = Ops::default();
            let base = project.base();
            let id = setup(&base, &ops);
            let start = Arc::new(Barrier::new(2));
            let results: Vec<Result<()>> = std::thread::scope(|scope| {
                let runs: Vec<_> = [first, second]
                    .into_iter()
                    .map(|run| {
                        let (base, ops, id, start) = (&base, &ops, id.as_deref(), start.clone());
                        scope.spawn(move || { start.wait(); run(base, ops, id) })
                    })
                    .collect();
                runs.into_iter().map(|run| run.join().unwrap()).collect()
            });
            let won: Vec<usize> = (0..2).filter(|at| results[*at].is_ok()).collect();
            assert_eq!(won.len(), 1, "round {round}: {results:?}");
            assert_eq!(project.read("notes.txt"), texts[won[0]], "round {round}");
        }
    }

    fn no_setup(_: &Path, _: &Ops) -> Option<String> { None }

    fn editor_save(base: &Path, _: &Ops, _: Option<&str>) -> Result<()> {
        workspace::save_file(base.to_string_lossy().into(), "notes.txt".into(), "editor\n".into(), "start\n".into())
    }

    // R2: the editor's save and the assistant's write race on one file from the same text.
    #[test]
    fn an_editor_save_and_an_assistant_write_never_both_land() {
        race("race-write", no_setup, editor_save, |base, _, _| write_local(base, "notes.txt", "assistant\n".into(), Some("start\n".into())), ["editor\n", "assistant\n"]);
    }

    // R3: the editor's save races an approved assistant change prepared against the same text.
    #[test]
    fn an_editor_save_and_an_approved_change_never_both_land() {
        fn key(base: &Path) -> String { format!("local:{}", base.display()) }
        // Approved against "start\n", before the race begins.
        fn prepared(base: &Path, ops: &Ops) -> Option<String> {
            prepare_local(ops, base, key(base), "write", "notes.txt", &payload_write("approved\n"), Instant::now()).unwrap().id
        }
        fn approved(base: &Path, ops: &Ops, id: Option<&str>) -> Result<()> {
            commit_local(ops, base, &key(base), id.unwrap(), Instant::now()).map(|_| ())
        }
        let project = Project::new("race-commit-check");
        project.file("notes.txt", "start\n");
        let ops = Ops::default();
        // On its own, an approved change still lands: commit_local takes the lock once, and
        // run_write uses it without asking again.
        let id = prepared(&project.base(), &ops);
        approved(&project.base(), &ops, id.as_deref()).unwrap();
        assert_eq!(project.read("notes.txt"), "approved\n");
        race("race-commit", prepared, editor_save, approved, ["editor\n", "approved\n"]);
    }

    #[test]
    fn an_assistant_write_waits_while_a_save_holds_the_lock() {
        let project = Project::new("waits");
        project.file("notes.txt", "start\n");
        let base = project.base();
        let entered = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let writer = write_lock::with_project_writes(|_| {
                let writer = scope.spawn(|| {
                    let result = write_local(&base, "notes.txt", "assistant\n".into(), Some("start\n".into()));
                    entered.store(true, std::sync::atomic::Ordering::SeqCst);
                    result
                });
                std::thread::sleep(std::time::Duration::from_millis(100));
                assert!(!entered.load(std::sync::atomic::Ordering::SeqCst), "the write ran while the lock was held");
                fs::write(project.path("notes.txt"), "someone else\n").unwrap();
                Ok(writer)
            })
            .unwrap();
            assert_eq!(writer.join().unwrap().unwrap_err(), DISK_CHANGED, "it saw the change made while it waited");
        });
        assert_eq!(project.read("notes.txt"), "someone else\n");
    }

    #[test]
    fn an_assistant_write_does_not_bring_back_a_deleted_file() {
        let project = Project::new("deleted");
        let base = project.base();
        assert_eq!(write_local(&base, "notes.txt", "changed\n".into(), Some("start\n".into())).unwrap_err(), DISK_DELETED);
        assert!(!project.path("notes.txt").exists());
        write_local(&base, "notes.txt", "new\n".into(), Some(String::new())).unwrap();
        assert_eq!(project.read("notes.txt"), "new\n");
    }
}
