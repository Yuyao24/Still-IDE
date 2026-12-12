//! Step 8: keeping Still's commit-signing key readable only by the person who owns it.
//!
//! `protect` restricts the private key file and then checks the result independently; it
//! succeeds only once the check passes. `check` looks without changing anything. Neither reads,
//! copies, moves, deletes or recreates the key, and neither follows a symbolic link, junction or
//! other reparse point: a link is refused, never resolved.
//!
//! - macOS and Linux: a regular file owned by this user, mode exactly 0600.
//! - Windows: a regular file (not a reparse point) owned by this user's SID, whose access list
//!   doesn't inherit anything and holds exactly one rule: allow full control to that SID. The
//!   effective rights it leaves to Everyone, Authenticated Users and Users are checked to be none.
//!
//! Failure reasons are short and never contain any part of the key.

use std::path::Path;

/// Restricts the file to its owner, then verifies it. Err carries a short reason.
pub fn protect(private: &Path) -> Result<(), String> {
    imp::protect(private)
}

/// Verifies without changing anything. Err carries a short reason (what needs fixing).
pub fn check(private: &Path) -> Result<(), String> {
    imp::check(private)
}

/// Windows access rights, as numbers so the rule below can be tested on every platform.
const READ_CONTROL_RIGHT: u32 = 0x0002_0000;
const WRITE_DAC_RIGHT: u32 = 0x0004_0000;
const WRITE_OWNER_RIGHT: u32 = 0x0008_0000;

/// The rights to request when opening the key to protect it. The owner of a file may always read
/// and replace its access list (implicit READ_CONTROL and WRITE_DAC), even when its own rule grants
/// only Modify, as Windows OpenSSH's ssh-keygen leaves new keys. WRITE_OWNER is not implied by
/// ownership and isn't needed to keep the same owner, so it is asked for only when the owner has
/// to change; asking for it anyway makes the whole open fail for an ordinary (non-elevated) user.
#[cfg_attr(not(windows), allow(dead_code))]
fn rights_to_request(owner_is_user: bool) -> u32 {
    if owner_is_user {
        READ_CONTROL_RIGHT | WRITE_DAC_RIGHT
    } else {
        READ_CONTROL_RIGHT | WRITE_DAC_RIGHT | WRITE_OWNER_RIGHT
    }
}

/// Err if something is at `path` and it is a symbolic link or reparse point (never followed).
/// A missing file is fine: the caller is about to create it.
pub fn refuse_link(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if is_link(&meta) => Err("it is a link, not a file".into()),
        _ => Ok(()),
    }
}

fn is_link(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true; // FILE_ATTRIBUTE_REPARSE_POINT: a junction or other reparse point
        }
    }
    false
}

#[cfg(unix)]
mod imp {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::path::Path;

    fn uid() -> u32 {
        // SAFETY: geteuid has no preconditions and can't fail.
        unsafe { libc::geteuid() }
    }

    fn describe(meta: &std::fs::Metadata) -> Result<(), String> {
        if super::is_link(meta) {
            return Err("it is a link, not a file".into());
        }
        if !meta.file_type().is_file() {
            return Err("it isn't a regular file".into());
        }
        if meta.uid() != uid() {
            return Err("it belongs to another user".into());
        }
        let mode = meta.permissions().mode() & 0o7777;
        if mode != 0o600 {
            return Err(format!("its permissions are {mode:03o}, not 600"));
        }
        Ok(())
    }

    pub fn check(private: &Path) -> Result<(), String> {
        let meta = std::fs::symlink_metadata(private).map_err(|_| "the key file can't be found".to_string())?;
        describe(&meta)
    }

