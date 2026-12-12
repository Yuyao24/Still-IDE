//! Run variables: helpers shared by the test files, plus naming, credentials (L1, session, L3,
//! compare-and-swap, unreadable/ambiguous replacement), forget, destination binding, the real
//! credential store, and the zeroing of secrets. No test prints a value.

use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub(crate) mod support {
    use super::*;

    /// An in-memory credential store with injected failures. Shared between "processes" via Arc.
    #[derive(Default)]
    pub struct Memory {
        pub map: Mutex<HashMap<String, String>>,
        pub fail_get: Mutex<Option<StoreError>>,
        pub fail_set: Mutex<Option<StoreError>>,
        /// Deletes report success but leave the value.
        pub keep_on_delete: AtomicBool,
        /// The next `set` stores the value, then reports a failure (a lost response).
        pub lose_after_set: AtomicBool,
        pub ambiguous: Mutex<BTreeSet<String>>,
        pub writes: AtomicUsize,
        /// Rule W violations seen by any mutation (checked when the store is dropped, so a
        /// violation on a background thread still fails the test).
        pub violations: Mutex<Vec<String>>,
        /// The store reports itself locked (background work must skip it).
        pub locked: AtomicBool,
        /// A test that provokes Rule W refusals on purpose: record them without failing.
        pub expect_violations: AtomicBool,
    }

    impl Drop for Memory {
        fn drop(&mut self) {
            let violations = self
                .violations
                .lock()
                .map(|v| v.clone())
                .unwrap_or_default();
            if !violations.is_empty()
                && !std::thread::panicking()
                && !self.expect_violations.load(Ordering::SeqCst)
            {
                panic!("Rule W violated: {violations:?}");
            }
        }
    }

    impl Memory {
        pub fn put_raw(&self, name: &str, raw: &str) {
            self.map.lock().unwrap().insert(name.into(), raw.into());
        }
        pub fn raw(&self, name: &str) -> Option<String> {
            self.map.lock().unwrap().get(name).cloned()
        }
        fn rule_w(&self, name: &str) {
            if let Err(why) = locks::check_mutation(name) {
                self.violations
                    .lock()
                    .unwrap()
                    .push(format!("{why} ({name})"));
                panic!("Rule W: {why}");
            }
        }
        pub fn contains_text(&self, needle: &str) -> bool {
            self.map
                .lock()
                .unwrap()
                .values()
                .any(|value| value.contains(needle))
        }
    }

    pub struct Shared(pub Arc<Memory>);
    impl Store for Shared {
        fn get(&self, name: &str) -> std::result::Result<Option<SecretBytes>, StoreError> {
            if let Some(error) = *self.0.fail_get.lock().unwrap() {
                return Err(error);
            }
            if self.0.ambiguous.lock().unwrap().contains(name) {
                return Err(StoreError::Unreadable(REASON_AMBIGUOUS));
            }
            let value = self.0.map.lock().unwrap().get(name).cloned();
            Ok(value.map(|value| SecretBytes::from_string("test.raw", value)))
        }
        fn set(&self, name: &str, value: &str) -> std::result::Result<(), StoreError> {
            self.0.rule_w(name);
            if let Some(error) = *self.0.fail_set.lock().unwrap() {
                return Err(error);
            }
            self.0.writes.fetch_add(1, Ordering::SeqCst);
            self.0.map.lock().unwrap().insert(name.into(), value.into());
            if self.0.lose_after_set.swap(false, Ordering::SeqCst) {
                return Err(StoreError::Unavailable(REASON_LOCKED));
            }
            Ok(())
        }
        fn delete(&self, name: &str) -> std::result::Result<(), StoreError> {
            self.0.rule_w(name);
            if let Some(error) = *self.0.fail_set.lock().unwrap() {
                return Err(error);
            }
            if !self.0.keep_on_delete.load(Ordering::SeqCst) {
                self.0.map.lock().unwrap().remove(name);
            }
            Ok(())
        }
        fn unreadable_token(&self, name: &str) -> Option<String> {
            if self.0.ambiguous.lock().unwrap().contains(name) {
                return Some(format!("items:{name}"));
            }
            self.0
                .map
                .lock()
                .unwrap()
                .get(name)
                .map(|value| format!("value:{}", hex(&sha256(value.as_bytes()))))
        }
        fn locked_without_prompt(&self) -> bool {
            self.0.locked.load(Ordering::SeqCst)
        }
        fn rule_w_violation(&self, name: &str, why: &'static str) {
            self.0
                .violations
                .lock()
                .unwrap()
                .push(format!("{why} ({name})"));
            if !self.0.expect_violations.load(Ordering::SeqCst) {
                panic!("Rule W: {why}");
            }
        }
        fn delete_all(&self, name: &str) -> std::result::Result<(), StoreError> {
            self.0.rule_w(name);
            self.0.ambiguous.lock().unwrap().remove(name);
            self.delete(name)
        }
    }

    #[derive(Default)]
    pub struct TestProbes {
        pub destinations: Mutex<HashMap<String, dest::Destination>>,
        pub docker: Mutex<Option<std::result::Result<dest::DockerIdentity, Block>>>,
        pub dotenv: Mutex<Option<std::result::Result<bool, Block>>>,
    }
    pub struct SharedProbes(pub Arc<TestProbes>);
    impl Probes for SharedProbes {
        fn canonical_root(&self, root: &str) -> std::result::Result<String, Block> {
            if root.starts_with('/') {
                Ok(root.trim_end_matches('/').to_owned())
            } else {
                Err(Block::new("path-invalid"))
            }
        }
        fn destination(&self, host_id: &str) -> std::result::Result<dest::Destination, Block> {
            self.0
                .destinations
                .lock()
                .unwrap()
                .get(host_id)
                .cloned()
                .ok_or(Block::new("destination-unknown"))
        }
        fn docker(&self, _root: &str) -> std::result::Result<dest::DockerIdentity, Block> {
            self.0
                .docker
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(Err(Block::new("container-unknown")))
        }
        fn dotenv(&self) -> std::result::Result<bool, Block> {
            self.0.dotenv.lock().unwrap().clone().unwrap_or(Ok(true))
        }
    }

    pub struct TestClock {
        pub base: Instant,
        pub offset: Mutex<Duration>,
    }
    pub struct SharedClock(pub Arc<TestClock>);
    impl Clock for SharedClock {
        fn now(&self) -> Instant {
            self.0.base + *self.0.offset.lock().unwrap()
        }
        fn wall_ms(&self) -> u64 {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64
                + self.0.offset.lock().unwrap().as_millis() as u64
        }
    }

    /// One shared environment; `process()` makes a simulated Still process with its own ticket
    /// table, session map and memory of the index, sharing the index files, the credential store,
    /// the probes and the clock with the others.
    pub struct World {
        pub dir: PathBuf,
        pub store: Arc<Memory>,
        pub probes: Arc<TestProbes>,
        pub clock: Arc<TestClock>,
        /// What the injectable folder checker answers.
        pub folder: Arc<Mutex<maintenance::Check>>,
    }

    impl World {
        pub fn new(name: &str) -> World {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "still-runenv-{name}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let probes = Arc::new(TestProbes::default());
            probes
                .destinations
                .lock()
                .unwrap()
                .insert("h1".into(), destination("alice", "db1.example", 22));
            World {
                dir,
                store: Arc::new(Memory::default()),
                probes,
                clock: Arc::new(TestClock {
                    base: Instant::now(),
                    offset: Mutex::new(Duration::ZERO),
                }),
                folder: Arc::new(Mutex::new(maintenance::Check::Present)),
            }
        }
        pub fn process(&self) -> Arc<Runtime> {
            let folder = self.folder.clone();
            Runtime::with_checker(
                Box::new(Shared(self.store.clone())),
                self.dir.clone(),
                Box::new(SharedProbes(self.probes.clone())),
                Box::new(SharedClock(self.clock.clone())),
                maintenance::FolderChecker::new(
                    Arc::new(move |_: &str, _: Option<&index::Baseline>| *folder.lock().unwrap()),
                    Duration::from_secs(3),
                ),
            )
        }
        pub fn set_folder_check(&self, check: maintenance::Check) {
            *self.folder.lock().unwrap() = check;
        }
        pub fn advance(&self, by: Duration) {
            *self.clock.offset.lock().unwrap() += by;
        }
        pub fn token(&self, name: &str) -> String {
            Shared(self.store.clone()).unreadable_token(name).unwrap()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    pub fn destination(user: &str, host: &str, port: u16) -> dest::Destination {
        dest::Destination {
            user: user.into(),
            hostname: host.into(),
            port,
            proxyjump: None,
            proxycommand: None,
            hostkeyalias: None,
        }
    }
    pub fn local(path: &str) -> FileRef {
        FileRef {
            root: "/p/app".into(),
            host_id: None,
            path: path.into(),
        }
    }
    pub fn remote(path: &str) -> FileRef {
        FileRef {
            root: "/p/app".into(),
            host_id: Some("h1".into()),
            path: path.into(),
        }
    }
    pub fn old(args: Option<&str>, env: Option<&str>) -> LegacyIn {
        LegacyIn {
            root: "/p/app".into(),
            args: args.map(String::from),
            env: env.map(String::from),
        }
    }
    pub fn rev_of(runtime: &Runtime, file: &FileRef) -> u64 {
        let ident = runtime.ident(file).unwrap();
        runtime
            .index
            .transact(|index| {
                Ok(index
                    .projects
                    .get(&ident.project)
                    .and_then(|project| {
                        project
                            .entries
                            .get(&ident.name(&project.generation))
                            .map(|entry| entry.rev)
                    })
                    .unwrap_or(0))
            })
            .unwrap()
    }
    pub fn name_of(runtime: &Runtime, file: &FileRef) -> String {
        let ident = runtime.ident(file).unwrap();
        runtime
            .index
            .transact(|index| Ok(ident.name(&Runtime::project(index, &ident).generation)))
            .unwrap()
    }
    pub fn save(runtime: &Runtime, file: &FileRef, text: &str) -> Saved {
        let ident = runtime.ident(file).unwrap();
        runtime
            .save(&ident, None, text, rev_of(runtime, file), None)
            .unwrap()
    }
    pub fn eval(
        runtime: &Runtime,
        file: &FileRef,
    ) -> std::result::Result<(String, Option<String>), Block> {
        let ident = runtime.ident(file)?;
        runtime.evaluate(&ident, None).map(|eval| {
            (
                eval.state.to_owned(),
                eval.text.map(|text| text.as_str().to_owned()),
            )
        })
    }
    pub fn eval_with(
        runtime: &Runtime,
        file: &FileRef,
        legacy: &LegacyIn,
    ) -> std::result::Result<(String, Option<String>), Block> {
        let ident = runtime.ident(file)?;
        runtime.evaluate(&ident, Some(legacy)).map(|eval| {
            (
                eval.state.to_owned(),
                eval.text.map(|text| text.as_str().to_owned()),
            )
        })
    }
    /// A real-store test that can't run here: SKIPPED locally, a failure when CI requires it.
    pub fn skipped(name: &str, why: &str) {
        if std::env::var_os("STILL_REQUIRE_REAL_STORE").is_some() {
            panic!("REQUIRED real-store test {name} could not run: {why}");
        }
        println!("SKIPPED {name}: {why}");
    }
}

use support::*;

pub(crate) const A: &str = "API_TOKEN=first-marker\nDEBUG=1";
pub(crate) const B: &str = "API_TOKEN=second-marker";

// ---- naming and identity ----

#[test]
fn names_differ_by_root_slot_destination_path_and_generation_and_have_a_fixed_shape() {
    let base = entry_name("/p/app", "local", "local", "a.py", "g1");
    assert!(base.starts_with("runenv:v2:") && base.len() == "runenv:v2:".len() + 64);
    for other in [
        entry_name("/p/other", "local", "local", "a.py", "g1"),
        entry_name("/p/app", "ssh:h1", "local", "a.py", "g1"),
        entry_name("/p/app", "local", "d2", "a.py", "g1"),
        entry_name("/p/app", "local", "local", "b.py", "g1"),
        entry_name("/p/app", "local", "local", "a.py", "g2"),
    ] {
        assert_ne!(base, other);
    }
    assert_ne!(
        entry_name("/p", "localx", "local", "a.py", "g"),
        entry_name("/pl", "ocalx", "local", "a.py", "g"),
        "length prefixes keep fields apart"
    );
    assert_ne!(
        project_key("/p/app", "local"),
        project_key("/p/app", "ssh:h1")
    );
}

#[test]
fn paths_are_normalised_and_unsafe_ones_refused() {
    assert_eq!(norm_path("./src//main.py").unwrap(), "src/main.py");
    assert_eq!(norm_path("src\\main.py").unwrap(), "src/main.py");
    for bad in ["/etc/passwd", "../x.py", "a/../../b", "", "C:\\x.py", "."] {
        assert!(norm_path(bad).is_err(), "{bad}");
    }
    assert_eq!(norm_remote_root("/home//me/app/").unwrap(), "/home/me/app");
    assert_eq!(norm_remote_root("~/app").unwrap(), "~/app");
    assert!(norm_remote_root("relative").is_err());
}

#[test]
fn duplicate_names_are_found_and_comments_ignored() {
    assert_eq!(duplicate_name("A=1\n# A=2\nB=3"), None);
    assert_eq!(duplicate_name("A=1\nexport A=2").as_deref(), Some("A"));
}

#[test]
fn ssh_g_output_is_parsed_and_every_field_changes_the_digest() {
    let text = "user alice\nhostname DB1.Example\nport 2222\nproxyjump bastion\nproxycommand none\nhostkeyalias db1\nidentityfile ~/.ssh/id\n";
    let parsed = dest::parse_ssh_g(text).unwrap();
    assert_eq!(
        (parsed.user.as_str(), parsed.hostname.as_str(), parsed.port),
        ("alice", "db1.example", 2222)
    );
    assert_eq!(parsed.proxyjump.as_deref(), Some("bastion"));
    assert_eq!(parsed.proxycommand, None);
    assert!(parsed.display().contains("via bastion"));
    let pins = parsed.pin_options().join(" ");
    assert!(
        pins.contains("HostName=db1.example")
            && pins.contains("User=alice")
            && pins.contains("Port=2222")
            && pins.contains("ProxyJump=bastion")
            && pins.contains("HostKeyAlias=db1")
    );
    let base = parsed.digest();
    for change in [
        |d: &mut dest::Destination| d.user = "bob".into(),
        |d: &mut dest::Destination| d.hostname = "db2.example".into(),
        |d: &mut dest::Destination| d.port = 22,
        |d: &mut dest::Destination| d.proxyjump = None,
        |d: &mut dest::Destination| d.proxycommand = Some("nc %h %p".into()),
        |d: &mut dest::Destination| d.hostkeyalias = None,
    ] {
        let mut changed = parsed.clone();
        change(&mut changed);
        assert_ne!(changed.digest(), base);
    }
    assert!(
        dest::parse_ssh_g("hostname x\nport 22\n").is_none(),
        "no user"
    );
    assert!(
        dest::parse_ssh_g("user a\nhostname x\nport nope\n").is_none(),
        "bad port"
    );
    let plain = dest::parse_ssh_g("user a\nhostname x\nport 22\nproxyjump none\n").unwrap();
    assert!(plain.pin_options().join(" ").contains("ProxyJump=none"));
}

// ---- credentials ----

#[test]
fn save_then_evaluate_reads_back_from_the_store() {
    let world = World::new("save");
    let runtime = world.process();
    assert_eq!(save(&runtime, &local("a.py"), A).state, "secure");
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("secure".into(), Some(A.into()))
    );
    assert_eq!(
        eval(&runtime, &local("b.py")).unwrap(),
        ("none".into(), None)
    );
    let index = std::fs::read_to_string(world.dir.join("run-env-index.json")).unwrap();
    assert!(!index.contains("first-marker"), "the index holds no values");
}

#[test]
fn a_lost_response_after_a_successful_write_is_never_trusted() {
    let world = World::new("l1");
    let runtime = world.process();
    world.store.lose_after_set.store(true, Ordering::SeqCst);
    let saved = save(&runtime, &local("a.py"), A);
    assert_eq!(
        saved.state, "session",
        "the write's answer was lost, so it isn't trusted"
    );
    let restarted = world.process();
    assert_eq!(
        eval(&restarted, &local("a.py")).unwrap_err().code,
        "session-ended"
    );
}

#[test]
fn a_pending_entry_whose_write_never_happened_is_dropped_and_one_that_happened_is_committed() {
    let world = World::new("pending");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    let mark = |runtime: &Runtime| {
        runtime
            .index
            .transact(|index| {
                let mut entry = Entry::new(EntryState::Pending, 1, "a.py");
                entry.wid = Some("w-test".into());
                Runtime::project(index, &ident)
                    .entries
                    .insert(name.clone(), entry);
                Ok(())
            })
            .unwrap()
    };
    mark(&runtime);
    assert_eq!(eval(&runtime, &local("a.py")).unwrap().0, "none");
    mark(&runtime);
    world
        .store
        .put_raw(&name, encode_stored(1, "w-test", A).as_str());
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("secure".into(), Some(A.into()))
    );
    let committed = runtime
        .index
        .transact(|index| Ok(index.projects[&ident.project].entries[&name].state))
        .unwrap();
    assert_eq!(committed, EntryState::Committed);
}

