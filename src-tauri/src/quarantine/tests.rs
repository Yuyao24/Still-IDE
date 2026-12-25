//! Step 4: no new copies of protected files in local history or backups, and the clean-up of old ones.
//! Every test works in its own temporary folders; nothing outside them is read or changed.
use super::*;
use crate::{backup, history};
use serde_json::json;

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Scratch {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("still-q-{name}-{}-{nanos:x}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let dir = PathBuf::from(crate::projects::plain(&dir.canonicalize().unwrap().to_string_lossy()));
        Scratch { dir }
    }
    fn data(&self) -> PathBuf { self.dir.join("data") }
    fn project(&self) -> PathBuf { self.dir.join("project") }
    fn env(&self) -> Env {
        Env { data: self.data(), projects: vec![self.project().to_string_lossy().into_owned()], hook: None }
    }
    fn root(&self) -> String { self.project().to_string_lossy().into_owned() }
    /// A file in the project.
    fn file(&self, path: &str, text: &str) {
        let full = self.project().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }
    /// A history folder as older versions of Still wrote it (no meta.json), for a project folder string.
    fn old_history(&self, root: &str, folder: &str, text: &str) -> PathBuf {
        let dir = self.data().join("history").join(history::hash_root(root)).join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("1700000000000.txt"), text).unwrap();
        dir
    }
    fn history_dir(&self, folder: &str) -> PathBuf { self.data().join("history").join(history::hash_root(&self.root())).join(folder) }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Put write permission back first (some tests remove it), then delete the test's own folder.
        #[cfg(unix)]
        let _ = std::process::Command::new("chmod").args(["-R", "u+rwx"]).arg(&self.dir).status();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[cfg(unix)]
fn is_root() -> bool { unsafe { libc::geteuid() == 0 } }

#[cfg(unix)]
fn link(target: &Path, at: &Path) { std::os::unix::fs::symlink(target, at).unwrap() }

#[cfg(windows)]
fn link(target: &Path, at: &Path) -> bool {
    // File links on Windows need Developer Mode or an elevated runner; tests that need one say so.
    std::os::windows::fs::symlink_file(target, at).is_ok()
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Every file below `dir` (relative paths), to show nothing was lost or deleted.
fn files(dir: &Path) -> Vec<String> {
    let mut list = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).into_iter().flatten().flatten() {
            let kind = entry.file_type().unwrap();
            if kind.is_dir() { stack.push(entry.path()) } else { list.push(rel_text(entry.path().strip_prefix(dir).unwrap())) }
        }
    }
    list.sort();
    list
}

fn version_texts(dir: &Path) -> Vec<String> {
    let mut list: Vec<String> = fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "txt"))
        .map(|entry| fs::read_to_string(entry.path()).unwrap()).collect();
    list.sort();
    list
}

// ---- Local history: no new copies ----

#[test]
fn history_skips_protected_files() {
    let s = Scratch::new("hist-skip");
    let base = s.data().join("history");
    for name in [".env", "config/.env.local", "id_rsa", "certs/server.pem", ".ssh/config", ".still-backup-app.py", "app.py.still-123"] {
        s.file(name, "secret");
        assert!(!history::save_in(&base, &s.root(), name, "secret", false).unwrap(), "{name} is protected by name");
        assert!(!exists(&s.history_dir(&history::key(name))) && !exists(&s.history_dir(&history::mangle(name))), "{name}: no history folder");
    }
    // The tab was judged protected at some point: nothing kept, whatever the file is called now.
    s.file("notes.txt", "hello");
    assert!(!history::save_in(&base, &s.root(), "notes.txt", "hello", true).unwrap());
    assert!(!exists(&s.history_dir(&history::key("notes.txt"))));
    // A project folder that can't be found: the check fails, so nothing is kept.
    assert!(!history::save_in(&base, &s.dir.join("missing").to_string_lossy(), "notes.txt", "hello", false).unwrap());
}

#[cfg(unix)]
#[test]
fn history_skips_links_to_protected_files() {
    let s = Scratch::new("hist-link");
    let base = s.data().join("history");
    s.file(".env", "API_KEY=1");
    link(Path::new(".env"), &s.project().join("settings.txt"));
    assert!(!history::save_in(&base, &s.root(), "settings.txt", "API_KEY=1", false).unwrap(), "judged by where it leads");
    link(Path::new("nowhere"), &s.project().join("dangling.txt"));
    assert!(!history::save_in(&base, &s.root(), "dangling.txt", "x", false).unwrap(), "a link that leads nowhere counts as protected");
    assert!(!exists(&s.data().join("history").join(history::hash_root(&s.root()))));
}

#[test]
fn history_copies_saved_in_the_same_millisecond_are_all_kept_newest_first() {
    let s = Scratch::new("hist-burst");
    let base = s.data().join("history");
    s.file("n.ipynb", "0");
    // Far faster than one per millisecond: each copy must still get its own file.
    let texts: Vec<String> = (0..20).map(|index| format!("version {index}")).collect();
    for text in &texts {
        assert!(history::save_in(&base, &s.root(), "n.ipynb", text, false).unwrap());
    }
    let listed = history::list_in(&base, &s.root(), "n.ipynb").unwrap();
    assert_eq!(listed.len(), texts.len());
    let newest: Vec<String> = listed.iter().map(|version| {
        let id = serde_json::to_value(version).unwrap()["id"].as_str().unwrap().to_owned();
        history::read_in(&base, &s.root(), "n.ipynb", &id).unwrap()
    }).collect();
    let expected: Vec<String> = texts.iter().rev().cloned().collect();
    assert_eq!(newest, expected, "newest first, none replaced");
}

#[test]
fn history_keeps_ordinary_files_privately_with_meta() {
    let s = Scratch::new("hist-ok");
    let base = s.data().join("history");
    s.file("src/app.py", "print(1)");
    assert!(history::save_in(&base, &s.root(), "src/app.py", "print(1)", false).unwrap());
    assert!(!history::save_in(&base, &s.root(), "src/app.py", "print(1)", false).unwrap(), "same as the newest copy");
    let dir = s.history_dir(&history::key("src/app.py"));
    assert_eq!(version_texts(&dir), vec!["print(1)"]);
    assert_eq!(read_meta(&dir), Some((s.root(), vec!["src/app.py".to_owned()])));
    // A file literally called src~app.py has its own folder.
    s.file("src~app.py", "other");
    assert!(history::save_in(&base, &s.root(), "src~app.py", "other", false).unwrap());
    assert_eq!(read_meta(&dir).unwrap().1, vec!["src/app.py".to_owned()]);
    assert_eq!(version_texts(&dir), vec!["print(1)"]);
    #[cfg(unix)]
    {
        assert_eq!(mode(&base), 0o700);
        assert_eq!(mode(dir.parent().unwrap()), 0o700);
        assert_eq!(mode(&dir), 0o700);
        for entry in fs::read_dir(&dir).unwrap().flatten() { assert_eq!(mode(&entry.path()), 0o600, "{:?}", entry.path()) }
    }
}

/// The texts local history offers for a file, newest first.
fn offered(s: &Scratch, path: &str) -> Vec<String> {
    let base = s.data().join("history");
    history::list_in(&base, &s.root(), path).unwrap().iter().map(|version| {
        let id = serde_json::to_value(version).unwrap()["id"].as_str().unwrap().to_owned();
        history::read_in(&base, &s.root(), path, &id).unwrap()
    }).collect()
}

