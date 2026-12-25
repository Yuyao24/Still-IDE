//! In-app uninstall. The platform scripts in `uninstall/` are the single
//! source of truth: Still runs them in dry-run mode to show the plan, and for
//! real once the app has quit.

use crate::workspace::{err, Result};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
};
use tauri::{AppHandle, Manager};

const SCRIPT_UNIX: &str = include_str!("../../uninstall/uninstall.sh");
const SCRIPT_WINDOWS: &str = include_str!("../../uninstall/uninstall.ps1");

/// A new folder for one run's script and log, for this user only and under a name nobody can guess: the
/// temporary folder is shared on Linux, where another user could otherwise put a file or link there first.
fn work_dir() -> Result<PathBuf> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 12];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| "No random name could be made.".to_string())?;
    let name: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("still-uninstall-{name}"));
    #[allow(unused_mut)]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    // Fails when anything has that name already.
    builder.create(&dir).map_err(err)?;
    Ok(dir)
}

fn write_script(dir: &Path) -> Result<PathBuf> {
    let (name, body) = if cfg!(windows) { ("uninstall.ps1", SCRIPT_WINDOWS) } else { ("uninstall.sh", SCRIPT_UNIX) };
    let path = dir.join(name);
    // PowerShell 5 reads BOM-less scripts as ANSI; the script is ASCII-only.
    fs::write(&path, body).map_err(err)?;
    Ok(path)
}

/// The script, told where Still is. Saved passwords and keys are left to Still itself (`saved_secrets`).
fn script_command(script: &Path, dry_run: bool) -> Command {
    let exe = std::env::current_exe().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
    let mut cmd;
    if cfg!(windows) {
        cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"]).arg(script);
        cmd.args(["-AppPath", &exe, "-SecretsHandled"]);
        if dry_run {
            cmd.arg("-DryRun");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000 | 0x00000200); // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
        }
    } else {
        cmd = Command::new("/bin/sh");
        cmd.arg(script).args(["--app-path", &exe, "--secrets-handled"]);
        let program = std::env::current_exe().unwrap_or_default();
        if let Some(appimage) = crate::backup::appimage(&program, std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR")) {
            cmd.arg("--appimage").arg(appimage);
        }
        if dry_run {
            cmd.arg("--dry-run");
        }
    }
    cmd.stdin(Stdio::null());
    cmd
}

#[derive(Serialize)]
pub struct PlanItem {
    action: String,
    detail: String,
}

#[tauri::command]
pub async fn uninstall_plan() -> Result<Vec<PlanItem>> {
    tauri::async_runtime::spawn_blocking(|| {
        let dir = work_dir()?;
        let output = write_script(&dir).and_then(|script| script_command(&script, true).stdout(Stdio::piped()).stderr(Stdio::piped()).output().map_err(err));
        let _ = fs::remove_dir_all(&dir);
        let output = output?;
        let text = String::from_utf8_lossy(&output.stdout);
        let mut items: Vec<PlanItem> = text
            .lines()
            .filter_map(|line| {
                let (action, detail) = line.split_once(' ')?;
                ["REMOVE", "KEEP", "PACKAGE", "RESCUE", "NOTHING", "SKIP"]
                    .contains(&action)
                    .then(|| PlanItem { action: action.to_lowercase(), detail: detail.trim().to_owned() })
            })
            .collect();
        if items.is_empty() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()).map_err(|message| {
                if message.is_empty() { "The uninstaller could not inspect this computer.".to_string() } else { message }
            });
        }
        let mut say = |action: &str, detail: String| items.push(PlanItem { action: action.into(), detail });
        match crate::saved_secrets::describe() {
            Ok(Some(detail)) => say("remove", detail),
            Ok(None) => {}
            Err(error) => say("remove", format!("Saved API keys, database passwords and run variables, if there are any. {error}")),
        }
        let (undone, sign_in_stays) = crate::git_account::describe_uninstall();
        for detail in undone { say("remove", detail); }
        if sign_in_stays { say("keep", "Your GitHub sign-in, which Git keeps".into()); }
        Ok(items)
    })
    .await
    .map_err(err)?
}

/// What only Still can do, before its files go: put Git's settings back, and remove the saved passwords and
/// keys. One failing doesn't keep the other from being done.
fn take_back() -> Result<()> {
    let git = crate::git_account::before_uninstall().map_err(|error| format!("Git’s settings or the GitHub sign-in couldn’t be put back: {error}"));
    let secrets = crate::saved_secrets::remove().map_err(|error| format!("The saved passwords and API keys couldn’t all be removed: {error}"));
    match (git, secrets) {
        (Err(git), Err(secrets)) => Err(format!("{git} {secrets}")),
        (git, secrets) => git.and(secrets),
    }
}

/// Whether that failed before: asked again, Still goes on without it.
static TAKING_BACK_FAILED: AtomicBool = AtomicBool::new(false);

#[tauri::command]
pub async fn uninstall_start(app: AppHandle, confirm: String) -> Result<()> {
    if confirm.trim().to_lowercase() != "uninstall" {
        return Err("Type uninstall to confirm.".into());
    }
    // While Still is here to say so if it doesn't work. On its own thread: a keyring may ask to be unlocked.
    if !TAKING_BACK_FAILED.load(Ordering::Relaxed) {
        if let Err(error) = tauri::async_runtime::spawn_blocking(take_back).await.map_err(err)? {
            TAKING_BACK_FAILED.store(true, Ordering::Relaxed);
            return Err(format!("Still wasn’t uninstalled. {error} Choose Quit and uninstall again to go on without that."));
        }
    }
    let dir = work_dir()?;
    let script = write_script(&dir)?;
    let log = fs::File::create(dir.join("uninstall.log")).map_err(err)?;
    let mut cmd = script_command(&script, false);
    let pid = std::process::id().to_string();
    if cfg!(windows) {
        cmd.args(["-Yes", "-Gui", "-WaitPid", &pid]).arg("-WorkDir").arg(&dir);
    } else {
        cmd.args(["--yes", "--notify", "--wait-pid", &pid]).arg("--work-dir").arg(&dir);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
    }
    cmd.stdout(log.try_clone().map_err(err)?).stderr(log);
    cmd.spawn().map_err(err)?;
    let _ = app.state::<crate::terminal::TerminalState>().stop(None);
    let _ = app.state::<crate::process::Jobs>().stop(None);
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        handle.exit(0);
    });
    Ok(())
}