#[test]
fn a_session_only_save_is_recorded_durably_and_reported_after_restart() {
    let world = World::new("session");
    let runtime = world.process();
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    let saved = save(&runtime, &local("a.py"), A);
    assert_eq!(
        (saved.state, saved.reason),
        ("session", Some(REASON_UNAVAILABLE))
    );
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("session".into(), Some(A.into()))
    );
    assert!(!world.store.contains_text("first-marker"));
    let restarted = world.process();
    let block = eval(&restarted, &local("a.py")).unwrap_err();
    assert_eq!(
        (block.code, block.reason),
        ("session-ended", Some(REASON_SESSION_ENDED))
    );
}

#[test]
fn a_session_save_never_falls_back_to_an_older_stored_copy() {
    let world = World::new("session-older");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_LOCKED));
    assert_eq!(save(&runtime, &local("a.py"), B).state, "session");
    *world.store.fail_set.lock().unwrap() = None;
    let restarted = world.process();
    assert_eq!(
        eval(&restarted, &local("a.py")).unwrap_err().code,
        "session-ended",
        "the older stored A is not used silently"
    );
}

#[test]
fn a_session_save_fails_instead_of_going_unrecorded_when_the_index_cannot_be_written() {
    let world = World::new("session-unwritable");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.index.transact(|_| Ok(())).unwrap();
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    runtime.index.inject(&[
        index::Fault::MainTemp,
        index::Fault::MainTemp,
        index::Fault::MainTemp,
    ]);
    assert_eq!(
        runtime.save(&ident, None, A, 0, None).unwrap_err().code,
        "index-unwritable"
    );
    assert!(
        runtime.session.lock().unwrap().is_empty(),
        "nothing kept that the index doesn't record"
    );
}

