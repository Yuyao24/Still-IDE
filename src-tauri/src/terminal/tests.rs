use super::*;
use std::{sync::mpsc, time::Instant};

fn channel() -> (Channel<InvokeResponseBody>, mpsc::Receiver<InvokeResponseBody>) {
    let (sender, received) = mpsc::channel();
    let sender = Mutex::new(sender);
    (Channel::new(move |body| { let _ = sender.lock().unwrap().send(body); Ok(()) }), received)
}

#[test]
fn output_waits_for_the_window_and_the_end_comes_last() {
    let (channel, received) = channel();
    let output = Output::new(channel);
    output.send(vec![0; WAITING], true);
    let busy = output.clone();
    let started = Instant::now();
    let sender = thread::spawn(move || { busy.send(vec![1; 3], true); busy.ended(Some(3)); });
    assert!(matches!(received.recv().unwrap(), InvokeResponseBody::Raw(bytes) if bytes.len() == WAITING));
    // Nothing more until the window has drawn something.
    assert!(received.recv_timeout(Duration::from_millis(200)).is_err());
    output.drew(WAITING);
    assert!(matches!(received.recv().unwrap(), InvokeResponseBody::Raw(bytes) if bytes == [1; 3]));
    assert!(matches!(received.recv().unwrap(), InvokeResponseBody::Json(text) if text == r#"{"code":3}"#));
    sender.join().unwrap();
    assert!(started.elapsed() < PATIENCE);
}

#[test]
fn stopping_a_terminal_frees_output_that_waits() {
    let (channel, _received) = channel();
    let state = TerminalState::default();
    let output = Output::new(channel);
    state.outputs.lock().unwrap().insert("a".into(), output.clone());
    output.send(vec![0; WAITING], true);
    let started = Instant::now();
    let sender = thread::spawn(move || output.send(vec![1], true));
    thread::sleep(Duration::from_millis(50));
    state.stop(Some("a")).unwrap();
    sender.join().unwrap();
    assert!(started.elapsed() < PATIENCE);
    assert!(state.output("a").is_none());
}

/// A real shell in a real terminal, the way `start` opens one.
#[test]
fn a_terminal_says_what_runs_in_it() {
    let pty = native_pty_system().openpty(dimensions(80, 24)).unwrap();
    let mut cmd = CommandBuilder::new("/bin/bash");
    cmd.args(["--norc", "--noprofile", "-i"]);
    let mut child = pty.slave.spawn_command(cmd).unwrap();
    drop(pty.slave);
    let mut reader = pty.master.try_clone_reader().unwrap();
    thread::spawn(move || { let mut buffer = [0; 1024]; while reader.read(&mut buffer).is_ok_and(|size| size > 0) {} });
    let mut writer = pty.master.take_writer().unwrap();
    let shell = child.process_id();
    let becomes = |wanted: Running| {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let now = running::running(shell, pty.master.process_group_leader());
            if now == wanted { return; }
            assert!(Instant::now() < end, "{now:?} instead of {wanted:?}");
            thread::sleep(Duration::from_millis(20));
        }
    };
    becomes(Running::Idle);
    writer.write_all(b"sleep 300\n").unwrap();
    becomes(Running::Program { name: "sleep 300".into() });
    writer.write_all(b"\x03").unwrap();
    becomes(Running::Idle);
    child.kill().unwrap();
    child.wait().unwrap();
}
