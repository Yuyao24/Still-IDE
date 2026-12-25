//! Local history: a copy of a file each time it's saved, kept for a week, so an earlier
//! version can be restored even without Git. Stored in Still's own data folder, never in
//! the project. Also the Git history pieces the editor shows: blame and a file's commits.
use crate::{
    git::{background_git, background_git_reading_files},
    quarantine, sensitive,
    encoding,
    workspace::{err, folder, relative, root, Result},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

const KEEP_DAYS: u64 = 7;
const KEEP_PER_FILE: usize = 100;
/// In each file's history folder: the project folder and the file's path (in folders older versions of
/// Still made, every path saved into it: see `mangle`).
pub(crate) const META: &str = "meta.json";
/// In the history folder of a path whose file was deleted: a `Note`.
const DELETED: &str = "deleted";

/// The name of a project's history folder: a hash of the project folder as the editor wrote it.
pub(crate) fn hash_root(root_path: &str) -> String {
    let mut hasher = DefaultHasher::new();
    root_path.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// The name older versions of Still gave a file's history folder: its project-relative path with
/// characters other than ASCII letters, digits, `.`, `-` and `_` turned into `~`. Different files can
/// share one (`a/b.env` and `a~b.env`, `报告甲.md` and `报告乙.md`), so nothing new is saved there.
pub(crate) fn mangle(path: &str) -> String {
    path.chars().map(|char| if char.is_ascii_alphanumeric() || char == '.' || char == '-' || char == '_' { char } else { '~' }).collect()
}

/// The name of a file's history folder: the end of its mangled path, to be readable, then `@` (which
/// `mangle` never leaves in a name) and a hash of the exact path, so no two files share one.
pub(crate) fn key(path: &str) -> String {
    let name = mangle(path);
    let digest = ring::digest::digest(&ring::digest::SHA256, path.as_bytes());
    let hash: String = digest.as_ref()[..16].iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}@{hash}", &name[name.len().saturating_sub(80)..])
}

fn base(app: &AppHandle) -> Result<PathBuf> {
    Ok(app.path().app_data_dir().map_err(err)?.join("history"))
}

/// The history folders of a project, however its path was written: the one new copies go in (no `\\?\` and
/// no slash at the end), then any that older versions of Still made for the path as they were given it.
fn homes(base: &Path, root_path: &str) -> Vec<PathBuf> {
    let mut names = vec![hash_root(&tidy_root(root_path))];
    for variant in quarantine::root_variants(root_path) {
        let name = hash_root(&variant);
        if !names.contains(&name) { names.push(name) }
    }
    names.into_iter().map(|name| base.join(name)).collect()
}

fn tidy_root(root_path: &str) -> String {
    let plain = crate::projects::plain(root_path);
    let trimmed = plain.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() { plain } else { trimmed.to_owned() }
}

/// The path as history names it, so the same file always gets the same folder: `/` between its parts and,
/// where a disk ignores case (Windows, macOS), upper and lower case as they are on disk. A link to a
/// different name keeps its own path.
fn tidy(root_path: &str, path: &str) -> Result<String> {
    let asked = quarantine::rel_text(relative(path)?);
    let on_disk = folder(root_path).ok().and_then(|base| {
        let full = base.join(&asked).canonicalize().ok()?;
        full.strip_prefix(&base).ok().map(quarantine::rel_text)
    });
    Ok(on_disk.filter(|found| found.to_lowercase() == asked.to_lowercase()).unwrap_or(asked))
}

/// Whether Still keeps no history for a file: protected by name, or by where it really leads (a link
/// to `.env`). A check that fails (the project folder is gone, a link leads nowhere) counts as protected.
pub(crate) fn protected(root_path: &str, path: &str) -> bool {
    sensitive::is_sensitive(path) || folder(root_path).and_then(|base| sensitive::check(&base, path)).map(|check| check.sensitive).unwrap_or(true)
}

fn now_ms() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_millis()).unwrap_or_default() }

#[derive(Serialize)]
pub struct Version {
    pub(crate) id: String,
    time: u64,
    size: u64,
}

