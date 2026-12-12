//! Background maintenance (B2) and folder checks.
//!
//! - **Sweep.** Tombstones, orphans and inherited orphans are deleted from the credential store by
//!   a pass that first reserves each name durably (S1), then deletes it inside the name's stripe
//!   after re-verifying the reservation under the index locks (S2, Rule W), then finalises only the
//!   names it still owns (S3). A name live state refers to is never deleted. A reservation is taken
//!   over only when its owner has stopped (`instance` liveness and leases). Passes run on a
//!   background thread, one at a time per runtime, never on the launch path; they are skipped while
//!   the store is locked (no prompt is triggered) and back off after the store was unavailable.
//! - **Folder checks** for delete operations: `present`, `absent` (established only when the parent
//!   folder is readable, has the identity recorded at the request, and the folder is not there) or
//!   `unavailable`. Checks run on worker threads, at most one per path and four in total; a check
//!   that doesn't answer within three seconds reports `unavailable(timeout)` and its path is
//!   quarantined until the worker returns.

use super::index::Baseline;
use super::instance::Owner;
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Condvar;
use std::time::{Duration, Instant};

pub(crate) const UNAVAILABLE_BACKOFF: Duration = Duration::from_secs(600);
const CHECK_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_CHECKERS: usize = 4;
const SWEEP_BATCH: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Check {
    Present,
    Absent,
    Unavailable(&'static str),
}

impl Check {
    pub fn code(self) -> &'static str {
        match self {
            Check::Present => "present",
            Check::Absent => "absent",
            Check::Unavailable(_) => "unavailable",
        }
    }
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Check::Unavailable(reason) => Some(reason),
            _ => None,
        }
    }
}

type Probe = dyn Fn(&str, Option<&Baseline>) -> Check + Send + Sync;

/// The real check: absence only when it can be established.
pub(crate) fn probe_folder(path: &str, baseline: Option<&Baseline>) -> Check {
    let path = Path::new(path);
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Check::Present,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Check::Unavailable("permission")
        }
        Err(_) => return Check::Unavailable("io-error"),
    }
    let Some(baseline) = baseline else {
        return Check::Unavailable("no-baseline");
    };
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Check::Unavailable("io-error");
    };
    let listing = match std::fs::read_dir(parent) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Check::Unavailable("parent-missing")
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Check::Unavailable("permission")
        }
        Err(_) => return Check::Unavailable("io-error"),
    };
    match super::forget::baseline_of(path) {
        Some(now) if now == *baseline => {}
        Some(_) => return Check::Unavailable("parent-changed"),
        None => return Check::Unavailable("parent-missing"),
    }
    let listed = listing.flatten().any(|entry| entry.file_name() == name);
    if listed {
        return Check::Present;
    }
    Check::Absent
}

struct Slot {
    result: Option<Check>,
    running: bool,
    stuck: bool,
    next_due: Instant,
}

/// Folder checks with single-flight per path, a global cap and a timeout.
pub(crate) struct FolderChecker {
    state: Arc<(Mutex<HashMap<String, Slot>>, Condvar)>,
    probe: Arc<Probe>,
    timeout: Duration,
}

impl FolderChecker {
    pub fn new(probe: Arc<Probe>, timeout: Duration) -> FolderChecker {
        FolderChecker {
            state: Arc::new((Mutex::new(HashMap::new()), Condvar::new())),
            probe,
            timeout,
        }
    }
    pub fn real() -> FolderChecker {
        FolderChecker::new(Arc::new(probe_folder), CHECK_TIMEOUT)
    }
    fn interval(check: Check) -> Duration {
        match check {
            Check::Present | Check::Absent => Duration::from_millis(500),
            Check::Unavailable(_) => Duration::from_secs(15),
        }
    }

    /// Tests: keep the cached result for `path` (as if its interval hadn't passed), so a test can
    /// tell a cached answer from a fresh one without depending on timing.
    #[cfg(test)]
    pub fn hold_cached(&self, path: &str) {
        let (lock, _) = &*self.state;
        if let Some(slot) = lock.lock().unwrap().get_mut(path) {
            slot.next_due = Instant::now() + Duration::from_secs(3600);
        }
    }

