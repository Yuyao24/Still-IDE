//! Regression tests for the defects confirmed by the adversarial review (D1–D8): each test
//! reproduces the interleaving that broke and checks it can no longer happen, including the
//! forget and sweep afterwards.

use super::index::Entry;
use super::instance::Owner;
use super::secret::SecretBytes;
use super::store::{Store, StoreError};
use super::tests::support::*;
use super::tests::{fa, A, B};
use super::*;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::Mutex as M;
use std::time::Duration;

type Hook = Box<dyn FnOnce() + Send>;

/// A test store with one-shot hooks: `on_set` runs inside a `set` of the named credential (before
/// the value is stored, so the hook can block the writer or change the index while the writer
/// holds its stripe); `on_get` runs inside a `get` of the named credential (before answering).
struct Hooked {
    inner: Shared,
    on_set: M<Option<(String, Hook)>>,
    on_get: M<Option<(String, Hook)>>,
}

impl Hooked {
    fn take(slot: &M<Option<(String, Hook)>>, name: &str) -> Option<Hook> {
        let mut slot = slot.lock().unwrap();
        match slot.as_ref() {
            Some((wanted, _)) if wanted == name => slot.take().map(|(_, hook)| hook),
            _ => None,
        }
    }
}

impl Store for Hooked {
    fn get(&self, name: &str) -> std::result::Result<Option<SecretBytes>, StoreError> {
        if let Some(hook) = Self::take(&self.on_get, name) {
            hook();
        }
        self.inner.get(name)
    }
    fn set(&self, name: &str, value: &str) -> std::result::Result<(), StoreError> {
        if let Some(hook) = Self::take(&self.on_set, name) {
            hook();
        }
        self.inner.set(name, value)
    }
    fn delete(&self, name: &str) -> std::result::Result<(), StoreError> {
        self.inner.delete(name)
    }
    fn unreadable_token(&self, name: &str) -> Option<String> {
        self.inner.unreadable_token(name)
    }
    fn delete_all(&self, name: &str) -> std::result::Result<(), StoreError> {
        self.inner.delete_all(name)
    }
    fn rule_w_violation(&self, name: &str, why: &'static str) {
        self.inner.rule_w_violation(name, why)
    }
    fn locked_without_prompt(&self) -> bool {
        self.inner.locked_without_prompt()
    }
}

struct Hooks {
    on_set: Option<(String, Hook)>,
    on_get: Option<(String, Hook)>,
}

fn runtime_with(world: &World, hooks: Hooks) -> Arc<Runtime> {
    let folder = world.folder.clone();
    Runtime::with_checker(
        Box::new(Hooked {
            inner: Shared(world.store.clone()),
            on_set: M::new(hooks.on_set),
            on_get: M::new(hooks.on_get),
        }),
        world.dir.clone(),
        Box::new(SharedProbes(world.probes.clone())),
        Box::new(SharedClock(world.clock.clone())),
        maintenance::FolderChecker::new(
            Arc::new(move |_: &str, _: Option<&index::Baseline>| *folder.lock().unwrap()),
            Duration::from_secs(3),
        ),
    )
}

fn entry_at(runtime: &Runtime, ident: &Ident, name: &str) -> Option<Entry> {
    runtime
        .index
        .locked(|index| {
            index
                .projects
                .get(&ident.project)
                .and_then(|project| project.entries.get(name).cloned())
        })
        .unwrap()
}

fn orphaned(runtime: &Runtime, ident: &Ident, name: &str) -> bool {
    runtime
        .index
        .locked(|index| {
            index
                .projects
                .get(&ident.project)
                .is_some_and(|project| project.orphans.contains(name))
        })
        .unwrap()
}

fn forget_and_sweep(runtime: &Runtime) {
    runtime
        .forget_request(&fa("forget-after", "remove"))
        .unwrap();
    runtime
        .forget_isolate(&fa("forget-after", "remove"))
        .unwrap();
    runtime
        .forget_confirm(&fa("forget-after", "remove"))
        .unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    runtime.maintenance.reset_backoff();
    runtime.sweep();
}

/// The person's own forget ("Remove all"): explicit.
fn explicit_forget_and_sweep(runtime: &Runtime) {
    let mut args = fa("forget-explicit", "remove");
    args.explicit = true;
    runtime.forget_request(&args).unwrap();
    runtime.forget_isolate(&args).unwrap();
    runtime.forget_confirm(&args).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    runtime.maintenance.reset_backoff();
    runtime.sweep();
}

fn plant_pending(runtime: &Runtime, ident: &Ident, name: &str, wid: &str, writer: Owner) {
    runtime
        .index
        .transact(|index| {
            let mut entry = Entry::new(EntryState::Pending, 1, &ident.path);
            entry.wid = Some(wid.into());
            entry.writer = Some(writer.clone());
            Runtime::project(index, ident)
                .entries
                .insert(name.to_owned(), entry);
            Ok(())
        })
        .unwrap();
}

// ---- D1: pending-write ownership ----

/// The reproduced interleaving: a save is writing (its set is in flight, inside its stripe)
/// while another window evaluates the file. Before the fix the reader read "nothing", dropped
/// the writer's pending entry, and the value then landed unreferenced and survived a forget.
#[test]
fn d1_a_reader_never_resolves_a_live_writers_pending_entry() {
    let world = World::new("fx-d1");
    let probe = world.process();
    let ident = probe.ident(&local("a.py")).unwrap();
    let name = name_of(&probe, &local("a.py"));
    drop(probe);
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let writer = runtime_with(
        &world,
        Hooks {
            on_set: Some((
                name.clone(),
                Box::new(move || {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                }),
            )),
            on_get: None,
        },
    );
    let reader = world.process();
    reader.stripes.set_wait(Duration::from_millis(150));
    let saving = {
        let (writer, ident) = (writer.clone(), ident.clone());
        std::thread::spawn(move || writer.save(&ident, None, A, 0, None))
    };
    entered_rx.recv().unwrap();
    // The writer is inside its set: the reader must neither read "nothing" nor drop the entry.
    let pending = entry_at(&reader, &ident, &name).expect("the writer's pending entry");
    let refused = reader.evaluate(&ident, None).err().map(|block| block.code);
    assert_eq!(refused, Some("write-in-progress"));
    assert_eq!(
        entry_at(&reader, &ident, &name),
        Some(pending),
        "the live writer's entry is untouched"
    );
    release_tx.send(()).unwrap();
    assert_eq!(saving.join().unwrap().unwrap().state, "secure");
    assert_eq!(eval(&reader, &local("a.py")).unwrap().1.as_deref(), Some(A));
    // The forget then really deletes the value.
    forget_and_sweep(&reader);
    assert!(
        !world.store.contains_text("first-marker"),
        "nothing survives the forget"
    );
}

/// A stopped writer's pending entry is resolved only inside the name's stripe: while another
/// operation holds the stripe the reader can't resolve it (it waits, then reports busy).
#[test]
fn d1_a_stopped_writers_entry_is_resolved_only_inside_the_stripe() {
    let world = World::new("fx-d1-dead");
    let runtime = world.process();
    runtime.stripes.set_wait(Duration::from_millis(150));
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    let dead = Owner {
        extra: Default::default(),
        instance: "0000dead".into(),
        op: "gone".into(),
    };
    plant_pending(&runtime, &ident, &name, "w-dead", dead.clone());
    // Another thread holds the stripe (a writer between its verification and its write).
    let (held_tx, held_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder = {
        let (runtime, name) = (runtime.clone(), name.clone());
        std::thread::spawn(move || {
            let _stripe = runtime.stripes.acquire(&name).unwrap();
            held_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        })
    };
    held_rx.recv().unwrap();
    assert_eq!(
        runtime.evaluate(&ident, None).err().map(|block| block.code),
        Some("credential-busy"),
        "not resolved from outside the stripe"
    );
    assert!(entry_at(&runtime, &ident, &name).is_some(), "still pending");
    release_tx.send(()).unwrap();
    holder.join().unwrap();
    // The write never happened: inside the stripe, the entry is dropped.
    assert_eq!(eval(&runtime, &local("a.py")).unwrap().0, "none");
    assert!(entry_at(&runtime, &ident, &name).is_none());
    // A stopped writer whose write did happen: committed with its own identity.
    plant_pending(&runtime, &ident, &name, "w-dead2", dead);
    world
        .store
        .put_raw(&name, encode_stored(1, "w-dead2", B).as_str());
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("secure".into(), Some(B.into()))
    );
}

/// A writer whose entry disappears while it writes (here: removed from inside its own set) orphans
/// the name in its phase C, so the sweep deletes the value; before the fix it was left behind.
#[test]
fn d1_a_writer_whose_entry_vanished_orphans_its_value() {
    let world = World::new("fx-d1-orphan");
    let probe = world.process();
    let ident = probe.ident(&local("a.py")).unwrap();
    let name = name_of(&probe, &local("a.py"));
    drop(probe);
    let other = world.process();
    let (o2, i2, n2) = (other.clone(), ident.clone(), name.clone());
    let writer = runtime_with(
        &world,
        Hooks {
            on_set: Some((
                name.clone(),
                Box::new(move || {
                    o2.index
                        .transact(|index| {
                            Runtime::project(index, &i2).entries.remove(&n2);
                            Ok(())
                        })
                        .unwrap();
                }),
            )),
            on_get: None,
        },
    );
    let refused = writer.save(&ident, None, A, 0, None).unwrap_err();
    assert_eq!(refused.code, "stale-state");
    assert!(
        world.store.contains_text("first-marker"),
        "the write landed"
    );
    assert!(orphaned(&writer, &ident, &name), "and the name is orphaned");
    writer.maintenance_idle(Duration::from_secs(5));
    writer.maintenance.reset_backoff();
    writer.sweep();
    assert!(
        !world.store.contains_text("first-marker"),
        "the sweep deleted it"
    );
}

/// A save never replaces another live writer's pending entry.
#[test]
fn d1_a_save_does_not_replace_a_live_writers_entry() {
    let world = World::new("fx-d1-save");
    let runtime = world.process();
    let other = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    plant_pending(
        &runtime,
        &ident,
        &name,
        "w-other",
        Owner {
            extra: Default::default(),
            instance: other.instance.id.clone(),
            op: "writing".into(),
        },
    );
    assert_eq!(
        runtime.save(&ident, None, B, 1, None).unwrap_err().code,
        "write-in-progress"
    );
    assert_eq!(
        entry_at(&runtime, &ident, &name).and_then(|e| e.wid),
        Some("w-other".into())
    );
    drop(other);
    // Once that process has stopped, its entry can be replaced (its value never landed).
    assert_eq!(
        runtime.save(&ident, None, B, 1, None).unwrap().state,
        "secure"
    );
}

// ---- D8: migration of claimed plain text ----

/// A migration whose pending entry is replaced while it writes neither commits the foreign entry
/// nor touches it; the written value is orphaned and swept.
#[test]
fn d8_a_migration_checks_ownership_on_success_and_failure() {
    let world = World::new("fx-d8");
    let setup = world.process();
    let legacy = old(None, Some(A));
    let file = local("a.py");
    let ident = setup.ident(&file).unwrap();
    let name = name_of(&setup, &file);
    // Claimed in plain text while the store was unavailable.
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    let view = setup.legacy_status(&ident, &legacy).unwrap().unwrap();
    setup
        .legacy_begin(&ident, &legacy, "claim", view.round, &view.tag, "c1", true)
        .unwrap();
    *world.store.fail_set.lock().unwrap() = None;
    setup.maintenance_idle(Duration::from_secs(5));
    drop(setup);
    // The next evaluation migrates; during its write another writer's entry replaces its own.
    let other = world.process();
    // A live writer in another process (its liveness lock is held by `other`).
    let foreign = Owner {
        extra: Default::default(),
        instance: other.instance.id.clone(),
        op: "foreign".into(),
    };
    let (o2, i2, n2, f2) = (other.clone(), ident.clone(), name.clone(), foreign.clone());
    let migrator = runtime_with(
        &world,
        Hooks {
            on_set: Some((
                name.clone(),
                Box::new(move || {
                    o2.index
                        .transact(|index| {
                            let mut entry = Entry::new(EntryState::Pending, 1, &i2.path);
                            entry.wid = Some("w-foreign".into());
                            entry.writer = Some(f2);
                            Runtime::project(index, &i2)
                                .entries
                                .insert(n2.clone(), entry);
                            Ok(())
                        })
                        .unwrap();
                }),
            )),
            on_get: None,
        },
    );
    migrator.stripes.set_wait(Duration::from_millis(150));
    let outcome = eval_with(&migrator, &file, &legacy);
    // The migration's write found its entry replaced: it neither committed over the live
    // writer's entry nor touched it, and now waits for that writer.
    assert_eq!(
        outcome.as_ref().err().map(|block| block.code),
        Some("write-in-progress"),
        "{:?}",
        outcome.as_ref().map(|o| o.0.clone())
    );
    let kept = entry_at(&migrator, &ident, &name).unwrap();
    assert_eq!(
        (kept.state, kept.wid.as_deref(), kept.writer.as_ref()),
        (EntryState::Pending, Some("w-foreign"), Some(&foreign)),
        "the live writer's entry is untouched"
    );
    assert!(orphaned(&migrator, &ident, &name) || index::live_refs_contains(&migrator, &name));
    drop(other);
    // Whatever the evaluation answers, the foreign entry was never committed with the migration's
    // identity, and a stored value no live entry vouches for is not left behind.
    let entry = entry_at(&migrator, &ident, &name);
    assert!(
        entry
            .as_ref()
            .is_none_or(|entry| entry.state != EntryState::Committed
                || entry.wid.as_deref() != Some("w-foreign")),
        "no foreign entry committed: {entry:?} / {:?}",
        outcome.as_ref().map(|o| o.0.clone()).map_err(|b| b.code)
    );
    if let Ok((state, _)) = &outcome {
        if state == "secure" {
            let raw = world.store.raw(&name).unwrap();
            let (_, stored_wid, _) =
                parse_stored(&SecretBytes::copy_of("t", raw.as_bytes())).unwrap();
            assert_eq!(
                stored_wid,
                entry.and_then(|e| e.wid),
                "secure means vouched for"
            );
        }
    }
    forget_and_sweep(&migrator);
    assert!(
        !world.store.contains_text("first-marker"),
        "nothing left after the forget"
    );
}

/// D5: records left aside with no current record (what the old, renaming choice left behind after
/// a failed write) are evidence of earlier use and sources of safety state for the next choice.
#[test]
fn d5_records_left_aside_by_an_interrupted_choice_are_still_sources() {
    use super::index::IndexFiles;
    let (world, _, _) = conflict_world("fx-d5-aside");
    for (from, to) in [
        ("run-env-index.json", "run-env-index.replaced-1-main.json"),
        (
            "run-env-index.bak.json",
            "run-env-index.replaced-1-bak.json",
        ),
    ] {
        std::fs::rename(world.dir.join(from), world.dir.join(to)).unwrap();
    }
    let files = IndexFiles::new(world.dir.clone());
    files.open(&Default::default());
    assert_eq!(
        files.state().unwrap().status,
        "index-lost",
        "not a silent fresh start, even without page evidence"
    );
    assert!(choose_new(&files).unwrap().applied);
    assert!(
        safety_kept(&files),
        "the set-aside records' tombstones are carried"
    );
}

/// D7: a credential committed in one record stays recoverable even if another record lists the
/// same name as unfinished (tombstoned): it is retained, not orphaned and swept.
#[test]
fn d7_a_name_committed_in_one_record_is_not_orphaned_because_another_lists_it() {
    use super::index::IndexFiles;
    let world = World::new("fx-d7-both");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let committed = name_of(&runtime, &local("a.py"));
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let main = std::fs::read(world.dir.join("run-env-index.json")).unwrap();
    let mut other: index::Index = serde_json::from_slice(&main).unwrap();
    other.lineage = "unrelated".into();
    other.projects.clear();
    other
        .projects
        .entry("elsewhere".into())
        .or_default()
        .tombstones
        .insert(committed.clone());
    other.seq += 1;
    other.sum = index::compute_sum(&other);
    std::fs::write(
        world.dir.join("run-env-index.bak.json"),
        serde_json::to_vec(&other).unwrap(),
    )
    .unwrap();
    let files = IndexFiles::new(world.dir.clone());
    files.open(&Default::default());
    assert!(choose_new(&files).unwrap().applied);
    assert_eq!(files.state().unwrap().retained, 1, "retained, not orphaned");
    drop(files);
    let runtime = world.process();
    runtime.maintenance.reset_backoff();
    runtime.sweep();
    assert!(
        world.store.raw(&committed).is_some(),
        "still recoverable by choosing its record"
    );
}

// ---- D2: rebind copies only verified values ----

fn move_destination(world: &World) {
    world
        .probes
        .destinations
        .lock()
        .unwrap()
        .insert("h1".into(), destination("alice", "db1.example", 2200));
}

fn rebind_copy(runtime: &Runtime) -> std::result::Result<(), Block> {
    let detail = eval(runtime, &remote("a.py")).unwrap_err().detail.unwrap();
    let ident = runtime.ident(&remote("a.py")).unwrap();
    runtime.rebind(
        &ident,
        "copy",
        detail["oldDigest"].as_str(),
        detail["newDigest"].as_str().unwrap(),
    )
}

#[test]
fn d2_rebind_refuses_a_foreign_value_and_rolls_back() {
    let world = World::new("fx-d2");
    let runtime = world.process();
    save(&runtime, &remote("a.py"), A);
    let name = name_of(&runtime, &remote("a.py"));
    world
        .store
        .put_raw(&name, encode_stored(1, "foreign", B).as_str());
    move_destination(&world);
    let refused = rebind_copy(&runtime).unwrap_err();
    assert_eq!(
        (refused.code, refused.reason),
        ("unreadable", Some(REASON_CONTESTED))
    );
    // Rolled back: still bound to the old destination, nothing trusted at the new one.
    assert_eq!(
        eval(&runtime, &remote("a.py")).unwrap_err().code,
        "destination-changed"
    );
    assert!(runtime
        .index
        .locked(|index| index.projects.values().all(|p| p.rebind.is_none()))
        .unwrap());
    world
        .probes
        .destinations
        .lock()
        .unwrap()
        .insert("h1".into(), destination("alice", "db1.example", 22));
    assert_eq!(
        eval(&runtime, &remote("a.py")).unwrap_err().reason,
        Some(REASON_CONTESTED),
        "the foreign copy is still refused at the old destination"
    );
}