fn versions(dir: &Path) -> Vec<(u128, PathBuf)> {
    let mut list: Vec<(u128, PathBuf)> = fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "txt"))
        .filter_map(|entry| entry.path().file_stem()?.to_str()?.parse::<u128>().ok().map(|stamp| (stamp, entry.path())))
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list
}

/// Whether a project file other than `path` maps to the older folder name `name` (what's left of it below
/// `dir`, the folder at `at`), ignoring case as some disks do. Only folders whose own names fit are opened.
fn another_fits(dir: &Path, at: &str, name: &str, path: &str) -> bool {
    fs::read_dir(dir).into_iter().flatten().flatten().any(|entry| {
        let file = entry.file_name().to_string_lossy().into_owned();
        let (part, full) = (mangle(&file).to_ascii_lowercase(), format!("{at}{file}"));
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            name.strip_prefix(&part).and_then(|rest| rest.strip_prefix('~')).is_some_and(|rest| another_fits(&entry.path(), &format!("{full}/"), rest, path))
        } else {
            part == name && full != path
        }
    })
}

/// The copies in a file's older, possibly shared folder that are surely its own. When only this path was
/// ever recorded there, that's every copy since the record was made. Copies from before then (Still first
/// kept no record) count only if the path is plain ASCII and no other current file fits the folder:
/// names in other scripts turn into `~` whole, so a deleted file could easily have had the same one.
fn older(dir: &Path, root_path: &str, path: &str) -> Vec<(u128, PathBuf)> {
    let mut list = versions(dir);
    if list.is_empty() { return list }
    let meta = dir.join(META);
    let since = match quarantine::read_meta(dir) {
        Some((_, paths)) if !paths.is_empty() && paths.iter().all(|known| tidy(root_path, known).is_ok_and(|known| known == path)) => {
            // Written once, just before the first copy it covers.
            fs::metadata(&meta).and_then(|meta| meta.modified()).ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map_or(u128::MAX, |time| time.as_millis())
        }
        None if !meta.exists() => u128::MAX,
        _ => return Vec::new(),
    };
    if list.iter().any(|(stamp, _)| *stamp < since) {
        let alone = path.is_ascii() && folder(root_path).is_ok_and(|base| !another_fits(&base, "", &mangle(path).to_ascii_lowercase(), path));
        if !alone { list.retain(|(stamp, _)| *stamp >= since) }
    }
    list
}

/// Every copy of a file (its tidy path), newest first: its own folder's, then those from before each
/// file had its own.
fn copies(base: &Path, root_path: &str, path: &str) -> Vec<(u128, PathBuf)> {
    let mut list = Vec::new();
    for project in homes(base, root_path) {
        list.extend(versions(&project.join(key(path))));
        list.extend(older(&project.join(mangle(path)), root_path, path));
    }
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list
}

/// Held while copies are added or moved, so two saves (or a save and a rename) of a file take turns.
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Makes the folder a file's new copies go in, with its record (its name doesn't give the exact path).
fn make_folder(base: &Path, root_path: &str, path: &str) -> Result<PathBuf> {
    let root = tidy_root(root_path);
    let project = base.join(hash_root(&root));
    let dir = project.join(key(path));
    quarantine::private_dir(base)?;
    quarantine::private_dir(&project)?;
    quarantine::private_dir(&dir)?;
    if quarantine::read_meta(&dir).is_none() {
        let meta = serde_json::json!({ "root": root, "paths": [path] });
        quarantine::write_atomic(&dir.join(META), &dir.join(format!("{META}.partial")), meta.to_string().as_bytes())?;
    }
    Ok(dir)
}

