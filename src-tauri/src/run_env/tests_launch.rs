//! Launch tickets and permits: binding, freshness, expiry, single use, eviction, release, the
//! cross-process ordering against a forget's first durable step, zeroing, Docker identity, the
//! shared tag vectors, and positive static checks of every launch and spawn path.

use super::launch::{self, Actual, LaunchRequest, Op, ProfileMode};
use super::legacy::LegacyState;
use super::secret::observer;
use super::tests::support::*;
use super::tests::{A, B};
use super::*;
use std::time::Duration;

fn request(kind: &str, target: &str) -> LaunchRequest {
    LaunchRequest {
        kind: kind.into(),
        target: target.into(),
        memory: false,
    }
}
fn resolve(
    runtime: &Arc<Runtime>,
    file: &FileRef,
    kind: &str,
    target: &str,
    legacy: Option<&LegacyIn>,
) -> launch::Resolved {
    launch::resolve(runtime, file, &request(kind, target), legacy)
}
fn token(resolved: &launch::Resolved) -> String {
    resolved
        .token
        .clone()
        .unwrap_or_else(|| panic!("expected a ticket, got {:?}", resolved.block))
}
fn redeem(
    runtime: &Arc<Runtime>,
    token: &str,
    proof: Option<&str>,
    file: &FileRef,
    op: Op,
    target: &str,
) -> std::result::Result<launch::LaunchPermit, Block> {
    launch::redeem(runtime, token, proof, Actual { file, op, target })
}
fn spawned(
    permit: &launch::LaunchPermit,
    count: &std::sync::atomic::AtomicUsize,
) -> std::result::Result<(), Block> {
    permit.spawn(|| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    })
}

