//! The operating system's credential store, behind a small trait so every failure can be tested.
//!
//! Errors come back as fixed phrases, never the store's own message. "Unavailable" means the store
//! can't be used right now; "unreadable" means it answered, but the entry can't be used (it doesn't
//! parse, or more than one item matches it).

use super::secret::SecretBytes;
use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum StoreError {
    Unavailable(&'static str),
    Unreadable(&'static str),
}

pub(crate) trait Store: Send + Sync {
    fn get(&self, name: &str) -> std::result::Result<Option<SecretBytes>, StoreError>;
    fn set(&self, name: &str, value: &str) -> std::result::Result<(), StoreError>;
    fn delete(&self, name: &str) -> std::result::Result<(), StoreError>;
    /// A non-secret description of what is stored under an unreadable name (the raw value's digest,
    /// or the matching items' paths when there are several), so a replacement can't overwrite
    /// something other than what the person saw.
    fn unreadable_token(&self, name: &str) -> Option<String>;
    /// Removes every item matching the name (for an ambiguous entry), then checks none remain.
    /// Rule W audit: every item this can touch has the attribute `username` equal to `name` (the
    /// Secret Service search is by `service` + `username` (+ `target`), and the keyring-v1
    /// fallback by `service` + `username` in the default collection); elsewhere it is
    /// `delete(name)`. So the single stripe of `name` covers every item it can affect.
    fn delete_all(&self, name: &str) -> std::result::Result<(), StoreError> {
        self.delete(name)
    }
    /// True when using the store now would need the person to unlock it (a prompt): background
    /// work is then skipped. Checked without triggering a prompt.
    fn locked_without_prompt(&self) -> bool {
        false
    }
    /// Called by the Rule W wrapper just before it refuses a mutation. Production stores ignore
    /// it; the test store records it (and fails the test), so a violation can't hide behind the
    /// refusal looking like an unavailable store.
    fn rule_w_violation(&self, _name: &str, _why: &'static str) {}
}

/// Rule W, enforced: the runtime's store refuses any mutation made without the name's stripe and
/// a verification inside it, or while the index locks are held (in every build, failing closed).
pub(crate) struct RuleW(pub Box<dyn Store>);

impl Store for RuleW {
    fn get(&self, name: &str) -> std::result::Result<Option<SecretBytes>, StoreError> {
        self.0.get(name)
    }
    fn set(&self, name: &str, value: &str) -> std::result::Result<(), StoreError> {
        if let Err(why) = locks::check_mutation(name) {
            self.0.rule_w_violation(name, why);
            return Err(StoreError::Unavailable(REASON_REFUSED));
        }
        self.0.set(name, value)
    }
    fn delete(&self, name: &str) -> std::result::Result<(), StoreError> {
        if let Err(why) = locks::check_mutation(name) {
            self.0.rule_w_violation(name, why);
            return Err(StoreError::Unavailable(REASON_REFUSED));
        }
        self.0.delete(name)
    }
    fn unreadable_token(&self, name: &str) -> Option<String> {
        self.0.unreadable_token(name)
    }
    fn delete_all(&self, name: &str) -> std::result::Result<(), StoreError> {
        if let Err(why) = locks::check_mutation(name) {
            self.0.rule_w_violation(name, why);
            return Err(StoreError::Unavailable(REASON_REFUSED));
        }
        self.0.delete_all(name)
    }
    fn locked_without_prompt(&self) -> bool {
        self.0.locked_without_prompt()
    }
}

/// The system store under `service`. The app uses `SERVICE`; tests use their own.
pub(crate) struct Keyring {
    pub service: String,
}

fn map_error(error: keyring::Error) -> StoreError {
    match error {
        keyring::Error::NoStorageAccess(_) => StoreError::Unavailable(REASON_UNAVAILABLE),
        keyring::Error::PlatformFailure(_) => StoreError::Unavailable(REASON_LOCKED),
        keyring::Error::TooLong(..) => StoreError::Unavailable(REASON_TOO_LONG),
        keyring::Error::Ambiguous(_) => StoreError::Unreadable(REASON_AMBIGUOUS),
        keyring::Error::BadEncoding(_) => StoreError::Unreadable(REASON_UNREADABLE),
        _ => StoreError::Unavailable(REASON_REFUSED),
    }
}

impl Keyring {
    #[cfg(target_os = "linux")]
    fn credential(
        &self,
        name: &str,
    ) -> std::result::Result<keyring::secret_service::SsCredential, StoreError> {
        // Without a session bus, D-Bus would try to start one through X11; there is no store.
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return Err(StoreError::Unavailable(REASON_UNAVAILABLE));
        }
        keyring::secret_service::SsCredential::new_with_target(None, &self.service, name)
            .map_err(map_error)
    }
    fn entry(&self, name: &str) -> std::result::Result<keyring::Entry, StoreError> {
        #[cfg(target_os = "linux")]
        {
            Ok(keyring::Entry::new_with_credential(Box::new(
                self.credential(name)?,
            )))
        }
        #[cfg(not(target_os = "linux"))]
        {
            keyring::Entry::new(&self.service, name).map_err(map_error)
        }
    }
}

impl Store for Keyring {
    fn get(&self, name: &str) -> std::result::Result<Option<SecretBytes>, StoreError> {
        match self.entry(name)?.get_password() {
            Ok(value) => Ok(Some(SecretBytes::from_string("store.raw", value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(map_error(error)),
        }
    }
    fn set(&self, name: &str, value: &str) -> std::result::Result<(), StoreError> {
        if too_long(value) {
            return Err(StoreError::Unavailable(REASON_TOO_LONG));
        }
        self.entry(name)?.set_password(value).map_err(map_error)
    }
    fn delete(&self, name: &str) -> std::result::Result<(), StoreError> {
        match self.entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(map_error(error)),
        }
    }
    fn unreadable_token(&self, name: &str) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            let credential = self.credential(name).ok()?;
            if let Ok(mut paths) =
                credential.map_matching_items(|item| Ok(item.path.to_string()), false)
            {
                if paths.len() > 1 {
                    paths.sort();
                    return Some(format!(
                        "items:{}",
                        digest(&paths.iter().map(String::as_str).collect::<Vec<_>>())
                    ));
                }
            }
        }
        match self.entry(name).ok()?.get_password() {
            Ok(value) => {
                let raw = SecretBytes::from_string("store.raw", value);
                Some(format!("value:{}", hex(&sha256(raw.as_bytes()))))
            }
            Err(_) => None,
        }
    }
    fn locked_without_prompt(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
                return true;
            }
            // Reads the collection's Locked property only: no unlock, so no prompt. Any failure
            // counts as locked (background work waits).
            let Ok(service) = dbus_secret_service::SecretService::connect(
                dbus_secret_service::EncryptionType::Dh,
            ) else {
                return true;
            };
            match service.get_default_collection() {
                Ok(collection) => collection.is_locked().unwrap_or(true),
                Err(_) => true,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }
    fn delete_all(&self, name: &str) -> std::result::Result<(), StoreError> {
        #[cfg(target_os = "linux")]
        {
            let credential = self.credential(name)?;
            match credential.delete_all_passwords() {
                Ok(()) | Err(keyring::Error::NoEntry) => {}
                Err(error) => return Err(map_error(error)),
            }
            let left = credential
                .map_matching_items(|_| Ok(()), false)
                .map_err(map_error)?;
            if !left.is_empty() {
                return Err(StoreError::Unavailable(REASON_REFUSED));
            }
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.delete(name)
        }
    }
}

#[cfg(all(test, windows))]
pub(crate) fn map_error_for_tests(error: keyring::Error) -> StoreError {
    map_error(error)
}

pub(crate) fn too_long(value: &str) -> bool {
    cfg!(windows) && value.encode_utf16().count() > WINDOWS_LIMIT
}
