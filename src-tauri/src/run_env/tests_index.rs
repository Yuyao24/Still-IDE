//! The index: durable writes under fault injection, recovery from every pair of file states,
//! merges that never undo a forget, the page's high-water mark, and the shared lock.

use super::index::{merge, Evidence, Fault, ForgetOp, Index, IndexFiles, Phase, Project, Status};
use super::legacy::{LegacyRecord, LegacyState};
use super::tests::support::*;
use super::tests::A;
use super::*;

fn files(world: &World) -> IndexFiles {
    IndexFiles::new(world.dir.clone())
}
fn read(world: &World, name: &str) -> Option<Index> {
    std::fs::read(world.dir.join(name))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}
/// The person's choice against the state they saw ("use" takes the first candidate).
fn choose_with(index: &IndexFiles, choice: &str, evidence: Evidence) -> Status {
    let state = index.state().unwrap();
    let target = state
        .candidates
        .first()
        .map(|c| super::index::ChooseTarget {
            lineage: c.lineage.clone(),
            seq: c.seq,
            sum: c.sum.clone(),
        });
    let outcome = index
        .choose(&super::index::ChooseArgs {
            choice: choice.into(),
            basis: state.basis,
            target: if choice == "use" { target } else { None },
            evidence,
        })
        .unwrap();
    assert!(outcome.applied, "the basis was current");
    match outcome.state.status {
        "ok" => Status::Ok,
        other => panic!("after choosing: {other}"),
    }
}

fn choose(index: &IndexFiles, choice: &str) -> Status {
    choose_with(index, choice, Evidence::default())
}

/// The page's key for the record as it is now, with a higher sequence (a newer record was seen).
fn seen_newer(world: &World, by: u64) -> Evidence {
    let current = read(world, "run-env-index.json").unwrap();
    Evidence {
        prior_use: true,
        keys: vec![super::index::HighWater {
            lineage: current.lineage.clone(),
            seq: current.seq + by,
            sum: "page".into(),
            retired: vec![],
        }],
        ..Default::default()
    }
}

