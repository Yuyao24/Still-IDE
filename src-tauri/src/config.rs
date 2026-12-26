//! Persistent application state: the projects folder, the list of projects
//! opened from elsewhere, saved SSH servers, and the frontend's settings blob.
//!
//! Everything lives in `config.json` inside the app config directory, so the uninstaller knows
//! exactly what to remove. Beside it: `config.bak.json`, the same text written once more, and
//! `config.damaged-*.json`, files Still couldn't read, kept as they were. The trusted
//! folders have a file of their own there too, see trust.rs.

use crate::workspace::{err, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager, State};

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectRecord {
    pub path: String,
    pub last_opened: Option<u64>,
    pub pinned: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SshHost {
    pub id: String,
    pub name: String,
    pub host: String,
    /// Display-only HostName from ~/.ssh/config.
    pub address: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub jump: Option<String>,
    pub forwards: Vec<String>,
    pub remote_path: Option<String>,
    pub last_used: Option<u64>,
    /// "saved" for hosts created in Still, "config" for ~/.ssh/config entries.
    pub source: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub projects_root: Option<String>,
    pub projects: Vec<ProjectRecord>,
    pub ssh_hosts: Vec<SshHost>,
    pub settings: serde_json::Value,
}

#[derive(Clone)]
pub struct Store {
    file: PathBuf,
    pub data: Arc<Mutex<Config>>,
    trouble: Arc<Mutex<Trouble>>,
}

#[derive(Default)]
struct Trouble {
    /// What the person should hear about, once.
    notice: Option<String>,
    /// The file is there but can't be read or set aside: nothing may be written over it.
    blocked: bool,
}

/// How many damaged files are kept.
const DAMAGED_KEEP: usize = 5;

/// A configuration read from the file's bytes. `None` when it isn't one at all; otherwise everything
/// usable in it, and whether something had to be left out. A whole section that is gone (Still always
/// writes them all) or of the wrong kind comes from `copy`, the second copy.
fn parse(bytes: &[u8], copy: impl FnOnce() -> Option<Config>) -> Option<(Config, bool)> {
    use serde_json::Value;
    // Notepad may add a byte order mark.
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let fields = value.as_object()?;
    let settings = fields.get("settings").unwrap_or(&Value::Null);
    let gone = |name: &str| !fields.contains_key(name);
    let copy = copy();
    let cut = copy.is_some() && (gone("projects") || gone("sshHosts") || gone("settings"));
    if !cut && (settings.is_null() || settings.is_object()) {
        if let Ok(config) = Config::deserialize(&value) {
            return Some((config, false));
        }
    }
    let missing = |name: &str, right: fn(&Value) -> bool| !fields.get(name).is_some_and(right);
    let (no_root, no_projects, no_hosts, no_settings) = (
        missing("projectsRoot", |value| value.is_string() || value.is_null()),
        missing("projects", Value::is_array),
        missing("sshHosts", Value::is_array),
        missing("settings", |value| value.is_object() || value.is_null()),
    );
    let list = |name: &str| fields.get(name).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut config = Config {
        projects_root: fields.get("projectsRoot").and_then(Value::as_str).map(str::to_owned),
        projects: list("projects")
            .into_iter()
            .filter_map(usable::<ProjectRecord>)
            .filter(|project| !project.path.is_empty())
            .collect(),
        ssh_hosts: list("sshHosts")
            .into_iter()
            .filter_map(usable::<SshHost>)
            .filter(|host| !host.id.is_empty() && !host.host.is_empty())
            .collect(),
        settings: if no_settings { Value::Null } else { settings.clone() },
    };
    if no_root || no_projects || no_hosts || no_settings {
        if let Some(copy) = copy {
            if no_root { config.projects_root = copy.projects_root; }
            if no_projects { config.projects = copy.projects; }
            if no_hosts { config.ssh_hosts = copy.ssh_hosts; }
            if no_settings { config.settings = copy.settings; }
        }
    }
    Some((config, true))
}

/// One record, without the fields whose values can't be used.
fn usable<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Option<T> {
    let serde_json::Value::Object(mut fields) = value else {
        return None;
    };
    fields.retain(|key, value| {
        let alone = serde_json::json!({ key.as_str(): value });
        serde_json::from_value::<T>(alone).is_ok()
    });
    serde_json::from_value(fields.into()).ok()
}

/// Reads a file, waiting a moment for a program that holds it (a virus scanner, a sync client).
/// `Ok(None)`: there is no file.
fn read_file(file: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut tries = 0;
    loop {
        match fs::read(file) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) if tries >= 5 => return Err(error),
            Err(_) => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        }
    }
}

