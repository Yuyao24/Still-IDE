//! Things kept outside projects: unsaved edits (so closing Still, or a crash, loses nothing), the
//! folder or file Still was started with (`still .`), settings files, and the `still` command.
use crate::{quarantine, sensitive, workspace::{err, Result}};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, Manager, State};

/// The file name for a project's unsaved edits (`key` is `remote|root`, with no remote for local projects).
pub(crate) fn backup_name(key: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    format!("{:016x}.json", hasher.finish())
}

fn backup_dir(app: &AppHandle) -> Result<PathBuf> {
    Ok(app.path().app_data_dir().map_err(err)?.join("backups"))
}

/// How the entries of a backup can be judged.
#[derive(Clone, Copy)]
pub(crate) enum Base<'a> {
    /// A remote project, or a backup Still can't tie to a project: by name and `everSensitive` only.
    Remote,
    /// A local project whose folder was found: also by where each file really leads.
    Local(&'a Path),
    /// A local project whose folder can't be found right now (an unplugged drive, a dropped share).
    Unavailable,
}

/// What may happen to one backup entry.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Verdict {
    /// Checked and ordinary: kept and restored.
    Keep,
    /// Couldn't be checked (project folder unavailable, a check that failed, or an entry from a released
    /// version on a remote project): kept, but restored only after a successful check by Rust.
    Unverified,
    /// May hold secrets: never kept.
    Protected,
    /// Not a readable entry: never kept.
    Malformed,
}

pub(crate) fn verdict(base: Base, entry: &serde_json::Value) -> Verdict {
    let Some(path) = entry.get("path").and_then(|value| value.as_str()) else { return Verdict::Malformed };
    if !entry.get("contents").is_some_and(|value| value.is_string()) || crate::workspace::relative(path).is_err() { return Verdict::Malformed }
    // Released versions don't write the flag: missing means unknown, decided by the checks below.
    let flag = entry.get("everSensitive").and_then(|value| value.as_bool());
    if flag == Some(true) || sensitive::is_sensitive(path) { return Verdict::Protected }
    match base {
        Base::Local(base) => match sensitive::check(base, path) {
            Ok(check) if check.sensitive => Verdict::Protected,
            Ok(_) => Verdict::Keep,
            Err(_) => Verdict::Unverified,
        },
        Base::Remote if flag == Some(false) => Verdict::Keep,
        Base::Remote | Base::Unavailable => Verdict::Unverified,
    }
}

/// One entry that wasn't kept, and why ("protected" or "unreadable").
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Dropped {
    pub path: String,
    pub reason: &'static str,
}

/// The verdicts for a list of entries: indexes kept (checked or not), the unverified ones among them,
/// and the dropped entries.
pub(crate) struct Judged {
    pub keep: Vec<usize>,
    pub unverified: Vec<usize>,
    pub dropped: Vec<Dropped>,
}

pub(crate) fn judge(base: Base, entries: &[serde_json::Value]) -> Judged {
    let mut judged = Judged { keep: Vec::new(), unverified: Vec::new(), dropped: Vec::new() };
    for (index, entry) in entries.iter().enumerate() {
        let path = || entry.get("path").and_then(|value| value.as_str()).unwrap_or("(unreadable entry)").to_owned();
        match verdict(base, entry) {
            Verdict::Keep => judged.keep.push(index),
            Verdict::Unverified => { judged.keep.push(index); judged.unverified.push(index) }
            Verdict::Protected => judged.dropped.push(Dropped { path: path(), reason: "protected" }),
            Verdict::Malformed => judged.dropped.push(Dropped { path: path(), reason: "unreadable" }),
        }
    }
    judged
}

/// How a backup key's entries are judged: `|root` is a local project (found or not), anything else remote.
pub(crate) fn base_for(key: &str) -> (Option<PathBuf>, bool) {
    match key.split_once('|') {
        Some(("", local)) => (crate::workspace::folder(local).ok(), true),
        _ => (None, false),
    }
}

fn base_of(found: &(Option<PathBuf>, bool)) -> Base<'_> {
    match found {
        (Some(path), true) => Base::Local(path),
        (None, true) => Base::Unavailable,
        _ => Base::Remote,
    }
}

