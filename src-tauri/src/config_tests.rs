use super::*;

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("still-config-{name}-{}-{}", std::process::id(), now()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
    fn file(&self) -> PathBuf {
        self.0.join("config.json")
    }
    fn write(&self, text: impl AsRef<[u8]>) {
        fs::write(self.file(), text).unwrap();
    }
    fn open(&self) -> Store {
        Store::open(self.file())
    }
    fn damaged(&self) -> Vec<Vec<u8>> {
        let mut paths: Vec<PathBuf> = fs::read_dir(&self.0)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.to_string_lossy().contains("config.damaged-"))
            .collect();
        paths.sort();
        paths.iter().map(|path| fs::read(path).unwrap()).collect()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const GOOD: &str = r#"{
  "projectsRoot": "/home/me/Projects",
  "projects": [{ "path": "/a", "lastOpened": 5, "pinned": true }, { "path": "/b" }],
  "sshHosts": [{ "id": "h1", "name": "Box", "host": "box", "port": 2222, "source": "saved" }],
  "settings": { "theme": "still-dark", "tabSize": 2 }
}"#;

fn notice(store: &Store) -> Option<String> {
    store.trouble.lock().unwrap().notice.take()
}
fn paths(store: &Store) -> Vec<String> {
    store.read(|config| config.projects.iter().map(|project| project.path.clone()).collect()).unwrap()
}
fn touch(store: &Store) -> Result<()> {
    store.update(|config| {
        config.projects.push(ProjectRecord { path: "/new".into(), ..Default::default() });
        Ok(())
    })
}

#[test]
fn a_good_file_and_a_new_installation_say_nothing() {
    let folder = Folder::new("good");
    let fresh = folder.open();
    assert!(notice(&fresh).is_none() && paths(&fresh).is_empty() && !folder.file().exists());
    folder.write(GOOD);
    let store = folder.open();
    assert!(notice(&store).is_none() && folder.damaged().is_empty());
    assert_eq!(paths(&store), ["/a", "/b"]);
    assert_eq!(fs::read_to_string(folder.file()).unwrap(), GOOD, "reading doesn't rewrite it");
}

/// F-048: a cut-off file lost everything, and the next change wrote that over it.
#[test]
fn a_cut_off_file_comes_back_from_the_second_copy_and_is_kept() {
    let folder = Folder::new("cut");
    folder.write(GOOD);
    touch(&folder.open()).unwrap();
    let whole = fs::read(folder.file()).unwrap();
    for damaged in [whole[..whole.len() - 1].to_vec(), whole[..40].to_vec(), Vec::new(), vec![0; 300]] {
        let before = folder.damaged().len();
        folder.write(&damaged);
        let store = folder.open();
        assert_eq!(paths(&store), ["/a", "/b", "/new"]);
        assert_eq!(store.read(|config| config.ssh_hosts[0].port).unwrap(), Some(2222));
        assert_eq!(store.read(|config| config.settings["theme"].clone()).unwrap(), "still-dark");
        let said = notice(&store).unwrap();
        assert!(said.contains("second copy") && said.contains("config.damaged-"), "{said}");
        assert!(notice(&store).is_none(), "said once");
        assert_eq!(folder.damaged().len(), before + 1);
        assert_eq!(folder.damaged().last().unwrap(), &damaged);
        // The next start is an ordinary one.
        let again = folder.open();
        assert!(notice(&again).is_none());
        assert_eq!(paths(&again), ["/a", "/b", "/new"]);
    }
}

#[test]
fn without_a_second_copy_the_damaged_file_is_still_kept() {
    let folder = Folder::new("alone");
    folder.write(&GOOD[..100]);
    let store = folder.open();
    assert!(notice(&store).unwrap().contains("no second copy"));
    touch(&store).unwrap();
    assert_eq!(folder.damaged(), [GOOD.as_bytes()[..100].to_vec()]);
}

/// F-048: one wrong value lost everything too. Only that value goes.
#[test]
fn a_wrong_value_costs_only_itself() {
    let folder = Folder::new("value");
    let text = GOOD
        .replace("2222", "70000")
        .replace("\"pinned\": true", "\"pinned\": \"yes\"")
        .replace("{ \"path\": \"/b\" }", "{ \"path\": \"/b\" }, 7, { \"path\": 3 }");
    folder.write(&text);
    let store = folder.open();
    assert_eq!(paths(&store), ["/a", "/b"]);
    store
        .read(|config| {
            assert_eq!(config.projects_root.as_deref(), Some("/home/me/Projects"));
            assert_eq!((config.projects[0].last_opened, config.projects[0].pinned), (Some(5), false));
            assert_eq!((config.ssh_hosts[0].host.as_str(), config.ssh_hosts[0].port), ("box", None));
            assert_eq!(config.settings["tabSize"], 2);
        })
        .unwrap();
    assert!(notice(&store).unwrap().contains("replaced or left out"));
    assert_eq!(folder.damaged(), [text.into_bytes()]);
}