#[test]
fn d2_rebind_refuses_a_stale_value() {
    let world = World::new("fx-d2-stale");
    let runtime = world.process();
    save(&runtime, &remote("a.py"), A);
    let name = name_of(&runtime, &remote("a.py"));
    let old_raw = world.store.raw(&name).unwrap();
    save(&runtime, &remote("a.py"), B);
    world.store.put_raw(&name, &old_raw);
    move_destination(&world);
    let refused = rebind_copy(&runtime).unwrap_err();
    assert_eq!(refused.code, "stale");
    assert!(!world.store.contains_text("first-marker") || world.store.raw(&name).is_some());
    assert_eq!(
        eval(&runtime, &remote("a.py")).unwrap_err().code,
        "destination-changed",
        "still bound to the old destination"
    );
}

#[test]
fn d2_rebind_refuses_contested_entries() {
    let world = World::new("fx-d2-contested");
    let runtime = world.process();
    save(&runtime, &remote("a.py"), A);
    let ident = runtime.ident(&remote("a.py")).unwrap();
    let name = name_of(&runtime, &remote("a.py"));
    runtime
        .index
        .transact(|index| {
            index
                .projects
                .get_mut(&ident.project)
                .unwrap()
                .entries
                .get_mut(&name)
                .unwrap()
                .contested = true;
            Ok(())
        })
        .unwrap();
    move_destination(&world);
    assert_eq!(rebind_copy(&runtime).unwrap_err().code, "rebind-contested");
}

// ---- D4: legacy claim phase C ----

/// The reproduced interleaving: during the claim's read-back another window requests and isolates
/// a forget. Before the fix phase C forced the record to `Migrated` with no owner and the file was
/// blocked for every project at that path.
#[test]
fn d4_a_claim_never_overrides_a_forget_that_committed_during_it() {
    let world = World::new("fx-d4");
    let other = world.process();
    let legacy = old(None, Some(A));
    let file = local("a.py");
    let setup = world.process();
    let ident = setup.ident(&file).unwrap();
    let name = name_of(&setup, &file);
    let view = setup.legacy_status(&ident, &legacy).unwrap().unwrap();
    drop(setup);
    let o2 = other.clone();
    let claimer = runtime_with(
        &world,
        Hooks {
            on_set: None,
            on_get: Some((
                name.clone(),
                Box::new(move || {
                    o2.forget_request(&fa("f1", "remove")).unwrap();
                    o2.forget_isolate(&fa("f1", "remove")).unwrap();
                }),
            )),
        },
    );
    let refused = claimer
        .legacy_begin(&ident, &legacy, "claim", view.round, &view.tag, "c1", false)
        .unwrap_err();
    assert_eq!(refused.code, "legacy-claim-interrupted");
    let record = claimer
        .index
        .locked(|index| {
            index
                .legacy
                .get(&legacy_root_key("/p/app"))
                .and_then(|records| records.get("a.py"))
                .map(|record| (record.state, record.op.clone()))
        })
        .unwrap();
    assert_eq!(
        record,
        Some((LegacyState::Open, None)),
        "the record stays as the forget left it (reopened)"
    );
    other.forget_confirm(&fa("f1", "remove")).unwrap();
    other.maintenance_idle(Duration::from_secs(5));
    claimer.maintenance_idle(Duration::from_secs(5));
    claimer.maintenance.reset_backoff();
    claimer.sweep();
    assert!(
        !world.store.contains_text("first-marker"),
        "the interrupted claim's credential was swept"
    );
    // The plain-text source is still claimable: the file isn't blocked.
    assert_eq!(
        eval_with(&claimer, &file, &legacy).unwrap_err().code,
        "legacy-unclaimed"
    );
    let view = claimer.legacy_status(&ident, &legacy).unwrap().unwrap();
    claimer
        .legacy_begin(&ident, &legacy, "claim", view.round, &view.tag, "c2", false)
        .unwrap();
    assert_eq!(
        eval_with(&claimer, &file, &legacy).unwrap(),
        ("secure".into(), Some(A.into()))
    );
    let _ = Ordering::SeqCst;
}

// ---- D5: a choice never moves or loses records before its successor is written ----

fn conflict_world(name: &str) -> (World, Vec<u8>, Vec<u8>) {
    use super::index::IndexFiles;
    let world = World::new(name);
    let files = IndexFiles::new(world.dir.clone());
    files
        .transact(|index| {
            let project = index.projects.entry("p".into()).or_default();
            project.tombstones.insert("t-main".into());
            Ok(())
        })
        .unwrap();
    let main = std::fs::read(world.dir.join("run-env-index.json")).unwrap();
    let mut stranger: index::Index = serde_json::from_slice(&main).unwrap();
    stranger.lineage = "unrelated".into();
    stranger.projects.clear();
    stranger
        .projects
        .entry("q".into())
        .or_default()
        .tombstones
        .insert("t-bak".into());
    stranger.sum = index::compute_sum(&stranger);
    let bak = serde_json::to_vec(&stranger).unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), &bak).unwrap();
    (world, main, bak)
}

fn choose_new(files: &index::IndexFiles) -> std::result::Result<index::ChooseOutcome, Block> {
    let state = files.state().unwrap();
    files.choose(&index::ChooseArgs {
        choice: "new".into(),
        basis: state.basis,
        target: None,
        evidence: Default::default(),
    })
}

fn safety_kept(files: &index::IndexFiles) -> bool {
    files
        .transact(|index| {
            let has = |name: &str| {
                index.inherited_orphans.contains_key(name)
                    || index
                        .projects
                        .values()
                        .any(|project| project.tombstones.contains(name))
            };
            Ok(has("t-main") && has("t-bak"))
        })
        .unwrap()
}

#[test]
fn d5_every_failure_boundary_of_a_choice_keeps_the_records_and_their_safety_state() {
    use super::index::{Fault, IndexFiles};
    for fault in [
        Fault::CopyAside,
        Fault::MainTemp,
        Fault::MainRename,
        Fault::MainReadback,
        Fault::MainCorruptAfterRename,
        Fault::BakTemp,
        Fault::BakRename,
        Fault::BakReadback,
        Fault::StopAfterMain,
    ] {
        let (world, main, bak) = conflict_world("fx-d5");
        let files = IndexFiles::new(world.dir.clone());
        files.open(&Default::default());
        assert_eq!(files.state().unwrap().status, "index-lineage-conflict");
        files.inject(&[fault]);
        let first = choose_new(&files);
        let wrote_main = matches!(
            fault,
            Fault::MainReadback
                | Fault::MainCorruptAfterRename
                | Fault::BakTemp
                | Fault::BakRename
                | Fault::BakReadback
                | Fault::StopAfterMain
        );
        if !wrote_main {
            assert!(first.is_err(), "{fault:?}");
            assert_eq!(
                std::fs::read(world.dir.join("run-env-index.json")).unwrap(),
                main,
                "{fault:?}: the original main record is untouched"
            );
            assert_eq!(
                std::fs::read(world.dir.join("run-env-index.bak.json")).unwrap(),
                bak,
                "{fault:?}: the original backup record is untouched"
            );
        }
        // The person retries if needed (looking again whenever the record changed under them);
        // then a fresh process starts.
        for _ in 0..3 {
            if files.state().unwrap().status == "ok" {
                break;
            }
            let _ = choose_new(&files);
        }
        assert_eq!(
            files.state().unwrap().status,
            "ok",
            "{fault:?}: settled after retrying"
        );
        let restarted = IndexFiles::new(world.dir.clone());
        restarted.open(&Default::default());
        assert_eq!(restarted.state().unwrap().status, "ok", "{fault:?}");
        assert!(
            safety_kept(&restarted),
            "{fault:?}: no tombstone of either replaced record was dropped"
        );
    }
}

// ---- D7: committed credentials of replaced records are retained until explicitly deleted ----

#[test]
fn d7_replaced_records_keep_committed_credentials_until_the_person_deletes_them() {
    use super::index::IndexFiles;
    let world = World::new("fx-d7");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let committed = name_of(&runtime, &local("a.py"));
    // An unfinished write in the same record (a stopped writer's pending entry with a value).
    let unfinished = name_of(&runtime, &local("b.py"));
    plant_pending(
        &runtime,
        &ident,
        &unfinished,
        "w-unfinished",
        Owner {
            extra: Default::default(),
            instance: "0000dead".into(),
            op: "x".into(),
        },
    );
    world
        .store
        .put_raw(&unfinished, encode_stored(1, "w-unfinished", B).as_str());
    runtime.maintenance_idle(Duration::from_secs(5));
    // The record now conflicts with an unrelated one; the person keeps the unrelated one.
    let main = std::fs::read(world.dir.join("run-env-index.json")).unwrap();
    let mut stranger: index::Index = serde_json::from_slice(&main).unwrap();
    stranger.lineage = "unrelated".into();
    stranger.projects.clear();
    stranger.seq += 1;
    stranger.sum = index::compute_sum(&stranger);
    std::fs::write(
        world.dir.join("run-env-index.bak.json"),
        serde_json::to_vec(&stranger).unwrap(),
    )
    .unwrap();
    drop(runtime);
    let files = IndexFiles::new(world.dir.clone());
    files.open(&Default::default());
    let state = files.state().unwrap();
    assert_eq!(state.status, "index-lineage-conflict");
    let keep = state
        .candidates
        .iter()
        .find(|c| c.lineage == "unrelated")
        .unwrap()
        .clone();
    let outcome = files
        .choose(&index::ChooseArgs {
            choice: "use".into(),
            basis: state.basis,
            target: Some(index::ChooseTarget {
                lineage: keep.lineage,
                seq: keep.seq,
                sum: keep.sum,
            }),
            evidence: Default::default(),
        })
        .unwrap();
    assert!(outcome.applied);
    assert_eq!(
        outcome.state.retained, 1,
        "the committed set is retained, not orphaned"
    );
    drop(files);
    let runtime = world.process();
    runtime.maintenance.reset_backoff();
    runtime.sweep();
    assert!(
        world.store.contains_text("first-marker"),
        "the retained credential survives the sweep (the replaced record is still a choice)"
    );
    assert!(
        !world.store.contains_text("second-marker"),
        "the unfinished write was orphaned and swept"
    );
    assert!(world.store.raw(&committed).is_some());
    // The person deletes them explicitly.
    assert_eq!(runtime.index.discard_retained().unwrap(), 1);
    runtime.maintenance.reset_backoff();
    runtime.sweep();
    assert!(
        !world.store.contains_text("first-marker"),
        "deleted once asked"
    );
    assert_eq!(runtime.index.state().unwrap().retained, 0);
    let names: Vec<String> = std::fs::read_dir(&world.dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names
        .iter()
        .any(|n| n.starts_with("run-env-index.discarded-")));
    assert!(!names
        .iter()
        .any(|n| n.starts_with("run-env-index.replaced-")));
}

// ---- D9 (found by the D8 test): a forgotten plain-text claim's credential is swept ----

#[test]
fn d9_forgetting_a_migrated_claim_deletes_its_credential() {
    let world = World::new("fx-d9");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    let file = local("a.py");
    let ident = runtime.ident(&file).unwrap();
    let view = runtime.legacy_status(&ident, &legacy).unwrap().unwrap();
    runtime
        .legacy_begin(&ident, &legacy, "claim", view.round, &view.tag, "c1", false)
        .unwrap();
    assert!(world.store.contains_text("first-marker"));
    forget_and_sweep(&runtime);
    assert!(
        !world.store.contains_text("first-marker"),
        "the record's old target no longer keeps the credential alive"
    );
}

// ---- D3 / D6: a delete whose folder report was lost still finishes, and a new project at the
// same path inherits nothing ----