/// Keeps a copy of what was just saved, in owner-only folders and files. Nothing is kept for protected
/// files or for a tab that was ever judged protected (`ever_sensitive`), for files over 2 MB, or when
/// it equals the newest copy. Returns whether a copy was kept.
pub(crate) fn save_in(base: &Path, root_path: &str, path: &str, contents: &str, ever_sensitive: bool) -> Result<bool> {
    let path = &tidy(root_path, path)?;
    if ever_sensitive || protected(root_path, path) || contents.len() > 2 * 1024 * 1024 {
        return Ok(false);
    }
    let _turn = turn();
    let dir = make_folder(base, root_path, path)?;
    let existing = copies(base, root_path, path);
    if let Some((_, newest)) = existing.first() {
        if fs::read_to_string(newest).is_ok_and(|text| text == contents) {
            return Ok(false);
        }
    }
    // Copies are named by the millisecond. Two in the same millisecond (or a clock that went back) take
    // the next free name after the newest, so a copy never replaces another and the newest sorts first.
    let mut stamp = now_ms().max(existing.first().map_or(0, |(newest, _)| newest + 1));
    loop {
        match quarantine::create_private(&dir.join(format!("{stamp}.txt")), contents.as_bytes()) {
            Ok(()) => break,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => stamp += 1,
            Err(error) => return Err(err(error)),
        }
    }
    let cutoff = now_ms().saturating_sub(Duration::from_secs(KEEP_DAYS * 86_400).as_millis());
    for (index, (stamp, file)) in copies(base, root_path, path).into_iter().enumerate() {
        if index >= KEEP_PER_FILE || stamp < cutoff {
            let _ = fs::remove_file(file);
        }
    }
    // Older copies that may be another file's aren't offered, but still go after a week.
    let shared = homes(base, root_path).into_iter().flat_map(|project| versions(&project.join(mangle(path))));
    for (_, file) in shared.filter(|(stamp, _)| *stamp < cutoff) {
        let _ = fs::remove_file(file);
    }
    Ok(true)
}

/// Every path with a record of its own at `from` or below it (a renamed folder), as history names them now.
fn recorded(base: &Path, root_path: &str, from: &str) -> Vec<String> {
    let below = format!("{from}/");
    let mut list = vec![from.to_owned()];
    for folder in homes(base, root_path).iter().filter_map(|project| fs::read_dir(project).ok()).flatten().flatten() {
        for path in quarantine::read_meta(&folder.path()).map(|(_, paths)| paths).unwrap_or_default() {
            if !path.to_lowercase().starts_with(&below.to_lowercase()) { continue }
            let Ok(path) = tidy(root_path, &path) else { continue };
            if path.starts_with(&below) && !list.contains(&path) { list.push(path) }
        }
    }
    list
}

/// Which of the copies at a path belong to a file that's no longer there.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Note {
    /// When it was deleted in Still, in milliseconds; None when that isn't known.
    at: Option<u64>,
    copies: Vec<u64>,
    /// Whether its lines ended in CRLF (copies always hold LF).
    crlf: bool,
    /// Copies of files since renamed to a protected name. They're never listed as a deleted file's.
    away: Vec<Away>,
}

/// The copies of a file that now has the protected name `to`.
#[derive(Clone, Serialize, Deserialize)]
struct Away { to: String, copies: Vec<u64> }

impl Note {
    fn hidden(&self) -> Vec<u64> { self.away.iter().flat_map(|away| away.copies.iter().copied()).collect() }
}

fn note(base: &Path, root_path: &str, path: &str) -> Note {
    homes(base, root_path).iter().find_map(|home| serde_json::from_str(&fs::read_to_string(home.join(key(path)).join(DELETED)).ok()?).ok()).unwrap_or_default()
}

fn write_note(base: &Path, root_path: &str, path: &str, note: &Note) -> Result<()> {
    for home in homes(base, root_path) { let _ = fs::remove_file(home.join(key(path)).join(DELETED)); }
    if note.copies.is_empty() && note.away.is_empty() { return Ok(()) }
    quarantine::write_private(&make_folder(base, root_path, path)?.join(DELETED), &serde_json::to_vec(note).map_err(err)?, false).map_err(err)
}

/// Whether the file now at `path` is the deleted one back again (from Git, say).
fn returned(root_path: &str, path: &str, versions: &[(u128, PathBuf)]) -> bool {
    folder(root_path).is_ok_and(|root| encoding::read(&root.join(path)).is_some_and(|now| holds(versions, &now)))
}