    pub fn protect(private: &Path) -> Result<(), String> {
        let before = std::fs::symlink_metadata(private).map_err(|_| "the key file can't be found".to_string())?;
        if super::is_link(&before) {
            return Err("it is a link, not a file".into());
        }
        if !before.file_type().is_file() {
            return Err("it isn't a regular file".into());
        }
        // Open without following a link (O_NOFOLLOW), so a link swapped in after the check above
        // is refused rather than followed; the mode is then set on this handle. Nothing is read.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(private)
            .map_err(|error| if error.raw_os_error() == Some(libc::ELOOP) { "it is a link, not a file".to_string() } else { format!("it couldn't be opened ({})", error.kind()) })?;
        let opened = file.metadata().map_err(|error| format!("it couldn't be checked ({})", error.kind()))?;
        if opened.dev() != before.dev() || opened.ino() != before.ino() {
            return Err("the file changed while it was being protected".into());
        }
        if opened.uid() != uid() {
            return Err("it belongs to another user".into());
        }
        if opened.permissions().mode() & 0o7777 != 0o600 {
            file.set_permissions(std::fs::Permissions::from_mode(0o600)).map_err(|error| format!("its permissions couldn't be changed ({})", error.kind()))?;
        }
        // Verify independently: the open file, and the path still naming that same file.
        describe(&file.metadata().map_err(|error| format!("it couldn't be checked ({})", error.kind()))?)?;
        let after = std::fs::symlink_metadata(private).map_err(|_| "the key file can't be found".to_string())?;
        if after.dev() != opened.dev() || after.ino() != opened.ino() {
            return Err("the file changed while it was being protected".into());
        }
        describe(&after)
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::Authorization::{GetEffectiveRightsFromAclW, GetSecurityInfo, SetSecurityInfo, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W};
    use windows_sys::Win32::Security::{
        AddAccessAllowedAceEx, CreateWellKnownSid, EqualSid, GetAce, GetLengthSid, GetSecurityDescriptorControl, GetTokenInformation, InitializeAcl, TokenUser, WinAuthenticatedUserSid, WinBuiltinUsersSid, WinWorldSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_REVISION, DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSID, SECURITY_MAX_SID_SIZE, SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER, WELL_KNOWN_SID_TYPE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ALL_ACCESS, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, READ_CONTROL,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

    /// A handle closed on drop.
    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful open and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Memory Windows allocated with LocalAlloc, freed on drop.
    struct Local(*mut core::ffi::c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the pointer came from a Windows call that documents LocalFree.
                unsafe { LocalFree(self.0) };
            }
        }
    }