fn read_list(file: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// What `backup_write` reports: entries not kept (with the reason) and paths kept unchecked.
#[derive(Serialize, Debug, Default)]
pub(crate) struct WriteReport {
    pub dropped: Vec<Dropped>,
    pub unverified: Vec<String>,
}

/// Replaces a project's backup with the entries that may be kept (owner-only file, written whole).
///
/// Unverified entries already in the backup are never lost by a write: one whose path isn't in the new
/// list is carried forward until a check settles it (it turns out protected, it's checked and ordinary,
/// or the editor reports it `settled` after Rust checked it on restore). Data that isn't a JSON list
/// writes nothing.
pub(crate) fn write_in(dir: &Path, key: &str, entries: &str, settled: &[String]) -> Result<WriteReport> {
    let file = dir.join(backup_name(key));
    let list: Vec<serde_json::Value> = if entries.trim().is_empty() { Vec::new() } else {
        serde_json::from_str(entries).map_err(|_| "Still couldn't read the unsaved changes to keep, so it kept none.".to_owned())?
    };
    let found = base_for(key);
    let base = base_of(&found);
    let judged = judge(base, &list);
    let mut kept: Vec<&serde_json::Value> = judged.keep.iter().map(|index| &list[*index]).collect();
    let mut report = WriteReport { dropped: judged.dropped, unverified: judged.unverified.iter().filter_map(|index| list[*index]["path"].as_str().map(String::from)).collect() };
    let old = read_list(&file);
    let carried: Vec<&serde_json::Value> = old.iter().filter(|entry| {
        let path = entry.get("path").and_then(|value| value.as_str()).unwrap_or_default();
        !list.iter().any(|new| new.get("path").and_then(|value| value.as_str()) == Some(path))
            && !settled.iter().any(|done| done == path)
            && verdict(base, entry) == Verdict::Unverified
    }).collect();
    report.unverified.extend(carried.iter().filter_map(|entry| entry["path"].as_str().map(String::from)));
    kept.extend(carried);
    if kept.is_empty() {
        if std::fs::symlink_metadata(&file).is_ok() { std::fs::remove_file(&file).map_err(err)?; }
        return Ok(report);
    }
    quarantine::private_dir(dir)?;
    // Written beside it, then moved into place, so a crash mid-write never leaves half a file.
    quarantine::write_atomic(&file, &file.with_extension("json.partial"), &serde_json::to_vec(&kept).map_err(err)?)?;
    Ok(report)
}

/// The entries of a project's backup that may be restored, checked now ("[]" when none or unreadable).
/// Entries that couldn't be checked come back marked `"unverified": true`; the editor restores those only
/// after Rust's own check of the file succeeds, and otherwise leaves them in the backup.
pub(crate) fn read_in(dir: &Path, key: &str) -> String {
    let list = read_list(&dir.join(backup_name(key)));
    let found = base_for(key);
    let judged = judge(base_of(&found), &list);
    let out: Vec<serde_json::Value> = judged.keep.iter().map(|index| {
        let mut entry = list[*index].clone();
        if let Some(object) = entry.as_object_mut() {
            object.remove("unverified");
            if judged.unverified.contains(index) { object.insert("unverified".into(), true.into()); }
        }
        entry
    }).collect();
    serde_json::to_string(&out).unwrap_or_else(|_| "[]".into())
}

/// Replaces the unsaved edits kept for a project (a JSON list); an empty list removes them. Edits of
/// protected files aren't kept, and edits that can't be checked are kept unverified: both are reported
/// so the window can say which. `settled` names unverified entries the editor has dealt with after a
/// check by Rust (restored, or found protected), so they aren't carried forward.
#[tauri::command]
pub async fn backup_write(app: AppHandle, key: String, entries: String, settled: Option<Vec<String>>) -> Result<WriteReport> {
    let (dir, gate) = (backup_dir(&app)?, quarantine::gate(&app));
    tauri::async_runtime::spawn_blocking(move || { let _guard = gate.shared()?; write_in(&dir, &key, &entries, &settled.unwrap_or_default()) }).await.map_err(err)?
}

/// Removes a project's backup completely, unverified entries included: used when a project is forgotten
/// (a new project in the same place must not get the old one's edits).
#[tauri::command]
pub async fn backup_forget(app: AppHandle, key: String) -> Result<()> {
    let (dir, gate) = (backup_dir(&app)?, quarantine::gate(&app));
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = gate.shared()?;
        let file = dir.join(backup_name(&key));
        if std::fs::symlink_metadata(&file).is_ok() { std::fs::remove_file(&file).map_err(err)?; }
        Ok(())
    }).await.map_err(err)?
}

