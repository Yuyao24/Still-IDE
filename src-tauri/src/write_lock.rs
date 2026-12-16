//! One lock for every write that checks a project file before replacing it.
//!
//! The editor's save (`workspace::save_file`), the assistant's write (`agent::write_local`) and an
//! approved assistant change (`agent::commit_local`) each read the file, compare it with the text
//! they expect, then replace it. Without a shared lock two of them can both pass the comparison and
//! the second silently overwrites the first. Holding this lock across read, compare and write means
//! the second one waits, then sees the first one's text and refuses.
//!
//! Rules:
//! - Only the outermost command takes the lock. Code that runs under it takes a `&Held` argument
//!   instead of locking again, so the lock boundary is visible in every signature.
//! - The lock isn't re-entrant. Asking for it again on a thread that already holds it returns
//!   `NESTED` instead of deadlocking, so a mistake fails loudly and writes nothing.
//! - If code panics while holding the lock, the lock is poisoned. Every later write then fails
//!   with `POISONED`; nothing writes without the lock.

use std::cell::RefCell;
use std::sync::{Mutex, MutexGuard};

pub const POISONED: &str =
    "Saving has stopped because an earlier save failed unexpectedly. Nothing was written. Restart Still to save again; your unsaved changes are still open.";
pub const NESTED: &str = "Still tried to take the save lock twice in one step. Nothing was written.";

pub struct WriteGate {
    lock: Mutex<()>,
}

/// The one lock shared by every project write in this process.
static PROJECT_WRITES: WriteGate = WriteGate::new();

thread_local! {
    /// The gates this thread holds, so a nested request is refused instead of deadlocking.
    static HELD: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// Proof that the caller holds a gate. Code that must run under the lock takes `&Held`.
pub struct Held<'a> {
    gate: usize,
    _guard: MutexGuard<'a, ()>,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // Runs before `_guard` is dropped, so this thread forgets the gate before it unlocks.
        let _ = HELD.try_with(|held| {
            let mut held = held.borrow_mut();
            if let Some(at) = held.iter().rposition(|gate| *gate == self.gate) {
                held.remove(at);
            }
        });
    }
}

impl Default for WriteGate {
    fn default() -> Self {
        Self::new()
    }
}

impl WriteGate {
    pub const fn new() -> Self {
        WriteGate { lock: Mutex::new(()) }
    }

    /// Waits for the gate. Fails, without waiting, when this thread already holds it, and fails when
    /// a panic poisoned it. Never hands back access without the lock.
    pub fn hold(&self) -> Result<Held<'_>, String> {
        let gate = self as *const WriteGate as usize;
        if HELD.with(|held| held.borrow().contains(&gate)) {
            return Err(NESTED.into());
        }
        let guard = self.lock.lock().map_err(|_| POISONED.to_string())?;
        HELD.with(|held| held.borrow_mut().push(gate));
        Ok(Held { gate, _guard: guard })
    }

    /// Runs `write` while holding the gate.
    pub fn run<T>(&self, write: impl FnOnce(&Held) -> Result<T, String>) -> Result<T, String> {
        let held = self.hold()?;
        write(&held)
    }
}

/// Runs `write` while holding the project-write lock. Use only at the outermost layer of a write.
pub fn with_project_writes<T>(write: impl FnOnce(&Held) -> Result<T, String>) -> Result<T, String> {
    PROJECT_WRITES.run(write)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    #[test]
    fn a_second_writer_waits_for_the_first() {
        let gate = Arc::new(WriteGate::new());
        let held = gate.hold().unwrap();
        let entered = Arc::new(AtomicBool::new(false));
        let waiter = {
            let (gate, entered) = (gate.clone(), entered.clone());
            std::thread::spawn(move || gate.run(|_| { entered.store(true, Ordering::SeqCst); Ok(()) }))
        };
        std::thread::sleep(Duration::from_millis(100));
        assert!(!entered.load(Ordering::SeqCst), "the second writer ran while the first held the lock");
        drop(held);
        waiter.join().unwrap().unwrap();
        assert!(entered.load(Ordering::SeqCst));
    }

    #[test]
    fn asking_twice_on_one_thread_fails_instead_of_deadlocking() {
        let gate = WriteGate::new();
        let ran_inner = gate.run(|_| Ok(gate.run(|_| Ok(())).is_ok())).unwrap();
        assert!(!ran_inner);
        assert_eq!(gate.run(|_| gate.hold().map(|_| ())).unwrap_err(), NESTED);
        // Once released, the same thread can take it again.
        assert!(gate.hold().is_ok());
        assert!(gate.hold().is_ok());
    }

    #[test]
    fn other_gates_are_not_mistaken_for_nesting() {
        let (a, b) = (WriteGate::new(), WriteGate::new());
        let _a = a.hold().unwrap();
        assert!(b.hold().is_ok());
    }

    #[test]
    fn a_panic_under_the_lock_stops_every_later_write() {
        let gate = Arc::new(WriteGate::new());
        let panicked = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                let _held = gate.hold().unwrap();
                panic!("a write failed unexpectedly");
            })
            .join()
        };
        assert!(panicked.is_err());
        let ran = AtomicBool::new(false);
        let result = gate.run(|_| { ran.store(true, Ordering::SeqCst); Ok(()) });
        assert_eq!(result.unwrap_err(), POISONED);
        assert!(!ran.load(Ordering::SeqCst), "a write ran without the lock");
        assert_eq!(gate.hold().err().as_deref(), Some(POISONED), "it stays stopped");
    }

    #[test]
    fn many_writers_never_overlap() {
        let gate = Arc::new(WriteGate::new());
        let inside = Arc::new(AtomicBool::new(false));
        let start = Arc::new(Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let (gate, inside, start) = (gate.clone(), inside.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    for _ in 0..50 {
                        gate.run(|_| {
                            assert!(!inside.swap(true, Ordering::SeqCst), "two writers overlapped");
                            std::thread::yield_now();
                            inside.store(false, Ordering::SeqCst);
                            Ok(())
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
    }

    // R1: two editor saves of the same file from the same starting text. Exactly one wins; the
    // other waits, sees the winner's text and refuses. The file holds the winner's text.
    #[test]
    fn two_saves_racing_on_one_file_let_exactly_one_win() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
        let dir = std::env::temp_dir().join(format!("still-write-lock-{}-{nanos:x}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "start\n").unwrap();
        let root = dir.to_string_lossy().to_string();
        for round in 0..20 {
            std::fs::write(dir.join("notes.txt"), "start\n").unwrap();
            let start = Arc::new(Barrier::new(2));
            let savers: Vec<_> = ["one\n", "two\n"]
                .into_iter()
                .map(|text| {
                    let (root, start) = (root.clone(), start.clone());
                    std::thread::spawn(move || {
                        start.wait();
                        (text, crate::workspace::save_file(root, "notes.txt".into(), text.into(), "start\n".into()))
                    })
                })
                .collect();
            let results: Vec<_> = savers.into_iter().map(|saver| saver.join().unwrap()).collect();
            let won: Vec<_> = results.iter().filter(|(_, result)| result.is_ok()).collect();
            assert_eq!(won.len(), 1, "round {round}: {results:?}");
            let lost = results.iter().find(|(_, result)| result.is_err()).unwrap();
            assert_eq!(lost.1.as_ref().unwrap_err(), "The file changed on disk. Reopen it before saving.");
            assert_eq!(std::fs::read_to_string(dir.join("notes.txt")).unwrap(), won[0].0);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