/// Writes through a temporary file, on the disk before it takes the name.
fn write_file(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    // Another Still may be writing at the same moment.
    let temporary = file.with_extension(format!("{}.tmp", std::process::id()));
    let mut out = fs::File::create(&temporary)?;
    out.write_all(bytes)?;
    out.sync_all()?;
    drop(out);
    fs::rename(&temporary, file)
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or_default()
}

/// Every directory Still itself writes to. The uninstaller removes these, and
/// projects may never be created inside them.
pub fn app_directories(app: &AppHandle) -> Vec<PathBuf> {
    let paths = app.path();
    let mut list: Vec<PathBuf> = [
        paths.app_config_dir(),
        paths.app_data_dir(),
        paths.app_local_data_dir(),
        paths.app_cache_dir(),
        paths.app_log_dir(),
    ]
    .into_iter()
    .flatten()
    .collect();
    list.sort();
    list.dedup();
    list
}

pub fn inside_app_directories(app: &AppHandle, path: &Path) -> bool {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    app_directories(app).iter().any(|dir| {
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        path.starts_with(&dir)
    })
}

impl Store {
    pub fn load(app: &AppHandle) -> Store {
        let file = app
            .path()
            .app_config_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("dev.still.editor"))
            .join("config.json");
        Store::open(file)
    }

    fn open(file: PathBuf) -> Store {
        let store = Store {
            file,
            data: Arc::default(),
            trouble: Arc::default(),
        };
        if let (Ok(mut data), Ok(mut trouble)) = (store.data.lock(), store.trouble.lock()) {
            store.load_into(&mut data, &mut trouble);
        }
        store
    }

    fn copy(&self) -> PathBuf {
        self.file.with_extension("bak.json")
    }

    /// Reads the file into `data`. A damaged file is set aside first, and what it held comes from the
    /// second copy, or from whatever is usable in it.
    fn load_into(&self, data: &mut Config, trouble: &mut Trouble) {
        trouble.blocked = false;
        let bytes = match read_file(&self.file) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                // Gone, but it was there: not a new installation.
                *data = match self.read_copy() {
                    Some(config) => {
                        let _ = self.write(&config);
                        trouble.notice = Some("Still’s settings file was missing. Your projects, servers and settings are back from Still’s second copy.".into());
                        config
                    }
                    None => Config::default(),
                };
                return;
            }
            Err(error) => {
                // Not damaged as far as anyone knows: left alone.
                trouble.blocked = true;
                trouble.notice = Some(format!("Still can’t read its settings file ({error}), so changes to settings and projects aren’t kept for now. The file is {}.", self.file.display()));
                if let Some(config) = self.read_copy() {
                    *data = config;
                }
                return;
            }
        };
        let parsed = parse(&bytes, || self.read_copy());
        if let Some((config, false)) = parsed {
            *data = config;
            if fs::read(self.copy()).ok().as_deref() != Some(&bytes) {
                let _ = write_file(&self.copy(), &bytes);
            }
            return;
        }
        let (config, what) = match parsed {
            Some((config, _)) => (config, "The values in it that couldn’t be used were replaced or left out."),
            None => match self.read_copy() {
                Some(config) => (config, "Your projects, servers and settings are back from Still’s second copy."),
                None => (Config::default(), "There was no second copy to go back to, so Still starts without your recent projects and servers. Check your settings too."),
            },
        };
        *data = config;
        trouble.notice = Some(match self.set_aside(&bytes) {
            Ok(kept) => {
                // From here on the file is a good one again. (If this fails, the next change tries.)
                let _ = self.write(data);
                format!("Still’s settings file was damaged. {what} The damaged file is kept as {}.", kept.display())
            }
            Err(error) => {
                trouble.blocked = true;
                format!("Still’s settings file is damaged and couldn’t be set aside ({error}), so changes to settings and projects aren’t kept for now. The file is {}.", self.file.display())
            }
        });
    }

    fn read_copy(&self) -> Option<Config> {
        parse(&fs::read(self.copy()).ok()?, || None).map(|(config, _)| config)
    }

    /// Keeps the damaged bytes beside the settings file under a new name.
    fn set_aside(&self, bytes: &[u8]) -> std::io::Result<PathBuf> {
        let folder = self.file.parent().unwrap_or(Path::new("."));
        let mut stamp = now();
        let kept = loop {
            let path = folder.join(format!("config.damaged-{stamp}.json"));
            match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut out) => {
                    out.write_all(bytes)?;
                    out.sync_all()?;
                    break path;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => stamp += 1,
                Err(error) => return Err(error),
            }
        };
        let mut older: Vec<PathBuf> = fs::read_dir(folder)?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.strip_prefix("config.damaged-")?.strip_suffix(".json"))
                    .is_some_and(|stamp| stamp.parse::<u64>().is_ok())
            })
            .collect();
        older.sort();
        for path in older.iter().rev().skip(DAMAGED_KEEP) {
            let _ = fs::remove_file(path);
        }
        Ok(kept)
    }

    fn write(&self, data: &Config) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(data).map_err(err)?;
        write_file(&self.file, &bytes).map_err(err)?;
        // The second copy is a safety net: failing to write it doesn't fail the change.
        let _ = write_file(&self.copy(), &bytes);
        Ok(())
    }

    /// Reads the file again, after the person may have changed it by hand.
    fn reload(&self) -> Result<()> {
        let mut data = self.data.lock().map_err(err)?;
        let mut trouble = self.trouble.lock().map_err(err)?;
        self.load_into(&mut data, &mut trouble);
        Ok(())
    }

    pub fn read<T>(&self, view: impl FnOnce(&Config) -> T) -> Result<T> {
        Ok(view(&*self.data.lock().map_err(err)?))
    }

    /// Apply a change and write the file atomically.
    pub fn update<T>(&self, change: impl FnOnce(&mut Config) -> Result<T>) -> Result<T> {
        let mut data = self.data.lock().map_err(err)?;
        let mut trouble = self.trouble.lock().map_err(err)?;
        if trouble.blocked {
            // Readable again by now? Then the change goes on top of what it really holds.
            let told = trouble.notice.take();
            self.load_into(&mut data, &mut trouble);
            if trouble.blocked {
                trouble.notice = told;
                return Err("Still can’t read its settings file, so the change wasn’t kept.".into());
            }
        }
        let result = change(&mut data)?;
        self.write(&data)?;
        Ok(result)
    }

    pub fn file(&self) -> &Path {
        &self.file
    }
}

