//! Old shared settings: registration, explicit per-path decisions, verified claims, deletion,
//! cancellation, plain-text claims and their migration, concurrency between processes, conflicts.

use super::legacy::LegacyState;
use super::tests::support::*;
use super::tests::{A, B};
use super::*;
use std::sync::atomic::Ordering;

fn status(runtime: &Runtime, file: &FileRef, legacy: &LegacyIn) -> LegacyView {
    runtime
        .legacy_status(&runtime.ident(file).unwrap(), legacy)
        .unwrap()
        .unwrap()
}
fn begin(
    runtime: &Runtime,
    file: &FileRef,
    legacy: &LegacyIn,
    op: &str,
    op_id: &str,
    allow_local: bool,
) -> std::result::Result<LegacyView, Block> {
    let view = status(runtime, file, legacy);
    runtime.legacy_begin(
        &runtime.ident(file).unwrap(),
        legacy,
        op,
        view.round,
        &view.tag,
        op_id,
        allow_local,
    )
}
fn state(runtime: &Runtime, path: &str) -> LegacyState {
    runtime
        .index
        .transact(|index| {
            Ok(index
                .legacy
                .get(&legacy_root_key("/p/app"))
                .and_then(|records| records.get(path))
                .map(|record| record.state)
                .unwrap_or(LegacyState::Open))
        })
        .unwrap()
}

#[test]
fn registration_is_idempotent_and_never_overwrites_a_different_tag() {
    let world = World::new("lg-register");
    let runtime = world.process();
    let first = status(&runtime, &local("a.py"), &old(Some("--x"), Some(A)));
    let again = status(&runtime, &local("a.py"), &old(Some("--x"), Some(A)));
    assert_eq!(
        (first.round, &first.tag, &first.salt),
        (again.round, &again.tag, &again.salt)
    );
    let changed = status(&runtime, &local("a.py"), &old(Some("--x"), Some(B)));
    assert_eq!(
        changed.tag, first.tag,
        "a different view never replaces the stored tag"
    );
    assert_eq!(
        eval_with(&runtime, &local("a.py"), &old(Some("--x"), Some(B)))
            .unwrap_err()
            .code,
        "legacy-changed"
    );
}

#[test]
fn concurrent_registration_by_two_processes_makes_one_record() {
    let world = World::new("lg-register-race");
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let runtime = world.process();
            std::thread::spawn(move || status(&runtime, &local("a.py"), &old(None, Some(A))).salt)
        })
        .collect();
    let salts: BTreeSet<String> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(salts.len(), 1, "one record, one salt");
}

#[test]
fn undecided_old_settings_block_both_kinds_of_project_and_nothing_is_inferred() {
    let world = World::new("lg-unclaimed");
    let runtime = world.process();
    let legacy = old(Some("--v"), Some(A));
    assert_eq!(
        eval_with(&runtime, &local("a.py"), &legacy)
            .unwrap_err()
            .code,
        "legacy-unclaimed"
    );
    assert_eq!(
        eval_with(&runtime, &remote("a.py"), &legacy)
            .unwrap_err()
            .code,
        "legacy-unclaimed",
        "opening it first gives the local project nothing"
    );
}

#[test]
fn declining_is_per_project_and_per_path() {
    let world = World::new("lg-decline");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    let view = status(&runtime, &local("a.py"), &legacy);
    runtime
        .legacy_decline(
            &runtime.ident(&local("a.py")).unwrap(),
            &legacy,
            view.round,
            &view.tag,
        )
        .unwrap();
    assert_eq!(
        eval_with(&runtime, &local("a.py"), &legacy).unwrap(),
        ("none".into(), None),
        "runs without them, by decision"
    );
    assert_eq!(
        eval_with(&runtime, &remote("a.py"), &legacy)
            .unwrap_err()
            .code,
        "legacy-unclaimed",
        "the other project still decides"
    );
    let other_path = old(None, Some(B));
    assert_eq!(
        eval_with(&runtime, &local("b.py"), &other_path)
            .unwrap_err()
            .code,
        "legacy-unclaimed",
        "another path is unaffected"
    );
}

