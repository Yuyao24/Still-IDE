//! Programs Still starts, together with everything those programs start.
//!
//! Stopping only the program Still started leaves its children running (`go run`, scripts, servers),
//! and they keep its output pipes open, so whoever reads the output waits for them too. A `Tree`
//! stops the whole family, and `supervise` never waits longer than a moment for output after that.
//!
//! macOS and Linux: the program leads its own session. Its process group is killed as one, then
//! whatever else is in the session (`timeout` and shells with job control make their own groups).
//! Windows: it runs in a Job Object. A program that deliberately starts its own session (a daemon)
//! keeps running on macOS and Linux, but nothing waits for it.
use std::{
    io::{self, Read},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{sync_channel, Receiver, RecvTimeoutError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

/// How often a running program is checked on.
const TICK: Duration = Duration::from_millis(20);
/// How long to keep reading output after everything was stopped (what was already printed).
const DRAIN: Duration = Duration::from_millis(500);

/// A started program and what is needed to stop everything it starts. Dropping it without `finish`
/// stops all of it.
pub struct Tree {
    pub child: Child,
    ended: bool,
    /// None if Windows wouldn't create or assign a job; stopping then falls back to taskkill.
    #[cfg(windows)]
    job: Option<crate::git::windows_job::Job>,
}

impl Tree {
    #[cfg(unix)]
    pub fn spawn(command: &mut Command) -> io::Result<Tree> {
        use std::os::unix::process::CommandExt;
        // A new session rather than only a new process group: if Still was opened from a terminal, a
        // program in a background group that asks that terminal for a password would be suspended
        // forever. Without a terminal it gets an error (or uses its graphical prompt) instead.
        // SAFETY: setsid is async-signal-safe and touches no memory, as pre_exec requires.
        unsafe {
            command.pre_exec(|| if libc::setsid() == -1 { Err(io::Error::last_os_error()) } else { Ok(()) });
        }
        Ok(Tree { child: command.spawn()?, ended: false })
    }

    #[cfg(windows)]
    pub fn spawn(command: &mut Command) -> io::Result<Tree> {
        use crate::git::windows_job;
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let Some(job) = windows_job::Job::new() else {
            return Ok(Tree { child: command.spawn()?, ended: false, job: None });
        };
        // Suspended until it is in the job, so nothing it starts can run outside the job.
        command.creation_flags(CREATE_NO_WINDOW | windows_sys::Win32::System::Threading::CREATE_SUSPENDED);
        let child = command.spawn()?;
        let assigned = job.assign(&child);
        let resumed = windows_job::resume(child.id());
        let tree = Tree { child, ended: false, job: assigned.then_some(job) };
        if resumed {
            Ok(tree)
        } else {
            // It can't run; dropping the tree stops it.
            Err(io::Error::other("the program could not be started"))
        }
    }

    /// Whether the program itself has ended (what it started may still run). On macOS and Linux it
    /// isn't reaped yet: that keeps its id, which is also the group's, from being given to another
    /// program before `kill`.
    pub fn exited(&mut self) -> bool {
        #[cfg(unix)]
        {
            // SAFETY: `info` is a valid siginfo_t for the call to fill in, and the id is our own
            // child's, which has not been reaped.
            unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                let result = libc::waitid(libc::P_PID, self.child.id() as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT);
                // Nothing to report yet leaves the signal number 0.
                if result == 0 { info.si_signo != 0 } else { io::Error::last_os_error().kind() != io::ErrorKind::Interrupted }
            }
        }
        #[cfg(windows)]
        {
            !matches!(self.child.try_wait(), Ok(None))
        }
    }

    /// Stops the program and everything it started; waits only a bounded time for it.
    pub fn kill(&mut self) {
        if std::mem::replace(&mut self.ended, true) {
            return;
        }
        #[cfg(unix)]
        if let Ok(group) = libc::pid_t::try_from(self.child.id()) {
            // SAFETY: kill(2) with a negative id signals that process group; no memory is involved.
            unsafe {
                libc::kill(-group, libc::SIGKILL);
            }
            kill_session(group);
        }
        #[cfg(windows)]
        match self.job.take() {
            Some(job) => job.terminate(),
            None => crate::git::taskkill_tree(self.child.id()),
        }
        let _ = self.child.kill();
        crate::git::reap(&mut self.child);
    }

    /// The program ended by itself: what it left running on purpose is left alone.
    pub fn finish(mut self) -> io::Result<ExitStatus> {
        self.ended = true;
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            job.release();
        }
        self.child.wait()
    }
}