    /// A check made now, never a cached result (a result from before the folder was moved must not
    /// decide whether a forget can be cancelled). Bounded by the same timeout: `unavailable` then.
    pub fn fresh(&self, path: &str, baseline: Option<&Baseline>) -> Check {
        let (sender, receiver) = std::sync::mpsc::channel();
        let probe = self.probe.clone();
        let path = path.to_owned();
        let baseline = baseline.cloned();
        std::thread::spawn(move || {
            let _ = sender.send(probe(&path, baseline.as_ref()));
        });
        receiver
            .recv_timeout(self.timeout)
            .unwrap_or(Check::Unavailable("timeout"))
    }

    /// The check for `path`: a fresh result when one arrives within the timeout, else the cached or
    /// an `unavailable` result. Never more than one worker per path, never more than four in all.
    pub fn check(&self, path: &str, baseline: Option<&Baseline>) -> Check {
        let (lock, condvar) = &*self.state;
        let mut state = match lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let now = Instant::now();
        let running_total = state.values().filter(|slot| slot.running).count();
        let slot = state.entry(path.to_owned()).or_insert(Slot {
            result: None,
            running: false,
            stuck: false,
            next_due: now,
        });
        if slot.running {
            return if slot.stuck {
                Check::Unavailable("stuck")
            } else {
                slot.result.unwrap_or(Check::Unavailable("checking"))
            };
        }
        if now < slot.next_due {
            return slot.result.unwrap_or(Check::Unavailable("checking"));
        }
        if running_total >= MAX_CHECKERS {
            return slot.result.unwrap_or(Check::Unavailable("busy"));
        }
        slot.running = true;
        let previous = slot.result;
        let shared = self.state.clone();
        let probe = self.probe.clone();
        let key = path.to_owned();
        let baseline = baseline.cloned();
        std::thread::spawn(move || {
            let result = probe(&key, baseline.as_ref());
            let (lock, condvar) = &*shared;
            let mut state = match lock.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(slot) = state.get_mut(&key) {
                let backoff = if slot.stuck {
                    Duration::from_secs(300)
                } else {
                    FolderChecker::interval(result)
                };
                slot.result = Some(result);
                slot.running = false;
                slot.stuck = false;
                slot.next_due = Instant::now() + backoff;
            }
            condvar.notify_all();
        });
        let deadline = Instant::now() + self.timeout;
        loop {
            let slot = state.get(path).map(|slot| (slot.running, slot.result));
            match slot {
                Some((false, Some(result))) => return result,
                Some((true, _)) => {}
                _ => return Check::Unavailable("checking"),
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                if let Some(slot) = state.get_mut(path) {
                    slot.stuck = true;
                }
                let _ = previous;
                return Check::Unavailable("timeout");
            }
            state = match condvar.wait_timeout(state, left) {
                Ok((guard, _)) => guard,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }
}

/// Per-runtime maintenance state.
pub(crate) struct Maintenance {
    running: AtomicBool,
    /// A request arrived while a pass was running: run another pass after it.
    again: AtomicBool,
    backoff_until: Mutex<Option<Instant>>,
    pub checker: FolderChecker,
}

impl Maintenance {
    pub fn new(checker: FolderChecker) -> Maintenance {
        Maintenance {
            running: AtomicBool::new(false),
            again: AtomicBool::new(false),
            backoff_until: Mutex::new(None),
            checker,
        }
    }
    fn backing_off(&self) -> bool {
        match self.backoff_until.lock() {
            Ok(until) => until.is_some_and(|until| Instant::now() < until),
            Err(_) => false,
        }
    }
    fn back_off(&self) {
        if let Ok(mut until) = self.backoff_until.lock() {
            *until = Some(Instant::now() + UNAVAILABLE_BACKOFF);
        }
    }
    /// A successful store call the person started: try again at once.
    pub fn reset_backoff(&self) {
        if let Ok(mut until) = self.backoff_until.lock() {
            *until = None;
        }
    }
}

impl Runtime {
    /// Starts a background maintenance pass, or asks the running one to go round again (never
    /// blocks the caller).
    pub(crate) fn request_maintenance(&self) {
        let Some(runtime) = self.me.get().and_then(|weak| weak.upgrade()) else {
            return;
        };
        runtime.maintenance.again.store(true, Ordering::SeqCst);
        if runtime.maintenance.running.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(move || loop {
            runtime.maintenance.again.store(false, Ordering::SeqCst);
            let _ = runtime.sweep();
            runtime.maintenance.running.store(false, Ordering::SeqCst);
            // A request that arrived during the pass: take the running flag back and go again.
            if !runtime.maintenance.again.load(Ordering::SeqCst)
                || runtime.maintenance.running.swap(true, Ordering::SeqCst)
            {
                break;
            }
        });
    }

    /// Waits (at most `wait`) until no pass of this runtime is running, so a writer does not meet
    /// a reservation that is about to be released.
    pub(crate) fn maintenance_idle(&self, wait: Duration) {
        let deadline = Instant::now() + wait;
        while self.maintenance.running.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Runs a pass in the background and waits for it at most `wait`.
    pub(crate) fn maintenance_now(&self, wait: Duration) {
        self.request_maintenance();
        let deadline = Instant::now() + wait;
        while self.maintenance.running.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// One sweep pass (S1–S3). Returns the number of names still waiting for deletion.
    pub fn sweep(&self) -> usize {
        if self.maintenance.backing_off() {
            return usize::MAX;
        }
        if self.store.locked_without_prompt() {
            self.maintenance.back_off();
            return usize::MAX;
        }
        if self.index.take_recovered() {
            // The record was just merged or restored: let it settle before deleting anything.
            return usize::MAX;
        }
        let op = hex(SecretBytes::random("sweep-op", 12).as_bytes());
        let _lease = self.live_ops.register(&op);
        let owner = Owner {
            extra: Default::default(),
            instance: self.instance.id.clone(),
            op: op.clone(),
        };
        // S1: reserve candidates.
        let now_ms = self.clock.wall_ms();
        let reserved: Vec<(Option<String>, String)> = {
            let live = self.live_ops.lock();
            let result = self.index.transact(|index| {
                let refs = index::live_refs(index);
                // A watched name a live entry took over again: its writer's value is the current
                // one; once the window has passed, the watch has done its job.
                index.late_watch.retain(|name, since| {
                    !(refs.contains(name)
                        && now_ms >= since.saturating_add(index::LATE_WRITE_WINDOW_MS))
                });
                let mut picked: Vec<(Option<String>, String)> = Vec::new();
                for (key, project) in index.projects.iter_mut() {
                    let names: Vec<String> = project
                        .tombstones
                        .iter()
                        .chain(project.orphans.iter())
                        .cloned()
                        .collect();
                    for name in names {
                        if picked.len() >= SWEEP_BATCH {
                            break;
                        }
                        if refs.contains(&name) {
                            continue;
                        }
                        if let Some(current) = project.sweeping.get(&name) {
                            if !self.owner_stopped(current, &live) {
                                continue;
                            }
                        }
                        project.sweeping.insert(name.clone(), owner.clone());
                        picked.push((Some(key.clone()), name));
                    }
                }
                // A watched name no tracking set lists any more (an older copy merged in, a writer
                // that took the name over and left again) is still swept, at the record level.
                let tracked: BTreeSet<String> = index
                    .projects
                    .values()
                    .flat_map(|project| {
                        // Held variables (G-1) count as tracked: a watch on one never sweeps it.
                        project
                            .tombstones
                            .iter()
                            .chain(project.orphans.iter())
                            .chain(project.held.iter())
                    })
                    .chain(index.inherited_orphans.keys())
                    .cloned()
                    .collect();
                let mut inherited: Vec<String> = index.inherited_orphans.keys().cloned().collect();
                inherited.extend(
                    index
                        .late_watch
                        .keys()
                        .filter(|name| !tracked.contains(*name))
                        .cloned(),
                );
                for name in inherited {
                    if picked.len() >= SWEEP_BATCH {
                        break;
                    }
                    if refs.contains(&name) {
                        continue;
                    }
                    if let Some(current) = index.sweeping.get(&name) {
                        if !self.owner_stopped(current, &live) {
                            continue;
                        }
                    }
                    index.sweeping.insert(name.clone(), owner.clone());
                    picked.push((None, name));
                }
                Ok((picked, index.lineage.clone()))
            });
            drop(live);
            match result {
                Ok((picked, lineage)) => {
                    let lineage_ok = lineage;
                    picked
                        .into_iter()
                        .map(|(key, name)| (key, format!("{lineage_ok}\u{1f}{name}")))
                        .collect()
                }
                Err(_) => return usize::MAX,
            }
        };
        // S2: delete each, inside its stripe, after re-verifying the reservation (Rule W).
        let mut gone: Vec<(Option<String>, String, u64)> = Vec::new();
        let mut unavailable = false;
        for (key, tagged) in &reserved {
            let Some((lineage, name)) = tagged.split_once('\u{1f}') else {
                continue;
            };
            // The store may lock during the pass: checked (without a prompt) before every call,
            // because a call on a locked collection would ask the person to unlock it.
            if self.store.locked_without_prompt() {
                self.maintenance.back_off();
                break;
            }
            let verify = |index: &Index| -> std::result::Result<(), Block> {
                if index.lineage != lineage {
                    return Err(Block::new("lineage-changed"));
                }
                if index::live_refs(index).contains(name) {
                    return Err(Block::new("stale-state"));
                }
                let reservation = match key {
                    Some(key) => index.projects.get(key).and_then(|p| p.sweeping.get(name)),
                    None => index.sweeping.get(name),
                };
                if reservation != Some(&owner) {
                    return Err(Block::new("stale-state"));
                }
                // N-2: still marked for deletion and not held (a merge may have held it since the
                // reservation).
                let held = index
                    .projects
                    .values()
                    .any(|project| project.held.contains(name));
                let marked = match key {
                    Some(key) => index.projects.get(key).is_some_and(|project| {
                        project.tombstones.contains(name) || project.orphans.contains(name)
                    }),
                    None => {
                        index.inherited_orphans.contains_key(name)
                            || index.late_watch.contains_key(name)
                    }
                };
                if held || !marked {
                    return Err(Block::new("stale-state"));
                }
                Ok(())
            };
            // When this deletion started: it settles a late-write watch only if it started at
            // least the window after the watch (a write sent before then may still arrive).
            let started = self.clock.wall_ms();
            let outcome = self.guarded(name, verify, |store| {
                store.delete_all(name).and_then(|()| store.get(name))
            });
            match outcome {
                Ok(Ok(None)) => gone.push((key.clone(), name.to_owned(), started)),
                Ok(Err(StoreError::Unavailable(_))) => unavailable = true,
                _ => {}
            }
        }
        if unavailable {
            self.maintenance.back_off();
        }
        // S3: finalise only names this pass still owns.
        let remaining = self
            .index
            .transact(|index| {
                for (key, tagged) in &reserved {
                    let Some((_, name)) = tagged.split_once('\u{1f}') else {
                        continue;
                    };
                    let started = gone
                        .iter()
                        .find(|(k, n, _)| k == key && n == name)
                        .map(|(_, _, started)| *started);
                    // Deleted and found empty; a watched name only once the window has passed
                    // (otherwise it stays tracked and is deleted again by a later pass).
                    let done = started.is_some_and(|started| {
                        index.late_watch.get(name).is_none_or(|since| {
                            started >= since.saturating_add(index::LATE_WRITE_WINDOW_MS)
                        })
                    });
                    if done {
                        index.late_watch.remove(name);
                    }
                    match key {
                        Some(key) => {
                            if let Some(project) = index.projects.get_mut(key) {
                                if project.sweeping.get(name) == Some(&owner) {
                                    project.sweeping.remove(name);
                                    if done {
                                        project.tombstones.remove(name);
                                        project.orphans.remove(name);
                                    }
                                }
                            }
                        }
                        None => {
                            if index.sweeping.get(name) == Some(&owner) {
                                index.sweeping.remove(name);
                                if done {
                                    index.inherited_orphans.remove(name);
                                }
                            }
                        }
                    }
                }
                Ok(index
                    .projects
                    .values()
                    .map(|project| project.tombstones.len() + project.orphans.len())
                    .sum::<usize>()
                    + index.inherited_orphans.len()
                    + index.late_watch.len())
            })
            .unwrap_or(usize::MAX);
        remaining
    }
}