#[test]
fn a_claim_moves_the_variables_verified_then_the_page_finishes() {
    let world = World::new("lg-claim");
    let runtime = world.process();
    let legacy = old(Some("--v"), Some(A));
    let claimed = begin(&runtime, &local("a.py"), &legacy, "claim", "c1", false).unwrap();
    assert_eq!(claimed.state, "migrated");
    assert!(
        world.store.contains_text("first-marker"),
        "the credential holds them"
    );
    // Until the page removes the old copy, the credential is used (never the old text).
    let (state, text) = eval_with(&runtime, &local("a.py"), &legacy).unwrap();
    assert_eq!((state.as_str(), text.as_deref()), ("secure", Some(A)));
    assert!(runtime.legacy_check("/p/app", "a.py", "c1").unwrap());
    assert!(!runtime
        .legacy_check("/p/app", "a.py", "someone-else")
        .unwrap());
    assert_eq!(
        runtime.legacy_finish("/p/app", "a.py", "c1").unwrap(),
        "claimed"
    );
    assert_eq!(
        eval_with(&runtime, &local("a.py"), &old(None, None))
            .unwrap()
            .1
            .as_deref(),
        Some(A)
    );
    // The other project kind sees it was settled elsewhere, once.
    assert_eq!(
        eval_with(&runtime, &remote("a.py"), &old(None, None))
            .unwrap_err()
            .code,
        "legacy-settled-elsewhere"
    );
    runtime
        .legacy_acknowledge(&runtime.ident(&remote("a.py")).unwrap(), "/p/app")
        .unwrap();
    assert_eq!(
        eval_with(&runtime, &remote("a.py"), &old(None, None))
            .unwrap()
            .0,
        "none"
    );
}

#[test]
fn a_claim_is_refused_when_the_project_already_has_variables_for_the_file() {
    let world = World::new("lg-claim-has");
    let runtime = world.process();
    save(&runtime, &local("a.py"), B);
    assert_eq!(
        begin(
            &runtime,
            &local("a.py"),
            &old(None, Some(A)),
            "claim",
            "c1",
            false
        )
        .unwrap_err()
        .code,
        "legacy-claim-has-variables"
    );
    assert_eq!(state(&runtime, "a.py"), LegacyState::Open);
}

#[test]
fn a_claim_with_the_store_unavailable_reopens_or_with_consent_stays_plain_text() {
    let world = World::new("lg-claim-local");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    let refused = begin(&runtime, &local("a.py"), &legacy, "claim", "c1", false).unwrap_err();
    assert_eq!(refused.code, "unavailable");
    assert_eq!(refused.detail.unwrap()["localPossible"], true);
    assert_eq!(
        state(&runtime, "a.py"),
        LegacyState::Open,
        "back to open, a new round"
    );
    let view = begin(&runtime, &local("a.py"), &legacy, "claim", "c2", true).unwrap();
    assert_eq!(view.state, "claimed-local");
    let (source, text) = eval_with(&runtime, &local("a.py"), &legacy).unwrap();
    assert_eq!(
        (source.as_str(), text.as_deref()),
        ("claimed-local", Some(A))
    );
    assert_eq!(
        eval_with(&runtime, &remote("a.py"), &legacy)
            .unwrap_err()
            .code,
        "legacy-settled-elsewhere"
    );
    // The store comes back: the next use moves it, verified.
    *world.store.fail_set.lock().unwrap() = None;
    let (source, _) = eval_with(&runtime, &local("a.py"), &legacy).unwrap();
    assert_eq!(source, "secure");
    assert_eq!(state(&runtime, "a.py"), LegacyState::Migrated);
}

#[test]
fn an_interrupted_plain_text_migration_resumes_or_falls_back_to_the_verified_plain_text() {
    let world = World::new("lg-migrate-crash");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    begin(&runtime, &local("a.py"), &legacy, "claim", "c1", true).unwrap();
    *world.store.fail_set.lock().unwrap() = None;
    // The write happened but the answer was lost: the next use finds it and commits.
    world.store.lose_after_set.store(true, Ordering::SeqCst);
    let (source, _) = eval_with(&runtime, &local("a.py"), &legacy).unwrap();
    assert_eq!(source, "claimed-local", "the lost answer isn't trusted");
    let (source, text) = eval_with(&runtime, &local("a.py"), &legacy).unwrap();
    assert_eq!((source.as_str(), text.as_deref()), ("secure", Some(A)));
}