#[test]
fn saves_are_compare_and_swap_on_the_revision_the_dialog_loaded() {
    let world = World::new("cas");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    runtime.save(&ident, None, A, 0, None).unwrap();
    assert_eq!(
        runtime.save(&ident, None, B, 0, None).unwrap_err().code,
        "save-conflict",
        "another save happened since the dialog loaded"
    );
    runtime.save(&ident, None, B, 1, None).unwrap();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(B)
    );
}

#[test]
fn saving_a_name_twice_is_refused_without_the_value_in_the_message() {
    let world = World::new("dup");
    let runtime = world.process();
    let ident = runtime.ident(&local("a.py")).unwrap();
    let block = runtime
        .save(&ident, None, "TOKEN=secret-one\nTOKEN=secret-two", 0, None)
        .unwrap_err();
    assert_eq!(block.code, "duplicate-name");
    assert!(!format!("{block:?}").contains("secret-"));
}

#[test]
fn an_empty_save_deletes_and_checks() {
    let world = World::new("delete");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    assert_eq!(save(&runtime, &local("a.py"), "").state, "none");
    assert!(!world.store.contains_text("first-marker"));
    world.store.keep_on_delete.store(true, Ordering::SeqCst);
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    assert_eq!(
        runtime.save(&ident, None, "", 1, None).unwrap_err().code,
        "unavailable",
        "a deletion that didn't happen is reported"
    );
}

#[test]
fn a_missing_credential_blocks_instead_of_running_without_it() {
    let world = World::new("missing");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    world.store.map.lock().unwrap().clear();
    let block = eval(&runtime, &local("a.py")).unwrap_err();
    assert_eq!(
        (block.code, block.reason),
        ("missing", Some(REASON_MISSING))
    );
}

#[test]
fn an_unavailable_store_blocks_a_saved_file() {
    let world = World::new("unavailable");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    *world.store.fail_get.lock().unwrap() = Some(StoreError::Unavailable(REASON_LOCKED));
    let block = eval(&runtime, &local("a.py")).unwrap_err();
    assert_eq!(
        (block.code, block.reason),
        ("unavailable", Some(REASON_LOCKED))
    );
}

#[test]
fn an_older_stored_copy_is_stale_and_a_foreign_newer_one_is_refused() {
    let world = World::new("stale");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    save(&runtime, &local("a.py"), B);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    world
        .store
        .put_raw(&name, encode_stored(1, "w-test", A).as_str());
    let stale = eval(&runtime, &local("a.py")).unwrap_err();
    assert_eq!(stale.code, "stale");
    let shown = stale.detail.unwrap()["storedDigest"]
        .as_str()
        .unwrap()
        .to_owned();
    // P4: a value that changed after the person looked is not adopted.
    world
        .store
        .put_raw(&name, encode_stored(1, "w-other", A).as_str());
    assert_eq!(
        runtime.use_stored(&ident, 1, &shown).unwrap_err().code,
        "stale-state",
        "only the exact value shown is adopted"
    );
    world
        .store
        .put_raw(&name, encode_stored(1, "w-test", A).as_str());
    runtime.use_stored(&ident, 1, &shown).unwrap();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    world
        .store
        .put_raw(&name, encode_stored(7, "w-other", B).as_str());
    let refused = eval(&runtime, &local("a.py")).unwrap_err();
    assert_eq!(
        (refused.code, refused.reason),
        ("unreadable", Some(REASON_CONTESTED)),
        "a newer copy written by an unknown operation is never adopted silently"
    );
    assert_eq!(rev_of(&runtime, &local("a.py")), 1);
}

#[test]
fn an_unreadable_entry_needs_its_token_to_be_replaced_and_is_never_overwritten_silently() {
    let world = World::new("unreadable");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    world.store.put_raw(&name, "not json");
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap_err().code,
        "unreadable"
    );
    assert_eq!(
        runtime.save(&ident, None, B, 1, None).unwrap_err().code,
        "replace-confirmation-needed"
    );
    assert_eq!(
        world.store.raw(&name).as_deref(),
        Some("not json"),
        "nothing overwritten"
    );
    assert_eq!(
        runtime
            .save(&ident, None, B, 1, Some("value:stale"))
            .unwrap_err()
            .code,
        "replace-confirmation-needed"
    );
    let token = world.token(&name);
    assert_eq!(
        runtime
            .save(&ident, None, B, 1, Some(&token))
            .unwrap()
            .state,
        "secure"
    );
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(B)
    );
    assert_eq!(
        runtime
            .save(&ident, None, A, 2, Some(&token))
            .unwrap_err()
            .code,
        "replace-token-stale",
        "a token for a readable entry is refused"
    );
}

#[test]
fn an_ambiguous_entry_is_unreadable_and_replaced_only_with_its_token() {
    let world = World::new("ambiguous");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let ident = runtime.ident(&local("a.py")).unwrap();
    let name = name_of(&runtime, &local("a.py"));
    world.store.ambiguous.lock().unwrap().insert(name.clone());
    let block = eval(&runtime, &local("a.py")).unwrap_err();
    assert_eq!(
        (block.code, block.reason),
        ("unreadable", Some(REASON_AMBIGUOUS))
    );
    let token = world.token(&name);
    assert_eq!(
        runtime
            .save(&ident, None, B, 1, Some(&token))
            .unwrap()
            .state,
        "secure"
    );
    assert!(
        !world.store.ambiguous.lock().unwrap().contains(&name),
        "every match removed before the write"
    );
}

// ---- forget (B3) ----

pub(crate) fn fa(op: &str, kind: &str) -> forget::ForgetArgs {
    forget::ForgetArgs {
        root: "/p/app".into(),
        op_id: op.into(),
        kind: Some(kind.into()),
        ..Default::default()
    }
}

pub(crate) fn with_value(mut args: forget::ForgetArgs, value: &str) -> forget::ForgetArgs {
    args.value = Some(value.into());
    args
}