    /// The current user's SID, from the process token (no command, no name lookup).
    pub(super) fn user_sid() -> Result<Vec<u8>, String> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: valid out pointer; the pseudo-handle from GetCurrentProcess needs no closing.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(format!("Windows didn't say who you are (error {})", last_error()));
        }
        let token = Handle(token);
        let mut needed = 0u32;
        // SAFETY: size query with a null buffer, as documented.
        unsafe { GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &mut needed) };
        if needed == 0 {
            return Err(format!("Windows didn't say who you are (error {})", last_error()));
        }
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        // SAFETY: the buffer holds at least `needed` bytes and is 8-byte aligned.
        if unsafe { GetTokenInformation(token.0, TokenUser, buffer.as_mut_ptr().cast(), needed, &mut needed) } == 0 {
            return Err(format!("Windows didn't say who you are (error {})", last_error()));
        }
        // SAFETY: GetTokenInformation(TokenUser) filled the buffer with a TOKEN_USER whose SID
        // points inside the same buffer.
        let sid = unsafe { (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
        Ok(sid_bytes(sid))
    }

    fn sid_bytes(sid: PSID) -> Vec<u8> {
        // SAFETY: `sid` is a valid SID; GetLengthSid gives its exact size.
        let len = unsafe { GetLengthSid(sid) } as usize;
        // SAFETY: the SID is `len` bytes long.
        unsafe { std::slice::from_raw_parts(sid as *const u8, len) }.to_vec()
    }

    pub(super) fn well_known(kind: WELL_KNOWN_SID_TYPE) -> Result<Vec<u8>, String> {
        let mut sid = vec![0u8; SECURITY_MAX_SID_SIZE as usize];
        let mut len = SECURITY_MAX_SID_SIZE;
        // SAFETY: the buffer is SECURITY_MAX_SID_SIZE bytes, as documented.
        if unsafe { CreateWellKnownSid(kind, std::ptr::null_mut(), sid.as_mut_ptr().cast(), &mut len) } == 0 {
            return Err(format!("Windows couldn't name a group (error {})", last_error()));
        }
        sid.truncate(len as usize);
        Ok(sid)
    }

    fn last_error() -> i32 {
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    /// Opens the file itself, never what a link or junction points to (FILE_FLAG_OPEN_REPARSE_POINT),
    /// with only the rights needed to read or change its security. The contents are never read.
    /// `purpose` finishes "Windows denied opening it …" so a refusal says which step it was.
    fn open(path: &Path, access: u32, purpose: &str) -> Result<Handle, String> {
        let name = wide(path);
        // SAFETY: `name` is NUL-terminated; the other arguments are documented values.
        let handle = unsafe { CreateFileW(name.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS, std::ptr::null_mut()) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(match last_error() {
                2 | 3 => "the key file can't be found".to_string(),
                5 => format!("Windows denied opening it {purpose}"),
                code => format!("it couldn't be opened {purpose} (error {code})"),
            });
        }
        let handle = Handle(handle);
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: valid handle and out pointer.
        if unsafe { GetFileInformationByHandle(handle.0, &mut info) } == 0 {
            return Err(format!("it couldn't be checked (error {})", last_error()));
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("it is a link, not a file".into());
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            return Err("it isn't a regular file".into());
        }
        Ok(handle)
    }

    /// Reads the owner and access list from the open file and checks every rule of Step 8.
    fn verify(handle: &Handle, user: &[u8]) -> Result<(), String> {
        let mut owner: PSID = std::ptr::null_mut();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: valid handle and out pointers; the descriptor is freed by `Local`.
        let status = unsafe { GetSecurityInfo(handle.0, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut descriptor) };
        if status != ERROR_SUCCESS {
            return Err(format!("its permissions couldn't be read (error {status})"));
        }
        let _descriptor = Local(descriptor);
        let user_sid = user.as_ptr() as PSID;
        // SAFETY: both SIDs are valid for the duration of the call.
        if owner.is_null() || unsafe { EqualSid(owner, user_sid) } == 0 {
            return Err("it is owned by another account".into());
        }
        let mut control = 0u16;
        let mut revision = 0u32;
        // SAFETY: valid descriptor and out pointers.
        if unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) } == 0 {
            return Err(format!("its permissions couldn't be read (error {})", last_error()));
        }
        if control & SE_DACL_PROTECTED == 0 {
            return Err("it still inherits permissions from its folder".into());
        }
        if dacl.is_null() {
            return Err("it has no access list, so everyone can open it".into());
        }
        // SAFETY: a non-null DACL from GetSecurityInfo.
        let count = unsafe { (*dacl).AceCount };
        if count != 1 {
            return Err(format!("it has {count} access rules, not one"));
        }
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: index 0 exists (count is 1).
        if unsafe { GetAce(dacl, 0, &mut ace) } == 0 {
            return Err(format!("its permissions couldn't be read (error {})", last_error()));
        }
        // SAFETY: GetAce returned a pointer to an ACE inside the DACL; the header is common to all.
        let header = unsafe { &*(ace as *const ACE_HEADER) };
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE || u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            return Err("its access rule isn't a plain allow rule".into());
        }
        // SAFETY: an ACCESS_ALLOWED_ACE, whose SID starts at SidStart.
        let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
        let sid = std::ptr::addr_of!(allowed.SidStart) as PSID;
        // SAFETY: both SIDs are valid.
        if unsafe { EqualSid(sid, user_sid) } == 0 {
            return Err("its access rule is for another account".into());
        }
        if allowed.Mask & FILE_ALL_ACCESS != FILE_ALL_ACCESS {
            return Err("its access rule doesn't give you full control".into());
        }
        // Effective access, as Windows computes it from this list.
        let rights = |sid: &[u8]| -> Result<u32, String> {
            let trustee = TRUSTEE_W { pMultipleTrustee: std::ptr::null_mut(), MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE, TrusteeForm: TRUSTEE_IS_SID, TrusteeType: TRUSTEE_IS_UNKNOWN, ptstrName: sid.as_ptr() as *mut u16 };
            let mut mask = 0u32;
            // SAFETY: valid DACL, trustee (its SID outlives the call) and out pointer.
            let status = unsafe { GetEffectiveRightsFromAclW(dacl, &trustee, &mut mask) };
            if status != ERROR_SUCCESS {
                return Err(format!("its effective access couldn't be computed (error {status})"));
            }
            Ok(mask)
        };
        let mine = rights(user)?;
        if mine & (FILE_GENERIC_READ | FILE_GENERIC_WRITE) != (FILE_GENERIC_READ | FILE_GENERIC_WRITE) {
            return Err("you couldn't read and write it".into());
        }
        for (group, name) in [(WinWorldSid, "Everyone"), (WinAuthenticatedUserSid, "Authenticated Users"), (WinBuiltinUsersSid, "Users")] {
            if rights(&well_known(group)?)? != 0 {
                return Err(format!("{name} can still open it"));
            }
        }
        Ok(())
    }

    pub fn check(private: &Path) -> Result<(), String> {
        let handle = open(private, READ_CONTROL, "to read its permissions")?;
        verify(&handle, &user_sid()?)
    }

    /// Whether the open file's owner is `user`.
    fn owned_by(handle: &Handle, user: &[u8]) -> Result<bool, String> {
        let mut owner: PSID = std::ptr::null_mut();
        let mut descriptor: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: valid handle and out pointers; the descriptor is freed by `Local`.
        let status = unsafe { GetSecurityInfo(handle.0, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut descriptor) };
        if status != ERROR_SUCCESS {
            return Err(format!("its owner couldn't be read (error {status})"));
        }
        let _descriptor = Local(descriptor);
        // SAFETY: both SIDs are valid for the duration of the call.
        Ok(!owner.is_null() && unsafe { EqualSid(owner, user.as_ptr() as PSID) } != 0)
    }

    pub fn protect(private: &Path) -> Result<(), String> {
        let user = user_sid()?;
        // First only what is needed to read the owner and replace the access list.
        let handle = open(private, super::rights_to_request(true), "to change its permissions")?;
        let owner_is_user = owned_by(&handle, &user)?;
        // Only when the owner really differs: reopen asking to change the owner too.
        let handle = if owner_is_user {
            handle
        } else {
            drop(handle);
            open(private, super::rights_to_request(false), "to change its owner").map_err(|reason| format!("it is owned by another account and {reason}"))?
        };
        // One rule: allow full control to this user. Protected, so nothing is inherited.
        let size = std::mem::size_of::<ACL>() + std::mem::size_of::<ACCESS_ALLOWED_ACE>() - std::mem::size_of::<u32>() + user.len();
        let mut acl = vec![0u64; size.div_ceil(8)];
        let acl_ptr = acl.as_mut_ptr() as *mut ACL;
        // SAFETY: the buffer is `size` bytes, enough for the header and one allow rule with this SID.
        unsafe {
            if InitializeAcl(acl_ptr, size as u32, ACL_REVISION) == 0 || AddAccessAllowedAceEx(acl_ptr, ACL_REVISION, 0, FILE_ALL_ACCESS, user.as_ptr() as PSID) == 0 {
                return Err(format!("the new permissions couldn't be built (error {})", last_error()));
            }
        }
        // The owner is set only when it has to change; the group and SACL are left alone.
        let (information, owner) = if owner_is_user {
            (DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, std::ptr::null_mut())
        } else {
            (OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, user.as_ptr() as PSID)
        };
        // SAFETY: valid handle, DACL and (when given) owner SID.
        let status = unsafe { SetSecurityInfo(handle.0, SE_FILE_OBJECT, information, owner, std::ptr::null_mut(), acl_ptr, std::ptr::null()) };
        if status != ERROR_SUCCESS {
            let what = if owner_is_user { "its permissions" } else { "its owner and permissions" };
            return Err(match status {
                5 => format!("Windows denied changing {what}"),
                1307 => "Windows wouldn't make you its owner".to_string(),
                code => format!("Windows refused to change {what} (error {code})"),
            });
        }
        // Success is not proof: read it back and check everything.
        verify(&handle, &user)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        // A space in the path on purpose (as in "C:\Users\First Last").
        let dir = std::env::temp_dir().join(format!("still key {name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Stand-in key contents: random bytes, compared in memory and never printed.
    fn contents() -> Vec<u8> {
        use ring::rand::SecureRandom;
        let mut bytes = vec![0u8; 400];
        ring::rand::SystemRandom::new().fill(&mut bytes).unwrap();
        bytes
    }

    fn same(path: &Path, expected: &[u8]) -> bool {
        std::fs::read(path).map(|bytes| bytes == expected).unwrap_or(false)
    }

    #[test]
    fn write_owner_is_requested_only_when_the_owner_must_change() {
        let keep = rights_to_request(true);
        assert_eq!(keep & WRITE_OWNER_RIGHT, 0, "no WRITE_OWNER when the owner is already this user");
        assert_eq!(keep, READ_CONTROL_RIGHT | WRITE_DAC_RIGHT, "just enough to read the owner and replace the access list");
        let change = rights_to_request(false);
        assert_eq!(change, READ_CONTROL_RIGHT | WRITE_DAC_RIGHT | WRITE_OWNER_RIGHT);
    }

    #[test]
    fn a_missing_file_is_not_protected_and_isnt_created() {
        let dir = dir("missing");
        let key = dir.join("still_signing");
        assert!(check(&key).is_err());
        assert!(protect(&key).is_err());
        assert!(!key.exists());
        assert!(refuse_link(&key).is_ok(), "a missing file may be created");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_directory_is_refused() {
        let dir = dir("folder");
        let key = dir.join("still_signing");
        std::fs::create_dir(&key).unwrap();
        assert!(check(&key).is_err());
        assert!(protect(&key).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        fn mode(path: &Path) -> u32 {
            std::fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
        }

        #[test]
        fn an_open_key_becomes_0600_with_its_contents_unchanged() {
            let dir = dir("open");
            let key = dir.join("still_signing");
            let bytes = contents();
            std::fs::write(&key, &bytes).unwrap();
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(check(&key).unwrap_err(), "its permissions are 644, not 600");
            assert_eq!(mode(&key), 0o644, "checking changes nothing");
            protect(&key).unwrap();
            assert_eq!(mode(&key), 0o600);
            assert!(same(&key, &bytes), "the contents are unchanged");
            check(&key).unwrap();
            // Protecting again is harmless.
            protect(&key).unwrap();
            assert!(same(&key, &bytes));
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn any_extra_bit_is_removed() {
            let dir = dir("bits");
            let key = dir.join("still_signing");
            std::fs::write(&key, contents()).unwrap();
            for open in [0o640, 0o604, 0o700, 0o4600, 0o400] {
                std::fs::set_permissions(&key, std::fs::Permissions::from_mode(open)).unwrap();
                assert!(check(&key).is_err(), "{open:o} must not pass");
                protect(&key).unwrap();
                assert_eq!(mode(&key), 0o600, "from {open:o}");
            }
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn a_key_owned_by_another_account_is_refused() {
            // Needs root to give a file away; elsewhere there is nothing to set up.
            // SAFETY: geteuid has no preconditions.
            if unsafe { libc::geteuid() } != 0 {
                println!("SKIP: only root can give a file to another account");
                return;
            }
            let dir = dir("owner");
            let key = dir.join("still_signing");
            let bytes = contents();
            std::fs::write(&key, &bytes).unwrap();
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::os::unix::fs::chown(&key, Some(65534), None).unwrap();
            assert_eq!(check(&key).unwrap_err(), "it belongs to another user");
            assert_eq!(protect(&key).unwrap_err(), "it belongs to another user");
            assert_eq!(mode(&key), 0o644, "nothing was changed");
            assert!(same(&key, &bytes));
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn a_symbolic_link_is_refused_and_its_target_untouched() {
            let dir = dir("link");
            let target = dir.join("elsewhere");
            let bytes = contents();
            std::fs::write(&target, &bytes).unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
            let key = dir.join("still_signing");
            std::os::unix::fs::symlink(&target, &key).unwrap();
            assert_eq!(refuse_link(&key).unwrap_err(), "it is a link, not a file");
            assert_eq!(check(&key).unwrap_err(), "it is a link, not a file");
            assert_eq!(protect(&key).unwrap_err(), "it is a link, not a file");
            assert_eq!(mode(&target), 0o644, "the link's target keeps its permissions");
            assert!(same(&target, &bytes));
            // A dangling link is refused too.
            std::fs::remove_file(&target).unwrap();
            assert!(refuse_link(&key).is_err());
            assert!(protect(&key).is_err());
            assert!(!target.exists(), "nothing was created through the link");
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[cfg(windows)]
    mod windows {
        use super::*;
        use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE, LUID};
        use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SetNamedSecurityInfoW, SE_FILE_OBJECT};
        use windows_sys::Win32::Security::{
            AddAccessAllowedAceEx, EqualSid, GetAce, GetSecurityDescriptorControl, GetTokenInformation, InitializeAcl, LookupPrivilegeValueW, TokenPrivileges, WinBuiltinAdministratorsSid, WinLocalSystemSid, WinWorldSid, ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, DACL_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSID, SE_DACL_PROTECTED, SE_PRIVILEGE_ENABLED, TOKEN_QUERY,
        };
        use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_ALL_ACCESS, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, READ_CONTROL, WRITE_DAC, WRITE_OWNER};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        /// The "Modify" right as icacls shows it, (M): read, write, execute and delete, but not
        /// change permissions or take ownership.
        const MODIFY: u32 = 0x0013_01BF;

        /// Sets the file's owner to this user and a protected access list with `rules`, as Windows
        /// OpenSSH's ssh-keygen leaves a new key. Works while the file still inherits full control.
        fn set_acl(path: &Path, rules: &[(&[u8], u32)]) {
            let user = super::super::imp::user_sid().unwrap();
            let size = std::mem::size_of::<ACL>() + rules.iter().map(|(sid, _)| std::mem::size_of::<ACCESS_ALLOWED_ACE>() - 4 + sid.len()).sum::<usize>();
            let mut acl = vec![0u64; size.div_ceil(8)];
            let acl_ptr = acl.as_mut_ptr() as *mut ACL;
            let name = wide(path);
            unsafe {
                assert_ne!(InitializeAcl(acl_ptr, size as u32, ACL_REVISION), 0);
                for (sid, mask) in rules {
                    assert_ne!(AddAccessAllowedAceEx(acl_ptr, ACL_REVISION, 0, *mask, sid.as_ptr() as PSID), 0);
                }
                assert_eq!(SetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, user.as_ptr() as PSID, std::ptr::null_mut(), acl_ptr, std::ptr::null()), ERROR_SUCCESS);
            }
        }

        /// The single rule's access mask and whether it is for this user (read independently, by name).
        fn only_rule(path: &Path) -> (u32, bool) {
            let user = super::super::imp::user_sid().unwrap();
            let name = wide(path);
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut descriptor: *mut core::ffi::c_void = std::ptr::null_mut();
            unsafe {
                assert_eq!(GetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut descriptor), ERROR_SUCCESS);
                assert_eq!((*dacl).AceCount, 1);
                let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
                assert_ne!(GetAce(dacl, 0, &mut ace), 0);
                let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
                let result = (allowed.Mask, EqualSid(std::ptr::addr_of!(allowed.SidStart) as PSID, user.as_ptr() as PSID) != 0);
                LocalFree(descriptor);
                result
            }
        }

        /// Opens the file the way `protect` does, asking for `access`. Ok, or the Windows error code.
        fn try_open(path: &Path, access: u32) -> Result<(), i32> {
            let name = wide(path);
            let handle = unsafe { CreateFileW(name.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS, std::ptr::null_mut()) };
            if handle == INVALID_HANDLE_VALUE {
                return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
            }
            unsafe { CloseHandle(handle) };
            Ok(())
        }

        /// Whether this process has a privilege enabled that overrides file security
        /// (take ownership, restore or backup): then Windows grants WRITE_OWNER anyway.
        fn file_security_overridden() -> bool {
            unsafe {
                let mut token: HANDLE = std::ptr::null_mut();
                if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 { return false }
                let mut needed = 0u32;
                GetTokenInformation(token, TokenPrivileges, std::ptr::null_mut(), 0, &mut needed);
                let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
                let ok = GetTokenInformation(token, TokenPrivileges, buffer.as_mut_ptr().cast(), needed, &mut needed) != 0;
                CloseHandle(token);
                if !ok { return false }
                let count = *(buffer.as_ptr() as *const u32) as usize;
                let first = (buffer.as_ptr() as *const u8).add(4) as *const LUID_AND_ATTRIBUTES;
                let held: Vec<LUID_AND_ATTRIBUTES> = (0..count).map(|index| std::ptr::read_unaligned(first.add(index))).collect();
                ["SeTakeOwnershipPrivilege", "SeRestorePrivilege", "SeBackupPrivilege"].iter().any(|name| {
                    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
                    let mut luid = LUID { LowPart: 0, HighPart: 0 };
                    LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) != 0
                        && held.iter().any(|entry| entry.Luid.LowPart == luid.LowPart && entry.Luid.HighPart == luid.HighPart && entry.Attributes & SE_PRIVILEGE_ENABLED != 0)
                })
            }
        }

        #[test]
        fn the_rights_rule_uses_the_real_windows_values() {
            assert_eq!(super::super::READ_CONTROL_RIGHT, READ_CONTROL);
            assert_eq!(super::super::WRITE_DAC_RIGHT, WRITE_DAC);
            assert_eq!(super::super::WRITE_OWNER_RIGHT, WRITE_OWNER);
        }

        #[test]
        fn the_reported_key_acl_is_protected_without_changing_its_owner() {
            // The access list from the report: Administrators (F), SYSTEM (F), the user (M), owned by
            // the user, nothing inherited.
            let dir = dir("reported");
            let key = dir.join("still_signing");
            let bytes = contents();
            std::fs::write(&key, &bytes).unwrap();
            let user = super::super::imp::user_sid().unwrap();
            let admins = super::super::imp::well_known(WinBuiltinAdministratorsSid).unwrap();
            let system = super::super::imp::well_known(WinLocalSystemSid).unwrap();
            set_acl(&key, &[(&admins, FILE_ALL_ACCESS), (&system, FILE_ALL_ACCESS), (&user, MODIFY)]);
            assert_eq!(inspect(&key), (true, 3, true), "protected, three rules, owned by this user");
            assert_eq!(check(&key).unwrap_err(), "it has 3 access rules, not one");
            protect(&key).unwrap();
            assert_eq!(inspect(&key), (true, 1, true), "protected, one rule, still owned by this user");
            let (mask, mine) = only_rule(&key);
            assert!(mine, "the one rule is for this user");
            assert_eq!(mask & FILE_ALL_ACCESS, FILE_ALL_ACCESS, "with full control");
            check(&key).unwrap();
            assert!(same(&key, &bytes), "the contents are unchanged");
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn the_old_write_owner_request_fails_where_the_new_one_succeeds() {
            // The user owns the file and has only Modify; no group rule could grant WRITE_OWNER, so
            // this reproduces the report even on an administrator account.
            let dir = dir("old request");
            let key = dir.join("still_signing");
            let bytes = contents();
            std::fs::write(&key, &bytes).unwrap();
            let user = super::super::imp::user_sid().unwrap();
            set_acl(&key, &[(&user, MODIFY)]);
            if file_security_overridden() {
                println!("SKIP (old request): this process has take-ownership, restore or backup enabled, so Windows grants WRITE_OWNER regardless");
            } else {
                assert_eq!(try_open(&key, READ_CONTROL | WRITE_DAC | WRITE_OWNER), Err(5), "the old request (with WRITE_OWNER) is denied");
            }
            assert_eq!(try_open(&key, super::super::rights_to_request(true)), Ok(()), "the new request (owner's implicit rights only) is allowed");
            protect(&key).unwrap();
            assert_eq!(inspect(&key), (true, 1, true));
            let (mask, mine) = only_rule(&key);
            assert!(mine && mask & FILE_ALL_ACCESS == FILE_ALL_ACCESS);
            assert!(same(&key, &bytes), "the contents are unchanged");
            std::fs::remove_dir_all(&dir).ok();
        }


        fn wide(path: &Path) -> Vec<u16> {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str().encode_wide().chain(Some(0)).collect()
        }

        /// An independent look at the file by name (the code under test works on a handle):
        /// (inheritance protected, number of rules, owned by this user).
        fn inspect(path: &Path) -> (bool, u16, bool) {
            let user = super::super::imp::user_sid().unwrap();
            let name = wide(path);
            let mut owner: PSID = std::ptr::null_mut();
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut descriptor: *mut core::ffi::c_void = std::ptr::null_mut();
            unsafe {
                assert_eq!(GetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut descriptor), ERROR_SUCCESS);
                let mut control = 0u16;
                let mut revision = 0u32;
                GetSecurityDescriptorControl(descriptor, &mut control, &mut revision);
                let result = (control & SE_DACL_PROTECTED != 0, if dacl.is_null() { 0 } else { (*dacl).AceCount }, EqualSid(owner, user.as_ptr() as PSID) != 0);
                LocalFree(descriptor);
                result
            }
        }

        #[test]
        fn a_new_file_inherits_and_is_not_yet_protected() {
            let dir = dir("inherit");
            let key = dir.join("still_signing");
            std::fs::write(&key, contents()).unwrap();
            let (protected, _, _) = inspect(&key);
            assert!(!protected, "a fresh file in the temporary folder inherits its folder's rules");
            assert!(check(&key).is_err(), "and the check says it needs protecting");
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn protecting_leaves_one_rule_for_this_user_and_no_inheritance() {
            let dir = dir("protect");
            assert!(dir.to_string_lossy().contains(' '), "the path has a space in it");
            let key = dir.join("still_signing");
            let bytes = contents();
            std::fs::write(&key, &bytes).unwrap();
            protect(&key).unwrap();
            assert_eq!(inspect(&key), (true, 1, true), "protected, one rule, owned by this user");
            check(&key).unwrap();
            assert!(same(&key, &bytes), "the contents are unchanged");
            // Protecting again is harmless.
            protect(&key).unwrap();
            assert!(same(&key, &bytes));
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn an_extra_rule_for_everyone_is_rejected() {
            let dir = dir("extra");
            let key = dir.join("still_signing");
            std::fs::write(&key, contents()).unwrap();
            protect(&key).unwrap();
            // Add "Everyone: read" next to the user's rule, still without inheritance.
            let user = super::super::imp::user_sid().unwrap();
            let everyone = super::super::imp::well_known(WinWorldSid).unwrap();
            let size = std::mem::size_of::<ACL>() + 2 * (std::mem::size_of::<ACCESS_ALLOWED_ACE>() - 4) + user.len() + everyone.len();
            let mut acl = vec![0u64; size.div_ceil(8)];
            let acl_ptr = acl.as_mut_ptr() as *mut ACL;
            unsafe {
                assert_ne!(InitializeAcl(acl_ptr, size as u32, ACL_REVISION), 0);
                assert_ne!(AddAccessAllowedAceEx(acl_ptr, ACL_REVISION, 0, FILE_ALL_ACCESS, user.as_ptr() as PSID), 0);
                assert_ne!(AddAccessAllowedAceEx(acl_ptr, ACL_REVISION, 0, FILE_GENERIC_READ, everyone.as_ptr() as PSID), 0);
                let name = wide(&key);
                assert_eq!(SetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), acl_ptr, std::ptr::null()), ERROR_SUCCESS);
            }
            assert_eq!(inspect(&key).1, 2);
            assert!(check(&key).is_err(), "two rules must not pass");
            protect(&key).unwrap();
            assert_eq!(inspect(&key), (true, 1, true), "protecting again removes the extra rule");
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn a_symbolic_link_is_refused_if_one_can_be_made() {
            let dir = dir("link");
            let target = dir.join("elsewhere");
            let bytes = contents();
            std::fs::write(&target, &bytes).unwrap();
            let key = dir.join("still_signing");
            if std::os::windows::fs::symlink_file(&target, &key).is_err() {
                println!("SKIP: this account can't create symbolic links (needs Developer Mode or the privilege)");
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
            let before = inspect(&target);
            assert_eq!(refuse_link(&key).unwrap_err(), "it is a link, not a file");
            assert_eq!(check(&key).unwrap_err(), "it is a link, not a file");
            assert_eq!(protect(&key).unwrap_err(), "it is a link, not a file");
            assert_eq!(inspect(&target), before, "the target's permissions are untouched");
            assert!(same(&target, &bytes));
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}
