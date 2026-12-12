//! Process liveness and operation leases.
//!
//! Each runtime (one per Still process; tests make several) holds an exclusive lock on its own
//! file `run-env-instances/<instance-id>.lock` for its whole life. The operating system releases
//! it when the process exits or crashes, so another process can tell a dead owner from a live one
//! by trying to lock that file. On Windows the file is opened without delete sharing, so it can't
//! be removed while its owner runs.
//!
//! Inside one process, operations that leave a durable record (rebind attempts, sweep passes)
//! register their id in `LiveOps` for the whole command. A record may be taken over only when its
//! owner instance is dead, or the owner is this runtime and its operation is no longer registered.

use super::*;
use std::fs::{File, OpenOptions};

pub(crate) struct Instance {
    pub id: String,
    path: PathBuf,
    file: Option<File>,
}

fn open_shared(path: &Path, create: bool) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(create)
        .truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE: no FILE_SHARE_DELETE.
        options.share_mode(0x1 | 0x2);
    }
    options.open(path)
}

fn instances_dir(dir: &Path) -> PathBuf {
    dir.join("run-env-instances")
}

impl Instance {
    pub fn new(dir: &Path) -> Instance {
        let folder = instances_dir(dir);
        let _ = std::fs::create_dir_all(&folder);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700));
        }
        let id = hex(secret::SecretBytes::random("instance", 16).as_bytes());
        let path = folder.join(format!("{id}.lock"));
        let file = open_shared(&path, true)
            .ok()
            .filter(|file| file.try_lock().is_ok());
        Instance { id, path, file }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
            drop(file);
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// True when the owner instance can't be running: its lock file is missing, or can be locked.
/// Any other error counts as alive (fail closed).
pub(crate) fn is_dead(dir: &Path, id: &str) -> bool {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        return true;
    }
    let path = instances_dir(dir).join(format!("{id}.lock"));
    match open_shared(&path, false) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(_) => false,
        Ok(file) => match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                drop(file);
                let _ = std::fs::remove_file(&path);
                true
            }
            Err(_) => false,
        },
    }
}

/// Operations of this runtime that are still running.
#[derive(Default)]
pub(crate) struct LiveOps(Mutex<BTreeSet<String>>);

pub(crate) struct LeaseGuard<'a> {
    ops: &'a LiveOps,
    op: String,
}

impl Drop for LeaseGuard<'_> {
    fn drop(&mut self) {
        self.ops.lock().remove(&self.op);
    }
}

impl LiveOps {
    pub fn lock(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
    pub fn register(&self, op: &str) -> LeaseGuard<'_> {
        self.lock().insert(op.to_owned());
        LeaseGuard {
            ops: self,
            op: op.to_owned(),
        }
    }
}

/// The owner of a durable operation record.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(default)]
pub(crate) struct Owner {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: super::index::Extra,
    pub instance: String,
    pub op: String,
}