#[test]
fn changed_data_under_a_plain_text_claim_blocks_and_needs_an_explicit_new_round() {
    let world = World::new("lg-claimed-changed");
    let runtime = world.process();
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    begin(
        &runtime,
        &local("a.py"),
        &old(None, Some(A)),
        "claim",
        "c1",
        true,
    )
    .unwrap();
    assert_eq!(
        eval_with(&runtime, &local("a.py"), &old(None, Some(B)))
            .unwrap_err()
            .code,
        "legacy-changed"
    );
    let view = status(&runtime, &local("a.py"), &old(None, Some(A)));
    let ident = runtime.ident(&local("a.py")).unwrap();
    assert_eq!(
        runtime
            .legacy_reregister(&ident, &old(None, Some(B)), "stale")
            .unwrap_err()
            .code,
        "legacy-reregister-not-allowed"
    );
    let fresh = runtime
        .legacy_reregister(&ident, &old(None, Some(B)), &view.tag)
        .unwrap();
    assert_eq!(
        (fresh.state.as_str(), fresh.round),
        ("open", view.round + 1)
    );
    assert_ne!(fresh.salt, view.salt, "a new round has a new salt");
    assert_eq!(
        eval_with(&runtime, &local("a.py"), &old(None, Some(B)))
            .unwrap_err()
            .code,
        "legacy-unclaimed",
        "every project is asked again"
    );
}

#[test]
fn a_delete_removes_only_after_the_record_and_others_see_it_settled() {
    let world = World::new("lg-delete");
    let runtime = world.process();
    let legacy = old(Some("--v"), Some(A));
    let view = begin(&runtime, &remote("a.py"), &legacy, "delete", "d1", false).unwrap();
    assert_eq!(view.state, "deleting");
    assert_eq!(
        eval_with(&runtime, &local("a.py"), &legacy)
            .unwrap_err()
            .code,
        "legacy-in-progress",
        "another project sees it in progress"
    );
    assert!(runtime.legacy_check("/p/app", "a.py", "d1").unwrap());
    assert_eq!(
        runtime.legacy_finish("/p/app", "a.py", "d1").unwrap(),
        "deleted"
    );
    assert_eq!(
        eval_with(&runtime, &local("a.py"), &old(None, None))
            .unwrap_err()
            .code,
        "legacy-settled-elsewhere"
    );
    // A resurrected copy (same data) is reported for removal, never used.
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.legacy_acknowledge(&ident, "/p/app").unwrap();
    let (state, text) = eval_with(&runtime, &local("a.py"), &legacy).unwrap();
    assert_eq!((state.as_str(), text), ("none", None));
}

