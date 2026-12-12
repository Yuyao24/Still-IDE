//! Revision 9: Rule W (credential-name stripes), write identities, contested reads under the
//! stripe, liveness and leases, sweep reservations and takeover, rebind abort and recovery,
//! lineage successors, maintenance back-off, the folder checker and the N3/N6 checks.

use super::index::{Index, IndexFiles, RebindItem, RebindOp};
use super::instance::{self, Owner};
use super::maintenance::{Check, FolderChecker};
use super::tests::support::*;
use super::tests::{fa, vs, A, B};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn entry_of(runtime: &Runtime, file: &FileRef) -> Option<Entry> {
    let ident = runtime.ident(file).unwrap();
    runtime
        .index
        .locked(|index| {
            index.projects.get(&ident.project).and_then(|project| {
                project
                    .entries
                    .get(&ident.name(&project.generation))
                    .cloned()
            })
        })
        .unwrap()
}

fn snapshot_of(runtime: &Runtime, ident: &Ident) -> (String, Snapshot) {
    runtime
        .index
        .locked(|index| {
            let project = &index.projects[&ident.project];
            (
                index.lineage.clone(),
                Snapshot {
                    epoch: project.epoch,
                    generation: project.generation.clone(),
                },
            )
        })
        .unwrap()
}

fn set_contested(runtime: &Runtime, ident: &Ident, name: &str, contested: bool) {
    runtime
        .index
        .transact(|index| {
            index
                .projects
                .get_mut(&ident.project)
                .unwrap()
                .entries
                .get_mut(name)
                .unwrap()
                .contested = contested;
            Ok(())
        })
        .unwrap();
}

/// Two different names that fall in the same stripe.
fn same_stripe_pair() -> (String, String) {
    let first = "runenv:pair:0".to_string();
    let stripe = locks::stripe_of(&first);
    let second = (1..100_000)
        .map(|n| format!("runenv:pair:{n}"))
        .find(|name| locks::stripe_of(name) == stripe)
        .unwrap();
    (first, second)
}

fn other_stripe(name: &str) -> String {
    let stripe = locks::stripe_of(name);
    (0..100_000)
        .map(|n| format!("runenv:other:{n}"))
        .find(|candidate| locks::stripe_of(candidate) != stripe)
        .unwrap()
}

// ---- Rule W ----

#[test]
fn w1_a_mutation_without_its_stripe_is_refused_in_every_build() {
    let world = World::new("w1");
    world.store.expect_violations.store(true, Ordering::SeqCst);
    let store = store::RuleW(Box::new(Shared(world.store.clone())));
    assert_eq!(
        store.set("runenv:w1", "x"),
        Err(StoreError::Unavailable(REASON_REFUSED))
    );
    assert_eq!(
        store.delete("runenv:w1"),
        Err(StoreError::Unavailable(REASON_REFUSED))
    );
    assert_eq!(
        store.delete_all("runenv:w1"),
        Err(StoreError::Unavailable(REASON_REFUSED))
    );
    assert_eq!(
        world.store.writes.load(Ordering::SeqCst),
        0,
        "nothing reached the store"
    );
    assert_eq!(
        world.store.violations.lock().unwrap().len(),
        3,
        "each refusal is reported to the test store"
    );
}

#[test]
fn w2_a_mutation_while_holding_the_index_lock_is_refused() {
    let world = World::new("w2");
    world.store.expect_violations.store(true, Ordering::SeqCst);
    let runtime = world.process();
    let name = "runenv:w2".to_string();
    let stripe = runtime.stripes.acquire(&name).unwrap();
    locks::mark_verified(&name);
    let refused = runtime
        .index
        .locked(|_| runtime.store.set(&name, "x"))
        .unwrap();
    assert_eq!(refused, Err(StoreError::Unavailable(REASON_REFUSED)));
    // Outside the index lock, with the stripe and the verification, it goes through.
    assert_eq!(runtime.store.set(&name, "x"), Ok(()));
    assert_eq!(
        world.store.violations.lock().unwrap().len(),
        1,
        "the refusal was reported"
    );
    locks::clear_verified();
    drop(stripe);
}

#[test]
fn w3_the_stripe_and_verification_must_be_for_the_same_name() {
    let world = World::new("w3");
    world.store.expect_violations.store(true, Ordering::SeqCst);
    let runtime = world.process();
    let (first, same_stripe) = same_stripe_pair();
    let elsewhere = other_stripe(&first);
    let stripe = runtime.stripes.acquire(&first).unwrap();
    locks::mark_verified(&first);
    assert_eq!(
        runtime.store.set(&elsewhere, "x"),
        Err(StoreError::Unavailable(REASON_REFUSED)),
        "another stripe's name"
    );
    assert_eq!(
        runtime.store.set(&same_stripe, "x"),
        Err(StoreError::Unavailable(REASON_REFUSED)),
        "same stripe, but its authority wasn't verified"
    );
    locks::clear_verified();
    assert_eq!(
        runtime.store.set(&first, "x"),
        Err(StoreError::Unavailable(REASON_REFUSED)),
        "the verification ended with the operation"
    );
    drop(stripe);
    assert_eq!(world.store.writes.load(Ordering::SeqCst), 0);
    assert_eq!(
        world.store.violations.lock().unwrap().len(),
        3,
        "all three refusals reported"
    );
}

