//! Everything Still keeps in the system's credential store, found and removed together when Still is
//! uninstalled: AI keys, database passwords and run variables. They all share one service name, so
//! they're found by it, and no list of names is needed. Values are never read or printed.

use crate::workspace::Result;

const SERVICE: &str = "dev.still.editor";

/// The credential store, as the person knows it.
const STORE: &str = if cfg!(windows) { "Windows Credential Manager" } else if cfg!(target_os = "macos") { "the macOS Keychain" } else { "the system keyring" };

/// What the uninstall plan says about them, or None when there are none.
pub fn describe() -> Result<Option<String>> {
    Ok(any(SERVICE)?.then(|| format!("Saved API keys, database passwords and run variables in {STORE}")))
}

/// Removes them all. Fails when any is left.
pub fn remove() -> Result<()> {
    remove_in(SERVICE)?;
    if any(SERVICE)? { Err(format!("Some saved passwords and keys are still in {STORE}.")) } else { Ok(()) }
}

#[cfg(windows)]
mod store {
    use super::Result;
    use windows_sys::Win32::{
        Foundation::{GetLastError, ERROR_NOT_FOUND},
        Security::Credentials::{CredDeleteW, CredEnumerateW, CredFree, CREDENTIALW, CRED_TYPE_GENERIC},
    };

    /// The names (null-terminated) of the entries kept under `service`: keyring calls them "<name>.<service>".
    fn targets(service: &str) -> Result<Vec<Vec<u16>>> {
        let ending: Vec<u16> = format!(".{service}").encode_utf16().collect();
        let (mut count, mut list): (u32, *mut *mut CREDENTIALW) = (0, std::ptr::null_mut());
        // SAFETY: Windows allocates the list and sets both values; it's freed below, after the names are copied.
        if unsafe { CredEnumerateW(std::ptr::null(), 0, &mut count, &mut list) } == 0 {
            return match unsafe { GetLastError() } {
                ERROR_NOT_FOUND => Ok(Vec::new()),
                code => Err(format!("Windows Credential Manager couldn’t be read (error {code}).")),
            };
        }
        let mut found = Vec::new();
        for index in 0..count as usize {
            // SAFETY: the list holds `count` valid entries, and each name ends with a null.
            let name = unsafe {
                let entry = &**list.add(index);
                if entry.Type != CRED_TYPE_GENERIC || entry.TargetName.is_null() { continue }
                let mut length = 0;
                while *entry.TargetName.add(length) != 0 { length += 1 }
                std::slice::from_raw_parts(entry.TargetName, length + 1).to_vec()
            };
            if name[..name.len() - 1].ends_with(&ending) { found.push(name) }
        }
        unsafe { CredFree(list.cast()) };
        Ok(found)
    }

    pub fn any(service: &str) -> Result<bool> { Ok(!targets(service)?.is_empty()) }

