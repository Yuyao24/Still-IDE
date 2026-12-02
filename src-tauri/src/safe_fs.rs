//! Opening and changing files for the assistant without trusting a path twice.
//!
//! Checking a path and then opening it leaves a gap: a link or folder can be swapped in between. So
//! everything here works on what was actually opened: a file or folder is opened first (never through
//! a link in its last part), the operating system is asked where that open file really is and what its
//! identity is, and the read or write then goes through the same open file or folder.
//!
//! Writes never overwrite blindly. The new contents go to a temporary file in the checked folder, and:
//! - Linux and macOS swap the temporary file and the target in one atomic step (`renameat2` with
//!   `RENAME_EXCHANGE`, `renameatx_np` with `RENAME_SWAP`), then check that what was swapped out is the
//!   file that was approved. If it isn't, they swap straight back. If even that fails, nothing is
//!   deleted and the unexpected file is kept under a name that is reported.
//! - Windows keeps the approved file open (others may read it but not write, rename or delete it), moves
//!   it aside through its own handle, and puts the new file in place without replacing anything.
//! - File systems without an atomic swap are refused rather than overwritten.
//!
//! Known limits, by design: a hard link has no "real" name to check; over SSH none of this applies (see
//! agent.rs); and a program that already has the file open on Linux or macOS can keep writing to the
//! old file after the swap.
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

/// Which file a handle refers to: device and inode on Linux and macOS, volume serial number and file
/// index on Windows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Identity {
    device: u64,
    index: u64,
}

/// A regular file, opened without following a link in its last part.
pub struct Opened {
    pub file: File,
    /// Where the open file really is, as the operating system reports it for the handle.
    pub real: PathBuf,
    pub identity: Identity,
}

/// A folder, opened without following a link, and kept open for the whole operation.
pub struct Dir {
    // Kept open for the whole operation: Linux and macOS work relative to it, and on Windows holding it
    // (without delete sharing) stops the folder being renamed or removed meanwhile.
    #[cfg_attr(windows, allow(dead_code))]
    file: File,
    pub real: PathBuf,
    pub identity: Identity,
}

/// What a write expects to find under the name it replaces.
#[derive(Clone, Debug, PartialEq)]
pub enum Expect {
    /// The approved file: this exact file, with these exact contents.
    Existing { identity: Identity, hash: [u8; 32] },
    /// Nothing: the file is new.
    Absent,
}

#[derive(Debug)]
pub enum WriteError {
    /// The file isn't the one that was approved (different file, or different contents). Nothing written.
    Changed,
    /// A new file was expected, but something now has that name. Nothing written.
    Exists,
    /// This file system can't swap files atomically. Nothing written. (Linux and macOS only.)
    #[cfg_attr(windows, allow(dead_code))]
    Unsupported,
    /// Something replaced the file while saving and it couldn't be put back automatically. Nothing was
    /// deleted or overwritten; the unexpected (or original) file is kept at this path.
    Kept(PathBuf),
    Io(#[allow(dead_code)] io::Error),
}

impl From<io::Error> for WriteError {
    fn from(error: io::Error) -> Self {
        WriteError::Io(error)
    }
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

/// Reads the rest of an open file, refusing anything larger than `limit` bytes.
pub fn read_all(file: &mut File, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other("too large"));
    }
    Ok(bytes)
}

/// Opens a regular file at an already resolved path, refusing a link (or junction) in its last part and
/// anything that isn't a plain file. With `lock` on Windows, others can still read the file but not
/// write, rename or delete it until it's closed.
pub fn open_file(path: &Path, lock: bool) -> io::Result<Opened> {
    let file = sys::open_file(path, lock)?;
    if !sys::is_plain_file(&file)? {
        return Err(io::Error::other("not a regular file"));
    }
    Ok(Opened { real: sys::real_path(&file)?, identity: sys::identity(&file)?, file })
}

/// Opens a folder at an already resolved path, refusing a link (or junction) in its last part.
pub fn open_dir(path: &Path) -> io::Result<Dir> {
    let file = sys::open_dir(path)?;
    Ok(Dir { real: sys::real_path(&file)?, identity: sys::identity(&file)?, file })
}

impl Dir {
    /// Opens (and with `create`, first makes) the folder `name` inside this one, never through a link.
    pub fn child(&self, name: &OsStr, create: bool) -> io::Result<Dir> {
        let file = sys::child_dir(self, name, create)?;
        let child = Dir { real: sys::real_path(&file)?, identity: sys::identity(&file)?, file };
        if child.real.parent() != Some(self.real.as_path()) {
            return Err(io::Error::other("the folder moved"));
        }
        Ok(child)
    }
}

/// What a test can do at each step of a write (nothing, outside tests). Each system uses some of them.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    /// The approved file has been checked and the new contents written to the temporary file; the
    /// target is about to be replaced.
    BeforeReplace,
    /// Linux and macOS: an unexpected file was swapped out, and is about to be swapped back.
    BeforeSwapBack,
    /// Windows: the approved file has been moved aside, and the new file is about to take its name.
    AfterMoveAside,
}