#[test]
fn w4_a_held_stripe_makes_others_wait_then_report_credential_busy() {
    let world = World::new("w4");
    let runtime = world.process();
    runtime.stripes.set_wait(Duration::from_millis(80));
    let name = "runenv:w4".to_string();
    let held = Arc::new(std::sync::Barrier::new(2));
    let release = Arc::new(std::sync::Barrier::new(2));
    let holder = {
        let runtime = runtime.clone();
        let (held, release, name) = (held.clone(), release.clone(), name.clone());
        std::thread::spawn(move || {
            let _stripe = runtime.stripes.acquire(&name).unwrap();
            held.wait();
            release.wait();
        })
    };
    held.wait();
    let started = Instant::now();
    assert_eq!(
        runtime.stripes.acquire(&name).err().map(|block| block.code),
        Some("credential-busy")
    );
    assert!(started.elapsed() >= Duration::from_millis(80));
    // A different stripe is not blocked.
    assert!(runtime.stripes.acquire(&other_stripe(&name)).is_ok());
    release.wait();
    holder.join().unwrap();
    assert!(runtime.stripes.acquire(&name).is_ok(), "free again");
}

#[test]
fn w5_two_processes_contend_through_the_stripe_file() {
    let world = World::new("w5");
    let a = world.process();
    let b = world.process();
    b.stripes.set_wait(Duration::from_millis(60));
    let name = "runenv:w5".to_string();
    let stripe = a.stripes.acquire(&name).unwrap();
    // Another process: its own thread (a thread holds at most one stripe).
    let contender = {
        let (b, name) = (b.clone(), name.clone());
        std::thread::spawn(move || b.stripes.acquire(&name).err().map(|block| block.code))
    };
    assert_eq!(
        contender.join().unwrap(),
        Some("credential-busy"),
        "the file lock is shared by every Still process"
    );
    drop(stripe);
    let after = {
        let (b, name) = (b.clone(), name.clone());
        std::thread::spawn(move || b.stripes.acquire(&name).is_ok())
    };
    assert!(after.join().unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(world.dir.join("run-env-locks"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}

#[cfg(debug_assertions)]
#[test]
fn w6_a_stripe_requested_under_the_index_lock_breaks_the_lock_order() {
    let world = World::new("w6");
    let runtime = world.process();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = runtime.index.locked(|_| {
            let _ = runtime.stripes.acquire("runenv:w6");
        });
    }));
    assert!(result.is_err(), "lock order is live_ops → stripe → index");
    let two = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _first = runtime.stripes.acquire("runenv:w6a").unwrap();
        let _second = runtime.stripes.acquire(&other_stripe("runenv:w6a"));
    }));
    assert!(two.is_err(), "never two stripes at once");
}