    pub fn remove_in(service: &str) -> Result<()> {
        for name in targets(service)? {
            // SAFETY: the name is null-terminated.
            if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
                let code = unsafe { GetLastError() };
                if code != ERROR_NOT_FOUND { return Err(format!("Windows Credential Manager refused to remove an entry (error {code}).")) }
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod store {
    use super::Result;
    use crate::workspace::err;
    use std::process::{Command, Stdio};

    /// Runs `security` on the first item kept under `service`; false when there is none.
    fn security(action: &str, service: &str) -> Result<bool> {
        let output = Command::new("/usr/bin/security").args([action, "-s", service]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output().map_err(err)?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(44) => Ok(false), // errSecItemNotFound
            _ => Err(format!("The macOS Keychain refused: {}", String::from_utf8_lossy(&output.stderr).trim())),
        }
    }

    pub fn any(service: &str) -> Result<bool> { security("find-generic-password", service) }

    pub fn remove_in(service: &str) -> Result<()> {
        // One item at a time; the limit is only there so a keychain that misbehaves can't keep this going.
        for _ in 0..10_000 { if !security("delete-generic-password", service)? { break } }
        Ok(())
    }
}

/// Linux keeps run variables in the Secret Service, and AI keys and database passwords in the kernel's
/// keyring (see `run_env::keep_default_store`).
#[cfg(not(any(windows, target_os = "macos")))]
mod store {
    use super::Result;
    use dbus_secret_service::{EncryptionType, SecretService};
    use std::collections::HashMap;

    /// None without a session bus: there's no store then (and D-Bus would try to start one).
    fn connect() -> Result<Option<SecretService>> {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() { return Ok(None) }
        // No service answering is the same as nothing saved. A question to unlock it may wait a minute.
        Ok(SecretService::connect_with_max_prompt_timeout(EncryptionType::Plain, 60).ok())
    }

    fn attributes(service: &str) -> HashMap<&str, &str> { HashMap::from([("service", service), ("application", "rust-keyring")]) }

    fn failed(error: dbus_secret_service::Error) -> String { format!("The system keyring couldn’t be used: {error}") }

    /// The names kept in the kernel's keyring, from the kernel's own list of the keys Still can see.
    fn kernel_names(service: &str) -> Vec<String> {
        // Opening any entry links the person's lasting keyring, so its keys are in the list.
        let _ = keyring::keyutils::KeyutilsCredential::new_with_target(None, service, "list");
        names_in(&std::fs::read_to_string("/proc/keys").unwrap_or_default(), service)
    }

    /// Lines look like `1a2b3c4d I--Q---  1 perm 3f010000  1000  1000 user  keyring-rs:NAME@SERVICE: 12`.
    /// A key just removed stays listed for a moment, with one of the flags R, D or i.
    pub(super) fn names_in(list: &str, service: &str) -> Vec<String> {
        let ending = format!("@{service}");
        list.lines().filter_map(|line| {
            let (about, key) = line.split_once(" keyring-rs:")?;
            if about.split_whitespace().nth(1)?.contains(['R', 'D', 'i']) { return None }
            Some(key.rsplit_once(": ")?.0.strip_suffix(&ending)?.to_owned())
        }).collect()
    }

    pub fn any(service: &str) -> Result<bool> {
        if !kernel_names(service).is_empty() { return Ok(true) }
        let Some(secrets) = connect()? else { return Ok(false) };
        let found = secrets.search_items(attributes(service)).map_err(failed)?;
        Ok(!found.unlocked.is_empty() || !found.locked.is_empty())
    }

    pub fn remove_in(service: &str) -> Result<()> {
        use keyring::credential::CredentialApi;
        for name in kernel_names(service) {
            let entry = keyring::keyutils::KeyutilsCredential::new_with_target(None, service, &name).map_err(|error| error.to_string())?;
            match entry.delete_credential() { Ok(()) | Err(keyring::Error::NoEntry) => {}, Err(error) => return Err(error.to_string()) }
        }
        let Some(secrets) = connect()? else { return Ok(()) };
        let found = secrets.search_items(attributes(service)).map_err(failed)?;
        for item in &found.locked { item.unlock().map_err(failed)?; }
        for item in found.unlocked.iter().chain(&found.locked) { item.delete().map_err(failed)?; }
        Ok(())
    }
}

use store::{any, remove_in};

/// These use a service name of their own, so they never touch what Still really saved.
#[cfg(test)]
mod tests {
    use super::*;

    const VALUE: &str = "made up for this test";

    /// Saves `entries`, removes everything under `service` and checks what is left. False when this
    /// store can't be used here.
    fn all_removed(service: &str, entries: &[keyring::Entry], other: &keyring::Entry) -> bool {
        assert_eq!(any(service), Ok(false));
        let saved = entries.iter().chain([other]).try_for_each(|entry| entry.set_password(VALUE));
        let result = saved.is_ok().then(|| (any(service), remove_in(service), any(service), other.get_password().is_ok()));
        for entry in entries.iter().chain([other]) { let _ = entry.delete_credential(); }
        if let Err(error) = saved { println!("SKIPPED saved_secrets: this store can't be used here: {error}"); }
        if let Some(result) = &result { assert_eq!(result, &(Ok(true), Ok(()), Ok(false), true)); }
        result.is_some()
    }

    #[test]
    fn saved_secrets_of_one_service_are_all_removed_and_others_stay() {
        // As Still saves them: AI keys and database passwords through keyring's default store.
        crate::run_env::keep_default_store();
        let service = format!("dev.still.editor.test-uninstall-{}", std::process::id());
        let entry = |service: &str, name: &str| keyring::Entry::new(service, name).unwrap();
        let entries = ["openai-api-key", "db-server: one@home", "runenv:v2:0011"].map(|name| entry(&service, name));
        #[allow(unused_mut)]
        let mut worked = all_removed(&service, &entries, &entry(&format!("{service}.other"), "openai-api-key"));
        // Run variables have a store of their own on Linux. (The kernel's keyring needs a login session,
        // which a build machine may not have.)
        #[cfg(target_os = "linux")]
        {
            if worked { println!("EVIDENCE saved_secrets_kernel: removed, the other service's kept"); }
            if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() { println!("SKIPPED saved_secrets: no session bus"); return }
            let service = service + "-bus";
            let entry = |service: &str, name: &str| keyring::Entry::new_with_credential(Box::new(keyring::secret_service::SsCredential::new_with_target(None, service, name).unwrap()));
            worked = all_removed(&service, &["runenv:v2:0011", "runenv:v2:0022"].map(|name| entry(&service, name)), &entry(&format!("{service}.other"), "runenv:v2:0011"));
        }
        assert!(worked || std::env::var_os("STILL_REQUIRE_REAL_STORE").is_none(), "the store can't be used");
        if worked { println!("EVIDENCE saved_secrets: removed, the other service's kept"); }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_kernels_key_list_is_read_for_this_service_only() {
        let list = "00f1 I--Q---     1 perm 3f010000  1000  1000 user      keyring-rs:openai-api-key@dev.still.editor: 12\n\
                    00f2 I--Q---     1 perm 3f010000  1000  1000 user      keyring-rs:db-a: b@c@dev.still.editor: 4\n\
                    00f3 I--Q---     1 perm 3f010000  1000  1000 user      keyring-rs:x@dev.still.editor.test: 4\n\
                    00f5 I--Q--i     1 perm 3f010000  1000  1000 user      keyring-rs:gone@dev.still.editor: 4\n\
                    00f4 I--Q---     3 perm 3f030000  1000  1000 keyring   _ses: 1\n";
        assert_eq!(store::names_in(list, "dev.still.editor"), ["openai-api-key", "db-a: b@c"]);
    }
}
