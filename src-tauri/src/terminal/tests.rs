use super::*;
use std::{sync::mpsc, time::Instant};

fn channel() -> (Channel<InvokeResponseBody>, mpsc::Receiver<InvokeResponseBody>) {
    let (sender, received) = mpsc::channel();
    let sender = Mutex::new(sender);
    (Channel::new(move |body| { let _ = sender.lock().unwrap().send(body); Ok(()) }), received)
}

fn raw(body: InvokeResponseBody) -> Vec<u8> {
    match body { InvokeResponseBody::Raw(bytes) => bytes, InvokeResponseBody::Json(text) => panic!("{text}") }
}

/// Sends output until the window has all it may have at once. Returns how much that is.
fn fill(output: &Output, received: &mpsc::Receiver<InvokeResponseBody>) -> usize {
    let mut size = 0;
    while size < WAITING {
        output.send(&[0; PIECE], true);
        size += raw(received.recv().unwrap()).len();
    }
    size
}

#[test]
fn output_waits_for_the_window_and_the_end_comes_last() {
    let (channel, received) = channel();
    let output = Output::new(channel);
    let size = fill(&output, &received);
    let started = Instant::now();
    output.send(&[1; 3], true);
    output.ended(Some(3));
    // Nothing more until the window has drawn something.
    assert!(received.recv_timeout(Duration::from_millis(200)).is_err());
    output.drew(size);
    assert_eq!(raw(received.recv().unwrap()), [1; 3]);
    assert!(matches!(received.recv().unwrap(), InvokeResponseBody::Json(text) if text == r#"{"code":3}"#));
    assert!(started.elapsed() < PATIENCE);
}

#[test]
fn small_pieces_go_together_while_the_window_is_busy() {
    let (channel, received) = channel();
    let output = Output::new(channel);
    let size = fill(&output, &received);
    // Forty reads of 4 KB, as Windows gives them, each with its own number.
    let printer = output.clone();
    let sender = thread::spawn(move || { for number in 0..40 { printer.send(&[number; 4096], true); } printer.ended(None); });
    thread::sleep(Duration::from_millis(100));
    output.drew(size);
    let (mut all, mut messages) = (Vec::new(), 0);
    while let InvokeResponseBody::Raw(bytes) = received.recv().unwrap() { all.extend(bytes); messages += 1; }
    sender.join().unwrap();
    assert!(all == (0..40).flat_map(|number| [number; 4096]).collect::<Vec<u8>>());
    assert!(messages <= 3, "{messages} messages");
}

#[test]
fn stopping_a_terminal_frees_output_that_waits() {
    let (channel, received) = channel();
    let state = TerminalState::default();
    let output = Output::new(channel);
    state.outputs.lock().unwrap().insert("a".into(), output.clone());
    fill(&output, &received);
    output.send(&[0; PIECE], true);
    let started = Instant::now();
    let sender = thread::spawn(move || output.send(&[1], true));
    thread::sleep(Duration::from_millis(50));
    assert!(!sender.is_finished());
    state.stop(Some("a")).unwrap();
    sender.join().unwrap();
    assert!(started.elapsed() < PATIENCE);
    assert!(state.output("a").is_none());
    // The thread that sends has ended too, without another message.
    assert!(matches!(received.recv_timeout(Duration::from_secs(5)), Err(mpsc::RecvTimeoutError::Disconnected)));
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
