use super::*;
use std::{
    path::PathBuf,
    sync::mpsc::{channel, Receiver},
    time::Instant,
};

/// A folder of this test's own, removed afterwards.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("still-lsp-{name}-{}", std::process::id()));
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

/// Starts `script` as a server; what it sent and how it ended come out of the channels.
fn serve(servers: &Servers, folder: &Folder, script: &str) -> (Receiver<String>, Receiver<String>) {
    #[cfg(unix)]
    let (program, args) = ("sh", ["-c", script]);
    #[cfg(windows)]
    let (program, args) = ("powershell", ["-NoProfile", "-Command", script]);
    let mut cmd = command(program, &folder.0);
    cmd.args(args);
    let ((message, messages), (end, ended)) = (channel(), channel());
    launch(servers, "test", "Test", cmd, move |text| { let _ = message.send(text); }, move |log| { let _ = end.send(log); }).unwrap();
    (messages, ended)
}

const LONG: Duration = Duration::from_secs(20);

fn wait_for(path: &Path) {
    let end = Instant::now() + LONG;
    while !std::fs::metadata(path).is_ok_and(|data| data.len() > 0) {
        assert!(Instant::now() < end, "{} never appeared", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether the file stops growing: the server's program adds to it as long as it lives.
fn quiet(beats: &Path) -> bool {
    let size = || std::fs::metadata(beats).map(|data| data.len()).unwrap_or(0);
    std::thread::sleep(Duration::from_millis(300));
    let before = size();
    std::thread::sleep(Duration::from_millis(1500));
    size() == before
}

/// A program that writes a beat every 0.1 s for up to 30 s. `apart`: it doesn't hold the server's output.
#[cfg(unix)]
fn child(apart: bool) -> String {
    let beat = "i=0; while [ $i -lt 300 ]; do echo . >> beats; sleep 0.1; i=$((i+1)); done";
    format!("sh -c '{beat}' {} &", if apart { "</dev/null >/dev/null 2>&1" } else { "" })
}

#[cfg(windows)]
fn child(apart: bool) -> String {
    let beat = "foreach ($i in 1..300) { [IO.File]::AppendAllText((Join-Path (Get-Location) ''beats''), ''.''); Start-Sleep -Milliseconds 100 }";
    let start = "$start = New-Object Diagnostics.ProcessStartInfo 'powershell'; $start.WorkingDirectory = (Get-Location).Path; $start.UseShellExecute = $false;";
    let own = if apart { "$start.RedirectStandardOutput = $true; $start.RedirectStandardError = $true; $start.RedirectStandardInput = $true;" } else { "" };
    format!("{start} {own} $start.Arguments = '-NoProfile -Command \"{beat}\"'; $null = [Diagnostics.Process]::Start($start);")
}

/// Runs until the program it started has shown a beat, then crashes.
fn crash(child: &str) -> String {
    #[cfg(unix)]
    return format!("{child} echo trouble >&2; while [ ! -s beats ]; do sleep 0.05; done; exit 3");
    #[cfg(windows)]
    return format!("{child} [Console]::Error.WriteLine('trouble'); while (-not (Test-Path beats)) {{ Start-Sleep -Milliseconds 50 }}; exit 3");
}

#[test]
fn a_crash_ends_what_the_server_started() {
    // Whether or not that program holds the server's output open.
    for apart in [true, false] {
        let folder = Folder::new(if apart { "apart" } else { "shared" });
        let beats = folder.0.join("beats");
        let servers = Servers::default();
        let (_messages, ended) = serve(&servers, &folder, &crash(&child(apart)));
        wait_for(&beats);
        assert_eq!(ended.recv_timeout(LONG).expect("the end was never told").trim(), "trouble");
        assert!(servers.0.lock().unwrap().is_empty(), "it stayed on the list");
        assert!(quiet(&beats), "its program kept running (apart: {apart})");
    }
}

#[test]
fn a_running_server_and_its_programs_are_left_alone() {
    let folder = Folder::new("running");
    let beats = folder.0.join("beats");
    let servers = Servers::default();
    #[cfg(unix)]
    let hello = "printf 'Content-Length: 2\\r\\n\\r\\nhi'; sleep 30";
    #[cfg(windows)]
    let hello = "[Console]::Out.Write(\"Content-Length: 2`r`n`r`nhi\"); Start-Sleep 30";
    let (messages, ended) = serve(&servers, &folder, &format!("{} {hello}", child(true)));
    assert_eq!(messages.recv_timeout(LONG).unwrap(), "hi");
    wait_for(&beats);
    // Several checks later.
    std::thread::sleep(CHECK * 3);
    assert!(ended.try_recv().is_err());
    assert!(!quiet(&beats));
    servers.stop_all();
    ended.recv_timeout(LONG).expect("the end was never told");
    assert!(quiet(&beats));
}

#[test]
fn the_end_of_an_earlier_start_leaves_the_new_one_alone() {
    let folder = Folder::new("again");
    let servers = Servers::default();
    #[cfg(unix)]
    let wait = "sleep 30";
    #[cfg(windows)]
    let wait = "Start-Sleep 30";
    let (_first, first_ended) = serve(&servers, &folder, wait);
    let (_second, second_ended) = serve(&servers, &folder, wait);
    first_ended.recv_timeout(LONG).expect("the replaced one was never stopped");
    std::thread::sleep(CHECK * 2);
    assert_eq!(servers.0.lock().unwrap().len(), 1);
    assert!(second_ended.try_recv().is_err());
    servers.stop_all();
}