#[test]
fn history_never_mixes_files_with_similar_names() {
    let s = Scratch::new("hist-mix");
    let base = s.data().join("history");
    // Names like these used to share a folder.
    let names = ["报告甲.md", "报告乙.md", "笔记.md", "日记.md", "a b.txt", "a~b.txt", "a@b.txt", "src/app.py", "src~app.py", "src app.py", "é.txt", "è.txt"];
    for name in names { s.file(name, "x") }
    for round in ["first", "second"] {
        for name in names { assert!(history::save_in(&base, &s.root(), name, &format!("{round} {name}"), false).unwrap(), "{name}") }
    }
    for name in names { assert_eq!(offered(&s, name), [format!("second {name}"), format!("first {name}")]) }
    // A version of one file can't be read through another (both may have one from the same millisecond).
    let id = serde_json::to_value(&history::list_in(&base, &s.root(), "报告甲.md").unwrap()[0]).unwrap()["id"].as_str().unwrap().to_owned();
    assert!(history::read_in(&base, &s.root(), "报告乙.md", &id).map_or(true, |text| text.ends_with("报告乙.md")));
}

#[test]
fn history_is_kept_for_long_paths() {
    // Together longer than a folder name may be, and the same at the end.
    let s = Scratch::new("hist-long");
    let base = s.data().join("history");
    let deep = format!("{0}/{0}/app.py", "d".repeat(130));
    let names = [format!("one/{deep}"), format!("two/{deep}")];
    for name in &names {
        s.file(name, "x");
        assert!(history::save_in(&base, &s.root(), name, name, false).unwrap());
    }
    for name in &names { assert_eq!(offered(&s, name), [name.as_str()]) }
}

#[test]
fn history_saves_at_the_same_moment_are_all_kept() {
    let s = Scratch::new("hist-race");
    let base = s.data().join("history");
    // The first saves of a file also make its folder and record.
    for round in 0..20 {
        let name = format!("f{round}.txt");
        s.file(&name, "x");
        std::thread::scope(|scope| {
            for text in ["a", "b", "c", "d"] {
                let (s, base, name) = (&s, &base, &name);
                scope.spawn(move || assert!(history::save_in(base, &s.root(), name, text, false).unwrap()));
            }
        });
        let mut texts = offered(&s, &name);
        texts.sort();
        assert_eq!(texts, ["a", "b", "c", "d"], "{name}");
    }
}

#[test]
fn one_file_opened_in_different_case_has_one_history() {
    let s = Scratch::new("hist-case");
    let base = s.data().join("history");
    let now = now_ms();
    s.file("docs/README.md", "x");
    // Windows and macOS disks ignore case; elsewhere a link leads to the same file the same way.
    #[cfg(unix)]
    if !s.project().join("docs/readme.md").exists() { link(Path::new("README.md"), &s.project().join("docs/readme.md")) }
    assert!(s.project().join("docs/readme.md").exists());
    shared_history(&s, "docs~README.md", &[(now - 1000, "older")], Some((now - 2000, &["docs/readme.md", "docs/README.md"])));
    assert!(history::save_in(&base, &s.root(), "docs/readme.md", "one", false).unwrap());
    assert!(history::save_in(&base, &s.root(), "docs/README.md", "two", false).unwrap());
    for name in ["docs/README.md", "docs/readme.md"] { assert_eq!(offered(&s, name), ["two", "one", "older"], "{name}") }
}

/// A folder as Still kept it before every path had its own: copies by time, and which paths were
/// recorded (from `since` on; None for versions of Still that recorded nothing).
fn shared_history(s: &Scratch, folder: &str, copies: &[(u64, &str)], recorded: Option<(u64, &[&str])>) -> PathBuf {
    let dir = s.history_dir(folder);
    fs::create_dir_all(&dir).unwrap();
    for (stamp, text) in copies { fs::write(dir.join(format!("{stamp}.txt")), text).unwrap() }
    if let Some((since, paths)) = recorded {
        let file = fs::File::create(dir.join(history::META)).unwrap();
        serde_json::to_writer(&file, &json!({ "root": s.root(), "paths": paths })).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_millis(since)).unwrap();
    }
    dir
}

#[test]
fn older_history_recorded_for_one_file_is_kept() {
    let s = Scratch::new("hist-old-one");
    let base = s.data().join("history");
    let now = now_ms();
    s.file("报告甲.md", "x");
    s.file("报告乙.md", "x");
    // The newest copy's time is still ahead (the clock went back): the next copy must sort first.
    shared_history(&s, "~~~.md", &[(now - 3000, "unknown"), (now - 2000, "one"), (now + 60_000, "two")], Some((now - 2000, &["报告甲.md"])));
    assert_eq!(offered(&s, "报告甲.md"), ["two", "one"], "not the copy from before paths were recorded");
    assert!(offered(&s, "报告乙.md").is_empty());
    assert!(!history::save_in(&base, &s.root(), "报告甲.md", "two", false).unwrap(), "same as the newest older copy");
    assert!(history::save_in(&base, &s.root(), "报告甲.md", "three", false).unwrap());
    assert!(history::save_in(&base, &s.root(), "报告乙.md", "other", false).unwrap());
    assert_eq!(offered(&s, "报告甲.md"), ["three", "two", "one"]);
    assert_eq!(offered(&s, "报告乙.md"), ["other"]);
}

#[test]
fn older_history_that_may_be_another_files_is_not_offered() {
    let s = Scratch::new("hist-old-mixed");
    let base = s.data().join("history");
    let now = now_ms();
    for name in ["报告甲.md", "报告乙.md", "日记.md", "a b.txt", "a~b.txt", "x.y/z.py"] { s.file(name, "x") }
    // Two files recorded: nothing tells their copies apart.
    let mixed = shared_history(&s, "~~~.md", &[(1_700_000_000_000, "expired"), (now - 1000, "either")], Some((1, &["报告甲.md", "报告乙.md"])));
    // Nothing recorded: characters that all became `~` can't be told apart, even with one such file left.
    shared_history(&s, "~~.md", &[(now - 1000, "either")], None);
    // Nothing recorded, and two current files that could have saved it.
    shared_history(&s, "a~b.txt", &[(now - 1000, "either")], None);
    // A record that can't be read might have named another file.
    let broken = shared_history(&s, "x.y~z.py", &[(now - 1000, "either")], None);
    fs::write(broken.join(history::META), "{").unwrap();
    for name in ["报告甲.md", "报告乙.md", "日记.md", "a b.txt", "a~b.txt", "x.y/z.py"] {
        assert!(offered(&s, name).is_empty(), "{name}");
        assert!(history::read_in(&base, &s.root(), name, &(now - 1000).to_string()).is_err(), "{name}");
    }
    // Saving starts a clean history. The old copies stay on disk until they are a week old, as before.
    assert!(history::save_in(&base, &s.root(), "报告甲.md", "mine", false).unwrap());
    assert_eq!(offered(&s, "报告甲.md"), ["mine"]);
    assert_eq!(version_texts(&mixed), ["either"]);
}

#[test]
fn older_history_without_a_record_is_kept_when_only_one_file_fits() {
    let s = Scratch::new("hist-old-plain");
    let now = now_ms();
    for name in ["src/app.py", "src/app~py", "src app.pyc", "notes.txt", "other/src/app.py"] { s.file(name, "x") }
    shared_history(&s, "src~app.py", &[(now - 1000, "app")], None);
    shared_history(&s, "notes.txt", &[(now - 1000, "notes")], None);
    assert_eq!(offered(&s, "src/app.py"), ["app"]);
    assert_eq!(offered(&s, "notes.txt"), ["notes"]);
    s.file("src app.py", "x");
    assert!(offered(&s, "src/app.py").is_empty(), "now two files fit");
}

fn rename(s: &Scratch, from: &str, to: &str) -> Result<()> {
    history::rename_in(&s.data().join("history"), &s.root(), from, to, || crate::workspace::rename_item(&s.root(), from, to))
}