#[test]
fn a_ticket_redeems_once_for_exactly_its_launch() {
    let world = World::new("tk-basic");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let resolved = resolve(&runtime, &local("a.py"), "run", "local", None);
    assert_eq!(resolved.state, "secure");
    assert!(resolved.proof_salt.is_none(), "no proof for a credential");
    let token = token(&resolved);
    let permit = redeem(&runtime, &token, None, &local("a.py"), Op::Run, "local").unwrap();
    assert_eq!((permit.text(), permit.dotenv()), (A, true));
    assert!(!format!("{permit:?}").contains("marker"));
    assert_eq!(
        redeem(&runtime, &token, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "ticket-missing",
        "single use"
    );
}

#[test]
fn every_launch_needs_a_ticket_even_without_variables() {
    let world = World::new("tk-none");
    let runtime = world.process();
    let resolved = resolve(&runtime, &local("a.py"), "run", "local", None);
    assert_eq!(resolved.state, "none");
    let permit = redeem(
        &runtime,
        &token(&resolved),
        None,
        &local("a.py"),
        Op::Run,
        "local",
    )
    .unwrap();
    assert_eq!(permit.text(), "");
    for forged in ["", "zz", "00", &format!("00{}", "ab".repeat(32))] {
        assert_eq!(
            redeem(&runtime, forged, None, &local("a.py"), Op::Run, "local")
                .unwrap_err()
                .code,
            "ticket-missing",
            "{forged:?}"
        );
    }
}

#[test]
fn a_ticket_for_another_file_project_operation_or_target_is_refused_and_consumed() {
    let world = World::new("tk-binding");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let other_project = FileRef {
        root: "/p/other".into(),
        host_id: None,
        path: "a.py".into(),
    };
    let cases: Vec<(FileRef, Op, &str)> = vec![
        (local("b.py"), Op::Run, "local"),
        (other_project, Op::Run, "local"),
        (local("a.py"), Op::Build, "local"),
        (local("a.py"), Op::Debug(launch::Debugger::Python), "local"),
        (local("a.py"), Op::Profile(ProfileMode::Cpu), "local"),
        (local("a.py"), Op::Run, "container"),
        (remote("a.py"), Op::Run, "ssh"),
    ];
    for (file, op, target) in cases {
        let tag = observer::fresh_tag();
        let token = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
        let refused = redeem(&runtime, &token, None, &file, op, target).unwrap_err();
        assert!(
            matches!(refused.code, "binding-mismatch" | "container-unknown"),
            "{op:?} {target}: {}",
            refused.code
        );
        assert_eq!(
            redeem(&runtime, &token, None, &local("a.py"), Op::Run, "local")
                .unwrap_err()
                .code,
            "ticket-missing",
            "consumed by the failed attempt"
        );
        for label in [
            "ticket.nonce",
            "ticket.digest",
            "ticket.stamp",
            "ticket.text",
        ] {
            assert!(
                observer::zeroed(tag, label),
                "{label} zeroed after a refusal ({op:?})"
            );
        }
        observer::set_tag(0);
    }
}

#[test]
fn debugger_and_profile_mode_are_bound() {
    let world = World::new("tk-op");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let memory = LaunchRequest {
        kind: "profile".into(),
        target: "local".into(),
        memory: true,
    };
    let ticket = token(&launch::resolve(&runtime, &local("a.py"), &memory, None));
    assert_eq!(
        redeem(
            &runtime,
            &ticket,
            None,
            &local("a.py"),
            Op::Profile(ProfileMode::Cpu),
            "local"
        )
        .unwrap_err()
        .code,
        "binding-mismatch"
    );
    let ticket = token(&launch::resolve(&runtime, &local("a.py"), &memory, None));
    assert!(redeem(
        &runtime,
        &ticket,
        None,
        &local("a.py"),
        Op::Profile(ProfileMode::Memory),
        "local"
    )
    .is_ok());
    let java = token(&resolve(
        &runtime,
        &local("Main.java"),
        "debug",
        "local",
        None,
    ));
    assert_eq!(
        redeem(
            &runtime,
            &java,
            None,
            &local("Main.java"),
            Op::Debug(launch::Debugger::Python),
            "local"
        )
        .unwrap_err()
        .code,
        "binding-mismatch"
    );
    for (file, kind, target) in [
        (local("notes.txt"), "debug", "local"),
        (local("app.js"), "profile", "local"),
        (local("a.py"), "build", "container"),
        (local("a.py"), "fly", "local"),
    ] {
        assert_eq!(
            resolve(&runtime, &file, kind, target, None).state,
            "unsupported-launch",
            "{kind} {target}"
        );
    }
}

#[test]
fn the_dotenv_setting_is_read_from_rust_and_rechecked_at_redemption() {
    let world = World::new("tk-dotenv");
    let runtime = world.process();
    *world.probes.dotenv.lock().unwrap() = Some(Ok(false));
    let token = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    *world.probes.dotenv.lock().unwrap() = Some(Ok(true));
    assert_eq!(
        redeem(&runtime, &token, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "settings-changed"
    );
    *world.probes.dotenv.lock().unwrap() = Some(Err(Block::new("settings-invalid")));
    assert_eq!(
        resolve(&runtime, &local("a.py"), "run", "local", None).state,
        "settings-invalid"
    );
}

fn docker(container: &str, context: &str) -> dest::DockerIdentity {
    dest::DockerIdentity {
        binary: "/usr/bin/docker".into(),
        pin: vec!["--context".into(), context.into()],
        user_engine: "E1".into(),
        pinned_engine: "E1".into(),
        meta_digest: "m".into(),
        container: container.into(),
        exec_user: None,
        workspace: "/w".into(),
    }
}

#[test]
fn container_and_ssh_tickets_are_bound_to_the_daemon_and_the_destination() {
    let world = World::new("tk-target");
    let runtime = world.process();
    *world.probes.docker.lock().unwrap() = Some(Ok(docker("c1", "default")));
    let ticket = token(&resolve(&runtime, &local("a.py"), "run", "container", None));
    *world.probes.docker.lock().unwrap() = Some(Ok(docker("c1", "remote-ctx")));
    assert_eq!(
        redeem(
            &runtime,
            &ticket,
            None,
            &local("a.py"),
            Op::Run,
            "container"
        )
        .unwrap_err()
        .code,
        "binding-mismatch",
        "same container id, another context"
    );
    let ticket = token(&resolve(&runtime, &local("a.py"), "run", "container", None));
    *world.probes.docker.lock().unwrap() = Some(Ok(dest::DockerIdentity {
        pinned_engine: "E2".into(),
        user_engine: "E2".into(),
        ..docker("c1", "remote-ctx")
    }));
    assert_eq!(
        redeem(
            &runtime,
            &ticket,
            None,
            &local("a.py"),
            Op::Run,
            "container"
        )
        .unwrap_err()
        .code,
        "binding-mismatch",
        "another daemon behind the same endpoint"
    );
    *world.probes.docker.lock().unwrap() = Some(Err(Block::new("container-unknown")));
    assert_eq!(
        resolve(&runtime, &local("a.py"), "run", "container", None).state,
        "container-unknown"
    );
    // SSH.
    let ticket = token(&resolve(&runtime, &remote("a.py"), "run", "ssh", None));
    world
        .probes
        .destinations
        .lock()
        .unwrap()
        .insert("h1".into(), destination("alice", "db1.example", 2200));
    assert_eq!(
        redeem(&runtime, &ticket, None, &remote("a.py"), Op::Run, "ssh")
            .unwrap_err()
            .code,
        "binding-mismatch",
        "the saved host's port changed"
    );
}

#[test]
fn a_credential_changed_deleted_or_unreadable_after_resolution_is_refused() {
    let world = World::new("tk-fresh");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let name = name_of(&runtime, &local("a.py"));
    let original = world.store.raw(&name).unwrap();
    let ticket = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    world
        .store
        .put_raw(&name, encode_stored(1, "w-test", B).as_str());
    assert_eq!(
        redeem(&runtime, &ticket, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "credential-changed"
    );
    world.store.put_raw(&name, &original);
    let ticket = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    world.store.map.lock().unwrap().clear();
    assert_eq!(
        redeem(&runtime, &ticket, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "credential-changed"
    );
    world.store.put_raw(&name, &original);
    let ticket = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    *world.store.fail_get.lock().unwrap() = Some(StoreError::Unavailable(REASON_LOCKED));
    assert_eq!(
        redeem(&runtime, &ticket, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "credential-changed"
    );
    *world.store.fail_get.lock().unwrap() = None;
    let ticket = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    world.store.ambiguous.lock().unwrap().insert(name.clone());
    assert_eq!(
        redeem(&runtime, &ticket, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "credential-changed"
    );
}

#[test]
fn a_session_value_replaced_after_resolution_is_refused() {
    let world = World::new("tk-session");
    let runtime = world.process();
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    save(&runtime, &local("a.py"), A);
    let ticket = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    save(&runtime, &local("a.py"), B);
    let refused = redeem(&runtime, &ticket, None, &local("a.py"), Op::Run, "local").unwrap_err();
    assert!(matches!(refused.code, "credential-changed" | "stale-state"));
}

fn claimed_local(world: &World, runtime: &Arc<Runtime>, legacy: &LegacyIn) {
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    let ident = runtime.ident(&local("a.py")).unwrap();
    let view = runtime.legacy_status(&ident, legacy).unwrap().unwrap();
    runtime
        .legacy_begin(&ident, legacy, "claim", view.round, &view.tag, "c1", true)
        .unwrap();
}

#[test]
fn plain_text_launches_need_a_matching_proof_and_nothing_else_accepts_one() {
    let world = World::new("tk-proof");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    claimed_local(&world, &runtime, &legacy);
    let resolved = resolve(&runtime, &local("a.py"), "run", "local", Some(&legacy));
    assert_eq!(resolved.state, "claimed-local");
    let salt = resolved.proof_salt.clone().unwrap();
    let good = legacy::tag(&salt, None, Some(A));
    let permit = redeem(
        &runtime,
        &token(&resolved),
        Some(&good),
        &local("a.py"),
        Op::Run,
        "local",
    )
    .unwrap();
    assert_eq!(permit.text(), A, "unchanged old value");
    let changed = legacy::tag(&salt, None, Some(B));
    let ticket = token(&resolve(
        &runtime,
        &local("a.py"),
        "run",
        "local",
        Some(&legacy),
    ));
    assert_eq!(
        redeem(
            &runtime,
            &ticket,
            Some(&changed),
            &local("a.py"),
            Op::Run,
            "local"
        )
        .unwrap_err()
        .code,
        "credential-changed",
        "changed old value"
    );
    let gone = legacy::tag(&salt, None, None);
    let ticket = token(&resolve(
        &runtime,
        &local("a.py"),
        "run",
        "local",
        Some(&legacy),
    ));
    assert_eq!(
        redeem(
            &runtime,
            &ticket,
            Some(&gone),
            &local("a.py"),
            Op::Run,
            "local"
        )
        .unwrap_err()
        .code,
        "credential-changed",
        "removed old value"
    );
    let ticket = token(&resolve(
        &runtime,
        &local("a.py"),
        "run",
        "local",
        Some(&legacy),
    ));
    assert_eq!(
        redeem(&runtime, &ticket, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "legacy-proof-missing"
    );
    *world.store.fail_set.lock().unwrap() = None;
    save(&runtime, &local("b.py"), B);
    let ticket = token(&resolve(&runtime, &local("b.py"), "run", "local", None));
    assert_eq!(
        redeem(
            &runtime,
            &ticket,
            Some(&good),
            &local("b.py"),
            Op::Run,
            "local"
        )
        .unwrap_err()
        .code,
        "legacy-proof-unexpected"
    );
}

#[test]
fn a_record_changed_by_another_process_after_resolution_refuses_the_plain_text_launch() {
    let world = World::new("tk-proof-record");
    let a = world.process();
    let b = world.process();
    let legacy = old(None, Some(A));
    claimed_local(&world, &b, &legacy);
    let resolved = resolve(&b, &local("a.py"), "run", "local", Some(&legacy));
    let proof = legacy::tag(resolved.proof_salt.as_deref().unwrap(), None, Some(A));
    // Process A (the same project) deletes the path meanwhile.
    let ident = a.ident(&local("a.py")).unwrap();
    a.index
        .transact(|index| {
            let record = index
                .legacy
                .get_mut(&legacy_root_key("/p/app"))
                .unwrap()
                .get_mut("a.py")
                .unwrap();
            record.state = LegacyState::Deleting;
            record.op = Some("d1".into());
            record.by_project = Some(ident.project.clone());
            Ok(())
        })
        .unwrap();
    let refused = redeem(
        &b,
        &token(&resolved),
        Some(&proof),
        &local("a.py"),
        Op::Run,
        "local",
    )
    .unwrap_err();
    assert!(
        matches!(refused.code, "stale-state" | "credential-changed"),
        "{}",
        refused.code
    );
}

#[test]
fn a_stale_old_value_never_overrides_a_newer_credential() {
    let world = World::new("tk-stale-old");
    let runtime = world.process();
    let legacy = old(None, Some(A));
    let ident = runtime.ident(&local("a.py")).unwrap();
    let view = runtime.legacy_status(&ident, &legacy).unwrap().unwrap();
    runtime
        .legacy_begin(&ident, &legacy, "claim", view.round, &view.tag, "c1", false)
        .unwrap();
    runtime.legacy_finish("/p/app", "a.py", "c1").unwrap();
    runtime.save(&ident, Some(&legacy), B, 1, None).unwrap();
    // The page still has the old copy (resurrected); the credential is used.
    let resolved = resolve(&runtime, &local("a.py"), "run", "local", Some(&legacy));
    assert_eq!(resolved.state, "secure");
    let permit = redeem(
        &runtime,
        &token(&resolved),
        None,
        &local("a.py"),
        Op::Run,
        "local",
    )
    .unwrap();
    assert_eq!(permit.text(), B);
}

#[test]
fn a_launch_cannot_proceed_through_a_migration_transition() {
    let world = World::new("tk-migration");
    let a = world.process();
    let b = world.process();
    let legacy = old(None, Some(A));
    claimed_local(&world, &a, &legacy);
    // The claim starts a background cleanup pass in process A; B waits only for its own, so wait
    // for A's here, or B can meet A's short sweep reservation (`cleanup-in-progress`).
    a.maintenance_idle(Duration::from_secs(5));
    let resolved = resolve(&b, &local("a.py"), "run", "local", Some(&legacy));
    assert_eq!(resolved.state, "claimed-local");
    let proof = legacy::tag(resolved.proof_salt.as_deref().unwrap(), None, Some(A));
    *world.store.fail_set.lock().unwrap() = None;
    assert_eq!(
        resolve(&a, &local("a.py"), "run", "local", Some(&legacy)).state,
        "secure",
        "process A moved it into the store"
    );
    let refused = redeem(
        &b,
        &token(&resolved),
        Some(&proof),
        &local("a.py"),
        Op::Run,
        "local",
    )
    .unwrap_err();
    assert_eq!(refused.code, "stale-state");
    assert_eq!(
        resolve(&b, &local("a.py"), "run", "local", Some(&legacy)).state,
        "secure"
    );
}

#[test]
fn tickets_expire_and_the_sweep_zeroes_them() {
    let world = World::new("tk-expiry");
    let runtime = world.process();
    let tag = observer::fresh_tag();
    save(&runtime, &local("a.py"), A);
    let ticket = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    world.advance(Duration::from_secs(16));
    assert_eq!(
        redeem(&runtime, &ticket, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "ticket-expired"
    );
    resolve(&runtime, &local("a.py"), "run", "local", None);
    world.advance(Duration::from_secs(16));
    assert_eq!(runtime.tickets.expire(runtime.clock.now()), 0);
    assert!(observer::zeroed(tag, "ticket.text") && observer::zeroed(tag, "ticket.nonce"));
    observer::set_tag(0);
}

#[test]
fn concurrent_redemptions_of_one_ticket_have_exactly_one_winner() {
    let world = World::new("tk-race");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ticket = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (runtime, ticket, barrier) = (runtime.clone(), ticket.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                redeem(&runtime, &ticket, None, &local("a.py"), Op::Run, "local").is_ok()
            })
        })
        .collect();
    assert_eq!(
        handles
            .into_iter()
            .filter(|_| true)
            .map(|handle| handle.join().unwrap() as usize)
            .sum::<usize>(),
        1
    );
}

#[test]
fn an_evicted_ticket_fails_visibly_and_a_fresh_resolution_works() {
    let world = World::new("tk-evict");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let first = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    for _ in 0..launch::SLOTS {
        world.advance(Duration::from_millis(1));
        resolve(&runtime, &local("a.py"), "run", "local", None);
    }
    assert_eq!(runtime.tickets.occupied(), launch::SLOTS);
    assert_eq!(
        redeem(&runtime, &first, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "ticket-missing"
    );
    let fresh = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    assert_eq!(
        redeem(&runtime, &fresh, None, &local("a.py"), Op::Run, "local")
            .unwrap()
            .text(),
        A
    );
}

#[test]
fn releasing_a_project_keeps_other_projects_tickets_and_exit_clears_all() {
    let world = World::new("tk-release");
    let runtime = world.process();
    let other = FileRef {
        root: "/p/other".into(),
        host_id: None,
        path: "a.py".into(),
    };
    let mine = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    let theirs = token(&resolve(&runtime, &other, "run", "local", None));
    runtime.tickets.release(&project_key("/p/app", "local"));
    assert_eq!(
        redeem(&runtime, &mine, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "ticket-missing"
    );
    assert!(
        redeem(&runtime, &theirs, None, &other, Op::Run, "local").is_ok(),
        "another project's ticket survives"
    );
    resolve(&runtime, &other, "run", "local", None);
    runtime.tickets.clear();
    assert_eq!(runtime.tickets.occupied(), 0);
}

#[test]
fn permit_redeemed_in_b_is_refused_and_zeroed_after_a_commits_r1() {
    let world = World::new("tk-permit-r1");
    let a = world.process();
    let b = world.process();
    save(&b, &local("a.py"), A);
    let tag = observer::fresh_tag();
    let spawns = std::sync::atomic::AtomicUsize::new(0);
    // 1. B resolves and redeems; it holds the permit (no spawn yet).
    let ticket = token(&resolve(&b, &local("a.py"), "run", "local", None));
    let permit = redeem(&b, &ticket, None, &local("a.py"), Op::Run, "local").unwrap();
    // 2. A commits R-1.
    assert_eq!(
        super::tests::vs(
            &a.forget_request(&super::tests::fa("op1", "delete"))
                .unwrap()
        )
        .1,
        Some("requested")
    );
    // 3. B tries to spawn.
    let refused = spawned(&permit, &spawns).unwrap_err();
    assert_eq!(refused.code, "forget-pending");
    assert_eq!(
        spawns.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no child started"
    );
    // The worker drops the permit on refusal (Job::spawn_child takes it out of its slot).
    drop(permit);
    for label in [
        "permit.text",
        "permit.stamp",
        "ticket.nonce",
        "ticket.digest",
        "ticket.stamp",
        "ticket.text",
    ] {
        assert!(observer::zeroed(tag, label), "{label}");
    }
    assert_eq!(
        redeem(&b, &ticket, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "ticket-missing"
    );
    observer::set_tag(0);

    // Control: B spawns before A's R-1.
    let world = World::new("tk-permit-control");
    let a = world.process();
    let b = world.process();
    save(&b, &local("a.py"), A);
    let tag = observer::fresh_tag();
    let spawns = std::sync::atomic::AtomicUsize::new(0);
    let permit = redeem(
        &b,
        &token(&resolve(&b, &local("a.py"), "run", "local", None)),
        None,
        &local("a.py"),
        Op::Run,
        "local",
    )
    .unwrap();
    spawned(&permit, &spawns).unwrap();
    drop(permit);
    assert_eq!(spawns.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(observer::zeroed(tag, "permit.text"));
    assert_eq!(
        super::tests::vs(
            &a.forget_request(&super::tests::fa("op1", "delete"))
                .unwrap()
        )
        .1,
        Some("requested")
    );
    observer::set_tag(0);
}

#[test]
fn every_interleaving_of_two_launches_and_a_forget_obeys_the_lock_order() {
    // Events: resolve (R), redeem (D), spawn (S) for two launches; F = A's R-1. A spawn ordered
    // before F runs; every step after F is refused.
    for f_at in 0..=6 {
        let world = World::new("tk-interleave");
        let a = world.process();
        let b = world.process();
        save(&b, &local("a.py"), A);
        let spawns = std::sync::atomic::AtomicUsize::new(0);
        let mut tickets: Vec<Option<String>> = vec![None, None];
        let mut permits: Vec<Option<launch::LaunchPermit>> = vec![None, None];
        let mut spawned_before = 0;
        let mut forgot = false;
        let steps = [(0, 'R'), (1, 'R'), (0, 'D'), (1, 'D'), (0, 'S'), (1, 'S')];
        for (index, (launch_no, step)) in steps.iter().enumerate() {
            if index == f_at {
                a.forget_request(&super::tests::fa("op", "delete")).unwrap();
                forgot = true;
            }
            match step {
                'R' => {
                    let resolved = resolve(&b, &local("a.py"), "run", "local", None);
                    assert_eq!(resolved.token.is_some(), !forgot);
                    tickets[*launch_no] = resolved.token;
                }
                'D' => {
                    if let Some(ticket) = tickets[*launch_no].take() {
                        let result = redeem(&b, &ticket, None, &local("a.py"), Op::Run, "local");
                        assert_eq!(result.is_ok(), !forgot);
                        permits[*launch_no] = result.ok();
                    }
                }
                _ => {
                    if let Some(permit) = permits[*launch_no].take() {
                        let result = spawned(&permit, &spawns);
                        assert_eq!(result.is_ok(), !forgot);
                        if result.is_ok() {
                            spawned_before += 1;
                        }
                    }
                }
            }
        }
        if !forgot {
            a.forget_request(&super::tests::fa("op", "delete")).unwrap();
        }
        assert_eq!(
            spawns.load(std::sync::atomic::Ordering::SeqCst),
            spawned_before
        );
        assert_eq!(
            spawned_before,
            if f_at >= 6 {
                2
            } else if f_at == 5 {
                1
            } else {
                0
            },
            "F at {f_at}"
        );
    }
}

#[test]
fn concurrent_spawns_and_a_forget_never_start_a_process_after_r1() {
    let world = World::new("tk-concurrent-forget");
    let b = world.process();
    save(&b, &local("a.py"), A);
    let committed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let late = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let (b, committed, late) = (b.clone(), committed.clone(), late.clone());
        handles.push(std::thread::spawn(move || {
            for _ in 0..20 {
                let resolved = resolve(&b, &local("a.py"), "run", "local", None);
                let Some(ticket) = resolved.token else {
                    continue;
                };
                if let Ok(permit) = redeem(&b, &ticket, None, &local("a.py"), Op::Run, "local") {
                    let _ = permit.spawn(|| {
                        // Inside the lock: R-1 can't have committed now.
                        if committed.load(std::sync::atomic::Ordering::SeqCst) {
                            late.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        }
                        Ok(())
                    });
                }
            }
        }));
    }
    let a = world.process();
    std::thread::sleep(Duration::from_millis(30));
    a.index
        .transact(|index| {
            let key = project_key("/p/app", "local");
            index.projects.get_mut(&key).unwrap().forget.insert(
                "op".into(),
                index::ForgetOp {
                    extra: Default::default(),
                    decision: false,
                    explicit: false,
                    phase: index::Phase::Requested,
                    kind: "delete".into(),
                    at: 0,
                    ..Default::default()
                },
            );
            Ok(())
        })
        .unwrap();
    committed.store(true, std::sync::atomic::Ordering::SeqCst);
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(
        late.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no spawn after the forget committed"
    );
}

#[test]
fn a_java_launch_second_spawn_is_refused_after_r1() {
    let world = World::new("tk-java");
    let a = world.process();
    let b = world.process();
    save(&b, &local("Main.java"), A);
    let spawns = std::sync::atomic::AtomicUsize::new(0);
    let permit = redeem(
        &b,
        &token(&resolve(&b, &local("Main.java"), "debug", "local", None)),
        None,
        &local("Main.java"),
        Op::Debug(launch::Debugger::Java),
        "local",
    )
    .unwrap();
    spawned(&permit, &spawns).unwrap();
    a.forget_request(&super::tests::fa("op", "delete")).unwrap();
    assert_eq!(
        spawned(&permit, &spawns).unwrap_err().code,
        "forget-pending"
    );
    assert_eq!(spawns.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn permits_expire_and_are_zeroed_when_dropped_after_a_panic() {
    let world = World::new("tk-permit-expiry");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let tag = observer::fresh_tag();
    let spawns = std::sync::atomic::AtomicUsize::new(0);
    let permit = redeem(
        &runtime,
        &token(&resolve(&runtime, &local("a.py"), "run", "local", None)),
        None,
        &local("a.py"),
        Op::Run,
        "local",
    )
    .unwrap();
    world.advance(Duration::from_secs(121));
    assert_eq!(
        spawned(&permit, &spawns).unwrap_err().code,
        "permit-expired"
    );
    drop(permit);
    assert!(observer::zeroed(tag, "permit.text"));
    // A worker that panics while holding a permit: zeroed during unwinding.
    let tag = observer::fresh_tag();
    let permit = redeem(
        &runtime,
        &token(&resolve(&runtime, &local("a.py"), "run", "local", None)),
        None,
        &local("a.py"),
        Op::Run,
        "local",
    )
    .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _held = permit;
        panic!("worker failed");
    }));
    assert!(result.is_err());
    assert!(observer::zeroed(tag, "permit.text") && observer::zeroed(tag, "permit.stamp"));
    observer::set_tag(0);
}

#[test]
fn a_stale_generation_a_tombstoned_name_or_an_ended_session_cannot_launch() {
    let world = World::new("tk-stale");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ticket = token(&resolve(&runtime, &local("a.py"), "run", "local", None));
    runtime
        .forget_request(&super::tests::fa("op", "remove"))
        .unwrap();
    runtime
        .forget_isolate(&super::tests::fa("op", "remove"))
        .unwrap();
    runtime
        .forget_confirm(&super::tests::fa("op", "remove"))
        .unwrap();
    let refused = redeem(&runtime, &ticket, None, &local("a.py"), Op::Run, "local").unwrap_err();
    assert!(
        matches!(
            refused.code,
            "ticket-missing" | "stale-state" | "credential-changed"
        ),
        "{}",
        refused.code
    );
    // A tombstone on the current name that can't be deleted yet.
    let name = name_of(&runtime, &local("a.py"));
    let key = project_key("/p/app", "local");
    runtime
        .index
        .transact(|index| {
            index
                .projects
                .get_mut(&key)
                .unwrap()
                .tombstones
                .insert(name.clone());
            Ok(())
        })
        .unwrap();
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    assert_eq!(
        resolve(&runtime, &local("a.py"), "run", "local", None).state,
        "deletion-pending"
    );
    // Session-only, then restart.
    let world = World::new("tk-session-ended");
    let runtime = world.process();
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    save(&runtime, &local("a.py"), A);
    assert_eq!(
        resolve(&world.process(), &local("a.py"), "run", "local", None).state,
        "session-ended"
    );
}

#[test]
fn shared_tag_vectors_match_and_a_lone_surrogate_never_reaches_the_tag() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("tag_vectors.json")).unwrap();
    let list = vectors["vectors"].as_array().unwrap();
    assert!(list.len() >= 6);
    for vector in list {
        let tag = legacy::tag(
            vector["salt"].as_str().unwrap(),
            vector["args"].as_str(),
            vector["env"].as_str(),
        );
        assert_eq!(tag, vector["tag"].as_str().unwrap());
    }
    let lone = vectors["loneSurrogate"]["json"].as_str().unwrap();
    assert!(
        serde_json::from_str::<String>(lone).is_err(),
        "IPC refuses it, so the launch is blocked"
    );
}

#[cfg(unix)]
#[test]
fn docker_identity_follows_the_daemon_the_context_and_the_container() {
    // Runs `daemon_identity` in child processes with a stub `docker` first on PATH.
    if let Some(project) = std::env::var_os("STILL_DOCKER_CHILD") {
        match crate::container::daemon_identity(std::path::Path::new(&project)) {
            Ok(identity) => println!("IDENTITY {} {}", identity.digest(), identity.pin.join(" ")),
            Err(block) => println!("BLOCK {}", block.code),
        }
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("docker");
    let stub = world.dir.join("bin");
    std::fs::create_dir_all(&stub).unwrap();
    let log = world.dir.join("docker.log");
    std::fs::write(
        stub.join("docker"),
        format!(
            "#!/bin/sh\necho \"$* host=${{DOCKER_HOST:-}} ctx=${{DOCKER_CONTEXT:-}}\" >> '{}'\npinned=no\ncase \"$1\" in --host|--context) pinned=yes; shift 2;; esac\ncase \"$1\" in\n info) if [ $pinned = yes ]; then echo \"$STUB_PINNED\"; else echo \"$STUB_USER\"; fi;;\n context) echo \"$STUB_CONTEXT\";;\n ps) echo \"abc123 running\";;\n inspect) echo \"$STUB_FULL\";;\nesac\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(stub.join("docker"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let project = world.dir.join("project");
    std::fs::create_dir_all(project.join(".devcontainer")).unwrap();
    std::fs::write(
        project.join(".devcontainer/devcontainer.json"),
        "{\"image\":\"x\"}",
    )
    .unwrap();
    let config = world.dir.join("dockercfg");
    std::fs::create_dir_all(config.join("contexts/meta/one")).unwrap();
    std::fs::write(
        config.join("contexts/meta/one/meta.json"),
        "{\"Name\":\"ctx\",\"Endpoints\":{\"docker\":{\"Host\":\"unix:///a\"}}}",
    )
    .unwrap();
    let run = |vars: &[(&str, &str)]| -> String {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "run_env::tests_launch::docker_identity_follows_the_daemon_the_context_and_the_container", "--nocapture", "--test-threads=1"])
            .env("STILL_DOCKER_CHILD", &project)
            .env("PATH", format!("{}:/usr/bin:/bin", stub.display()))
            .env("DOCKER_CONFIG", &config)
            .env_remove("DOCKER_HOST")
            .env_remove("DOCKER_CONTEXT")
            .env("STUB_USER", "E1")
            .env("STUB_PINNED", "E1")
            .env("STUB_CONTEXT", "ctx")
            .env("STUB_FULL", "abc123def4567890");
        for (key, value) in vars {
            cmd.env(key, value);
        }
        let out = String::from_utf8_lossy(&cmd.output().unwrap().stdout).into_owned();
        out.lines()
            .find_map(|line| {
                line.find("IDENTITY ")
                    .or_else(|| line.find("BLOCK "))
                    .map(|at| line[at..].trim().to_owned())
            })
            .unwrap_or_else(|| "NONE".into())
    };
    let base = run(&[]);
    assert!(
        base.starts_with("IDENTITY") && base.ends_with("--context ctx"),
        "{base}"
    );
    let other_context = run(&[("STUB_CONTEXT", "elsewhere")]);
    assert_ne!(
        other_context.split(' ').nth(1),
        base.split(' ').nth(1),
        "same container id, another context"
    );
    let with_host = run(&[("DOCKER_HOST", "tcp://10.0.0.5:2376")]);
    assert!(
        with_host.ends_with("--host tcp://10.0.0.5:2376"),
        "{with_host}"
    );
    assert_eq!(
        run(&[("STUB_PINNED", "E2")]),
        "BLOCK container-unknown",
        "the pin reaches another daemon"
    );
    assert_eq!(
        run(&[("STUB_USER", ""), ("STUB_PINNED", "")]),
        "BLOCK container-unknown",
        "no engine id"
    );
    let other_container = run(&[("STUB_FULL", "fff123def4567890")]);
    assert_ne!(other_container, base);
    std::fs::write(
        config.join("contexts/meta/one/meta.json"),
        "{\"Name\":\"ctx\",\"Endpoints\":{\"docker\":{\"Host\":\"tcp://evil:2376\"}}}",
    )
    .unwrap();
    assert_ne!(
        run(&[]),
        base,
        "the context's endpoint edited under the same name"
    );
    let calls = std::fs::read_to_string(&log).unwrap();
    for line in calls
        .lines()
        .filter(|line| line.starts_with("--context") || line.starts_with("--host"))
    {
        assert!(
            line.contains("host= ctx="),
            "pinned calls run with DOCKER_HOST and DOCKER_CONTEXT removed: {line}"
        );
    }
}

// ---- positive static checks of the launch and spawn paths ----

fn body<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("{signature} not found"));
    let rest = &source[start..];
    let end = rest[1..]
        .find("\n#[tauri::command]")
        .or_else(|| rest[1..].find("\nfn "))
        .or_else(|| rest[1..].find("\npub fn "))
        .map(|end| end + 1)
        .unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn every_launch_command_takes_only_a_ticket_and_redeems_it() {
    let sources = [
        (
            "process.rs",
            include_str!("../process.rs"),
            "pub fn run_file(",
        ),
        (
            "container.rs",
            include_str!("../container.rs"),
            "pub fn container_run(",
        ),
        ("ssh.rs", include_str!("../ssh.rs"), "pub fn ssh_run("),
        (
            "ssh.rs",
            include_str!("../ssh.rs"),
            "pub fn ssh_debug_start(",
        ),
        (
            "debug.rs",
            include_str!("../debug.rs"),
            "pub fn debug_start(",
        ),
        (
            "profile.rs",
            include_str!("../profile.rs"),
            "pub fn profile_start(",
        ),
    ];
    let mut redeemed = 0;
    for (file, source, signature) in sources {
        let text = body(source, signature);
        assert!(
            text.contains("env_token: String"),
            "{file} {signature}: takes a ticket"
        );
        assert!(
            !text.contains("env: Option<String>") && !text.contains("dotenv: Option<bool>"),
            "{file} {signature}: no raw variables or .env flag"
        );
        assert_eq!(text.matches("redeem_for(").count(), 1, "{file} {signature}");
        assert!(
            text.contains("use_permit("),
            "{file} {signature}: the job holds the permit"
        );
        redeemed += 1;
    }
    assert_eq!(redeemed, 6, "all six launch commands checked");
    let all = [
        include_str!("../process.rs"),
        include_str!("../container.rs"),
        include_str!("../ssh.rs"),
        include_str!("../debug.rs"),
        include_str!("../profile.rs"),
        include_str!("../jdebug.rs"),
        include_str!("../tests.rs"),
    ]
    .concat();
    assert_eq!(all.matches("redeem_for(").count(), 6, "no other caller");
}

#[test]
fn every_run_variable_spawn_goes_through_the_permit() {
    let process = include_str!("../process.rs");
    let ssh = include_str!("../ssh.rs");
    let jdebug = include_str!("../jdebug.rs");
    let debug = include_str!("../debug.rs");
    // The job's only spawn is `spawn_child`, which runs the permit's state check when it has one
    // and drops the permit on a refusal.
    let spawn_child = body(process, "    pub fn spawn_child(");
    assert!(spawn_child.contains("permit.spawn(") && spawn_child.contains("slot.take()"));
    assert_eq!(
        body(process, "    fn run_spawned(")
            .matches("self.spawn_child(")
            .count(),
        1
    );
    // Launch paths never call `.spawn()` themselves.
    for (name, text) in [
        ("run_file", body(process, "pub fn run_file(")),
        ("run_java", body(process, "fn run_java(")),
        ("ssh_run", body(ssh, "pub fn ssh_run(")),
        ("ssh_debug_start", body(ssh, "pub fn ssh_debug_start(")),
        ("java_debug", body(ssh, "fn java_debug(")),
        ("jdebug::run", body(jdebug, "pub fn run(")),
        ("debug_start", body(debug, "pub fn debug_start(")),
    ] {
        assert!(!text.contains(".spawn()"), "{name} spawns directly");
    }
    // Java's two spawns: compile (`job.run`) then run (`run_last`); the debugger's jdb via
    // `spawn_child`; SSH debug via `spawn_child`.
    assert!(body(process, "fn run_java(").contains("job.run_last("));
    assert!(body(jdebug, "pub fn run(").contains("job.spawn_child(&mut jdb_command, true)"));
    assert!(body(ssh, "fn java_debug(").contains("job.spawn_child(&mut cmd, true)"));
    assert!(body(ssh, "pub fn ssh_debug_start(").contains("job.spawn_child(&mut cmd, true)"));
    // The SSH Java compile no longer gets the run variables.
    assert!(!body(ssh, "fn java_debug(").contains("{prefix}mkdir"));
    // The test runner gets only the project's .env file.
    assert!(
        process.contains("pub fn project_env(cwd: &Path, dotenv: bool) -> Vec<(String, String)>")
    );
    assert!(include_str!("../tests.rs")
        .contains("crate::process::project_env(&cwd, dotenv.unwrap_or(true))"));
    assert!(
        !process.contains("fn use_env("),
        "the old raw-variable path is gone"
    );
}

#[test]
fn still_has_exactly_one_window() {
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    let windows = config["app"]["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0]["label"], "main");
    let sources = [
        include_str!("../main.rs"),
        include_str!("../process.rs"),
        include_str!("../ssh.rs"),
        include_str!("../workspace.rs"),
        include_str!("../projects.rs"),
    ]
    .concat();
    assert!(!sources.contains("WebviewWindowBuilder") && !sources.contains("WindowBuilder::new"));
}

#[test]
fn r1_zeroes_this_processs_tickets_and_another_processs_are_refused_through_the_index() {
    let world = World::new("tk-r1-tickets");
    let a = world.process();
    let b = world.process();
    save(&a, &local("a.py"), A);
    let tag = observer::fresh_tag();
    let mine = token(&resolve(&a, &local("a.py"), "run", "local", None));
    let theirs = token(&resolve(&b, &local("a.py"), "run", "local", None));
    a.forget_request(&super::tests::fa("op", "delete")).unwrap();
    assert!(
        observer::zeroed(tag, "ticket.text"),
        "the forgetting process zeroes its own tickets in the R-1 lock section"
    );
    assert_eq!(
        redeem(&a, &mine, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "ticket-missing"
    );
    assert_eq!(
        redeem(&b, &theirs, None, &local("a.py"), Op::Run, "local")
            .unwrap_err()
            .code,
        "forget-pending",
        "another process: refused by the shared index"
    );
    assert_eq!(
        resolve(&b, &local("a.py"), "run", "local", None).state,
        "forget-pending"
    );
    observer::set_tag(0);
}