#[test]
fn cancelling_an_unfinished_claim_tombstones_only_its_own_credential() {
    let world = World::new("lg-cancel");
    let runtime = world.process();
    save(
        &runtime,
        &FileRef {
            root: "/p/neighbour".into(),
            host_id: None,
            path: "a.py".into(),
        },
        "N=neighbour-marker",
    );
    let legacy = old(None, Some(A));
    let view = status(&runtime, &local("a.py"), &legacy);
    let ident = runtime.ident(&local("a.py")).unwrap();
    // A claim interrupted after its credential write, before `migrated`.
    runtime
        .index
        .transact(|index| {
            let generation = Runtime::project(index, &ident).generation.clone();
            let name = ident.name(&generation);
            Runtime::project(index, &ident)
                .entries
                .insert(name.clone(), Entry::new(EntryState::Pending, 1, "a.py"));
            let record = index
                .legacy
                .get_mut(&legacy_root_key("/p/app"))
                .unwrap()
                .get_mut("a.py")
                .unwrap();
            record.state = LegacyState::Claiming;
            record.op = Some("c1".into());
            record.by_project = Some(ident.project.clone());
            record.target = Some(super::legacy::Target {
                extra: Default::default(),
                project: ident.project.clone(),
                generation,
                name: name.clone(),
            });
            Ok(())
        })
        .unwrap();
    let name = name_of(&runtime, &local("a.py"));
    world
        .store
        .put_raw(&name, encode_stored(1, "w-test", A).as_str());
    assert_eq!(
        eval_with(&runtime, &remote("a.py"), &legacy)
            .unwrap_err()
            .code,
        "legacy-in-progress"
    );
    assert_eq!(
        runtime
            .legacy_cancel(
                &runtime.ident(&remote("a.py")).unwrap(),
                &old(None, Some(B))
            )
            .unwrap_err()
            .code,
        "legacy-cancel-not-allowed",
        "only while the data is unchanged"
    );
    let reopened = runtime
        .legacy_cancel(&runtime.ident(&remote("a.py")).unwrap(), &legacy)
        .unwrap();
    assert_eq!(
        (reopened.state.as_str(), reopened.round),
        ("open", view.round + 1)
    );
    runtime.sweep();
    assert!(
        !world.store.contains_text("first-marker"),
        "the partial credential is deleted"
    );
    assert!(
        world.store.contains_text("neighbour-marker"),
        "nothing else is touched"
    );
}

#[test]
fn simultaneous_claims_and_claim_against_delete_have_exactly_one_winner() {
    for second_op in ["claim", "delete"] {
        let world = World::new("lg-race");
        let legacy = old(None, Some(A));
        let setup = world.process();
        let view = status(&setup, &local("a.py"), &legacy);
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for (file, op) in [(local("a.py"), "claim"), (remote("a.py"), second_op)] {
            let runtime = world.process();
            let barrier = barrier.clone();
            let legacy = legacy.clone();
            let (round, tag) = (view.round, view.tag.clone());
            handles.push(std::thread::spawn(move || {
                let ident = runtime.ident(&file).unwrap();
                barrier.wait();
                runtime
                    .legacy_begin(
                        &ident,
                        &legacy,
                        op,
                        round,
                        &tag,
                        &format!("{op}-{}", ident.kind()),
                        false,
                    )
                    .is_ok()
            }));
        }
        let wins: usize = handles
            .into_iter()
            .map(|handle| handle.join().unwrap() as usize)
            .sum();
        assert_eq!(wins, 1, "{second_op}: exactly one operation wins");
    }
}

#[test]
fn a_stale_round_or_changed_data_is_refused() {
    let world = World::new("lg-stale");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    let view = status(&runtime, &local("a.py"), &legacy);
    let ident = runtime.ident(&local("a.py")).unwrap();
    assert_eq!(
        runtime
            .legacy_begin(
                &ident,
                &legacy,
                "claim",
                view.round + 1,
                &view.tag,
                "c",
                false
            )
            .unwrap_err()
            .code,
        "legacy-changed"
    );
    assert_eq!(
        runtime
            .legacy_begin(
                &ident,
                &old(None, Some(B)),
                "claim",
                view.round,
                &view.tag,
                "c",
                false
            )
            .unwrap_err()
            .code,
        "legacy-changed"
    );
}

#[test]
fn every_path_is_independent() {
    let world = World::new("lg-paths");
    let runtime = world.process();
    let a = old(None, Some(A));
    let b = old(None, Some(B));
    begin(&runtime, &local("a.py"), &a, "claim", "c1", false).unwrap();
    begin(&runtime, &local("b.py"), &b, "delete", "d1", false).unwrap();
    assert_eq!(state(&runtime, "a.py"), LegacyState::Migrated);
    assert_eq!(state(&runtime, "b.py"), LegacyState::Deleting);
    assert_eq!(state(&runtime, "c.py"), LegacyState::Open);
}