/// The unsaved edits kept for a project, as the JSON list written above ("[]" when none).
#[tauri::command]
pub async fn backup_read(app: AppHandle, key: String) -> Result<String> {
    let (dir, gate) = (backup_dir(&app)?, quarantine::gate(&app));
    tauri::async_runtime::spawn_blocking(move || { let _guard = gate.shared()?; Ok(read_in(&dir, &key)) }).await.map_err(err)?
}

/// The folder or file Still was started with (`still .`, `still notes.md`, Open with Still).
#[derive(Default)]
pub struct LaunchTarget(pub Mutex<Option<String>>);

/// Reads the first argument that names an existing folder or file, relative to where Still started.
pub fn target_from_args() -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    std::env::args_os().skip(1).map(PathBuf::from).filter(|path| !path.to_string_lossy().starts_with('-')).find_map(|path| {
        let full = if path.is_absolute() { path } else { cwd.join(path) };
        let full = full.canonicalize().ok()?;
        let text = full.to_string_lossy().into_owned();
        // Windows canonical paths start with \\?\; the rest of Still uses plain ones.
        Some(crate::projects::plain(&text))
    })
}

/// Hands the launch target to the page once: `{ path, directory }`, or null.
#[tauri::command]
pub fn launch_target(target: State<LaunchTarget>) -> Result<Option<serde_json::Value>> {
    let Some(path) = target.0.lock().map_err(err)?.take() else { return Ok(None) };
    let directory = Path::new(&path).is_dir();
    Ok(Some(serde_json::json!({ "path": path, "directory": directory })))
}

/// Writes a settings export where the person chose to save it.
#[tauri::command]
pub fn write_text_file(path: String, contents: String) -> Result<()> {
    std::fs::write(path, contents).map_err(err)
}

/// Reads a settings file the person picked.
#[tauri::command]
pub fn read_text_file(path: String) -> Result<String> {
    let size = std::fs::metadata(&path).map_err(err)?.len();
    if size > 8 * 1024 * 1024 { return Err("That file is too large to be a settings file.".into()) }
    std::fs::read_to_string(path).map_err(err)
}

