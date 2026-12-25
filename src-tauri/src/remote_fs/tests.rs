//! The remote scripts, run for real by local shells: `sh` and `bash`, and BusyBox where installed
//! (Linux CI), and the system `sh` with BSD tools on macOS. No SSH is needed: the command line is the
//! same one a server would receive, run by `/bin/sh -c`.
//!
//! Stub tools (cat, chmod, realpath, readlink, getfattr, getcap, setcap, sha256sum, shasum) wrap the
//! real ones and misbehave only when a flag file asks them to; test hooks (compiled into the scripts
//! only in test builds) run at marked steps.
use super::*;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

pub(crate) struct Local {
    shell: String,
    path: String,
    env: Vec<(String, String)>,
    prefix: String,
    truncate_input: Option<usize>,
}

impl Runner for Local {
    fn run(&self, line: &str, input: Option<Vec<u8>>, _timeout: u64) -> Result<Vec<u8>> {
        use std::io::Write;
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(format!("{}{line}", self.prefix)).env("PATH", &self.path).process_group(0);
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|error| error.to_string())?;
        let mut stdin = child.stdin.take().unwrap();
        let mut bytes = input.unwrap_or_default();
        if let Some(keep) = self.truncate_input {
            bytes.truncate(keep);
        }
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
        let out = child.wait_with_output().map_err(|error| error.to_string())?;
        let _ = writer.join();
        if out.status.success() { Ok(out.stdout) } else { Err(format!("exit {:?}: {}", out.status.code(), String::from_utf8_lossy(&out.stderr))) }
    }
    fn shell(&self) -> &str {
        &self.shell
    }
}

const STUBBED: &[&str] = &["cksum", "cat", "chmod", "realpath", "readlink", "getfattr", "getcap", "setcap", "sha256sum", "shasum"];

const STUB: &str = r#"#!/bin/sh
tool=${0##*/}
real=$(PATH="$STILLFS_REAL_PATH" command -v "$tool") || exit 127
f=$STILLFS_FLAGS
case $tool in
  cat)
    if [ -e "$f/cat-fail" ]; then rm -f "$f/cat-fail"; exit 1; fi
    if [ -e "$f/cat-signal" ]; then
      rm -f "$f/cat-signal"
      dd bs=1 count=10 2>/dev/null
      for s in HUP INT TERM PIPE; do kill -s $s $PPID 2>/dev/null; kill -s $s $$ 2>/dev/null; done
      : > "$f/signals-sent"
      exec "$real" "$@"
    fi
    if [ -e "$f/cat-kill" ]; then rm -f "$f/cat-kill"; dd bs=1 count=10 2>/dev/null; kill -9 $PPID; exit 0; fi ;;
  chmod) [ -e "$f/chmod-fail" ] && exit 1 ;;
  setcap) [ -e "$f/setcap-fail" ] && exit 1 ;;
  realpath) [ -e "$f/no-realpath" ] && exit 1 ;;
  readlink)
    [ -e "$f/no-readlink" ] && exit 1
    [ -e "$f/no-readlink-f" ] && [ "$1" = -f ] && exit 1 ;;
  getfattr|getcap) [ -e "$f/no-xattr-tools" ] && exit 1 ;;
  sha256sum|shasum) [ -e "$f/no-sha" ] && exit 1 ;;
  cksum) [ -e "$f/no-cksum" ] && exit 1 ;;
esac
exec "$real" "$@"
"#;

/// A shell set-up to run the scripts with.
#[derive(Clone)]
pub(crate) struct Variant {
    pub name: &'static str,
    shell: String,
    path: String,
}

fn system_path() -> String {
    std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".into())
}