#[test]
fn history_follows_a_renamed_or_moved_file() {
    let s = Scratch::new("hist-rename");
    let base = s.data().join("history");
    let now = now_ms();
    s.file("笔记.md", "x");
    fs::create_dir_all(s.project().join("sub")).unwrap();
    shared_history(&s, "~~.md", &[(now - 1000, "older")], Some((now - 2000, &["笔记.md"])));
    assert!(history::save_in(&base, &s.root(), "笔记.md", "one", false).unwrap());
    rename(&s, "笔记.md", "日记.md").unwrap();
    assert!(offered(&s, "笔记.md").is_empty());
    assert_eq!(offered(&s, "日记.md"), ["one", "older"]);
    assert!(!s.history_dir(&history::key("笔记.md")).exists(), "nothing left behind");
    rename(&s, "日记.md", "sub/d.md").unwrap();
    assert!(history::save_in(&base, &s.root(), "sub/d.md", "two", false).unwrap());
    assert_eq!(offered(&s, "sub/d.md"), ["two", "one", "older"]);
    assert_eq!(read_meta(&s.history_dir(&history::key("sub/d.md"))), Some((s.root(), vec!["sub/d.md".to_owned()])));
    // Two files that swap names swap histories.
    s.file("a.txt", "x");
    s.file("b.txt", "x");
    for name in ["a.txt", "b.txt"] { assert!(history::save_in(&base, &s.root(), name, name, false).unwrap()) }
    for (from, to) in [("a.txt", "c.txt"), ("b.txt", "a.txt"), ("c.txt", "b.txt")] { rename(&s, from, to).unwrap() }
    assert_eq!(offered(&s, "a.txt"), ["b.txt"]);
    assert_eq!(offered(&s, "b.txt"), ["a.txt"]);
}

#[test]
fn history_follows_files_in_a_renamed_folder() {
    let s = Scratch::new("hist-rename-dir");
    let base = s.data().join("history");
    let names = ["src/app.py", "src/deep/é.py", "src2/app.py", "src.py"];
    for name in names {
        s.file(name, "x");
        assert!(history::save_in(&base, &s.root(), name, name, false).unwrap());
    }
    let now = now_ms();
    s.file("src/old.py", "x");
    shared_history(&s, "src~old.py", &[(now - 1000, "older")], Some((now - 2000, &["src/old.py"])));
    rename(&s, "src", "lib").unwrap();
    assert_eq!(offered(&s, "lib/app.py"), ["src/app.py"]);
    assert_eq!(offered(&s, "lib/deep/é.py"), ["src/deep/é.py"]);
    assert_eq!(offered(&s, "lib/old.py"), ["older"]);
    for name in ["src2/app.py", "src.py"] { assert_eq!(offered(&s, name), [name], "not in the folder") }
}

#[test]
fn a_rename_leaves_history_alone_when_it_should() {
    let s = Scratch::new("hist-rename-not");
    let base = s.data().join("history");
    for name in ["a.txt", "b.txt"] {
        s.file(name, "x");
        assert!(history::save_in(&base, &s.root(), name, name, false).unwrap());
    }
    // A rename that fails.
    assert!(rename(&s, "a.txt", "b.txt").is_err());
    assert_eq!(offered(&s, "a.txt"), ["a.txt"]);
    assert_eq!(offered(&s, "b.txt"), ["b.txt"]);
    // A new name that is protected: no history is kept for it.
    rename(&s, "a.txt", ".env").unwrap();
    assert!(offered(&s, ".env").is_empty());
    assert!(!s.history_dir(&history::key(".env")).exists());
}

#[test]
fn old_copies_of_protected_files_do_not_follow_a_rename() {
    let s = Scratch::new("hist-rename-secret");
    let now = now_ms();
    for name in [".env", "id_rsa", ".ssh/config", "settings/a.txt"] { s.file(name, "x") }
    #[cfg(unix)]
    {
        link(Path::new(".env"), &s.project().join("link.txt"));
        shared_history(&s, "link.txt", &[(now - 1000, "SECRET")], None);
    }
    shared_history(&s, ".env", &[(now - 1000, "SECRET")], None);
    shared_history(&s, "id_rsa", &[(now - 1000, "SECRET")], Some((now - 2000, &["id_rsa"])));
    shared_history(&s, ".ssh~config", &[(now - 1000, "SECRET")], Some((now - 2000, &[".ssh/config"])));
    #[cfg(unix)]
    {
        rename(&s, "link.txt", "plain.txt").unwrap();
        assert!(offered(&s, "plain.txt").is_empty());
        // Renaming a link renames what it leads to, so put .env back.
        s.file(".env", "x");
    }
    for (from, to, file) in [(".env", "env.txt", "env.txt"), ("id_rsa", "key.txt", "key.txt"), (".ssh", "ssh", "ssh/config")] {
        rename(&s, from, to).unwrap();
        assert!(offered(&s, file).is_empty(), "{file}");
    }
    for folder in [".env", "id_rsa", ".ssh~config"] { assert_eq!(version_texts(&s.history_dir(folder)), ["SECRET"], "still where the clean-up looks") }
    let plan = scan(&s.env()).unwrap();
    assert_eq!(plan.exact.iter().chain(&plan.others).filter(|found| found.versions == 1 && !found.id.ends_with("link.txt")).count(), 3);
}

#[test]
fn deleted_files_are_listed_with_their_versions() {
    let s = Scratch::new("hist-deleted");
    let base = s.data().join("history");
    let now = now_ms();
    let day = 86_400_000;
    let listed = || history::deleted_in(&base, &s.root()).unwrap();
    for name in ["src/a.py", "src/deep/b.py", "kept.py", "gone.py", "old.py", "late.py", ".env"] { s.file(name, "x") }
    for text in ["one", "two"] { assert!(history::save_in(&base, &s.root(), "src/a.py", text, false).unwrap()) }
    for name in ["src/deep/b.py", "kept.py", "gone.py"] { assert!(history::save_in(&base, &s.root(), name, name, false).unwrap()) }
    shared_history(&s, "old.py", &[(now - 8 * day, "old")], Some((now - 9 * day, &["old.py"])));
    shared_history(&s, "late.py", &[(now - 8 * day, "late")], Some((now - 9 * day, &["late.py"])));
    shared_history(&s, ".env", &[(now - 1000, "SECRET")], Some((now - 2000, &[".env"])));
    assert!(listed().is_empty(), "nothing is deleted yet");
    // A folder and a file deleted in Still, the rest some other way.
    let delete = |path: &str| {
        let full = s.project().join(path);
        history::delete_in(&base, &s.root(), path, || if full.is_dir() { fs::remove_dir_all(&full) } else { fs::remove_file(&full) }.map_err(err)).unwrap();
    };
    delete("src");
    delete("late.py");
    for name in ["gone.py", "old.py", ".env"] { fs::remove_file(s.project().join(name)).unwrap() }
    let mut found: Vec<(String, bool, usize)> = listed().iter().map(|file| (file.path.clone(), file.deleted.is_some(), file.versions.len())).collect();
    found.sort();
    // old.py's only copy is past its week; late.py was deleted within it.
    assert_eq!(found, [("gone.py".to_owned(), false, 1), ("late.py".to_owned(), true, 1), ("src/a.py".to_owned(), true, 2), ("src/deep/b.py".to_owned(), true, 1)]);
    assert_eq!(offered(&s, "src/a.py"), ["two", "one"], "versions can be read while the file and its folder are gone");
    // The same file back (Git, say): no longer deleted, whatever its line endings.
    let a = || listed().into_iter().find(|file| file.path == "src/a.py").map(|file| (file.deleted.is_some(), file.versions.len()));
    s.file("src/a.py", "two");
    assert_eq!(a(), None);
    // Another file with its name: still listed, with only the versions from before.
    std::thread::sleep(Duration::from_millis(2));
    s.file("src/a.py", "new");
    assert!(history::save_in(&base, &s.root(), "src/a.py", "new", false).unwrap());
    assert_eq!(a(), Some((true, 2)));
    // That one gone some other way: the old note doesn't count.
    fs::remove_file(s.project().join("src/a.py")).unwrap();
    assert_eq!(a(), Some((false, 3)));
}