#[test]
fn forgetting_the_owner_of_a_plain_text_claim_makes_it_unadoptable_until_deleted() {
    let world = World::new("lg-forget-local");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    begin(&runtime, &local("a.py"), &legacy, "claim", "c1", true).unwrap();
    runtime
        .forget_request(&super::tests::fa("f1", "remove"))
        .unwrap();
    runtime
        .forget_isolate(&super::tests::fa("f1", "remove"))
        .unwrap();
    assert_eq!(state(&runtime, "a.py"), LegacyState::ForgottenLocal);
    assert_eq!(
        eval_with(&runtime, &remote("a.py"), &legacy)
            .unwrap_err()
            .code,
        "legacy-forgotten",
        "nobody can adopt it"
    );
    let status = runtime.forget_status(&[]).unwrap();
    assert_eq!(status["forgottenLegacy"][0]["path"], "a.py");
    assert!(
        runtime.legacy_check("/p/app", "a.py", "f1").unwrap(),
        "the page may remove it"
    );
    assert_eq!(
        runtime.legacy_finish("/p/app", "a.py", "f1").unwrap(),
        "deleted"
    );
    let ident = runtime.ident(&remote("a.py")).unwrap();
    assert_eq!(
        runtime
            .legacy_reregister(&ident, &legacy, "x")
            .unwrap_err()
            .code,
        "legacy-reregister-not-allowed"
    );
}

#[test]
fn a_conflict_is_resolved_only_by_an_explicit_safe_choice() {
    let world = World::new("lg-resolve");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.legacy_status(&ident, &legacy).unwrap();
    let make_conflict = |runtime: &Runtime| {
        runtime
            .index
            .transact(|index| {
                let record = index
                    .legacy
                    .get_mut(&legacy_root_key("/p/app"))
                    .unwrap()
                    .get_mut("a.py")
                    .unwrap();
                let mut claim = record.clone();
                claim.state = LegacyState::Claiming;
                claim.op = Some("c".into());
                claim.by_project = Some(ident.project.clone());
                let mut delete = record.clone();
                delete.state = LegacyState::Deleting;
                delete.op = Some("d".into());
                delete.by_project = Some("someone".into());
                *record = super::legacy::LegacyRecord {
                    state: LegacyState::Conflict,
                    candidates: vec![claim, delete],
                    ..record.clone()
                };
                Ok(())
            })
            .unwrap()
    };
    make_conflict(&runtime);
    assert_eq!(
        runtime
            .legacy_resolve(&ident, &legacy, "keep-claimed", "x")
            .unwrap_err()
            .code,
        "legacy-resolve-not-allowed",
        "not while the data is there"
    );
    assert_eq!(
        runtime
            .legacy_resolve(&ident, &legacy, "cancel-both", "x")
            .unwrap()
            .state,
        "open"
    );
    make_conflict(&runtime);
    assert_eq!(
        runtime
            .legacy_resolve(&ident, &old(None, None), "cancel-both", "x")
            .unwrap_err()
            .code,
        "legacy-resolve-not-allowed",
        "not once the data is gone"
    );
    assert_eq!(
        runtime
            .legacy_resolve(&ident, &old(None, None), "treat-deleted", "x")
            .unwrap()
            .state,
        "deleted"
    );
}

#[test]
fn the_record_shown_by_a_blocked_evaluation_is_the_one_a_claim_must_match() {
    let world = World::new("lg-blocked-view");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    let ident = runtime.ident(&local("a.py")).unwrap();
    // The dialog's view comes from the blocked evaluation (legacy-unclaimed), not from a status call.
    let block = runtime.evaluate(&ident, Some(&legacy)).err().unwrap();
    assert_eq!(block.code, "legacy-unclaimed");
    let shown = block.detail.unwrap();
    let again = runtime
        .evaluate(&ident, Some(&legacy))
        .err()
        .unwrap()
        .detail
        .unwrap();
    assert_eq!(
        shown["tag"], again["tag"],
        "the same record every time (registered durably)"
    );
    let view = runtime
        .legacy_begin(
            &ident,
            &legacy,
            "claim",
            shown["round"].as_u64().unwrap(),
            shown["tag"].as_str().unwrap(),
            "c1",
            false,
        )
        .unwrap();
    assert_eq!(view.state, "migrated");
}
