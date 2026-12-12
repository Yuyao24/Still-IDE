//! Files that may hold secrets (`.env`, private keys, credential files). This is the one place that
//! decides: the patterns live in `src/sensitive.json`, shared with the interface (which only uses them
//! for labels), and `path_check` judges a path the way the file system will actually open it — after
//! the usual project-boundary checks, and on the resolved target as well as the name asked for.
use crate::workspace::{err, relative, resolve, root, Result};
use serde::{Deserialize, Serialize};
use std::{
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};

#[derive(Deserialize)]
struct Prefix {
    prefix: String,
    #[serde(default)]
    except: Vec<String>,
    #[serde(default, rename = "exceptSuffix")]
    except_suffix: Option<String>,
}

#[derive(Deserialize)]
struct Patterns {
    names: Vec<String>,
    prefixes: Vec<Prefix>,
    extensions: Vec<String>,
    folders: Vec<String>,
    #[serde(rename = "stillFiles")]
    still_files: StillFiles,
}

/// Still's own temporary and backup copies. They can hold a copy of any file, so they are always
/// sensitive, whatever the original was called.
#[derive(Deserialize)]
struct StillFiles {
    prefixes: Vec<String>,
    /// Older versions left `<name>.still-<digits>` while saving over SSH.
    #[serde(rename = "legacySuffix")]
    legacy_suffix: String,
}