/// Whether `now` is the text of the last version, or of any other that isn't empty.
fn holds(versions: &[(u128, PathBuf)], now: &str) -> bool {
    let now = plain(now);
    versions.iter().enumerate().any(|(index, (_, file))| (index == 0 || !now.is_empty()) && fs::read_to_string(file).is_ok_and(|text| plain(&text) == now))
}

/// Before a save over `previous`: when that was a deleted file's text, the file came back and is being
/// edited on, so its copies are no longer a deleted file's.
pub(crate) fn resume(base: &Path, root_path: &str, path: &str, previous: &str) -> Result<()> {
    let _turn = turn();
    let path = &tidy(root_path, path)?;
    let note = note(base, root_path, path);
    if note.copies.is_empty() { return Ok(()) }
    let mut ended = copies(base, root_path, path);
    keep(&mut ended, &note.copies, true);
    keep(&mut ended, &note.hidden(), false);
    if holds(&ended, previous) { write_note(base, root_path, path, &Note { away: note.away, ..Note::default() })? }
    Ok(())
}

fn keep(list: &mut Vec<(u128, PathBuf)>, stamps: &[u64], listed: bool) { list.retain(|(stamp, _)| stamps.contains(&(*stamp as u64)) == listed) }
fn stamps(list: &[(u128, PathBuf)]) -> Vec<u64> { list.iter().map(|(stamp, _)| *stamp as u64).collect() }

/// Renames or moves a project file or folder with `rename`, and its history with it. A file that is
/// protected under its old or its new name leaves its history behind: copies an older Still made of a
/// protected file must stay where nothing offers them and the clean-up finds them. Copies of a deleted
/// file that had the old or the new name stay its own. Trouble with the history never stops the
/// rename: copies that couldn't be moved stay under the old path.
pub(crate) fn rename_in(base: &Path, root_path: &str, from: &str, to: &str, rename: impl FnOnce() -> Result<()>) -> Result<()> {
    let _turn = turn();
    // Whose the older copies are, and what's protected, depend on what's in the project now.
    let from = tidy(root_path, from)?;
    let found: Vec<_> = recorded(base, root_path, &from).into_iter()
        .filter(|path| !protected(root_path, path))
        .map(|path| {
            let mut list = copies(base, root_path, &path);
            let mut note = note(base, root_path, &path);
            keep(&mut list, &note.hidden(), false);
            // The file itself leaves behind what a deleted one of its name had. In a renamed folder all goes along.
            if path == from {
                let mut ended = list.clone();
                keep(&mut ended, &note.copies, true);
                if !ended.is_empty() && !returned(root_path, &path, &ended) { keep(&mut list, &note.copies, false) }
                note = Note::default();
            }
            let new = tidy(root_path, &format!("{to}{}", &path[from.len()..]));
            let there = new.as_ref().ok().filter(|new| **new != path).map(|new| copies(base, root_path, new)).unwrap_or_default();
            (path, list, note, there)
        })
        .filter(|(_, list, ..)| !list.is_empty()).collect();
    rename()?;
    for (path, list, note, there) in found {
        let _ = carry(base, root_path, &path, &format!("{to}{}", &path[from.len()..]), list, note, there);
    }
    // A file back from a protected name has its copies again.
    let to = tidy(root_path, to)?;
    for path in recorded(base, root_path, &to) {
        let (mut note, was) = (note(base, root_path, &path), format!("{from}{}", &path[to.len()..]));
        let away = note.away.len();
        note.away.retain(|away| away.to != was);
        if note.away.len() < away && !protected(root_path, &path) { let _ = write_note(base, root_path, &path, &note); }
    }
    Ok(())
}

