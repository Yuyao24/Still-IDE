//! What is running in a terminal: nothing but its shell, or a program the person started from it.

use serde::Serialize;

#[derive(Clone, Serialize, PartialEq, Debug)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Running {
    /// Only the shell, waiting for a command.
    Idle,
    /// A program, by the name it is best known by ("npm run dev").
    Program { name: String },
    /// Runs on a server or in a container, where Still can't look.
    Unknown,
}

/// Shells, and the consoles Windows starts beside them.
const SHELLS: [&str; 17] = ["bash", "sh", "dash", "zsh", "fish", "ksh", "tcsh", "csh", "nu", "cmd", "powershell", "pwsh", "conhost", "openconsole", "wsl", "wslhost", "login"];

/// A program's own name: no folder, no `.exe`, no dash in front (a login shell's `-zsh`).
fn plain(program: &str) -> String {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program).trim_start_matches('-');
    let end = name.len().saturating_sub(4);
    if name.is_char_boundary(end) && name[end..].eq_ignore_ascii_case(".exe") { name[..end].to_owned() } else { name.to_owned() }
}

fn is_shell(name: &str) -> bool {
    SHELLS.contains(&name.to_ascii_lowercase().as_str())
}

/// Runs other programs, so the script it was given says more than its own name.
fn is_interpreter(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["python", "node", "ruby", "perl", "php", "deno", "bun"].iter().any(|known| name.strip_prefix(known).is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit() || c == '.')))
}

/// A short name for a command line, or None for a shell that was given nothing to run.
#[cfg_attr(windows, allow(dead_code))]
pub fn title(args: &[String]) -> Option<String> {
    let mut args = args.iter().map(|arg| arg.trim()).filter(|arg| !arg.is_empty());
    // A program may give its whole line as one name ("npm run dev"), but a path may have spaces in it too.
    let first = args.next()?;
    let mut words = vec![if first.starts_with('/') { plain(first) } else { first.split_once(' ').map_or_else(|| plain(first), |(name, rest)| plain(name) + " " + rest) }];
    words.extend(args.map(str::to_owned));
    let shell = is_shell(&words[0]);
    if shell && words[1..].iter().all(|word| word.starts_with('-') && word != "-c") {
        return None;
    }
    if (shell || is_interpreter(&words[0])) && words.get(1).is_some_and(|word| word.starts_with('/')) {
        words.remove(0);
        words[0] = plain(&words[0]);
    }
    let line = words.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = line.chars().take(48).collect();
    Some(if short.len() < line.len() { short.trim_end().to_owned() + "…" } else { short })
}

/// What has the terminal's attention, other than its shell.
#[cfg(unix)]
pub fn running(shell: Option<u32>, foreground: Option<libc::pid_t>) -> Running {
    let Some(leader) = foreground.filter(|leader| *leader > 0 && Some(*leader as u32) != shell) else { return Running::Idle };
    match command_line(leader) {
        Some(args) => title(&args).map_or(Running::Idle, |name| Running::Program { name }),
        // The first program of a pipe can be gone while the rest still runs.
        None => Running::Program { name: "A program".into() },
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn command_line(id: libc::pid_t) -> Option<Vec<String>> {
    let bytes = std::fs::read(format!("/proc/{id}/cmdline")).ok().filter(|bytes| !bytes.is_empty())?;
    Some(bytes.split(|byte| *byte == 0).map(|arg| String::from_utf8_lossy(arg).into_owned()).collect())
}

#[cfg(target_os = "macos")]
fn command_line(id: libc::pid_t) -> Option<Vec<String>> {
    let output = std::process::Command::new("/bin/ps").args(["-ww", "-o", "args=", "-p", &id.to_string()]).output().ok()?;
    let line = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!line.is_empty()).then(|| line.split(' ').map(str::to_owned).collect())
}

/// Windows has no foreground program, so this looks at what the shell has started.
#[cfg(windows)]
pub fn running(shell: Option<u32>) -> Running {
    match shell.and_then(|shell| started_by(shell, &processes())) {
        Some(name) => Running::Program { name },
        None => Running::Idle,
    }
}

/// The first program under `shell` that isn't a shell itself. `all`: id, parent and file name of each process.
#[cfg_attr(not(windows), allow(dead_code))]
fn started_by(shell: u32, all: &[(u32, u32, String)]) -> Option<String> {
    let mut seen = vec![shell];
    let mut at = 0;
    while at < seen.len() {
        let parent = seen[at];
        at += 1;
        for (id, _, file) in all.iter().filter(|(id, from, _)| *from == parent && *id != 0) {
            let name = plain(file);
            if !is_shell(&name) {
                return Some(name);
            }
            // (Ids are used again, so a parent can seem to be under its own child.)
            if !seen.contains(id) { seen.push(*id); }
        }
    }
    None
}

#[cfg(windows)]
fn processes() -> Vec<(u32, u32, String)> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
    };
    let mut found = Vec::new();
    // SAFETY: the snapshot is closed once, and the entry carries its own size, as these calls need.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE { return found; }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let end = entry.szExeFile.iter().position(|unit| *unit == 0).unwrap_or(entry.szExeFile.len());
            found.push((entry.th32ProcessID, entry.th32ParentProcessID, String::from_utf16_lossy(&entry.szExeFile[..end])));
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(line: &[&str]) -> Option<String> {
        title(&line.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_program_is_named_as_it_was_typed() {
        assert_eq!(named(&["npm run dev", "", ""]).as_deref(), Some("npm run dev"));
        assert_eq!(named(&["node", "/usr/bin/vite", "--host"]).as_deref(), Some("vite --host"));
        assert_eq!(named(&["/usr/bin/python3.13", "-m", "pytest", "-q"]).as_deref(), Some("python3.13 -m pytest -q"));
        assert_eq!(named(&["/bin/sh", "/opt/run it.sh"]).as_deref(), Some("run it.sh"));
        assert_eq!(named(&["/opt/my tools/serve"]).as_deref(), Some("serve"));
        assert_eq!(named(&["sleep", "100"]).as_deref(), Some("sleep 100"));
        assert_eq!(named(&["echo", &"é".repeat(80)]).unwrap().chars().count(), 49);
    }

    #[test]
    fn a_shell_waiting_for_a_command_is_not_a_program() {
        for idle in [&["-zsh"][..], &["bash"], &["/bin/bash", "-l"], &["fish", "--login"]] {
            assert_eq!(named(idle), None, "{idle:?}");
        }
        assert_eq!(named(&["bash", "-c", "sleep 5"]).as_deref(), Some("bash -c sleep 5"));
        assert_eq!(named(&["bash", "build.sh"]).as_deref(), Some("bash build.sh"));
        assert_eq!(named(&[]), None);
    }

    #[test]
    fn what_a_windows_shell_started_is_found_through_other_shells() {
        let all = |list: &[(u32, u32, &str)]| list.iter().map(|(id, parent, file)| (*id, *parent, file.to_string())).collect::<Vec<_>>();
        assert_eq!(started_by(10, &all(&[(10, 1, "bash.exe"), (11, 10, "bash.exe"), (12, 10, "conhost.exe"), (13, 9, "node.exe")])), None);
        assert_eq!(started_by(10, &all(&[(10, 1, "pwsh.exe"), (11, 10, "cmd.exe"), (12, 11, "node.exe")])).as_deref(), Some("node"));
        // Ids used again: a loop ends.
        assert_eq!(started_by(10, &all(&[(10, 11, "cmd.exe"), (11, 10, "CMD.EXE")])), None);
    }
}