/// `still-ide --before-uninstall [--saved-secrets]`: Windows' own uninstaller (windows/hooks.nsh) runs this
/// before it deletes Still, to take away what it doesn't know about. Not run for an update.
/// With `--saved-secrets`, the person also asked for Still's data to be deleted.
pub fn before_uninstall_mode() -> bool {
    let mut arguments = std::env::args_os().skip(1);
    if !arguments.next().is_some_and(|first| first == "--before-uninstall") {
        return false;
    }
    #[cfg(windows)]
    crate::backup::remove_shell_integration();
    if arguments.any(|argument| argument == "--saved-secrets") {
        // The same folder the app itself uses there (see `config::Store::load`).
        #[cfg(windows)]
        if let Some(folder) = std::env::var_os("APPDATA") {
            crate::git_account::start(&PathBuf::from(folder).join("dev.still.editor").join("config.json"));
        }
        if take_back().is_err() {
            std::process::exit(1);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_run_has_a_folder_of_its_own_that_only_this_user_can_open() {
        let (one, two) = (work_dir().unwrap(), work_dir().unwrap());
        assert_ne!(one, two);
        assert!(write_script(&one).unwrap().starts_with(&one));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&one).unwrap().permissions().mode() & 0o777, 0o700);
        }
        for dir in [one, two] { fs::remove_dir_all(dir).unwrap(); }
    }

    /// The real script, in a made-up home folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_script_removes_stills_command_and_its_own_files_and_nothing_else() {
        let base = work_dir().unwrap();
        let (home, temp) = (base.join("home"), base.join("temp"));
        let bin = home.join(".local/bin");
        for dir in [&bin, &temp, &home.join(".config/dev.still.editor"), &home.join("Projects/still-notes")] { fs::create_dir_all(dir).unwrap(); }
        fs::write(home.join(".config/dev.still.editor/config.json"), "{}").unwrap();
        fs::write(home.join("Projects/still-notes/a.py"), "a = 1").unwrap();
        fs::write(temp.join("still-uninstall.log"), "").unwrap(); // from an older version
        let work = temp.join("still-uninstall-0011");
        let run = |command: &str| {
            fs::write(bin.join("still"), command).unwrap();
            fs::create_dir_all(&work).unwrap();
            let script = write_script(&work).unwrap();
            let log = fs::File::create(work.join("uninstall.log")).unwrap();
            let status = Command::new("sh").arg(&script).args(["--yes", "--secrets-handled", "--work-dir"]).arg(&work)
                .env_clear().env("PATH", std::env::var_os("PATH").unwrap()).env("HOME", &home).env("TMPDIR", &temp).stdout(log).status().unwrap();
            assert!(status.success());
        };
        run("#!/bin/sh\n# Opens Still with the given folder or file (still . opens this folder).\n/gone \"$@\" &\n");
        assert!(!bin.join("still").exists() && !home.join(".config/dev.still.editor").exists());
        assert_eq!(fs::read_dir(&temp).unwrap().count(), 0, "something is left in the temporary folder");
        assert!(home.join("Projects/still-notes/a.py").exists());
        // Somebody else's `still` command stays.
        run("#!/bin/sh\necho my own\n");
        assert!(bin.join("still").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    /// The real script on Windows, started as Still starts it. It uninstalls Still, so it runs only where
    /// scripts/check-uninstall.ps1 has just installed a copy to remove (GitHub's machines).
    #[cfg(windows)]
    #[test]
    fn the_real_script_leaves_nothing_behind_on_windows() {
        if std::env::var_os("STILL_TEST_REAL_UNINSTALL").is_none() || std::env::var_os("GITHUB_ACTIONS").is_none() {
            println!("SKIPPED the_real_script: only on GitHub's machines");
            return;
        }
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let (program, still) = (local.join("Still").join("still-ide.exe"), local.join("Microsoft").join("WindowsApps").join("still.cmd"));
        assert!(program.exists() && still.exists() && crate::saved_secrets::describe().unwrap().is_some(), "check-uninstall.ps1 runs first");
        let dir = work_dir().unwrap();
        let script = write_script(&dir).unwrap();
        let log = fs::File::create(dir.join("uninstall.log")).unwrap();
        // Without -SecretsHandled, as from a terminal, so the script removes them.
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).args(["-AppPath"]).arg(&program).args(["-Yes", "-WorkDir"]).arg(&dir);
        cmd.stdin(Stdio::null()).stdout(log.try_clone().unwrap()).stderr(log);
        let mut child = cmd.spawn().unwrap();
        drop(cmd); // Still has quit by now, and its hold on the log with it.
        assert!(child.wait().unwrap().success());
        if dir.exists() { panic!("left in the temporary folder: {:?}\n{}", fs::read_dir(&dir).unwrap().flatten().map(|item| item.file_name()).collect::<Vec<_>>(), fs::read_to_string(dir.join("uninstall.log")).unwrap_or_default()) }
        assert!(!program.exists() && !still.exists());
        assert_eq!(crate::saved_secrets::describe(), Ok(None));
    }
}