/// The file that starts this copy of Still. In an AppImage that's the .AppImage: the program inside it
/// runs from a folder that exists only while Still is open.
#[cfg(not(windows))]
pub fn launcher() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(err)?;
    Ok(match appimage(&exe, std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR")) { Some(image) => image, None => exe })
}

/// The .AppImage `exe` runs from, if it does. The two variables alone don't say so: a program started
/// from another AppImage's terminal has that one's.
pub fn appimage(exe: &Path, image: Option<std::ffi::OsString>, dir: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let (image, dir) = (PathBuf::from(image?), PathBuf::from(dir?));
    (cfg!(target_os = "linux") && !dir.as_os_str().is_empty() && image.is_absolute() && exe.starts_with(dir)).then_some(image)
}

/// What marks a `still` command as written by Still (uninstall.sh looks for it too).
#[cfg(not(windows))]
const CLI_MARK: &str = "# Opens Still with the given folder or file";

#[cfg(not(windows))]
fn cli_script(program: &Path) -> String {
    format!("#!/bin/sh\n{CLI_MARK} (still . opens this folder).\n{} \"$@\" >/dev/null 2>&1 &\n", shell_words::quote(&program.to_string_lossy()))
}

/// Points a `still` command that Still wrote at this copy, when the program it names is gone (older
/// versions named an AppImage's temporary folder). Any other `still` is left alone.
#[cfg(not(windows))]
fn repair_cli(file: &Path, program: &Path) -> Result<()> {
    let Ok(script) = std::fs::read_to_string(file) else { return Ok(()) };
    if !script.contains(CLI_MARK) { return Ok(()) }
    let named = script.lines().find(|line| !line.starts_with('#')).and_then(|line| shell_words::split(line).ok()).and_then(|words| words.into_iter().next());
    let temporary = named.as_deref().is_some_and(|named| named.contains("/.mount_"));
    if named.is_some_and(|named| !temporary && Path::new(&named).exists()) { return Ok(()) }
    std::fs::write(file, cli_script(program)).map_err(err)
}

/// Adds a `still` command to the terminal: `still .` opens the current folder.
#[tauri::command]
pub fn install_cli() -> Result<String> {
    #[cfg(windows)]
    {
        // This folder is on every user's PATH (it holds app execution aliases), so nothing else changes.
        let file = windows_command(true)?;
        Ok(format!("Added the still command ({}). Type still . in a terminal to open the folder you're in.", file.to_string_lossy()))
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let home = std::env::var("HOME").map_err(err)?;
        let dir = PathBuf::from(&home).join(".local").join("bin");
        std::fs::create_dir_all(&dir).map_err(err)?;
        let file = dir.join("still");
        std::fs::write(&file, cli_script(&launcher()?)).map_err(err)?;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).map_err(err)?;
        let on_path = std::env::var("PATH").unwrap_or_default().split(':').any(|part| Path::new(part) == dir);
        Ok(if on_path {
            format!("Added the still command ({}). Type still . in a terminal to open the folder you're in.", file.to_string_lossy())
        } else {
            format!("Added the still command ({}). Add {} to your PATH (for example in ~/.profile), then type still . in a terminal.", file.to_string_lossy(), dir.to_string_lossy())
        })
    }
}

/// Adds (or removes) "Open with Still" on folders, and Still in "Open with" for code and text files,
/// in File Explorer (Windows).
#[tauri::command]
pub fn explorer_menu(enable: bool) -> Result<String> {
    #[cfg(windows)]
    {
        windows_registry(enable)?;
        Ok(if enable {
            "Open with Still is in the Explorer menu for folders (on Windows 11, under Show more options), and Still is in Open with for code and text files.".into()
        } else {
            "Removed Still from the Explorer menu and Open with.".into()
        })
    }
    #[cfg(not(windows))]
    {
        let _ = enable;
        Err("This is for File Explorer on Windows.".into())
    }
}

/// File types Still offers itself for in Explorer's Open with.
#[cfg(windows)]
const OPEN_WITH: &[&str] = &[
    "py", "pyi", "pyw", "ipynb", "java", "kt", "kts", "gradle", "js", "mjs", "cjs", "jsx", "ts", "tsx", "json", "jsonc", "md", "markdown", "txt", "log", "csv",
    "html", "htm", "css", "scss", "less", "xml", "svg", "yml", "yaml", "toml", "ini", "cfg", "conf", "env", "sql", "c", "h", "cpp", "hpp", "cc", "cs", "rs", "go",
    "rb", "sh", "bash", "ps1", "tex", "bib", "lua", "php", "swift", "dart", "r",
];