#[test]
fn renames_and_deleted_files_keep_their_histories_apart() {
    let s = Scratch::new("hist-deleted-renames");
    let base = s.data().join("history");
    let save = |path: &str, text: &str| { s.file(path, text); assert!(history::save_in(&base, &s.root(), path, text, false).unwrap()) };
    let delete = |path: &str| history::delete_in(&base, &s.root(), path, || fs::remove_file(s.project().join(path)).map_err(err)).unwrap();
    let listed = || {
        let mut list: Vec<_> = history::deleted_in(&base, &s.root()).unwrap().into_iter().map(|file| {
            let texts: Vec<_> = file.versions.iter().map(|version| history::read_in(&base, &s.root(), &file.path, &version.id).unwrap()).collect();
            (file.path, file.deleted.is_some(), texts.join(" "))
        }).collect();
        list.sort();
        list
    };
    let is = |list: &[(&str, bool, &str)]| assert_eq!(listed(), list.iter().map(|(path, deleted, texts)| (path.to_string(), *deleted, texts.to_string())).collect::<Vec<_>>());
    // Another file takes a deleted one's name, is edited, and moves on.
    save("a.py", "old a");
    save("b.py", "b");
    delete("a.py");
    rename(&s, "b.py", "a.py").unwrap();
    is(&[("a.py", true, "old a")]);
    save("a.py", "b edited");
    is(&[("a.py", true, "old a")]);
    rename(&s, "a.py", "c.py").unwrap();
    is(&[("a.py", true, "old a")]);
    assert_eq!(offered(&s, "c.py"), ["b edited", "b"]);
    // A deleted file in a renamed folder goes along, so it's restored in the folder's new place.
    save("src/d.py", "d");
    delete("src/d.py");
    rename(&s, "src", "lib").unwrap();
    is(&[("a.py", true, "old a"), ("lib/d.py", true, "d")]);
    // A file renamed to a protected name isn't deleted, and what it held isn't listed later either.
    save("keys.txt", "SECRET");
    rename(&s, "keys.txt", ".env").unwrap();
    is(&[("a.py", true, "old a"), ("lib/d.py", true, "d")]);
    save("keys.txt", "plain");
    delete("keys.txt");
    is(&[("a.py", true, "old a"), ("keys.txt", true, "plain"), ("lib/d.py", true, "d")]);
    // Back from the protected name, a file has its history again, deleted or not; so has a folder's.
    save("m.txt", "m");
    for (from, to) in [("m.txt", ".env.m"), (".env.m", "m.txt"), ("m.txt", "n.txt")] { rename(&s, from, to).unwrap() }
    assert_eq!(offered(&s, "n.txt"), ["m"]);
    for (from, to) in [("lib", ".ssh"), (".ssh", "lib2")] { rename(&s, from, to).unwrap() }
    rename(&s, "lib2", ".ssh").unwrap();
    rename(&s, ".ssh", "lib").unwrap();
    is(&[("a.py", true, "old a"), ("keys.txt", true, "plain"), ("lib/d.py", true, "d")]);
    // A deleted file that came back and was edited on is one file, with one history.
    save("g.txt", "one");
    save("g.txt", "two");
    delete("g.txt");
    s.file("g.txt", "one");
    history::resume(&base, &s.root(), "g.txt", "one").unwrap();
    save("g.txt", "three");
    is(&[("a.py", true, "old a"), ("keys.txt", true, "plain"), ("lib/d.py", true, "d")]);
    rename(&s, "g.txt", "h.txt").unwrap();
    assert_eq!(offered(&s, "h.txt"), ["three", "two", "one"]);
    // An empty new file isn't an old one back because that was once empty.
    save("e.py", "");
    save("e.py", "e");
    delete("e.py");
    s.file("e.py", "");
    assert!(listed().contains(&("e.py".into(), true, "e ".into())));
}

#[test]
fn a_deleted_file_is_put_back() {
    let s = Scratch::new("hist-restore");
    let base = s.data().join("history");
    let text = |path: &str| fs::read_to_string(s.project().join(path)).unwrap();
    let restore = |id: &str, to: &str, replace| history::restore_in(&base, &s.root(), "src/deep/a.py", id, to, replace, false);
    s.file("src/deep/a.py", "two");
    for text in ["one\n", "two\n"] { assert!(history::save_in(&base, &s.root(), "src/deep/a.py", text, false).unwrap()) }
    history::delete_in(&base, &s.root(), "src", || fs::remove_dir_all(s.project().join("src")).map_err(err)).unwrap();
    let versions = history::deleted_in(&base, &s.root()).unwrap().remove(0).versions;
    let (last, first) = (&versions[0].id, &versions[1].id);
    // An older version, with its folders; it's now the latest one, and nothing is listed as deleted.
    assert!(restore(first, "src/deep/a.py", false).unwrap());
    assert_eq!(text("src/deep/a.py"), "one\n");
    assert_eq!(offered(&s, "src/deep/a.py"), ["one\n", "two\n", "one\n"]);
    assert!(history::deleted_in(&base, &s.root()).unwrap().is_empty());
    // A newer file in its place is left alone unless replacing, and then its text is kept first.
    s.file("src/deep/a.py", "newer\r\n");
    assert!(!restore(last, "src/deep/a.py", false).unwrap());
    assert_eq!(text("src/deep/a.py"), "newer\r\n");
    assert!(restore(last, "src/deep/a.py", true).unwrap());
    assert_eq!(text("src/deep/a.py"), "two\r\n", "the file's line endings stay");
    assert_eq!(offered(&s, "src/deep/a.py")[..2], ["two\n", "newer\n"]);
    // A deleted file's line endings come back with it.
    s.file("crlf.txt", "a\r\nb\r\n");
    assert!(history::save_in(&base, &s.root(), "crlf.txt", "a\nb\n", false).unwrap());
    history::delete_in(&base, &s.root(), "crlf.txt", || fs::remove_file(s.project().join("crlf.txt")).map_err(err)).unwrap();
    let id = &history::deleted_in(&base, &s.root()).unwrap()[0].versions[0].id;
    assert!(history::restore_in(&base, &s.root(), "crlf.txt", id, "crlf.txt", false, false).unwrap());
    assert_eq!(text("crlf.txt"), "a\r\nb\r\n");
    // Under another name, and never outside the project.
    assert!(restore(first, "other/b.py", false).unwrap());
    assert_eq!(text("other/b.py"), "one\n");
    assert!(restore(first, "../b.py", false).is_err());
    // A file whose text can't be kept isn't replaced.
    s.file(".env", "SECRET");
    assert!(restore(first, ".env", true).is_err());
    assert_eq!(text(".env"), "SECRET");
    assert!(history::restore_in(&base, &s.root(), "src/deep/a.py", first, "other/b.py", true, true).is_err());
}

#[test]
fn history_is_the_same_however_the_project_is_written() {
    let s = Scratch::new("hist-root");
    let base = s.data().join("history");
    let slash = format!("{}/", s.root());
    s.file("a.txt", "x");
    // Kept by an older version under the path with a slash.
    let dir = base.join(history::hash_root(&slash)).join("a.txt");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{}.txt", now_ms() - 1000)), "older").unwrap();
    assert!(history::save_in(&base, &slash, "a.txt", "one", false).unwrap());
    assert!(history::save_in(&base, &s.root(), "a.txt", "two", false).unwrap());
    assert_eq!(offered(&s, "a.txt"), ["two", "one"]);
    assert_eq!(history::list_in(&base, &slash, "a.txt").unwrap().len(), 3);
}