fn bump(index: &IndexFiles, label: &str) {
    index
        .transact(|index| {
            index.projects.entry(label.into()).or_default().epoch += 1;
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_change_is_written_to_both_files_with_increasing_sequence_numbers() {
    let world = World::new("idx-write");
    let index = files(&world);
    bump(&index, "p");
    let first = read(&world, "run-env-index.json").unwrap().seq;
    bump(&index, "p");
    let (main, bak) = (
        read(&world, "run-env-index.json").unwrap(),
        read(&world, "run-env-index.bak.json").unwrap(),
    );
    assert!(main.seq > first, "the sequence only goes up");
    assert_eq!(main, bak);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(world.dir.join("run-env-index.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[test]
fn every_injected_write_fault_stops_the_change_and_recovery_keeps_the_last_good_state() {
    for fault in [
        Fault::MainTemp,
        Fault::MainRename,
        Fault::MainReadback,
        Fault::BakTemp,
        Fault::BakRename,
        Fault::BakReadback,
        Fault::StopAfterMain,
    ] {
        let world = World::new("idx-fault");
        let index = files(&world);
        bump(&index, "p");
        index.inject(&[fault]);
        let result = index.transact(|index| {
            index.projects.entry("p".into()).or_default().epoch = 99;
            Ok(())
        });
        // N1: a failure before the main file is replaced is "not written"; a failed read-back is
        // "unknown" and resolved by re-reading; a backup failure is committed with a notice.
        match fault {
            Fault::MainTemp | Fault::MainRename => {
                assert_eq!(result.unwrap_err().code, "index-unwritable", "{fault:?}")
            }
            Fault::StopAfterMain => assert_eq!(result.unwrap_err().code, "test-crash"),
            Fault::MainReadback => match result {
                Ok(()) => {}
                Err(block) => assert_eq!(block.code, "index-outcome-unknown", "{fault:?}"),
            },
            _ => {
                assert!(result.is_ok(), "{fault:?}: committed");
                assert!(index.take_notice().is_some(), "{fault:?}: with a notice");
            }
        }
        // A fresh process recovers: the newest valid copy wins; never an older one over a newer.
        let fresh = files(&world);
        let epoch = fresh
            .transact(|index| Ok(index.projects["p"].epoch))
            .unwrap();
        let main_written = matches!(
            fault,
            Fault::MainReadback
                | Fault::BakTemp
                | Fault::BakRename
                | Fault::BakReadback
                | Fault::StopAfterMain
        );
        assert_eq!(epoch, if main_written { 99 } else { 1 }, "{fault:?}");
        let (main, bak) = (
            read(&world, "run-env-index.json").unwrap(),
            read(&world, "run-env-index.bak.json").unwrap(),
        );
        assert_eq!(main, bak, "{fault:?}: the other file is repaired");
    }
}

#[test]
fn a_newer_backup_is_chosen_over_an_older_main_file_and_never_overwritten() {
    let world = World::new("idx-newer-bak");
    let index = files(&world);
    bump(&index, "p");
    let older = std::fs::read(world.dir.join("run-env-index.json")).unwrap();
    bump(&index, "p");
    std::fs::write(world.dir.join("run-env-index.json"), older).unwrap();
    let fresh = files(&world);
    let newer = read(&world, "run-env-index.bak.json").unwrap().seq;
    assert_eq!(
        fresh
            .transact(|index| Ok((index.seq >= newer, index.projects["p"].epoch)))
            .unwrap(),
        (true, 2)
    );
    assert!(fresh.take_notice().unwrap().contains("backup"));
    assert_eq!(
        read(&world, "run-env-index.json").unwrap().projects["p"].epoch,
        2,
        "main repaired from the newer backup"
    );
}

#[test]
fn equal_sequence_numbers_with_different_contents_are_merged() {
    let world = World::new("idx-same-seq");
    let index = files(&world);
    bump(&index, "p");
    let mut main = read(&world, "run-env-index.json").unwrap();
    let mut bak = main.clone();
    main.projects
        .get_mut("p")
        .unwrap()
        .tombstones
        .insert("x".into());
    bak.projects
        .get_mut("p")
        .unwrap()
        .tombstones
        .insert("y".into());
    for (name, mut copy) in [
        ("run-env-index.json", main),
        ("run-env-index.bak.json", bak),
    ] {
        copy.sum = String::new();
        copy.sum = hex(&sha256(&serde_json::to_vec(&copy).unwrap()));
        std::fs::write(world.dir.join(name), serde_json::to_vec(&copy).unwrap()).unwrap();
    }
    let fresh = files(&world);
    let tombstones = fresh
        .transact(|index| Ok(index.projects["p"].tombstones.clone()))
        .unwrap();
    assert!(tombstones.contains("x") && tombstones.contains("y"));
    assert!(fresh.take_notice().unwrap().contains("merged"));
}

#[test]
fn one_malformed_file_is_ignored_and_both_malformed_is_damaged() {
    let world = World::new("idx-malformed");
    let index = files(&world);
    bump(&index, "p");
    std::fs::write(world.dir.join("run-env-index.json"), b"{not json").unwrap();
    assert_eq!(
        files(&world)
            .transact(|index| Ok(index.projects["p"].epoch))
            .unwrap(),
        1
    );
    std::fs::write(world.dir.join("run-env-index.json"), b"{not json").unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), b"[]").unwrap();
    let fresh = files(&world);
    assert_eq!(
        fresh.transact(|_| Ok(())).unwrap_err().code,
        "index-damaged"
    );
    // A wrong checksum, or seq 0, is not valid either.
    let world = World::new("idx-sum");
    let index = files(&world);
    bump(&index, "p");
    let mut copy = read(&world, "run-env-index.json").unwrap();
    copy.projects.get_mut("p").unwrap().epoch = 50;
    std::fs::write(
        world.dir.join("run-env-index.json"),
        serde_json::to_vec(&copy).unwrap(),
    )
    .unwrap();
    assert_eq!(
        files(&world)
            .transact(|index| Ok(index.projects["p"].epoch))
            .unwrap(),
        1,
        "the checksum mismatch is ignored"
    );
    let mut zero = read(&world, "run-env-index.bak.json").unwrap();
    zero.seq = 0;
    zero.sum = String::new();
    zero.sum = hex(&sha256(&serde_json::to_vec(&zero).unwrap()));
    std::fs::write(
        world.dir.join("run-env-index.json"),
        serde_json::to_vec(&zero).unwrap(),
    )
    .unwrap();
    std::fs::write(
        world.dir.join("run-env-index.bak.json"),
        serde_json::to_vec(&zero).unwrap(),
    )
    .unwrap();
    assert_eq!(
        files(&world).transact(|_| Ok(())).unwrap_err().code,
        "index-damaged"
    );
}

/// F-133: a new installation reports nothing to remember until its record is written, and what
/// earlier versions remembered about the unwritten one is no evidence.
#[test]
fn a_record_that_was_never_written_is_not_missing() {
    let world = World::new("idx-never-written");
    let first = files(&world);
    assert_eq!(first.open(&Evidence::default()), Status::Ok);
    let state = first.state().unwrap();
    assert_eq!(state.status, "ok");
    assert!(state.revision.is_none() && first.revision().is_none());
    // Two windows of an earlier version, each with its own unwritten record.
    let unwritten = |lineage: &str| super::index::HighWater {
        lineage: lineage.into(),
        sum: "s".into(),
        ..Default::default()
    };
    let old = Evidence {
        keys: vec![unwritten("a"), unwritten("b")],
        ..Default::default()
    };
    assert_eq!(files(&world).open(&old), Status::Ok);
    // One that was written, then deleted, is missing.
    let written = Evidence {
        keys: vec![super::index::HighWater { seq: 1, ..unwritten("a") }],
        ..Default::default()
    };
    assert_eq!(files(&world).open(&written), Status::Lost);
}

#[test]
fn missing_files_are_a_fresh_start_without_evidence_and_lost_with_it() {
    let world = World::new("idx-lost");
    let fresh = files(&world);
    assert_eq!(
        fresh.open(&Evidence::default()),
        Status::Ok,
        "a fresh install: no notice"
    );
    let lost = files(&world);
    let evidence = Evidence {
        high_water: Some(7),
        prior_use: true,
        ..Default::default()
    };
    assert_eq!(lost.open(&evidence), Status::Lost);
    assert_eq!(
        lost.transact(|_| Ok(())).unwrap_err().code,
        "index-lost",
        "blocks until acknowledged"
    );
    assert_eq!(choose_with(&lost, "new", evidence), Status::Ok);
    assert!(
        read(&world, "run-env-index.json").unwrap().seq > 7,
        "a new record above the mark"
    );
    let page_keys_only = World::new("idx-lost-keys");
    assert_eq!(
        files(&page_keys_only).open(&Evidence {
            high_water: None,
            prior_use: true,
            ..Default::default()
        }),
        Status::Lost
    );
}

#[test]
fn damaged_files_are_kept_aside_when_a_new_record_is_started() {
    let world = World::new("idx-damaged");
    std::fs::write(world.dir.join("run-env-index.json"), b"garbage").unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), b"garbage").unwrap();
    let index = files(&world);
    assert_eq!(index.open(&Evidence::default()), Status::Damaged);
    assert_eq!(choose(&index, "new"), Status::Ok);
    let kept: Vec<_> = std::fs::read_dir(&world.dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("damaged-") || name.contains("replaced-"))
        .collect();
    assert_eq!(kept.len(), 2, "both damaged files kept for inspection");
}

#[test]
fn an_index_older_than_the_high_water_mark_is_regressed_until_a_choice() {
    let world = World::new("idx-regressed");
    let index = files(&world);
    bump(&index, "p");
    bump(&index, "p");
    let older = files(&world);
    let evidence = seen_newer(&world, 5);
    let mark = evidence.keys[0].seq;
    assert_eq!(older.open(&evidence), Status::Regressed);
    assert_eq!(
        older.transact(|_| Ok(())).unwrap_err().code,
        "index-regressed"
    );
    assert_eq!(choose_with(&older, "use", evidence), Status::Ok);
    let after = read(&world, "run-env-index.json").unwrap();
    assert!(after.seq > mark, "sequence above the mark");
    assert_eq!(after.projects["p"].epoch, 2, "restored entries kept");
    // "Start a new record" instead.
    let world = World::new("idx-regressed-new");
    let index = files(&world);
    bump(&index, "p");
    let older = files(&world);
    let evidence = seen_newer(&world, 9);
    older.open(&evidence);
    choose_with(&older, "new", evidence);
    assert!(read(&world, "run-env-index.json")
        .unwrap()
        .projects
        .is_empty());
    // An unreadable or absent mark is only a hint: no false loss.
    let world = World::new("idx-nomark");
    let index = files(&world);
    bump(&index, "p");
    assert_eq!(files(&world).open(&Evidence::default()), Status::Ok);
}

#[test]
fn an_index_replaced_with_an_older_copy_during_a_session_is_merged_not_lost() {
    let world = World::new("idx-session-regress");
    let index = files(&world);
    bump(&index, "p");
    let older_main = std::fs::read(world.dir.join("run-env-index.json")).unwrap();
    let older_bak = std::fs::read(world.dir.join("run-env-index.bak.json")).unwrap();
    index
        .transact(|index| {
            index
                .projects
                .get_mut("p")
                .unwrap()
                .tombstones
                .insert("keep".into());
            Ok(())
        })
        .unwrap();
    std::fs::write(world.dir.join("run-env-index.json"), older_main).unwrap();
    std::fs::write(world.dir.join("run-env-index.bak.json"), older_bak).unwrap();
    let tombstones = index
        .transact(|index| Ok(index.projects["p"].tombstones.clone()))
        .unwrap();
    assert!(
        tombstones.contains("keep"),
        "the newer in-memory state is merged back"
    );
}

#[test]
fn concurrent_changes_from_two_processes_and_threads_all_survive() {
    let world = World::new("idx-concurrent");
    let mut handles = Vec::new();
    for thread in 0..4 {
        let dir = world.dir.clone();
        handles.push(std::thread::spawn(move || {
            let index = IndexFiles::new(dir);
            for step in 0..10 {
                index
                    .transact(|index| {
                        index.forget_done.insert(
                            format!("t{thread}-{step}"),
                            super::index::Done {
                                extra: Default::default(),
                                at: 0,
                                cancelled: false,
                            },
                        );
                        Ok(())
                    })
                    .unwrap();
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let index = read(&world, "run-env-index.json").unwrap();
    assert_eq!(index.forget_done.len(), 40, "no lost update");
    assert!(index.seq >= 40, "the sequence went up with every change");
}

#[test]
fn a_held_lock_makes_others_wait_then_report_busy() {
    let world = World::new("idx-busy");
    let holder = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(world.dir.join("run-env-index.lock"))
        .unwrap();
    holder.lock().unwrap();
    let started = std::time::Instant::now();
    assert_eq!(
        files(&world).transact(|_| Ok(())).unwrap_err().code,
        "index-busy"
    );
    assert!(started.elapsed() >= super::index::LOCK_WAIT);
    holder.unlock().unwrap();
    assert!(files(&world).transact(|_| Ok(())).is_ok());
}

fn project(epoch: u64, generation: &str) -> Project {
    Project {
        extra: Default::default(),
        epoch,
        generation: generation.into(),
        ..Default::default()
    }
}
fn op(phase: Phase) -> ForgetOp {
    ForgetOp {
        extra: Default::default(),
        decision: false,
        explicit: false,
        phase,
        kind: "remove".into(),
        at: 1,
        ..Default::default()
    }
}

#[test]
fn merging_keeps_every_active_forget_and_every_tombstone() {
    let mut a = Index::empty();
    let mut b = Index::empty();
    // Active in one copy, absent in the other.
    let mut pa = project(1, "g");
    pa.forget.insert("op1".into(), op(Phase::Isolated));
    pa.tombstones.insert("x".into());
    let mut pb = project(1, "g");
    pb.tombstones.insert("y".into());
    a.projects.insert("p".into(), pa);
    b.projects.insert("p".into(), pb);
    // Done in the other copy doesn't cancel it.
    b.forget_done.insert(
        "op1".into(),
        super::index::Done {
            extra: Default::default(),
            at: 1,
            cancelled: false,
        },
    );
    let merged = merge(&a, &b);
    assert!(
        merged.projects["p"].forget.contains_key("op1"),
        "an active forget never disappears in a merge"
    );
    assert!(
        merged.projects["p"].tombstones.contains("x")
            && merged.projects["p"].tombstones.contains("y")
    );
    // Two different active operations: both kept (the project stays blocked: forget-conflict).
    let mut c = Index::empty();
    let mut pc = project(1, "g");
    pc.forget.insert("op2".into(), op(Phase::Requested));
    c.projects.insert("p".into(), pc);
    let both = merge(&a, &c);
    assert_eq!(both.projects["p"].forget.len(), 2);
}

#[test]
fn merging_by_epoch_and_generation_never_brings_back_forgotten_names() {
    let mut a = Index::empty();
    let mut b = Index::empty();
    let mut old = project(1, "g1");
    old.entries
        .insert("n-old".into(), Entry::new(EntryState::Committed, 1, "a.py"));
    let new = project(2, "g2");
    a.projects.insert("p".into(), old.clone());
    b.projects.insert("p".into(), new);
    let merged = merge(&a, &b);
    assert_eq!(
        merged.projects["p"].generation, "g2",
        "the higher epoch wins"
    );
    assert!(
        merged.projects["p"].tombstones.contains("n-old")
            && merged.projects["p"].entries.is_empty()
    );
    // Same epoch, different generations: a new generation; nothing usable comes back, and (G-1)
    // nothing is deleted either: the old variables are held, unusable and unswept.
    let other = project(1, "g9");
    let mut c = Index::empty();
    c.projects.insert("p".into(), other);
    let fresh = merge(&a, &c);
    assert_eq!(fresh.projects["p"].epoch, 2);
    assert!(fresh.projects["p"].generation != "g1" && fresh.projects["p"].generation != "g9");
    assert!(fresh.projects["p"].entries.is_empty(), "never usable");
    assert!(fresh.projects["p"].held.contains("n-old"));
    assert!(
        !fresh.projects["p"].tombstones.contains("n-old"),
        "not deleted"
    );
}

#[test]
fn merging_differing_bindings_requires_a_rebind() {
    let mut a = Index::empty();
    let mut b = Index::empty();
    let mut pa = project(1, "g");
    pa.server = Some(super::index::Binding {
        extra: Default::default(),
        digest: "d1".into(),
        display: "a".into(),
    });
    let mut pb = project(1, "g");
    pb.server = Some(super::index::Binding {
        extra: Default::default(),
        digest: "d2".into(),
        display: "b".into(),
    });
    a.projects.insert("p".into(), pa);
    b.projects.insert("p".into(), pb);
    assert!(merge(&a, &b).projects["p"].server_conflict);
}

fn record(state: LegacyState, op: &str, by: &str) -> LegacyRecord {
    LegacyRecord {
        extra: Default::default(),
        root: "/p/app".into(),
        round: 1,
        state,
        salt: "00".into(),
        tag: "t".into(),
        op: Some(op.into()),
        by_project: Some(by.into()),
        by_kind: Some("local".into()),
        ..Default::default()
    }
}

#[test]
fn merging_claim_and_delete_branches_is_a_conflict_never_a_choice() {
    for (x, y) in [
        (
            record(LegacyState::Claiming, "o1", "P"),
            record(LegacyState::Deleting, "o2", "Q"),
        ),
        (
            record(LegacyState::Migrated, "o1", "P"),
            record(LegacyState::Deleted, "o2", "Q"),
        ),
        (
            record(LegacyState::Claimed, "o1", "P"),
            record(LegacyState::Deleting, "o2", "Q"),
        ),
        (
            record(LegacyState::Claiming, "o1", "P"),
            record(LegacyState::Claiming, "o2", "Q"),
        ),
    ] {
        let merged = super::legacy::merge_records(&x, &y);
        assert_eq!(
            merged.state,
            LegacyState::Conflict,
            "{:?} / {:?}",
            x.state,
            y.state
        );
        assert_eq!(merged.candidates.len(), 2);
    }
    // Same operation further along: the later state wins.
    let merged = super::legacy::merge_records(
        &record(LegacyState::Claiming, "o1", "P"),
        &record(LegacyState::Migrated, "o1", "P"),
    );
    assert_eq!(merged.state, LegacyState::Migrated);
    // Different tags in the same round: a conflict.
    let mut other = record(LegacyState::Open, "o1", "P");
    other.tag = "different".into();
    assert_eq!(
        super::legacy::merge_records(&record(LegacyState::Open, "o1", "P"), &other).state,
        LegacyState::Conflict
    );
}

#[test]
fn a_merged_conflict_blocks_the_path_and_keeps_the_old_data() {
    let world = World::new("idx-legacy-conflict");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.legacy_status(&ident, &legacy).unwrap();
    runtime
        .index
        .transact(|index| {
            let record = index
                .legacy
                .values_mut()
                .next()
                .unwrap()
                .get_mut("a.py")
                .unwrap();
            let mut claim = record.clone();
            claim.state = LegacyState::Claiming;
            let mut delete = record.clone();
            delete.state = LegacyState::Deleting;
            *record = LegacyRecord {
                extra: Default::default(),
                state: LegacyState::Conflict,
                candidates: vec![claim, delete],
                ..record.clone()
            };
            Ok(())
        })
        .unwrap();
    assert_eq!(
        eval_with(&runtime, &local("a.py"), &legacy)
            .unwrap_err()
            .code,
        "legacy-conflict"
    );
    assert!(
        !runtime.legacy_check("/p/app", "a.py", "anything").unwrap(),
        "the page may not remove conflicted data"
    );
}