/// Writes (or removes) Still's Explorer entries in one go: a .reg file imported by reg.exe.
#[cfg(windows)]
fn windows_registry(enable: bool) -> Result<()> {
    let exe = std::env::current_exe().map_err(err)?.to_string_lossy().into_owned();
    let exe_name = Path::new(&exe).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "still-ide.exe".into());
    let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    let classes = r"HKEY_CURRENT_USER\Software\Classes";
    let mut reg = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
    let mut key = |name: &str, values: &[(&str, String)]| {
        if enable {
            reg.push_str(&format!("[{classes}\\{name}]\r\n"));
            for (value, data) in values { reg.push_str(&format!("{}={}\r\n", if value.is_empty() { "@".to_owned() } else { format!("\"{value}\"") }, data)); }
        } else {
            reg.push_str(&format!("[-{classes}\\{name}]\r\n"));
        }
        reg.push_str("\r\n");
    };
    let text = |value: &str| format!("\"{}\"", quoted(value));
    let open = |argument: &str| text(&format!("\"{exe}\" \"{argument}\""));
    for (name, argument) in [(r"Directory\shell\Still", "%V"), (r"Directory\Background\shell\Still", "%V")] {
        key(name, &[("", text("Open with Still")), ("Icon", text(&exe))]);
        if enable { key(&format!(r"{name}\command"), &[("", open(argument))]); }
    }
    // A file type entry for Open with, and Still listed under each code and text extension.
    key("Still.Source", &[("", text("Source file"))]);
    if enable {
        key(r"Still.Source\DefaultIcon", &[("", text(&format!("{exe},0")))]);
        key(r"Still.Source\shell\open\command", &[("", open("%1"))]);
    }
    key(&format!(r"Applications\{exe_name}"), &[("FriendlyAppName", text("Still"))]);
    if enable { key(&format!(r"Applications\{exe_name}\shell\open\command"), &[("", open("%1"))]); }
    for extension in OPEN_WITH {
        reg.push_str(&format!("[{classes}\\.{extension}\\OpenWithProgids]\r\n\"Still.Source\"={}\r\n\r\n", if enable { "hex(0):" } else { "-" }));
    }
    // Older versions added "Open with Still" to every file; Open with replaces that.
    reg.push_str(&format!("[-{classes}\\*\\shell\\Still]\r\n\r\n"));
    // reg.exe reads UTF-16 with a byte order mark (so any user name works).
    let mut bytes = vec![0xFF, 0xFE];
    for unit in reg.encode_utf16() { bytes.extend_from_slice(&unit.to_le_bytes()); }
    let file = std::env::temp_dir().join(format!("still-explorer-{}.reg", std::process::id()));
    std::fs::write(&file, bytes).map_err(err)?;
    let status = crate::process::command("reg", Path::new(".")).arg("import").arg(&file).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map_err(err);
    let _ = std::fs::remove_file(&file);
    if status?.success() { Ok(()) } else { Err("Windows did not accept the change to the Explorer menu.".into()) }
}

/// The `still` command for Windows terminals: a small script in a folder that's always on PATH.
#[cfg(windows)]
fn windows_command(enable: bool) -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(err)?.to_string_lossy().into_owned();
    let dir = PathBuf::from(std::env::var("LOCALAPPDATA").map_err(err)?).join("Microsoft").join("WindowsApps");
    let file = dir.join("still.cmd");
    if !enable { if file.exists() { std::fs::remove_file(&file).map_err(err)?; } return Ok(file) }
    std::fs::create_dir_all(&dir).map_err(err)?;
    let script = format!("@echo off\r\nrem Opens Still with a folder or file: still . opens the folder you're in.\r\nstart \"\" \"{exe}\" %*\r\n");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(script.as_str()) { std::fs::write(&file, script).map_err(err)?; }
    Ok(file)
}