/// (variables state, phase, outcome)
pub(crate) fn vs(
    status: &forget::OpStatus,
) -> (&'static str, Option<&'static str>, Option<String>) {
    (
        status.variables.state,
        status.variables.phase,
        status.variables.outcome.clone(),
    )
}

fn tombstones(runtime: &Runtime) -> usize {
    runtime
        .index
        .locked(|index| {
            index
                .projects
                .values()
                .map(|project| project.tombstones.len() + project.orphans.len())
                .sum::<usize>()
        })
        .unwrap()
}

fn epoch(runtime: &Runtime) -> u64 {
    runtime
        .index
        .locked(|index| {
            index
                .projects
                .values()
                .find(|project| project.root == "/p/app" && project.slot == "local")
                .map(|project| project.epoch)
                .unwrap_or(0)
        })
        .unwrap()
}

#[test]
fn forget_blocks_from_the_request_rotates_on_isolate_and_unblocks_on_confirm() {
    let world = World::new("forget");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let requested = runtime.forget_request(&fa("op1", "remove")).unwrap();
    assert_eq!(vs(&requested), ("active", Some("requested"), None));
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap_err().code,
        "forget-pending"
    );
    let isolated = runtime.forget_isolate(&fa("op1", "remove")).unwrap();
    assert_eq!(vs(&isolated), ("active", Some("isolated"), None));
    assert_eq!(isolated.variables.isolated_by.as_deref(), Some("rotated:1"));
    assert!(
        !world.store.contains_text("first-marker"),
        "deleted and checked"
    );
    assert_eq!(tombstones(&runtime), 0);
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap_err().code,
        "forget-pending",
        "blocked until the page confirms"
    );
    let done = runtime.forget_confirm(&fa("op1", "remove")).unwrap();
    assert_eq!(vs(&done), ("settled", None, Some("done".into())));
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap(),
        ("none".into(), None),
        "a new generation: nothing inherited"
    );
    assert_eq!(
        vs(&runtime.forget_confirm(&fa("op1", "remove")).unwrap())
            .2
            .as_deref(),
        Some("done"),
        "idempotent"
    );
}

#[test]
fn a_first_attempt_delete_is_isolated_only_after_the_folder_was_trashed() {
    let world = World::new("trash-first");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.forget_request(&fa("op1", "delete")).unwrap();
    assert_eq!(
        runtime
            .forget_isolate(&fa("op1", "delete"))
            .unwrap_err()
            .code,
        "trash-first"
    );
    assert!(
        world.store.contains_text("first-marker"),
        "nothing removed yet"
    );
    let reported = runtime
        .forget_folder(&with_value(fa("op1", "delete"), "trashed"))
        .unwrap();
    assert_eq!(reported.folder.as_ref().unwrap().outcome, "trashed");
    let isolated = runtime.forget_isolate(&fa("op1", "delete")).unwrap();
    assert_eq!(vs(&isolated).1, Some("isolated"));
    assert!(!world.store.contains_text("first-marker"));
}

#[test]
fn a_retry_delete_isolates_first_and_reports_the_folder_after() {
    let world = World::new("isolate-first");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    let mut args = fa("op1", "delete");
    args.retry = true;
    runtime.forget_request(&args).unwrap();
    assert_eq!(
        runtime
            .forget_folder(&with_value(args.clone(), "trashed"))
            .unwrap_err()
            .code,
        "isolate-first"
    );
    runtime.forget_isolate(&args).unwrap();
    let reported = runtime
        .forget_folder(&with_value(args.clone(), "notTrashed"))
        .unwrap();
    assert_eq!(reported.folder.as_ref().unwrap().outcome, "notTrashed");
    let done = runtime.forget_confirm(&args).unwrap();
    assert_eq!(
        done.attention,
        vec!["folder"],
        "folder still needs attention"
    );
    let kept = runtime
        .forget_acknowledge(&with_value(args.clone(), "keep-folder"))
        .unwrap();
    assert!(kept.attention.is_empty());
    assert_eq!(
        kept.folder.unwrap().outcome,
        "notTrashed",
        "facts unchanged"
    );
}

#[test]
fn the_folder_outcome_is_monotonic() {
    let world = World::new("folder-monotonic");
    let runtime = world.process();
    runtime.forget_request(&fa("op1", "delete")).unwrap();
    runtime
        .forget_folder(&with_value(fa("op1", "delete"), "trashed"))
        .unwrap();
    let after = runtime
        .forget_folder(&with_value(fa("op1", "delete"), "notTrashed"))
        .unwrap();
    assert_eq!(after.folder.unwrap().outcome, "trashed");
}

#[test]
fn the_user_override_isolates_a_first_attempt_delete_without_the_folder() {
    let world = World::new("override");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.forget_request(&fa("op1", "delete")).unwrap();
    let mut args = fa("op1", "delete");
    args.user_override = true;
    let isolated = runtime.forget_isolate(&args).unwrap();
    assert_eq!(isolated.variables.isolated_by.as_deref(), Some("override"));
    assert!(!world.store.contains_text("first-marker"));
}

#[test]
fn isolation_on_behalf_of_a_retry_joiner_is_allowed() {
    let world = World::new("on-behalf");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.forget_request(&fa("op1", "delete")).unwrap();
    let mut retry = fa("op2", "delete");
    retry.retry = true;
    assert_eq!(vs(&runtime.forget_request(&retry).unwrap()).0, "joined");
    let mut args = fa("op1", "delete");
    args.on_behalf_of = Some("op3".into());
    assert_eq!(
        runtime.forget_isolate(&args).unwrap_err().code,
        "trash-first",
        "unknown helper"
    );
    args.on_behalf_of = Some("op2".into());
    assert_eq!(
        vs(&runtime.forget_isolate(&args).unwrap()).1,
        Some("isolated")
    );
}

#[test]
fn a_request_joins_only_while_the_target_is_requested() {
    let world = World::new("join");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.forget_request(&fa("op1", "remove")).unwrap();
    let joined = runtime.forget_request(&fa("op2", "remove")).unwrap();
    assert_eq!(vs(&joined), ("joined", Some("requested"), None));
    assert_eq!(joined.variables.target.as_deref(), Some("op1"));
    for op in ["op3", "op4"] {
        assert_eq!(
            vs(&runtime.forget_request(&fa(op, "remove")).unwrap()).0,
            "joined"
        );
    }
    runtime.forget_isolate(&fa("op1", "remove")).unwrap();
    assert_eq!(epoch(&runtime), 1);
    let queued = runtime.forget_request(&fa("op5", "remove")).unwrap();
    assert_eq!(
        vs(&queued),
        ("queued", Some("requested"), None),
        "not joined after isolation"
    );
    assert_eq!(
        runtime
            .forget_isolate(&fa("op5", "remove"))
            .unwrap_err()
            .code,
        "forget-queued",
        "head only"
    );
    runtime.forget_confirm(&fa("op1", "remove")).unwrap();
    let status = runtime
        .forget_status(&["op1".into(), "op2".into(), "op4".into(), "op5".into()])
        .unwrap();
    assert_eq!(
        status["done"].as_array().unwrap().len(),
        3,
        "op1 and the joiners it covers"
    );
    let op2 = runtime.forget_request(&fa("op2", "remove")).unwrap();
    assert_eq!(op2.variables.outcome.as_deref(), Some("done-via"));
    assert_eq!(op2.variables.via.as_deref(), Some("op1"));
    // op5 is now the head; it was requested after the rotation, so it rotates again.
    let isolated = runtime.forget_isolate(&fa("op5", "remove")).unwrap();
    assert_eq!(isolated.variables.isolated_by.as_deref(), Some("rotated:2"));
}

#[test]
fn a_queued_request_older_than_a_rotation_is_superseded_not_rotated_again() {
    let world = World::new("superseded");
    let runtime = world.process();
    runtime.forget_request(&fa("op1", "remove")).unwrap();
    // A queued op recorded before op1's isolation (the epoch it saw is older).
    runtime
        .index
        .transact(|index| {
            let project = index.projects.values_mut().next().unwrap();
            let mut op = project.forget["op1"].clone();
            op.at += 10;
            project.forget.insert("op9".into(), op);
            Ok(())
        })
        .unwrap();
    runtime.forget_isolate(&fa("op1", "remove")).unwrap();
    runtime.forget_confirm(&fa("op1", "remove")).unwrap();
    let isolated = runtime.forget_isolate(&fa("op9", "remove")).unwrap();
    assert_eq!(
        isolated.variables.isolated_by.as_deref(),
        Some("superseded:1")
    );
    assert_eq!(epoch(&runtime), 1);
}

