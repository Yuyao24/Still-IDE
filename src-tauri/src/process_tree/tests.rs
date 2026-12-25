use super::*;
use std::path::{Path, PathBuf};

/// A folder of this test's own, removed afterwards.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("still-tree-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read_all(mut output: Output) -> String {
    let mut bytes = Vec::new();
    let _ = output.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

fn run(command: &mut Command, stop: impl Fn() -> bool) -> (Ended<String, String>, Duration) {
    let started = Instant::now();
    let tree = Tree::spawn(piped(command)).unwrap();
    (supervise(tree, stop, || {}, read_all, read_all), started.elapsed())
}

/// Whether the file stops growing: every process in these tests adds to it as long as it lives.
fn quiet(beats: &Path) -> bool {
    let size = || std::fs::metadata(beats).map(|data| data.len()).unwrap_or(0);
    // One write may already have been under way.
    thread::sleep(Duration::from_millis(300));
    let before = size();
    thread::sleep(Duration::from_millis(1500));
    size() == before
}

#[cfg(unix)]
fn wait_for(path: &Path) {
    let end = Instant::now() + Duration::from_secs(20);
    while !std::fs::metadata(path).is_ok_and(|data| data.len() > 0) {
        assert!(Instant::now() < end, "{} never appeared", path.display());
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
mod unix {
    use super::*;

    /// Writes a beat every 0.1 s for up to 30 s, holding the output pipe open.
    const BEAT: &str = "i=0; while [ $i -lt 300 ]; do echo . >> beats; sleep 0.1; i=$((i+1)); done";

    fn sh(folder: &Folder, script: &str) -> Command {
        let mut command = crate::process::command("sh", &folder.0);
        command.args(["-c", script]);
        command
    }

    #[test]
    fn stop_ends_what_the_program_started() {
        let folder = Folder::new("children");
        let beats = folder.0.join("beats");
        // The program waits for its child, which has a child of its own.
        let (ended, took) = run(&mut sh(&folder, &format!("echo hello; sh -c '{BEAT}; true' & wait")), || beats.exists());
        assert!(ended.stopped && ended.code.is_none());
        assert_eq!(ended.stdout, "hello\n");
        assert!(took < Duration::from_secs(5), "took {took:?}");
        assert!(quiet(&beats), "the child kept running");
    }

    #[test]
    fn stop_ends_children_in_their_own_process_group() {
        let folder = Folder::new("groups");
        let beats = folder.0.join("beats");
        // Job control gives each background program a group, as `timeout` does for itself.
        let mut command = crate::process::command("bash", &folder.0);
        command.args(["-c", &format!("set -m; ({BEAT}) & wait")]);
        let (ended, took) = run(&mut command, || beats.exists());
        assert!(ended.stopped);
        assert!(took < Duration::from_secs(5), "took {took:?}");
        assert!(quiet(&beats), "the child kept running");
    }

    #[test]
    fn stop_works_after_the_program_left_a_child_behind() {
        let folder = Folder::new("left-behind");
        let beats = folder.0.join("beats");
        let started = Instant::now();
        // The program is gone at once; its child holds the output.
        let (ended, took) = run(&mut sh(&folder, &format!("({BEAT}) & exit 0")), || started.elapsed() > Duration::from_secs(1));
        assert!(ended.stopped);
        assert!(took < Duration::from_secs(5), "took {took:?}");
        assert!(quiet(&beats), "the child kept running");
    }

    #[test]
    fn output_from_a_child_left_behind_is_still_shown() {
        let folder = Folder::new("late-output");
        let exited = AtomicBool::new(false);
        let tree = Tree::spawn(piped(&mut sh(&folder, "(sleep 0.5; echo late) & echo early; exit 3"))).unwrap();
        let ended = supervise(tree, || false, || exited.store(true, Ordering::Relaxed), read_all, read_all);
        assert!(exited.load(Ordering::Relaxed));
        assert_eq!((ended.stopped, ended.code, ended.stdout.as_str()), (false, Some(3), "early\nlate\n"));
    }

    #[test]
    fn a_background_program_that_lets_go_of_the_output_is_left_alone() {
        let folder = Folder::new("daemon");
        let (ended, took) = run(&mut sh(&folder, "(sleep 1; echo alive > alive) > /dev/null 2>&1 & echo started"), || false);
        assert_eq!((ended.stopped, ended.code), (false, Some(0)));
        assert!(took < Duration::from_millis(900), "took {took:?}");
        wait_for(&folder.0.join("alive"));
    }

    #[test]
    fn a_program_in_its_own_session_cannot_hold_up_stop() {
        let folder = Folder::new("escaped");
        let ready = folder.0.join("ready");
        // Perl is on macOS and on Linux; setsid(1) is only on Linux.
        let script = r#"perl -MPOSIX -e 'exit if fork; POSIX::setsid(); open F, ">ready"; print F $$; close F; $| = 1; for (1..200) { print "x" x 9000; select undef, undef, undef, 0.02 }'; wait"#;
        let (ended, took) = run(&mut sh(&folder, script), || std::fs::metadata(&ready).is_ok_and(|data| data.len() > 0));
        assert!(ended.stopped);
        assert!(took < Duration::from_secs(5), "took {took:?}");
    }

    #[test]
    fn dropping_a_tree_stops_it() {
        let folder = Folder::new("dropped");
        let beats = folder.0.join("beats");
        let tree = Tree::spawn(&mut sh(&folder, &format!("({BEAT}) & wait"))).unwrap();
        wait_for(&beats);
        drop(tree);
        assert!(quiet(&beats), "the child kept running");
    }

    #[test]
    fn exit_codes_large_output_and_missing_programs() {
        let folder = Folder::new("plain");
        let (ended, _) = run(&mut sh(&folder, "head -c 3000000 /dev/zero | tr '\\0' x; echo oops >&2; exit 7"), || false);
        assert_eq!((ended.stopped, ended.code, ended.stdout.len(), ended.stderr.as_str()), (false, Some(7), 3_000_000, "oops\n"));
        let (ended, _) = run(&mut sh(&folder, "kill -9 $$"), || false);
        assert_eq!((ended.stopped, ended.code), (false, None));
        let missing = Tree::spawn(&mut crate::process::command("still-no-such-program", &folder.0));
        assert_eq!(missing.err().map(|error| error.kind()), Some(io::ErrorKind::NotFound));
    }
}

#[cfg(windows)]
mod windows {
    use super::*;

    /// A batch file that writes a beat every second for up to 60 s (ping is the wait). Not PowerShell:
    /// several starting at once can take 20 s on a busy machine.
    const BEAT: &str = "@for /l %%i in (1,1,60) do @(echo .>>beats& ping -n 2 127.0.0.1 >nul)\r\n";

    /// cmd that starts another cmd sharing its output; `/b` doesn't wait for it.
    fn cmd(folder: &Folder, wait: bool) -> Command {
        std::fs::write(folder.0.join("beat.cmd"), BEAT).unwrap();
        let child = "cmd /c beat.cmd";
        std::fs::write(folder.0.join("run.cmd"), if wait { format!("@{child}\r\n") } else { format!("@start /b {child}\r\n@exit /b 0\r\n") }).unwrap();
        let mut command = crate::process::command("cmd", &folder.0);
        command.args(["/c", "run.cmd"]);
        command
    }

    #[test]
    fn windows_stop_ends_what_the_program_started() {
        let folder = Folder::new("children");
        let beats = folder.0.join("beats");
        let (ended, _) = run(&mut cmd(&folder, true), || beats.exists());
        assert!(ended.stopped);
        assert!(quiet(&beats), "the child kept running");
    }

    #[test]
    fn windows_stop_works_after_the_program_left_a_child_behind() {
        let folder = Folder::new("left-behind");
        let beats = folder.0.join("beats");
        let (ended, _) = run(&mut cmd(&folder, false), || beats.exists());
        assert!(ended.stopped);
        assert!(quiet(&beats), "the child kept running");
    }

    #[test]
    fn windows_exit_code_and_output() {
        let folder = Folder::new("plain");
        let mut command = crate::process::command("cmd", &folder.0);
        command.args(["/c", "echo hello& exit 7"]);
        let (ended, _) = run(&mut command, || false);
        assert_eq!((ended.stopped, ended.code, ended.stdout.trim()), (false, Some(7), "hello"));
    }
}