#[test]
fn the_clean_up_reads_new_history_folder_names() {
    let s = Scratch::new("scan-key");
    let base = s.data().join("history");
    for name in ["config/app.txt", "src/app.py"] {
        s.file(name, "x");
        assert!(history::save_in(&base, &s.root(), name, "x", false).unwrap());
    }
    // One is no longer an ordinary file: its copies are found by its recorded path.
    let dir = s.history_dir(&history::key("config/app.txt"));
    fs::write(dir.join(history::META), json!({ "root": s.root(), "paths": ["config/.env"] }).to_string()).unwrap();
    // A folder whose record is gone is still judged by the name in front of the hash.
    s.old_history(&s.root(), &history::key("old/.env"), "X=1");
    let plan = scan(&s.env()).unwrap();
    assert_eq!(plan.exact.iter().map(|found| found.paths.clone()).collect::<Vec<_>>(), [["config/.env"]]);
    assert_eq!(plan.others.iter().map(|found| (found.id.ends_with(&history::key("old/.env")), found.reason.as_str())).collect::<Vec<_>>(), [(true, "unmatched")]);
}

#[test]
fn history_list_and_read_refuse_protected_files() {
    let s = Scratch::new("hist-read");
    let base = s.data().join("history");
    s.file(".env", "API_KEY=1");
    let dir = s.old_history(&s.root(), ".env", "API_KEY=1");
    assert!(dir.join("1700000000000.txt").exists());
    assert!(history::list_in(&base, &s.root(), ".env").unwrap().is_empty());
    assert!(history::read_in(&base, &s.root(), ".env", "1700000000000").is_err());
    assert!(history::read_in(&base, &s.root(), "app.py", "../x").is_err(), "ids are digits only");
}

// ---- Backups: no protected entries ----

fn entry(path: &str, flag: Option<bool>) -> Value {
    let mut value = json!({ "path": path, "contents": "edited", "base": "0", "time": 1 });
    if let Some(flag) = flag { value["everSensitive"] = json!(flag) }
    value
}

/// Writes a backup and returns the dropped paths (any reason) and the paths kept unverified.
fn write(dir: &Path, key: &str, entries: &Value) -> (Vec<String>, Vec<String>) {
    write_settled(dir, key, entries, &[])
}

fn write_settled(dir: &Path, key: &str, entries: &Value, settled: &[String]) -> (Vec<String>, Vec<String>) {
    let report = backup::write_in(dir, key, &entries.to_string(), settled).unwrap();
    (report.dropped.into_iter().map(|dropped| dropped.path).collect(), report.unverified)
}

fn stored(dir: &Path, key: &str) -> Option<Vec<Value>> {
    fs::read_to_string(dir.join(backup::backup_name(key))).ok().map(|text| serde_json::from_str(&text).unwrap())
}

fn restored(dir: &Path, key: &str) -> Vec<Value> { serde_json::from_str(&backup::read_in(dir, key)).unwrap() }

fn unverified(mut value: Value) -> Value { value["unverified"] = json!(true); value }

#[test]
fn backup_drops_protected_entries() {
    let s = Scratch::new("backup");
    let dir = s.data().join("backups");
    s.file("app.py", "x");
    s.file(".env", "API_KEY=1");
    let key = format!("|{}", s.root());
    let entries = json!([entry("app.py", Some(false)), entry(".env", Some(false)), entry("notes.md", Some(true)), entry("old.py", None), entry("key.pem", Some(false))]);
    let report = backup::write_in(&dir, &key, &entries.to_string(), &[]).unwrap();
    assert_eq!(report.dropped.iter().map(|dropped| (dropped.path.as_str(), dropped.reason)).collect::<Vec<_>>(),
        vec![(".env", "protected"), ("notes.md", "protected"), ("key.pem", "protected")]);
    assert!(report.unverified.is_empty());
    // A missing flag (released versions) is decided by the checks: old.py is checked and ordinary.
    assert_eq!(stored(&dir, &key).unwrap(), vec![entry("app.py", Some(false)), entry("old.py", None)]);
    #[cfg(unix)]
    {
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(backup::backup_name(&key))), 0o600);
    }
    assert!(!dir.join(format!("{}.partial", backup::backup_name(&key))).exists(), "written whole, then moved into place");
    // Only protected entries: no file at all.
    assert_eq!(write(&dir, &key, &json!([entry(".env", Some(false))])), (vec![".env".to_owned()], vec![]));
    assert!(stored(&dir, &key).is_none());
}

#[test]
fn backup_fails_closed_on_malformed_data() {
    let s = Scratch::new("backup-bad");
    let dir = s.data().join("backups");
    s.file("app.py", "x");
    let key = format!("|{}", s.root());
    write(&dir, &key, &json!([entry("app.py", Some(false))]));
    let before = fs::read_to_string(dir.join(backup::backup_name(&key))).unwrap();
    assert!(backup::write_in(&dir, &key, "{not json", &[]).is_err());
    assert!(backup::write_in(&dir, &key, "{\"path\": 1}", &[]).is_err(), "not a list");
    assert_eq!(fs::read_to_string(dir.join(backup::backup_name(&key))).unwrap(), before, "nothing written on error");
    // Entries without a path or contents, or with a path outside the project, are dropped as unreadable.
    let report = backup::write_in(&dir, &key, &json!([{ "contents": "x", "everSensitive": false }, { "path": "a.py", "everSensitive": false }, entry("../x.py", Some(false))]).to_string(), &[]).unwrap();
    assert_eq!(report.dropped.len(), 3);
    assert!(report.dropped.iter().all(|dropped| dropped.reason == "unreadable"));
}

#[test]
fn backup_remote_projects_are_judged_by_name_and_flag() {
    let s = Scratch::new("backup-remote");
    let dir = s.data().join("backups");
    let key = "host-1|/srv/app";
    assert_eq!(write(&dir, key, &json!([entry("app.py", Some(false)), entry(".env", Some(false)), entry("x.py", Some(true))])), (vec![".env".to_owned(), "x.py".to_owned()], vec![]));
    // The limitation: a remote file that only leads to a protected file through a link is judged by its
    // own name here (its tab's everSensitive flag still drops it once the editor has checked it).
    assert_eq!(write(&dir, key, &json!([entry("link-to-env.txt", Some(false))])), (vec![], vec![]));
}

#[cfg(unix)]
#[test]
fn backup_local_links_are_judged_by_target() {
    let s = Scratch::new("backup-link");
    let dir = s.data().join("backups");
    s.file(".env", "API_KEY=1");
    link(Path::new(".env"), &s.project().join("settings.txt"));
    let key = format!("|{}", s.root());
    assert_eq!(write(&dir, &key, &json!([entry("settings.txt", Some(false))])).0, vec!["settings.txt"]);
    assert_eq!(write(&dir, &key, &json!([entry("settings.txt", None)])).0, vec!["settings.txt"], "a released-version entry is checked against the file too");
}

#[test]
fn backup_read_checks_old_backups() {
    let s = Scratch::new("backup-read");
    let dir = s.data().join("backups");
    s.file("app.py", "x");
    let key = format!("|{}", s.root());
    fs::create_dir_all(&dir).unwrap();
    // As the released version wrote it: no flag at all.
    fs::write(dir.join(backup::backup_name(&key)), json!([entry(".env", None), entry("app.py", Some(false)), entry("b.py", None)]).to_string()).unwrap();
    assert_eq!(restored(&dir, &key), vec![entry("app.py", Some(false)), entry("b.py", None)]);
    fs::write(dir.join(backup::backup_name(&key)), "garbage").unwrap();
    assert_eq!(backup::read_in(&dir, &key), "[]");
}