#[test]
fn a_requested_forget_can_be_cancelled_and_its_joiners_are_promoted() {
    let world = World::new("cancel");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.forget_request(&fa("op1", "remove")).unwrap();
    runtime.forget_request(&fa("op2", "remove")).unwrap();
    runtime.forget_request(&fa("op3", "remove")).unwrap();
    let cancelled = runtime.forget_cancel(&fa("op1", "remove")).unwrap();
    assert_eq!(vs(&cancelled), ("settled", None, Some("cancelled".into())));
    let promoted = runtime.forget_request(&fa("op2", "remove")).unwrap();
    assert_eq!(vs(&promoted), ("active", Some("requested"), None));
    let joiner = runtime.forget_request(&fa("op3", "remove")).unwrap();
    assert_eq!(joiner.variables.target.as_deref(), Some("op2"));
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap_err().code,
        "forget-pending",
        "still blocked by the promoted op"
    );
    runtime.forget_cancel(&fa("op2", "remove")).unwrap();
    runtime.forget_cancel(&fa("op3", "remove")).unwrap();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A),
        "old generation still valid"
    );
    runtime.forget_request(&fa("op4", "remove")).unwrap();
    runtime.forget_isolate(&fa("op4", "remove")).unwrap();
    let refused = runtime.forget_cancel(&fa("op4", "remove")).unwrap_err();
    assert_eq!(refused.code, "cancel-not-allowed", "not after isolation");
}

#[test]
fn forget_with_the_store_unavailable_isolates_and_keeps_tombstones_for_retry() {
    let world = World::new("forget-unavailable");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    *world.store.fail_set.lock().unwrap() = Some(StoreError::Unavailable(REASON_UNAVAILABLE));
    runtime.forget_request(&fa("op1", "remove")).unwrap();
    runtime.forget_isolate(&fa("op1", "remove")).unwrap();
    assert_eq!(
        tombstones(&runtime),
        1,
        "the stored credential is retry information"
    );
    runtime.forget_confirm(&fa("op1", "remove")).unwrap();
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().0,
        "none",
        "a recreated project at the same path inherits nothing"
    );
    *world.store.fail_set.lock().unwrap() = None;
    runtime.maintenance.reset_backoff();
    runtime.sweep();
    assert!(
        !world.store.contains_text("first-marker"),
        "deleted once the store is back"
    );
    assert_eq!(tombstones(&runtime), 0);
}

#[test]
fn forget_deletes_only_this_project_on_this_server() {
    let world = World::new("forget-exact");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    save(&runtime, &remote("a.py"), B);
    save(
        &runtime,
        &FileRef {
            root: "/p/other".into(),
            host_id: None,
            path: "a.py".into(),
        },
        "X=other-marker",
    );
    runtime.forget_request(&fa("op1", "remove")).unwrap();
    runtime.forget_isolate(&fa("op1", "remove")).unwrap();
    runtime.forget_confirm(&fa("op1", "remove")).unwrap();
    assert!(!world.store.contains_text("first-marker"));
    assert!(
        world.store.contains_text("second-marker"),
        "the remote project at the same path is untouched"
    );
    assert!(
        world.store.contains_text("other-marker"),
        "another project is untouched"
    );
}

#[test]
fn forget_interrupted_after_each_phase_resumes_from_the_index() {
    let world = World::new("forget-crash");
    let first = world.process();
    save(&first, &local("a.py"), A);
    first.forget_request(&fa("op1", "remove")).unwrap();
    drop(first);
    let second = world.process();
    let status = second.forget_status(&["op1".into()]).unwrap();
    assert_eq!(status["projects"][0]["ops"][0]["phase"], "requested");
    assert_eq!(
        eval(&second, &local("a.py")).unwrap_err().code,
        "forget-pending",
        "blocked by Rust without any page record"
    );
    second.forget_isolate(&fa("op1", "remove")).unwrap();
    drop(second);
    let third = world.process();
    assert_eq!(
        third.forget_status(&["op1".into()]).unwrap()["projects"][0]["ops"][0]["phase"],
        "isolated"
    );
    assert_eq!(
        vs(&third.forget_request(&fa("op1", "remove")).unwrap()).1,
        Some("isolated"),
        "the same op resumes, no rotation"
    );
    assert_eq!(epoch(&third), 1);
    third.forget_confirm(&fa("op1", "remove")).unwrap();
    drop(third);
    let fourth = world.process();
    assert_eq!(
        vs(&fourth.forget_request(&fa("op1", "remove")).unwrap())
            .2
            .as_deref(),
        Some("done"),
        "settlements are kept"
    );
}

#[test]
fn a_failed_request_write_changes_nothing() {
    let world = World::new("forget-unwritable");
    let runtime = world.process();
    save(&runtime, &local("a.py"), A);
    runtime.index.inject(&[index::Fault::MainRename]);
    assert_eq!(
        runtime
            .forget_request(&fa("op1", "remove"))
            .unwrap_err()
            .code,
        "index-unwritable"
    );
    assert_eq!(
        eval(&runtime, &local("a.py")).unwrap().1.as_deref(),
        Some(A),
        "no half-forgotten state"
    );
}

#[test]
fn a_gone_folder_is_recorded_by_the_status_check() {
    let world = World::new("folder-gone");
    let runtime = world.process();
    let mut args = fa("op1", "delete");
    args.folder_path = Some("/p/app".into());
    runtime.forget_request(&args).unwrap();
    // The test checker reports the folder absent.
    world.set_folder_check(maintenance::Check::Absent);
    let status = runtime.forget_status(&["op1".into()]).unwrap();
    assert_eq!(status["ops"][0]["folder"]["outcome"], "gone");
    // Gone lets a first-attempt delete isolate.
    assert_eq!(
        vs(&runtime.forget_isolate(&fa("op1", "delete")).unwrap()).1,
        Some("isolated")
    );
}

#[test]
fn an_unavailable_folder_check_is_reported_and_changes_nothing() {
    let world = World::new("folder-unavailable");
    let runtime = world.process();
    runtime.forget_request(&fa("op1", "delete")).unwrap();
    world.set_folder_check(maintenance::Check::Unavailable("permission"));
    let status = runtime.forget_status(&["op1".into()]).unwrap();
    assert_eq!(status["ops"][0]["folder"]["outcome"], "pending");
    assert_eq!(status["ops"][0]["folder"]["check"], "unavailable");
    assert_eq!(status["ops"][0]["folder"]["reason"], "permission");
}

// ---- destination binding (M5) ----

#[test]
fn a_changed_ssh_destination_blocks_until_rebound_and_copy_moves_the_variables() {
    let world = World::new("rebind");
    let runtime = world.process();
    save(&runtime, &remote("a.py"), A);
    world
        .probes
        .destinations
        .lock()
        .unwrap()
        .insert("h1".into(), destination("bob", "db2.example", 2222));
    let block = eval(&runtime, &remote("a.py")).unwrap_err();
    assert_eq!(block.code, "destination-changed");
    let detail = block.detail.unwrap();
    assert!(
        detail["old"]
            .as_str()
            .unwrap()
            .contains("alice@db1.example:22")
            && detail["new"]
                .as_str()
                .unwrap()
                .contains("bob@db2.example:2222")
    );
    let ident = runtime.ident(&remote("a.py")).unwrap();
    assert_eq!(
        runtime
            .rebind(
                &ident,
                "copy",
                Some("wrong"),
                detail["newDigest"].as_str().unwrap()
            )
            .unwrap_err()
            .code,
        "stale-state"
    );
    runtime
        .rebind(
            &ident,
            "copy",
            detail["oldDigest"].as_str(),
            detail["newDigest"].as_str().unwrap(),
        )
        .unwrap();
    assert_eq!(
        eval(&runtime, &remote("a.py")).unwrap().1.as_deref(),
        Some(A)
    );
    assert_eq!(
        world.store.map.lock().unwrap().len(),
        1,
        "the old copy is deleted after the new one is verified"
    );
}

#[test]
fn rebinding_fresh_drops_the_old_variables() {
    let world = World::new("rebind-fresh");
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
    runtime
        .rebind(
            &ident,
            "fresh",
            detail["oldDigest"].as_str(),
            detail["newDigest"].as_str().unwrap(),
        )
        .unwrap();
    assert_eq!(eval(&runtime, &remote("a.py")).unwrap().0, "none");
    assert!(!world.store.contains_text("first-marker"));
}