#[cfg(test)]
pub type Hook = Option<Box<dyn FnMut(Stage)>>;

#[cfg(test)]
thread_local! {
    pub static HOOK: std::cell::RefCell<Hook> = const { std::cell::RefCell::new(None) };
    /// Pretend the file system has no atomic swap or no-replace rename.
    pub static FORCE_UNSUPPORTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn hook(_stage: Stage) {
    #[cfg(test)]
    HOOK.with(|hook| {
        if let Some(run) = hook.borrow_mut().as_mut() {
            run(_stage)
        }
    });
}

#[cfg_attr(windows, allow(dead_code))]
fn forced_unsupported() -> bool {
    #[cfg(test)]
    {
        FORCE_UNSUPPORTED.with(|flag| flag.get())
    }
    #[cfg(not(test))]
    {
        false
    }
}

fn temp_name() -> io::Result<OsString> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 12];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| io::Error::other("no randomness"))?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(OsString::from(format!(".still-agent-{hex}.tmp")))
}

/// Writes `contents` under `name` in the checked folder `dir`, only if what's there now is what
/// `expect` says (see the module notes for how each system makes sure of that).
pub fn write_in(dir: &Dir, name: &OsStr, contents: &[u8], expect: &Expect) -> Result<(), WriteError> {
    sys::write_in(dir, name, contents, expect)
}