/// On Windows, keeps the still command and the Explorer entries in place and pointing at this copy
/// of Still (after an update or a move), unless turned off in Settings. Release builds only.
pub fn ensure_shell_integration(app: &AppHandle) {
    #[cfg(windows)]
    {
        if cfg!(debug_assertions) { return }
        let enabled = app.try_state::<crate::config::Store>().and_then(|store| store.read(|config| config.settings.get("shellIntegration").and_then(|value| value.as_bool())).ok().flatten()).unwrap_or(true);
        if !enabled { return }
        std::thread::spawn(|| {
            let _ = windows_command(true);
            // Rewrite the Explorer entries only when they're missing or name another copy of Still.
            let exe = std::env::current_exe().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
            let current = crate::process::command("reg", Path::new(".")).args(["query", r"HKCU\Software\Classes\Directory\shell\Still\command", "/ve"]).output()
                .map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default();
            if !current.contains(&exe) || !current.contains("%V") { let _ = windows_registry(true); }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        if cfg!(debug_assertions) { return }
        if let (Some(home), Ok(program)) = (std::env::var_os("HOME"), launcher()) {
            let _ = repair_cli(&PathBuf::from(home).join(".local").join("bin").join("still"), &program);
        }
    }
}

/// Takes the still command and the Explorer entries away before Still is uninstalled, unless they open
/// another copy of Still. Windows' own uninstaller runs this (see `uninstall::before_uninstall_mode`).
#[cfg(windows)]
pub fn remove_shell_integration() {
    let Ok(exe) = std::env::current_exe().map(|path| path.to_string_lossy().to_lowercase()) else { return };
    let command = std::env::var("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Microsoft").join("WindowsApps").join("still.cmd"));
    if command.is_ok_and(|file| std::fs::read(file).is_ok_and(|script| String::from_utf8_lossy(&script).to_lowercase().contains(&exe))) { let _ = windows_command(false); }
    // Asked for by key, so an entry that is missing or unreadable counts as this copy's.
    let other = crate::process::command("reg", Path::new(".")).args(["query", r"HKCU\Software\Classes\Directory\shell\Still\command", "/ve"]).output()
        .map(|out| String::from_utf8_lossy(&out.stdout).to_lowercase()).ok()
        .and_then(|text| text.split('"').find(|part| part.ends_with(".exe")).map(PathBuf::from))
        .is_some_and(|named| named != Path::new(&exe) && named.exists());
    if !other { let _ = windows_registry(false); }
}

/// Turns the still command and the Explorer entries on or off together (Settings).
#[tauri::command]
pub fn shell_integration(enable: bool) -> Result<String> {
    #[cfg(windows)]
    {
        windows_command(enable)?;
        windows_registry(enable)?;
        Ok(if enable { "Still is in File Explorer (Open with Still, and Open with for code files) and the still command works in new terminals.".into() } else { "Removed Still from File Explorer and the terminal.".into() })
    }
    #[cfg(not(windows))]
    {
        if enable { install_cli() } else {
            let file = PathBuf::from(std::env::var("HOME").map_err(err)?).join(".local").join("bin").join("still");
            if file.exists() { std::fs::remove_file(&file).map_err(err)?; }
            Ok("Removed the still command.".into())
        }
    }
}

#[cfg(all(test, not(windows)))]
mod cli_tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn an_appimage_is_named_by_its_own_file_only_when_still_runs_from_it() {
        let (image, dir) = (Some("/home/me/Still.AppImage".into()), Some("/tmp/.mount_StillAb".into()));
        assert_eq!(appimage(Path::new("/tmp/.mount_StillAb/usr/bin/still-ide"), image.clone(), dir.clone()), Some(PathBuf::from("/home/me/Still.AppImage")));
        assert_eq!(appimage(Path::new("/usr/bin/still-ide"), image.clone(), dir), None);
        assert_eq!(appimage(Path::new("/usr/bin/still-ide"), image, None), None);
    }

    #[test]
    fn the_still_command_starts_the_program_whatever_its_name() {
        let dir = std::env::temp_dir().join(format!("still-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (program, command, out) = (dir.join("St'ill $HOME `x`.AppImage"), dir.join("still"), dir.join("out"));
        std::fs::write(&program, format!("#!/bin/sh\necho \"$1\" > '{}'\n", out.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A command from an older version, naming the AppImage's temporary folder, is repaired.
        std::fs::write(&command, format!("#!/bin/sh\n{CLI_MARK} (still . opens this folder).\n\"/tmp/.mount_StillAb/usr/bin/still-ide\" \"$@\" >/dev/null 2>&1 &\n")).unwrap();
        repair_cli(&command, &program).unwrap();
        assert_eq!(std::fs::read_to_string(&command).unwrap(), cli_script(&program));
        assert!(std::process::Command::new("sh").arg(&command).arg("a folder").status().unwrap().success());
        for _ in 0..100 { if std::fs::read_to_string(&out).is_ok_and(|text| !text.is_empty()) { break } std::thread::sleep(std::time::Duration::from_millis(20)); }
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "a folder\n");
        // One that works, and one that isn't Still's, stay as they are.
        repair_cli(&command, Path::new("/elsewhere")).unwrap();
        assert_eq!(std::fs::read_to_string(&command).unwrap(), cli_script(&program));
        std::fs::write(&command, "#!/bin/sh\n/gone\n").unwrap();
        repair_cli(&command, &program).unwrap();
        assert_eq!(std::fs::read_to_string(&command).unwrap(), "#!/bin/sh\n/gone\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