#[test]
fn an_unknown_destination_blocks() {
    let world = World::new("dest-unknown");
    let runtime = world.process();
    world.probes.destinations.lock().unwrap().clear();
    assert_eq!(
        eval(&runtime, &remote("a.py")).unwrap_err().code,
        "destination-unknown"
    );
}

// ---- secrets ----

#[test]
fn secret_bytes_are_zeroed_before_release_and_never_printed() {
    let tag = secret::observer::fresh_tag();
    let secret = SecretBytes::copy_of("test.secret", b"marker-value");
    assert_eq!(format!("{secret:?}"), "[redacted]");
    assert!(
        secret.ct_eq(b"marker-value") && !secret.ct_eq(b"marker-valuX") && !secret.ct_eq(b"short")
    );
    drop(secret);
    assert!(secret::observer::zeroed(tag, "test.secret"));
    let records = secret::observer::records(tag);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].len, 12);
    secret::observer::set_tag(0);
}

/// The stored value is serialised straight into one buffer (a debug assertion checks it never
/// reallocates), reads back exactly, and that buffer is zeroed when dropped.
#[test]
fn stored_values_round_trip_and_their_buffer_is_zeroed() {
    let tag = secret::observer::fresh_tag();
    let bells = "\u{7}".repeat(300);
    for text in [
        "",
        "A=1",
        "A=\"quoted\"\\back\nB=\u{1}\u{1f}ctl\tTAB",
        bells.as_str(),
        "é=ü\u{1F600}",
    ] {
        let raw = encode_stored(7, "w-test", text);
        let (rev, _, vars) = parse_stored(&raw).expect("parses");
        assert_eq!(rev, 7);
        assert!(vars.as_str() == text);
    }
    assert!(secret::observer::zeroed(tag, "stored.raw"));
    secret::observer::set_tag(0);
}