#[test]
fn d6_a_delete_whose_report_was_lost_finishes_after_restart_and_a_recreated_project_starts_clean() {
    let world = World::new("fx-d6");
    let first = world.process();
    save(&first, &local("a.py"), A);
    first.forget_request(&fa("del", "delete")).unwrap();
    // The folder moved to the trash, but the report never reached Rust; then Still closed.
    drop(first);
    let second = world.process();
    assert_eq!(
        eval(&second, &local("a.py")).unwrap_err().code,
        "forget-pending",
        "blocked meanwhile"
    );
    assert_eq!(
        second
            .forget_isolate(&fa("del", "delete"))
            .unwrap_err()
            .code,
        "trash-first",
        "not without the folder outcome"
    );
    // The attention refresh checks the folder: gone (parent unchanged) is recorded...
    world.set_folder_check(maintenance::Check::Absent);
    let status = second.forget_status(&["del".into()]).unwrap();
    assert_eq!(status["ops"][0]["folder"]["outcome"], "gone");
    // ...and reconciliation (now on refresh) can finish it.
    second.forget_isolate(&fa("del", "delete")).unwrap();
    second.forget_confirm(&fa("del", "delete")).unwrap();
    second.maintenance_idle(Duration::from_secs(5));
    second.maintenance.reset_backoff();
    second.sweep();
    assert!(
        !world.store.contains_text("first-marker"),
        "the variables are gone"
    );
    // A new project created at the same path starts without them.
    world.set_folder_check(maintenance::Check::Present);
    assert_eq!(
        eval(&second, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
}

#[test]
fn d6_the_confirmed_override_and_cancel_do_exactly_what_they_say() {
    let world = World::new("fx-d6-actions");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    // Cancel while requested: the project keeps its variables, and nothing asks about a folder
    // that was never moved.
    runtime.forget_request(&fa("c", "delete")).unwrap();
    let cancelled = runtime.forget_cancel(&fa("c", "delete")).unwrap();
    assert!(cancelled.attention.is_empty(), "{:?}", cancelled.attention);
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    // The override, without any folder outcome: forgotten for good.
    runtime.forget_request(&fa("o", "delete")).unwrap();
    let mut args = fa("o", "delete");
    args.user_override = true;
    runtime.forget_isolate(&args).unwrap();
    let done = runtime.forget_confirm(&args).unwrap();
    assert_eq!(
        done.attention,
        vec!["folder"],
        "after the override the folder's fate is still unknown: the person decides"
    );
    runtime.maintenance_idle(Duration::from_secs(5));
    runtime.maintenance.reset_backoff();
    runtime.sweep();
    assert!(!world.store.contains_text("first-marker"));
    assert_eq!(eval(&runtime, &local("a.py")).unwrap().0, "none");
    // Cancel after isolation is refused (the UI never offers it then).
    runtime.forget_request(&fa("x", "remove")).unwrap();
    runtime.forget_isolate(&fa("x", "remove")).unwrap();
    assert_eq!(
        runtime.forget_cancel(&fa("x", "remove")).unwrap_err().code,
        "cancel-not-allowed"
    );
}

// ---- a real second process ----

fn child_runtime(dir: &std::path::Path) -> Arc<Runtime> {
    let probes = Arc::new(TestProbes::default());
    Runtime::with_checker(
        Box::new(Shared(Arc::new(Memory::default()))),
        dir.to_path_buf(),
        Box::new(SharedProbes(probes)),
        Box::new(SharedClock(Arc::new(TestClock {
            base: std::time::Instant::now(),
            offset: M::new(Duration::ZERO),
        }))),
        maintenance::FolderChecker::new(
            Arc::new(|_: &str, _: Option<&index::Baseline>| maintenance::Check::Present),
            Duration::from_secs(3),
        ),
    )
}

fn wait_for(path: &std::path::Path, what: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !path.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs only as the child of `xproc_*` (ignored in normal runs): holds a stripe or a pending write
/// in the shared folder until told to stop, then exits (its locks are released by the OS).
#[test]
#[ignore = "child process helper for the cross-process tests"]
fn xproc_child() {
    let Some(dir) = std::env::var_os("STILL_XPROC_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let role = std::env::var("STILL_XPROC_ROLE").unwrap_or_default();
    let runtime = child_runtime(&dir);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    let _hold = match role.as_str() {
        "stripe" => Some(runtime.stripes.acquire(&name).unwrap()),
        _ => None,
    };
    let _lease = runtime.live_ops.register("child-writing");
    if role == "writer" {
        let writer = runtime.writer("child-writing");
        plant_pending(&runtime, &ident, &name, "w-child", writer);
    }
    std::fs::write(dir.join("child-holding"), b"").unwrap();
    wait_for(&dir.join("child-release"), "the release");
}

fn spawn_child(dir: &std::path::Path, role: &str) -> std::process::Child {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "run_env::tests_fixes::xproc_child",
            "--ignored",
            "--test-threads=1",
            "--quiet",
        ])
        .env("STILL_XPROC_DIR", dir)
        .env("STILL_XPROC_ROLE", role)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn xproc_a_stripe_held_by_another_process_blocks_writers_until_it_exits() {
    let world = World::new("fx-xproc-stripe");
    let mut child = spawn_child(&world.dir, "stripe");
    wait_for(
        &world.dir.join("child-holding"),
        "the child to hold the stripe",
    );
    let runtime = world.process();
    runtime.stripes.set_wait(Duration::from_millis(200));
    let ident = runtime.ident(&local("a.py")).unwrap();
    assert_eq!(
        runtime.save(&ident, None, A, 0, None).unwrap_err().code,
        "credential-busy",
        "the other process's stripe excludes this process's write"
    );
    assert!(!world.store.contains_text("first-marker"));
    std::fs::write(world.dir.join("child-release"), b"").unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(
        runtime.save(&ident, None, A, 0, None).unwrap().state,
        "secure"
    );
}

#[test]
fn xproc_another_processs_pending_write_is_left_alone_while_it_runs_and_resolved_after() {
    let world = World::new("fx-xproc-writer");
    let mut child = spawn_child(&world.dir, "writer");
    wait_for(
        &world.dir.join("child-holding"),
        "the child's pending write",
    );
    let runtime = world.process();
    runtime.stripes.set_wait(Duration::from_millis(200));
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    let pending = entry_at(&runtime, &ident, &name).expect("the child's entry");
    assert_eq!(pending.state, EntryState::Pending);
    assert_eq!(
        runtime.evaluate(&ident, None).err().map(|block| block.code),
        Some("write-in-progress")
    );
    assert_eq!(
        runtime.save(&ident, None, B, 1, None).unwrap_err().code,
        "write-in-progress"
    );
    assert_eq!(
        entry_at(&runtime, &ident, &name),
        Some(pending),
        "untouched"
    );
    std::fs::write(world.dir.join("child-release"), b"").unwrap();
    assert!(child.wait().unwrap().success());
    // The child has exited without finishing: its write never happened, so the entry is dropped
    // (inside the stripe) and the file can be saved.
    assert_eq!(eval(&runtime, &local("a.py")).unwrap().0, "none");
    assert_eq!(
        runtime.save(&ident, None, B, 0, None).unwrap().state,
        "secure"
    );
}

// ---- P2, P3, P6, P7 ----

/// P2: the store locking in the middle of a sweep pass stops the pass before the next store call
/// (a call on a locked collection would prompt); the rest waits for the back-off.
#[test]
fn p2_a_store_that_locks_mid_sweep_stops_the_pass_before_the_next_call() {
    let world = World::new("fx-p2");
    let setup = world.process();
    save(&setup, &local("a.py"), A);
    save(&setup, &local("b.py"), B);
    let names = [
        name_of(&setup, &local("a.py")),
        name_of(&setup, &local("b.py")),
    ];
    let first = names.iter().min().unwrap().clone();
    let second = names.iter().max().unwrap().clone();
    setup.maintenance_idle(Duration::from_secs(5));
    drop(setup);
    let store = world.store.clone();
    let runtime = runtime_with(
        &world,
        Hooks {
            on_set: None,
            // The read-back after the first deletion: the collection locks right then.
            on_get: Some((
                first.clone(),
                Box::new(move || store.locked.store(true, Ordering::SeqCst)),
            )),
        },
    );
    runtime.forget_request(&fa("f", "remove")).unwrap();
    runtime.forget_isolate(&fa("f", "remove")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    assert!(world.store.raw(&first).is_none(), "the first was deleted");
    assert!(
        world.store.raw(&second).is_some(),
        "no call was made once the store locked"
    );
    world.store.locked.store(false, Ordering::SeqCst);
    runtime.maintenance.reset_backoff();
    assert_eq!(runtime.sweep(), 0);
    assert!(world.store.raw(&second).is_none());
}

/// P3: a project's identity is the same before and after its folder is deleted, for the canonical
/// path every caller passes. (A symlinked spelling resolves to the target while it exists, which is
/// why callers pass the stored canonical path.)
#[cfg(unix)]
#[test]
fn p3_a_deleted_folders_identity_is_unchanged_for_its_canonical_path() {
    let base = std::env::temp_dir().join(format!("still-p3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let real = base.join("real").join("proj");
    std::fs::create_dir_all(&real).unwrap();
    let link = base.join("link");
    std::os::unix::fs::symlink(base.join("real"), &link).unwrap();
    let stored = canonical_local_root(real.to_str().unwrap()).unwrap();
    let via_link = canonical_local_root(link.join("proj").to_str().unwrap()).unwrap();
    assert_eq!(
        stored, via_link,
        "while it exists, any spelling resolves to one identity"
    );
    std::fs::remove_dir_all(&real).unwrap();
    assert_eq!(
        canonical_local_root(&stored).unwrap(),
        stored,
        "after deletion, the stored canonical path keeps its identity"
    );
    assert_eq!(
        project_key(&canonical_local_root(&stored).unwrap(), "local"),
        project_key(&stored, "local")
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// P6: the credential-name derivation is pinned. A change would silently tombstone (and delete)
/// every saved credential on the next load, so it must fail here first.
#[test]
fn p6_the_credential_name_derivation_is_pinned() {
    assert_eq!(
        entry_name("/p/app", "local", "local", "a.py", "gen-fixed"),
        P6_PINNED_LOCAL
    );
    assert_eq!(
        entry_name("/srv/app", "ssh:h1", "dest-digest", "src/b.py", "gen-fixed"),
        P6_PINNED_REMOTE
    );
}
const P6_PINNED_LOCAL: &str =
    "runenv:v2:9d4918e30343d99e3f79f8b689b5c55985c0ae316931ae6d5fb147a799fcc755";
const P6_PINNED_REMOTE: &str =
    "runenv:v2:5c6b91c4301797774b8287bfdcd04d17e4f7d62f7f26f352c2d36810f26e539a";

/// P7: a lineage that dropped off the 64-entry predecessor list (and off the page's retired list)
/// is not accepted when its files come back: it is an unrelated record, so Still fails closed and
/// asks the person.
#[test]
fn p7_a_lineage_beyond_the_predecessor_limit_fails_closed() {
    use super::index::IndexFiles;
    let world = World::new("fx-p7");
    let files = IndexFiles::new(world.dir.clone());
    files
        .transact(|index| {
            index.projects.entry("p".into()).or_default().epoch = 1;
            Ok(())
        })
        .unwrap();
    let mut current: index::Index =
        serde_json::from_slice(&std::fs::read(world.dir.join("run-env-index.json")).unwrap())
            .unwrap();
    current.predecessors = (0..64).map(|n| format!("old-{n}")).collect();
    current.sum = index::compute_sum(&current);
    let mut ancient = current.clone();
    ancient.lineage = "ancient".into();
    ancient.predecessors.clear();
    ancient.seq += 100;
    ancient.sum = index::compute_sum(&ancient);
    std::fs::write(
        world.dir.join("run-env-index.json"),
        serde_json::to_vec(&ancient).unwrap(),
    )
    .unwrap();
    std::fs::write(
        world.dir.join("run-env-index.bak.json"),
        serde_json::to_vec(&current).unwrap(),
    )
    .unwrap();
    // A running process.
    assert_eq!(
        files.transact(|_| Ok(())).unwrap_err().code,
        "index-lineage-conflict"
    );
    // A fresh start.
    let fresh = IndexFiles::new(world.dir.clone());
    fresh.open(&Default::default());
    assert_eq!(fresh.state().unwrap().status, "index-lineage-conflict");
}

// ---- fixtures for the desktop test of the record dialog and the attention banner ----

/// Writes index fixtures into `STILL_FIXTURE_DIR` (ignored in normal runs; used by the desktop
/// test script): `conflict` (a record with one committed credential, plus an unrelated record in
/// the backup file) or `attention` (a first-attempt delete still waiting for its folder outcome).
#[test]
#[ignore = "fixture writer for the desktop test"]
fn fixture_writer() {
    let Some(dir) = std::env::var_os("STILL_FIXTURE_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let kind = std::env::var("STILL_FIXTURE_KIND").unwrap_or_default();
    for name in ["run-env-index.json", "run-env-index.bak.json"] {
        let _ = std::fs::remove_file(dir.join(name));
    }
    let files = index::IndexFiles::new(dir.clone());
    match kind.as_str() {
        "conflict" => {
            files
                .transact(|index| {
                    let key = project_key("/tmp/still-sim-kept/proj", "local");
                    let project = index.projects.entry(key).or_insert_with(|| Project {
                        extra: Default::default(),
                        root: "/tmp/still-sim-kept/proj".into(),
                        slot: "local".into(),
                        generation: "gen-sim".into(),
                        ..Default::default()
                    });
                    let name = entry_name(
                        "/tmp/still-sim-kept/proj",
                        "local",
                        "local",
                        "main.py",
                        "gen-sim",
                    );
                    let mut entry = Entry::new(EntryState::Committed, 1, "main.py");
                    entry.wid = Some("w-sim".into());
                    project.entries.insert(name, entry);
                    Ok(())
                })
                .unwrap();
            let main = std::fs::read(dir.join("run-env-index.json")).unwrap();
            let mut other: index::Index = serde_json::from_slice(&main).unwrap();
            other.lineage = "sim-unrelated".into();
            other.projects.clear();
            other.predecessors.clear();
            other.seq += 1;
            other.sum = index::compute_sum(&other);
            std::fs::write(
                dir.join("run-env-index.bak.json"),
                serde_json::to_vec(&other).unwrap(),
            )
            .unwrap();
        }
        "attention" => {
            files
                .transact(|index| {
                    let root = "/tmp/still-sim-gone/proj";
                    let project = index
                        .projects
                        .entry(project_key(root, "local"))
                        .or_insert_with(|| Project {
                            extra: Default::default(),
                            root: root.into(),
                            slot: "local".into(),
                            generation: "gen-sim".into(),
                            ..Default::default()
                        });
                    project.forget.insert(
                        "sim-op".into(),
                        index::ForgetOp {
                            extra: Default::default(),
                            decision: false,
                            explicit: false,
                            phase: index::Phase::Requested,
                            kind: "delete".into(),
                            at: index::unix_now(),
                            folder: Some(index::FolderState {
                                extra: Default::default(),
                                outcome: index::FolderOutcome::Pending,
                                path: root.into(),
                                baseline: None,
                                ack: Default::default(),
                            }),
                            ..Default::default()
                        },
                    );
                    Ok(())
                })
                .unwrap();
        }
        _ => panic!("unknown fixture"),
    }
}

// ---- F1: a forget can't be cancelled once its folder is recorded as moved or gone ----

fn report_folder(runtime: &Runtime, op: &str, value: &str) -> forget::OpStatus {
    let mut args = fa(op, "delete");
    args.value = Some(value.into());
    runtime.forget_folder(&args).unwrap()
}

/// The full sequence: request, move the folder, report it, isolation fails, cancel is attempted
/// (also after a restart), then a project is recreated at the same path. It never gets the old
/// variables; the forget finishes once isolation can be written.
fn f1_moved_folder_sequence(outcome: &str) {
    let world = World::new("fx-f1");
    let first = world.process();
    save(&first, &local("a.py"), A);
    first.forget_request(&fa("del", "delete")).unwrap();
    match outcome {
        "trashed" => {
            assert_eq!(
                report_folder(&first, "del", "trashed")
                    .folder
                    .unwrap()
                    .outcome,
                "trashed"
            );
        }
        _ => {
            // The report never arrived; the folder check finds the folder gone.
            world.set_folder_check(maintenance::Check::Absent);
            let status = first.forget_status(&["del".into()]).unwrap();
            assert_eq!(status["ops"][0]["folder"]["outcome"], "gone");
        }
    }
    // Isolation fails (its write can't be made).
    first.index.inject(&[index::Fault::MainTemp]);
    assert_eq!(
        first.forget_isolate(&fa("del", "delete")).unwrap_err().code,
        "index-unwritable"
    );
    // Cancelling is refused, now and after a restart.
    let refused = first.forget_cancel(&fa("del", "delete")).unwrap_err();
    assert_eq!(refused.code, "cancel-not-allowed");
    assert_eq!(refused.detail.unwrap()["folder"]["outcome"], outcome);
    drop(first);
    let second = world.process();
    assert_eq!(
        second.forget_cancel(&fa("del", "delete")).unwrap_err().code,
        "cancel-not-allowed",
        "the folder outcome is durable"
    );
    // A project recreated at the same path: blocked, never the old variables.
    world.set_folder_check(maintenance::Check::Present);
    assert_eq!(
        eval(&second, &local("a.py")).unwrap_err().code,
        "forget-pending"
    );
    assert!(launch::resolve(
        &second,
        &local("a.py"),
        &launch::LaunchRequest {
            kind: "run".into(),
            target: "local".into(),
            memory: false
        },
        None
    )
    .token
    .is_none());
    // Reconciliation finishes it (no override needed: the folder outcome allows isolation).
    second.forget_isolate(&fa("del", "delete")).unwrap();
    second.forget_confirm(&fa("del", "delete")).unwrap();
    second.maintenance_idle(Duration::from_secs(5));
    second.maintenance.reset_backoff();
    second.sweep();
    assert!(!world.store.contains_text("first-marker"), "deleted");
    assert_eq!(
        eval(&second, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
}

#[test]
fn f1_a_trashed_folder_forget_cannot_be_cancelled_and_a_recreated_project_starts_clean() {
    f1_moved_folder_sequence("trashed");
}

#[test]
fn f1_a_gone_folder_forget_cannot_be_cancelled_and_a_recreated_project_starts_clean() {
    f1_moved_folder_sequence("gone");
}

#[test]
fn f1_cancel_still_works_while_the_folder_outcome_is_unknown_or_not_trashed() {
    let world = World::new("fx-f1-unknown");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    // Unknown (pending): accepted, also after a restart.
    runtime.forget_request(&fa("u", "delete")).unwrap();
    drop(runtime);
    let runtime = world.process();
    let cancelled = runtime.forget_cancel(&fa("u", "delete")).unwrap();
    assert_eq!(cancelled.variables.outcome.as_deref(), Some("cancelled"));
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    // Reported not trashed (the move failed): accepted.
    runtime.forget_request(&fa("n", "delete")).unwrap();
    report_folder(&runtime, "n", "notTrashed");
    assert!(runtime.forget_cancel(&fa("n", "delete")).is_ok());
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
}

/// Two diverged copies of the record (same lineage and sequence): one cancelled the forget while
/// the folder was still unknown, the other recorded the folder as moved. The merge never lets
/// the cancellation win.
#[test]
fn f1_a_merge_never_lets_a_cancellation_win_over_a_moved_folder() {
    use super::index::IndexFiles;
    let world = World::new("fx-f1-merge");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.forget_request(&fa("del", "delete")).unwrap();
    report_folder(&runtime, "del", "trashed");
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let main: index::Index =
        serde_json::from_slice(&std::fs::read(world.dir.join("run-env-index.json")).unwrap())
            .unwrap();
    // The other copy: same lineage and sequence, the operation cancelled (folder unknown).
    let mut other = main.clone();
    let project = other.projects.get_mut(&ident.project).unwrap();
    let mut op = project.forget.remove("del").unwrap();
    op.folder.as_mut().unwrap().outcome = index::FolderOutcome::Pending;
    project.settled.insert(
        "del".into(),
        index::Settlement {
            extra: Default::default(),
            outcome: "cancelled".into(),
            kind: op.kind.clone(),
            at: op.at,
            via: None,
            covered: Default::default(),
            isolated_epoch: None,
            folder: op.folder.clone(),
        },
    );
    other.sum = index::compute_sum(&other);
    std::fs::write(
        world.dir.join("run-env-index.bak.json"),
        serde_json::to_vec(&other).unwrap(),
    )
    .unwrap();
    let files = IndexFiles::new(world.dir.clone());
    let (active, cancelled) = files
        .transact(|index| {
            let project = &index.projects[&ident.project];
            Ok((
                project
                    .forget
                    .get("del")
                    .map(|op| (op.phase, op.folder.as_ref().map(|f| f.outcome))),
                project.settled.contains_key("del"),
            ))
        })
        .unwrap();
    assert_eq!(
        active,
        Some((index::Phase::Requested, Some(index::FolderOutcome::Trashed)))
    );
    assert!(!cancelled, "the cancellation was dropped");
    drop(files);
    let runtime = world.process();
    assert_eq!(
        runtime
            .forget_cancel(&fa("del", "delete"))
            .unwrap_err()
            .code,
        "cancel-not-allowed"
    );
    // Both copies cancelled, but one recorded the folder as moved: the operation is requested
    // again at the current epoch, so its isolation really rotates the generation.
    let mut a = other.clone();
    let mut b = other.clone();
    b.projects
        .get_mut(&ident.project)
        .unwrap()
        .settled
        .get_mut("del")
        .unwrap()
        .folder
        .as_mut()
        .unwrap()
        .outcome = index::FolderOutcome::Trashed;
    a.sum = index::compute_sum(&a);
    b.sum = index::compute_sum(&b);
    let merged = index::merge(&a, &b);
    let project = &merged.projects[&ident.project];
    assert!(!project.settled.contains_key("del"));
    let reopened = &project.forget["del"];
    assert_eq!(reopened.phase, index::Phase::Requested);
    assert_eq!(reopened.requested_epoch, project.epoch);
}

// ---- F2: checksums independent of this build's struct layout; unknown fields kept ----

/// A record as this build writes it, as a JSON value (checksum emptied).
fn record_value(world: &World) -> serde_json::Value {
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.maintenance_idle(Duration::from_secs(5));
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(world.dir.join("run-env-index.json")).unwrap())
            .unwrap();
    value["sum"] = serde_json::Value::String(String::new());
    value
}

/// Every entry object in a record value.
fn entries_of(
    value: &mut serde_json::Value,
) -> Vec<&mut serde_json::Map<String, serde_json::Value>> {
    let mut out = Vec::new();
    for project in value["projects"].as_object_mut().unwrap().values_mut() {
        for entry in project["entries"].as_object_mut().unwrap().values_mut() {
            out.push(entry.as_object_mut().unwrap());
        }
    }
    out
}

/// What an earlier build wrote: its own compact JSON, checksummed over those bytes with the
/// checksum emptied (no `c1:` prefix).
fn earlier_format(value: &serde_json::Value) -> Vec<u8> {
    let text = serde_json::to_string(value).unwrap();
    assert!(text.contains("\"sum\":\"\""));
    let sum = hex(&sha256(text.as_bytes()));
    text.replacen("\"sum\":\"\"", &format!("\"sum\":\"{sum}\""), 1)
        .into_bytes()
}

/// What a newer build writes: the canonical checksum over its value (unknown fields included).
fn canonical_format(value: &serde_json::Value) -> Vec<u8> {
    let mut value = value.clone();
    value["sum"] = serde_json::Value::String(index::canonical_sum(&value));
    serde_json::to_vec(&value).unwrap()
}

fn write_both(world: &World, main: &[u8], bak: &[u8]) {
    std::fs::write(world.dir.join("run-env-index.json"), main).unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), bak).unwrap();
}

fn status_of_files(world: &World) -> &'static str {
    let files = index::IndexFiles::new(world.dir.clone());
    files.open(&Default::default());
    files.state().unwrap().status
}

/// The previous Step 6 build wrote `owner` where this build has `writer` (and no `writer`), with
/// the earlier checksum. It is accepted, nothing is lost, and the unknown `owner` field survives
/// this build's rewrite.
#[test]
fn f2_a_previous_build_record_with_owner_is_accepted_and_its_unknown_field_kept() {
    let world = World::new("fx-f2-owner");
    let mut value = record_value(&world);
    for entry in entries_of(&mut value) {
        let writer = entry.remove("writer").unwrap_or(serde_json::Value::Null);
        entry.insert("owner".into(), writer);
    }
    let bytes = earlier_format(&value);
    write_both(&world, &bytes, &bytes);
    assert_eq!(status_of_files(&world), "ok", "not treated as damaged");
    let runtime = world.process();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("secure".into(), Some(A.into())),
        "the saved variables are still usable"
    );
    // A change rewrites the record in this build's format: `owner` is still there, checksum c1.
    save(&runtime, &local("b.py"), B);
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let mut after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(world.dir.join("run-env-index.json")).unwrap())
            .unwrap();
    assert!(after["sum"].as_str().unwrap().starts_with("c1:"));
    let kept = entries_of(&mut after)
        .into_iter()
        .filter(|entry| entry.contains_key("owner"))
        .count();
    assert_eq!(
        kept, 1,
        "the unknown field of the untouched entry survived the rewrite"
    );
    // A restart reads the rewritten record.
    assert_eq!(status_of_files(&world), "ok");
    let runtime = world.process();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    assert_eq!(
        eval(&runtime, &local("b.py")).unwrap().1.as_deref(),
        Some(B)
    );
}

/// A newer build's record with fields this build doesn't know (at the top, in a project and in an
/// entry): accepted, and every unknown field survives reading, rewriting and restarting.
#[test]
fn f2_a_record_with_unknown_fields_is_accepted_and_they_survive_rewrites() {
    let world = World::new("fx-f2-unknown");
    let mut value = record_value(&world);
    value["future_top"] = serde_json::json!({"nested": [1, 2.5, "x"], "flag": true});
    for project in value["projects"].as_object_mut().unwrap().values_mut() {
        project["future_project"] = serde_json::json!("kept");
    }
    for entry in entries_of(&mut value) {
        entry.insert("future_entry".into(), serde_json::json!(42));
    }
    let bytes = canonical_format(&value);
    write_both(&world, &bytes, &bytes);
    assert_eq!(status_of_files(&world), "ok");
    let runtime = world.process();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    save(&runtime, &local("b.py"), B);
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    for file in ["run-env-index.json", "run-env-index.bak.json"] {
        let mut after: serde_json::Value =
            serde_json::from_slice(&std::fs::read(world.dir.join(file)).unwrap()).unwrap();
        assert_eq!(
            after["future_top"],
            serde_json::json!({"nested": [1, 2.5, "x"], "flag": true}),
            "{file}"
        );
        assert!(after["projects"]
            .as_object()
            .unwrap()
            .values()
            .all(|project| project["future_project"] == "kept"));
        assert_eq!(
            entries_of(&mut after)
                .into_iter()
                .filter(|entry| entry.get("future_entry") == Some(&serde_json::json!(42)))
                .count(),
            1,
            "{file}: the entry that carried it still does"
        );
    }
    assert_eq!(status_of_files(&world), "ok", "restart");
}

/// The canonical checksum doesn't depend on key order or whitespace.
#[test]
fn f2_the_canonical_checksum_ignores_key_order_and_layout() {
    let world = World::new("fx-f2-order");
    let mut value = record_value(&world);
    value["zz_unknown"] = serde_json::json!({"b": 1, "a": 2});
    let canonical = canonical_format(&value);
    // The same record pretty-printed, with every object's keys reversed.
    fn reversed(value: &serde_json::Value) -> String {
        match value {
            serde_json::Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                keys.reverse();
                let parts: Vec<String> = keys
                    .into_iter()
                    .map(|key| {
                        format!(
                            "\n  {}: {}",
                            serde_json::to_string(key).unwrap(),
                            reversed(&map[key])
                        )
                    })
                    .collect();
                format!("{{{}\n}}", parts.join(","))
            }
            serde_json::Value::Array(items) => {
                format!(
                    "[{}]",
                    items.iter().map(reversed).collect::<Vec<_>>().join(", ")
                )
            }
            other => serde_json::to_string(other).unwrap(),
        }
    }
    let parsed: serde_json::Value = serde_json::from_slice(&canonical).unwrap();
    let shuffled = reversed(&parsed);
    write_both(&world, shuffled.as_bytes(), shuffled.as_bytes());
    assert_eq!(status_of_files(&world), "ok");
}

/// A wrong checksum is still rejected, in either format, and so is a record whose content changed
/// after it was checksummed.
#[test]
fn f2_a_wrong_checksum_is_rejected_in_either_format() {
    let world = World::new("fx-f2-wrong");
    let value = record_value(&world);
    let mut wrong_canonical = value.clone();
    wrong_canonical["sum"] = serde_json::json!(format!("c1:{}", "0".repeat(64)));
    let wrong_canonical = serde_json::to_vec(&wrong_canonical).unwrap();
    write_both(&world, &wrong_canonical, &wrong_canonical);
    assert_eq!(status_of_files(&world), "index-damaged");
    let mut wrong_earlier = value.clone();
    wrong_earlier["sum"] = serde_json::json!("0".repeat(64));
    let wrong_earlier = serde_json::to_vec(&wrong_earlier).unwrap();
    write_both(&world, &wrong_earlier, &wrong_earlier);
    assert_eq!(status_of_files(&world), "index-damaged");
    // Tampered after checksumming: an entry's revision changed.
    for format in [
        earlier_format as fn(&serde_json::Value) -> Vec<u8>,
        canonical_format,
    ] {
        let good = format(&value);
        let mut tampered: serde_json::Value = serde_json::from_slice(&good).unwrap();
        for entry in entries_of(&mut tampered) {
            entry.insert("rev".into(), serde_json::json!(99));
        }
        let text = serde_json::to_vec(&tampered).unwrap();
        write_both(&world, &text, &text);
        assert_eq!(status_of_files(&world), "index-damaged");
    }
}

/// Main and backup in every combination of earlier-format valid, current valid and corrupt.
#[test]
fn f2_main_and_backup_combinations_of_formats_recover_safely() {
    let world = World::new("fx-f2-combos");
    let value = record_value(&world);
    let earlier = earlier_format(&value);
    let current = canonical_format(&value);
    let corrupt = b"{\"v\":2,\"seq\":1,\"sum\":\"broken\"".to_vec();
    let cases: Vec<(&str, &[u8], &[u8], &str)> = vec![
        ("earlier+current", &earlier, &current, "ok"),
        ("current+earlier", &current, &earlier, "ok"),
        ("earlier+corrupt", &earlier, &corrupt, "ok"),
        ("corrupt+earlier", &corrupt, &earlier, "ok"),
        ("current+corrupt", &current, &corrupt, "ok"),
        ("corrupt+current", &corrupt, &current, "ok"),
        ("corrupt+corrupt", &corrupt, &corrupt, "index-damaged"),
    ];
    for (name, main, bak, expected) in cases {
        write_both(&world, main, bak);
        assert_eq!(status_of_files(&world), expected, "{name}");
        if expected == "ok" {
            let runtime = world.process();
            assert_eq!(
                eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
                Some(A),
                "{name}: the saved variables are intact"
            );
            drop(runtime);
            // After the repair both files are valid again.
            assert_eq!(status_of_files(&world), "ok", "{name}: after repair");
        }
    }
}

// ---- P1: a stopped writer's late write never becomes usable and never leaves cleanup ----

fn dead_owner() -> Owner {
    Owner {
        extra: Default::default(),
        instance: "0000dead".into(),
        op: "gone".into(),
    }
}

fn watched(runtime: &Runtime, name: &str) -> Option<u64> {
    runtime
        .index
        .locked(|index| index.late_watch.get(name).copied())
        .unwrap()
}

/// Is the name still tracked for deletion anywhere (a project's orphans or tombstones, the
/// inherited orphans, or the watch itself)?
fn tracked(runtime: &Runtime, name: &str) -> bool {
    runtime
        .index
        .locked(|index| {
            index.late_watch.contains_key(name)
                || index.inherited_orphans.contains_key(name)
                || index.projects.values().any(|project| {
                    project.orphans.contains(name) || project.tombstones.contains(name)
                })
        })
        .unwrap()
}

fn sweep_now(runtime: &Runtime) {
    runtime.maintenance_idle(Duration::from_secs(5));
    runtime.maintenance.reset_backoff();
    runtime.sweep();
}

fn advance(world: &World, by: Duration) {
    *world.clock.offset.lock().unwrap() += by;
}

const PAST_WINDOW: Duration = Duration::from_millis(index::LATE_WRITE_WINDOW_MS + 60_000);

/// The stopped writer's entry is resolved while its write isn't in the store; the write then lands
/// (the provider processed the timed-out request late) BEFORE the first sweep. The value is never
/// used, the first sweep deletes it, and the name stays tracked until a deletion after the window.
#[test]
fn p1_a_late_write_before_the_first_sweep_is_never_usable_and_is_deleted() {
    let world = World::new("fx-p1-before");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    plant_pending(&runtime, &ident, &name, "w-dead", dead_owner());
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
    assert!(entry_at(&runtime, &ident, &name).is_none());
    assert!(
        orphaned(&runtime, &ident, &name),
        "orphaned (the reviewer's fix)"
    );
    assert!(
        watched(&runtime, &name).is_some(),
        "and watched for a late write"
    );
    // The late write lands.
    world
        .store
        .put_raw(&name, encode_stored(1, "w-dead", B).as_str());
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None),
        "a late value no entry names is never used"
    );
    sweep_now(&runtime);
    assert!(
        world.store.raw(&name).is_none(),
        "the first sweep deleted it"
    );
    assert!(
        tracked(&runtime, &name),
        "but the name is still tracked (window not over)"
    );
    // After the window, a deletion that finds the name empty settles it.
    advance(&world, PAST_WINDOW);
    sweep_now(&runtime);
    assert!(world.store.raw(&name).is_none());
    assert!(!tracked(&runtime, &name), "settled only after the window");
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
}

/// The same, but the late write lands AFTER an initial sweep had already deleted the name and
/// found it empty, and after a restart: the name was still tracked, so a later sweep deletes it.
#[test]
fn p1_a_late_write_after_an_initial_sweep_is_still_deleted_across_a_restart() {
    let world = World::new("fx-p1-after");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    plant_pending(&runtime, &ident, &name, "w-dead", dead_owner());
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
    sweep_now(&runtime);
    assert!(world.store.raw(&name).is_none());
    assert!(
        tracked(&runtime, &name),
        "an early empty result doesn't settle it"
    );
    drop(runtime);
    // Restart; the late write arrives.
    let runtime = world.process();
    assert!(watched(&runtime, &name).is_some(), "the watch is durable");
    world
        .store
        .put_raw(&name, encode_stored(1, "w-dead", B).as_str());
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
    advance(&world, PAST_WINDOW);
    sweep_now(&runtime);
    assert!(
        world.store.raw(&name).is_none(),
        "deleted by the later sweep"
    );
    assert!(!tracked(&runtime, &name));
}

/// A deletion that started before the window ended doesn't settle a name even if it is reported
/// after the window (the decision uses when the deletion started).
#[test]
fn p1_only_a_deletion_started_after_the_window_settles_a_name() {
    let world = World::new("fx-p1-start");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    plant_pending(&runtime, &ident, &name, "w-dead", dead_owner());
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
    // Just inside the window: deleted, still tracked.
    advance(
        &world,
        Duration::from_millis(index::LATE_WRITE_WINDOW_MS - 60_000),
    );
    sweep_now(&runtime);
    assert!(tracked(&runtime, &name));
    advance(&world, Duration::from_secs(120));
    sweep_now(&runtime);
    assert!(!tracked(&runtime, &name));
}

/// A forget that isolates a stopped writer's pending entry (the general rule in every change):
/// the tombstoned name is watched, and a late write after the forget's sweep is deleted too.
#[test]
fn p1_a_forget_over_a_stopped_writers_entry_watches_the_name() {
    let world = World::new("fx-p1-forget");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    plant_pending(&runtime, &ident, &name, "w-dead", dead_owner());
    forget_and_sweep(&runtime);
    assert!(watched(&runtime, &name).is_some());
    assert!(tracked(&runtime, &name));
    world
        .store
        .put_raw(&name, encode_stored(1, "w-dead", B).as_str());
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
    advance(&world, PAST_WINDOW);
    sweep_now(&runtime);
    assert!(world.store.raw(&name).is_none());
    assert!(!tracked(&runtime, &name));
}

/// A committed entry that is forgotten had no write in flight: it is not watched (cleanup isn't
/// delayed for nothing).
#[test]
fn p1_a_committed_entry_is_not_watched() {
    let world = World::new("fx-p1-committed");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let name = name_of(&runtime, &local("a.py"));
    forget_and_sweep(&runtime);
    assert!(watched(&runtime, &name).is_none());
    assert!(!tracked(&runtime, &name));
    assert!(world.store.raw(&name).is_none());
}

/// The watch survives the index machinery: merges of diverged copies keep the latest time, a
/// successor record carries the other records' watches, and a watched name that no tracking set
/// lists any more is still swept.
#[test]
fn p1_the_watch_is_carried_through_merge_and_succession_and_swept_on_its_own() {
    let mut a = Index::default();
    let mut b = Index::default();
    index::watch_late(&mut a, "n1", 100);
    index::watch_late(&mut b, "n1", 200);
    index::watch_late(&mut b, "n2", 50);
    let merged = index::merge(&a, &b);
    assert_eq!(merged.late_watch.get("n1"), Some(&200));
    assert_eq!(merged.late_watch.get("n2"), Some(&50));
    let successor = index::build_successor(Some(&a), &[b.clone()], &[]);
    assert_eq!(successor.late_watch.get("n1"), Some(&200));
    assert!(successor.late_watch.contains_key("n2"));
    assert!(
        successor.inherited_orphans.contains_key("n2"),
        "unfinished: inherited"
    );
    // Swept on its own: a watched name no tracking set lists.
    let world = World::new("fx-p1-alone");
    let runtime = world.process();
    let name = name_of(&runtime, &local("a.py"));
    let now = runtime.clock.wall_ms();
    runtime
        .index
        .transact(|index| {
            index::watch_late(index, &name, now);
            Ok(())
        })
        .unwrap();
    world
        .store
        .put_raw(&name, encode_stored(1, "w-x", B).as_str());
    sweep_now(&runtime);
    assert!(
        world.store.raw(&name).is_none(),
        "deleted though no set listed it"
    );
    assert!(tracked(&runtime, &name), "still watched inside the window");
    advance(&world, PAST_WINDOW);
    sweep_now(&runtime);
    assert!(!tracked(&runtime, &name));
}

// ---- D-A / T1: a moved folder is never misreported into a cancellable forget ----

fn no_ticket(runtime: &Arc<Runtime>) -> bool {
    launch::resolve(
        runtime,
        &local("a.py"),
        &launch::LaunchRequest {
            kind: "run".into(),
            target: "local".into(),
            memory: false,
        },
        None,
    )
    .token
    .is_none()
}

fn finish_forget(runtime: &Runtime, op: &str) {
    runtime.forget_isolate(&fa(op, "delete")).unwrap();
    runtime.forget_confirm(&fa(op, "delete")).unwrap();
    sweep_now(runtime);
}

fn folder_outcome(runtime: &Runtime, op: &str) -> String {
    runtime.forget_status(&[op.to_owned()]).unwrap()["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|status| status["op"] == op)
        .map(|status| {
            status["folder"]["outcome"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .unwrap_or_default()
}

/// D-A, the Rust side of the sequence: the folder is moved, every report fails, the folder check
/// can't tell. The page's cancel handler re-reports the move: from then on Rust refuses any cancel.
/// After a restart a project at the same path is blocked, then starts clean once the forget ends.
#[test]
fn da_a_move_the_report_of_which_failed_is_re_reported_and_never_cancelled() {
    let world = World::new("fx-da");
    let first = world.process();
    save(&first, &local("a.py"), A);
    first.forget_request(&fa("del", "delete")).unwrap();
    // The folder is moved; the check can't establish it (e.g. it times out).
    world.set_folder_check(maintenance::Check::Unavailable("timeout"));
    for _ in 0..3 {
        first.index.inject(&[index::Fault::MainTemp]);
        let mut args = fa("del", "delete");
        args.value = Some("trashed".into());
        assert_eq!(
            first.forget_folder(&args).unwrap_err().code,
            "index-unwritable"
        );
    }
    assert_eq!(
        folder_outcome(&first, "del"),
        "pending",
        "Rust doesn't know"
    );
    // The cancel handler re-reports first; Rust then refuses the cancel (the page never sends it,
    // and Rust would refuse it anyway).
    assert_eq!(
        report_folder(&first, "del", "trashed")
            .folder
            .unwrap()
            .outcome,
        "trashed"
    );
    assert_eq!(
        first.forget_cancel(&fa("del", "delete")).unwrap_err().code,
        "cancel-not-allowed"
    );
    assert!(
        world.store.contains_text("first-marker"),
        "kept until isolated"
    );
    drop(first);
    // Restart; a project recreated at the same path.
    let second = world.process();
    assert_eq!(
        eval(&second, &local("a.py")).unwrap_err().code,
        "forget-pending"
    );
    assert!(no_ticket(&second), "no launch can use the old variables");
    assert_eq!(
        second.forget_cancel(&fa("del", "delete")).unwrap_err().code,
        "cancel-not-allowed"
    );
    // Reconciliation finishes it: isolation rotates the generation, the value is deleted.
    finish_forget(&second, "del");
    assert!(!world.store.contains_text("first-marker"));
    assert_eq!(
        eval(&second, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
    drop(second);
    let third = world.process();
    assert_eq!(eval(&third, &local("a.py")).unwrap(), ("none".into(), None));
}

/// D-A, Rust's own defence: even without any report, a cancel whose folder a fresh check finds gone
/// records `gone` and is refused. A folder that is there (or can't be checked) still cancels.
#[test]
fn da_a_cancel_checks_the_folder_afresh_and_refuses_when_it_is_gone() {
    let world = World::new("fx-da-check");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.forget_request(&fa("del", "delete")).unwrap();
    world.set_folder_check(maintenance::Check::Absent);
    assert_eq!(
        runtime
            .forget_cancel(&fa("del", "delete"))
            .unwrap_err()
            .code,
        "cancel-not-allowed"
    );
    assert_eq!(folder_outcome(&runtime, "del"), "gone");
    finish_forget(&runtime, "del");
    assert!(!world.store.contains_text("first-marker"));
    // Present: the cancel still works (nothing moved).
    let world = World::new("fx-da-present");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.forget_request(&fa("del", "delete")).unwrap();
    runtime.forget_cancel(&fa("del", "delete")).unwrap();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    // Unknown (the check can't answer): still cancellable, as before.
    let world = World::new("fx-da-unknown");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.forget_request(&fa("del", "delete")).unwrap();
    world.set_folder_check(maintenance::Check::Unavailable("permission"));
    runtime.forget_cancel(&fa("del", "delete")).unwrap();
}

/// T1: moving the folder threw after the folder went. The page reports "not moved" and cancels;
/// Rust's fresh check finds it gone, records `gone` (not `notTrashed`) and refuses the cancel. The
/// forget finishes and a project at the same path never gets the old variables.
#[test]
fn t1_a_move_that_fails_after_the_folder_went_is_never_reported_as_not_moved() {
    let world = World::new("fx-t1");
    let first = world.process();
    save(&first, &local("a.py"), A);
    first.forget_request(&fa("del", "delete")).unwrap();
    world.set_folder_check(maintenance::Check::Absent);
    assert_eq!(
        report_folder(&first, "del", "notTrashed")
            .folder
            .unwrap()
            .outcome,
        "gone"
    );
    assert_eq!(
        first.forget_cancel(&fa("del", "delete")).unwrap_err().code,
        "cancel-not-allowed"
    );
    drop(first);
    let second = world.process();
    world.set_folder_check(maintenance::Check::Present);
    assert_eq!(
        eval(&second, &local("a.py")).unwrap_err().code,
        "forget-pending"
    );
    assert!(no_ticket(&second));
    finish_forget(&second, "del");
    assert!(!world.store.contains_text("first-marker"));
    assert_eq!(
        eval(&second, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
    // A move that really failed (folder still there): "not moved" is recorded and cancelling works.
    let world = World::new("fx-t1-present");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.forget_request(&fa("del", "delete")).unwrap();
    assert_eq!(
        report_folder(&runtime, "del", "notTrashed")
            .folder
            .unwrap()
            .outcome,
        "notTrashed"
    );
    runtime.forget_cancel(&fa("del", "delete")).unwrap();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
}

// ---- D-B: writes in flight dropped by merges and reconstruction are watched ----

fn read_index(world: &World) -> index::Index {
    serde_json::from_slice(&std::fs::read(world.dir.join("run-env-index.json")).unwrap()).unwrap()
}

fn write_backup(world: &World, other: &index::Index) {
    let mut other = other.clone();
    other.sum = index::compute_sum(&other);
    std::fs::write(
        world.dir.join("run-env-index.bak.json"),
        serde_json::to_vec(&other).unwrap(),
    )
    .unwrap();
}

/// After the merge, the name is tracked until a deletion after the window, across a restart, and
/// a late write after an earlier empty-store sweep is still deleted.
fn tracked_until_safe(world: &World, name: &str, late_wid: &str, file: &str) {
    let runtime = world.process();
    // The merge result is durable (its watch included).
    runtime.index.transact(|_| Ok(())).unwrap();
    assert!(
        read_index(world).late_watch.contains_key(name),
        "watch written to disk"
    );
    assert!(tracked(&runtime, name));
    sweep_now(&runtime);
    assert!(world.store.raw(name).is_none());
    assert!(
        tracked(&runtime, name),
        "an early empty result doesn't settle it"
    );
    drop(runtime);
    world
        .store
        .put_raw(name, encode_stored(1, late_wid, B).as_str());
    let runtime = world.process();
    assert!(tracked(&runtime, name), "durable across a restart");
    assert!(
        !index::live_refs_contains(&runtime, name),
        "nothing live names the late value's credential"
    );
    assert_ne!(
        eval(&runtime, &local(file))
            .ok()
            .and_then(|(_, text)| text)
            .as_deref(),
        Some(B),
        "the late value is never used for the file it was written for"
    );
    advance(world, PAST_WINDOW);
    sweep_now(&runtime);
    assert!(world.store.raw(name).is_none(), "deleted");
    assert!(!tracked(&runtime, name), "settled only after the window");
}

/// One copy holds a stopped writer's pending entry; the diverged other copy rotated the project.
/// The merge tombstones the pending entry: its name is watched (before the fix it was only
/// tombstoned, so a late write after the first sweep was left untracked).
#[test]
fn db_a_pending_entry_dropped_by_merging_diverged_copies_is_watched() {
    let world = World::new("fx-db-pending");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident_b = runtime.ident(&local("b.py")).unwrap();
    let name = name_of(&runtime, &local("b.py"));
    plant_pending(&runtime, &ident_b, &name, "w-dead", dead_owner());
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let main = read_index(&world);
    assert!(
        !main.late_watch.contains_key(&name),
        "not watched while it is live"
    );
    let mut other = main.clone();
    let project = other.projects.get_mut(&ident_b.project).unwrap();
    project.epoch += 1;
    project.generation = "gen-diverged".into();
    project.entries.clear();
    write_backup(&world, &other);
    tracked_until_safe(&world, &name, "w-dead", "b.py");
}

/// Two diverged copies each hold a different rebind attempt: the merge keeps one and tombstones the
/// other's staged names, which are watched.
#[test]
fn db_a_staged_rebind_name_dropped_by_a_merge_is_watched() {
    let world = World::new("fx-db-rebind");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let attempt = |op: &str, at: u64, staged: &str| index::RebindOp {
        extra: Default::default(),
        owner: Owner {
            extra: Default::default(),
            instance: "0000dead".into(),
            op: op.into(),
        },
        old_digest: String::new(),
        new_digest: "d".into(),
        new_display: "d".into(),
        base_epoch: 0,
        base_generation: String::new(),
        staged_generation: "staged".into(),
        items: vec![index::RebindItem {
            extra: Default::default(),
            old_name: String::new(),
            staged_name: staged.into(),
            path: "a.py".into(),
            rev: 1,
            wid: "w-staged".into(),
            source_wid: None,
        }],
        aborted: false,
        at,
    };
    let mut main = read_index(&world);
    main.projects.get_mut(&ident.project).unwrap().rebind = Some(attempt("ra", 1, "staged-a"));
    main.sum = index::compute_sum(&main);
    std::fs::write(
        world.dir.join("run-env-index.json"),
        serde_json::to_vec(&main).unwrap(),
    )
    .unwrap();
    let mut other = main.clone();
    other.projects.get_mut(&ident.project).unwrap().rebind = Some(attempt("rb", 2, "staged-b"));
    write_backup(&world, &other);
    let files = index::IndexFiles::new(world.dir.clone());
    let merged = files.transact(|index| Ok(index.clone())).unwrap();
    drop(files);
    assert!(merged.projects[&ident.project]
        .tombstones
        .contains("staged-b"));
    assert!(
        merged.late_watch.contains_key("staged-b"),
        "the dropped attempt's name is watched"
    );
    tracked_until_safe(&world, "staged-b", "w-staged", "a.py");
}

/// A record the person didn't keep holds a session-only entry (its write's outcome unknown): the
/// successor inherits it as an orphan and watches it.
#[test]
fn db_a_session_only_entry_dropped_when_a_record_is_chosen_is_watched() {
    let world = World::new("fx-db-choose");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident_b = runtime.ident(&local("b.py")).unwrap();
    let name = name_of(&runtime, &local("b.py"));
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let main = read_index(&world);
    let mut stranger = main.clone();
    stranger.lineage = "unrelated".into();
    stranger.seq += 1;
    let mut entry = Entry::new(EntryState::Session, 1, "b.py");
    entry.wid = Some("w-session".into());
    stranger.projects.get_mut(&ident_b.project).unwrap().entries =
        [(name.clone(), entry)].into_iter().collect();
    write_backup(&world, &stranger);
    let files = index::IndexFiles::new(world.dir.clone());
    files.open(&Default::default());
    let state = files.state().unwrap();
    assert_eq!(state.status, "index-lineage-conflict");
    let keep = state
        .candidates
        .iter()
        .find(|c| c.lineage != "unrelated")
        .unwrap()
        .clone();
    files
        .choose(&index::ChooseArgs {
            choice: "use".into(),
            basis: state.basis,
            target: Some(index::ChooseTarget {
                lineage: keep.lineage,
                seq: keep.seq,
                sum: keep.sum,
            }),
            evidence: Default::default(),
        })
        .unwrap();
    drop(files);
    let chosen = read_index(&world);
    assert!(chosen.inherited_orphans.contains_key(&name));
    assert!(
        chosen.late_watch.contains_key(&name),
        "the unknown write is watched"
    );
    tracked_until_safe(&world, &name, "w-session", "b.py");
}

/// normalize itself: an in-flight entry it drops (tombstoned name) is watched.
#[test]
fn db_normalize_watches_an_in_flight_entry_it_drops() {
    let mut index = Index::default();
    let mut project = Project::default();
    project
        .entries
        .insert("n".into(), Entry::new(EntryState::Pending, 1, "a.py"));
    project.tombstones.insert("n".into());
    index.projects.insert("p".into(), project);
    index::normalize(&mut index);
    assert!(index.projects["p"].entries.is_empty());
    assert!(index.late_watch.contains_key("n"));
    let again = index.clone();
    index::normalize(&mut index);
    assert_eq!(index, again, "idempotent");
}

// ---- T2: a forget one copy never saw can't leave that copy's variables usable ----

fn decision_of(runtime: &Runtime, op: &str) -> bool {
    runtime.forget_status(&[op.to_owned()]).unwrap()["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|status| status["op"] == op)
        .is_some_and(|status| status["variables"]["decision"] == true)
}

fn decide_to_forget(runtime: &Runtime, op: &str) {
    let mut args = fa(op, "delete");
    args.user_override = true;
    runtime.forget_isolate(&args).unwrap();
    runtime.forget_confirm(&fa(op, "delete")).unwrap();
    sweep_now(runtime);
}

/// While a forget waits for the person: blocked, nothing usable, nothing deleted, no cancel, and an
/// automatic isolation (reconciliation) is refused. Also after a restart.
fn blocked_and_preserved(world: &World, runtime: &Arc<Runtime>, op: &str, kept: &str) {
    assert_eq!(
        eval(runtime, &local("a.py")).unwrap_err().code,
        "forget-pending"
    );
    assert!(no_ticket(runtime), "no launch can use any of them");
    assert!(
        decision_of(runtime, op),
        "the page is told a decision is needed"
    );
    assert_eq!(
        runtime.forget_isolate(&fa(op, "delete")).unwrap_err().code,
        "decision-needed",
        "never isolated automatically"
    );
    assert_eq!(
        runtime.forget_cancel(&fa(op, "delete")).unwrap_err().code,
        "cancel-not-allowed",
        "no cancel that would make them usable again"
    );
    sweep_now(runtime);
    assert!(
        world.store.raw(kept).is_some(),
        "the kept variables aren't deleted silently"
    );
}

/// T2 + M2, diverged copies: copy A requested a delete (folder trashed) at epoch 0; copy B never
/// saw it, rotated to epoch 1 and saved new variables there. The merge keeps B's entry (it may be
/// newer than the forget) but the forget is active again at B's epoch and waits for the person:
/// blocked meanwhile, deleted only on the explicit decision, after which nothing old is usable.
#[test]
fn t2_m2_a_forget_unseen_by_the_surviving_copy_blocks_its_variables_until_the_person_decides() {
    let world = World::new("fx-t2-merge");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.forget_request(&fa("del", "delete")).unwrap();
    report_folder(&runtime, "del", "trashed");
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let main = read_index(&world);
    let mut other = main.clone();
    let project = other.projects.get_mut(&ident.project).unwrap();
    project.forget.clear();
    project.joiners.clear();
    project.epoch += 1;
    project.generation = "gen-diverged".into();
    let path = main.projects[&ident.project]
        .entries
        .values()
        .next()
        .unwrap()
        .path
        .clone();
    let diverged = super::entry_name(&project.root, "local", "local", &path, "gen-diverged");
    let mut entry = Entry::new(EntryState::Committed, 1, &path);
    entry.wid = Some("w-diverged".into());
    project.entries = [(diverged.clone(), entry)].into_iter().collect();
    world
        .store
        .put_raw(&diverged, encode_stored(1, "w-diverged", B).as_str());
    write_backup(&world, &other);
    let second = world.process();
    blocked_and_preserved(&world, &second, "del", &diverged);
    let merged = read_index(&world);
    let op = &merged.projects[&ident.project].forget["del"];
    assert_eq!(op.requested_epoch, merged.projects[&ident.project].epoch);
    assert!(op.decision);
    drop(second);
    // Restart: still blocked, still kept.
    let third = world.process();
    blocked_and_preserved(&world, &third, "del", &diverged);
    // The explicit decision: isolated (generation rotated), deleted.
    decide_to_forget(&third, "del");
    assert!(world.store.raw(&diverged).is_none());
    assert!(
        !world.store.contains_text("second-marker") && !world.store.contains_text("first-marker")
    );
    assert_eq!(eval(&third, &local("a.py")).unwrap(), ("none".into(), None));
    drop(third);
    // Restart and a project at the same path: nothing old; a new save is the only value.
    let fourth = world.process();
    assert_eq!(
        eval(&fourth, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
    save(&fourth, &local("a.py"), A);
    assert_eq!(eval(&fourth, &local("a.py")).unwrap().1.as_deref(), Some(A));
    assert!(!world.store.contains_text("second-marker"));
}

/// T2 + M2 through a record choice: the kept record (epoch 1, a saved value) never saw a forget the
/// other record holds. The kept value is blocked, not deleted, until the person decides.
#[test]
fn t2_m2_a_forget_carried_into_a_chosen_record_blocks_its_variables_until_the_person_decides() {
    let world = World::new("fx-t2-choose");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    forget_and_sweep(&runtime); // epoch 1
    save(&runtime, &local("a.py"), B);
    let kept = name_of(&runtime, &local("a.py"));
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let main = read_index(&world);
    let mut stranger = main.clone();
    stranger.lineage = "unrelated".into();
    stranger.seq += 1;
    let project = stranger.projects.get_mut(&ident.project).unwrap();
    project.entries.clear();
    project.settled.clear();
    project.tombstones.clear();
    project.epoch = 0;
    project.generation = "gen-stranger".into();
    project.forget = [(
        "del".to_owned(),
        index::ForgetOp {
            extra: Default::default(),
            decision: false,
            explicit: false,
            phase: index::Phase::Requested,
            kind: "delete".into(),
            at: index::unix_now(),
            requested_epoch: 0,
            folder: Some(index::FolderState {
                extra: Default::default(),
                outcome: index::FolderOutcome::Trashed,
                path: project.root.clone(),
                baseline: None,
                ack: Default::default(),
            }),
            ..Default::default()
        },
    )]
    .into_iter()
    .collect();
    write_backup(&world, &stranger);
    let files = index::IndexFiles::new(world.dir.clone());
    files.open(&Default::default());
    let state = files.state().unwrap();
    let keep = state
        .candidates
        .iter()
        .find(|c| c.lineage != "unrelated")
        .unwrap()
        .clone();
    files
        .choose(&index::ChooseArgs {
            choice: "use".into(),
            basis: state.basis,
            target: Some(index::ChooseTarget {
                lineage: keep.lineage,
                seq: keep.seq,
                sum: keep.sum,
            }),
            evidence: Default::default(),
        })
        .unwrap();
    drop(files);
    let chosen = read_index(&world);
    let project = &chosen.projects[&ident.project];
    assert_eq!(project.forget["del"].requested_epoch, project.epoch);
    assert!(
        project.entries.contains_key(&kept),
        "the kept record's entry is kept"
    );
    let second = world.process();
    blocked_and_preserved(&world, &second, "del", &kept);
    drop(second);
    let third = world.process();
    blocked_and_preserved(&world, &third, "del", &kept);
    decide_to_forget(&third, "del");
    assert!(!world.store.contains_text("second-marker"));
    assert_eq!(eval(&third, &local("a.py")).unwrap(), ("none".into(), None));
    drop(third);
    let fourth = world.process();
    assert_eq!(
        eval(&fourth, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
}

/// M2: a new forget the person requests for the project is the decision: it joins the waiting
/// forget, which can then be finished on its behalf.
#[test]
fn m2_a_new_forget_request_for_the_project_is_the_decision() {
    let world = World::new("fx-m2-request");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime
        .index
        .transact(|index| {
            let project = index.projects.get_mut(&ident.project).unwrap();
            project.forget.insert(
                "carried".into(),
                index::ForgetOp {
                    extra: Default::default(),
                    decision: true,
                    explicit: false,
                    phase: index::Phase::Requested,
                    kind: "remove".into(),
                    at: 1,
                    requested_epoch: project.epoch,
                    ..Default::default()
                },
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(
        runtime
            .forget_isolate(&fa("carried", "remove"))
            .unwrap_err()
            .code,
        "decision-needed"
    );
    let mut mine = fa("mine", "remove");
    mine.explicit = true; // "Remove all": the person's own request
    assert_eq!(
        runtime.forget_request(&mine).unwrap().variables.state,
        "joined"
    );
    let mut on_behalf = fa("carried", "remove");
    on_behalf.on_behalf_of = Some("mine".into());
    runtime.forget_isolate(&on_behalf).unwrap();
    runtime.forget_confirm(&fa("carried", "remove")).unwrap();
    sweep_now(&runtime);
    assert!(!world.store.contains_text("first-marker"));
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
}

/// M2: when the surviving copy holds no entries for the project, nothing needs protecting: the
/// unseen forget is simply requested again at its epoch (finished automatically, as before).
#[test]
fn m2_with_nothing_to_protect_no_decision_is_asked() {
    let mut x = index::Index::default();
    let mut y = index::Index::default();
    let mut winner = Project {
        epoch: 1,
        generation: "g".into(),
        ..Default::default()
    };
    winner.slot = "local".into();
    let mut loser = Project {
        epoch: 0,
        generation: "g0".into(),
        ..Default::default()
    };
    loser.forget.insert(
        "del".into(),
        index::ForgetOp {
            extra: Default::default(),
            decision: false,
            explicit: false,
            phase: index::Phase::Isolated,
            kind: "remove".into(),
            at: 1,
            requested_epoch: 0,
            ..Default::default()
        },
    );
    x.projects.insert("p".into(), winner);
    y.projects.insert("p".into(), loser);
    let merged = index::merge(&x, &y);
    let op = &merged.projects["p"].forget["del"];
    assert!(!op.decision, "no decision: nothing would be lost");
    assert_eq!(
        op.phase,
        index::Phase::Isolated,
        "F-3: already isolated and nothing to protect: left as it is (it completes on its own)"
    );
}

// ---- M1: a write taken over by another writer under the same name is still watched ----

fn watch_on_disk(world: &World, name: &str) -> bool {
    read_index(world).late_watch.contains_key(name)
}

/// W1 starts a write and stops (its pending entry stays); W2 takes the same name over and commits;
/// the project is forgotten and the name swept; W1's delayed write then arrives. The name stays
/// tracked (on disk, across restarts) until a deletion after the window, and neither W1's nor W2's
/// value is ever usable after the forget.
#[test]
fn m1_a_write_taken_over_by_another_writer_stays_watched_through_forget_and_sweep() {
    let world = World::new("fx-m1-takeover");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    plant_pending(&runtime, &ident, &name, "w1", dead_owner());
    assert!(watched(&runtime, &name).is_none());
    // W2 takes the name over (the stopped writer's entry is replaced) and commits.
    runtime.save(&ident, None, B, 1, None).unwrap();
    let entry = entry_at(&runtime, &ident, &name).unwrap();
    assert_eq!(entry.state, EntryState::Committed);
    assert_ne!(entry.wid.as_deref(), Some("w1"));
    assert!(
        watched(&runtime, &name).is_some(),
        "W1's write can still land: watched"
    );
    assert!(watch_on_disk(&world, &name));
    // Forget and sweep: W2's value is deleted, the name stays tracked (W1's write may come).
    forget_and_sweep(&runtime);
    assert!(world.store.raw(&name).is_none());
    assert!(tracked(&runtime, &name));
    drop(runtime);
    // W1's delayed write arrives.
    world
        .store
        .put_raw(&name, encode_stored(1, "w1", A).as_str());
    let runtime = world.process();
    assert!(
        tracked(&runtime, &name) && watch_on_disk(&world, &name),
        "durable"
    );
    assert!(!index::live_refs_contains(&runtime, &name));
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None),
        "neither W1's nor W2's value"
    );
    advance(&world, PAST_WINDOW);
    sweep_now(&runtime);
    assert!(world.store.raw(&name).is_none(), "W1's late value deleted");
    assert!(!tracked(&runtime, &name), "settled only after the window");
    drop(runtime);
    let runtime = world.process();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
    assert!(!world.store.contains_text("first-marker"));
    assert!(!world.store.contains_text("second-marker"));
}

/// The same for a session-only entry (a write whose outcome was never known) replaced by a save.
#[test]
fn m1_a_session_only_write_replaced_by_a_save_is_watched() {
    let world = World::new("fx-m1-session");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    runtime
        .index
        .transact(|index| {
            let mut entry = Entry::new(EntryState::Session, 1, &ident.path);
            entry.wid = Some("w-session".into());
            Runtime::project(index, &ident)
                .entries
                .insert(name.clone(), entry);
            Ok(())
        })
        .unwrap();
    assert!(watched(&runtime, &name).is_none());
    runtime.save(&ident, None, B, 1, None).unwrap();
    assert!(watched(&runtime, &name).is_some());
    assert!(watch_on_disk(&world, &name));
}

/// Equal epoch and generation: one copy holds W1's pending entry, the diverged other copy holds
/// W2's committed entry for the same name (higher revision). The merge keeps W2's; W1's write is
/// watched, and stays tracked through forget, sweep, a late write and a restart.
#[test]
fn m1_a_merge_keeping_another_writers_entry_watches_the_replaced_write() {
    let world = World::new("fx-m1-merge");
    let runtime = world.process();
    save(&runtime, &local("b.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    plant_pending(&runtime, &ident, &name, "w1", dead_owner());
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let main = read_index(&world);
    let mut other = main.clone();
    let mut committed = Entry::new(EntryState::Committed, 2, &ident.path);
    committed.wid = Some("w2".into());
    other
        .projects
        .get_mut(&ident.project)
        .unwrap()
        .entries
        .insert(name.clone(), committed);
    world
        .store
        .put_raw(&name, encode_stored(2, "w2", B).as_str());
    write_backup(&world, &other);
    let runtime = world.process();
    runtime.index.transact(|_| Ok(())).unwrap();
    assert_eq!(
        entry_at(&runtime, &ident, &name).unwrap().wid.as_deref(),
        Some("w2"),
        "the merge kept W2's entry"
    );
    assert!(watched(&runtime, &name).is_some() && watch_on_disk(&world, &name));
    forget_and_sweep(&runtime);
    assert!(world.store.raw(&name).is_none());
    assert!(tracked(&runtime, &name));
    drop(runtime);
    world
        .store
        .put_raw(&name, encode_stored(1, "w1", A).as_str());
    let runtime = world.process();
    assert!(tracked(&runtime, &name));
    assert!(!index::live_refs_contains(&runtime, &name));
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
    advance(&world, PAST_WINDOW);
    sweep_now(&runtime);
    assert!(world.store.raw(&name).is_none());
    assert!(!tracked(&runtime, &name));
}

/// Same write identity: a pending entry committed by its own writer is not watched (nothing else
/// can still arrive), so cleanup isn't delayed for nothing.
#[test]
fn m1_a_write_committed_by_its_own_writer_is_not_watched() {
    let world = World::new("fx-m1-own");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let name = name_of(&runtime, &local("a.py"));
    assert!(watched(&runtime, &name).is_none());
}

/// Fresh, not cached: the status check has just cached "present"; the folder is then moved. The
/// cancel's check must see it gone (the cached result would let the cancel through).
#[test]
fn t1_the_cancel_check_is_fresh_not_the_cached_status_result() {
    let world = World::new("fx-t1-fresh");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.forget_request(&fa("del", "delete")).unwrap();
    world.set_folder_check(maintenance::Check::Present);
    let status = runtime.forget_status(&["del".to_owned()]).unwrap();
    let path = status["ops"][0]["folder"]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(status["ops"][0]["folder"]["check"], "present");
    // The folder moves. The cached result is held (as if its interval hadn't passed), so the
    // cached check answers "present" deterministically, whatever the timing.
    runtime.maintenance.checker.hold_cached(&path);
    world.set_folder_check(maintenance::Check::Absent);
    assert_eq!(
        runtime.maintenance.checker.check(&path, None),
        maintenance::Check::Present,
        "the cached check still answers present"
    );
    assert_eq!(
        runtime
            .forget_cancel(&fa("del", "delete"))
            .unwrap_err()
            .code,
        "cancel-not-allowed"
    );
    assert_eq!(folder_outcome(&runtime, "del"), "gone");
}

// ---- F-1: a joined forget whose target the surviving copy already settled ----

fn join(target: &str, epoch: u64) -> index::Join {
    index::Join {
        extra: Default::default(),
        explicit: false,
        target: target.into(),
        kind: "remove".into(),
        requested_epoch: epoch,
        retry: false,
        at: index::unix_now(),
        folder: None,
    }
}

/// Base: T requested. Copy B (surviving): T isolated and confirmed, then a new save. Copy A: the
/// person's request J joined T and A never saw T finish. Before the fix, the merge dropped T (it
/// is settled in B) and J was promoted as "covered" by T's settlement: B's later save stayed
/// usable, with no decision. Now J is a forget of its own, waiting for the person.
#[test]
fn fx1_a_joined_forget_whose_target_the_surviving_copy_settled_waits_for_a_decision() {
    let world = World::new("fx-fx1-merge");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.forget_request(&fa("t", "remove")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    let base = read_index(&world);
    runtime.forget_isolate(&fa("t", "remove")).unwrap();
    runtime.forget_confirm(&fa("t", "remove")).unwrap();
    sweep_now(&runtime);
    save(&runtime, &local("a.py"), B);
    let kept = name_of(&runtime, &local("a.py"));
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let surviving = read_index(&world);
    let mut other = base.clone();
    other.seq = surviving.seq;
    let epoch = base.projects[&ident.project].epoch;
    other
        .projects
        .get_mut(&ident.project)
        .unwrap()
        .joiners
        .insert("j".into(), join("t", epoch));
    write_backup(&world, &other);
    let second = world.process();
    blocked_and_preserved(&world, &second, "j", &kept);
    let merged = read_index(&world);
    let project = &merged.projects[&ident.project];
    assert!(
        !project.joiners.contains_key("j"),
        "promoted, not left as a joiner"
    );
    assert!(project.forget["j"].decision);
    assert_eq!(project.forget["j"].requested_epoch, project.epoch);
    // Normalising again (every load does) keeps the decision.
    let mut again = merged.clone();
    index::normalize(&mut again);
    index::normalize(&mut again);
    assert!(again.projects[&ident.project].forget["j"].decision);
    drop(second);
    // Recovery: the main file is damaged; the backup holds the same decision.
    std::fs::write(world.dir.join("run-env-index.json"), b"{broken").unwrap();
    let third = world.process();
    blocked_and_preserved(&world, &third, "j", &kept);
    decide_to_forget(&third, "j");
    assert!(!world.store.contains_text("second-marker"));
    assert_eq!(eval(&third, &local("a.py")).unwrap(), ("none".into(), None));
    drop(third);
    let fourth = world.process();
    assert_eq!(
        eval(&fourth, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
}

/// The same through a record choice: the kept record settled T and saved again; the other record
/// holds J joined to T (still active there).
#[test]
fn fx1_a_joined_forget_carried_into_a_chosen_record_waits_for_a_decision() {
    let world = World::new("fx-fx1-choose");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.forget_request(&fa("t", "remove")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    let base = read_index(&world);
    runtime.forget_isolate(&fa("t", "remove")).unwrap();
    runtime.forget_confirm(&fa("t", "remove")).unwrap();
    sweep_now(&runtime);
    save(&runtime, &local("a.py"), B);
    let kept = name_of(&runtime, &local("a.py"));
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let chosen_before = read_index(&world);
    let mut stranger = base.clone();
    stranger.lineage = "unrelated".into();
    stranger.seq = chosen_before.seq + 1;
    let project = stranger.projects.get_mut(&ident.project).unwrap();
    project.entries.clear();
    let epoch = project.epoch;
    project.joiners.insert("j".into(), join("t", epoch));
    write_backup(&world, &stranger);
    let files = index::IndexFiles::new(world.dir.clone());
    files.open(&Default::default());
    let state = files.state().unwrap();
    let keep = state
        .candidates
        .iter()
        .find(|c| c.lineage != "unrelated")
        .unwrap()
        .clone();
    files
        .choose(&index::ChooseArgs {
            choice: "use".into(),
            basis: state.basis,
            target: Some(index::ChooseTarget {
                lineage: keep.lineage,
                seq: keep.seq,
                sum: keep.sum,
            }),
            evidence: Default::default(),
        })
        .unwrap();
    drop(files);
    let chosen = read_index(&world);
    let project = &chosen.projects[&ident.project];
    assert!(project.forget["j"].decision && !project.joiners.contains_key("j"));
    let second = world.process();
    blocked_and_preserved(&world, &second, "j", &kept);
    drop(second);
    let third = world.process();
    blocked_and_preserved(&world, &third, "j", &kept);
    decide_to_forget(&third, "j");
    assert!(!world.store.contains_text("second-marker"));
    assert_eq!(eval(&third, &local("a.py")).unwrap(), ("none".into(), None));
}

// ---- F-2: same epoch and generation, both merge directions ----

/// Copy X requested forget T; copy Y never saw it and saved a new value for b.py in the same
/// generation. Same sequence number, different contents: merged. T waits for the person; Y's newer
/// value is kept (blocked) until then. `y_is_main` swaps which file holds which copy.
fn fx2_equal_epoch(y_is_main: bool, with_new_save: bool) {
    let world = World::new("fx-fx2");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name_b = name_of(&runtime, &local("b.py"));
    runtime.maintenance_idle(Duration::from_secs(5));
    let base = read_index(&world);
    runtime.forget_request(&fa("t", "remove")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let x = read_index(&world);
    let mut y = base.clone();
    y.seq = x.seq;
    if with_new_save {
        let path_b = runtime_path(&world, "b.py");
        let mut entry = Entry::new(EntryState::Committed, 1, &path_b);
        entry.wid = Some("w-y".into());
        y.projects
            .get_mut(&ident.project)
            .unwrap()
            .entries
            .insert(name_b.clone(), entry);
        world
            .store
            .put_raw(&name_b, encode_stored(1, "w-y", B).as_str());
    }
    let mut y_signed = y.clone();
    y_signed.sum = index::compute_sum(&y_signed);
    if y_is_main {
        std::fs::write(
            world.dir.join("run-env-index.json"),
            serde_json::to_vec(&y_signed).unwrap(),
        )
        .unwrap();
        write_backup(&world, &x);
    } else {
        write_backup(&world, &y);
    }
    let second = world.process();
    if !with_new_save {
        // Control: Y holds nothing X didn't know: no decision, the forget finishes on its own.
        assert!(!decision_of(&second, "t"));
        second.forget_isolate(&fa("t", "remove")).unwrap();
        second.forget_confirm(&fa("t", "remove")).unwrap();
        sweep_now(&second);
        assert!(!world.store.contains_text("first-marker"));
        return;
    }
    blocked_and_preserved(&world, &second, "t", &name_b);
    drop(second);
    let third = world.process();
    blocked_and_preserved(&world, &third, "t", &name_b);
    decide_to_forget(&third, "t");
    assert!(!world.store.contains_text("second-marker"));
    assert!(!world.store.contains_text("first-marker"));
    assert_eq!(eval(&third, &local("b.py")).unwrap(), ("none".into(), None));
    drop(third);
    let fourth = world.process();
    assert_eq!(
        eval(&fourth, &local("b.py")).unwrap(),
        ("none".into(), None)
    );
}

fn runtime_path(world: &World, file: &str) -> String {
    world.process().ident(&local(file)).unwrap().path
}

#[test]
fn fx2_equal_epoch_unseen_forget_waits_for_a_decision_x_main() {
    fx2_equal_epoch(false, true);
}

#[test]
fn fx2_equal_epoch_unseen_forget_waits_for_a_decision_y_main() {
    fx2_equal_epoch(true, true);
}

#[test]
fn fx2_equal_epoch_with_nothing_new_finishes_on_its_own() {
    fx2_equal_epoch(false, false);
    fx2_equal_epoch(true, false);
}

// ---- F-3: nothing to protect ----

/// The surviving copy rotated and holds no variables (only a watched name); the other copy had
/// isolated a delete with the override (folder outcome unknown) and holds an in-flight entry. The
/// isolated forget isn't reopened: it completes without the person, the project is usable, and the
/// in-flight and watched names stay tracked until cleaned up.
#[test]
fn fx3_an_isolated_forget_with_nothing_to_protect_completes_on_its_own() {
    let world = World::new("fx-fx3");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let base = read_index(&world);
    let epoch = base.projects[&ident.project].epoch;
    let root = base.projects[&ident.project].root.clone();
    let path = runtime_path(&world, "a.py");
    let mut winner = base.clone();
    {
        let project = winner.projects.get_mut(&ident.project).unwrap();
        project.epoch = epoch + 2;
        project.generation = "gen-w".into();
        project.entries.clear();
    }
    winner
        .late_watch
        .insert("watched-name".into(), index::wall_now_ms());
    let mut loser = base.clone();
    let in_flight = super::entry_name(&root, "local", "local", &path, "gen-l");
    {
        let project = loser.projects.get_mut(&ident.project).unwrap();
        project.epoch = epoch + 1;
        project.generation = "gen-l".into();
        let mut pending = Entry::new(EntryState::Pending, 1, &path);
        pending.wid = Some("w-l".into());
        pending.writer = Some(dead_owner());
        project.entries = [(in_flight.clone(), pending)].into_iter().collect();
        project.forget.insert(
            "del".into(),
            index::ForgetOp {
                extra: Default::default(),
                decision: false,
                explicit: false,
                phase: index::Phase::Isolated,
                kind: "delete".into(),
                at: 1,
                requested_epoch: epoch,
                isolated_by: Some("override".into()),
                retry: false,
                folder: Some(index::FolderState {
                    extra: Default::default(),
                    outcome: index::FolderOutcome::Pending,
                    path: root.clone(),
                    baseline: None,
                    ack: Default::default(),
                }),
            },
        );
    }
    loser.seq = winner.seq;
    let mut winner_signed = winner.clone();
    winner_signed.sum = index::compute_sum(&winner_signed);
    std::fs::write(
        world.dir.join("run-env-index.json"),
        serde_json::to_vec(&winner_signed).unwrap(),
    )
    .unwrap();
    write_backup(&world, &loser);
    let second = world.process();
    second.index.transact(|_| Ok(())).unwrap(); // the merge is written
    let merged = read_index(&world);
    let op = &merged.projects[&ident.project].forget["del"];
    assert_eq!(op.phase, index::Phase::Isolated, "not reopened");
    assert!(!op.decision);
    assert!(!decision_of(&second, "del"));
    // Completes without the person (no override, no folder outcome needed).
    second.forget_confirm(&fa("del", "delete")).unwrap();
    assert_eq!(
        eval(&second, &local("a.py")).unwrap(),
        ("none".into(), None),
        "usable again"
    );
    // The in-flight name (tombstoned by the merge) and the watched name stay tracked.
    assert!(tracked(&second, &in_flight) && watched(&second, &in_flight).is_some());
    assert!(watched(&second, "watched-name").is_some());
    world
        .store
        .put_raw(&in_flight, encode_stored(1, "w-l", B).as_str());
    sweep_now(&second);
    assert!(
        tracked(&second, &in_flight),
        "still tracked inside the window"
    );
    advance(&world, PAST_WINDOW);
    sweep_now(&second);
    assert!(world.store.raw(&in_flight).is_none());
    assert!(!tracked(&second, &in_flight) && !tracked(&second, "watched-name"));
}

/// F-3's limit: a surviving copy holding an in-flight entry has something to protect, so the
/// unseen forget does wait for the person.
#[test]
fn fx3_an_in_flight_entry_in_the_surviving_copy_is_protected() {
    let mut x = index::Index::default();
    let mut y = index::Index::default();
    let mut winner = Project {
        epoch: 2,
        generation: "gw".into(),
        root: "/r".into(),
        slot: "local".into(),
        ..Default::default()
    };
    let name = super::entry_name("/r", "local", "local", "a.py", "gw");
    let mut pending = Entry::new(EntryState::Pending, 1, "a.py");
    pending.wid = Some("w".into());
    winner.entries.insert(name, pending);
    let mut loser = Project {
        epoch: 1,
        generation: "gl".into(),
        root: "/r".into(),
        slot: "local".into(),
        ..Default::default()
    };
    loser.forget.insert(
        "del".into(),
        index::ForgetOp {
            extra: Default::default(),
            decision: false,
            explicit: false,
            phase: index::Phase::Isolated,
            kind: "remove".into(),
            at: 1,
            requested_epoch: 0,
            ..Default::default()
        },
    );
    x.projects.insert("p".into(), winner);
    y.projects.insert("p".into(), loser);
    let merged = index::merge(&x, &y);
    let op = &merged.projects["p"].forget["del"];
    assert!(op.decision && op.phase == index::Phase::Requested);
}

// ---- F-4: New Project's automatic cleanup never decides ----

/// A forget waits for the person. Creating a project at the same path makes an automatic request:
/// it joins but doesn't decide; isolating on its behalf is refused; nothing is deleted; the project
/// stays blocked. The person's own request ("Remove all") decides.
#[test]
fn fx4_an_automatic_request_never_decides_a_waiting_forget() {
    let world = World::new("fx-fx4");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let kept = name_of(&runtime, &local("a.py"));
    runtime
        .index
        .transact(|index| {
            let project = index.projects.get_mut(&ident.project).unwrap();
            project.forget.insert(
                "carried".into(),
                index::ForgetOp {
                    extra: Default::default(),
                    decision: true,
                    explicit: false,
                    phase: index::Phase::Requested,
                    kind: "remove".into(),
                    at: 1,
                    requested_epoch: project.epoch,
                    ..Default::default()
                },
            );
            Ok(())
        })
        .unwrap();
    // New Project's cleanup request (not explicit).
    let auto = fa("new-project", "remove");
    assert!(!auto.explicit);
    assert_eq!(
        runtime.forget_request(&auto).unwrap().variables.state,
        "joined"
    );
    let mut on_behalf = fa("carried", "remove");
    on_behalf.on_behalf_of = Some("new-project".into());
    assert_eq!(
        runtime.forget_isolate(&on_behalf).unwrap_err().code,
        "decision-needed"
    );
    assert!(decision_of(&runtime, "carried"));
    sweep_now(&runtime);
    assert!(world.store.raw(&kept).is_some(), "nothing deleted");
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap_err().code,
        "forget-pending"
    );
    drop(runtime);
    let runtime = world.process();
    assert!(decision_of(&runtime, "carried"), "after a restart too");
    // The person's own request decides.
    let mut mine = fa("remove-all", "remove");
    mine.explicit = true;
    runtime.forget_request(&mine).unwrap();
    assert!(!decision_of(&runtime, "carried"));
    runtime.forget_isolate(&on_behalf).unwrap();
    runtime.forget_confirm(&fa("carried", "remove")).unwrap();
    sweep_now(&runtime);
    assert!(world.store.raw(&kept).is_none());
}

// ---- G-1: same epoch, different generations ----

/// Rebinds the remote project to a new destination, copying its variables: the generation changes,
/// the epoch doesn't. Returns the new credential name.
fn g1_rebind_copy(world: &World, runtime: &Arc<Runtime>) -> String {
    world
        .probes
        .destinations
        .lock()
        .unwrap()
        .insert("h1".into(), destination("bob", "db2.example", 2222));
    let detail = eval(runtime, &remote("a.py")).unwrap_err().detail.unwrap();
    let ident = runtime.ident(&remote("a.py")).unwrap();
    runtime
        .rebind(
            &ident,
            "copy",
            detail["oldDigest"].as_str(),
            detail["newDigest"].as_str().unwrap(),
        )
        .unwrap();
    name_of(runtime, &remote("a.py"))
}

/// The ordinary sequence: a rebind (new generation, same epoch), then the record files are
/// replaced with the older copy while Still runs. Before the fix the rollback merge saw the same
/// epoch with different generations and tombstoned both: the rebound variables were deleted. Now
/// the newer copy is authoritative: they stay usable, through sweeps and a restart.
#[test]
fn g1_a_rollback_after_a_rebind_keeps_the_rebound_variables() {
    let world = World::new("fx-g1-rollback");
    let runtime = world.process();
    save(&runtime, &remote("a.py"), A);
    let ident = runtime.ident(&remote("a.py")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    let older_main = std::fs::read(world.dir.join("run-env-index.json")).unwrap();
    let older_bak = std::fs::read(world.dir.join("run-env-index.bak.json")).unwrap();
    let older = read_index(&world);
    let rebound = g1_rebind_copy(&world, &runtime);
    assert_eq!(
        eval(&runtime, &remote("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    let newer = read_index(&world);
    assert_eq!(
        newer.projects[&ident.project].epoch, older.projects[&ident.project].epoch,
        "a rebind keeps the epoch"
    );
    assert_ne!(
        newer.projects[&ident.project].generation,
        older.projects[&ident.project].generation
    );
    sweep_now(&runtime);
    // The older copy replaces both files while this process runs.
    std::fs::write(world.dir.join("run-env-index.json"), &older_main).unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), &older_bak).unwrap();
    assert_eq!(
        eval(&runtime, &remote("a.py")).unwrap().1.as_deref(),
        Some(A),
        "the rebound variables are still the current ones"
    );
    sweep_now(&runtime);
    assert!(
        world.store.raw(&rebound).is_some(),
        "never tombstoned or swept"
    );
    let merged = read_index(&world);
    assert_eq!(
        merged.projects[&ident.project].generation, newer.projects[&ident.project].generation,
        "the newer generation is kept"
    );
    assert!(!merged.projects[&ident.project]
        .tombstones
        .contains(&rebound));
    drop(runtime);
    let runtime = world.process();
    assert_eq!(
        eval(&runtime, &remote("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    sweep_now(&runtime);
    assert!(world.store.raw(&rebound).is_some());
}

/// A rollback can't be used to drop a forget: if the "older" copy holds a forget the newer one
/// never saw (e.g. a copy from another machine with a slower clock), it is carried over and, since
/// the newer copy holds variables the older one didn't know, waits for the person.
#[test]
fn g1_a_rollback_copy_holding_an_unseen_forget_still_blocks() {
    let world = World::new("fx-g1-rollback-forget");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    let mut older = read_index(&world);
    save(&runtime, &local("b.py"), B);
    let kept = name_of(&runtime, &local("b.py"));
    runtime.maintenance_idle(Duration::from_secs(5));
    let older_epoch = older.projects[&ident.project].epoch;
    older
        .projects
        .get_mut(&ident.project)
        .unwrap()
        .forget
        .insert(
            "t".into(),
            index::ForgetOp {
                extra: Default::default(),
                decision: false,
                explicit: false,
                phase: index::Phase::Requested,
                kind: "remove".into(),
                at: 1,
                requested_epoch: older_epoch,
                ..Default::default()
            },
        );
    older.sum = index::compute_sum(&older);
    let bytes = serde_json::to_vec(&older).unwrap();
    std::fs::write(world.dir.join("run-env-index.json"), &bytes).unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), &bytes).unwrap();
    blocked_and_preserved(&world, &runtime, "t", &kept);
    drop(runtime);
    let runtime = world.process();
    blocked_and_preserved(&world, &runtime, "t", &kept);
    decide_to_forget(&runtime, "t");
    assert!(world.store.raw(&kept).is_none());
}

/// Genuine divergence: copy X rebound the project (new generation, same epoch); copy Y never saw
/// that and saved a new value under the old generation. Same sequence, different contents: merged.
/// Neither set is usable and neither is deleted: both are held (listed with the retained
/// credentials), through sweeps and restarts, until the person deletes them.
#[test]
fn g1_diverged_rebind_and_save_hold_both_sets_until_the_person_deletes_them() {
    let world = World::new("fx-g1-diverged");
    let runtime = world.process();
    save(&runtime, &remote("a.py"), A);
    let ident = runtime.ident(&remote("a.py")).unwrap();
    let name_b = name_of(&runtime, &remote("b.py"));
    let path_b = runtime.ident(&remote("b.py")).unwrap().path;
    runtime.maintenance_idle(Duration::from_secs(5));
    let base = read_index(&world);
    let rebound = g1_rebind_copy(&world, &runtime);
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let x = read_index(&world);
    let mut y = base.clone();
    y.seq = x.seq;
    let mut entry = Entry::new(EntryState::Committed, 1, &path_b);
    entry.wid = Some("w-y".into());
    y.projects
        .get_mut(&ident.project)
        .unwrap()
        .entries
        .insert(name_b.clone(), entry);
    world
        .store
        .put_raw(&name_b, encode_stored(1, "w-y", B).as_str());
    write_backup(&world, &y);
    let check = |runtime: &Arc<Runtime>| {
        for file in ["a.py", "b.py"] {
            let got = eval(runtime, &remote(file)).ok().and_then(|(_, text)| text);
            assert!(got.is_none(), "{file}: neither set is usable");
        }
        assert!(!index::live_refs_contains(runtime, &rebound));
        assert!(!index::live_refs_contains(runtime, &name_b));
        sweep_now(runtime);
        assert!(
            world.store.raw(&rebound).is_some(),
            "X's rebound value kept"
        );
        assert!(world.store.raw(&name_b).is_some(), "Y's newer save kept");
        let state = runtime.index.state().unwrap();
        assert!(
            state.retained >= 2,
            "listed for the person: {}",
            state.retained
        );
    };
    let second = world.process();
    second.index.transact(|_| Ok(())).unwrap();
    let merged = read_index(&world);
    let project = &merged.projects[&ident.project];
    assert!(project.held.contains(&rebound) && project.held.contains(&name_b));
    assert!(project.entries.is_empty());
    check(&second);
    drop(second);
    let third = world.process();
    check(&third);
    // The explicit decision ("Delete them"): both deleted.
    assert!(third.index.discard_retained().unwrap() >= 2);
    sweep_now(&third);
    assert!(world.store.raw(&rebound).is_none());
    assert!(world.store.raw(&name_b).is_none());
    assert_eq!(third.index.state().unwrap().retained, 0);
}

/// Forgetting a project also deletes the variables it holds from a generation conflict (local
/// project; the conflicting generation is built directly).
#[test]
fn g1_forgetting_the_project_deletes_its_held_variables() {
    let world = World::new("fx-g1-forget");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let path = ident.path.clone();
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let base = read_index(&world);
    let mut x = base.clone();
    let root = x.projects[&ident.project].root.clone();
    let other = super::entry_name(&root, "local", "local", &path, "gen-x");
    {
        let project = x.projects.get_mut(&ident.project).unwrap();
        project.generation = "gen-x".into();
        let mut entry = Entry::new(EntryState::Committed, 1, &path);
        entry.wid = Some("w-x".into());
        project.entries = [(other.clone(), entry)].into_iter().collect();
    }
    world
        .store
        .put_raw(&other, encode_stored(1, "w-x", B).as_str());
    let mut x_signed = x.clone();
    x_signed.sum = index::compute_sum(&x_signed);
    std::fs::write(
        world.dir.join("run-env-index.bak.json"),
        serde_json::to_vec(&x_signed).unwrap(),
    )
    .unwrap();
    let runtime = world.process();
    runtime.index.transact(|_| Ok(())).unwrap();
    assert!(read_index(&world).projects[&ident.project]
        .held
        .contains(&other));
    assert!(!world.store.raw(&other).is_none());
    explicit_forget_and_sweep(&runtime);
    assert!(
        world.store.raw(&other).is_none(),
        "the forget deleted the held variables"
    );
    assert!(!world.store.contains_text("first-marker"));
}

/// Control: ordinary diverged copies in the same generation (no forget, no rebind) merge with both
/// copies' variables usable.
#[test]
fn g1_control_same_generation_divergence_keeps_both_usable() {
    let world = World::new("fx-g1-control");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name_b = name_of(&runtime, &local("b.py"));
    let path_b = runtime.ident(&local("b.py")).unwrap().path;
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let x = read_index(&world);
    let mut y = x.clone();
    let mut entry = Entry::new(EntryState::Committed, 1, &path_b);
    entry.wid = Some("w-y".into());
    y.projects
        .get_mut(&ident.project)
        .unwrap()
        .entries
        .insert(name_b.clone(), entry);
    world
        .store
        .put_raw(&name_b, encode_stored(1, "w-y", B).as_str());
    write_backup(&world, &y);
    let runtime = world.process();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    assert_eq!(
        eval(&runtime, &local("b.py")).unwrap().1.as_deref(),
        Some(B)
    );
    assert!(read_index(&world).projects[&ident.project].held.is_empty());
}

/// A held name that is also watched for a late write (an in-flight entry held from the conflict) is
/// never swept by the watch logic, before or after the window.
#[test]
fn g1_a_held_name_with_a_watch_is_never_swept() {
    let world = World::new("fx-g1-held-watch");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let now = runtime.clock.wall_ms();
    runtime
        .index
        .transact(|index| {
            index
                .projects
                .get_mut(&ident.project)
                .unwrap()
                .held
                .insert("held-name".into());
            index::watch_late(index, "held-name", now);
            Ok(())
        })
        .unwrap();
    world
        .store
        .put_raw("held-name", encode_stored(1, "w-held", B).as_str());
    sweep_now(&runtime);
    assert!(world.store.raw("held-name").is_some());
    advance(&world, PAST_WINDOW);
    sweep_now(&runtime);
    assert!(
        world.store.raw("held-name").is_some(),
        "held until the person deletes it"
    );
    assert_eq!(runtime.index.state().unwrap().retained, 1);
}

/// Held variables survive record choice (a successor built from another record) and contribution.
#[test]
fn g1_held_variables_survive_record_choice_and_contribution() {
    let mut chosen = Index::default();
    chosen.projects.insert(
        "p".into(),
        Project {
            epoch: 1,
            generation: "g".into(),
            ..Default::default()
        },
    );
    let mut other = Index::default();
    let mut project = Project {
        epoch: 1,
        generation: "h".into(),
        ..Default::default()
    };
    project.held.insert("held-name".into());
    other.projects.insert("q".into(), project.clone());
    other.projects.insert("p".into(), project);
    let successor = index::build_successor(Some(&chosen), &[other.clone()], &[]);
    assert!(successor.projects["p"].held.contains("held-name"));
    assert!(
        successor.projects["q"].held.contains("held-name"),
        "a project only it had"
    );
    let mut contributed = chosen.clone();
    index::contribute_safety(&mut contributed, &other);
    assert!(contributed.projects["p"].held.contains("held-name"));
}

// ---- K-1 / K-2 / K-3: held variables against tombstones, rollbacks and forgets ----

struct K1 {
    ident: Ident,
    old_name: String,
    rebound: String,
    x_signed: Vec<u8>,
}

/// Copy X rebinds the remote project (the old name of a.py is tombstoned); copy Y never sees that
/// and saves a NEW value for the same file a.py (same generation and path: the same name, another
/// write identity). Same sequence, different contents.
fn k1_setup(world: &World) -> K1 {
    let runtime = world.process();
    save(&runtime, &remote("a.py"), A);
    let ident = runtime.ident(&remote("a.py")).unwrap();
    let old_name = name_of(&runtime, &remote("a.py"));
    runtime.maintenance_idle(Duration::from_secs(5));
    let base = read_index(world);
    let rebound = g1_rebind_copy(world, &runtime);
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let mut x = read_index(world);
    // The rebind tombstoned the old name; it stays recorded until X's sweep (which hadn't run).
    x.projects
        .get_mut(&ident.project)
        .unwrap()
        .tombstones
        .insert(old_name.clone());
    x.sum = index::compute_sum(&x);
    let x_signed = serde_json::to_vec(&x).unwrap();
    let mut y = base.clone();
    y.seq = x.seq;
    let mut entry = Entry::new(EntryState::Committed, 2, &ident.path);
    entry.wid = Some("w-y-newer".into());
    y.projects
        .get_mut(&ident.project)
        .unwrap()
        .entries
        .insert(old_name.clone(), entry);
    world
        .store
        .put_raw(&old_name, encode_stored(2, "w-y-newer", B).as_str());
    std::fs::write(world.dir.join("run-env-index.json"), &x_signed).unwrap();
    write_backup(world, &y);
    K1 {
        ident,
        old_name,
        rebound,
        x_signed,
    }
}

/// Both sets held: neither usable, nothing live names them, both values still stored after a
/// sweep, listed for the person.
fn k1_both_held(world: &World, runtime: &Arc<Runtime>, k: &K1) {
    runtime.index.transact(|_| Ok(())).unwrap();
    let index = read_index(world);
    let project = &index.projects[&k.ident.project];
    assert!(project.held.contains(&k.old_name), "Y's newer save is held");
    assert!(
        project.held.contains(&k.rebound),
        "X's rebound value is held"
    );
    assert!(!project.tombstones.contains(&k.old_name), "not tombstoned");
    assert!(!index::live_refs_contains(runtime, &k.old_name));
    assert!(!index::live_refs_contains(runtime, &k.rebound));
    assert!(eval(runtime, &remote("a.py"))
        .ok()
        .and_then(|(_, t)| t)
        .is_none());
    sweep_now(runtime);
    assert!(
        world.store.contains_text("second-marker"),
        "Y's newer value kept"
    );
    assert!(
        world.store.raw(&k.rebound).is_some(),
        "X's rebound value kept"
    );
    assert!(runtime.index.state().unwrap().retained >= 2);
}

/// K-1: before the fix X's rebind tombstone excluded Y's newer save from the held set and the
/// sweep deleted it silently.
#[test]
fn k1_a_newer_save_of_the_same_file_survives_a_diverged_rebind() {
    let world = World::new("fx-k1");
    let k = k1_setup(&world);
    let second = world.process();
    k1_both_held(&world, &second, &k);
    advance(&world, PAST_WINDOW);
    sweep_now(&second);
    assert!(world.store.contains_text("second-marker"));
    drop(second);
    let third = world.process();
    k1_both_held(&world, &third, &k);
    // Only the explicit decision deletes them.
    assert!(third.index.discard_retained().unwrap() >= 2);
    sweep_now(&third);
    assert!(!world.store.contains_text("second-marker"));
    assert!(world.store.raw(&k.rebound).is_none());
}

/// K-2: after the merge, the files are rolled back to the rebinding copy X (lower sequence, the
/// old name tombstoned). The rollback merge keeps the newer copy and must not apply X's stale
/// tombstone to the held name.
#[test]
fn k2_a_rollback_to_the_rebinding_copy_never_deletes_held_values() {
    let world = World::new("fx-k2");
    let k = k1_setup(&world);
    let runtime = world.process();
    k1_both_held(&world, &runtime, &k);
    // Rolled back to X's files while the process runs.
    std::fs::write(world.dir.join("run-env-index.json"), &k.x_signed).unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), &k.x_signed).unwrap();
    k1_both_held(&world, &runtime, &k);
    advance(&world, PAST_WINDOW);
    sweep_now(&runtime);
    assert!(world.store.contains_text("second-marker"), "never swept");
    drop(runtime);
    let runtime = world.process();
    k1_both_held(&world, &runtime, &k);
}

/// K-3: a delete was pending in copy Y when copy X's project moved to another generation. The merge
/// raises the epoch, so isolating the delete counts as superseded. Confirming it must delete the
/// held variables too (before the fix they stayed in the credential store).
#[test]
fn k3_confirming_a_superseded_delete_deletes_the_held_variables() {
    let world = World::new("fx-k3");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let old_name = name_of(&runtime, &local("a.py"));
    let path = ident.path.clone();
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let base = read_index(&world);
    let epoch = base.projects[&ident.project].epoch;
    let root = base.projects[&ident.project].root.clone();
    let mut x = base.clone();
    let other = super::entry_name(&root, "local", "local", &path, "gen-x");
    {
        let project = x.projects.get_mut(&ident.project).unwrap();
        project.generation = "gen-x".into();
        let mut entry = Entry::new(EntryState::Committed, 1, &path);
        entry.wid = Some("w-x".into());
        project.entries = [(other.clone(), entry)].into_iter().collect();
    }
    world
        .store
        .put_raw(&other, encode_stored(1, "w-x", B).as_str());
    let mut y = base.clone();
    y.projects.get_mut(&ident.project).unwrap().forget.insert(
        "del".into(),
        index::ForgetOp {
            extra: Default::default(),
            decision: false,
            explicit: true, // the person's own delete
            phase: index::Phase::Requested,
            kind: "delete".into(),
            at: index::unix_now(),
            requested_epoch: epoch,
            folder: Some(index::FolderState {
                extra: Default::default(),
                outcome: index::FolderOutcome::Trashed,
                path: root.clone(),
                baseline: None,
                ack: Default::default(),
            }),
            ..Default::default()
        },
    );
    let mut x_signed = x.clone();
    x_signed.sum = index::compute_sum(&x_signed);
    std::fs::write(
        world.dir.join("run-env-index.json"),
        serde_json::to_vec(&x_signed).unwrap(),
    )
    .unwrap();
    write_backup(&world, &y);
    let second = world.process();
    second.index.transact(|_| Ok(())).unwrap();
    let merged = read_index(&world);
    let project = &merged.projects[&ident.project];
    assert!(project.held.contains(&old_name) && project.held.contains(&other));
    assert!(
        project.forget["del"].requested_epoch < project.epoch,
        "isolation is superseded"
    );
    sweep_now(&second);
    assert!(world.store.raw(&old_name).is_some() && world.store.raw(&other).is_some());
    drop(second);
    // Restart; the person's delete is finished.
    let third = world.process();
    let status = third.forget_isolate(&fa("del", "delete")).unwrap();
    assert!(status
        .variables
        .isolated_by
        .as_deref()
        .is_some_and(|by| by.starts_with("superseded")));
    third.forget_confirm(&fa("del", "delete")).unwrap();
    sweep_now(&third);
    assert!(world.store.raw(&old_name).is_none(), "held value deleted");
    assert!(world.store.raw(&other).is_none(), "held value deleted");
    assert_eq!(third.index.state().unwrap().retained, 0);
    assert_eq!(eval(&third, &local("a.py")).unwrap(), ("none".into(), None));
}

/// K-3, the covered path: an operation already isolated (a joiner promoted as covered by an earlier
/// isolation) never passes through `forget_isolate`; confirming it deletes the held variables.
#[test]
fn k3_confirming_a_covered_forget_deletes_the_held_variables() {
    let world = World::new("fx-k3-covered");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime
        .index
        .transact(|index| {
            let project = index.projects.get_mut(&ident.project).unwrap();
            project.held.insert("held-name".into());
            project.forget.insert(
                "j".into(),
                index::ForgetOp {
                    extra: Default::default(),
                    decision: false,
                    explicit: true,
                    phase: index::Phase::Isolated,
                    kind: "remove".into(),
                    at: 1,
                    requested_epoch: 0,
                    isolated_by: Some("covered:t:1".into()),
                    ..Default::default()
                },
            );
            Ok(())
        })
        .unwrap();
    world
        .store
        .put_raw("held-name", encode_stored(1, "w-held", B).as_str());
    sweep_now(&runtime);
    assert!(world.store.raw("held-name").is_some());
    runtime.forget_confirm(&fa("j", "remove")).unwrap();
    sweep_now(&runtime);
    assert!(world.store.raw("held-name").is_none());
}

// ---- N-1: automatic forgets never delete held variables ----

/// A local project whose two copies diverged into different generations (as after a rebind): both
/// values are held. Returns (base a.py name, the other copy's name).
fn n1_held_setup(world: &World) -> (Ident, String, String) {
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let old_name = name_of(&runtime, &local("a.py"));
    let path = ident.path.clone();
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let base = read_index(world);
    let mut x = base.clone();
    let root = x.projects[&ident.project].root.clone();
    let other = super::entry_name(&root, "local", "local", &path, "gen-x");
    {
        let project = x.projects.get_mut(&ident.project).unwrap();
        project.generation = "gen-x".into();
        let mut entry = Entry::new(EntryState::Committed, 1, &path);
        entry.wid = Some("w-x".into());
        project.entries = [(other.clone(), entry)].into_iter().collect();
    }
    world
        .store
        .put_raw(&other, encode_stored(1, "w-x", B).as_str());
    write_backup(world, &x);
    let runtime = world.process();
    runtime.index.transact(|_| Ok(())).unwrap();
    let project = &read_index(world).projects[&ident.project];
    assert!(project.held.contains(&old_name) && project.held.contains(&other));
    (ident, old_name, other)
}

fn n1_still_held(world: &World, runtime: &Arc<Runtime>, ident: &Ident, names: &[&String]) {
    sweep_now(runtime);
    let project = &read_index(world).projects[&ident.project];
    for name in names {
        assert!(project.held.contains(*name), "still held");
        assert!(!project.tombstones.contains(*name), "not tombstoned");
        assert!(world.store.raw(name).is_some(), "still stored");
    }
    assert!(
        runtime.index.state().unwrap().retained >= names.len(),
        "still listed"
    );
}

/// New Project's automatic cleanup at the same path (a non-explicit "remove" forget, requested,
/// isolated and confirmed exactly as the page does it) leaves the held values stored and listed,
/// also after a restart. The person's own "Remove all" then deletes them.
#[test]
fn n1_new_project_cleanup_never_deletes_held_variables() {
    let world = World::new("fx-n1");
    let (ident, old_name, other) = n1_held_setup(&world);
    let runtime = world.process();
    let auto = fa("new-project", "remove");
    assert!(!auto.explicit);
    runtime.forget_request(&auto).unwrap();
    runtime.forget_isolate(&auto).unwrap();
    runtime.forget_confirm(&auto).unwrap();
    assert!(!read_index(&world).projects[&ident.project]
        .forget
        .contains_key("new-project"));
    n1_still_held(&world, &runtime, &ident, &[&old_name, &other]);
    advance(&world, PAST_WINDOW);
    n1_still_held(&world, &runtime, &ident, &[&old_name, &other]);
    drop(runtime);
    let runtime = world.process();
    n1_still_held(&world, &runtime, &ident, &[&old_name, &other]);
    // A reconciliation re-request (also not explicit) doesn't delete them either.
    let again = fa("reconcile-again", "remove");
    runtime.forget_request(&again).unwrap();
    runtime.forget_isolate(&again).unwrap();
    runtime.forget_confirm(&again).unwrap();
    n1_still_held(&world, &runtime, &ident, &[&old_name, &other]);
    // The person's own forget deletes them.
    explicit_forget_and_sweep(&runtime);
    assert!(world.store.raw(&old_name).is_none() && world.store.raw(&other).is_none());
    assert_eq!(runtime.index.state().unwrap().retained, 0);
}

/// An automatic request that joins the person's explicit forget doesn't make it automatic, and an
/// explicit request joining an automatic one makes it explicit (the flag survives a restart).
#[test]
fn n1_explicitness_is_carried_by_joins_and_persisted() {
    let world = World::new("fx-n1-join");
    let (ident, old_name, other) = n1_held_setup(&world);
    let runtime = world.process();
    runtime.forget_request(&fa("auto", "remove")).unwrap();
    let mut mine = fa("mine", "remove");
    mine.explicit = true;
    assert_eq!(
        runtime.forget_request(&mine).unwrap().variables.state,
        "joined"
    );
    drop(runtime);
    let runtime = world.process();
    assert!(
        read_index(&world).projects[&ident.project].forget["auto"].explicit,
        "persisted"
    );
    let mut on_behalf = fa("auto", "remove");
    on_behalf.on_behalf_of = Some("mine".into());
    runtime.forget_isolate(&on_behalf).unwrap();
    runtime.forget_confirm(&fa("auto", "remove")).unwrap();
    sweep_now(&runtime);
    assert!(world.store.raw(&old_name).is_none() && world.store.raw(&other).is_none());
}

/// "Delete them" (the person's explicit decision in the banner) still deletes held variables.
#[test]
fn n1_delete_them_still_deletes_held_variables() {
    let world = World::new("fx-n1-discard");
    let (_ident, old_name, other) = n1_held_setup(&world);
    let runtime = world.process();
    assert!(runtime.index.discard_retained().unwrap() >= 2);
    sweep_now(&runtime);
    assert!(world.store.raw(&old_name).is_none() && world.store.raw(&other).is_none());
}

// ---- N-2: a sweep in progress never deletes a name that became held ----

/// A store that runs a one-shot hook when the sweep checks, just before each deletion, whether the
/// store is locked (between its reservation and its deletion).
/// Runs until it reports it has acted (the sweep also checks the lock before reserving).
type Step = Box<dyn FnMut() -> bool + Send>;

struct BeforeDelete {
    inner: Shared,
    hook: M<Option<Step>>,
}

impl Store for BeforeDelete {
    fn get(&self, name: &str) -> std::result::Result<Option<SecretBytes>, StoreError> {
        self.inner.get(name)
    }
    fn set(&self, name: &str, value: &str) -> std::result::Result<(), StoreError> {
        self.inner.set(name, value)
    }
    fn delete(&self, name: &str) -> std::result::Result<(), StoreError> {
        self.inner.delete(name)
    }
    fn unreadable_token(&self, name: &str) -> Option<String> {
        self.inner.unreadable_token(name)
    }
    fn delete_all(&self, name: &str) -> std::result::Result<(), StoreError> {
        self.inner.delete_all(name)
    }
    fn rule_w_violation(&self, name: &str, why: &'static str) {
        self.inner.rule_w_violation(name, why)
    }
    fn locked_without_prompt(&self) -> bool {
        let mut slot = self.hook.lock().unwrap();
        if slot.as_mut().is_some_and(|step| step()) {
            *slot = None;
        }
        drop(slot);
        self.inner.locked_without_prompt()
    }
}

fn runtime_before_delete(world: &World, hook: Step) -> Arc<Runtime> {
    let folder = world.folder.clone();
    Runtime::with_checker(
        Box::new(BeforeDelete {
            inner: Shared(world.store.clone()),
            hook: M::new(Some(hook)),
        }),
        world.dir.clone(),
        Box::new(SharedProbes(world.probes.clone())),
        Box::new(SharedClock(world.clock.clone())),
        maintenance::FolderChecker::new(
            Arc::new(move |_: &str, _: Option<&index::Baseline>| *folder.lock().unwrap()),
            Duration::from_secs(3),
        ),
    )
}

/// Copy X (on disk) moved the project to a new generation and tombstoned the old name N; a sweep
/// reserves N. Before it deletes N, a diverged copy Y appears in which N holds a newer save in the
/// old generation (same epoch): the merge holds N. The sweep must not delete it.
#[test]
fn n2_a_sweep_in_progress_never_deletes_a_name_a_merge_just_held() {
    let world = World::new("fx-n2");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let old_name = name_of(&runtime, &local("a.py"));
    let path = ident.path.clone();
    runtime.maintenance_idle(Duration::from_secs(5));
    drop(runtime);
    let base = read_index(&world);
    // X: the old generation's entry tombstoned, a new generation (no entries).
    let mut x = base.clone();
    {
        let project = x.projects.get_mut(&ident.project).unwrap();
        project.entries.clear();
        project.tombstones.insert(old_name.clone());
        project.generation = "gen-x".into();
    }
    x.sum = index::compute_sum(&x);
    let bytes = serde_json::to_vec(&x).unwrap();
    std::fs::write(world.dir.join("run-env-index.json"), &bytes).unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), &bytes).unwrap();
    world
        .store
        .put_raw(&old_name, encode_stored(2, "w-y-newer", B).as_str());
    // Between the reservation and the deletion: Y appears (same sequence as the files now hold,
    // the old generation, N live with a newer save).
    let dir = world.dir.clone();
    let project_key = ident.project.clone();
    let name = old_name.clone();
    let entry_path = path.clone();
    let hook: Step = Box::new(move || {
        let reserved: index::Index =
            serde_json::from_slice(&std::fs::read(dir.join("run-env-index.json")).unwrap())
                .unwrap();
        if !reserved.projects[&project_key].sweeping.contains_key(&name) {
            return false; // not reserved yet: wait for the deletion step
        }
        let mut y = base.clone();
        y.seq = reserved.seq;
        let mut entry = Entry::new(EntryState::Committed, 2, &entry_path);
        entry.wid = Some("w-y-newer".into());
        y.projects
            .get_mut(&project_key)
            .unwrap()
            .entries
            .insert(name.clone(), entry);
        y.sum = index::compute_sum(&y);
        std::fs::write(
            dir.join("run-env-index.bak.json"),
            serde_json::to_vec(&y).unwrap(),
        )
        .unwrap();
        true
    });
    let runtime = runtime_before_delete(&world, hook);
    sweep_now(&runtime);
    assert!(
        world.store.contains_text("second-marker"),
        "the held value wasn't deleted"
    );
    let merged = read_index(&world);
    let project = &merged.projects[&ident.project];
    assert!(project.held.contains(&old_name), "held after the merge");
    assert!(!project.tombstones.contains(&old_name));
    assert!(
        !project.sweeping.contains_key(&old_name),
        "the reservation was dropped"
    );
    // Later sweeps leave it too.
    sweep_now(&runtime);
    assert!(world.store.contains_text("second-marker"));
}

/// The deletion check itself: even if a reservation survived, a name held (or no longer marked for
/// deletion) at the final check is not deleted.
#[test]
fn n2_the_final_check_refuses_a_held_name_even_with_a_surviving_reservation() {
    let world = World::new("fx-n2-check");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime
        .index
        .transact(|index| {
            index
                .projects
                .get_mut(&ident.project)
                .unwrap()
                .tombstones
                .insert("n".into());
            Ok(())
        })
        .unwrap();
    world
        .store
        .put_raw("n", encode_stored(1, "w-n", B).as_str());
    let dir = world.dir.clone();
    let key = ident.project.clone();
    let hook: Step = Box::new(move || {
        // Simulates a merge that held the name but kept the reservation: tombstone removed, held.
        let files = index::IndexFiles::new(dir.clone());
        files
            .transact(|index| {
                let project = index.projects.get_mut(&key).unwrap();
                if !project.sweeping.contains_key("n") {
                    return Ok(false); // not reserved yet
                }
                project.tombstones.remove("n");
                project.held.insert("n".into());
                Ok(true)
            })
            .unwrap()
    });
    let runtime2 = runtime_before_delete(&world, hook);
    drop(runtime);
    sweep_now(&runtime2);
    assert!(world.store.raw("n").is_some(), "not deleted");
}

/// N-2 at the merge: a sweep reservation for a name the merge holds is dropped (it can't outlive
/// the name's deletion mark).
#[test]
fn n2_a_merge_drops_reservations_for_names_it_holds() {
    let mut x = Index::default();
    let mut y = Index::default();
    let mut px = Project {
        epoch: 1,
        generation: "gx".into(),
        ..Default::default()
    };
    px.tombstones.insert("n".into());
    px.sweeping.insert(
        "n".into(),
        Owner {
            extra: Default::default(),
            instance: "sweeper".into(),
            op: "s".into(),
        },
    );
    let mut py = Project {
        epoch: 1,
        generation: "gy".into(),
        ..Default::default()
    };
    let mut entry = Entry::new(EntryState::Committed, 2, "a.py");
    entry.wid = Some("w-y".into());
    py.entries.insert("n".into(), entry);
    x.projects.insert("p".into(), px);
    y.projects.insert("p".into(), py);
    let merged = index::merge(&x, &y);
    let project = &merged.projects["p"];
    assert!(project.held.contains("n"));
    assert!(!project.tombstones.contains("n"));
    assert!(!project.sweeping.contains_key("n"), "reservation dropped");
}

// ---- R-1: a re-requested forget keeps (only) the person's explicitness ----

/// Held variables exist; the person's "Remove all" is requested, then the record is replaced by
/// the copy from before the request (Rust no longer has the operation). After a restart, the page
/// re-requests the same operation. As the person's own (explicit) request it deletes the held
/// variables; as an automatic one (New Project's cleanup, or a re-request of one) it leaves them
/// stored and listed.
fn r1_interrupted(explicit_retry: bool) -> (World, String, String) {
    let world = World::new("fx-r1");
    let (ident, old_name, other) = n1_held_setup(&world);
    let before_request_main = std::fs::read(world.dir.join("run-env-index.json")).unwrap();
    let before_request_bak = std::fs::read(world.dir.join("run-env-index.bak.json")).unwrap();
    let runtime = world.process();
    let mut remove_all = fa("remove-all", "remove");
    remove_all.explicit = true;
    runtime.forget_request(&remove_all).unwrap();
    assert!(read_index(&world).projects[&ident.project].forget["remove-all"].explicit);
    drop(runtime);
    // Interrupted: the record is replaced by the copy from before the request.
    std::fs::write(world.dir.join("run-env-index.json"), &before_request_main).unwrap();
    std::fs::write(
        world.dir.join("run-env-index.bak.json"),
        &before_request_bak,
    )
    .unwrap();
    // Restart; reconciliation re-requests the same operation.
    let runtime = world.process();
    assert!(!read_index(&world).projects[&ident.project]
        .forget
        .contains_key("remove-all"));
    let mut again = fa("remove-all", "remove");
    again.retry = true;
    again.explicit = explicit_retry;
    runtime.forget_request(&again).unwrap();
    runtime.forget_isolate(&again).unwrap();
    runtime.forget_confirm(&again).unwrap();
    sweep_now(&runtime);
    drop(runtime);
    (world, old_name, other)
}

#[test]
fn r1_an_interrupted_explicit_remove_all_is_finished_by_reconciliation_and_deletes_held() {
    let (world, old_name, other) = r1_interrupted(true);
    let runtime = world.process();
    assert!(world.store.raw(&old_name).is_none() && world.store.raw(&other).is_none());
    assert_eq!(runtime.index.state().unwrap().retained, 0);
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None)
    );
}

#[test]
fn r1_control_an_automatic_re_request_never_deletes_held() {
    let (world, old_name, other) = r1_interrupted(false);
    let runtime = world.process();
    sweep_now(&runtime);
    assert!(world.store.raw(&old_name).is_some() && world.store.raw(&other).is_some());
    assert!(runtime.index.state().unwrap().retained >= 2, "still listed");
}

/// Control: New Project's automatic cleanup, interrupted and re-requested the same way, never
/// deletes held variables.
#[test]
fn r1_control_an_interrupted_new_project_cleanup_never_deletes_held() {
    let world = World::new("fx-r1-new-project");
    let (ident, old_name, other) = n1_held_setup(&world);
    let runtime = world.process();
    let cleanup = fa("new-project", "remove");
    runtime.forget_request(&cleanup).unwrap();
    runtime.forget_isolate(&cleanup).unwrap();
    drop(runtime);
    let runtime = world.process();
    let mut again = fa("new-project", "remove");
    again.retry = true; // the page's re-request keeps the original (automatic) status
    runtime.forget_request(&again).unwrap();
    runtime.forget_confirm(&again).unwrap();
    sweep_now(&runtime);
    assert!(!read_index(&world).projects[&ident.project]
        .forget
        .contains_key("new-project"));
    assert!(world.store.raw(&old_name).is_some() && world.store.raw(&other).is_some());
    assert!(runtime.index.state().unwrap().retained >= 2);
}