#[tauri::command]
pub fn settings_get(store: State<Store>) -> Result<serde_json::Value> {
    store.read(|config| config.settings.clone())
}

#[tauri::command]
pub fn settings_set(store: State<Store>, settings: serde_json::Value) -> Result<()> {
    if !settings.is_object() {
        return Err("Settings must be an object.".into());
    }
    store.update(|config| {
        config.settings = settings;
        Ok(())
    })
}

/// What went wrong with the settings file at start-up, once, in words for the person.
#[tauri::command]
pub fn settings_notice(store: State<Store>) -> Result<Option<String>> {
    Ok(store.trouble.lock().map_err(err)?.notice.take())
}

/// Reads the settings file again (the error screen lets the person edit it by hand).
#[tauri::command]
pub fn settings_reload(store: State<Store>) -> Result<()> {
    store.reload()
}

/// Opens the settings file in the system's text editor.
#[tauri::command]
pub fn settings_open_file(store: State<Store>) -> Result<()> {
    let file = store.file();
    if !file.is_file() {
        return Err("There is no settings file yet.".into());
    }
    let program = if cfg!(windows) {
        "notepad"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut cmd = crate::process::command(program, &std::env::temp_dir());
    if cfg!(target_os = "macos") {
        cmd.arg("-t");
    }
    cmd.arg(file).spawn().map_err(err)?;
    Ok(())
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod config_tests;