// Probe scenario A: the project folder disappears while the project is open (an unplugged drive).
#[test]
fn scenario_a_an_unavailable_folder_keeps_the_backup() {
    let s = Scratch::new("scenario-a");
    let dir = s.data().join("backups");
    s.file("app.py", "x");
    let key = format!("|{}", s.root());
    write(&dir, &key, &json!([entry("app.py", Some(false))]));
    let away = s.dir.join("away");
    fs::rename(s.project(), &away).unwrap();
    let mut edited = entry("app.py", Some(false));
    edited["contents"] = json!("edit two");
    // Protected entries are still dropped; the others are kept, unverified, never deleted.
    assert_eq!(write(&dir, &key, &json!([edited.clone(), entry(".env", Some(false)), entry("legacy.py", None)])), (vec![".env".to_owned()], vec!["app.py".to_owned(), "legacy.py".to_owned()]));
    assert_eq!(stored(&dir, &key).unwrap(), vec![edited.clone(), entry("legacy.py", None)]);
    // While unavailable they come back only marked unverified.
    assert_eq!(restored(&dir, &key), vec![unverified(edited.clone()), unverified(entry("legacy.py", None))]);
    // A write that no longer lists them doesn't delete them.
    assert_eq!(write(&dir, &key, &json!([])), (vec![], vec!["app.py".to_owned(), "legacy.py".to_owned()]));
    assert_eq!(stored(&dir, &key).unwrap().len(), 2);
    // Folder back: checked again by Rust, then restored as ordinary.
    fs::rename(&away, s.project()).unwrap();
    assert_eq!(restored(&dir, &key), vec![edited, entry("legacy.py", None)]);
    // Checked and ordinary now, so a write that doesn't list them replaces them as usual.
    write(&dir, &key, &json!([]));
    assert!(stored(&dir, &key).is_none());
}

#[cfg(unix)]
#[test]
fn unverified_entries_that_turn_out_protected_are_never_restored() {
    let s = Scratch::new("recheck");
    let dir = s.data().join("backups");
    s.file("settings.txt", "plain");
    let key = format!("|{}", s.root());
    let away = s.dir.join("away");
    fs::rename(s.project(), &away).unwrap();
    assert_eq!(write(&dir, &key, &json!([entry("settings.txt", Some(false))])).1, vec!["settings.txt"]);
    // While the folder was away, settings.txt became a link to .env.
    s.file(".env", "API_KEY=1");
    link(Path::new(".env"), &s.project().join("settings.txt"));
    fs::remove_dir_all(&away).unwrap();
    assert!(restored(&dir, &key).is_empty(), "the recheck finds it protected");
    // The next write settles it: protected entries aren't carried forward.
    write(&dir, &key, &json!([]));
    assert!(stored(&dir, &key).is_none());
}

#[test]
fn unchecked_remote_entries_are_carried_until_settled() {
    let s = Scratch::new("remote-legacy");
    let dir = s.data().join("backups");
    let key = "host-1|/srv/app";
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(backup::backup_name(key)), json!([entry("notes.py", None), entry(".env", None)]).to_string()).unwrap();
    assert_eq!(restored(&dir, key), vec![unverified(entry("notes.py", None))], "released-version remote entries need Rust's check on restore");
    assert_eq!(write(&dir, key, &json!([])), (vec![], vec!["notes.py".to_owned()]), "carried, not deleted");
    assert_eq!(stored(&dir, key).unwrap(), vec![entry("notes.py", None)], "the protected one is gone, the unchecked one kept");
    write_settled(&dir, key, &json!([]), &["notes.py".to_owned()]);
    assert!(stored(&dir, key).is_none(), "settled after the editor's checked restore");
}

// Probe scenario B: first start of this version while a listed project's folder is unavailable.
#[test]
fn scenario_b_clean_up_leaves_unavailable_projects_backups() {
    let s = Scratch::new("scenario-b");
    s.file("app.py", "x");
    let env = s.env();
    let dir = s.data().join("backups");
    fs::create_dir_all(&dir).unwrap();
    let key = format!("|{}", s.root());
    let original = json!([entry("app.py", Some(false)), entry("notes.py", None)]).to_string();
    fs::write(dir.join(backup::backup_name(&key)), &original).unwrap();
    let away = s.dir.join("away");
    fs::rename(s.project(), &away).unwrap();
    let summary = migrate(&env);
    assert!(summary.done && summary.moved.is_empty(), "{:?}", summary.error);
    assert_eq!(fs::read_to_string(dir.join(backup::backup_name(&key))).unwrap(), original, "left exactly as it was");
    assert_eq!(summary.unverified.len(), 1);
    assert_eq!((summary.unverified[0].reason.as_str(), summary.unverified[0].paths.clone()), ("unavailable", vec!["app.py".to_owned(), "notes.py".to_owned()]));
    // Protected entries still move even then; the rest is written back.
    fs::write(dir.join(backup::backup_name(&key)), json!([entry("app.py", Some(false)), entry("id_rsa", None)]).to_string()).unwrap();
    let summary = migrate(&env);
    assert_eq!(summary.moved.len(), 1);
    assert_eq!(stored(&dir, &key).unwrap(), vec![entry("app.py", Some(false))]);
    // Folder back: restored after Rust's check.
    fs::rename(&away, s.project()).unwrap();
    assert_eq!(restored(&dir, &key), vec![entry("app.py", Some(false))]);
}

// Probe scenario C: a backup written by the released version (no everSensitive), folder available.
#[test]
fn scenario_c_released_version_backups_are_checked_not_quarantined() {
    let s = Scratch::new("scenario-c");
    s.file("app.py", "x");
    s.file(".env", "API_KEY=1");
    let env = s.env();
    let dir = s.data().join("backups");
    fs::create_dir_all(&dir).unwrap();
    let key = format!("|{}", s.root());
    let original = json!([entry("app.py", None)]).to_string();
    fs::write(dir.join(backup::backup_name(&key)), &original).unwrap();
    let summary = migrate(&env);
    assert!(summary.moved.is_empty() && summary.unverified.is_empty());
    assert_eq!(fs::read_to_string(dir.join(backup::backup_name(&key))).unwrap(), original, "kept in place");
    assert_eq!(restored(&dir, &key), vec![entry("app.py", None)]);
    // With a protected entry beside it: only that one moves.
    fs::write(dir.join(backup::backup_name(&key)), json!([entry(".env", None), entry("app.py", None)]).to_string()).unwrap();
    let summary = migrate(&env);
    assert_eq!(summary.moved.len(), 1);
    assert_eq!(summary.moved[0].paths, vec![".env"]);
    assert_eq!(stored(&dir, &key).unwrap(), vec![entry("app.py", None)]);
}

// ---- The clean-up: matching ----

/// A project with old history for protected and ordinary files, plus old backups.
fn seeded(name: &str) -> Scratch {
    let s = Scratch::new(name);
    let root = s.root();
    s.file(".env", "API_KEY=1");
    s.file(".env.example", "API_KEY=");
    s.file("src/app.py", "print(1)");
    s.file("a/.env", "B=2");
    s.file("a~.env", "ordinary");
    s.old_history(&root, ".env", "API_KEY=1");
    s.old_history(&root, ".env.example", "API_KEY=");
    s.old_history(&root, "src~app.py", "print(1)");
    // a/.env and a file literally called a~.env both map to a~.env.
    s.old_history(&root, "a~.env", "B=2");
    // A protected file that has since been deleted.
    s.old_history(&root, ".env.local", "OLD=1");
    // A project that's no longer on the project list.
    s.old_history("/somewhere/else", ".env", "GONE=1");
    s.old_history("/somewhere/else", "main.py", "x");
    s
}