fn still_matches(name: &str, rules: &StillFiles) -> bool {
    rules.prefixes.iter().any(|prefix| name.starts_with(prefix.as_str()))
        || name.rfind(rules.legacy_suffix.as_str()).is_some_and(|at| {
            let digits = &name[at + rules.legacy_suffix.len()..];
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// grep `--exclude` patterns for the same rules, as `f:<glob>` (files) and `d:<name>` (folders), for
/// remote searches. Only a first line of defence: every result is still judged by its resolved path.
pub fn exclude_globs() -> Vec<String> {
    let patterns = patterns();
    let mut out: Vec<String> = Vec::new();
    out.extend(patterns.names.iter().map(|name| format!("f:{name}")));
    out.extend(patterns.prefixes.iter().map(|rule| format!("f:{}*", rule.prefix)));
    out.extend(patterns.extensions.iter().map(|extension| format!("f:*{extension}")));
    out.extend(patterns.folders.iter().map(|folder| format!("d:{folder}")));
    out.extend(patterns.still_files.prefixes.iter().map(|prefix| format!("f:{prefix}*")));
    out.push(format!("f:*{}[0-9]*", patterns.still_files.legacy_suffix));
    out
}

/// Whether a path's last part is one of Still's temporary or backup copies.
pub fn is_still_file(path: &str) -> bool {
    let Some(last) = path.split(['/', '\\']).rfind(|segment| !segment.is_empty()) else { return false };
    variants(last).iter().any(|name| still_matches(name, &patterns().still_files))
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    // Built into the app; a malformed file fails the tests, so it can't ship.
    PATTERNS.get_or_init(|| serde_json::from_str(include_str!("../../src/sensitive.json")).expect("src/sensitive.json is valid"))
}

/// The ways Windows would open a name: case doesn't matter, trailing dots and spaces are dropped, and
/// anything after a colon names a stream of the same file (`.env::$DATA` reads `.env`).
fn variants(segment: &str) -> Vec<String> {
    let lower = segment.to_lowercase();
    let mut out = vec![lower.clone()];
    let stream = lower.split(':').next().unwrap_or("").to_string();
    for candidate in [lower.trim_end_matches(['.', ' ']).to_string(), stream.trim_end_matches(['.', ' ']).to_string()] {
        if !candidate.is_empty() && !out.contains(&candidate) { out.push(candidate) }
    }
    out
}

fn name_matches(name: &str, patterns: &Patterns) -> bool {
    patterns.names.iter().any(|item| item == name)
        || patterns.prefixes.iter().any(|rule| {
            name.starts_with(&rule.prefix)
                && !rule.except.iter().any(|item| item == name)
                && !rule.except_suffix.as_deref().is_some_and(|suffix| name.ends_with(suffix))
        })
        || patterns.extensions.iter().any(|extension| name.ends_with(extension))
}

/// Whether a project-relative path may hold secrets, by its name and its folders. Either separator
/// counts, case doesn't matter, and every Windows spelling of a name is checked.
pub fn is_sensitive(path: &str) -> bool {
    let patterns = patterns();
    let segments: Vec<&str> = path.split(['/', '\\']).filter(|segment| !segment.is_empty()).collect();
    let Some(last) = segments.last() else { return false };
    segments.iter().any(|segment| variants(segment).iter().any(|name| patterns.folders.iter().any(|folder| folder == name)))
        || variants(last).iter().any(|name| name_matches(name, patterns) || still_matches(name, &patterns.still_files))
}

#[derive(Serialize, Debug, PartialEq)]
pub struct PathCheck {
    pub sensitive: bool,
    /// What decided it: "name" (the path as asked for), "target" (where it really leads, through
    /// links), "unresolved" (a link that leads nowhere, treated as sensitive) or "none".
    pub matched: &'static str,
}

pub(crate) fn relative_text(path: &Path) -> String {
    path.components().filter_map(|part| match part { Component::Normal(name) => Some(name.to_string_lossy().into_owned()), _ => None }).collect::<Vec<_>>().join("/")
}

/// Judges `path` inside the (canonical) project `base`. The existing boundary checks run first and
/// keep their errors; the matcher never replaces them.
pub fn check(base: &Path, path: &str) -> Result<PathCheck> {
    let asked = relative(path)?;
    let by_name = is_sensitive(path);
    let full = base.join(asked);
    let verdict = |target: bool| match (by_name, target) {
        (true, _) => PathCheck { sensitive: true, matched: "name" },
        (false, true) => PathCheck { sensitive: true, matched: "target" },
        _ => PathCheck { sensitive: false, matched: "none" },
    };
    match full.canonicalize() {
        Ok(_) => {
            // The same check every file read uses: followed through links, still inside the project.
            let resolved = resolve(base, path)?;
            let inside = resolved.strip_prefix(base).map_err(err)?;
            Ok(verdict(is_sensitive(&relative_text(inside))))
        }
        // A link that exists but leads nowhere: where it would lead is unknown, so it counts as sensitive.
        Err(_) if full.symlink_metadata().is_ok() => Ok(PathCheck { sensitive: true, matched: "unresolved" }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Not there yet (a file about to be created): judge the nearest folder that exists, resolved,
            // plus the rest of the name as asked.
            let mut existing: &Path = &full;
            let mut rest: Vec<PathBuf> = Vec::new();
            let canonical = loop {
                let Some(parent) = existing.parent() else { return Err("Expected a path inside the workspace.".into()) };
                if let Some(name) = existing.file_name() { rest.push(PathBuf::from(name)) }
                existing = parent;
                if let Ok(found) = existing.canonicalize() { break found }
            };
            if !canonical.starts_with(base) {
                return Err("The path points outside the workspace.".into());
            }
            let mut target = canonical.strip_prefix(base).map_err(err)?.to_path_buf();
            for name in rest.iter().rev() { target.push(name) }
            Ok(verdict(is_sensitive(&relative_text(&target))))
        }
        Err(error) => Err(err(error)),
    }
}

/// Whether a file in the project may hold secrets. Callers treat a failed check as sensitive.
#[tauri::command]
pub fn path_check(root_path: String, path: String) -> Result<PathCheck> {
    check(&root(&root_path)?, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Cases {
        sensitive: Vec<String>,
        #[serde(rename = "notSensitive")]
        not_sensitive: Vec<String>,
    }

    /// The same cases the TypeScript parity check uses (`scripts/check-sensitive.mjs`).
    fn cases() -> Cases {
        serde_json::from_str(include_str!("sensitive_cases.json")).expect("sensitive_cases.json is valid")
    }

    #[test]
    fn patterns_load() {
        let patterns = patterns();
        assert!(patterns.names.contains(&".envrc".to_string()));
        assert!(patterns.prefixes.iter().any(|rule| rule.prefix == "id_dsa" && rule.except_suffix.as_deref() == Some(".pub")));
    }

    #[test]
    fn shared_cases() {
        let cases = cases();
        for path in &cases.sensitive { assert!(is_sensitive(path), "should be sensitive: {path}") }
        for path in &cases.not_sensitive { assert!(!is_sensitive(path), "should not be sensitive: {path}") }
    }

    #[test]
    fn requested_additions() {
        assert!(is_sensitive("id_dsa") && is_sensitive("keys/ID_DSA"));
        assert!(!is_sensitive("id_dsa.pub") && !is_sensitive("keys/id_dsa.PUB"));
        assert!(is_sensitive(".envrc") && is_sensitive("app/.envrc"));
        assert!(!is_sensitive("envrc") && !is_sensitive("envrc.md"));
    }

    /// A throwaway project folder, removed when the test ends.
    struct Project(PathBuf);
    impl Project {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
            let path = std::env::temp_dir().join(format!("still-sensitive-{name}-{}-{nanos:x}", std::process::id()));
            std::fs::create_dir_all(path.join("project")).unwrap();
            Project(path)
        }
        fn base(&self) -> PathBuf { self.0.join("project").canonicalize().unwrap() }
        fn outside(&self) -> PathBuf { self.0.clone() }
        fn file(&self, relative: &str, text: &str) -> PathBuf {
            let path = self.0.join("project").join(relative);
            if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).unwrap() }
            std::fs::write(&path, text).unwrap();
            path
        }
    }
    impl Drop for Project {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn boundary_checks_run_first_with_their_errors() {
        let project = Project::new("boundary");
        let base = project.base();
        project.file("app.py", "x = 1\n");
        for path in ["../x", "a/../../x", "", ".", "/etc/passwd"] {
            assert_eq!(check(&base, path).unwrap_err(), "Expected a path inside the workspace.", "{path:?}");
        }
        #[cfg(windows)]
        for path in [r"C:\x", r"\\server\share\x", r"\x", r"a\..\..\x"] {
            assert_eq!(check(&base, path).unwrap_err(), "Expected a path inside the workspace.", "{path:?}");
        }
        assert_eq!(check(&base, "app.py").unwrap(), PathCheck { sensitive: false, matched: "none" });
    }

    #[test]
    fn existing_and_new_files() {
        let project = Project::new("files");
        let base = project.base();
        project.file(".env", "SECRET=1\n");
        project.file(".env.example", "SECRET=\n");
        project.file("src/app.py", "x = 1\n");
        assert_eq!(check(&base, ".env").unwrap(), PathCheck { sensitive: true, matched: "name" });
        assert_eq!(check(&base, ".env.example").unwrap(), PathCheck { sensitive: false, matched: "none" });
        assert_eq!(check(&base, "src/app.py").unwrap(), PathCheck { sensitive: false, matched: "none" });
        // Not there yet: the resolved parent folder plus the requested name.
        assert_eq!(check(&base, "config/.env.local").unwrap(), PathCheck { sensitive: true, matched: "name" });
        assert_eq!(check(&base, "src/new.py").unwrap(), PathCheck { sensitive: false, matched: "none" });
        assert_eq!(check(&base, "new/deeper/file.txt").unwrap(), PathCheck { sensitive: false, matched: "none" });
    }

    /// Makes a file or folder link; false when this machine doesn't allow it (said in the output).
    fn link(target: &Path, at: &Path) -> bool {
        #[cfg(unix)]
        { std::os::unix::fs::symlink(target, at).unwrap(); true }
        #[cfg(windows)]
        {
            let made = if target.is_dir() { std::os::windows::fs::symlink_dir(target, at) } else { std::os::windows::fs::symlink_file(target, at) };
            match made {
                Ok(()) => true,
                Err(error) => { println!("SKIPPED symlink checks: this machine doesn't allow creating symlinks ({error})"); false }
            }
        }
    }

    #[test]
    fn links_are_judged_by_where_they_lead() {
        let project = Project::new("links");
        let base = project.base();
        let env = project.file(".env", "SECRET=1\n");
        let real = project.file("real.txt", "hello\n");
        std::fs::create_dir_all(base.join(".ssh")).unwrap();
        std::fs::write(base.join(".ssh/known_hosts"), "host\n").unwrap();
        std::fs::write(project.outside().join("outside.txt"), "outside\n").unwrap();
        if !link(&env, &base.join("notes.txt")) { return }
        // A harmless name that leads to .env is caught by its target.
        assert_eq!(check(&base, "notes.txt").unwrap(), PathCheck { sensitive: true, matched: "target" });
        // A sensitive-looking name is caught by its name, whatever it leads to.
        assert!(link(&real, &base.join(".env.local")));
        assert_eq!(check(&base, ".env.local").unwrap(), PathCheck { sensitive: true, matched: "name" });
        // A folder link to .ssh: files through it are sensitive.
        assert!(link(&base.join(".ssh"), &base.join("cfg")));
        assert_eq!(check(&base, "cfg/known_hosts").unwrap(), PathCheck { sensitive: true, matched: "target" });
        // New files through that folder link are judged by the resolved parent.
        assert_eq!(check(&base, "cfg/new_key_file").unwrap(), PathCheck { sensitive: true, matched: "target" });
        // A link out of the project is refused by the existing boundary check, with its usual error.
        assert!(link(&project.outside().join("outside.txt"), &base.join("escape.txt")));
        assert_eq!(check(&base, "escape.txt").unwrap_err(), "The path points outside the workspace.");
        // A folder link out of the project refuses new files through it too.
        assert!(link(&project.outside(), &base.join("up")));
        assert_eq!(check(&base, "up/brand_new.txt").unwrap_err(), "The path points outside the workspace.");
        // A link that leads nowhere counts as sensitive.
        assert!(link(&base.join("missing.txt"), &base.join("dangling.txt")));
        assert_eq!(check(&base, "dangling.txt").unwrap(), PathCheck { sensitive: true, matched: "unresolved" });
    }

    #[cfg(windows)]
    #[test]
    fn windows_spellings_of_a_name() {
        let project = Project::new("spellings");
        let base = project.base();
        project.file(".env", "SECRET=1\n");
        // Trailing dots and spaces, and a stream of the file, all open .env on Windows.
        // Each must come back sensitive, or be refused outright (callers treat a refusal as sensitive).
        for path in [".env.", ".env ", ".env::$DATA", ".ENV"] {
            match check(&base, path) {
                Ok(result) => assert!(result.sensitive, "{path:?} should be sensitive"),
                Err(error) => println!("{path:?} was refused ({error}), which callers treat as sensitive"),
            }
        }
    }

    /// 8.3 short names (ENV~1) open the same file; the resolved target catches them.
    #[cfg(windows)]
    #[test]
    fn windows_short_names() {
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let project = Project::new("short");
        let base = project.base();
        let long = project.file(".env", "SECRET=1\n");
        let wide: Vec<u16> = long.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        let mut buffer = vec![0u16; 1024];
        let length = unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        let short = String::from_utf16_lossy(&buffer[..length]);
        let short_name = Path::new(&short).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        if length == 0 || short_name.eq_ignore_ascii_case(".env") {
            println!("SKIPPED short-name check: 8.3 names are turned off on this volume");
            return;
        }
        assert_eq!(check(&base, &short_name).unwrap(), PathCheck { sensitive: true, matched: "target" }, "short name {short_name}");
    }

    /// Junctions (folder links any user can make) lead into protected folders: judged by the target.
    #[cfg(windows)]
    #[test]
    fn windows_junctions() {
        let project = Project::new("junction");
        let base = project.base();
        std::fs::create_dir_all(base.join(".aws")).unwrap();
        std::fs::write(base.join(".aws/credentials"), "key\n").unwrap();
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(base.join("settings")).arg(base.join(".aws")).output().unwrap();
        assert!(made.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&made.stderr));
        assert_eq!(check(&base, "settings/credentials").unwrap(), PathCheck { sensitive: true, matched: "target" });
    }
}