/// Moves a file's copies to its new path's folder, with its note, beside any kept for a file that was
/// `there` before.
fn carry(base: &Path, root_path: &str, old: &str, new: &str, list: Vec<(u128, PathBuf)>, moving: Note, mut there: Vec<(u128, PathBuf)>) -> Result<()> {
    if protected(root_path, new) {
        let mut left = note(base, root_path, old);
        left.away.push(Away { to: tidy(root_path, new)?, copies: stamps(&list) });
        return write_note(base, root_path, old, &left);
    }
    let new = &tidy(root_path, new)?;
    let dir = make_folder(base, root_path, new)?;
    let mut kept = note(base, root_path, new);
    keep(&mut there, &kept.hidden(), false);
    let before = stamps(&there);
    if before.iter().any(|stamp| !kept.copies.contains(stamp)) { (kept.at, kept.crlf) = (None, false) }
    kept.copies = before;
    if !moving.copies.is_empty() { (kept.at, kept.crlf) = (moving.at, moving.crlf) }
    let mut free = 0;
    let moves: Vec<_> = list.into_iter().rev().map(|(old, file)| {
        let mut stamp = old.max(free);
        while dir.join(format!("{stamp}.txt")).exists() { stamp += 1 }
        free = stamp + 1;
        if moving.copies.contains(&(old as u64)) { kept.copies.push(stamp as u64) }
        (file, dir.join(format!("{stamp}.txt")))
    }).collect();
    // The note first: without it, nothing moves, so nothing gets mixed.
    write_note(base, root_path, new, &kept)?;
    for (file, copy) in moves { fs::rename(file, copy).map_err(err)?; }
    for left in homes(base, root_path).into_iter().map(|project| project.join(key(old))).filter(|left| *left != dir && versions(left).is_empty()) {
        for name in [META, DELETED] { let _ = fs::remove_file(left.join(name)); }
        let _ = fs::remove_dir(left);
    }
    Ok(())
}

/// `rename_in` for the app. While old copies are being cleaned up for too long, only the file is renamed.
pub(crate) fn renaming(app: &AppHandle, root_path: &str, from: &str, to: &str, rename: impl FnOnce() -> Result<()>) -> Result<()> {
    let gate = quarantine::gate(app);
    let guard = gate.shared();
    match base(app) {
        Ok(base) if guard.is_ok() => rename_in(&base, root_path, from, to, rename),
        _ => rename(),
    }
}

/// Deletes a project file or folder with `delete`, and notes when in the history of each file in it.
/// Trouble with the note never stops the deletion.
pub(crate) fn delete_in(base: &Path, root_path: &str, path: &str, delete: impl FnOnce() -> Result<()>) -> Result<()> {
    // Not while deleting: the trash can be slow, and saves would wait.
    let turned = turn();
    let path = tidy(root_path, path)?;
    let project = root(root_path)?;
    let found: Vec<(String, Note)> = recorded(base, root_path, &path).into_iter()
        .filter(|path| !protected(root_path, path) && fs::symlink_metadata(project.join(path)).is_ok())
        .map(|path| {
            let note = note(base, root_path, &path);
            let mut list = copies(base, root_path, &path);
            keep(&mut list, &note.hidden(), false);
            let crlf = !list.is_empty() && encoding::read(&project.join(&path)).is_some_and(|text| text.contains("\r\n"));
            (path, Note { at: None, copies: stamps(&list), crlf, away: note.away })
        }).filter(|(_, note)| !note.copies.is_empty()).collect();
    drop(turned);
    delete()?;
    let _turn = turn();
    for (path, note) in found {
        let _ = write_note(base, root_path, &path, &Note { at: Some(now_ms() as u64), ..note });
    }
    Ok(())
}

/// `delete_in` for the app (see `renaming`).
pub(crate) fn deleting(app: &AppHandle, root_path: &str, path: &str, delete: impl FnOnce() -> Result<()>) -> Result<()> {
    let gate = quarantine::gate(app);
    let guard = gate.shared();
    match base(app) {
        Ok(base) if guard.is_ok() => delete_in(&base, root_path, path, delete),
        _ => delete(),
    }
}

/// A deleted file that has saved copies.
#[derive(Serialize)]
pub struct Deleted {
    pub(crate) path: String,
    /// When it was deleted in Still; None when it went some other way (a terminal, another branch).
    pub(crate) deleted: Option<u64>,
    pub(crate) versions: Vec<Version>,
}