#[test]
fn scan_matches_exactly_and_reports_the_rest() {
    let s = seeded("scan");
    let plan = scan(&s.env()).unwrap();
    let exact: Vec<&str> = plan.exact.iter().map(|found| found.id.rsplit('/').next().unwrap()).collect();
    assert_eq!(exact, vec![".env"], "only the folder one protected current file maps to");
    assert_eq!(plan.exact[0].paths, vec![".env"]);
    let others: Vec<(String, String)> = plan.others.iter().map(|found| (found.id.rsplit('/').next().unwrap().to_owned(), found.reason.clone())).collect();
    assert!(others.contains(&("a~.env".into(), "collision".into())), "{others:?}");
    assert!(others.contains(&(".env.local".into(), "unmatched".into())), "{others:?}");
    assert!(others.contains(&(".env".into(), "unlisted".into())), "{others:?}");
    assert!(!others.iter().any(|(name, _)| name == ".env.example" || name == "src~app.py" || name == "main.py"));
    let collision = plan.others.iter().find(|found| found.reason == "collision").unwrap();
    assert_eq!(collision.paths, vec!["a/.env", "a~.env"], "the report names every file that maps there");
    assert_eq!(plan.unlisted, 1);
}

#[cfg(unix)]
#[test]
fn scan_judges_links_by_target() {
    let s = Scratch::new("scan-link");
    s.file(".env", "API_KEY=1");
    link(Path::new(".env"), &s.project().join("settings.txt"));
    s.old_history(&s.root(), "settings.txt", "API_KEY=1");
    let plan = scan(&s.env()).unwrap();
    assert_eq!(plan.exact.len(), 1);
    assert_eq!(plan.exact[0].paths, vec!["settings.txt"]);
}