#[cfg(unix)]
mod sys {
    use super::*;
    use std::{
        ffi::CString,
        fs::OpenOptions,
        os::unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
            io::{AsRawFd, FromRawFd},
        },
    };

    fn c_name(name: &OsStr) -> io::Result<CString> {
        if name.is_empty() || name.as_bytes().contains(&b'/') || name == "." || name == ".." {
            return Err(io::Error::other("not a plain name"));
        }
        CString::new(name.as_bytes()).map_err(|_| io::Error::other("not a plain name"))
    }

    fn check(result: libc::c_int) -> io::Result<()> {
        if result < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    pub fn identity(file: &File) -> io::Result<Identity> {
        let metadata = file.metadata()?;
        Ok(Identity { device: metadata.dev(), index: metadata.ino() })
    }

    pub fn is_plain_file(file: &File) -> io::Result<bool> {
        Ok(file.metadata()?.file_type().is_file())
    }

    #[cfg(target_os = "linux")]
    pub fn real_path(file: &File) -> io::Result<PathBuf> {
        let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
        // A file that has been deleted reports "... (deleted)", which is no place at all.
        if !path.is_absolute() || path.as_os_str().as_bytes().ends_with(b" (deleted)") {
            return Err(io::Error::other("the file has no place"));
        }
        Ok(path)
    }

    #[cfg(target_os = "macos")]
    pub fn real_path(file: &File) -> io::Result<PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        let mut buffer = vec![0u8; libc::PATH_MAX as usize + 1];
        // SAFETY: F_GETPATH writes a NUL-terminated path of at most PATH_MAX bytes into the buffer.
        check(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) })?;
        let end = buffer.iter().position(|&byte| byte == 0).unwrap_or(buffer.len());
        buffer.truncate(end);
        Ok(PathBuf::from(OsString::from_vec(buffer)))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn real_path(_file: &File) -> io::Result<PathBuf> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "can't tell where an open file is on this system"))
    }

    pub fn open_file(path: &Path, _lock: bool) -> io::Result<File> {
        OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)
    }

    pub fn open_dir(path: &Path) -> io::Result<File> {
        OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC).open(path)
    }

    fn open_at(dir: &Dir, name: &OsStr, flags: libc::c_int, mode: libc::mode_t) -> io::Result<File> {
        let name = c_name(name)?;
        // SAFETY: a valid folder descriptor and NUL-terminated name; the new descriptor is owned by the File.
        let fd = unsafe { libc::openat(dir.file.as_raw_fd(), name.as_ptr(), flags | libc::O_CLOEXEC | libc::O_NOFOLLOW, mode as libc::c_uint) };
        if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { File::from_raw_fd(fd) }) }
    }

    pub fn child_dir(dir: &Dir, name: &OsStr, create: bool) -> io::Result<File> {
        if create {
            let c = c_name(name)?;
            // SAFETY: valid descriptor and name.
            if unsafe { libc::mkdirat(dir.file.as_raw_fd(), c.as_ptr(), 0o777) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists { return Err(error) }
            }
        }
        open_at(dir, name, libc::O_RDONLY | libc::O_DIRECTORY, 0)
    }

    /// The identity of whatever has `name` in the folder right now, without following a link.
    fn identity_at(dir: &Dir, name: &OsStr) -> io::Result<Identity> {
        let c = c_name(name)?;
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: valid descriptor, name and output buffer.
        check(unsafe { libc::fstatat(dir.file.as_raw_fd(), c.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) })?;
        #[allow(clippy::unnecessary_cast)]
        Ok(Identity { device: stat.st_dev as u64, index: stat.st_ino as u64 })
    }

    /// Removes `name` only if it is still the file with `expected` identity.
    fn remove_if(dir: &Dir, name: &OsStr, expected: Identity) -> io::Result<bool> {
        if identity_at(dir, name)? != expected { return Ok(false) }
        let c = c_name(name)?;
        // SAFETY: valid descriptor and name.
        check(unsafe { libc::unlinkat(dir.file.as_raw_fd(), c.as_ptr(), 0) })?;
        Ok(true)
    }

    fn unsupported(error: &io::Error) -> bool {
        matches!(error.raw_os_error(), Some(code) if code == libc::EINVAL || code == libc::ENOSYS || code == libc::EOPNOTSUPP || code == libc::ENOTSUP)
    }

    #[cfg(target_os = "linux")]
    fn rename_flags(dir: &Dir, from: &OsStr, to: &OsStr, flags: libc::c_uint) -> io::Result<()> {
        let (from, to) = (c_name(from)?, c_name(to)?);
        let fd = dir.file.as_raw_fd();
        // SAFETY: renameat2 through the raw system call (so no particular glibc version is needed), with
        // valid descriptors and NUL-terminated names.
        let result = unsafe { libc::syscall(libc::SYS_renameat2, fd, from.as_ptr(), fd, to.as_ptr(), flags) };
        if result < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
    #[cfg(target_os = "linux")]
    const SWAP: libc::c_uint = libc::RENAME_EXCHANGE;
    #[cfg(target_os = "linux")]
    const NO_REPLACE: libc::c_uint = libc::RENAME_NOREPLACE;

    #[cfg(target_os = "macos")]
    fn rename_flags(dir: &Dir, from: &OsStr, to: &OsStr, flags: libc::c_uint) -> io::Result<()> {
        let (from, to) = (c_name(from)?, c_name(to)?);
        let fd = dir.file.as_raw_fd();
        // SAFETY: renameatx_np (the folder-relative form of renamex_np) with valid descriptors and names.
        check(unsafe { libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), flags) })
    }
    #[cfg(target_os = "macos")]
    const SWAP: libc::c_uint = libc::RENAME_SWAP;
    #[cfg(target_os = "macos")]
    const NO_REPLACE: libc::c_uint = libc::RENAME_EXCL;

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn rename_flags(_: &Dir, _: &OsStr, _: &OsStr, _: libc::c_uint) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(libc::ENOSYS))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    const SWAP: libc::c_uint = 0;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    const NO_REPLACE: libc::c_uint = 0;

    fn rename(dir: &Dir, from: &OsStr, to: &OsStr, flags: libc::c_uint) -> io::Result<()> {
        if super::forced_unsupported() { return Err(io::Error::from_raw_os_error(libc::EINVAL)) }
        rename_flags(dir, from, to, flags)
    }

    fn link_at(dir: &Dir, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let (from, to) = (c_name(from)?, c_name(to)?);
        let fd = dir.file.as_raw_fd();
        // SAFETY: valid descriptors and names; fails if `to` exists.
        check(unsafe { libc::linkat(fd, from.as_ptr(), fd, to.as_ptr(), 0) })
    }

    /// Writes the new contents to a fresh temporary file in the folder.
    fn temporary(dir: &Dir, contents: &[u8], mode: Option<u32>) -> io::Result<(OsString, Identity)> {
        let name = temp_name()?;
        let mut file = open_at(dir, &name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o666)?;
        let identity = identity(&file)?;
        let written = (|| {
            if let Some(mode) = mode {
                // SAFETY: a valid descriptor.
                check(unsafe { libc::fchmod(file.as_raw_fd(), mode as libc::mode_t) })?;
            }
            file.write_all(contents)?;
            file.sync_all()
        })();
        if let Err(error) = written {
            let _ = remove_if(dir, &name, identity);
            return Err(error);
        }
        Ok((name, identity))
    }

    /// Whether the file now called `name` is the approved file, unchanged.
    fn is_expected(dir: &Dir, name: &OsStr, identity: Identity, hash: &[u8; 32]) -> io::Result<bool> {
        let mut opened = open_at(dir, name, libc::O_RDONLY, 0)?;
        if self::identity(&opened)? != identity { return Ok(false) }
        Ok(&sha256(&read_all(&mut opened, u64::MAX / 2)?) == hash)
    }

    pub fn write_in(dir: &Dir, name: &OsStr, contents: &[u8], expect: &Expect) -> Result<(), WriteError> {
        match expect {
            Expect::Existing { identity: approved, hash } => {
                // The approved file must still be there, unchanged, before anything is written.
                let current = match open_at(dir, name, libc::O_RDONLY, 0) {
                    Ok(file) => file,
                    Err(error) if error.raw_os_error() == Some(libc::ELOOP) || error.kind() == io::ErrorKind::NotFound => return Err(WriteError::Changed),
                    Err(error) => return Err(error.into()),
                };
                if !current.metadata()?.file_type().is_file() || self::identity(&current)? != *approved { return Err(WriteError::Changed) }
                let mode = current.metadata()?.mode() & 0o7777;
                drop(current);
                if !is_expected(dir, name, *approved, hash)? { return Err(WriteError::Changed) }
                let (temp, ours) = temporary(dir, contents, Some(mode))?;
                hook(Stage::BeforeReplace);
                // One atomic step: the new file takes the name, and whatever had it takes the temporary name.
                if let Err(error) = rename(dir, &temp, name, SWAP) {
                    let _ = remove_if(dir, &temp, ours);
                    return Err(if unsupported(&error) { WriteError::Unsupported } else { error.into() });
                }
                // Was it the approved file that was swapped out?
                if is_expected(dir, &temp, *approved, hash).unwrap_or(false) {
                    remove_if(dir, &temp, *approved)?;
                    let _ = dir.file.sync_all();
                    return Ok(());
                }
                // No: put the unexpected file straight back and discard the new contents.
                hook(Stage::BeforeSwapBack);
                match rename(dir, &temp, name, SWAP) {
                    Ok(()) => {
                        let _ = remove_if(dir, &temp, ours);
                        Err(WriteError::Changed)
                    }
                    // Couldn't: delete nothing, and say where the unexpected file is.
                    Err(_) => Err(WriteError::Kept(dir.real.join(&temp))),
                }
            }
            Expect::Absent => {
                let (temp, ours) = temporary(dir, contents, None)?;
                hook(Stage::BeforeReplace);
                let placed = match rename(dir, &temp, name, NO_REPLACE) {
                    // No no-replace rename here: a hard link also fails if the name exists.
                    Err(error) if unsupported(&error) => link_at(dir, &temp, name).map(|()| true),
                    other => other.map(|()| false),
                };
                match placed {
                    Ok(linked) => {
                        if linked { remove_if(dir, &temp, ours)?; }
                        let _ = dir.file.sync_all();
                        Ok(())
                    }
                    Err(error) => {
                        let _ = remove_if(dir, &temp, ours);
                        Err(if error.kind() == io::ErrorKind::AlreadyExists { WriteError::Exists } else { error.into() })
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::{
        fs::OpenOptions,
        os::windows::{ffi::OsStrExt, ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, GENERIC_READ, GENERIC_WRITE, HANDLE},
        Storage::FileSystem::{
            FileDispositionInfo, FileRenameInfo, GetFileInformationByHandle, GetFinalPathNameByHandleW, SetFileInformationByHandle,
            BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_RENAME_INFO, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, VOLUME_NAME_DOS,
        },
    };

    fn handle(file: &File) -> HANDLE {
        file.as_raw_handle() as HANDLE
    }

    fn info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid handle and output buffer.
        if unsafe { GetFileInformationByHandle(handle(file), &mut info) } == 0 { return Err(io::Error::last_os_error()) }
        Ok(info)
    }

    pub fn identity(file: &File) -> io::Result<Identity> {
        let info = info(file)?;
        Ok(Identity { device: info.dwVolumeSerialNumber as u64, index: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64 })
    }

    pub fn is_plain_file(file: &File) -> io::Result<bool> {
        Ok(info(file)?.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) == 0)
    }

    fn is_plain_dir(file: &File) -> io::Result<bool> {
        let attributes = info(file)?.dwFileAttributes;
        Ok(attributes & FILE_ATTRIBUTE_DIRECTORY != 0 && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    }

    pub fn real_path(file: &File) -> io::Result<PathBuf> {
        let mut buffer = vec![0u16; 512];
        loop {
            // SAFETY: a valid handle and a buffer of the stated length.
            let length = unsafe { GetFinalPathNameByHandleW(handle(file), buffer.as_mut_ptr(), buffer.len() as u32, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS) } as usize;
            if length == 0 { return Err(io::Error::last_os_error()) }
            if length < buffer.len() {
                buffer.truncate(length);
                return Ok(PathBuf::from(OsString::from_wide(&buffer)));
            }
            buffer.resize(length + 1, 0);
        }
    }

    pub fn open_file(path: &Path, lock: bool) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        if lock {
            // Others may read it, but not write, rename or delete it while it's open here.
            options.access_mode(GENERIC_READ | DELETE).share_mode(FILE_SHARE_READ);
        } else {
            options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
        }
        options.open(path)
    }

    pub fn open_dir(path: &Path) -> io::Result<File> {
        // No FILE_SHARE_DELETE: while it's open, the folder can't be renamed or removed.
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        if !is_plain_dir(&file)? { return Err(io::Error::other("not a plain folder")) }
        Ok(file)
    }

    fn plain_name(name: &OsStr) -> io::Result<()> {
        let text = name.to_string_lossy();
        if text.is_empty() || text == "." || text == ".." || text.contains(['/', '\\', ':']) {
            return Err(io::Error::other("not a plain name"));
        }
        Ok(())
    }

    pub fn child_dir(dir: &Dir, name: &OsStr, create: bool) -> io::Result<File> {
        plain_name(name)?;
        let path = dir.real.join(name);
        if create {
            if let Err(error) = std::fs::create_dir(&path) {
                if error.kind() != io::ErrorKind::AlreadyExists { return Err(error) }
            }
        }
        open_dir(&path)
    }

    /// Renames an open file through its handle, never replacing an existing name.
    fn rename(file: &File, to: &Path) -> io::Result<()> {
        let wide: Vec<u16> = to.as_os_str().encode_wide().collect();
        let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
        let size = offset + (wide.len() + 1) * 2;
        let mut buffer = vec![0u64; size.div_ceil(8)];
        let info = buffer.as_mut_ptr() as *mut FILE_RENAME_INFO;
        // SAFETY: the buffer is large enough and 8-byte aligned for FILE_RENAME_INFO plus the name.
        unsafe {
            (*info).Anonymous.ReplaceIfExists = false;
            (*info).RootDirectory = std::ptr::null_mut();
            (*info).FileNameLength = (wide.len() * 2) as u32;
            std::ptr::copy_nonoverlapping(wide.as_ptr(), std::ptr::addr_of_mut!((*info).FileName) as *mut u16, wide.len());
            if SetFileInformationByHandle(handle(file), FileRenameInfo, info as *const _, size as u32) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// Deletes an open file through its handle, when the handle closes.
    fn delete_on_close(file: &File) -> io::Result<()> {
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: a valid handle opened with DELETE access, and a correctly sized structure.
        if unsafe { SetFileInformationByHandle(handle(file), FileDispositionInfo, &info as *const _ as *const _, std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn exists_error(error: &io::Error) -> bool {
        matches!(error.raw_os_error(), Some(code) if code == ERROR_ALREADY_EXISTS as i32 || code == ERROR_FILE_EXISTS as i32) || error.kind() == io::ErrorKind::AlreadyExists
    }

    /// A fresh temporary file in the folder holding the new contents, open with delete access.
    fn temporary(dir: &Dir, contents: &[u8]) -> io::Result<File> {
        let path = dir.real.join(temp_name()?);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        let written = (|| {
            if real_path(&file)?.parent() != Some(dir.real.as_path()) { return Err(io::Error::other("the folder moved")) }
            file.write_all(contents)?;
            file.sync_all()
        })();
        if let Err(error) = written {
            let _ = delete_on_close(&file);
            return Err(error);
        }
        Ok(file)
    }

    pub fn write_in(dir: &Dir, name: &OsStr, contents: &[u8], expect: &Expect) -> Result<(), WriteError> {
        plain_name(name)?;
        let target = dir.real.join(name);
        match expect {
            Expect::Existing { identity: approved, hash } => {
                // Held for the whole write: others can read it, but can't write, rename or delete it.
                let mut original = match open_file(&target, true) {
                    Ok(file) => file,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(WriteError::Changed),
                    Err(error) => return Err(error.into()),
                };
                if !is_plain_file(&original)? || identity(&original)? != *approved || real_path(&original)? != target {
                    return Err(WriteError::Changed);
                }
                if &sha256(&read_all(&mut original, u64::MAX / 2)?) != hash { return Err(WriteError::Changed) }
                let temp = temporary(dir, contents)?;
                hook(Stage::BeforeReplace);
                let aside = dir.real.join(temp_name()?);
                if let Err(error) = rename(&original, &aside) {
                    let _ = delete_on_close(&temp);
                    return Err(error.into());
                }
                hook(Stage::AfterMoveAside);
                match rename(&temp, &target) {
                    Ok(()) => {
                        // The new file has the name; the approved original goes, through its own handle.
                        delete_on_close(&original)?;
                        Ok(())
                    }
                    Err(error) => {
                        let _ = delete_on_close(&temp);
                        if !exists_error(&error) {
                            return match rename(&original, &target) { Ok(()) => Err(error.into()), Err(_) => Err(WriteError::Kept(aside)) };
                        }
                        // Something took the name meanwhile: try to put the original back without replacing it.
                        match rename(&original, &target) {
                            Ok(()) => Err(WriteError::Changed),
                            Err(_) => Err(WriteError::Kept(aside)),
                        }
                    }
                }
            }
            Expect::Absent => {
                let temp = temporary(dir, contents)?;
                hook(Stage::BeforeReplace);
                match rename(&temp, &target) {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        let _ = delete_on_close(&temp);
                        Err(if exists_error(&error) { WriteError::Exists } else { error.into() })
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A throwaway folder, removed when the test ends.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
            let path = std::env::temp_dir().join(format!("still-safefs-{name}-{}-{nanos:x}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Scratch(path.canonicalize().unwrap())
        }
        fn path(&self, name: &str) -> PathBuf { self.0.join(name) }
        fn dir(&self) -> Dir { open_dir(&self.0).unwrap() }
        /// Names left in the folder other than the given ones (temporary files that should be gone).
        fn leftovers(&self, expected: &[&str]) -> Vec<String> {
            fs::read_dir(&self.0).unwrap().map(|item| item.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| !expected.contains(&name.as_str())).collect()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            set_hook(None);
            FORCE_UNSUPPORTED.with(|flag| flag.set(false));
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn set_hook(hook: Hook) {
        HOOK.with(|slot| *slot.borrow_mut() = hook);
    }

    fn approved(path: &Path) -> Expect {
        let mut opened = open_file(path, false).unwrap();
        let hash = sha256(&read_all(&mut opened.file, 1 << 20).unwrap());
        Expect::Existing { identity: opened.identity, hash }
    }

    #[test]
    fn opened_files_report_where_they_really_are() {
        let scratch = Scratch::new("real");
        fs::write(scratch.path("a.txt"), "a").unwrap();
        let opened = open_file(&scratch.path("a.txt"), false).unwrap();
        assert_eq!(opened.real, scratch.path("a.txt").canonicalize().unwrap());
        let dir = scratch.dir();
        assert_eq!(dir.real, scratch.0);
    }

    /// The path is swapped for a link to another file after opening: what was opened (and is read) is
    /// still the original file, and that's what the check sees.
    #[test]
    fn the_open_file_is_judged_not_the_path() {
        let scratch = Scratch::new("judged");
        fs::write(scratch.path("notes.txt"), "harmless").unwrap();
        fs::write(scratch.path(".env"), "secret").unwrap();
        let mut opened = open_file(&scratch.path("notes.txt"), false).unwrap();
        fs::rename(scratch.path("notes.txt"), scratch.path("moved.txt")).unwrap();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(scratch.path(".env"), scratch.path("notes.txt")).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(scratch.path(".env"), scratch.path("notes.txt")).is_ok();
        assert_eq!(String::from_utf8(read_all(&mut opened.file, 100).unwrap()).unwrap(), "harmless");
        let now = sys::real_path(&opened.file).unwrap();
        assert_eq!(now.file_name().unwrap(), "moved.txt", "the open file is followed, not the name");
        if !linked { println!("SKIPPED link part: this machine doesn't allow creating symlinks") }
    }

    #[test]
    fn a_link_in_the_last_part_is_never_followed() {
        let scratch = Scratch::new("nofollow");
        fs::write(scratch.path("target.txt"), "secret").unwrap();
        fs::create_dir(scratch.path("folder")).unwrap();
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(scratch.path("target.txt"), scratch.path("link.txt")).is_ok()
            && std::os::unix::fs::symlink(scratch.path("folder"), scratch.path("dirlink")).is_ok();
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(scratch.path("target.txt"), scratch.path("link.txt")).is_ok()
            && std::os::windows::fs::symlink_dir(scratch.path("folder"), scratch.path("dirlink")).is_ok();
        if !made {
            println!("SKIPPED link checks: this machine doesn't allow creating symlinks");
            return;
        }
        assert!(open_file(&scratch.path("link.txt"), false).is_err(), "a file link must not be opened");
        assert!(open_dir(&scratch.path("dirlink")).is_err(), "a folder link must not be opened");
        assert!(scratch.dir().child(OsStr::new("dirlink"), false).is_err());
        assert!(open_file(&scratch.path("folder"), false).is_err(), "a folder is not a file");
    }

    #[test]
    fn a_folder_replaced_by_another_with_the_same_name_has_a_different_identity() {
        let scratch = Scratch::new("diridentity");
        fs::create_dir(scratch.path("sub")).unwrap();
        let before = open_dir(&scratch.path("sub")).unwrap().identity;
        fs::rename(scratch.path("sub"), scratch.path("old")).unwrap();
        fs::create_dir(scratch.path("sub")).unwrap();
        let after = open_dir(&scratch.path("sub")).unwrap().identity;
        assert_ne!(before, after);
    }

    #[test]
    fn writing_the_approved_file_replaces_it_and_leaves_nothing_behind() {
        let scratch = Scratch::new("write");
        fs::write(scratch.path(".env"), "OLD=1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(scratch.path(".env"), fs::Permissions::from_mode(0o600)).unwrap();
        }
        let expect = approved(&scratch.path(".env"));
        write_in(&scratch.dir(), OsStr::new(".env"), b"NEW=2\n", &expect).unwrap();
        assert_eq!(fs::read_to_string(scratch.path(".env")).unwrap(), "NEW=2\n");
        assert_eq!(scratch.leftovers(&[".env"]), Vec::<String>::new());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(scratch.path(".env")).unwrap().permissions().mode() & 0o777, 0o600, "permissions are kept");
        }
    }

    #[test]
    fn changed_contents_or_a_different_file_are_refused_before_writing() {
        let scratch = Scratch::new("changed");
        fs::write(scratch.path(".env"), "OLD=1\n").unwrap();
        let expect = approved(&scratch.path(".env"));
        fs::write(scratch.path(".env"), "OTHER=1\n").unwrap();
        assert!(matches!(write_in(&scratch.dir(), OsStr::new(".env"), b"NEW\n", &expect), Err(WriteError::Changed)));
        assert_eq!(fs::read_to_string(scratch.path(".env")).unwrap(), "OTHER=1\n");
        // Same contents, but a different file under the name.
        fs::write(scratch.path(".env"), "OLD=1\n").unwrap();
        let expect = approved(&scratch.path(".env"));
        // Made while the approved file still exists, so it can't reuse its identity.
        fs::write(scratch.path("copy"), "OLD=1\n").unwrap();
        fs::rename(scratch.path("copy"), scratch.path(".env")).unwrap();
        assert!(matches!(write_in(&scratch.dir(), OsStr::new(".env"), b"NEW\n", &expect), Err(WriteError::Changed)));
        assert_eq!(fs::read_to_string(scratch.path(".env")).unwrap(), "OLD=1\n");
        assert_eq!(scratch.leftovers(&[".env"]), Vec::<String>::new());
    }

    /// Linux and macOS: a different file takes the name after the check, just before the swap. The swap
    /// notices, swaps back, and the other file ends up at its name, untouched.
    #[cfg(unix)]
    #[test]
    fn a_file_substituted_just_before_the_swap_is_swapped_back_untouched() {
        let scratch = Scratch::new("race");
        fs::write(scratch.path(".env"), "OLD=1\n").unwrap();
        let expect = approved(&scratch.path(".env"));
        let (target, other) = (scratch.path(".env"), scratch.path("other"));
        fs::write(&other, "SUBSTITUTE=1\n").unwrap();
        set_hook(Some(Box::new(move |stage| {
            if stage == Stage::BeforeReplace { fs::rename(&other, &target).unwrap() }
        })));
        let result = write_in(&scratch.dir(), OsStr::new(".env"), b"NEW=2\n", &expect);
        set_hook(None);
        assert!(matches!(result, Err(WriteError::Changed)), "{result:?}");
        assert_eq!(fs::read_to_string(scratch.path(".env")).unwrap(), "SUBSTITUTE=1\n");
        assert_eq!(scratch.leftovers(&[".env"]), Vec::<String>::new(), "the new contents are discarded");
    }

    /// Linux and macOS: the approved file is changed in place after its check. The swap notices by
    /// hashing what it swapped out, and swaps back.
    #[cfg(unix)]
    #[test]
    fn a_change_in_place_just_before_the_swap_is_swapped_back() {
        let scratch = Scratch::new("inplace");
        fs::write(scratch.path(".env"), "OLD=1\n").unwrap();
        let expect = approved(&scratch.path(".env"));
        let target = scratch.path(".env");
        set_hook(Some(Box::new(move |stage| {
            if stage == Stage::BeforeReplace { fs::OpenOptions::new().write(true).truncate(true).open(&target).unwrap().write_all(b"EDITED=1\n").unwrap() }
        })));
        let result = write_in(&scratch.dir(), OsStr::new(".env"), b"NEW=2\n", &expect);
        set_hook(None);
        assert!(matches!(result, Err(WriteError::Changed)), "{result:?}");
        assert_eq!(fs::read_to_string(scratch.path(".env")).unwrap(), "EDITED=1\n");
        assert_eq!(scratch.leftovers(&[".env"]), Vec::<String>::new());
    }

    /// Linux and macOS: the swap back fails too (the name vanished meanwhile). Nothing is deleted, and
    /// the unexpected file is kept at the reported path with its contents.
    #[cfg(unix)]
    #[test]
    fn a_failed_swap_back_deletes_nothing_and_reports_where_the_file_is() {
        let scratch = Scratch::new("swapback");
        fs::write(scratch.path(".env"), "OLD=1\n").unwrap();
        let expect = approved(&scratch.path(".env"));
        let (target, other, away) = (scratch.path(".env"), scratch.path("other"), scratch.path("moved-away"));
        fs::write(&other, "SUBSTITUTE=1\n").unwrap();
        let target2 = target.clone();
        set_hook(Some(Box::new(move |stage| match stage {
            Stage::BeforeReplace => fs::rename(&other, &target).unwrap(),
            Stage::BeforeSwapBack => fs::rename(&target2, &away).unwrap(),
            Stage::AfterMoveAside => {}
        })));
        let result = write_in(&scratch.dir(), OsStr::new(".env"), b"NEW=2\n", &expect);
        set_hook(None);
        let Err(WriteError::Kept(kept)) = result else { panic!("expected Kept, got {result:?}") };
        assert_eq!(kept.parent(), Some(scratch.0.as_path()));
        assert_eq!(fs::read_to_string(&kept).unwrap(), "SUBSTITUTE=1\n", "the unexpected file is kept intact");
        assert_eq!(fs::read_to_string(scratch.path("moved-away")).unwrap(), "NEW=2\n", "the new contents weren't deleted either");
    }

    /// Linux and macOS: no atomic swap on this file system. The write is refused, the original is untouched.
    #[cfg(unix)]
    #[test]
    fn no_atomic_swap_means_no_write() {
        let scratch = Scratch::new("unsupported");
        fs::write(scratch.path(".env"), "OLD=1\n").unwrap();
        let expect = approved(&scratch.path(".env"));
        FORCE_UNSUPPORTED.with(|flag| flag.set(true));
        let result = write_in(&scratch.dir(), OsStr::new(".env"), b"NEW=2\n", &expect);
        assert!(matches!(result, Err(WriteError::Unsupported)), "{result:?}");
        assert_eq!(fs::read_to_string(scratch.path(".env")).unwrap(), "OLD=1\n");
        assert_eq!(scratch.leftovers(&[".env"]), Vec::<String>::new());
        // A new file still works through the hard-link fallback, and still never replaces anything.
        write_in(&scratch.dir(), OsStr::new("new.env"), b"A=1\n", &Expect::Absent).unwrap();
        assert_eq!(fs::read_to_string(scratch.path("new.env")).unwrap(), "A=1\n");
        assert!(matches!(write_in(&scratch.dir(), OsStr::new("new.env"), b"B=2\n", &Expect::Absent), Err(WriteError::Exists)));
        assert_eq!(fs::read_to_string(scratch.path("new.env")).unwrap(), "A=1\n");
        assert_eq!(scratch.leftovers(&[".env", "new.env"]), Vec::<String>::new());
    }

    #[test]
    fn a_new_file_never_replaces_one_that_appeared_meanwhile() {
        let scratch = Scratch::new("absent");
        write_in(&scratch.dir(), OsStr::new(".env"), b"A=1\n", &Expect::Absent).unwrap();
        assert_eq!(fs::read_to_string(scratch.path(".env")).unwrap(), "A=1\n");
        let target = scratch.path("late.env");
        set_hook(Some(Box::new(move |stage| {
            if stage == Stage::BeforeReplace { fs::write(&target, "INTRUDER=1\n").unwrap() }
        })));
        let result = write_in(&scratch.dir(), OsStr::new("late.env"), b"B=2\n", &Expect::Absent);
        set_hook(None);
        assert!(matches!(result, Err(WriteError::Exists)), "{result:?}");
        assert_eq!(fs::read_to_string(scratch.path("late.env")).unwrap(), "INTRUDER=1\n");
        assert_eq!(scratch.leftovers(&[".env", "late.env"]), Vec::<String>::new());
    }

    /// Windows: while the approved file is being replaced, no one else can write, rename or delete it.
    #[cfg(windows)]
    #[test]
    fn windows_holds_the_approved_file_while_replacing_it() {
        let scratch = Scratch::new("winlock");
        fs::write(scratch.path(".env"), "OLD=1\n").unwrap();
        let expect = approved(&scratch.path(".env"));
        let target = scratch.path(".env");
        let other = scratch.path("other");
        fs::write(&other, "SUBSTITUTE=1\n").unwrap();
        let checked = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = checked.clone();
        set_hook(Some(Box::new(move |stage| {
            if stage == Stage::BeforeReplace {
                assert!(fs::OpenOptions::new().write(true).open(&target).is_err(), "writing must be blocked");
                assert!(fs::rename(&target, target.with_extension("moved")).is_err(), "renaming must be blocked");
                assert!(fs::remove_file(&target).is_err(), "deleting must be blocked");
                assert!(fs::rename(&other, &target).is_err(), "replacing must be blocked");
                seen.set(true);
            }
        })));
        let result = write_in(&scratch.dir(), OsStr::new(".env"), b"NEW=2\n", &expect);
        set_hook(None);
        assert!(checked.get());
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(fs::read_to_string(scratch.path(".env")).unwrap(), "NEW=2\n");
        assert_eq!(scratch.leftovers(&[".env", "other"]), Vec::<String>::new());
    }

    /// Windows: a new file takes the name after the original was moved aside. Nothing is overwritten:
    /// the newcomer stays, and the original is kept at the reported path.
    #[cfg(windows)]
    #[test]
    fn windows_never_overwrites_a_file_that_took_the_name_meanwhile() {
        let scratch = Scratch::new("winkept");
        fs::write(scratch.path(".env"), "OLD=1\n").unwrap();
        let expect = approved(&scratch.path(".env"));
        let target = scratch.path(".env");
        set_hook(Some(Box::new(move |stage| {
            if stage == Stage::AfterMoveAside { fs::write(&target, "INTRUDER=1\n").unwrap() }
        })));
        let result = write_in(&scratch.dir(), OsStr::new(".env"), b"NEW=2\n", &expect);
        set_hook(None);
        let Err(WriteError::Kept(kept)) = result else { panic!("expected Kept, got {result:?}") };
        assert_eq!(fs::read_to_string(scratch.path(".env")).unwrap(), "INTRUDER=1\n");
        assert_eq!(fs::read_to_string(&kept).unwrap(), "OLD=1\n", "the original is kept intact");
    }
}