/// The project's deleted files with copies from the last week, or deleted in Still in that time; the
/// latest first. A file deleted in Still stays listed when a newer one has its name, with the versions
/// from before; not when that is the same file brought back some other way. Never protected files.
pub(crate) fn deleted_in(base: &Path, root_path: &str) -> Result<Vec<Deleted>> {
    let project = root(root_path)?;
    let cutoff = now_ms().saturating_sub(Duration::from_secs(KEEP_DAYS * 86_400).as_millis());
    let mut seen = std::collections::HashSet::new();
    let mut list = Vec::new();
    for folder in homes(base, root_path).iter().filter_map(|home| fs::read_dir(home).ok()).flatten().flatten() {
        for path in quarantine::read_meta(&folder.path()).map(|(_, paths)| paths).unwrap_or_default() {
            let Ok(path) = tidy(root_path, &path) else { continue };
            if !seen.insert(path.clone()) || protected(root_path, &path) { continue }
            let note = note(base, root_path, &path);
            let mut versions = copies(base, root_path, &path);
            keep(&mut versions, &note.hidden(), false);
            let deleted = match fs::symlink_metadata(project.join(&path)) {
                // Newer copies than the note's are of a file that went some other way.
                Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
                    note.at.filter(|_| stamps(&versions).iter().all(|stamp| note.copies.contains(stamp))),
                // One that can't be looked at isn't called deleted.
                Err(_) => continue,
                Ok(_) => {
                    keep(&mut versions, &note.copies, true);
                    if versions.is_empty() || returned(root_path, &path, &versions) { continue }
                    note.at
                }
            };
            let Some(newest) = versions.first().map(|(stamp, _)| *stamp as u64) else { continue };
            if u128::from(deleted.unwrap_or(newest)) < cutoff { continue }
            list.push(Deleted { path, deleted, versions: described(versions) });
        }
    }
    list.sort_by_key(|file| std::cmp::Reverse(file.deleted.unwrap_or(file.versions[0].time)));
    Ok(list)
}

/// Text as the editor holds it, whatever its line endings on disk.
fn plain(text: &str) -> String { text.replace("\r\n", "\n").replace('\r', "\n") }

/// Puts version `id` of `path` back as the file `to`, making its folders again. Returns false, changing
/// nothing, when `to` is taken; with `replace`, its text is kept in its own history first, or it stays.
pub(crate) fn restore_in(base: &Path, root_path: &str, path: &str, id: &str, to: &str, replace: bool, ever_sensitive: bool) -> Result<bool> {
    let text = read_in(base, root_path, path, id)?;
    let was = note(base, root_path, &tidy(root_path, path)?);
    let crlf = was.crlf && was.copies.iter().any(|stamp| stamp.to_string() == id);
    crate::write_lock::with_project_writes(|held| {
        let full = root(root_path)?.join(relative(to)?);
        if fs::symlink_metadata(&full).is_ok() {
            if !replace { return Ok(false) }
            if full.is_dir() { return Err("A folder has this name now. Restore the file under another name.".into()) }
            let to = &tidy(root_path, to)?;
            let current = plain(&encoding::decode(fs::read(crate::workspace::resolve(&root(root_path)?, to)?).map_err(err)?)?.0);
            save_in(base, root_path, to, &current, ever_sensitive)?;
            let kept = !ever_sensitive && copies(base, root_path, to).first().is_some_and(|(_, file)| fs::read_to_string(file).is_ok_and(|kept| plain(&kept) == current));
            if !kept { return Err("The file there now can't be kept in local history, so it wasn't replaced.".into()) }
            crate::workspace::save_locked(held, root_path, to, text.clone(), &current)?;
        } else {
            crate::workspace::create_file(root_path.into(), to.into())?;
            if let Err(error) = crate::workspace::save_locked(held, root_path, to, if crlf { text.replace('\n', "\r\n") } else { text.clone() }, "") {
                let _ = fs::remove_file(&full);
                return Err(error);
            }
        }
        Ok(true)
    }).inspect(|done| {
        if !done { return }
        // The file is back: its latest version is this one, and it's no longer deleted.
        let _ = save_in(base, root_path, to, &text, ever_sensitive);
        if let (Ok(path), Ok(to)) = (tidy(root_path, path), tidy(root_path, to)) {
            let _turn = turn();
            if path == to { let _ = write_note(base, root_path, &path, &Note { away: note(base, root_path, &path).away, ..Note::default() }); }
        }
    })
}

