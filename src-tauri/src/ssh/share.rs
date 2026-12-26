//! Connection sharing (ControlMaster) on macOS and Linux: where the sockets live, which connection
//! a new session joins, and closing the connections again.
//!
//! OpenSSH keeps a shared connection open in the background for five minutes after its last use.
//! The sockets therefore live in a folder of this run's own, so Still can close every connection it
//! opened when it quits, or when a server's password is forgotten or the server is removed.
//! Windows has no connection sharing.

use super::program;
use crate::process::command;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Servers allow 10 sessions on one connection by default (`MaxSessions`), and one more is refused.
/// Staying below that, a further session opens (and shares) another connection.
const SEATS: usize = 8;
/// The longest socket path macOS takes (Linux takes a few more).
const LONGEST_SOCKET: usize = 103;
/// While it creates the socket, OpenSSH adds a dot and 16 characters to its name.
const SOCKET_SUFFIX: usize = 17;
/// Host (8), a dash, "p" and destination (17), a dash and a two-digit connection number.
const LONGEST_NAME: usize = 8 + 1 + 17 + 1 + 2;
/// How long closing the connections may take altogether.
const CLOSE_LIMIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Sharing {
    folder: Mutex<Folder>,
    seats: Arc<Mutex<HashMap<String, Vec<usize>>>>,
}

#[derive(Default)]
struct Folder {
    path: Option<PathBuf>,
    /// Still is quitting: no new shared connections.
    closed: bool,
}

/// One session's place on a shared connection. Keep it for as long as the session's ssh runs.
pub struct Seat {
    seats: Arc<Mutex<HashMap<String, Vec<usize>>>>,
    name: String,
    connection: usize,
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Ok(mut seats) = self.seats.lock() {
            if let Some(count) = seats.get_mut(&self.name).and_then(|counts| counts.get_mut(self.connection)) {
                *count = count.saturating_sub(1);
            }
        }
    }
}

fn host_part(host_id: &str) -> String {
    crate::run_env::digest(&["ssh-host", host_id])[..8].to_owned()
}

impl Sharing {
    /// The options that put a session on a shared connection to exactly this destination
    /// (`digest`, see `Destination::digest`), and its seat there. None when sharing isn't possible;
    /// the session then needs a connection of its own.
    ///
    /// `pinned` sessions carry a run's variables. They never join a connection opened by the others,
    /// whose destination was looked up but not pinned on the command line.
    pub fn join(&self, cache: Option<PathBuf>, host_id: &str, digest: &str, pinned: bool) -> Option<(Vec<String>, Seat)> {
        if cfg!(windows) || digest.len() < 16 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let dir = self.folder(cache)?;
        let name = format!("{}-{}{}", host_part(host_id), if pinned { "p" } else { "" }, &digest[..16]);
        let connection = {
            let mut seats = self.seats.lock().ok()?;
            let counts = seats.entry(name.clone()).or_default();
            let free = counts.iter().position(|count| *count < SEATS).unwrap_or(counts.len());
            if free == counts.len() {
                counts.push(0);
            }
            counts[free] += 1;
            free
        };
        let path = format!("{}/{name}-{connection}", dir.to_string_lossy());
        let seat = Seat { seats: self.seats.clone(), name, connection };
        let options = ["ControlMaster=auto".to_owned(), format!("ControlPath={path}"), "ControlPersist=300".to_owned()];
        Some((options.into_iter().flat_map(|option| ["-o".to_owned(), option]).collect(), seat))
    }

    /// This run's folder for sockets, made on first use. Only a folder that belongs to this user and
    /// that nobody else can open is ever used: whoever can put a socket in it can pose as the server.
    fn folder(&self, cache: Option<PathBuf>) -> Option<PathBuf> {
        let mut folder = self.folder.lock().ok()?;
        if folder.closed {
            return None;
        }
        if let Some(path) = &folder.path {
            if path.parent().is_some_and(private_dir) && private_dir(path) {
                return Some(path.clone());
            }
            folder.path = None;
        }
        let run = super::random_token()?[..8].to_owned();
        let path = cache.into_iter().map(|cache| cache.join("ssh")).chain(short_folder()).find_map(|base| {
            let path = base.join(&run);
            if !fits(&path) || !make_private(&base) {
                return None;
            }
            remove_leftovers(&base);
            make_private(&path).then_some(path)
        })?;
        folder.path = Some(path.clone());
        Some(path)
    }