#[test]
fn a_byte_order_mark_is_not_damage() {
    let folder = Folder::new("bom");
    folder.write([b"\xef\xbb\xbf", GOOD.as_bytes()].concat());
    let store = folder.open();
    assert!(notice(&store).is_none());
    assert_eq!(paths(&store), ["/a", "/b"]);
}

/// A file that can't be read isn't written over; once it can be, the change goes on top of it.
#[test]
fn an_unreadable_file_is_left_alone() {
    let folder = Folder::new("unreadable");
    // A folder in its place can't be read as a file, on every system and for every user.
    fs::create_dir(folder.file()).unwrap();
    let store = folder.open();
    assert!(notice(&store).unwrap().contains("can’t read"));
    assert!(touch(&store).is_err());
    assert!(folder.file().is_dir());
    fs::remove_dir(folder.file()).unwrap();
    folder.write(GOOD);
    touch(&store).unwrap();
    assert_eq!(paths(&folder.open()), ["/a", "/b", "/new"]);
}

#[test]
fn an_edit_by_hand_is_picked_up() {
    let folder = Folder::new("hand");
    folder.write(GOOD);
    let store = folder.open();
    folder.write(GOOD.replace("\"tabSize\": 2", "\"tabSize\": 8"));
    store.reload().unwrap();
    assert_eq!(store.read(|config| config.settings["tabSize"].clone()).unwrap(), 8);
}

#[test]
fn only_the_newest_damaged_files_are_kept() {
    let folder = Folder::new("many");
    for turn in 0..8 {
        folder.write(format!("broken {turn}"));
        folder.open();
    }
    let kept = folder.damaged();
    assert_eq!(kept.len(), DAMAGED_KEEP);
    assert_eq!(kept.last().unwrap(), b"broken 7");
}

/// Valid JSON, but a whole section is of the wrong kind: that section comes from the second copy.
#[test]
fn a_section_of_the_wrong_kind_comes_from_the_second_copy() {
    for (from, to) in [
        ("\"projects\": [{ \"path\": \"/a\", \"lastOpened\": 5, \"pinned\": true }, { \"path\": \"/b\" }]", "\"projects\": null"),
        ("[{ \"id\": \"h1\", \"name\": \"Box\", \"host\": \"box\", \"port\": 2222, \"source\": \"saved\" }]", "{}"),
        ("{ \"theme\": \"still-dark\", \"tabSize\": 2 }", "[]"),
    ] {
        let folder = Folder::new("section");
        folder.write(GOOD);
        folder.open();
        assert!(GOOD.contains(from));
        folder.write(GOOD.replace(from, to));
        let store = folder.open();
        assert!(notice(&store).is_some());
        for store in [store, folder.open()] {
            assert_eq!(paths(&store), ["/a", "/b"]);
            assert_eq!(store.read(|config| (config.ssh_hosts.len(), config.settings["tabSize"].clone())).unwrap(), (1, 2.into()));
        }
    }
}

#[test]
fn a_file_that_is_no_configuration_or_is_gone_comes_back_from_the_second_copy() {
    for text in [Some("[]"), Some("null"), Some("7"), Some("{}"), Some("{\"settings\":{}}"), None] {
        let folder = Folder::new("other");
        folder.write(GOOD);
        folder.open();
        match text {
            Some(text) => folder.write(text),
            None => fs::remove_file(folder.file()).unwrap(),
        }
        let store = folder.open();
        assert!(notice(&store).is_some());
        assert_eq!(paths(&store), ["/a", "/b"]);
        assert_eq!(folder.damaged().len(), text.is_some() as usize);
        assert_eq!(paths(&folder.open()), ["/a", "/b"]);
    }
}

#[test]
fn a_file_without_every_section_is_fine_when_there_is_no_second_copy() {
    let folder = Folder::new("partial");
    folder.write("{\"projects\":[{\"path\":\"/a\"}]}");
    let store = folder.open();
    assert!(notice(&store).is_none() && folder.damaged().is_empty());
    assert_eq!(paths(&store), ["/a"]);
}