fn described(copies: Vec<(u128, PathBuf)>) -> Vec<Version> {
    copies.into_iter().map(|(stamp, file)| Version {
        id: stamp.to_string(), time: stamp as u64, size: fs::metadata(&file).map(|meta| meta.len()).unwrap_or(0),
    }).collect()
}

/// The saved copies of a file, newest first; none for protected files.
pub(crate) fn list_in(base: &Path, root_path: &str, path: &str) -> Result<Vec<Version>> {
    if protected(root_path, path) { return Ok(Vec::new()) }
    Ok(described(copies(base, root_path, &tidy(root_path, path)?)))
}

pub(crate) fn read_in(base: &Path, root_path: &str, path: &str, id: &str) -> Result<String> {
    if id.is_empty() || !id.chars().all(|char| char.is_ascii_digit()) {
        return Err("Unknown version.".into());
    }
    if protected(root_path, path) { return Err("This file may hold secrets, so Still keeps no local history for it.".into()) }
    let copy = copies(base, root_path, &tidy(root_path, path)?).into_iter().find(|(stamp, _)| stamp.to_string() == id);
    fs::read_to_string(copy.ok_or("Unknown version.")?.1).map_err(err)
}

/// Keeps a copy of what was just saved (see `save_in`). Waits while old copies are being cleaned up.
#[tauri::command]
pub async fn history_save(app: AppHandle, root_path: String, path: String, contents: String, ever_sensitive: Option<bool>, previous: Option<String>) -> Result<bool> {
    let (base, gate) = (base(&app)?, quarantine::gate(&app));
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = gate.shared()?;
        if let Some(previous) = previous { let _ = resume(&base, &root_path, &path, &previous); }
        // Unknown counts as protected.
        save_in(&base, &root_path, &path, &contents, ever_sensitive != Some(false))
    }).await.map_err(err)?
}

#[tauri::command]
pub async fn history_list(app: AppHandle, root_path: String, path: String) -> Result<Vec<Version>> {
    let (base, gate) = (base(&app)?, quarantine::gate(&app));
    tauri::async_runtime::spawn_blocking(move || { let _guard = gate.shared()?; list_in(&base, &root_path, &path) }).await.map_err(err)?
}

#[tauri::command]
pub async fn history_deleted(app: AppHandle, root_path: String) -> Result<Vec<Deleted>> {
    let (base, gate) = (base(&app)?, quarantine::gate(&app));
    tauri::async_runtime::spawn_blocking(move || { let _guard = gate.shared()?; deleted_in(&base, &root_path) }).await.map_err(err)?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn history_restore(app: AppHandle, root_path: String, path: String, id: String, to: String, replace: bool, ever_sensitive: bool) -> Result<bool> {
    let (base, gate) = (base(&app)?, quarantine::gate(&app));
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = gate.shared()?;
        restore_in(&base, &root_path, &path, &id, &to, replace, ever_sensitive)
    }).await.map_err(err)?
}

#[tauri::command]
pub async fn history_read(app: AppHandle, root_path: String, path: String, id: String) -> Result<String> {
    let (base, gate) = (base(&app)?, quarantine::gate(&app));
    tauri::async_runtime::spawn_blocking(move || { let _guard = gate.shared()?; read_in(&base, &root_path, &path, &id) }).await.map_err(err)?
}

// ---- Git: blame and a file's commits ----

#[derive(Serialize)]
pub struct BlameLine {
    line: u32,
    hash: String,
    author: String,
    time: u64,
    summary: String,
}

