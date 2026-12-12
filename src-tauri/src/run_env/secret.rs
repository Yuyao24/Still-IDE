//! Secret bytes: run variables, ticket nonces, digests and stamps.
//!
//! When a `SecretBytes` is dropped (zeroize 1.9.2, the locked version):
//! 1. its initialised bytes are overwritten with zeroes in place, keeping the length, while the
//!    allocation is still owned (`<[u8]>::zeroize`: a fill followed by an assembly optimisation
//!    barrier on x86, x86-64, ARM and the other listed targets, volatile writes elsewhere);
//! 2. test builds observe the same bytes through a borrowed slice (never a pointer kept past the
//!    drop);
//! 3. `Vec::zeroize` zeroes the spare capacity (`len..capacity`), zeroes the initialised bytes
//!    again and sets the length to 0; the capacity is not shrunk;
//! 4. the allocation is released when the field is dropped.
//!
//! Limits: zeroize can't reach copies left by earlier reallocations of a buffer before it became a
//! `SecretBytes` (for example a `String` grown by pushes elsewhere), or copies made outside this
//! type (the process builder's environment, command lines, the credential store and its D-Bus
//! transport, serde and IPC buffers).

use zeroize::Zeroize;

pub struct SecretBytes {
    bytes: Vec<u8>,
    #[cfg(test)]
    label: &'static str,
    #[cfg(test)]
    tag: u64,
}

impl SecretBytes {
    pub fn new(_label: &'static str, bytes: Vec<u8>) -> Self {
        SecretBytes {
            bytes,
            #[cfg(test)]
            label: _label,
            #[cfg(test)]
            tag: observer::current_tag(),
        }
    }
    /// Takes over a string's buffer (no copy).
    pub fn from_string(label: &'static str, text: String) -> Self {
        SecretBytes::new(label, text.into_bytes())
    }
    pub fn copy_of(label: &'static str, bytes: &[u8]) -> Self {
        SecretBytes::new(label, bytes.to_vec())
    }
    pub fn random(label: &'static str, len: usize) -> Self {
        use ring::rand::SecureRandom;
        let mut secret = SecretBytes::new(label, vec![0u8; len]);
        // Filled in place: the random bytes never sit in a temporary.
        if ring::rand::SystemRandom::new()
            .fill(&mut secret.bytes)
            .is_err()
        {
            secret.bytes.zeroize();
        }
        secret
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// The bytes as text (secrets made from strings are always valid UTF-8).
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }
    /// Constant-time comparison (the time taken doesn't depend on where the bytes differ).
    pub fn ct_eq(&self, other: &[u8]) -> bool {
        ct_eq(&self.bytes, other)
    }
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut difference = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        difference |= std::hint::black_box(x ^ y);
    }
    std::hint::black_box(difference) == 0
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        #[cfg(test)]
        let was_nonzero = self.bytes.iter().any(|byte| *byte != 0);
        // 1. Overwrite in place, keeping the length, while the allocation is still ours.
        self.bytes.as_mut_slice().zeroize();
        // 2. Test builds look at the same bytes through a borrowed slice, before anything is freed.
        #[cfg(test)]
        observer::record(self.tag, self.label, &self.bytes, was_nonzero);
        // 3. `Vec::zeroize` zeroes the spare capacity and the elements, then sets the length to 0
        //    (the capacity stays); the allocation is released afterwards, when the field is dropped.
        self.bytes.zeroize();
    }
}

/// A secret serialised as text for the page (N6): Still's own copy is a `SecretBytes`, zeroed when
/// dropped; the serialiser's and IPC buffers are outside this.
pub struct SecretText(pub SecretBytes);

impl serde::Serialize for SecretText {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.as_str())
    }
}

impl std::fmt::Debug for SecretText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("[redacted]")
    }
}

impl std::fmt::Debug for SecretBytes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("[redacted]")
    }
}

#[cfg(test)]
pub mod observer {
    //! Records what each dropped secret looked like after it was overwritten: its label, length,
    //! whether it held anything, and whether every byte is now zero. Never its contents.
    use std::cell::Cell;
    use std::sync::Mutex;

    #[derive(Clone, Debug, PartialEq)]
    pub struct DropRecord {
        pub tag: u64,
        pub label: &'static str,
        pub len: usize,
        pub was_nonzero: bool,
        pub all_zero: bool,
    }

    static RECORDS: Mutex<Vec<DropRecord>> = Mutex::new(Vec::new());
    thread_local! { static TAG: Cell<u64> = const { Cell::new(0) }; }

    pub fn current_tag() -> u64 {
        TAG.with(|tag| tag.get())
    }
    /// Secrets created on this thread from now on carry `tag` (and keep it on any thread).
    pub fn set_tag(tag: u64) {
        TAG.with(|cell| cell.set(tag));
    }
    pub fn fresh_tag() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let tag = NEXT.fetch_add(1, Ordering::SeqCst);
        set_tag(tag);
        tag
    }
    pub(super) fn record(tag: u64, label: &'static str, bytes: &[u8], was_nonzero: bool) {
        if tag == 0 {
            return;
        }
        let entry = DropRecord {
            tag,
            label,
            len: bytes.len(),
            was_nonzero,
            all_zero: bytes.iter().all(|byte| *byte == 0),
        };
        match RECORDS.lock() {
            Ok(mut records) => records.push(entry),
            Err(poisoned) => poisoned.into_inner().push(entry),
        }
    }
    pub fn records(tag: u64) -> Vec<DropRecord> {
        let records = match RECORDS.lock() {
            Ok(records) => records.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        records
            .into_iter()
            .filter(|record| record.tag == tag)
            .collect()
    }
    /// Every record under `tag` with this label: present, held something, and is now all zero.
    pub fn zeroed(tag: u64, label: &str) -> bool {
        let found: Vec<_> = records(tag)
            .into_iter()
            .filter(|record| record.label == label)
            .collect();
        !found.is_empty()
            && found
                .iter()
                .all(|record| record.len > 0 && record.was_nonzero && record.all_zero)
    }
}