/// The `.env` file's text is held as a secret while it is parsed, so it is zeroed afterwards.
#[test]
fn the_dotenv_text_is_zeroed_after_parsing() {
    let dir = std::env::temp_dir().join(format!("still-dotenv-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(".env"), "FROM_FILE=1\n").unwrap();
    let tag = secret::observer::fresh_tag();
    let vars = launch::project_env(&dir, true, "EXTRA=2");
    assert_eq!(
        vars.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(),
        ["FROM_FILE", "EXTRA"]
    );
    drop(vars);
    assert!(
        secret::observer::zeroed(tag, "dotenv.text") && secret::observer::zeroed(tag, "env.value")
    );
    secret::observer::set_tag(0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reasons_are_fixed_phrases_without_values() {
    for reason in [
        REASON_UNAVAILABLE,
        REASON_LOCKED,
        REASON_REFUSED,
        REASON_TOO_LONG,
        REASON_MISMATCH,
        REASON_UNREADABLE,
        REASON_AMBIGUOUS,
        REASON_MISSING,
        REASON_SESSION_ENDED,
        REASON_STALE,
    ] {
        assert!(!reason.contains('='));
    }
}

#[test]
fn debug_output_of_secret_bearing_types_is_redacted() {
    let legacy = old(Some("--marker-args"), Some("T=marker-env"));
    assert!(!format!("{legacy:?}").contains("marker"));
    let inspect = Inspect {
        state: "secure",
        block: None,
        text: Some(secret::SecretText(SecretBytes::copy_of(
            "test",
            b"T=marker",
        ))),
        rev: 1,
        dotenv: true,
        destination: None,
        legacy: None,
        revision: None,
    };
    assert!(!format!("{inspect:?}").contains("marker"));
}

#[test]
fn the_windows_length_limit_applies_to_the_wrapped_value_only_on_windows() {
    assert!(!store::too_long(&"x".repeat(WINDOWS_LIMIT)));
    assert_eq!(
        store::too_long(&"x".repeat(WINDOWS_LIMIT + 1)),
        cfg!(windows)
    );
    assert_eq!(
        store::too_long(&"😀".repeat(WINDOWS_LIMIT / 2 + 1)),
        cfg!(windows)
    );
    let wrapped = encode_stored(1, "w-test", &"x".repeat(WINDOWS_LIMIT - 5));
    assert_eq!(
        store::too_long(wrapped.as_str()),
        cfg!(windows),
        "the wrapping counts towards the limit"
    );
}

#[test]
fn stored_values_parse_only_as_version_2() {
    let raw = encode_stored(3, "w-test", A);
    let (rev, _, text) = parse_stored(&raw).unwrap();
    assert_eq!((rev, text.as_str()), (3, A));
    assert!(parse_stored(&SecretBytes::copy_of(
        "t",
        br#"{"v":1,"rev":1,"vars":"X=1"}"#
    ))
    .is_none());
    assert!(parse_stored(&SecretBytes::copy_of("t", b"garbage")).is_none());
}

// ---- the real credential store (disposable entries; never prints values) ----

const TEST_SERVICE: &str = "dev.still.editor.test-runenv";

#[test]
fn real_store_first_save_update_readback_and_delete() {
    let name = "real_store_first_save_update_readback_and_delete";
    let store = store::Keyring {
        service: TEST_SERVICE.into(),
    };
    let entry = format!("runenv:test:{}", std::process::id());
    let _ = store.delete(&entry);
    match store.get(&entry) {
        Err(StoreError::Unavailable(reason)) | Err(StoreError::Unreadable(reason)) => {
            return skipped(name, &format!("no usable credential store here ({reason})"))
        }
        Ok(Some(_)) => panic!("the disposable entry should not exist"),
        Ok(None) => {}
    }
    if let Err(StoreError::Unavailable(reason)) = store.set(&entry, "first-value") {
        return skipped(
            name,
            &format!("the credential store refused the first write ({reason})"),
        );
    }
    assert!(store.get(&entry).unwrap().unwrap().ct_eq(b"first-value"));
    store.set(&entry, "second-value").expect("update");
    assert!(store.get(&entry).unwrap().unwrap().ct_eq(b"second-value"));
    store.delete(&entry).unwrap();
    assert!(store.get(&entry).unwrap().is_none());
    store.delete(&entry).expect("deleting twice is fine");
    println!("EVIDENCE {name}: first save, update, read back and delete all worked");
}

#[test]
fn real_store_save_resolve_redeem_and_forget() {
    let name = "real_store_save_resolve_redeem_and_forget";
    let probe = store::Keyring {
        service: TEST_SERVICE.into(),
    };
    let check = format!("runenv:probe:{}", std::process::id());
    if let Err(StoreError::Unavailable(reason)) | Err(StoreError::Unreadable(reason)) = probe
        .set(&check, "probe")
        .and_then(|()| probe.delete(&check))
    {
        return skipped(
            name,
            &format!("the credential store can't be written ({reason})"),
        );
    }
    let world = World::new("real");
    let runtime = Runtime::new(
        Box::new(store::Keyring {
            service: TEST_SERVICE.into(),
        }),
        world.dir.clone(),
        Box::new(SharedProbes(world.probes.clone())),
        Box::new(SharedClock(world.clock.clone())),
    );
    let file = FileRef {
        root: format!("/still-test/{}", std::process::id()),
        host_id: None,
        path: "run.py".into(),
    };
    let ident = runtime.ident(&file).unwrap();
    assert_eq!(
        runtime.save(&ident, None, A, 0, None).unwrap().state,
        "secure"
    );
    let resolved = launch::resolve(
        &runtime,
        &file,
        &launch::LaunchRequest {
            kind: "run".into(),
            target: "local".into(),
            memory: false,
        },
        None,
    );
    assert_eq!(resolved.state, "secure");
    let permit = launch::redeem(
        &runtime,
        resolved.token.as_deref().unwrap(),
        None,
        launch::Actual {
            file: &file,
            op: launch::Op::Run,
            target: "local",
        },
    )
    .expect("fresh credential redeems");
    assert_eq!(permit.text(), A);
    drop(permit);
    let mut args = fa("real-op", "remove");
    args.root = file.root.clone();
    runtime.forget_request(&args).unwrap();
    runtime.forget_isolate(&args).unwrap();
    assert_eq!(
        runtime
            .index
            .locked(|index| index
                .projects
                .values()
                .map(|p| p.tombstones.len())
                .sum::<usize>())
            .unwrap(),
        0,
        "deleted and read back"
    );
    runtime.forget_confirm(&args).unwrap();
    println!("EVIDENCE {name}: saved, resolved, re-read at redemption, forgotten and checked");
}

#[test]
fn real_store_changed_credential_is_refused_at_redemption() {
    let name = "real_store_changed_credential_is_refused_at_redemption";
    let probe = store::Keyring {
        service: TEST_SERVICE.into(),
    };
    let check = format!("runenv:probe2:{}", std::process::id());
    if let Err(StoreError::Unavailable(reason)) | Err(StoreError::Unreadable(reason)) = probe
        .set(&check, "probe")
        .and_then(|()| probe.delete(&check))
    {
        return skipped(
            name,
            &format!("the credential store can't be written ({reason})"),
        );
    }
    let world = World::new("real-fresh");
    let runtime = Runtime::new(
        Box::new(store::Keyring {
            service: TEST_SERVICE.into(),
        }),
        world.dir.clone(),
        Box::new(SharedProbes(world.probes.clone())),
        Box::new(SharedClock(world.clock.clone())),
    );
    let file = FileRef {
        root: format!("/still-test-fresh/{}", std::process::id()),
        host_id: None,
        path: "run.py".into(),
    };
    let ident = runtime.ident(&file).unwrap();
    runtime.save(&ident, None, A, 0, None).unwrap();
    let resolved = launch::resolve(
        &runtime,
        &file,
        &launch::LaunchRequest {
            kind: "run".into(),
            target: "local".into(),
            memory: false,
        },
        None,
    );
    let entry = name_of(&runtime, &file);
    probe
        .set(&entry, encode_stored(1, "w-test", B).as_str())
        .unwrap();
    let refused = launch::redeem(
        &runtime,
        resolved.token.as_deref().unwrap(),
        None,
        launch::Actual {
            file: &file,
            op: launch::Op::Run,
            target: "local",
        },
    )
    .unwrap_err();
    assert_eq!(refused.code, "credential-changed");
    let _ = probe.delete(&entry);
    println!("EVIDENCE {name}: a credential changed outside Still was refused at redemption");
}

// ---- the real Linux Secret Service: two matching items, and a locked collection ----

/// A direct Secret Service connection for the edge-case tests. Prompts are refused at once, so a
/// test never waits on one.
#[cfg(target_os = "linux")]
mod real_ss {
    use super::*;
    use dbus_secret_service::{EncryptionType, SecretService};

    pub fn connect() -> Option<SecretService> {
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
        SecretService::connect_with_max_prompt_timeout(EncryptionType::Dh, 0).ok()
    }
    /// The attributes keyring gives Still's run-variable credentials (see `store::Keyring`).
    pub fn attributes<'a>(service: &'a str, name: &'a str) -> HashMap<&'a str, &'a str> {
        HashMap::from([
            ("service", service),
            ("username", name),
            ("target", "default"),
            ("application", "rust-keyring"),
        ])
    }
    pub fn count(ss: &SecretService, service: &str, name: &str) -> usize {
        let found = ss.search_items(attributes(service, name)).expect("search");
        found.locked.len() + found.unlocked.len()
    }
    /// Adds a second item with exactly the same attributes in another collection (the in-memory
    /// "session" collection, which needs no prompt), so a search finds two.
    pub fn add_duplicate(
        ss: &SecretService,
        service: &str,
        name: &str,
        value: &str,
    ) -> Result<(), String> {
        let default = ss
            .get_default_collection()
            .map_err(|error| format!("default collection: {error}"))?;
        let default_path = default.path.clone();
        let other = ss
            .get_all_collections()
            .map_err(|error| format!("collections: {error}"))?
            .into_iter()
            .find(|collection| {
                collection.path != default_path && collection.path.to_string().ends_with("/session")
            })
            .ok_or("no second collection that needs no prompt")?;
        other
            .create_item(
                "still duplicate (test)",
                attributes(service, name),
                value.as_bytes(),
                false,
                "text/plain",
            )
            .map_err(|error| format!("create: {error}"))?;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[test]
fn real_secret_service_two_matching_items_need_confirmation_then_are_all_replaced() {
    let name_of_test =
        "real_secret_service_two_matching_items_need_confirmation_then_are_all_replaced";
    let probe = store::Keyring {
        service: TEST_SERVICE.into(),
    };
    let check = format!("runenv:probe3:{}", std::process::id());
    if let Err(StoreError::Unavailable(reason)) | Err(StoreError::Unreadable(reason)) = probe
        .set(&check, "probe")
        .and_then(|()| probe.delete(&check))
    {
        return skipped(
            name_of_test,
            &format!("the credential store can't be written ({reason})"),
        );
    }
    let Some(ss) = real_ss::connect() else {
        return skipped(name_of_test, "no Secret Service connection");
    };
    let world = World::new("real-ambiguous");
    let runtime = Runtime::new(
        Box::new(store::Keyring {
            service: TEST_SERVICE.into(),
        }),
        world.dir.clone(),
        Box::new(SharedProbes(world.probes.clone())),
        Box::new(SharedClock(world.clock.clone())),
    );
    let file = FileRef {
        root: format!("/still-test-ambiguous/{}", std::process::id()),
        host_id: None,
        path: "run.py".into(),
    };
    let ident = runtime.ident(&file).unwrap();
    assert_eq!(
        runtime.save(&ident, None, A, 0, None).unwrap().state,
        "secure"
    );
    let entry = name_of(&runtime, &file);
    if let Err(why) = real_ss::add_duplicate(
        &ss,
        TEST_SERVICE,
        &entry,
        encode_stored(1, "w-test", B).as_str(),
    ) {
        let _ = probe.delete_all(&entry);
        return skipped(
            name_of_test,
            &format!("couldn't create a second matching item ({why})"),
        );
    }
    assert_eq!(
        real_ss::count(&ss, TEST_SERVICE, &entry),
        2,
        "two real items match"
    );

    // Read: unreadable (ambiguous), never one of the two picked silently; no ticket.
    let block = runtime.evaluate(&ident, None).err().expect("blocked");
    assert_eq!(
        (block.code, block.reason),
        ("unreadable", Some(REASON_AMBIGUOUS))
    );
    let resolved = launch::resolve(
        &runtime,
        &file,
        &launch::LaunchRequest {
            kind: "run".into(),
            target: "local".into(),
            memory: false,
        },
        None,
    );
    assert!(resolved.token.is_none(), "no ticket for an ambiguous entry");

    // Replacing needs the explicit confirmation token; without it, or with a wrong one, nothing changes.
    let refused = runtime
        .save(&ident, None, "API_TOKEN=third", 1, None)
        .unwrap_err();
    assert_eq!(refused.code, "replace-confirmation-needed");
    let refused = runtime
        .save(&ident, None, "API_TOKEN=third", 1, Some("items:wrong"))
        .unwrap_err();
    assert_eq!(refused.code, "replace-confirmation-needed");
    assert_eq!(
        real_ss::count(&ss, TEST_SERVICE, &entry),
        2,
        "both items untouched without confirmation"
    );
    let token = probe
        .unreadable_token(&entry)
        .expect("a token describing both items");
    assert!(token.starts_with("items:"));

    // Confirmed: every matching item is deleted, none remain, then the new value is written once.
    assert_eq!(
        runtime
            .save(&ident, None, "API_TOKEN=third", 1, Some(&token))
            .unwrap()
            .state,
        "secure"
    );
    assert_eq!(
        real_ss::count(&ss, TEST_SERVICE, &entry),
        1,
        "exactly one item after the replacement"
    );
    let (rev, _, vars) = parse_stored(&probe.get(&entry).unwrap().unwrap()).unwrap();
    assert!(vars.as_str() == "API_TOKEN=third" && rev >= 1);
    let resolved = launch::resolve(
        &runtime,
        &file,
        &launch::LaunchRequest {
            kind: "run".into(),
            target: "local".into(),
            memory: false,
        },
        None,
    );
    assert_eq!(resolved.state, "secure");

    // Deleting all matches directly: duplicates again, then `delete_all` leaves none.
    real_ss::add_duplicate(&ss, TEST_SERVICE, &entry, "x").unwrap();
    assert_eq!(real_ss::count(&ss, TEST_SERVICE, &entry), 2);
    probe
        .delete_all(&entry)
        .expect("delete every match, then check");
    assert_eq!(
        real_ss::count(&ss, TEST_SERVICE, &entry),
        0,
        "no matching item remains"
    );
    println!("EVIDENCE {name_of_test}: two real items were refused, replaced only with confirmation, and all deleted");
}

#[cfg(target_os = "linux")]
#[test]
fn real_secret_service_locked_collection_fails_closed_and_keeps_the_stored_value() {
    let name_of_test =
        "real_secret_service_locked_collection_fails_closed_and_keeps_the_stored_value";
    let probe = store::Keyring {
        service: TEST_SERVICE.into(),
    };
    let check = format!("runenv:probe4:{}", std::process::id());
    if let Err(StoreError::Unavailable(reason)) | Err(StoreError::Unreadable(reason)) = probe
        .set(&check, "probe")
        .and_then(|()| probe.delete(&check))
    {
        return skipped(
            name_of_test,
            &format!("the credential store can't be written ({reason})"),
        );
    }
    let Some(password) = std::env::var_os("STILL_TEST_KEYRING_PASSWORD") else {
        return skipped(
            name_of_test,
            "STILL_TEST_KEYRING_PASSWORD isn't set, so the collection couldn't be unlocked again",
        );
    };
    let Some(ss) = real_ss::connect() else {
        return skipped(name_of_test, "no Secret Service connection");
    };
    let world = World::new("real-locked");
    let runtime = Runtime::new(
        Box::new(store::Keyring {
            service: TEST_SERVICE.into(),
        }),
        world.dir.clone(),
        Box::new(SharedProbes(world.probes.clone())),
        Box::new(SharedClock(world.clock.clone())),
    );
    let file = FileRef {
        root: format!("/still-test-locked/{}", std::process::id()),
        host_id: None,
        path: "run.py".into(),
    };
    let ident = runtime.ident(&file).unwrap();
    assert_eq!(
        runtime.save(&ident, None, A, 0, None).unwrap().state,
        "secure"
    );
    let entry = name_of(&runtime, &file);
    let before = probe.get(&entry).unwrap().unwrap();
    let before_digest = sha256(before.as_bytes());
    drop(before);

    /// Unlocks the login collection again however the test ends: the daemon is replaced by one
    /// started with `--unlock` (the keyring file on disk is what survives).
    struct Unlock(std::ffi::OsString);
    impl Drop for Unlock {
        fn drop(&mut self) {
            use std::io::Write;
            if let Ok(mut child) = std::process::Command::new("gnome-keyring-daemon")
                .args(["--replace", "--unlock", "--components=secrets"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(self.0.as_encoded_bytes());
                }
                let _ = child.wait();
            }
        }
    }
    let default = ss.get_default_collection().expect("default collection");
    default.lock().expect("lock the collection");
    let unlock = Unlock(password);
    assert!(default.is_locked().unwrap(), "really locked");

    // Every store call is bounded: a call that waited on a prompt would fail the test, not hang it.
    let bounded = |what: &'static str, run: Box<dyn FnOnce() -> String + Send>| -> String {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(run());
        });
        receiver
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|_| panic!("{what} waited on a prompt for 30 s"))
    };
    let raw = store::Keyring {
        service: TEST_SERVICE.into(),
    };
    let name = entry.clone();
    let read = bounded(
        "get",
        Box::new(move || format!("{:?}", raw.get(&name).map(|value| value.is_some()))),
    );
    assert!(
        read.starts_with("Err(Unavailable"),
        "a locked collection is unavailable, not empty: {read}"
    );

    // Fail-closed: no value, no ticket, no fallback to anything older.
    let block = runtime
        .evaluate(&ident, None)
        .err()
        .expect("blocked while locked");
    assert_eq!(block.code, "unavailable");
    let resolved = launch::resolve(
        &runtime,
        &file,
        &launch::LaunchRequest {
            kind: "run".into(),
            target: "local".into(),
            memory: false,
        },
        None,
    );
    assert!(
        resolved.token.is_none(),
        "no ticket while the collection is locked"
    );

    // A save while locked can't overwrite the stored item: it becomes session-only, as documented.
    let saved = runtime.save(&ident, None, B, 1, None).unwrap();
    assert_eq!(saved.state, "session");
    assert!(
        default.is_locked().unwrap(),
        "still locked: nothing unlocked it behind the person's back"
    );

    // Unlocked again: the stored item is exactly what it was before.
    drop(unlock);
    drop(default);
    drop(ss);
    // The replacement daemon may take a moment to answer and unlock (bounded wait).
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let unlocked = loop {
        let state = real_ss::connect()
            .and_then(|ss| ss.get_default_collection().ok().map(|c| c.is_locked().ok()))
            .flatten();
        if state == Some(false) || std::time::Instant::now() > deadline {
            break state == Some(false);
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(unlocked, "unlocked again");
    let after = probe.get(&entry).unwrap().expect("still stored");
    assert_eq!(
        sha256(after.as_bytes()),
        before_digest,
        "the stored value was preserved"
    );
    drop(after);
    let _ = probe.delete_all(&entry);
    println!("EVIDENCE {name_of_test}: a locked collection blocked reads, tickets and overwrites, and the stored value survived");
}

/// Linux: without a session bus the Secret Service is unavailable (never the kernel keyring).
#[cfg(target_os = "linux")]
#[test]
fn linux_without_a_session_bus_the_store_is_unavailable() {
    if let Some(nonce) = std::env::var_os("STILL_RUNENV_CHILD") {
        let store = store::Keyring {
            service: TEST_SERVICE.into(),
        };
        assert_eq!(
            store.get("runenv:test:child").unwrap_err(),
            StoreError::Unavailable(REASON_UNAVAILABLE)
        );
        assert_eq!(
            store.set("runenv:test:child", "value").unwrap_err(),
            StoreError::Unavailable(REASON_UNAVAILABLE)
        );
        // Printed only after the assertions: proves this body ran.
        println!("CHILD-RAN {}", nonce.to_string_lossy());
        return;
    }
    let nonce = hex(SecretBytes::random("nonce", 8).as_bytes());
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "run_env::tests::linux_without_a_session_bus_the_store_is_unavailable",
            "--test-threads=1",
            "--nocapture",
        ])
        .env("STILL_RUNENV_CHILD", &nonce)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(
        stdout.contains(&format!("CHILD-RAN {nonce}")),
        "the child's test body must have run"
    );
    assert!(
        stdout.contains("1 passed"),
        "exactly the intended test ran in the child"
    );
}

/// Linux: AI keys and database passwords stay in the kernel keyring (keyring's default before
/// this change); only run variables use the Secret Service.
#[cfg(target_os = "linux")]
#[test]
fn linux_keys_keep_their_store() {
    keep_default_store();
    let entry = keyring::Entry::new(TEST_SERVICE, "probe").unwrap();
    assert!(entry
        .get_credential()
        .downcast_ref::<keyring::keyutils::KeyutilsCredential>()
        .is_some());
}

/// Windows: a value over the Credential Manager's limit is refused by keyring itself (not only by
/// Still's own pre-check), and maps to the too-long reason, never to a silent truncation.
#[cfg(windows)]
#[test]
fn windows_oversize_values_are_refused_by_the_credential_manager() {
    let name = "windows_oversize_values_are_refused_by_the_credential_manager";
    let entry = keyring::Entry::new(
        TEST_SERVICE,
        &format!("runenv:oversize:{}", std::process::id()),
    )
    .unwrap();
    match entry.set_password(&"x".repeat(WINDOWS_LIMIT + 1)) {
        Err(error @ keyring::Error::TooLong(..)) => assert_eq!(
            store::StoreError::Unavailable(REASON_TOO_LONG),
            store_error(error)
        ),
        Err(keyring::Error::NoStorageAccess(_)) | Err(keyring::Error::PlatformFailure(_)) => {
            return skipped(name, "the Credential Manager can't be used here")
        }
        other => panic!("expected TooLong, got {:?}", other.map(|_| ())),
    }
    let store = store::Keyring {
        service: TEST_SERVICE.into(),
    };
    assert_eq!(
        store
            .set("runenv:oversize:pre", &"x".repeat(WINDOWS_LIMIT + 1))
            .unwrap_err(),
        StoreError::Unavailable(REASON_TOO_LONG)
    );
    println!("EVIDENCE {name}: refused by keyring and by Still's check");
}

#[cfg(windows)]
fn store_error(error: keyring::Error) -> StoreError {
    store::map_error_for_tests(error)
}