#[test]
fn w7_every_save_store_call_is_inside_the_stripe_and_outside_the_index_lock() {
    // The test store panics (and records) on any violation, including in background threads.
    let world = World::new("w7");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    save(&runtime, &local("a.py"), B);
    save(&runtime, &local("a.py"), "");
    runtime.forget_request(&fa("op1", "remove")).unwrap();
    runtime.forget_isolate(&fa("op1", "remove")).unwrap();
    runtime.forget_confirm(&fa("op1", "remove")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    assert!(world.store.violations.lock().unwrap().is_empty());
}

#[test]
fn w8_a_tombstoned_name_blocks_writers_and_an_orphan_is_taken_over_by_a_claim() {
    let world = World::new("w8");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    runtime.maintenance_idle(Duration::from_secs(5));
    // Tombstoned (as an abandoned write would leave it): writers wait for the sweep.
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    runtime
        .index
        .transact(|index| {
            let project = index.projects.get_mut(&ident.project).unwrap();
            project.entries.remove(&name);
            project.tombstones.insert(name.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(
        runtime.save(&ident, None, B, 0, None).unwrap_err().code,
        "deletion-pending"
    );
    *world.store.fail_set.lock().unwrap() = None;
    runtime.maintenance.reset_backoff();
    assert_eq!(runtime.sweep(), 0);
    save(&runtime, &local("a.py"), B);
    // Orphaned instead: the writer's claim removes it from the sweep's candidates.
    runtime
        .index
        .transact(|index| {
            let project = index.projects.get_mut(&ident.project).unwrap();
            project.orphans.insert(name.clone());
            Ok(())
        })
        .unwrap();
    save(&runtime, &local("a.py"), A);
    runtime.maintenance.reset_backoff();
    runtime.sweep();
    assert!(
        world.store.contains_text("first-marker"),
        "the claimed value survives"
    );
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
}

#[test]
fn w9_a_live_sweeper_reservation_makes_a_writer_wait_with_cleanup_in_progress() {
    let world = World::new("w9");
    let runtime = world.process();
    let other = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    let owner = Owner {
        extra: Default::default(),
        instance: other.instance.id.clone(),
        op: "sweep-op".into(),
    };
    runtime
        .index
        .transact(|index| {
            let project = Runtime::project(index, &ident);
            project.orphans.insert(name.clone());
            project.sweeping.insert(name.clone(), owner.clone());
            Ok(())
        })
        .unwrap();
    let refused = runtime.save(&ident, None, A, 0, None).unwrap_err();
    assert_eq!(refused.code, "cleanup-in-progress");
    assert!(!world.store.contains_text("first-marker"));
}

#[test]
fn w10_a_stopped_sweeper_reservation_is_taken_over_and_finished() {
    let world = World::new("w10");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    {
        let stripe = runtime.stripes.acquire(&name).unwrap();
        locks::mark_verified(&name);
        runtime.store.set(&name, "orphan-marker").unwrap();
        locks::clear_verified();
        drop(stripe);
    }
    runtime
        .index
        .transact(|index| {
            let project = Runtime::project(index, &ident);
            project.tombstones.insert(name.clone());
            // An instance that no longer runs (no lock file).
            project.sweeping.insert(
                name.clone(),
                Owner {
                    extra: Default::default(),
                    instance: "0000dead".into(),
                    op: "x".into(),
                },
            );
            Ok(())
        })
        .unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    assert_eq!(runtime.sweep(), 0);
    assert!(!world.store.contains_text("orphan-marker"));
    // And this runtime's own reservation from an operation that ended is also taken over.
    let name2 = name_of(&runtime, &local("b.py"));
    runtime
        .index
        .transact(|index| {
            let project = Runtime::project(index, &ident);
            project.tombstones.insert(name2.clone());
            project.sweeping.insert(
                name2.clone(),
                Owner {
                    extra: Default::default(),
                    instance: runtime.instance.id.clone(),
                    op: "ended".into(),
                },
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(runtime.sweep(), 0);
}

#[test]
fn w11_an_ambiguous_tombstone_is_removed_with_delete_all_under_its_own_stripe() {
    let world = World::new("w11");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    save(&runtime, &local("b.py"), B);
    let name = name_of(&runtime, &local("a.py"));
    world.store.ambiguous.lock().unwrap().insert(name.clone());
    runtime.forget_request(&fa("op1", "remove")).unwrap();
    runtime.forget_isolate(&fa("op1", "remove")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    assert!(!world.store.ambiguous.lock().unwrap().contains(&name));
    assert!(!world.store.contains_text("first-marker"));
    assert!(world.store.violations.lock().unwrap().is_empty());
}

// ---- contested reads (requirement 1) ----

#[test]
fn c1_a_contested_entry_is_read_only_after_revalidation_inside_the_stripe() {
    let world = World::new("c1");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    set_contested(&runtime, &ident, &name, true);
    let entry = entry_of(&runtime, &local("a.py")).unwrap();
    let (lineage, snapshot) = snapshot_of(&runtime, &ident);
    let read = runtime
        .contested_read(
            &ident,
            &name,
            &lineage,
            &snapshot,
            entry.state,
            entry.rev,
            &entry.wid,
        )
        .unwrap()
        .0
        .unwrap();
    assert!(read.is_some(), "a valid observation reads the store");
    // Each part of the observation is checked again: write identity, revision, contested flag,
    // project epoch and generation, lineage.
    let wrong_wid = Some("someone-else".to_string());
    for (label, outcome) in [
        (
            "wid",
            runtime.contested_read(
                &ident,
                &name,
                &lineage,
                &snapshot,
                entry.state,
                entry.rev,
                &wrong_wid,
            ),
        ),
        (
            "rev",
            runtime.contested_read(
                &ident,
                &name,
                &lineage,
                &snapshot,
                entry.state,
                entry.rev + 1,
                &entry.wid,
            ),
        ),
        (
            "lineage",
            runtime.contested_read(
                &ident,
                &name,
                "other-lineage",
                &snapshot,
                entry.state,
                entry.rev,
                &entry.wid,
            ),
        ),
        (
            "epoch",
            runtime.contested_read(
                &ident,
                &name,
                &lineage,
                &Snapshot {
                    epoch: snapshot.epoch + 1,
                    generation: snapshot.generation.clone(),
                },
                entry.state,
                entry.rev,
                &entry.wid,
            ),
        ),
        (
            "generation",
            runtime.contested_read(
                &ident,
                &name,
                &lineage,
                &Snapshot {
                    epoch: snapshot.epoch,
                    generation: "other".into(),
                },
                entry.state,
                entry.rev,
                &entry.wid,
            ),
        ),
    ] {
        assert_eq!(
            outcome.err().map(|block| block.code),
            Some("stale-state"),
            "{label}"
        );
    }
    set_contested(&runtime, &ident, &name, false);
    assert_eq!(
        runtime
            .contested_read(
                &ident,
                &name,
                &lineage,
                &snapshot,
                entry.state,
                entry.rev,
                &entry.wid
            )
            .err()
            .map(|block| block.code),
        Some("stale-state"),
        "no longer contested"
    );
}

#[test]
fn c2_a_change_made_while_waiting_for_the_stripe_is_seen() {
    // The observation is taken, then another thread holds the stripe and changes the entry under
    // the index locks before releasing it. The contested read must not use the old observation.
    let world = World::new("c2");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    set_contested(&runtime, &ident, &name, true);
    let entry = entry_of(&runtime, &local("a.py")).unwrap();
    let (lineage, snapshot) = snapshot_of(&runtime, &ident);
    let held = Arc::new(std::sync::Barrier::new(2));
    let writer = {
        let (runtime, held, name, ident) =
            (runtime.clone(), held.clone(), name.clone(), ident.clone());
        std::thread::spawn(move || {
            let _stripe = runtime.stripes.acquire(&name).unwrap();
            held.wait();
            std::thread::sleep(Duration::from_millis(100));
            runtime
                .index
                .transact(|index| {
                    let entry = index
                        .projects
                        .get_mut(&ident.project)
                        .unwrap()
                        .entries
                        .get_mut(&name)
                        .unwrap();
                    entry.wid = Some("replacement".into());
                    entry.rev += 1;
                    Ok(())
                })
                .unwrap();
        })
    };
    held.wait();
    let outcome = runtime.contested_read(
        &ident,
        &name,
        &lineage,
        &snapshot,
        entry.state,
        entry.rev,
        &entry.wid,
    );
    writer.join().unwrap();
    assert_eq!(outcome.err().map(|block| block.code), Some("stale-state"));
}

#[test]
fn c3_a_contested_entry_whose_stored_identity_matches_is_cleared_on_evaluation() {
    let world = World::new("c3");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    set_contested(&runtime, &ident, &name, true);
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    assert!(!entry_of(&runtime, &local("a.py")).unwrap().contested);
}

#[test]
fn c4_a_contested_entry_with_a_foreign_copy_stays_refused() {
    let world = World::new("c4");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    set_contested(&runtime, &ident, &name, true);
    world
        .store
        .put_raw(&name, encode_stored(1, "foreign", B).as_str());
    let refused = eval(&runtime, &local("a.py")).unwrap_err();
    assert_eq!(
        (refused.code, refused.reason),
        ("unreadable", Some(REASON_CONTESTED))
    );
    assert!(entry_of(&runtime, &local("a.py")).unwrap().contested);
}

// ---- write identity ----

#[test]
fn i1_every_save_has_a_fresh_write_identity_in_the_value_and_the_entry() {
    let world = World::new("i1");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let name = name_of(&runtime, &local("a.py"));
    let first = entry_of(&runtime, &local("a.py")).unwrap().wid.unwrap();
    let raw = world.store.raw(&name).unwrap();
    let (_, stored, _) = parse_stored(&SecretBytes::copy_of("t", raw.as_bytes())).unwrap();
    assert_eq!(stored.as_deref(), Some(first.as_str()));
    save(&runtime, &local("a.py"), B);
    let second = entry_of(&runtime, &local("a.py")).unwrap().wid.unwrap();
    assert_ne!(first, second);
    assert_eq!(first.len(), 32);
}

// ---- liveness and leases ----

#[test]
fn l1_an_instance_is_alive_while_its_runtime_exists() {
    let world = World::new("l1");
    let runtime = world.process();
    let id = runtime.instance.id.clone();
    assert!(!instance::is_dead(&world.dir, &id));
    drop(runtime);
    assert!(instance::is_dead(&world.dir, &id));
    assert!(instance::is_dead(&world.dir, "never-existed"));
    assert!(
        instance::is_dead(&world.dir, "../escape"),
        "malformed ids count as dead"
    );
}

#[test]
fn l2_a_lease_ends_with_its_operation() {
    let ops = instance::LiveOps::default();
    {
        let _lease = ops.register("op-a");
        assert!(ops.lock().contains("op-a"));
    }
    assert!(!ops.lock().contains("op-a"));
}

// ---- rebind (B1) ----

fn plant_rebind(runtime: &Runtime, ident: &Ident, owner: Owner) -> String {
    runtime
        .index
        .transact(|index| {
            let project = Runtime::project(index, ident);
            let staged = format!("runenv:staged:{}", owner.op);
            project.rebind = Some(RebindOp {
                extra: Default::default(),
                owner: owner.clone(),
                old_digest: "old".into(),
                new_digest: "new".into(),
                new_display: "new".into(),
                base_epoch: project.epoch,
                base_generation: project.generation.clone(),
                staged_generation: "g2".into(),
                items: vec![RebindItem {
                    extra: Default::default(),
                    old_name: "runenv:old".into(),
                    staged_name: staged.clone(),
                    path: "a.py".into(),
                    rev: 1,
                    wid: "w".into(),
                    source_wid: None,
                }],
                aborted: false,
                at: 0,
            });
            Ok(staged)
        })
        .unwrap()
}

#[test]
fn r1_isolation_aborts_a_running_rebind_and_tombstones_its_staged_names() {
    let world = World::new("r1");
    let runtime = world.process();
    let ident = runtime.ident(&remote("a.py")).unwrap();
    let _lease = runtime.live_ops.register("rb-live");
    let staged = plant_rebind(
        &runtime,
        &ident,
        Owner {
            extra: Default::default(),
            instance: runtime.instance.id.clone(),
            op: "rb-live".into(),
        },
    );
    // The rebind already copied one value under its staged name.
    world.store.put_raw(&staged, "staged-copy-marker");
    let mut args = fa("op1", "remove");
    args.host_id = Some("h1".into());
    runtime.forget_request(&args).unwrap();
    runtime.forget_isolate(&args).unwrap();
    let (aborted, staged_tombstoned) = runtime
        .index
        .locked(|index| {
            let project = &index.projects[&ident.project];
            (
                project.rebind.as_ref().map(|op| op.aborted),
                project.tombstones.contains(&staged),
            )
        })
        .unwrap();
    assert_eq!(
        aborted,
        Some(true),
        "a running rebind can never commit after isolation"
    );
    // The staged name stays a live reference while the (still running) attempt exists, so it is
    // tombstoned but not swept yet; once the attempt is rolled back the sweep deletes it.
    assert!(staged_tombstoned, "the staged name is tombstoned");
    drop(_lease);
    runtime.rebind_recover(&ident);
    runtime.maintenance_idle(Duration::from_secs(5));
    runtime.maintenance.reset_backoff();
    runtime.sweep();
    assert!(
        !world.store.contains_text("staged-copy-marker"),
        "the staged copy is deleted"
    );
}

#[test]
fn r2_a_leftover_rebind_is_rolled_back_only_when_its_owner_stopped() {
    let world = World::new("r2");
    let runtime = world.process();
    let ident = runtime.ident(&remote("a.py")).unwrap();
    // Owner alive (this runtime, operation still registered): kept, and new work waits.
    let lease = runtime.live_ops.register("rb-running");
    plant_rebind(
        &runtime,
        &ident,
        Owner {
            extra: Default::default(),
            instance: runtime.instance.id.clone(),
            op: "rb-running".into(),
        },
    );
    runtime.rebind_recover(&ident);
    assert!(runtime
        .index
        .locked(|index| index.projects[&ident.project].rebind.is_some())
        .unwrap());
    assert_eq!(
        eval(&runtime, &remote("a.py")).unwrap_err().code,
        "destination-changed",
        "the project is blocked while the rebind runs"
    );
    drop(lease);
    runtime.rebind_recover(&ident);
    let (rebind, tombstoned) = runtime
        .index
        .locked(|index| {
            let project = &index.projects[&ident.project];
            (
                project.rebind.is_some(),
                project.tombstones.contains("runenv:staged:rb-running"),
            )
        })
        .unwrap();
    assert!(!rebind, "rolled back once the operation ended");
    assert!(
        tombstoned,
        "its staged name is retry information for the sweep"
    );
    // Owner instance dead.
    plant_rebind(
        &runtime,
        &ident,
        Owner {
            extra: Default::default(),
            instance: "0000dead".into(),
            op: "x".into(),
        },
    );
    runtime.rebind_recover(&ident);
    assert!(runtime
        .index
        .locked(|index| index.projects[&ident.project].rebind.is_none())
        .unwrap());
}

#[test]
fn r3_a_failed_copy_rolls_back_and_leaves_the_old_value_usable_at_the_old_destination() {
    let world = World::new("r3");
    let runtime = world.process();
    save(&runtime, &remote("a.py"), A);
    world
        .probes
        .destinations
        .lock()
        .unwrap()
        .insert("h1".into(), destination("alice", "db1.example", 2200));
    let detail = eval(&runtime, &remote("a.py")).unwrap_err().detail.unwrap();
    let ident = runtime.ident(&remote("a.py")).unwrap();
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    assert!(runtime
        .rebind(
            &ident,
            "copy",
            detail["oldDigest"].as_str(),
            detail["newDigest"].as_str().unwrap()
        )
        .is_err());
    *world.store.fail_set.lock().unwrap() = None;
    assert!(runtime
        .index
        .locked(|index| index.projects[&ident.project].rebind.is_none())
        .unwrap());
    // Back at the old destination the old value still works.
    world
        .probes
        .destinations
        .lock()
        .unwrap()
        .insert("h1".into(), destination("alice", "db1.example", 22));
    assert_eq!(
        eval(&runtime, &remote("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
}

// ---- lineage ----

fn write_raw(world: &World, file: &str, index: &Index) {
    std::fs::write(world.dir.join(file), serde_json::to_vec(index).unwrap()).unwrap();
}
fn read_raw_index(world: &World, file: &str) -> Index {
    serde_json::from_slice(&std::fs::read(world.dir.join(file)).unwrap()).unwrap()
}

fn choose_new(files: &IndexFiles) -> super::index::ChooseOutcome {
    let state = files.state().unwrap();
    files
        .choose(&super::index::ChooseArgs {
            choice: "new".into(),
            basis: state.basis,
            target: None,
            evidence: Default::default(),
        })
        .unwrap()
}

#[test]
fn g1_a_successor_is_followed_by_a_running_process_and_its_safety_state_carried() {
    let world = World::new("g1");
    let a = IndexFiles::new(world.dir.clone());
    a.transact(|index| {
        index
            .projects
            .entry("p".into())
            .or_default()
            .tombstones
            .insert("t1".into());
        Ok(())
    })
    .unwrap();
    let old_lineage = read_raw_index(&world, "run-env-index.json").lineage;
    let b = IndexFiles::new(world.dir.clone());
    b.transact(|_| Ok(())).unwrap();
    // B's view becomes damaged; the person starts a successor there.
    std::fs::write(world.dir.join("run-env-index.json"), b"garbage").unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), b"garbage").unwrap();
    assert!(b.transact(|_| Ok(())).is_err());
    assert!(choose_new(&b).applied);
    let successor = read_raw_index(&world, "run-env-index.json");
    assert_ne!(successor.lineage, old_lineage);
    assert!(
        successor.predecessors.contains(&old_lineage),
        "an authorised successor"
    );
    // A, still running on the old lineage, follows it; the unfinished name from the replaced
    // record is inherited as an orphan for the sweep (never as a live entry).
    let carried = a
        .transact(|index| Ok(index.inherited_orphans.contains_key("t1")))
        .unwrap();
    assert!(carried);
    assert_eq!(a.revision().unwrap().lineage, successor.lineage);
}

#[test]
fn g2_a_retired_lineage_is_never_accepted_again() {
    let world = World::new("g2");
    let a = IndexFiles::new(world.dir.clone());
    a.transact(|index| {
        index.projects.entry("p".into()).or_default().epoch = 1;
        Ok(())
    })
    .unwrap();
    let old_main = std::fs::read(world.dir.join("run-env-index.json")).unwrap();
    let old_bak = std::fs::read(world.dir.join("run-env-index.bak.json")).unwrap();
    std::fs::write(world.dir.join("run-env-index.json"), b"garbage").unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), b"garbage").unwrap();
    let _ = a.transact(|_| Ok(()));
    assert!(choose_new(&a).applied);
    // The old files come back (a backup restore): the old lineage is retired.
    std::fs::write(world.dir.join("run-env-index.json"), old_main).unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), old_bak).unwrap();
    assert_eq!(a.transact(|_| Ok(())).unwrap_err().code, "index-regressed");
}

#[test]
fn g3_an_unrelated_lineage_fails_closed() {
    let world = World::new("g3");
    let a = IndexFiles::new(world.dir.clone());
    a.transact(|index| {
        index.projects.entry("p".into()).or_default().epoch = 1;
        Ok(())
    })
    .unwrap();
    let mut stranger = read_raw_index(&world, "run-env-index.json");
    stranger.lineage = "unrelated".into();
    stranger.predecessors.clear();
    stranger.seq += 10;
    stranger.sum = super::index::compute_sum(&stranger);
    write_raw(&world, "run-env-index.json", &stranger);
    write_raw(&world, "run-env-index.bak.json", &stranger);
    assert_eq!(
        a.transact(|_| Ok(())).unwrap_err().code,
        "index-lineage-conflict"
    );
}

#[test]
fn g4_a_choice_against_a_stale_basis_writes_nothing() {
    let world = World::new("g4");
    std::fs::write(world.dir.join("run-env-index.json"), b"garbage").unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), b"garbage").unwrap();
    let files = IndexFiles::new(world.dir.clone());
    let state = files.state().unwrap();
    // The files change after the person looked.
    std::fs::write(world.dir.join("run-env-index.bak.json"), b"other garbage").unwrap();
    let outcome = files
        .choose(&super::index::ChooseArgs {
            choice: "new".into(),
            basis: state.basis,
            target: None,
            evidence: Default::default(),
        })
        .unwrap();
    assert!(!outcome.applied);
    assert_eq!(
        std::fs::read(world.dir.join("run-env-index.json")).unwrap(),
        b"garbage",
        "nothing written"
    );
}

#[test]
fn g5_the_sequence_is_max_of_previous_plus_one_clock_and_floor() {
    let world = World::new("g5");
    let files = IndexFiles::new(world.dir.clone());
    files.set_now_ms(Some(1_000));
    files
        .transact(|index| {
            index.forget_done.insert(
                "a".into(),
                super::index::Done {
                    extra: Default::default(),
                    at: 0,
                    cancelled: false,
                },
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(files.revision().unwrap().seq, 1_000);
    files.set_now_ms(Some(5));
    files
        .transact(|index| {
            index.forget_done.insert(
                "b".into(),
                super::index::Done {
                    extra: Default::default(),
                    at: 0,
                    cancelled: false,
                },
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(
        files.revision().unwrap().seq,
        1_001,
        "a clock going back never lowers it"
    );
    files.set_now_ms(Some(9_000));
    files
        .transact(|index| {
            index.forget_done.insert(
                "c".into(),
                super::index::Done {
                    extra: Default::default(),
                    at: 0,
                    cancelled: false,
                },
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(files.revision().unwrap().seq, 9_000);
}

#[test]
fn g6_a_successor_in_either_file_is_chosen_over_its_predecessor() {
    for successor_in_main in [true, false] {
        let world = World::new("g6");
        let a = IndexFiles::new(world.dir.clone());
        a.transact(|index| {
            index.projects.entry("p".into()).or_default().epoch = 1;
            Ok(())
        })
        .unwrap();
        let old = read_raw_index(&world, "run-env-index.json");
        let mut next = old.clone();
        next.lineage = "successor".into();
        next.predecessors = vec![old.lineage.clone()];
        next.seq = old.seq + 1;
        next.sum = super::index::compute_sum(&next);
        let (main, bak) = if successor_in_main {
            (&next, &old)
        } else {
            (&old, &next)
        };
        write_raw(&world, "run-env-index.json", main);
        write_raw(&world, "run-env-index.bak.json", bak);
        let fresh = IndexFiles::new(world.dir.clone());
        fresh.transact(|_| Ok(())).unwrap();
        assert_eq!(
            fresh.revision().unwrap().lineage,
            "successor",
            "{successor_in_main}"
        );
    }
}

// ---- maintenance ----

#[test]
fn m1_after_an_unavailable_store_the_sweep_backs_off() {
    let world = World::new("m1");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.maintenance_idle(Duration::from_secs(5));
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    runtime.forget_request(&fa("op1", "remove")).unwrap();
    runtime.forget_isolate(&fa("op1", "remove")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    *world.store.fail_set.lock().unwrap() = None;
    assert_eq!(
        runtime.sweep(),
        usize::MAX,
        "backing off: nothing attempted"
    );
    assert!(world.store.contains_text("first-marker"));
    runtime.maintenance.reset_backoff();
    assert_eq!(runtime.sweep(), 0);
    assert!(!world.store.contains_text("first-marker"));
}

#[test]
fn m2_a_locked_store_is_skipped_without_a_prompt() {
    let world = World::new("m2");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.maintenance_idle(Duration::from_secs(5));
    world.store.locked.store(true, Ordering::SeqCst);
    runtime.forget_request(&fa("op1", "remove")).unwrap();
    runtime.forget_isolate(&fa("op1", "remove")).unwrap();
    runtime.maintenance_idle(Duration::from_secs(5));
    assert!(
        world.store.contains_text("first-marker"),
        "nothing touched while locked"
    );
    world.store.locked.store(false, Ordering::SeqCst);
    runtime.maintenance.reset_backoff();
    assert_eq!(runtime.sweep(), 0);
    assert!(!world.store.contains_text("first-marker"));
}

// ---- folder checker ----

#[test]
fn f1_the_folder_checker_is_single_flight_bounded_and_quarantines_stuck_paths() {
    let calls = Arc::new(AtomicUsize::new(0));
    let running = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let (probe_calls, probe_running, probe_most) = (calls.clone(), running.clone(), most.clone());
    let checker = FolderChecker::new(
        Arc::new(move |path: &str, _: Option<&super::index::Baseline>| {
            probe_calls.fetch_add(1, Ordering::SeqCst);
            let now = probe_running.fetch_add(1, Ordering::SeqCst) + 1;
            probe_most.fetch_max(now, Ordering::SeqCst);
            if path.contains("slow") {
                std::thread::sleep(Duration::from_millis(400));
            }
            probe_running.fetch_sub(1, Ordering::SeqCst);
            Check::Absent
        }),
        Duration::from_millis(100),
    );
    let checker = Arc::new(checker);
    // Concurrent checks of one slow path start one probe.
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let checker = checker.clone();
            std::thread::spawn(move || checker.check("/slow/a", None))
        })
        .collect();
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(
        running.load(Ordering::SeqCst),
        1,
        "one probe runs for the path"
    );
    for handle in handles {
        // The thread that started the probe times out; the others are told it is being checked.
        assert!(matches!(
            handle.join().unwrap(),
            Check::Unavailable("timeout") | Check::Unavailable("checking")
        ));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1, "single flight");
    // The first probe is still stuck (quarantined): a repeated check doesn't start another.
    assert_eq!(
        checker.check("/slow/a", None),
        Check::Unavailable("stuck"),
        "a stuck path is quarantined, not probed again"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // Eight distinct slow paths at once: never more than four probes run together, and the extra
    // checks are refused as busy rather than queued.
    let handles: Vec<_> = (0..8)
        .map(|n| {
            let checker = checker.clone();
            std::thread::spawn(move || checker.check(&format!("/slow/{n}x"), None))
        })
        .collect();
    let results: Vec<Check> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert!(
        most.load(Ordering::SeqCst) <= 4,
        "at most four probes: {}",
        most.load(Ordering::SeqCst)
    );
    assert!(
        results.contains(&Check::Unavailable("busy")),
        "the extra checks were refused: {results:?}"
    );
    assert!(results
        .iter()
        .all(|check| matches!(check, Check::Unavailable(_))));
    // Once the slow probes have finished, a fast path answers.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while running.load(Ordering::SeqCst) > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(checker.check("/fast", None), Check::Absent);
}

// ---- N3 / N6 ----

#[test]
fn n3_a_ticket_resolved_with_no_variables_is_refused_once_variables_exist() {
    let world = World::new("n3");
    let runtime = world.process();
    let resolved = launch::resolve(
        &runtime,
        &local("a.py"),
        &launch::LaunchRequest {
            kind: "run".into(),
            target: "local".into(),
            memory: false,
        },
        None,
    );
    let Some(ticket) = resolved.token.clone() else {
        panic!("a ticket for the no-variables state: {:?}", resolved.block);
    };
    save(&runtime, &local("a.py"), A);
    let refused = launch::redeem(
        &runtime,
        &ticket,
        None,
        launch::Actual {
            file: &local("a.py"),
            op: launch::Op::Run,
            target: "local",
        },
    );
    assert_eq!(
        refused.err().map(|block| block.code),
        Some("stale-state"),
        "a stale no-variables ticket is refused by the stamp, before any process starts"
    );
    // Control: without the save in between, the same kind of ticket redeems.
    let fresh = launch::resolve(
        &runtime,
        &local("b.py"),
        &launch::LaunchRequest {
            kind: "run".into(),
            target: "local".into(),
            memory: false,
        },
        None,
    );
    assert!(launch::redeem(
        &runtime,
        fresh.token.as_deref().unwrap(),
        None,
        launch::Actual {
            file: &local("b.py"),
            op: launch::Op::Run,
            target: "local",
        },
    )
    .is_ok());
}

#[test]
fn n6_inspected_text_serialises_as_a_string_and_is_redacted_in_debug() {
    let text = secret::SecretText(SecretBytes::copy_of("t", b"K=marker-n6"));
    assert_eq!(serde_json::to_string(&text).unwrap(), "\"K=marker-n6\"");
    assert!(!format!("{text:?}").contains("marker"));
}

#[test]
fn n2_the_server_binding_is_recorded_on_first_use() {
    let world = World::new("n2");
    let runtime = world.process();
    save(&runtime, &remote("a.py"), A);
    let ident = runtime.ident(&remote("a.py")).unwrap();
    let bound = runtime
        .index
        .locked(|index| index.projects[&ident.project].server.clone())
        .unwrap();
    assert!(bound.is_some());
    let _ = vs;
}

#[test]
fn v1_the_shared_revision_vectors_judge_records_like_the_page_expects() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("revision_vectors.json")).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    assert!(cases.len() >= 6);
    for case in cases {
        let key = &case["key"];
        let evidence = super::index::Evidence {
            high_water: None,
            prior_use: true,
            keys: vec![super::index::HighWater {
                lineage: key["lineage"].as_str().unwrap().into(),
                seq: key["seq"].as_u64().unwrap(),
                sum: key["sum"].as_str().unwrap().into(),
                retired: key["retired"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item.as_str().unwrap().to_owned())
                    .collect(),
            }],
        };
        let mut index = Index::empty();
        index.lineage = case["index"]["lineage"].as_str().unwrap().into();
        index.seq = case["index"]["seq"].as_u64().unwrap();
        index.predecessors = case["index"]["predecessors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap().to_owned())
            .collect();
        let status = IndexFiles::evidence_status(&evidence, &index);
        assert_eq!(
            status.code(),
            case["status"].as_str().unwrap(),
            "{}",
            case["name"]
        );
    }
}
