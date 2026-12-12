//! Credential-name write locks (Rule W) and the lock-order checks.
//!
//! Every credential-store mutation (`set`, `delete`, `delete_all`) for a name happens while its
//! process holds that name's stripe: 256 lock files (`run-env-locks/stripe-XX.lock`, where `XX` is
//! the first byte of SHA-256(name)), each guarded first by an in-process mutex so threads exclude
//! each other without relying on per-handle lock semantics. Inside the stripe, the operation
//! re-reads the index under the index locks and verifies it still has the authority to write,
//! releases the index locks, and only then calls the store. Contested evaluations take the same
//! stripe before reading the store.
//!
//! Lock order (checked here): `live_ops` → at most one stripe → index mutex → index file lock. A
//! stripe is never requested while the index locks are held, and never two stripes at once. Stripe
//! file locks belong to the process: the operating system releases them when it exits or crashes.

use super::*;
use std::cell::{Cell, RefCell};
use std::fs::{File, OpenOptions};
use std::time::{Duration, Instant};

pub(crate) const STRIPES: usize = 256;
pub(crate) const STRIPE_WAIT: Duration = Duration::from_secs(5);

thread_local! {
    static INDEX_HELD: Cell<u32> = const { Cell::new(0) };
    static STRIPE_HELD: Cell<Option<(u8, u64)>> = const { Cell::new(None) };
    static VERIFIED: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Marks the index locks as held on this thread (set by `IndexFiles` for each lock section).
pub(crate) struct IndexHeld;
impl IndexHeld {
    pub fn new() -> IndexHeld {
        INDEX_HELD.with(|held| held.set(held.get() + 1));
        IndexHeld
    }
}
impl Drop for IndexHeld {
    fn drop(&mut self) {
        INDEX_HELD.with(|held| held.set(held.get().saturating_sub(1)));
    }
}
pub(crate) fn index_held() -> bool {
    INDEX_HELD.with(|held| held.get() > 0)
}

pub(crate) fn stripe_of(name: &str) -> u8 {
    sha256(name.as_bytes())[0]
}

/// The stripes of one runtime (one simulated process in tests).
pub(crate) struct Stripes {
    dir: PathBuf,
    /// Distinguishes runtimes sharing a thread in tests, for the thread-local bookkeeping.
    runtime_id: u64,
    mutexes: Vec<Mutex<()>>,
    wait: Mutex<Duration>,
}

pub(crate) struct StripeGuard<'a> {
    _mutex: std::sync::MutexGuard<'a, ()>,
    file: File,
}

impl Drop for StripeGuard<'_> {
    fn drop(&mut self) {
        let _ = self.file.unlock();
        STRIPE_HELD.with(|held| held.set(None));
        VERIFIED.with(|verified| *verified.borrow_mut() = None);
    }
}

impl Stripes {
    pub fn new(dir: PathBuf) -> Stripes {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut mutexes = Vec::with_capacity(STRIPES);
        mutexes.resize_with(STRIPES, || Mutex::new(()));
        Stripes {
            dir: dir.join("run-env-locks"),
            runtime_id: NEXT.fetch_add(1, Ordering::SeqCst),
            mutexes,
            wait: Mutex::new(STRIPE_WAIT),
        }
    }
    #[cfg(test)]
    pub fn set_wait(&self, wait: Duration) {
        *self.wait.lock().unwrap() = wait;
    }
    pub(crate) fn wait(&self) -> Duration {
        match self.wait.lock() {
            Ok(wait) => *wait,
            Err(poisoned) => *poisoned.into_inner(),
        }
    }

    /// Takes the stripe for `name`: the in-process mutex, then the file lock, each within the wait.
    pub fn acquire(&self, name: &str) -> std::result::Result<StripeGuard<'_>, Block> {
        debug_assert!(
            !index_held(),
            "lock order: a stripe was requested while the index locks are held"
        );
        debug_assert!(
            STRIPE_HELD.with(|held| held.get()).is_none(),
            "lock order: two stripes at once"
        );
        let stripe = stripe_of(name);
        let deadline = Instant::now() + self.wait();
        let mutex = loop {
            match self.mutexes[stripe as usize].try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::Poisoned(poisoned)) => break poisoned.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return Err(Block::new("credential-busy"));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        };
        let _ = std::fs::create_dir_all(&self.dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.dir.join(format!("stripe-{stripe:02x}.lock")))
            .map_err(|_| Block::new("credential-busy"))?;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(_) => return Err(Block::new("credential-busy")),
            }
        }
        STRIPE_HELD.with(|held| held.set(Some((stripe, self.runtime_id))));
        Ok(StripeGuard {
            _mutex: mutex,
            file,
        })
    }
}

/// Records that the operation verified its authority for `name` inside the stripe.
pub(crate) fn mark_verified(name: &str) {
    VERIFIED.with(|verified| *verified.borrow_mut() = Some(name.to_owned()));
}

pub(crate) fn clear_verified() {
    VERIFIED.with(|verified| *verified.borrow_mut() = None);
}

/// Rule W, checked: the stripe for `name` is held by this thread, the authority was verified for
/// `name`, and the index locks are not held. Called before every store mutation.
pub(crate) fn check_mutation(name: &str) -> std::result::Result<(), &'static str> {
    if index_held() {
        return Err("a credential-store mutation while holding the index locks");
    }
    let held = STRIPE_HELD.with(|held| held.get());
    if held.map(|(stripe, _)| stripe) != Some(stripe_of(name)) {
        return Err("a credential-store mutation without its name's stripe");
    }
    let verified = VERIFIED.with(|verified| verified.borrow().clone());
    if verified.as_deref() != Some(name) {
        return Err("a credential-store mutation without verifying its authority");
    }
    Ok(())
}