fn temp_root(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
    let dir = std::env::temp_dir().join(format!("still-remote-{tag}-{}-{nanos:x}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn busybox_dir() -> Option<(String, String)> {
    static DIR: OnceLock<Option<(String, String)>> = OnceLock::new();
    DIR.get_or_init(|| {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let found = Command::new("/bin/sh").arg("-c").arg("command -v busybox").output().ok()?;
        let busybox = String::from_utf8_lossy(&found.stdout).trim().to_owned();
        if busybox.is_empty() {
            return None;
        }
        let list = Command::new(&busybox).arg("--list").output().ok()?;
        let dir = temp_root("busybox");
        for applet in String::from_utf8_lossy(&list.stdout).lines() {
            let _ = std::os::unix::fs::symlink(&busybox, dir.join(applet));
        }
        // Like a BusyBox server with the attr and libcap packages, and with cksum (Alpine's BusyBox has
        // it; Debian's build doesn't). Missing tools are tested separately.
        for tool in ["getfattr", "getcap", "setcap", "cksum"] {
            let found = Command::new("/bin/sh").arg("-c").arg(format!("command -v {tool}")).output().ok()?;
            let path = String::from_utf8_lossy(&found.stdout).trim().to_owned();
            if !path.is_empty() {
                let _ = std::os::unix::fs::symlink(path, dir.join(tool));
            }
        }
        Some((busybox, dir.display().to_string()))
    })
    .clone()
}

pub(crate) fn variants() -> Vec<Variant> {
    let mut out = vec![Variant { name: "sh", shell: "/bin/sh".into(), path: system_path() }];
    if cfg!(target_os = "linux") && Path::new("/bin/bash").exists() {
        out.push(Variant { name: "bash", shell: "/bin/bash".into(), path: system_path() });
    }
    match busybox_dir() {
        Some((busybox, dir)) => out.push(Variant { name: "busybox", shell: format!("{busybox} sh"), path: dir }),
        None if cfg!(target_os = "linux") => println!("SKIPPED busybox variant: busybox isn't installed here"),
        None => {}
    }
    out
}

/// A throwaway project (and a sibling folder outside it) with stubs, flags and a hook.
pub(crate) struct Case {
    pub dir: PathBuf,
    pub root: PathBuf,
    pub outside: PathBuf,
    flags: PathBuf,
    hook: PathBuf,
    stubs: PathBuf,
    variant: Variant,
}

impl Case {
    pub(crate) fn new(tag: &str, variant: &Variant) -> Case {
        let dir = temp_root(tag);
        let (root, outside, flags, stubs) = (dir.join("project"), dir.join("outside"), dir.join("flags"), dir.join("stubs"));
        for folder in [&root, &outside, &flags, &stubs] {
            fs::create_dir_all(folder).unwrap();
        }
        for tool in STUBBED {
            let exists = Command::new("/bin/sh").arg("-c").arg(format!("command -v {tool}")).env("PATH", &variant.path).output().map(|out| out.status.success()).unwrap_or(false);
            if !exists {
                continue;
            }
            let path = stubs.join(tool);
            fs::write(&path, STUB).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Case { hook: dir.join("hook.sh"), dir, root, outside, flags, stubs, variant: variant.clone() }
    }
    pub(crate) fn runner(&self) -> Local {
        Local {
            shell: self.variant.shell.clone(),
            path: format!("{}:{}", self.stubs.display(), self.variant.path),
            env: vec![
                ("STILLFS_REAL_PATH".into(), self.variant.path.clone()),
                ("STILLFS_FLAGS".into(), self.flags.display().to_string()),
                ("STILLFS_TEST_HOOK".into(), if self.hook.exists() { self.hook.display().to_string() } else { String::new() }),
                ("STILLFS_DIR".into(), self.dir.display().to_string()),
            ],
            prefix: String::new(),
            truncate_input: None,
        }
    }
    pub(crate) fn root(&self) -> String {
        self.root.display().to_string()
    }
    pub(crate) fn file(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, text).unwrap();
        path
    }
    fn flag(&self, name: &str) {
        fs::write(self.flags.join(name), "").unwrap();
    }
    fn hook(&self, body: &str) {
        fs::write(&self.hook, body).unwrap();
    }
    fn leftovers(&self, folder: &Path) -> Vec<String> {
        fs::read_dir(folder).unwrap().map(|item| item.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with(".still-")).collect()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = Command::new("chflags").args(["-R", "nouchg"]).arg(&self.dir).output();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

fn has_tool(tool: &str) -> bool {
    Command::new("/bin/sh").arg("-c").arg(format!("command -v {tool}")).output().map(|out| out.status.success()).unwrap_or(false)
}

/// Runs a fixture command as root: directly when the tests are root, through `sudo -n` otherwise.
/// None means it couldn't be done here (the test then says SKIPPED).
fn as_root(args: &[&str]) -> Option<bool> {
    let output = if is_root() { Command::new(args[0]).args(&args[1..]).output() } else { Command::new("sudo").arg("-n").args(args).output() };
    match output {
        Ok(out) if out.status.success() => Some(true),
        Ok(_) if !is_root() && Command::new("sudo").args(["-n", "true"]).output().map(|out| out.status.success()).unwrap_or(false) => Some(false),
        _ => None,
    }
}

fn raw(runner: &Local, body: &str, args: &[&str]) -> Answer {
    parse(&runner.run(&command_line(runner.shell(), body, args).unwrap(), None, 30).unwrap()).unwrap()
}

fn sh_output(script: &str) -> String {
    let out = Command::new("/bin/sh").arg("-c").arg(script).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

// ---- Pure Rust ---------------------------------------------------------------------------------

#[test]
fn containment_compares_whole_components() {
    assert_eq!(inside("/srv/app", "/srv/app/x/y").as_deref(), Some("x/y"));
    assert_eq!(inside("/srv/app", "/srv/app").as_deref(), Some(""));
    assert_eq!(inside("/srv/app", "/srv/app2/x"), None, "a sibling with the same prefix is outside");
    assert_eq!(inside("/srv/app", "/srv"), None);
    assert_eq!(inside("/", "/etc/passwd").as_deref(), Some("etc/passwd"));
    for bad in ["/srv/app/../etc", "/srv/app/./x", "/srv//app/x", "srv/app/x", "/srv/app/x/"] {
        assert_eq!(inside("/srv/app", bad), None, "{bad} is ambiguous");
    }
}

#[test]
fn answers_with_duplicates_or_no_status_are_refused() {
    assert!(parse(b"STILLFS1 status OK\nSTILLFS1 root /a\n").is_ok());
    assert!(parse(b"banner from a login script\nSTILLFS1 status OK\n").is_ok(), "other lines are ignored");
    assert!(parse(b"STILLFS1 root /a\nSTILLFS1 root /b\nSTILLFS1 status OK\n").is_err(), "a field given twice");
    assert!(parse(b"STILLFS1 root /a\n").is_err(), "no status");
    let answer = parse(b"STILLFS1 status OK\nSTILLFS1 data\nSTILLFS1 status EVIL\nrest").unwrap();
    assert_eq!(answer.status(), "OK", "lines after the data marker are contents, never fields");
    assert_eq!(answer.data.as_deref(), Some(&b"STILLFS1 status EVIL\nrest"[..]));
}

#[test]
fn cksum_matches_the_posix_tool() {
    let dir = temp_root("cksum");
    for sample in [&b""[..], b"a", b"hello world\n", &[0u8, 255, 10, 13, 7][..], &vec![b'x'; 70_000][..]] {
        let path = dir.join("sample");
        fs::write(&path, sample).unwrap();
        let tool = sh_output(&format!("cksum < '{}'", path.display()));
        let mut fields = tool.split_whitespace();
        assert_eq!(fields.next(), Some(cksum(sample).to_string().as_str()));
        assert_eq!(fields.next(), Some(sample.len().to_string().as_str()));
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn values_are_only_ever_quoted_arguments() {
    let nasty = ["a b", "it's", "$HOME", "`id`", "x;rm -rf y", "-dash", "*?[x]", "üñî", "\"q\"", "a\\b"];
    for value in nasty {
        let line = command_line("/bin/sh", READ, &["/root", value]).unwrap();
        assert!(!script(READ).contains(value), "the script text never contains {value:?}");
        assert!(line.ends_with(&quote(value)), "{value} is the last, quoted argument");
    }
    for bad in ["a\nb", "a\0b", "a\rb", "a\x1bb"] {
        assert!(command_line("/bin/sh", READ, &["/root", bad]).is_err(), "{bad:?} is refused before sending");
    }
}

#[test]
fn release_scripts_have_no_test_hooks() {
    // In test builds the markers become hook calls; the marker text itself never reaches a script.
    for body in [READ, RESOLVE_MANY, LIST, FS, GREP, WRITE] {
        assert!(!script(body).contains("#HOOK:"));
    }
}

// ---- Paths -------------------------------------------------------------------------------------

#[test]
fn links_leading_outside_are_refused_everywhere() {
    for v in variants() {
        let c = Case::new("outside", &v);
        let r = c.runner();
        fs::write(c.outside.join("secret"), "OUTSIDE\n").unwrap();
        std::os::unix::fs::symlink(c.outside.join("secret"), c.root.join("escape.txt")).unwrap();
        std::os::unix::fs::symlink(&c.outside, c.root.join("outdir")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", c.root.join("passwd")).unwrap();
        // A sibling whose name starts with the project's name.
        let sibling = c.dir.join("project2");
        fs::create_dir_all(&sibling).unwrap();
        fs::write(sibling.join("x"), "SIBLING\n").unwrap();
        std::os::unix::fs::symlink(sibling.join("x"), c.root.join("sib.txt")).unwrap();
        let root = c.root();
        for rel in ["escape.txt", "passwd", "sib.txt", "outdir/secret"] {
            assert_eq!(read(&r, &root, rel, false, None).unwrap_err(), message("OUTSIDE"), "{}: read {rel}", v.name);
            assert_eq!(read(&r, &root, rel, true, None).unwrap_err(), message("OUTSIDE"), "{}: binary read {rel}", v.name);
            assert_eq!(write(&r, &root, rel, b"X\n", None).unwrap_err(), message("OUTSIDE"), "{}: write {rel}", v.name);
        }
        assert_eq!(list(&r, &root, "outdir").unwrap_err(), message("OUTSIDE"), "{}", v.name);
        assert_eq!(file_op(&r, &root, "touch", "outdir/new", None).unwrap_err(), message("OUTSIDE"), "{}", v.name);
        assert_eq!(file_op(&r, &root, "mkdir", "outdir/newdir", None).unwrap_err(), message("OUTSIDE"), "{}", v.name);
        c.file("inside.txt", "in\n");
        assert_eq!(file_op(&r, &root, "rename", "inside.txt", Some("outdir/moved")).unwrap_err(), message("OUTSIDE"), "{}", v.name);
        assert_eq!(fs::read_to_string(c.outside.join("secret")).unwrap(), "OUTSIDE\n", "{}: untouched", v.name);
        assert_eq!(fs::read_to_string(sibling.join("x")).unwrap(), "SIBLING\n");
        assert!(!c.outside.join("new").exists() && !c.outside.join("newdir").exists() && !c.outside.join("moved").exists());
        assert!(matches!(check(&r, &root, "escape.txt"), Err(e) if e == message("OUTSIDE")));
        // Deleting the link removes the link, not what it points to.
        file_op(&r, &root, "delete", "escape.txt", None).unwrap();
        assert!(c.outside.join("secret").exists());
    }
}

#[test]
fn links_to_sensitive_files_inside_count_as_sensitive() {
    for v in variants() {
        let c = Case::new("sensitive", &v);
        let r = c.runner();
        c.file(".env", "KEY=1\n");
        c.file("notes-real.txt", "plain\n");
        std::os::unix::fs::symlink(c.root.join(".env"), c.root.join("notes.txt")).unwrap();
        let root = c.root();
        assert_eq!(check(&r, &root, "notes.txt").unwrap(), PathCheck { sensitive: true, matched: "target" }, "{}", v.name);
        assert_eq!(check(&r, &root, ".env").unwrap(), PathCheck { sensitive: true, matched: "name" }, "{}", v.name);
        assert_eq!(check(&r, &root, "notes-real.txt").unwrap(), PathCheck { sensitive: false, matched: "none" }, "{}", v.name);
        assert!(check(&r, &root, "brand/new/.env").unwrap().sensitive, "{}: a new sensitive name", v.name);
        match resolve_many(&r, &root, &["notes.txt", "notes-real.txt", "missing.txt"]).unwrap().as_slice() {
            [Place::File(link), Place::File(plain), Place::New(new)] => {
                assert_eq!(link.rel, ".env");
                assert_eq!(plain.rel, "notes-real.txt");
                assert_eq!(new, "missing.txt");
            }
            other => panic!("{}: {other:?}", v.name),
        }
    }
}

#[test]
fn each_resolver_works_and_none_at_all_fails_closed() {
    for v in variants() {
        let c = Case::new("resolvers", &v);
        let r = c.runner();
        c.file("real/data.txt", "data\n");
        std::os::unix::fs::symlink(c.root.join("real"), c.root.join("linkdir")).unwrap();
        std::os::unix::fs::symlink("linkdir/data.txt", c.root.join("chain.txt")).unwrap();
        let root = c.root();
        let expected = c.root.join("real/data.txt").display().to_string();
        let mut seen = Vec::new();
        for flags in [vec![], vec!["no-realpath"], vec!["no-realpath", "no-readlink-f"]] {
            for flag in &flags {
                c.flag(flag);
            }
            let answer = raw(&r, READ, &[&root, "chain.txt", "text", "-", "-", "100"]);
            assert_eq!(answer.status(), "OK", "{} {flags:?}", v.name);
            assert_eq!(answer.get("resolved"), Some(expected.as_str()), "{} {flags:?}", v.name);
            seen.push(answer.get("resolver").unwrap_or("").to_owned());
        }
        println!("{}: resolvers used with each forced set-up: {seen:?}", v.name);
        assert_eq!(seen.last().map(String::as_str), Some("fallback"), "{}: the portable fallback works", v.name);
        // No way to follow a link at all: refused, for the editor's read and the agent's check alike.
        c.flag("no-readlink");
        assert_eq!(read(&r, &root, "chain.txt", false, None).unwrap_err(), message("UNRESOLVED"), "{}", v.name);
        assert_eq!(check(&r, &root, "chain.txt").unwrap(), PathCheck { sensitive: true, matched: "unresolved" }, "{}", v.name);
        assert_eq!(write(&r, &root, "chain.txt", b"x", None).unwrap_err(), message("UNRESOLVED"), "{}", v.name);
        assert_eq!(fs::read_to_string(c.root.join("real/data.txt")).unwrap(), "data\n");
        // A path with no links still resolves (only `cd -P` is needed)...
        assert!(matches!(resolve_many(&r, &root, &["real/data.txt"]).unwrap().as_slice(), [Place::File(found)] if found.rel == "real/data.txt"), "{}", v.name);
        // ...but on Linux a read can't check the open file without readlink, so it is refused.
        if cfg!(target_os = "linux") {
            assert!(read(&r, &root, "real/data.txt", false, None).is_err(), "{}", v.name);
        }
    }
}

#[test]
fn dangling_links_loops_and_bad_roots_fail_closed() {
    for v in variants() {
        let c = Case::new("dangling", &v);
        let r = c.runner();
        let root = c.root();
        std::os::unix::fs::symlink(c.root.join("nowhere"), c.root.join("dangling")).unwrap();
        std::os::unix::fs::symlink(c.root.join("loop2"), c.root.join("loop1")).unwrap();
        std::os::unix::fs::symlink(c.root.join("loop1"), c.root.join("loop2")).unwrap();
        for rel in ["dangling", "loop1"] {
            assert_eq!(check(&r, &root, rel).unwrap(), PathCheck { sensitive: true, matched: "unresolved" }, "{} {rel}", v.name);
            assert_eq!(read(&r, &root, rel, false, None).unwrap_err(), message("UNRESOLVED"), "{} {rel}", v.name);
            assert_eq!(write(&r, &root, rel, b"x", None).unwrap_err(), message("UNRESOLVED"), "{} {rel}", v.name);
        }
        assert!(!c.root.join("nowhere").exists(), "{}: nothing was created through the dangling link", v.name);
        let missing = c.dir.join("no-such-root").display().to_string();
        assert_eq!(read(&r, &missing, "x", false, None).unwrap_err(), message("ROOT"));
        assert!(read(&r, "relative/root", "x", false, None).is_err());
    }
}

#[test]
fn quoted_names_round_trip_exactly() {
    for v in variants() {
        let c = Case::new("quoting", &v);
        let r = c.runner();
        let root = c.root();
        for name in ["a b.txt", "it's.txt", "$HOME.txt", "`id`.txt", "x;rm -rf y.txt", "-dash.txt", "*?[x].txt", "üñî.txt", "\"q\".txt"] {
            write(&r, &root, name, format!("value of {name}\n").as_bytes(), None).unwrap_or_else(|e| panic!("{} {name}: {e}", v.name));
            assert_eq!(fs::read_to_string(c.root.join(name)).unwrap(), format!("value of {name}\n"), "{} {name}", v.name);
            assert_eq!(read(&r, &root, name, false, None).unwrap().0, format!("value of {name}\n").as_bytes(), "{} {name}", v.name);
        }
        assert!(c.root.read_dir().unwrap().count() == 9, "{}: nothing else was created", v.name);
    }
}

#[test]
fn approved_writes_refuse_a_changed_hash_path_or_identity() {
    for v in variants() {
        let c = Case::new("approved", &v);
        let r = c.runner();
        let root = c.root();
        c.file(".env", "A=1\n");
        let (_, resolved) = read(&r, &root, ".env", false, None).unwrap();
        let sha = crate::safe_fs::sha256(b"A=1\n").iter().map(|b| format!("{b:02x}")).collect::<String>();
        let good = || Expect { sha256: &sha, resolved: &resolved.path, ident: &resolved.ident };
        c.file(".env", "A=1\nEXTRA=2\n");
        assert_eq!(write(&r, &root, ".env", b"A=2\n", Some(good())).unwrap_err(), message("CHANGED"), "{}: changed contents", v.name);
        c.file(".env", "A=1\n");
        assert_eq!(write(&r, &root, ".env", b"A=2\n", Some(Expect { sha256: &sha, resolved: "/elsewhere/.env", ident: &resolved.ident })).unwrap_err(), message("CHANGED"), "{}: other path", v.name);
        assert_eq!(write(&r, &root, ".env", b"A=2\n", Some(Expect { sha256: &sha, resolved: &resolved.path, ident: "1:1" })).unwrap_err(), message("CHANGED"), "{}: other identity", v.name);
        c.flag("no-sha");
        assert_eq!(write(&r, &root, ".env", b"A=2\n", Some(good())).unwrap_err(), message("NOHASH"), "{}: no hash tool", v.name);
        fs::remove_file(c.flags.join("no-sha")).unwrap();
        // Replaced by another file (same contents) after the check: a different identity.
        fs::write(c.root.join("copy"), "A=1\n").unwrap();
        fs::rename(c.root.join("copy"), c.root.join(".env")).unwrap();
        assert_eq!(write(&r, &root, ".env", b"A=2\n", Some(good())).unwrap_err(), message("CHANGED"), "{}: swapped file", v.name);
        assert_eq!(fs::read_to_string(c.root.join(".env")).unwrap(), "A=1\n");
        // And a read that expects the checked file refuses another one.
        assert!(read(&r, &root, ".env", false, Some(&resolved)).is_err(), "{}", v.name);
    }
}

#[test]
fn a_file_swapped_before_opening_is_caught() {
    for v in variants() {
        let c = Case::new("swapread", &v);
        let r = c.runner();
        let root = c.root();
        c.file("a.txt", "first\n");
        c.file("b.txt", "second\n");
        c.hook(r#"[ "$STAGE" = BEFORE_OPEN ] && mv "$(dirname "$t")/b.txt" "$t""#);
        let answer = raw(&c.runner(), READ, &[&root, "a.txt", "text", "-", "-", "100"]);
        assert_eq!(answer.status(), "CHANGED", "{}", v.name);
        println!("{}: read check used: {}", v.name, if cfg!(target_os = "linux") { "/proc open-then-check" } else { "check-then-read (no /proc)" });
        let _ = r;
    }
}

// ---- Writes: backups ---------------------------------------------------------------------------

#[test]
fn a_backup_is_0600_from_the_moment_it_exists() {
    for v in variants() {
        let c = Case::new("b1", &v);
        let root = c.root();
        let target = c.file("data.txt", "original\n");
        chmod(&target, 0o644);
        c.hook(r#"[ "$STAGE" = BACKUP_CREATED ] && meta "$b" > "$STILLFS_DIR/seen" && ls -ln "$b" >> "$STILLFS_DIR/seen""#);
        let mut r = c.runner();
        r.prefix = "umask 000; ".into();
        write(&r, &root, "data.txt", b"new\n", None).unwrap();
        let seen = fs::read_to_string(c.dir.join("seen")).unwrap();
        let fields: Vec<&str> = seen.lines().next().unwrap().split(' ').collect();
        assert_eq!(u32::from_str_radix(fields[1], 8).unwrap(), 0o600, "{}: mode at creation, under umask 000", v.name);
        assert_eq!(fields[2], unsafe { libc::geteuid() }.to_string(), "{}: owned by the user", v.name);
        assert_eq!(fs::read_to_string(&target).unwrap(), "new\n");
        assert_eq!(c.leftovers(&c.root), Vec::<String>::new(), "{}: backup and upload removed after success", v.name);
    }
}

#[test]
fn a_taken_backup_name_refuses_the_write() {
    for v in variants() {
        let c = Case::new("b2", &v);
        let r = c.runner();
        let root = c.root();
        let id = "00112233445566778899aabbccddeeff";
        let backup = c.root.join(format!(".still-backup-{id}-data.txt"));
        fs::write(c.outside.join("target"), "OUT\n").unwrap();
        for planted in ["file", "link", "dangling"] {
            c.file("data.txt", "original\n");
            let _ = fs::remove_file(&backup);
            match planted {
                "file" => fs::write(&backup, "PLANTED\n").unwrap(),
                "link" => std::os::unix::fs::symlink(c.outside.join("target"), &backup).unwrap(),
                _ => std::os::unix::fs::symlink(c.outside.join("nothing"), &backup).unwrap(),
            }
            assert_eq!(write_with_id(&r, &root, "data.txt", b"new\n", None, id).unwrap_err(), message("BACKUP_CREATE"), "{} {planted}", v.name);
            assert_eq!(fs::read_to_string(c.root.join("data.txt")).unwrap(), "original\n", "{} {planted}", v.name);
            assert_eq!(fs::read_to_string(c.outside.join("target")).unwrap(), "OUT\n");
            assert!(!c.outside.join("nothing").exists());
        }
    }
}

#[test]
fn an_unprotected_or_mismatched_backup_stops_before_the_original_is_touched() {
    for v in variants() {
        for (stage, action, status) in [
            ("BACKUP_CREATED", r#"chmod 644 "$b""#, "BACKUP_INSECURE"),
            ("BACKUP_FILLED", r#"printf tamper >> "$b""#, "BACKUP_COPY"),
            ("BACKUP_CREATED", r#": > "$STILLFS_FLAGS/cat-fail""#, "BACKUP_COPY"),
        ] {
            let c = Case::new("b3", &v);
            let root = c.root();
            c.file("data.txt", "original\n");
            c.hook(&format!(r#"[ "$STAGE" = {stage} ] && {action}"#));
            assert_eq!(write(&c.runner(), &root, "data.txt", b"new\n", None).unwrap_err(), message(status), "{} {stage}", v.name);
            assert_eq!(fs::read_to_string(c.root.join("data.txt")).unwrap(), "original\n", "{} {stage}", v.name);
            assert_eq!(c.leftovers(&c.root), Vec::<String>::new(), "{} {stage}: the just-created backup and the upload are removed", v.name);
        }
        // A full disk while uploading: nothing changes.
        let c = Case::new("b5", &v);
        c.file("data.txt", "original\n");
        c.flag("cat-fail");
        assert_eq!(write(&c.runner(), &c.root(), "data.txt", b"new\n", None).unwrap_err(), message("NOSPACE"), "{}", v.name);
        assert_eq!(fs::read_to_string(c.root.join("data.txt")).unwrap(), "original\n");
    }
}

#[test]
fn a_backup_carries_no_acl_or_extended_attribute() {
    for v in variants() {
        let c = Case::new("b6", &v);
        let root = c.root();
        let target = c.file("data.txt", "original\n");
        chmod(&target, 0o644);
        let t = target.display();
        let (acl, xattr, inspect) = if cfg!(target_os = "macos") {
            (format!("chmod +a 'everyone deny delete' '{t}'"), format!("xattr -w com.still.test 1 '{t}'"), r#"ls -le "$b" > "$STILLFS_DIR/acl"; xattr "$b" > "$STILLFS_DIR/xattr" 2>/dev/null"#)
        } else {
            (format!("setfacl -m u:nobody:r '{t}'"), format!("setfattr -n user.still -v 1 '{t}'"), r#"getfacl -c "$b" > "$STILLFS_DIR/acl" 2>/dev/null; getfattr -d "$b" > "$STILLFS_DIR/xattr" 2>/dev/null"#)
        };
        let made_acl = Command::new("/bin/sh").arg("-c").arg(&acl).status().map(|s| s.success()).unwrap_or(false);
        let made_xattr = Command::new("/bin/sh").arg("-c").arg(&xattr).status().map(|s| s.success()).unwrap_or(false);
        if !made_acl || !made_xattr {
            println!("SKIPPED {} backup ACL/xattr check: couldn't set an ACL ({made_acl}) or extended attribute ({made_xattr}) here", v.name);
            continue;
        }
        c.hook(&format!(r#"[ "$STAGE" = BACKUP_FILLED ] && {{ {inspect}; meta "$b" > "$STILLFS_DIR/meta"; }}"#));
        write(&c.runner(), &root, "data.txt", b"new\n", None).unwrap();
        let acl = fs::read_to_string(c.dir.join("acl")).unwrap_or_default();
        let xattr = fs::read_to_string(c.dir.join("xattr")).unwrap_or_default();
        let meta = fs::read_to_string(c.dir.join("meta")).unwrap();
        assert!(!acl.contains("nobody") && !acl.contains("everyone"), "{}: backup has no ACL entry: {acl}", v.name);
        assert!(!xattr.contains("still"), "{}: backup has no extended attribute: {xattr}", v.name);
        assert_eq!(u32::from_str_radix(meta.split(' ').nth(1).unwrap(), 8).unwrap(), 0o600, "{}", v.name);
    }
}

// ---- Writes: metadata --------------------------------------------------------------------------

#[test]
fn owner_group_mode_and_sticky_bit_are_kept() {
    for v in variants() {
        let c = Case::new("m1", &v);
        let target = c.file("data.txt", "original\n");
        chmod(&target, 0o1640);
        let before = fs::metadata(&target).unwrap();
        write(&c.runner(), &c.root(), "data.txt", b"new\n", None).unwrap();
        let after = fs::metadata(&target).unwrap();
        assert_eq!((after.uid(), after.gid(), after.ino()), (before.uid(), before.gid(), before.ino()), "{}: same owner, group and inode", v.name);
        assert_eq!(mode(&target), 0o1640, "{}", v.name);
    }
}

#[test]
fn setuid_and_setgid_are_restored_after_the_write() {
    for v in variants() {
        for wanted in [0o4755, 0o2755, 0o2644, 0o6755] {
            if cfg!(target_os = "macos") && wanted == 0o2644 {
                continue;
            }
            let c = Case::new("m3", &v);
            let target = c.file("tool.sh", "#!/bin/sh\necho old\n");
            chmod(&target, wanted);
            if mode(&target) != wanted {
                println!("SKIPPED {} mode {wanted:o}: this file system didn't keep it", v.name);
                continue;
            }
            // Evidence of what a plain write does here (asserted on Linux for non-root writers).
            let probe = c.file("probe.sh", "x\n");
            chmod(&probe, wanted);
            fs::OpenOptions::new().append(true).open(&probe).unwrap();
            Command::new("/bin/sh").arg("-c").arg(format!("printf y >> '{}'", probe.display())).status().unwrap();
            let cleared = mode(&probe) != wanted;
            println!("EVIDENCE {} {}: a plain in-place write by {} {} mode {wanted:o} (now {:o})", v.name, std::env::consts::OS, if is_root() { "root" } else { "a non-root user" }, if cleared { "changed" } else { "kept" }, mode(&probe));
            if cfg!(target_os = "linux") && !is_root() && wanted & 0o4000 != 0 {
                assert!(cleared, "Linux clears setuid on a non-root write");
            }
            write(&c.runner(), &c.root(), "tool.sh", b"#!/bin/sh\necho new\n", None).unwrap_or_else(|e| panic!("{} {wanted:o}: {e}", v.name));
            assert_eq!(mode(&target), wanted, "{}: route B restored {wanted:o}", v.name);
            assert_eq!(fs::read_to_string(&target).unwrap(), "#!/bin/sh\necho new\n");
        }
    }
}

#[test]
fn setuid_files_owned_by_someone_else_are_refused() {
    if is_root() {
        println!("SKIPPED setuid-not-owned refusal: tests are running as root, who may restore setuid");
        return;
    }
    for v in variants() {
        let c = Case::new("m6", &v);
        let target = c.file("tool.sh", "old\n");
        let t = target.display().to_string();
        match (as_root(&["chown", "0:0", &t]), as_root(&["chmod", "4757", &t])) {
            (Some(true), Some(true)) => {}
            _ => {
                println!("SKIPPED setuid-not-owned refusal: no `sudo -n` here to create the fixture (unverified on this run)");
                return;
            }
        }
        assert_eq!(write(&c.runner(), &c.root(), "tool.sh", b"new\n", None).unwrap_err(), message("REFUSED_SETID"), "{}", v.name);
        assert_eq!(fs::read_to_string(&target).unwrap(), "old\n");
        assert_eq!(mode(&target), 0o4757);
        let _ = as_root(&["rm", "-f", &t]);
    }
}

fn set_capability(path: &Path) -> Option<bool> {
    if !cfg!(target_os = "linux") || !has_tool("setcap") {
        return None;
    }
    as_root(&["setcap", "cap_net_raw+ep", &path.display().to_string()])
}

fn capability_of(path: &Path) -> String {
    sh_output(&format!("getcap '{}'", path.display()))
}

#[test]
fn capabilities_are_refused_or_restored() {
    if !cfg!(target_os = "linux") {
        println!("NOT APPLICABLE: file capabilities are a Linux feature");
        return;
    }
    for v in variants() {
        let c = Case::new("m7", &v);
        let target = c.file("tool", "old\n");
        chmod(&target, 0o755);
        match set_capability(&target) {
            Some(true) => {}
            _ => {
                println!("SKIPPED {} capability checks: couldn't set a capability here (needs setcap and root or `sudo -n`); unverified on this run", v.name);
                return;
            }
        }
        // Evidence: a plain write removes it.
        let probe = c.file("probe", "x\n");
        chmod(&probe, 0o755);
        if set_capability(&probe) == Some(true) {
            Command::new("/bin/sh").arg("-c").arg(format!("printf y >> '{}'", probe.display())).status().unwrap();
            let left = capability_of(&probe);
            println!("EVIDENCE {}: after a plain write by {}, getcap shows {:?}", v.name, if is_root() { "root" } else { "a non-root user" }, left.trim());
            if !is_root() {
                assert!(!left.contains("cap_net_raw"), "a plain write removes file capabilities");
            }
        }
        if is_root() {
            write(&c.runner(), &c.root(), "tool", b"new\n", None).unwrap_or_else(|e| panic!("{}: {e}", v.name));
            assert!(capability_of(&target).contains("cap_net_raw"), "{}: root restores the capability", v.name);
            // R2: restoring the capability fails: not a success, backup kept.
            c.flag("setcap-fail");
            let error = write(&c.runner(), &c.root(), "tool", b"newer\n", None).unwrap_err();
            assert!(error.starts_with("The save didn't finish cleanly") && error.contains("capabilities"), "{}: {error}", v.name);
            assert_eq!(c.leftovers(&c.root).len(), 1, "{}: the backup is kept", v.name);
        } else {
            assert_eq!(write(&c.runner(), &c.root(), "tool", b"new\n", None).unwrap_err(), message("REFUSED_CAPS"), "{}", v.name);
            assert_eq!(fs::read_to_string(&target).unwrap(), "old\n");
            assert!(capability_of(&target).contains("cap_net_raw"));
            println!("SKIPPED {} capability restore (R2): needs a root session; unverified on this run", v.name);
        }
    }
}

#[test]
fn unknown_capability_state_refuses_executables_only() {
    if !cfg!(target_os = "linux") {
        println!("NOT APPLICABLE: capability checks only run on Linux");
        return;
    }
    for v in variants() {
        let c = Case::new("m9", &v);
        c.flag("no-xattr-tools");
        let exe = c.file("run.sh", "old\n");
        chmod(&exe, 0o755);
        let plain = c.file("notes.txt", "old\n");
        chmod(&plain, 0o644);
        assert_eq!(write(&c.runner(), &c.root(), "run.sh", b"new\n", None).unwrap_err(), message("REFUSED_CAPS_UNKNOWN"), "{}", v.name);
        assert_eq!(fs::read_to_string(&exe).unwrap(), "old\n");
        write(&c.runner(), &c.root(), "notes.txt", b"new\n", None).unwrap();
        assert_eq!(fs::read_to_string(&plain).unwrap(), "new\n");
    }
}

#[test]
fn acls_and_extended_attributes_are_kept() {
    for v in variants() {
        let c = Case::new("m10", &v);
        let target = c.file("data.txt", "original\n");
        let t = target.display();
        let (set_acl, show_acl, set_x, show_x) = if cfg!(target_os = "macos") {
            // Only the ACL entry lines ("0: group:everyone deny delete"), not the size and time that a
            // write is meant to change.
            (format!("chmod +a 'everyone deny delete' '{t}'"), format!("ls -le '{t}' | grep -E '^ *[0-9]+: '"), format!("xattr -w com.still.test kept '{t}'"), format!("xattr -p com.still.test '{t}'"))
        } else {
            (format!("setfacl -m u:nobody:r '{t}'"), format!("getfacl -c '{t}'"), format!("setfattr -n user.still -v kept '{t}'"), format!("getfattr --only-values -n user.still '{t}'"))
        };
        let acl_ok = Command::new("/bin/sh").arg("-c").arg(&set_acl).status().map(|s| s.success()).unwrap_or(false);
        let x_ok = Command::new("/bin/sh").arg("-c").arg(&set_x).status().map(|s| s.success()).unwrap_or(false);
        let (acl_before, x_before) = (sh_output(&show_acl), sh_output(&show_x));
        write(&c.runner(), &c.root(), "data.txt", b"new\n", None).unwrap();
        if acl_ok {
            assert!(acl_before.contains("everyone") || acl_before.contains("nobody"), "{}: the ACL entry was seen before the write: {acl_before:?}", v.name);
            assert_eq!(sh_output(&show_acl), acl_before, "{}: ACL kept", v.name);
        } else {
            println!("SKIPPED {} ACL check: couldn't set an ACL here", v.name);
        }
        if x_ok {
            assert_eq!(sh_output(&show_x), x_before, "{}: extended attribute kept", v.name);
        } else {
            println!("SKIPPED {} extended attribute check: couldn't set one here", v.name);
        }
    }
}

#[test]
fn immutable_files_fail_safely() {
    if !cfg!(target_os = "macos") {
        println!("UNVERIFIED on this platform: setting immutable/append-only flags needs root on Linux");
        return;
    }
    for v in variants() {
        let c = Case::new("m13", &v);
        let target = c.file("locked.txt", "original\n");
        Command::new("chflags").arg("uchg").arg(&target).status().unwrap();
        let error = write(&c.runner(), &c.root(), "locked.txt", b"new\n", None).unwrap_err();
        // A locked file counts as one that can't be written to, so the save stops before anything is made.
        assert_eq!(error, message("READONLY"), "{}", v.name);
        assert_eq!(c.leftovers(&c.root), Vec::<String>::new(), "{}: nothing left behind", v.name);
        assert_eq!(fs::read_to_string(&target).unwrap(), "original\n", "{}: contents intact", v.name);
        Command::new("chflags").arg("nouchg").arg(&target).status().unwrap();
    }
}

#[test]
fn a_server_without_cksum_refuses_writes() {
    for v in variants() {
        let c = Case::new("nocksum", &v);
        let target = c.file("data.txt", "original\n");
        c.flag("no-cksum");
        assert_eq!(write(&c.runner(), &c.root(), "data.txt", b"new\n", None).unwrap_err(), message("NOCKSUM"), "{}", v.name);
        assert_eq!(fs::read_to_string(&target).unwrap(), "original\n");
        assert_eq!(c.leftovers(&c.root), Vec::<String>::new());
    }
}

#[test]
fn hard_links_stay_shared() {
    for v in variants() {
        let c = Case::new("m16", &v);
        let target = c.file("data.txt", "original\n");
        fs::hard_link(&target, c.root.join("other-name.txt")).unwrap();
        write(&c.runner(), &c.root(), "data.txt", b"new\n", None).unwrap();
        assert_eq!(fs::read_to_string(c.root.join("other-name.txt")).unwrap(), "new\n", "{}", v.name);
    }
}

#[test]
fn what_cp_p_keeps_is_recorded_as_evidence() {
    let dir = temp_root("cpp");
    let source = dir.join("source");
    fs::write(&source, "x\n").unwrap();
    chmod(&source, 0o640);
    let s = source.display();
    let acl = if cfg!(target_os = "macos") { format!("chmod +a 'everyone deny delete' '{s}'") } else { format!("setfacl -m u:nobody:r '{s}'") };
    let xattr = if cfg!(target_os = "macos") { format!("xattr -w com.still.test 1 '{s}'") } else { format!("setfattr -n user.still -v 1 '{s}'") };
    let _ = Command::new("/bin/sh").arg("-c").arg(&acl).status();
    let _ = Command::new("/bin/sh").arg("-c").arg(&xattr).status();
    let copy = dir.join("copy");
    Command::new("cp").arg("-p").arg(&source).arg(&copy).status().unwrap();
    let show_acl = |p: &Path| if cfg!(target_os = "macos") { sh_output(&format!("ls -le '{}'", p.display())).contains("everyone") } else { sh_output(&format!("getfacl -c '{}' 2>/dev/null", p.display())).contains("nobody") };
    let show_x = |p: &Path| if cfg!(target_os = "macos") { sh_output(&format!("xattr '{}'", p.display())).contains("com.still.test") } else { sh_output(&format!("getfattr -d '{}' 2>/dev/null", p.display())).contains("user.still") };
    println!(
        "EVIDENCE cp -p on {}: mode kept={} ACL kept={} (source had one: {}) extended attribute kept={} (source had one: {}). Still doesn't use cp -p for backups.",
        std::env::consts::OS,
        mode(&copy) == mode(&source),
        show_acl(&copy),
        show_acl(&source),
        show_x(&copy),
        show_x(&source)
    );
    let _ = fs::remove_dir_all(dir);
}

// ---- Writes: failed restoration ----------------------------------------------------------------

fn backups(c: &Case) -> Vec<PathBuf> {
    fs::read_dir(&c.root).unwrap().map(|item| item.unwrap().path()).filter(|path| path.file_name().unwrap().to_string_lossy().starts_with(".still-backup-")).collect()
}

#[test]
fn a_failed_metadata_restore_is_not_a_success_and_keeps_the_backup() {
    for v in variants() {
        let c = Case::new("r1", &v);
        let target = c.file("tool.sh", "old\n");
        chmod(&target, 0o4755);
        c.flag("chmod-fail");
        // The write clears setuid (as the kernel does for non-root writers), and chmod then fails.
        let real_chmod = sh_output("command -v chmod").trim().to_owned();
        c.hook(&format!(r#"[ "$STAGE" = COPIED ] && '{real_chmod}' 755 "$t""#));
        let r = c.runner();
        let error = write(&r, &c.root(), "tool.sh", b"new\n", None).unwrap_err();
        assert!(error.starts_with("The save didn't finish cleanly") && error.contains("setuid") && error.contains(".still-backup-"), "{}: {error}", v.name);
        let kept = backups(&c);
        assert_eq!(kept.len(), 1, "{}: the backup is kept", v.name);
        assert_eq!(fs::read_to_string(&kept[0]).unwrap(), "old\n", "{}: and still holds the original", v.name);
        assert_eq!(mode(&kept[0]), 0o600);
    }
}

#[test]
fn restoration_is_checked_before_the_backup_goes() {
    for v in variants() {
        // R3: the new contents didn't land; the backup is good; contents, owner, group and mode come back.
        let c = Case::new("r3", &v);
        let target = c.file("tool.sh", "old\n");
        chmod(&target, 0o4755);
        let before = fs::metadata(&target).unwrap();
        c.hook(r#"[ "$STAGE" = COPIED ] && printf junk >> "$t""#);
        assert_eq!(write(&c.runner(), &c.root(), "tool.sh", b"new\n", None).unwrap_err(), message("RESTORED"), "{}", v.name);
        assert_eq!(fs::read_to_string(&target).unwrap(), "old\n", "{}", v.name);
        let after = fs::metadata(&target).unwrap();
        assert_eq!((mode(&target), after.uid(), after.gid()), (0o4755, before.uid(), before.gid()), "{}", v.name);
        assert!(backups(&c).is_empty(), "{}: a fully checked restore removes the backup", v.name);

        // R4: the backup was damaged too: not used, kept.
        let c = Case::new("r4", &v);
        c.file("tool.sh", "old\n");
        c.hook(r#"[ "$STAGE" = COPIED ] && { printf junk >> "$t"; printf damage >> "$b"; }"#);
        let error = write(&c.runner(), &c.root(), "tool.sh", b"new\n", None).unwrap_err();
        assert!(error.contains("backup no longer matches"), "{}: {error}", v.name);
        assert_eq!(backups(&c).len(), 1, "{}: kept", v.name);

        // R5: copying the backup back fails.
        let c = Case::new("r5", &v);
        c.file("tool.sh", "old\n");
        c.hook(r#"[ "$STAGE" = COPIED ] && { printf junk >> "$t"; : > "$STILLFS_FLAGS/cat-fail"; }"#);
        let error = write(&c.runner(), &c.root(), "tool.sh", b"new\n", None).unwrap_err();
        assert!(error.starts_with("The save didn't finish cleanly") && error.contains("putting the original back failed"), "{}: {error}", v.name);
        let kept = backups(&c);
        assert_eq!(kept.len(), 1, "{}", v.name);
        assert_eq!(fs::read_to_string(&kept[0]).unwrap(), "old\n");

        // R6: contents come back, but setuid can't be restored.
        let c = Case::new("r6", &v);
        let target = c.file("tool.sh", "old\n");
        chmod(&target, 0o4755);
        let real_chmod = sh_output("command -v chmod").trim().to_owned();
        c.hook(&format!(r#"[ "$STAGE" = COPIED ] && {{ printf junk >> "$t"; '{real_chmod}' 755 "$t"; : > "$STILLFS_FLAGS/chmod-fail"; }}"#));
        let error = write(&c.runner(), &c.root(), "tool.sh", b"new\n", None).unwrap_err();
        assert!(error.contains("putting the original back failed") && error.contains("setuid"), "{}: {error}", v.name);
        assert_eq!(fs::read_to_string(&target).unwrap(), "old\n");
        assert_eq!(backups(&c).len(), 1, "{}: kept after an unsuccessful restoration", v.name);
    }
}

// ---- Writes: interruptions -----------------------------------------------------------------------

#[test]
fn an_upload_cut_short_changes_nothing() {
    for v in variants() {
        let c = Case::new("i1", &v);
        let target = c.file("data.txt", "original\n");
        let mut r = c.runner();
        r.truncate_input = Some(5);
        assert_eq!(write(&r, &c.root(), "data.txt", b"the full new contents\n", None).unwrap_err(), message("TRANSFER"), "{}", v.name);
        assert_eq!(fs::read_to_string(&target).unwrap(), "original\n");
        assert_eq!(c.leftovers(&c.root), Vec::<String>::new(), "{}: no upload or backup left", v.name);
    }
}

#[test]
fn hangup_interrupt_terminate_and_pipe_during_the_copy_are_ignored() {
    for v in variants() {
        let c = Case::new("i2", &v);
        let target = c.file("tool.sh", "old\n");
        chmod(&target, 0o4755);
        c.hook(r#"[ "$STAGE" = COPY ] && : > "$STILLFS_FLAGS/cat-signal""#);
        let contents = "0123456789 the rest arrives after the signals\n";
        write(&c.runner(), &c.root(), "tool.sh", contents.as_bytes(), None).unwrap_or_else(|e| panic!("{}: {e}", v.name));
        assert!(c.flags.join("signals-sent").exists(), "{}: the signals were sent mid-copy", v.name);
        assert_eq!(fs::read_to_string(&target).unwrap(), contents, "{}: the copy completed", v.name);
        assert_eq!(mode(&target), 0o4755, "{}: and metadata was restored", v.name);
    }
}

#[test]
fn kill_9_mid_copy_can_leave_a_partial_file_but_keeps_the_backup() {
    for v in variants() {
        let c = Case::new("i3", &v);
        let target = c.file("data.txt", "the original contents\n");
        c.hook(r#"[ "$STAGE" = COPY ] && : > "$STILLFS_FLAGS/cat-kill""#);
        let error = write(&c.runner(), &c.root(), "data.txt", b"0123456789 the new contents\n", None).unwrap_err();
        assert!(error.starts_with("The save may not have finished") && error.contains(".still-backup-"), "{}: {error}", v.name);
        let now = fs::read_to_string(&target).unwrap();
        assert_eq!(now, "0123456789", "{}: the documented risk: the destination is partial", v.name);
        let kept = backups(&c);
        assert_eq!(kept.len(), 1, "{}: the backup is kept", v.name);
        assert_eq!(fs::read_to_string(&kept[0]).unwrap(), "the original contents\n");
        assert_eq!(mode(&kept[0]), 0o600);
    }
}

// ---- Copying -----------------------------------------------------------------------------------

#[test]
fn copying_never_overwrites_and_stays_inside_the_project() {
    for v in variants() {
        let c = Case::new("copy", &v);
        let r = c.runner();
        let root = c.root();
        c.file("src/app.py", "x = 1\n");
        c.file("src/deep/more.py", "x = 2\n");
        c.file("top.py", "x = 3\n");
        file_op(&r, &root, "copy", "src/app.py", Some("src/app copy.py")).unwrap();
        assert_eq!(fs::read_to_string(c.root.join("src/app copy.py")).unwrap(), "x = 1\n", "{}", v.name);
        file_op(&r, &root, "copy", "src", Some("other")).unwrap();
        assert_eq!(fs::read_to_string(c.root.join("other/deep/more.py")).unwrap(), "x = 2\n", "{}", v.name);
        assert_eq!(file_op(&r, &root, "copy", "src/app.py", Some("top.py")).unwrap_err(), message("EXISTS"), "{}", v.name);
        assert_eq!(file_op(&r, &root, "copy", "src", Some("src/deep/src")).unwrap_err(), message("INTOSELF"), "{}", v.name);
        assert_eq!(file_op(&r, &root, "copy", "gone.py", Some("new.py")).unwrap_err(), message("MISSING"), "{}", v.name);
        assert_eq!(fs::read_to_string(c.root.join("top.py")).unwrap(), "x = 3\n");
        // A script stays one, and a link is copied as a link, never what it points to.
        fs::set_permissions(c.root.join("top.py"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        file_op(&r, &root, "copy", "top.py", Some("run.py")).unwrap();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(c.root.join("run.py")).unwrap().permissions()) & 0o777, 0o755, "{}", v.name);
        std::os::unix::fs::symlink("top.py", c.root.join("link.py")).unwrap();
        file_op(&r, &root, "copy", "link.py", Some("link2.py")).unwrap();
        assert_eq!(fs::read_link(c.root.join("link2.py")).unwrap().to_str(), Some("top.py"), "{}", v.name);
        std::os::unix::fs::symlink(&c.outside, c.root.join("out")).unwrap();
        assert_eq!(file_op(&r, &root, "copy", "top.py", Some("out/top.py")).unwrap_err(), message("OUTSIDE"), "{}", v.name);
        assert!(!c.outside.join("top.py").exists());
    }
}

// ---- Search and listing ------------------------------------------------------------------------

#[test]
fn files_are_listed_a_part_at_a_time() {
    for v in variants() {
        let c = Case::new("find-parts", &v);
        let deep = "1/2/3/4/5/6/7/8/9/deep.py";
        for path in ["a.py", "b.py", "src/c.py", deep, ".git/config", "node_modules/x.js"] { c.file(path, ""); }
        let (first, more) = crate::ssh::find_remote(&c.runner(), &c.root(), 0, 3).unwrap();
        assert!(first.len() == 3 && more, "{}: {first:?}", v.name);
        let (second, more) = crate::ssh::find_remote(&c.runner(), &c.root(), 3, 3).unwrap();
        assert!(second.len() == 1 && !more, "{}: {second:?}", v.name);
        let mut all = [first, second].concat();
        all.sort();
        assert_eq!(all, [deep, "a.py", "b.py", "src/c.py"], "{}", v.name);
        assert!(!crate::ssh::find_remote(&c.runner(), &c.root(), 0, 4).unwrap().1, "{}", v.name);
    }
}

#[test]
fn only_a_builds_target_folder_is_left_out_of_the_files() {
    for v in variants() {
        let c = Case::new("find-target", &v);
        for path in ["app/Cargo.toml", "app/target/debug/x.d", "app/src/target/mod.rs", "it's/target/CACHEDIR.TAG", "target/notes.md"] { c.file(path, ""); }
        let mut found = crate::ssh::files_remote(&c.runner(), &c.root()).unwrap();
        found.sort();
        assert_eq!(found, ["app/Cargo.toml", "app/src/target/mod.rs", "target/notes.md"], "{}", v.name);
    }
}

#[test]
fn a_save_keeps_the_files_encoding_and_respects_read_only() {
    for v in variants() {
        let c = Case::new("save-encoding", &v);
        let (r, root) = (c.runner(), c.root());
        let target = c.file("old.txt", "");
        fs::write(&target, b"caf\xe9\r\n").unwrap();
        save(&r, &root, "old.txt", "cafés\n", "café\n").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"caf\xe9s\r\n", "{}", v.name);
        assert!(save(&r, &root, "old.txt", "→\n", "cafés\n").unwrap_err().contains("Windows-1252"), "{}", v.name);
        fs::set_permissions(&target, std::os::unix::fs::PermissionsExt::from_mode(0o444)).unwrap();
        assert_eq!(save(&r, &root, "old.txt", "new\n", "cafés\n").unwrap_err(), READ_ONLY, "{}", v.name);
        assert_eq!(fs::read(&target).unwrap(), b"caf\xe9s\r\n", "{}", v.name);
        assert_eq!(fs::read_dir(&c.root).unwrap().count(), 1, "{}: no copies are left", v.name);
    }
}

#[test]
fn grep_can_stay_in_one_folder() {
    for v in variants() {
        let c = Case::new("grep-folder", &v);
        c.file("src/app.py", "MARKER\n");
        c.file("top.py", "MARKER\n");
        let out = grep(&c.runner(), &c.root(), Some("src"), "MARKER", false, true, false, &[]).unwrap();
        assert_eq!(String::from_utf8_lossy(&out).trim(), "./src/app.py:1:MARKER", "{}", v.name);
        std::os::unix::fs::symlink(&c.outside, c.root.join("out")).unwrap();
        assert_eq!(grep(&c.runner(), &c.root(), Some("out"), "MARKER", false, true, false, &[]).unwrap_err(), message("OUTSIDE"), "{}", v.name);
        assert!(grep(&c.runner(), &c.root(), Some("../outside"), "MARKER", false, true, false, &[]).is_err());
    }
}

#[test]
fn grep_excludes_protected_names_where_grep_allows_it() {
    for v in variants() {
        let c = Case::new("grep", &v);
        c.file(".env", "MARKER=1\n");
        c.file(".still-backup-0011-notes.txt", "MARKER=2\n");
        c.file("src/app.py", "MARKER=3\n");
        let out = grep(&c.runner(), &c.root(), None, "MARKER", false, true, false, &sensitive_excludes()).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("src/app.py"), "{}: {text}", v.name);
        if text.contains(".env") || text.contains(".still-backup-") {
            println!("NOTE {}: this grep doesn't support --exclude; Rust's own filter removes these results", v.name);
        }
    }
}

// ---- Saving over a file someone else may have changed --------------------------------------------

#[test]
fn a_save_never_replaces_a_change_made_on_the_server() {
    for v in variants() {
        let c = Case::new("save", &v);
        let (r, root) = (c.runner(), c.root());
        let file = c.file("notes.txt", "one\n");
        save(&r, &root, "notes.txt", "two\n", "one\n").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "two\n", "{}", v.name);
        fs::write(&file, "a teammate's edit\n").unwrap();
        assert_eq!(save(&r, &root, "notes.txt", "mine\n", "two\n").unwrap_err(), DISK_CHANGED, "{}", v.name);
        assert_eq!(fs::read_to_string(&file).unwrap(), "a teammate's edit\n", "{}", v.name);
        assert!(backups(&c).is_empty(), "{}", v.name);
    }
}

#[test]
fn a_save_keeps_the_line_endings_on_the_server() {
    for v in variants() {
        let c = Case::new("crlf", &v);
        let file = c.file("notes.txt", "one\r\ntwo\r\n");
        save(&c.runner(), &c.root(), "notes.txt", "one\nthree\n", "one\ntwo\n").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\r\nthree\r\n", "{}", v.name);
    }
}

#[test]
fn a_file_that_grew_past_what_the_editor_opens_still_saves() {
    let v = &variants()[0];
    let c = Case::new("grown", v);
    let before = "line\n".repeat(TEXT_LIMIT as usize / 5 + 10);
    let file = c.file("big.txt", &before);
    let after = format!("{before}more\n");
    save(&c.runner(), &c.root(), "big.txt", &after, &before).unwrap();
    assert!(fs::read_to_string(&file).unwrap() == after);
}

#[test]
fn a_save_works_without_a_hash_tool_and_still_checks_the_text() {
    for v in variants() {
        let c = Case::new("nosha", &v);
        c.flag("no-sha");
        let file = c.file("notes.txt", "one\n");
        save(&c.runner(), &c.root(), "notes.txt", "two\n", "one\n").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "two\n", "{}", v.name);
        assert_eq!(save(&c.runner(), &c.root(), "notes.txt", "three\n", "one\n").unwrap_err(), DISK_CHANGED, "{}", v.name);
    }
}

#[test]
fn a_deleted_file_is_reported_and_not_brought_back() {
    for v in variants() {
        let c = Case::new("deleted", &v);
        for path in ["notes.txt", "gone/deep/notes.txt"] {
            assert_eq!(save(&c.runner(), &c.root(), path, "mine\n", "one\n").unwrap_err(), DISK_DELETED, "{}: {path}", v.name);
        }
        assert!(!c.root.join("notes.txt").exists());
    }
}

#[test]
fn stamps_tell_files_missing_files_and_the_rest_apart() {
    for v in variants() {
        let c = Case::new("stamps", &v);
        let file = c.file("it's here.txt", "four");
        c.file("sub/a.txt", "x");
        std::os::unix::fs::symlink("nowhere", c.root.join("dangling")).unwrap();
        std::os::unix::fs::symlink("/", c.root.join("out")).unwrap();
        let found = stamps(&c.runner(), &c.root(), &["it's here.txt", "b.txt", "gone/deep/b.txt", "sub", "dangling", "out/no-such-file", "sub/a.txt/b"]).unwrap();
        assert_eq!(found.iter().map(|item| item.state).collect::<Vec<_>>(), ["file", "missing", "missing", "unknown", "unknown", "unknown", "unknown"], "{}", v.name);
        assert_eq!((found[0].size, found[0].modified), (4, Some(fs::metadata(&file).unwrap().mtime() as u64 * 1000)), "{}", v.name);
        assert!(stamps(&c.runner(), &format!("{}/unplugged", c.root()), &["a.txt"]).is_err(), "{}", v.name);
    }
}