#[test]
fn root_variants_cover_windows_prefixes() {
    let plain = r"C:\Users\me\proj";
    let verbatim = r"\\?\C:\Users\me\proj";
    assert!(root_variants(verbatim).contains(&plain.to_owned()));
    assert!(root_variants(plain).contains(&verbatim.to_owned()));
    assert!(root_variants(r"C:\Users\me\proj\").contains(&plain.to_owned()));
    assert!(root_variants(r"\\?\UNC\server\share\p").contains(&r"\\server\share\p".to_owned()));
}

#[test]
fn history_written_for_a_verbatim_root_is_found() {
    // History saved under the \\?\ spelling of a project the list records without it.
    let s = seeded("verbatim");
    let mut env = s.env();
    env.projects.push(r"C:\proj".into());
    let alias = r"\\?\C:\proj";
    s.old_history(alias, ".env", "X=1");
    let plan = scan(&env).unwrap();
    let id = format!("history/{}/.env", history::hash_root(alias));
    let found = plan.others.iter().find(|found| found.id == id).expect("reported");
    assert_eq!(found.project.as_deref(), Some(r"C:\proj"), "matched to the listed project, not unlisted");
    // That folder doesn't exist on this machine, so no file can be checked: reported, never moved.
    assert_eq!(found.reason, "unmatched");
    assert!(!plan.exact.iter().any(|found| found.id == id));
    assert_eq!(plan.unlisted, 1);
}

// ---- The clean-up: moving ----

#[test]
fn migrate_moves_exact_matches_and_rewrites_backups() {
    let s = seeded("migrate");
    let env = s.env();
    let backups = s.data().join("backups");
    fs::create_dir_all(&backups).unwrap();
    let key = format!("|{}", s.root());
    fs::write(backups.join(backup::backup_name(&key)), json!([entry(".env", None), entry("src/app.py", Some(false))]).to_string()).unwrap();
    fs::write(backups.join("deadbeefdeadbeef.json"), "{broken").unwrap();
    fs::write(backups.join("0123456789abcdef.json.partial"), json!([entry("x.key", Some(false))]).to_string()).unwrap();
    fs::write(backups.join("1111111111111111.json"), json!([entry("keep.py", Some(false))]).to_string()).unwrap();
    let before = files(&s.data());
    let summary = migrate(&env);
    assert!(summary.done, "{:?}", summary.error);
    let moved: Vec<&str> = summary.moved.iter().map(|found| found.id.as_str()).collect();
    assert!(moved.contains(&format!("history/{}/.env", history::hash_root(&s.root())).as_str()), "{moved:?}");
    assert!(!s.history_dir(".env").exists());
    assert!(s.history_dir(".env.example").exists(), ".env.example is untouched");
    assert!(s.history_dir("src~app.py").exists());
    assert!(s.history_dir("a~.env").exists(), "a collision is reported, not moved");
    assert!(s.history_dir(".env.local").exists(), "unmatched copies are left untouched");
    // The backup keeps only the ordinary entry; the original is in quarantine.
    let kept: Vec<Value> = serde_json::from_str(&fs::read_to_string(backups.join(backup::backup_name(&key))).unwrap()).unwrap();
    assert_eq!(kept, vec![entry("src/app.py", Some(false))]);
    assert!(!backups.join("deadbeefdeadbeef.json").exists(), "unreadable backups are moved whole");
    assert!(!backups.join("0123456789abcdef.json.partial").exists());
    assert!(backups.join("1111111111111111.json").exists());
    // Nothing deleted: every file that was there is still somewhere in the data folder.
    let after = files(&s.data());
    let quarantined: Vec<&String> = after.iter().filter(|path| path.starts_with(QUARANTINE)).collect();
    assert!(quarantined.iter().any(|path| path.ends_with("manifest.json")));
    let count = |list: &[String]| list.iter().filter(|path| !path.ends_with("manifest.json") && !path.ends_with(STATUS)).count();
    assert_eq!(count(&after), count(&before) + 1, "one more: the rewritten backup beside its original");
    // Runs once: the second run finds nothing more to move.
    assert!(migrate(&env).moved.is_empty());
    #[cfg(unix)]
    {
        assert_eq!(mode(&s.data().join(QUARANTINE)), 0o700);
        assert_eq!(mode(&s.data().join("history")), 0o700);
        assert_eq!(mode(&s.history_dir("src~app.py").join("1700000000000.txt")), 0o600, "existing copies made private");
    }
}

#[test]
fn reviewed_copies_move_only_when_listed() {
    let s = seeded("more");
    let env = s.env();
    migrate(&env);
    assert!(quarantine_ids(&env, &[format!("history/{}/src~app.py", history::hash_root(&s.root()))]).is_err(), "not listed for review");
    assert!(quarantine_ids(&env, &["history/../../etc".into()]).is_err());
    let id = format!("history/{}/a~.env", history::hash_root(&s.root()));
    let moved = quarantine_ids(&env, std::slice::from_ref(&id)).unwrap();
    assert_eq!(moved.len(), 1);
    assert!(!s.history_dir("a~.env").exists());
    assert!(s.history_dir("src~app.py").exists());
}

#[test]
fn source_refuses_paths_outside_the_data_folder() {
    let s = Scratch::new("ids");
    let env = s.env();
    for id in ["history/../x/y", "backups/..", "backups/../../etc/passwd", "history/a", "config.json", "history/a/b/c", "backups/a\\..\\b", ""] {
        assert!(source(&env, id).is_err(), "{id}");
    }
    assert!(source(&env, "backups/0123.json").is_ok());
}

fn crash_at(step: &'static str) -> Hook {
    Box::new(move |name| if name == step { Err(format!("stopped at {step}")) } else { Ok(()) })
}

fn manifest_states(s: &Scratch) -> Vec<State> {
    let mut states = Vec::new();
    for run in fs::read_dir(s.data().join(QUARANTINE)).unwrap().flatten() {
        if let Some(manifest) = load_manifest(&run.path()) { states.extend(manifest.items.iter().map(|item| item.state)) }
    }
    states
}

#[test]
fn a_crash_at_any_step_is_recovered_without_loss() {
    for step in ["before-move", "after-move", "after-rewrite"] {
        // A project whose only copies to move are one backup (so the rewrite step is reached).
        let s = Scratch::new("crash");
        s.file("src/app.py", "x");
        let backups = s.data().join("backups");
        fs::create_dir_all(&backups).unwrap();
        let key = format!("|{}", s.root());
        let file = backups.join(backup::backup_name(&key));
        fs::write(&file, json!([entry(".env", None), entry("src/app.py", Some(false))]).to_string()).unwrap();
        let mut env = s.env();
        env.hook = Some(crash_at(step));
        let summary = migrate(&env);
        assert!(!summary.done && summary.error.as_deref() == Some(&format!("stopped at {step}")[..]), "{step}");
        assert_eq!(manifest_states(&s), vec![if step == "after-rewrite" { State::Moved } else { State::Pending }], "{step}: recorded before moving");
        env.hook = None;
        assert!(recover(&env).unwrap().is_empty(), "{step}: no conflicts");
        let expected = if step == "before-move" { State::NotMoved } else { State::Done };
        assert_eq!(manifest_states(&s), vec![expected], "{step}");
        if step == "before-move" {
            assert!(fs::read_to_string(&file).unwrap().contains(".env"), "not moved: the original is where it was");
            // The next run finishes the job.
            assert!(migrate(&env).done);
        }
        let kept: Vec<Value> = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(kept, vec![entry("src/app.py", Some(false))], "{step}");
        let originals = files(&s.data().join(QUARANTINE)).into_iter().filter(|path| path.contains("/items/")).count();
        assert_eq!(originals, 1, "{step}: the original is kept in quarantine");
    }
}

#[test]
fn a_crash_after_moving_history_is_recovered() {
    let s = seeded("crash-history");
    let mut env = s.env();
    env.hook = Some(crash_at("after-move"));
    assert!(!migrate(&env).done);
    assert!(!s.history_dir(".env").exists());
    env.hook = None;
    recover(&env).unwrap();
    assert_eq!(manifest_states(&s), vec![State::Done]);
}

#[test]
fn recovery_reports_conflicts_and_deletes_nothing() {
    let s = seeded("conflict");
    let mut env = s.env();
    env.hook = Some(crash_at("after-move"));
    migrate(&env);
    // Something put a folder back where the moved one was: both exist now.
    let back = s.old_history(&s.root(), ".env", "NEW=1");
    env.hook = None;
    let before = files(&s.data());
    let conflicts = recover(&env).unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(manifest_states(&s), vec![State::Conflict]);
    assert!(back.exists());
    let after: Vec<String> = files(&s.data()).into_iter().filter(|path| !path.ends_with("manifest.json")).collect();
    let before: Vec<String> = before.into_iter().filter(|path| !path.ends_with("manifest.json")).collect();
    assert_eq!(after, before, "recovery never deletes");
}

#[cfg(unix)]
#[test]
fn an_error_stops_the_run_with_nothing_deleted() {
    if is_root() {
        println!("SKIPPED an_error_stops_the_run_with_nothing_deleted: running as root, which can write to read-only folders");
        return;
    }
    let s = seeded("error");
    let mut env = s.env();
    let hash_dir = s.data().join("history").join(history::hash_root(&s.root()));
    let locked = hash_dir.clone();
    // Just before the move, the folder it's in becomes read-only, so the move fails.
    env.hook = Some(Box::new(move |name| {
        if name == "before-move" {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        }
        Ok(())
    }));
    let before = files(&s.data());
    let summary = migrate(&env);
    assert!(!summary.done);
    assert!(summary.error.unwrap().contains("Couldn't move"));
    assert_eq!(manifest_states(&s), vec![State::NotMoved]);
    assert!(s.history_dir(".env").join("1700000000000.txt").exists());
    let after: Vec<String> = files(&s.data()).into_iter().filter(|path| !path.starts_with(QUARANTINE) && !path.starts_with(STATUS)).collect();
    assert_eq!(after, before);
    // Not marked done: the next start runs it again.
    assert!(!read_status(&env).unwrap().done);
}

#[cfg(windows)]
#[test]
fn an_error_stops_the_run_with_nothing_deleted() {
    use std::os::windows::fs::OpenOptionsExt;
    let s = seeded("error");
    let held = s.history_dir(".env").join("1700000000000.txt");
    // A file inside the folder held open without delete sharing: Windows refuses to move the folder.
    let _handle = fs::OpenOptions::new().read(true).share_mode(0).open(&held).unwrap();
    let summary = migrate(&s.env());
    assert!(!summary.done, "the move should fail while a file inside is held open");
    assert_eq!(manifest_states(&s), vec![State::NotMoved]);
    assert!(held.exists());
}

// ---- Deleting the quarantine ----

#[test]
fn delete_removes_only_the_quarantine() {
    let s = seeded("delete");
    let env = s.env();
    migrate(&env);
    let outside = s.dir.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "keep").unwrap();
    let run = fs::read_dir(s.data().join(QUARANTINE)).unwrap().flatten().find(|entry| entry.path().is_dir()).unwrap().path();
    #[cfg(unix)]
    {
        link(&outside, &run.join("folder-link"));
        link(&outside.join("keep.txt"), &run.join("file-link"));
    }
    #[cfg(windows)]
    {
        let junction = run.join("folder-link");
        let status = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&junction).arg(&outside).status().unwrap();
        assert!(status.success(), "a junction for the test");
        if !link(&outside.join("keep.txt"), &run.join("file-link")) { println!("NOTE delete_removes_only_the_quarantine: file links unavailable on this runner; junction only") }
    }
    let removed = delete_quarantine(&env).unwrap();
    assert!(removed >= 1);
    assert_eq!(fs::read_dir(s.data().join(QUARANTINE)).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(outside.join("keep.txt")).unwrap(), "keep", "what links led to is untouched");
    assert!(s.history_dir("src~app.py").exists(), "history outside the quarantine is untouched");
    assert!(s.data().join(STATUS).exists(), "the clean-up stays marked done");
}

#[test]
fn delete_refuses_a_quarantine_folder_that_is_a_link() {
    let s = Scratch::new("delete-link");
    let env = s.env();
    let outside = s.dir.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "keep").unwrap();
    fs::create_dir_all(s.data()).unwrap();
    #[cfg(unix)]
    link(&outside, &s.data().join(QUARANTINE));
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(s.data().join(QUARANTINE)).arg(&outside).status().unwrap().success());
    assert!(delete_quarantine(&env).is_err());
    assert_eq!(fs::read_to_string(outside.join("keep.txt")).unwrap(), "keep");
    // Nothing there at all is fine.
    let empty = Scratch::new("delete-none");
    assert_eq!(delete_quarantine(&empty.env()).unwrap(), 0);
}

#[test]
fn status_counts_quarantined_copies_and_lists_others() {
    let s = seeded("status");
    let env = s.env();
    migrate(&env);
    let status = status(&env).unwrap();
    assert!(status.last.as_ref().unwrap().done);
    assert_eq!(status.quarantined, 1);
    assert_eq!(status.unlisted, 1);
    assert!(status.others.iter().any(|found| found.reason == "collision"));
    // No secret values in what Settings shows: names and reasons only.
    let text = serde_json::to_string(&status.others).unwrap();
    assert!(!text.contains("API_KEY=1") && !text.contains("B=2") && !text.contains("OLD=1"));
}