/// Who last changed each line, and when (uncommitted lines have an all-zero hash).
#[tauri::command]
pub async fn git_blame(root_path: String, path: String, contents: Option<String>) -> Result<Vec<BlameLine>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        relative(&path)?;
        let mut cmd = background_git_reading_files(&cwd, false)?;
        cmd.args(["blame", "--porcelain", "--no-textconv"]);
        // Blame the text in the editor (unsaved edits show as not committed yet).
        if contents.is_some() { cmd.args(["--contents", "-"]); }
        cmd.args(["--", &path]);
        let output = if let Some(text) = contents {
            use std::io::Write;
            let mut child = cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().map_err(err)?;
            if let Some(mut stdin) = child.stdin.take() { let _ = stdin.write_all(text.as_bytes()); }
            child.wait_with_output().map_err(err)?
        } else {
            cmd.output().map_err(err)?
        };
        if !output.status.success() {
            return Ok(Vec::new());
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut commits: std::collections::HashMap<String, (String, u64, String)> = Default::default();
        let mut lines = Vec::new();
        let mut current: Option<(String, u32)> = None;
        for line in text.lines() {
            if let Some(code) = line.strip_prefix('\t') {
                let _ = code;
                if let Some((hash, number)) = current.take() {
                    let (author, time, summary) = commits.get(&hash).cloned().unwrap_or_default();
                    lines.push(BlameLine { line: number, hash, author, time, summary });
                }
                continue;
            }
            let mut parts = line.splitn(2, ' ');
            let first = parts.next().unwrap_or("");
            let rest = parts.next().unwrap_or("");
            if first.len() == 40 && first.chars().all(|char| char.is_ascii_hexdigit()) {
                let number = rest.split(' ').nth(1).and_then(|value| value.parse().ok()).unwrap_or(0);
                commits.entry(first.to_owned()).or_default();
                current = Some((first.to_owned(), number));
            } else if let Some((hash, _)) = &current {
                let entry = commits.entry(hash.clone()).or_default();
                match first {
                    "author" => entry.0 = rest.to_owned(),
                    "author-time" => entry.1 = rest.parse().unwrap_or(0),
                    "summary" => entry.2 = rest.to_owned(),
                    _ => {}
                }
            }
        }
        Ok(lines)
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
pub struct FileCommit {
    hash: String,
    subject: String,
    author: String,
    time: u64,
    path: String,
}

/// The commits that changed one file, newest first (following renames).
#[tauri::command]
pub async fn git_file_log(root_path: String, path: String) -> Result<Vec<FileCommit>> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        relative(&path)?;
        let output = background_git(&cwd).args(["log", "--follow", "-n", "300", "--name-only", "--format=%x1e%H%x1f%s%x1f%an%x1f%at", "--", &path]).output().map_err(err)?;
        if !output.status.success() {
            return Ok(Vec::new());
        }
        let prefix = background_git(&cwd).args(["rev-parse", "--show-prefix"]).output().ok().map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned()).unwrap_or_default();
        Ok(String::from_utf8_lossy(&output.stdout).split('\u{1e}').filter(|chunk| !chunk.trim().is_empty()).filter_map(|chunk| {
            let mut lines = chunk.trim().lines();
            let mut fields = lines.next()?.split('\u{1f}');
            let (hash, subject, author, time) = (fields.next()?.to_owned(), fields.next()?.to_owned(), fields.next()?.to_owned(), fields.next()?.parse().unwrap_or(0));
            // The file's name in that commit (it may have been renamed since).
            let named = lines.find(|line| !line.trim().is_empty()).map(|line| line.trim().strip_prefix(&prefix).unwrap_or(line.trim()).to_owned()).unwrap_or_else(|| path.clone());
            Some(FileCommit { hash, subject, author, time, path: named })
        }).collect())
    })
    .await
    .map_err(err)?
}

/// The file as it was at a commit (empty when it didn't exist there).
#[tauri::command]
pub async fn git_show_at(root_path: String, rev: String, path: String) -> Result<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        relative(&path)?;
        if rev.starts_with('-') || rev.chars().any(char::is_whitespace) {
            return Err("Unknown commit.".into());
        }
        let prefix = background_git(&cwd).args(["rev-parse", "--show-prefix"]).output().ok().map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned()).unwrap_or_default();
        let output = background_git(&cwd).args(["cat-file", "blob", &format!("{rev}:{prefix}{path}")]).output().map_err(err)?;
        Ok(if output.status.success() { encoding::decode(output.stdout).map_err(|_| "This version of the file isn't text.".to_string())?.0.replace("\r\n", "\n") } else { String::new() })
    })
    .await
    .map_err(err)?
}