    /// Closes a server's shared connections, whatever is still using them.
    pub fn close_host(&self, host_id: &str) {
        let path = self.folder.lock().ok().and_then(|folder| folder.path.clone());
        if let Some(path) = path {
            close(&path, &host_part(host_id));
        }
    }

    /// For quitting: closes every shared connection of this run and removes its folder. With
    /// `for_good`, no new one starts afterwards.
    pub fn close_all(&self, for_good: bool) {
        let path = self.folder.lock().ok().and_then(|mut folder| {
            folder.closed |= for_good;
            folder.path.take()
        });
        if let Some(path) = path {
            close(&path, "");
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

fn fits(run: &Path) -> bool {
    let Some(text) = run.to_str() else { return false };
    // ssh would expand a %, and split the option at a space or quote.
    text.len() + 1 + LONGEST_NAME + SOCKET_SUFFIX <= LONGEST_SOCKET && !text.contains(|c: char| c == '%' || c == '"' || c == '\'' || c == '\\' || c.is_whitespace())
}

/// For when the cache folder's path is too long for a socket.
#[cfg(unix)]
fn short_folder() -> Option<PathBuf> {
    Some(PathBuf::from(format!("/tmp/still-ssh-{}", current_uid())))
}
#[cfg(not(unix))]
fn short_folder() -> Option<PathBuf> {
    None
}

/// Makes the folder if it isn't there, and says whether it is this user's alone.
#[cfg(unix)]
fn make_private(dir: &Path) -> bool {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    if let Some(parent) = dir.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::DirBuilder::new().mode(0o700).create(dir);
    // A folder of ours that an earlier version left open to others is closed; a link, or anything of
    // someone else's, is left alone and refused.
    if std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.file_type().is_dir() && meta.uid() == current_uid() && meta.mode() & 0o777 != 0o700) {
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    private_dir(dir)
}
#[cfg(not(unix))]
fn make_private(_dir: &Path) -> bool {
    false
}

#[cfg(unix)]
fn private_dir(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.file_type().is_dir() && meta.mode() & 0o777 == 0o700 && meta.uid() == current_uid())
}
#[cfg(not(unix))]
fn private_dir(_dir: &Path) -> bool {
    false
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: geteuid takes nothing, can't fail and touches no memory.
    unsafe { libc::geteuid() }
}

/// Removes the folders of runs that ended without closing (a crash), once nothing listens there.
#[cfg(unix)]
fn remove_leftovers(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else { return };
    for entry in entries.flatten() {
        let old = entry.metadata().ok().and_then(|meta| meta.modified().ok()).and_then(|time| time.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(24 * 3600));
        let path = entry.path();
        if !old || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        for socket in std::fs::read_dir(&path).into_iter().flatten().flatten() {
            if std::os::unix::net::UnixStream::connect(socket.path()).is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionRefused) {
                let _ = std::fs::remove_file(socket.path());
            }
        }
        let _ = std::fs::remove_dir(&path); // only if empty
    }
}
#[cfg(not(unix))]
fn remove_leftovers(_base: &Path) {}

/// Asks the connections whose socket name starts with `prefix` to close, all at once.
fn close(dir: &Path, prefix: &str) {
    let mut asking: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .filter_map(|entry| {
            command(program(), &std::env::temp_dir())
                .args(["-F", "/dev/null", "-O", "exit", "-S"])
                .arg(entry.path())
                .args(["--", "still"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        })
        .collect();
    let deadline = Instant::now() + CLOSE_LIMIT;
    while !asking.is_empty() {
        asking.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
        if Instant::now() > deadline {
            for child in &mut asking {
                let _ = child.kill();
                let _ = child.wait();
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const DIGEST: &str = "0123456789abcdef0123456789abcdef";

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(format!("/tmp/s{}{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn path_in(options: &[String]) -> PathBuf {
        options.iter().find_map(|option| option.strip_prefix("ControlPath=")).unwrap().into()
    }

    #[test]
    fn sessions_share_until_the_connection_is_nearly_full() {
        let dir = scratch("sh1");
        let sharing = Sharing::default();
        let join = || sharing.join(Some(dir.clone()), "host-1", DIGEST, false).unwrap();
        let mut joined: Vec<_> = (0..SEATS).map(|_| join()).collect();
        let first = path_in(&joined[0].0);
        assert!(first.starts_with(dir.join("ssh")));
        assert!(joined.iter().all(|(options, _)| path_in(options) == first));
        let next = join();
        assert_ne!(path_in(&next.0), first, "a full connection isn't joined");
        assert_eq!(path_in(&join().0), path_in(&next.0), "the second connection is shared too");
        joined.pop();
        assert_eq!(path_in(&join().0), first, "a freed seat is used again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hosts_destinations_and_pinned_runs_never_share_a_connection() {
        let dir = scratch("sh2");
        let sharing = Sharing::default();
        let path = |host: &str, digest: &str, pinned| path_in(&sharing.join(Some(dir.clone()), host, digest, pinned).unwrap().0);
        let all = [path("a", DIGEST, false), path("b", DIGEST, false), path("a", "ffffffffffffffff", false), path("a", DIGEST, true)];
        assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), 4);
        assert!(all.iter().all(|path| path.to_str().unwrap().len() + SOCKET_SUFFIX <= LONGEST_SOCKET));
        assert!(sharing.join(Some(dir.clone()), "a", "zz", false).is_none(), "a malformed digest");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_that_is_not_this_users_alone_is_never_used() {
        let dir = scratch("sh3");
        let open = dir.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!private_dir(&open));
        assert!(make_private(&open) && private_dir(&open), "ours is closed to others");
        let link = dir.join("link");
        std::os::unix::fs::symlink(&open, &link).unwrap();
        assert!(!make_private(&link), "a link");
        // SAFETY: as in current_uid.
        if unsafe { libc::geteuid() } == 0 {
            std::os::unix::fs::chown(&open, Some(12345), None).unwrap();
            assert!(!make_private(&open), "someone else's folder");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_swapped_after_the_first_use_is_noticed() {
        let dir = scratch("sh4");
        let sharing = Sharing::default();
        let first = path_in(&sharing.join(Some(dir.clone()), "a", DIGEST, false).unwrap().0);
        let run = first.parent().unwrap();
        std::fs::set_permissions(run, std::fs::Permissions::from_mode(0o777)).unwrap();
        let second = path_in(&sharing.join(Some(dir.clone()), "a", DIGEST, false).unwrap().0);
        assert_ne!(second.parent(), first.parent());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_or_odd_paths_are_not_used_for_sockets() {
        assert!(fits(Path::new("/tmp/still-ssh-501/0123abcd")));
        assert!(!fits(&PathBuf::from(format!("/tmp/{}", "x".repeat(60)))));
        for odd in ["/tmp/a b", "/tmp/a%h", "/tmp/a\"b"] {
            assert!(!fits(Path::new(odd)), "{odd}");
        }
    }

    #[test]
    fn quitting_removes_the_folder_and_stops_sharing() {
        let dir = scratch("sh5");
        let sharing = Sharing::default();
        let path = path_in(&sharing.join(Some(dir.clone()), "a", DIGEST, false).unwrap().0);
        sharing.close_all(false);
        assert!(!path.parent().unwrap().exists());
        assert!(sharing.join(Some(dir.clone()), "a", DIGEST, false).is_some(), "still running: works again");
        sharing.close_all(true);
        assert!(sharing.join(Some(dir.clone()), "a", DIGEST, false).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