/// Kills every process in the session its leader `session` started. The leader must not be reaped
/// yet, so that its id can't mean another session. Looks again after killing, as a process may have
/// started another one in the meantime, but gives up on one that keeps doing so.
#[cfg(unix)]
fn kill_session(session: libc::pid_t) {
    let mut seen = std::collections::HashSet::from([session]);
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        let mut found = false;
        for pid in process_ids() {
            // SAFETY: getsid and kill take plain ids; no memory is involved. Ids up to 1 are skipped,
            // as kill gives them other meanings.
            unsafe {
                if pid > 1 && !seen.contains(&pid) && libc::getsid(pid) == session {
                    libc::kill(pid, libc::SIGKILL);
                    seen.insert(pid);
                    found = true;
                }
            }
        }
        if !found {
            return;
        }
    }
}

/// The ids of all processes on this computer.
#[cfg(all(unix, not(target_os = "macos")))]
fn process_ids() -> Vec<libc::pid_t> {
    let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    entries.filter_map(|entry| entry.file_name().to_str()?.parse().ok()).collect()
}

/// The ids of all processes on this computer.
#[cfg(target_os = "macos")]
fn process_ids() -> Vec<libc::pid_t> {
    // SAFETY: with no buffer it returns how many there are; then `ids` is valid for the size passed.
    unsafe {
        let count = libc::proc_listallpids(std::ptr::null_mut(), 0).max(0) as usize;
        // Room for processes started since.
        let mut ids = vec![0 as libc::pid_t; count + 256];
        let size = (ids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        let count = libc::proc_listallpids(ids.as_mut_ptr().cast(), size).max(0) as usize;
        ids.truncate(count);
        ids
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        self.kill();
    }
}

/// A program's output. Reading ends when the pipe closes, or once `given_up` is set: a program that
/// got away may hold the pipe open for as long as it likes.
pub struct Output {
    chunks: Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    at: usize,
    given_up: Arc<AtomicBool>,
}

impl Output {
    fn new(mut pipe: impl Read + Send + 'static, given_up: Arc<AtomicBool>) -> Output {
        // Bounded, so a program that prints faster than Still shows it waits, as with the bare pipe.
        let (sender, chunks) = sync_channel(4);
        thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Ok(0) | Err(_) => break,
                    Ok(size) => {
                        if sender.send(buffer[..size].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Output { chunks, chunk: Vec::new(), at: 0, given_up }
    }
}

impl Read for Output {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.at == self.chunk.len() {
            if self.given_up.load(Ordering::Relaxed) {
                return Ok(0);
            }
            match self.chunks.recv_timeout(TICK) {
                Ok(chunk) => (self.chunk, self.at) = (chunk, 0),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(0),
            }
        }
        let size = buffer.len().min(self.chunk.len() - self.at);
        buffer[..size].copy_from_slice(&self.chunk[self.at..self.at + size]);
        self.at += size;
        Ok(size)
    }
}

/// How a supervised program ended, with what its output readers returned.
pub struct Ended<A, B> {
    /// None if it was stopped, or ended by a signal.
    pub code: Option<i32>,
    pub stopped: bool,
    pub stdout: A,
    pub stderr: B,
}

/// Sets up the pipes `supervise` reads.
pub fn piped(command: &mut Command) -> &mut Command {
    command.stdout(Stdio::piped()).stderr(Stdio::piped())
}

/// Follows a program started with `piped` until it has ended and its output is complete, which
/// includes what the programs it started still print. When `stop` says so, stops all of them and
/// returns within moments, whatever still holds the output. `exited` runs once the program itself
/// has ended.
pub fn supervise<A: Send + Default, B: Send + Default>(
    mut tree: Tree,
    stop: impl Fn() -> bool,
    exited: impl FnOnce(),
    stdout: impl FnOnce(Output) -> A + Send,
    stderr: impl FnOnce(Output) -> B + Send,
) -> Ended<A, B> {
    let given_up = Arc::new(AtomicBool::new(false));
    let out = tree.child.stdout.take().map(|pipe| Output::new(pipe, given_up.clone()));
    let errors = tree.child.stderr.take().map(|pipe| Output::new(pipe, given_up.clone()));
    thread::scope(|scope| {
        let out = scope.spawn(move || out.map(stdout).unwrap_or_default());
        let errors = scope.spawn(move || errors.map(stderr).unwrap_or_default());
        let read = || out.is_finished() && errors.is_finished();
        let mut exited = Some(exited);
        let stopped = loop {
            if stop() {
                break true;
            }
            if exited.is_none() || tree.exited() {
                if let Some(exited) = exited.take() {
                    exited();
                }
                if read() {
                    break false;
                }
            }
            thread::sleep(TICK);
        };
        let code = if stopped {
            tree.kill();
            if let Some(exited) = exited.take() {
                exited();
            }
            let end = Instant::now() + DRAIN;
            while !read() && Instant::now() < end {
                thread::sleep(Duration::from_millis(5));
            }
            given_up.store(true, Ordering::Relaxed);
            None
        } else {
            tree.finish().ok().and_then(|status| status.code())
        };
        Ended { code, stopped, stdout: out.join().unwrap_or_default(), stderr: errors.join().unwrap_or_default() }
    })
}

#[cfg(test)]
mod tests;
