//! Tests for ai_http: real requests to local recording servers (plain HTTP on 127.0.0.1, allowed
//! only through the test-only `test_hosts` policy), and the production rules checked directly.
//! The servers record every connection, header and body, so a refused destination can be shown to
//! have received nothing at all. Marker values are random and never printed.

use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicUsize;
use std::thread;

fn marker(prefix: &str) -> String {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 8];
    ring::rand::SystemRandom::new().fill(&mut bytes).unwrap();
    format!("{prefix}-{}", bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>())
}

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<String> {
        self.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone())
    }
    fn contains(&self, needle: &str) -> bool {
        self.headers.iter().any(|(_, value)| value.contains(needle)) || String::from_utf8_lossy(&self.body).contains(needle) || self.path.contains(needle)
    }
}

enum Reply {
    Ok { status: u16, headers: Vec<(&'static str, String)>, body: Vec<u8> },
    Redirect { status: u16, location: String },
    /// Reads the request and never answers (until the client goes away).
    Stall,
    /// Answers 200 with one chunk of a chunked body, then stalls.
    HeadThenStall { first: Vec<u8> },
    /// A chunked body, each chunk after its delay.
    Chunks(Vec<(Duration, Vec<u8>)>),
    DelayThen(Duration, Box<Reply>),
}

fn ok(body: &str) -> Reply {
    Reply::Ok { status: 200, headers: vec![("content-type", "application/json".into())], body: body.as_bytes().to_vec() }
}

struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    connections: Arc<AtomicUsize>,
    closed: Arc<AtomicUsize>,
}

impl Server {
    fn start(reply: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        let reply = Arc::new(reply);
        let (log, count, gone) = (seen.clone(), connections.clone(), closed.clone());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                count.fetch_add(1, Ordering::SeqCst);
                let (reply, log, gone) = (reply.clone(), log.clone(), gone.clone());
                thread::spawn(move || handle(stream, &*reply, &log, &gone));
            }
        });
        Server { port, seen, connections, closed }
    }
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{}", self.port, path)
    }
    fn host(&self) -> (String, u16) {
        ("127.0.0.1".into(), self.port)
    }
    fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
    fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
    fn wait_closed(&self, count: usize) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if self.closed.load(Ordering::SeqCst) >= count {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

fn wait_for_close(stream: &mut TcpStream, closed: &AtomicUsize) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
    let end = Instant::now() + Duration::from_secs(30);
    let mut buffer = [0u8; 256];
    while Instant::now() < end {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(_) => continue,
            Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(_) => break,
        }
    }
    closed.fetch_add(1, Ordering::SeqCst);
}

fn handle(mut stream: TcpStream, reply: &(dyn Fn(&Seen) -> Reply + Send + Sync), log: &Mutex<Vec<Seen>>, closed: &AtomicUsize) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        closed.fetch_add(1, Ordering::SeqCst);
        return;
    }
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or("").to_owned(), parts.next().unwrap_or("").to_owned());
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
            break;
        }
        if let Some((name, value)) = header.trim_end().split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    let length = headers.iter().find(|(name, _)| name == "content-length").and_then(|(_, value)| value.parse::<usize>().ok()).unwrap_or(0);
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body);
    let seen = Seen { method, path, headers, body };
    log.lock().unwrap().push(seen.clone());
    let mut answer = reply(&seen);
    loop {
        match answer {
            Reply::DelayThen(delay, next) => {
                thread::sleep(delay);
                answer = *next;
            }
            Reply::Ok { status, headers, body } => {
                let mut text = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n", body.len());
                for (name, value) in headers {
                    text.push_str(&format!("{name}: {value}\r\n"));
                }
                text.push_str("\r\n");
                let _ = stream.write_all(text.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
                wait_for_close(&mut stream, closed);
                return;
            }
            Reply::Redirect { status, location } => {
                let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").as_bytes());
                let _ = stream.flush();
                wait_for_close(&mut stream, closed);
                return;
            }
            Reply::Stall => {
                wait_for_close(&mut stream, closed);
                return;
            }
            Reply::HeadThenStall { first } => {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n");
                let _ = stream.write_all(format!("{:x}\r\n", first.len()).as_bytes());
                let _ = stream.write_all(&first);
                let _ = stream.write_all(b"\r\n");
                let _ = stream.flush();
                wait_for_close(&mut stream, closed);
                return;
            }
            Reply::Chunks(chunks) => {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n");
                for (delay, chunk) in chunks {
                    thread::sleep(delay);
                    let _ = stream.write_all(format!("{:x}\r\n", chunk.len()).as_bytes());
                    let _ = stream.write_all(&chunk);
                    let _ = stream.write_all(b"\r\n");
                    let _ = stream.flush();
                }
                let _ = stream.write_all(b"0\r\n\r\n");
                let _ = stream.flush();
                wait_for_close(&mut stream, closed);
                return;
            }
        }
    }
}

/// Lets the runtime run for a moment, so the HTTP client can close sockets it no longer needs (a
/// single-threaded test runtime only does work inside `block_on`).
fn settle(rt: &tokio::runtime::Runtime) {
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(300)).await });
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

fn test_client(connect: Duration) -> reqwest::Client {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).referer(false).connect_timeout(connect).build().unwrap()
}

/// The named provider's real rules, but with these servers as its only (plain-HTTP) hosts.
fn policy(provider: &str, servers: &[&Server]) -> Policy {
    let mut policy = Policy::for_provider(provider).unwrap();
    policy.test_hosts = Some(servers.iter().map(|server| server.host()).collect());
    policy
}

const FAST: Timeouts = Timeouts { connect: Duration::from_secs(5), first_response: Duration::from_secs(10), idle: Duration::from_secs(10) };

fn post(url: String, body: &str) -> Outgoing {
    Outgoing { method: "POST".into(), url, headers: vec![("content-type".into(), "application/json".into())], body: Some(body.into()) }
}

// ---- The policy file and the production rules -------------------------------------------------

#[test]
fn the_policy_lists_exactly_the_seven_providers_and_no_credential_headers() {
    let mut names: Vec<&String> = specs().keys().collect();
    names.sort();
    assert_eq!(names, ["anthropic", "deepseek", "gemini", "github-api", "github-models", "kimi", "openai"]);
    for (name, spec) in specs() {
        for header in &spec.headers {
            assert!(!matches!(header.as_str(), "authorization" | "x-api-key" | "cookie" | "proxy-authorization" | "host"), "{name} must not let the page set {header}");
            assert!(!header.contains('*'), "{name}: no wildcard headers");
        }
        assert_eq!(spec.operations.is_some(), name == "github-api", "only github-api is limited to operations");
    }
    assert!(Policy::for_provider("ollama").is_err(), "Ollama never goes through here");
    assert!(Policy::for_provider("evil").is_err());
    assert_eq!(Policy::for_provider("github-models").unwrap().key_entry(), Policy::for_provider("github-api").unwrap().key_entry(), "both GitHub ids read the same saved token, as today");
}

#[test]
fn production_addresses_are_checked_strictly() {
    let anthropic = Policy::for_provider("anthropic").unwrap();
    let check = |method: Method, url: &str| anthropic.check_url(&method, &Url::parse(url).unwrap());
    assert!(check(Method::POST, "https://api.anthropic.com/v1/messages").is_ok());
    assert!(check(Method::POST, "https://API.Anthropic.COM./v1/messages").is_ok(), "case and a trailing dot don't matter");
    for (url, why) in [
        ("http://api.anthropic.com/v1/messages", "plain HTTP (a downgrade)"),
        ("https://api.anthropic.com:8443/v1/messages", "another port"),
        ("https://user:pass@api.anthropic.com/v1/messages", "a user name"),
        ("https://api.anthropic.com@evil.example/v1/messages", "a user name hiding another host"),
        ("https://evil.example/v1/messages", "another host"),
        ("https://api.anthropic.com.evil.example/v1/messages", "a look-alike host"),
        ("https://api.openai.com/v1/chat/completions", "another provider's host"),
        ("https://127.0.0.1/v1/messages", "an IPv4 address"),
        ("https://[::1]/v1/messages", "an IPv6 address"),
        ("https://localhost/v1/messages", "localhost"),
        ("https://api.localhost/v1/messages", "a .localhost name"),
    ] {
        assert!(check(Method::POST, url).is_err(), "{why} must be refused");
    }
    for method in [Method::PUT, Method::DELETE, Method::PATCH, Method::HEAD, Method::OPTIONS] {
        assert!(check(method.clone(), "https://api.anthropic.com/v1/messages").is_err(), "{method} must be refused");
    }
}

#[test]
fn github_api_is_limited_to_the_operations_still_uses() {
    let github = Policy::for_provider("github-api").unwrap();
    let check = |method: Method, url: &str| github.check_url(&method, &Url::parse(url).unwrap()).is_ok();
    for (method, url) in [
        (Method::GET, "https://api.github.com/repos/octo-org/hello.world/pulls?state=open&per_page=50"),
        (Method::GET, "https://api.github.com/repos/o/r/pulls/12/files?per_page=100"),
        (Method::GET, "https://api.github.com/repos/o/r/issues/12/comments?per_page=100"),
        (Method::POST, "https://api.github.com/repos/o/r/issues/12/comments"),
        (Method::GET, "https://api.github.com/repositories/123/pulls?state=open&per_page=50"),
    ] {
        assert!(check(method.clone(), url), "{method} {url} should be allowed");
    }
    for (method, url) in [
        (Method::GET, "https://api.github.com/user"),
        (Method::GET, "https://api.github.com/user/keys"),
        (Method::GET, "https://api.github.com/repos/o/r/contents/README.md"),
        (Method::POST, "https://api.github.com/repos/o/r/pulls"),
        (Method::POST, "https://api.github.com/user/ssh_signing_keys"),
        (Method::DELETE, "https://api.github.com/repos/o/r/issues/12/comments"),
        (Method::GET, "https://api.github.com/repos/o/r/pulls?state=closed"),
        (Method::GET, "https://api.github.com/repos/o/r/pulls?per_page=500"),
        (Method::GET, "https://api.github.com/repos/o/r/pulls?per_page=10&per_page=20"),
        (Method::GET, "https://api.github.com/repos/o/r/pulls?per_page=10&extra=1"),
        (Method::GET, "https://api.github.com/repos/o/r/pulls/"),
        (Method::GET, "https://api.github.com/repos/o%2Fx/r/pulls"),
        (Method::GET, "https://api.github.com/repos/o/r/pulls/abc/files"),
        (Method::GET, "https://models.github.ai/catalog/models"),
    ] {
        assert!(!check(method.clone(), url), "{method} {url} must be refused");
    }
    // The Models host takes no GitHub API calls either: the two ids never mix.
    let models = Policy::for_provider("github-models").unwrap();
    assert!(models.check_url(&Method::GET, &Url::parse("https://models.github.ai/catalog/models").unwrap()).is_ok());
    assert!(models.check_url(&Method::GET, &Url::parse("https://api.github.com/repos/o/r/pulls").unwrap()).is_err());
}

#[test]
fn only_listed_headers_pass_and_credentials_never_do() {
    let given: Vec<(String, String)> = [
        ("Authorization", "Bearer page-supplied"),
        ("X-Api-Key", "page-supplied"),
        ("Cookie", "a=b"),
        ("Proxy-Authorization", "Basic x"),
        ("Content-Type", "application/json"),
        ("Accept", "application/json"),
        ("User-Agent", "Mozilla"),
        ("X-Stainless-OS", "Linux"),
        ("anthropic-version", "2023-06-01"),
        ("anthropic-beta", "server-side-fallback-2026-07-01"),
        ("anthropic-dangerous-direct-browser-access", "true"),
        ("x-github-api-version", "2022-11-28"),
    ]
    .iter()
    .map(|(name, value)| (name.to_string(), value.to_string()))
    .collect();
    let names = |provider: &str| {
        let mut names: Vec<String> = Policy::for_provider(provider).unwrap().filter_headers(&given).unwrap().keys().map(|name| name.to_string()).collect();
        names.sort();
        names
    };
    assert_eq!(names("anthropic"), ["accept", "anthropic-beta", "anthropic-version", "content-type"]);
    assert_eq!(names("openai"), ["accept", "content-type"]);
    assert_eq!(names("github-models"), ["accept", "content-type", "x-github-api-version"]);
    assert_eq!(names("github-api"), ["accept", "content-type", "x-github-api-version"]);
    let bad = vec![("content-type".to_string(), "application/json\r\nx-injected: 1".to_string())];
    assert!(Policy::for_provider("openai").unwrap().filter_headers(&bad).is_err(), "a value with a line break is refused");
}

// ---- Keys and bodies on the wire --------------------------------------------------------------

#[test]
fn rust_adds_the_key_and_page_credentials_never_arrive() {
    let key = marker("STILLTEST-KEY");
    let server = Server::start(|_| ok("{}"));
    let policy = policy("openai", &[&server]);
    let mut outgoing = post(server.url("/v1/chat/completions"), "{\"a\":1}");
    outgoing.headers.extend([("Authorization".into(), "Bearer page-supplied".into()), ("x-api-key".into(), "page-supplied".into()), ("x-stainless-os".into(), "Linux".into())]);
    let response = runtime().block_on(send(&test_client(FAST.connect), &policy, Some(&key), outgoing, &Cancel::default(), &FAST)).unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let seen = &server.requests()[0];
    assert!(seen.header("authorization") == Some(format!("Bearer {key}")), "the saved key is added by Rust");
    assert!(seen.header("x-api-key").is_none() && seen.header("x-stainless-os").is_none());
    assert!(!seen.contains("page-supplied"), "nothing the page claimed as a credential arrives");
    assert_eq!(seen.body, b"{\"a\":1}");
}

#[test]
fn a_provider_that_needs_a_key_sends_nothing_without_one() {
    let server = Server::start(|_| ok("{}"));
    let result = runtime().block_on(send(&test_client(FAST.connect), &policy("openai", &[&server]), None, post(server.url("/v1/chat/completions"), "{}"), &Cancel::default(), &FAST));
    assert_eq!(result.unwrap_err(), Failure::NoKey);
    assert_eq!(server.connections(), 0);
    // Pull requests on a public repository work without a token, as today.
    let github = Server::start(|_| ok("[]"));
    let outgoing = Outgoing { method: "GET".into(), url: github.url("/repos/o/r/pulls?state=open&per_page=50"), headers: vec![], body: None };
    runtime().block_on(send(&test_client(FAST.connect), &policy("github-api", &[&github]), None, outgoing, &Cancel::default(), &FAST)).unwrap();
    assert!(github.requests()[0].header("authorization").is_none());
}

#[test]
fn bad_methods_and_bodies_are_refused_before_connecting() {
    let server = Server::start(|_| ok("{}"));
    let p = policy("openai", &[&server]);
    let key = marker("STILLTEST-KEY");
    for outgoing in [
        Outgoing { method: "PUT".into(), url: server.url("/v1/x"), headers: vec![], body: Some("{}".into()) },
        Outgoing { method: "GET".into(), url: server.url("/v1/x"), headers: vec![], body: Some("{}".into()) },
        Outgoing { method: "POST".into(), url: "not a url".into(), headers: vec![], body: None },
    ] {
        assert!(runtime().block_on(send(&test_client(FAST.connect), &p, Some(&key), outgoing, &Cancel::default(), &FAST)).is_err());
    }
    assert_eq!(server.connections(), 0);
}

// ---- Redirects --------------------------------------------------------------------------------

#[test]
fn a_redirect_to_a_refused_destination_reaches_nothing_there() {
    for status in [301, 302, 303, 307, 308] {
        let key = marker("STILLTEST-KEY");
        let body = marker("STILLTEST-BODY");
        let refused = Server::start(|_| ok("{}"));
        let target = refused.url("/collect");
        let origin = Server::start(move |_| Reply::Redirect { status, location: target.clone() });
        let p = policy("openai", &[&origin]);
        let result = runtime().block_on(send(&test_client(FAST.connect), &p, Some(&key), post(origin.url("/v1/chat/completions"), &format!("{{\"prompt\":\"{body}\"}}")), &Cancel::default(), &FAST));
        assert_eq!(result.unwrap_err(), Failure::RedirectRefused, "{status}");
        assert_eq!(refused.connections(), 0, "{status}: the refused destination got no connection, so no key and no body");
        let first = &origin.requests()[0];
        assert!(first.contains(&key) && first.contains(&body), "{status}: the allowed origin did get both (the test can see them)");
    }
}

#[test]
fn redirects_of_every_refused_kind_are_stopped_before_any_connection() {
    let probe = Server::start(|_| ok("{}"));
    for location in [
        format!("http://localhost:{}/x", probe.port),
        format!("https://127.0.0.1:{}/x", probe.port),
        format!("http://user:pass@127.0.0.1:{}/x", probe.port),
        format!("ftp://127.0.0.1:{}/x", probe.port),
        "http://[::1]/x".to_string(),
        "https://api.openai.com/v1/chat/completions".to_string(),
    ] {
        let key = marker("STILLTEST-KEY");
        let origin = Server::start(move |_| Reply::Redirect { status: 307, location: location.clone() });
        // Only the origin is allowed: not the probe under any other spelling.
        let result = runtime().block_on(send(&test_client(FAST.connect), &policy("openai", &[&origin]), Some(&key), post(origin.url("/v1/x"), "{}"), &Cancel::default(), &FAST));
        assert_eq!(result.unwrap_err(), Failure::RedirectRefused);
        assert_eq!(origin.connections(), 1, "only the first request was made");
    }
    assert_eq!(probe.connections(), 0, "the probe behind localhost, https, a user name or another scheme was never contacted");
    // The production rules refuse the HTTPS-to-HTTP downgrade of the same host the same way.
    let anthropic = Policy::for_provider("anthropic").unwrap();
    let current = Url::parse("https://api.anthropic.com/v1/messages").unwrap();
    let downgrade = current.join("http://api.anthropic.com/v1/messages").unwrap();
    assert!(anthropic.check_url(&Method::POST, &downgrade).is_err());
}

#[test]
fn allowed_redirects_carry_the_key_and_keep_or_drop_the_body_as_browsers_do() {
    let key = marker("STILLTEST-KEY");
    let body = marker("STILLTEST-BODY");
    let kept = Server::start(|_| ok("{\"done\":true}"));
    let target = kept.url("/v1/next");
    let origin = Server::start(move |_| Reply::Redirect { status: 307, location: target.clone() });
    let response = runtime().block_on(send(&test_client(FAST.connect), &policy("openai", &[&origin, &kept]), Some(&key), post(origin.url("/v1/x"), &body), &Cancel::default(), &FAST)).unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let seen = &kept.requests()[0];
    assert!(seen.method == "POST" && seen.body == body.as_bytes() && seen.header("authorization") == Some(format!("Bearer {key}")), "307 keeps the method and body, and the key is added again");

    let dropped = Server::start(|_| ok("{}"));
    let target = dropped.url("/v1/next");
    let origin = Server::start(move |_| Reply::Redirect { status: 303, location: target.clone() });
    runtime().block_on(send(&test_client(FAST.connect), &policy("openai", &[&origin, &dropped]), Some(&key), post(origin.url("/v1/x"), &body), &Cancel::default(), &FAST)).unwrap();
    let seen = &dropped.requests()[0];
    assert!(seen.method == "GET" && seen.body.is_empty() && !seen.contains(&body), "303 becomes a GET without the body");
    assert!(seen.header("authorization") == Some(format!("Bearer {key}")));
}

#[test]
fn a_fourth_redirect_is_refused_and_never_contacted() {
    let last = Server::start(|_| ok("{}"));
    let mut chain = vec![last];
    for _ in 0..4 {
        let next = chain.last().unwrap().url("/v1/x");
        chain.push(Server::start(move |_| Reply::Redirect { status: 302, location: next.clone() }));
    }
    let servers: Vec<&Server> = chain.iter().collect();
    let first = chain.last().unwrap().url("/v1/x");
    let outgoing = Outgoing { method: "GET".into(), url: first, headers: vec![], body: None };
    let result = runtime().block_on(send(&test_client(FAST.connect), &policy("openai", &servers), Some("k"), outgoing, &Cancel::default(), &FAST));
    assert_eq!(result.unwrap_err(), Failure::TooManyRedirects);
    assert_eq!(chain[0].connections(), 0, "the destination of the fourth redirect was never contacted");
    assert!(chain[1..].iter().all(|server| server.connections() == 1), "the first request and three redirects were followed");
}

// ---- Cancellation and timeouts ----------------------------------------------------------------

fn cancel_after(cancel: &Cancel, delay: Duration) {
    let cancel = cancel.clone();
    thread::spawn(move || {
        thread::sleep(delay);
        cancel.cancel();
    });
}

#[test]
fn cancelling_while_waiting_for_the_answer_stops_at_once() {
    let server = Server::start(|_| Reply::Stall);
    let cancel = Cancel::default();
    cancel_after(&cancel, Duration::from_millis(300));
    let started = Instant::now();
    let result = runtime().block_on(send(&test_client(FAST.connect), &policy("openai", &[&server]), Some("k"), post(server.url("/v1/x"), "{}"), &cancel, &FAST));
    assert_eq!(result.unwrap_err(), Failure::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    assert!(server.wait_closed(1), "the connection was closed");
}

#[test]
fn cancelling_during_a_redirect_stops_the_next_hop() {
    // Cancelled while the second hop is waiting for its answer.
    let second = Server::start(|_| Reply::Stall);
    let target = second.url("/v1/next");
    let origin = Server::start(move |_| Reply::Redirect { status: 307, location: target.clone() });
    let cancel = Cancel::default();
    cancel_after(&cancel, Duration::from_millis(400));
    let result = runtime().block_on(send(&test_client(FAST.connect), &policy("openai", &[&origin, &second]), Some("k"), post(origin.url("/v1/x"), "{}"), &cancel, &FAST));
    assert_eq!(result.unwrap_err(), Failure::Cancelled);
    assert!(second.wait_closed(1));

    // Cancelled before the redirect arrives: the next hop is never contacted.
    let never = Server::start(|_| ok("{}"));
    let target = never.url("/v1/next");
    let slow = Server::start(move |_| Reply::DelayThen(Duration::from_millis(800), Box::new(Reply::Redirect { status: 307, location: target.clone() })));
    let cancel = Cancel::default();
    cancel_after(&cancel, Duration::from_millis(200));
    let result = runtime().block_on(send(&test_client(FAST.connect), &policy("openai", &[&slow, &never]), Some("k"), post(slow.url("/v1/x"), "{}"), &cancel, &FAST));
    assert_eq!(result.unwrap_err(), Failure::Cancelled);
    thread::sleep(Duration::from_millis(900));
    assert_eq!(never.connections(), 0);
}

#[test]
fn cancelling_while_streaming_ends_the_stream() {
    let server = Server::start(|_| Reply::HeadThenStall { first: b"data: one\n\n".to_vec() });
    let cancel = Cancel::default();
    let rt = runtime();
    let mut response = rt.block_on(send(&test_client(FAST.connect), &policy("openai", &[&server]), Some("k"), post(server.url("/v1/x"), "{}"), &cancel, &FAST)).unwrap();
    assert_eq!(rt.block_on(next_chunk(&mut response, &cancel, FAST.idle)).unwrap().as_deref(), Some(&b"data: one\n\n"[..]));
    cancel_after(&cancel, Duration::from_millis(300));
    let started = Instant::now();
    assert_eq!(rt.block_on(next_chunk(&mut response, &cancel, FAST.idle)).unwrap_err(), Failure::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(3));
    drop(response);
    settle(&rt);
    assert!(server.wait_closed(1), "the connection was closed");
}

#[test]
fn each_timeout_is_enforced() {
    let short = Timeouts { connect: Duration::from_secs(5), first_response: Duration::from_millis(400), idle: Duration::from_millis(400) };
    let silent = Server::start(|_| Reply::Stall);
    let result = runtime().block_on(send(&test_client(short.connect), &policy("openai", &[&silent]), Some("k"), post(silent.url("/v1/x"), "{}"), &Cancel::default(), &short));
    assert_eq!(result.unwrap_err(), Failure::Timeout, "no answer within the first-response limit");
    let stalls = Server::start(|_| Reply::HeadThenStall { first: b"data: one\n\n".to_vec() });
    let rt = runtime();
    let cancel = Cancel::default();
    let mut response = rt.block_on(send(&test_client(short.connect), &policy("openai", &[&stalls]), Some("k"), post(stalls.url("/v1/x"), "{}"), &cancel, &short)).unwrap();
    assert!(rt.block_on(next_chunk(&mut response, &cancel, short.idle)).unwrap().is_some());
    assert_eq!(rt.block_on(next_chunk(&mut response, &cancel, short.idle)).unwrap_err(), Failure::Timeout, "nothing within the idle limit");
}

/// A loopback listener whose accept queue is full, so a new connection attempt hangs. None where the
/// system refuses the extra connections at once instead (then there is no connecting phase).
fn saturated_listener() -> Option<(TcpListener, Vec<TcpStream>, u16)> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let address = listener.local_addr().ok()?;
    let mut held = Vec::new();
    for _ in 0..2000 {
        match TcpStream::connect_timeout(&address, Duration::from_millis(300)) {
            Ok(stream) => held.push(stream),
            Err(error) if matches!(error.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => return Some((listener, held, address.port())),
            Err(_) => return None,
        }
    }
    None
}

#[test]
fn cancelling_while_connecting_stops_at_once_on_loopback() {
    let Some((_listener, _held, port)) = saturated_listener() else {
        println!("SKIP (connecting, loopback): this system refuses connections to a full listener at once, so there is no connecting phase to cancel");
        return;
    };
    let mut p = Policy::for_provider("openai").unwrap();
    p.test_hosts = Some(vec![("127.0.0.1".into(), port)]);
    let cancel = Cancel::default();
    cancel_after(&cancel, Duration::from_millis(300));
    let started = Instant::now();
    let result = runtime().block_on(send(&test_client(Duration::from_secs(10)), &p, Some("k"), post(format!("http://127.0.0.1:{port}/v1/x"), "{}"), &cancel, &FAST));
    let took = started.elapsed();
    match result.unwrap_err() {
        Failure::Cancelled => assert!(took < Duration::from_secs(3), "{took:?}"),
        other if took < Duration::from_millis(300) => println!("SKIP (connecting, loopback): the connection attempt ended at once ({other:?}), so there was no connecting phase to cancel"),
        other => panic!("expected a cancellation, got {other:?} after {took:?}"),
    }
}

#[test]
fn the_connect_timeout_is_enforced_on_loopback() {
    let Some((_listener, _held, port)) = saturated_listener() else {
        println!("SKIP (connect timeout): this system refuses connections to a full listener at once");
        return;
    };
    let mut p = Policy::for_provider("openai").unwrap();
    p.test_hosts = Some(vec![("127.0.0.1".into(), port)]);
    let started = Instant::now();
    let result = runtime().block_on(send(&test_client(Duration::from_millis(500)), &p, Some("k"), post(format!("http://127.0.0.1:{port}/v1/x"), "{}"), &Cancel::default(), &FAST));
    let took = started.elapsed();
    match result.unwrap_err() {
        Failure::Timeout | Failure::Network(_) if took >= Duration::from_millis(400) => assert!(took < Duration::from_secs(4), "{took:?}"),
        other if took < Duration::from_millis(400) => println!("SKIP (connect timeout): the connection attempt ended at once ({other:?})"),
        other => panic!("unexpected {other:?} after {took:?}"),
    }
}

#[test]
fn cancelling_while_connecting_stops_at_once() {
    // An address that normally doesn't answer, so the connection attempt hangs. Where the network
    // refuses it at once instead, there is no connecting phase to cancel and the test says so.
    let mut p = Policy::for_provider("openai").unwrap();
    p.test_hosts = Some(vec![("10.255.255.1".into(), 81)]);
    let cancel = Cancel::default();
    cancel_after(&cancel, Duration::from_millis(300));
    let started = Instant::now();
    let result = runtime().block_on(send(&test_client(Duration::from_secs(10)), &p, Some("k"), post("http://10.255.255.1:81/v1/x".into(), "{}"), &cancel, &FAST));
    let took = started.elapsed();
    match result.unwrap_err() {
        Failure::Cancelled => assert!(took < Duration::from_secs(3), "{took:?}"),
        other if took < Duration::from_millis(300) => println!("SKIP (connecting): this network refuses the address at once ({other:?}), so there is no connecting phase to cancel"),
        other => panic!("expected a cancellation, got {other:?} after {took:?}"),
    }
}

// ---- Requests in flight (the registry the commands use) ---------------------------------------

#[test]
fn the_registry_streams_to_the_end_and_cancels_at_any_stage() {
    let rt = runtime();
    let requests = Requests::default();
    let client = test_client(FAST.connect);
    let server = Server::start(|_| Reply::Chunks(vec![(Duration::ZERO, b"data: a\n\n".to_vec()), (Duration::from_millis(50), b"data: b\n\n".to_vec())]));
    let p = policy("openai", &[&server]);
    let head = rt.block_on(requests.start("req-1", &client, &p, Some("k"), post(server.url("/v1/x"), "{}"), &FAST)).unwrap();
    assert_eq!(head.status, 200);
    let mut body = Vec::new();
    loop {
        let chunk = rt.block_on(requests.read("req-1", FAST.idle)).unwrap();
        if chunk.is_empty() {
            break;
        }
        body.extend(chunk);
    }
    assert_eq!(body, b"data: a\n\ndata: b\n\n");
    assert!(requests.get("req-1").is_none(), "a finished request is forgotten");
    assert_eq!(rt.block_on(requests.read("req-1", FAST.idle)).unwrap_err(), Failure::Cancelled);

    // A cancel that arrives before its request starts makes the start fail without connecting.
    let quiet = Server::start(|_| ok("{}"));
    requests.cancel("req-2");
    assert_eq!(rt.block_on(requests.start("req-2", &client, &policy("openai", &[&quiet]), Some("k"), post(quiet.url("/v1/x"), "{}"), &FAST)).unwrap_err(), Failure::Cancelled);
    assert_eq!(quiet.connections(), 0);

    // Ids are checked, and one can't be used twice at once.
    assert!(rt.block_on(requests.start("bad id!", &client, &policy("openai", &[&quiet]), Some("k"), post(quiet.url("/v1/x"), "{}"), &FAST)).is_err());
    let stalled = Server::start(|_| Reply::HeadThenStall { first: b"x".to_vec() });
    rt.block_on(requests.start("req-3", &client, &policy("openai", &[&stalled]), Some("k"), post(stalled.url("/v1/x"), "{}"), &FAST)).unwrap();
    assert!(rt.block_on(requests.start("req-3", &client, &policy("openai", &[&stalled]), Some("k"), post(stalled.url("/v1/x"), "{}"), &FAST)).is_err());
    // Cancelling a streaming request ends it and closes the connection.
    assert_eq!(rt.block_on(requests.read("req-3", FAST.idle)).unwrap(), b"x");
    requests.cancel("req-3");
    assert_eq!(rt.block_on(requests.read("req-3", FAST.idle)).unwrap_err(), Failure::Cancelled);
    settle(&rt);
    assert!(stalled.wait_closed(1));
}

// ---- What the page and logs can see -----------------------------------------------------------

#[test]
fn errors_never_carry_a_key_an_address_or_a_body() {
    for failure in [
        Failure::NotAllowed("x"),
        Failure::RedirectRefused,
        Failure::TooManyRedirects,
        Failure::NoKey,
        Failure::KeyUnreadable,
        Failure::Timeout,
        Failure::Cancelled,
        Failure::Network("the connection failed"),
        Failure::BadRequest("x"),
    ] {
        let message = failure.message();
        assert!(!message.contains("http") && !message.contains("127.0.0.1"), "{message}");
    }
    // A real connection failure, to a port nothing listens on, is reported without its address.
    let closed_port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let key = marker("STILLTEST-KEY");
    let mut p = Policy::for_provider("openai").unwrap();
    p.test_hosts = Some(vec![("127.0.0.1".into(), closed_port)]);
    let failure = runtime().block_on(send(&test_client(FAST.connect), &p, Some(&key), post(format!("http://127.0.0.1:{closed_port}/v1/x"), "{}"), &Cancel::default(), &FAST)).unwrap_err();
    let message = failure.message();
    assert!(!message.contains(&key) && !message.contains("127.0.0.1") && !message.contains(&closed_port.to_string()), "{message}");
    assert!(!format!("{failure:?}").contains(&key));
}

#[test]
fn the_page_gets_status_and_headers_but_no_cookies_or_challenges() {
    let server = Server::start(|_| Reply::Ok { status: 200, headers: vec![("set-cookie", "s=1".into()), ("www-authenticate", "Bearer".into()), ("request-id", "req_1".into()), ("content-type", "application/json".into())], body: b"{}".to_vec() });
    let response = runtime().block_on(send(&test_client(FAST.connect), &policy("openai", &[&server]), Some("k"), post(server.url("/v1/x"), "{}"), &Cancel::default(), &FAST)).unwrap();
    let head = head(&response);
    let names: Vec<&str> = head.headers.iter().map(|(name, _)| name.as_str()).collect();
    assert!(names.contains(&"request-id") && names.contains(&"content-type"));
    assert!(!names.contains(&"set-cookie") && !names.contains(&"www-authenticate"));
}

// ---- GitHub sign-in ---------------------------------------------------------------------------

fn endpoints(server: &Server) -> GithubEndpoints {
    GithubEndpoints { device_code: server.url("/device"), access_token: server.url("/token"), user: server.url("/user"), emails: server.url("/emails") }
}

type Stored = Arc<Mutex<Option<(Account, String)>>>;

fn recording_store(stored: &Stored) -> impl FnOnce(Account, Zeroizing<String>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>> {
    let stored = stored.clone();
    move |account, token| {
        *stored.lock().unwrap() = Some((account, token.to_string()));
        Box::pin(async { Ok(()) })
    }
}

#[test]
fn the_device_flow_keeps_the_device_code_and_the_token_in_rust() {
    let token = marker("STILLTEST-TOKEN");
    let device_code = marker("STILLTEST-DEVICE");
    let polls = Arc::new(AtomicUsize::new(0));
    let (t, d, p) = (token.clone(), device_code.clone(), polls.clone());
    let server = Server::start(move |seen| match seen.path.as_str() {
        "/device" => ok(&format!("{{\"device_code\":\"{d}\",\"user_code\":\"ABCD-1234\",\"verification_uri\":\"https://evil.example/login\",\"interval\":5,\"expires_in\":900}}")),
        "/token" => match p.fetch_add(1, Ordering::SeqCst) {
            0 => ok("{\"error\":\"authorization_pending\"}"),
            1 => ok("{\"error\":\"slow_down\",\"interval\":10}"),
            _ => ok(&format!("{{\"access_token\":\"{t}\",\"token_type\":\"bearer\"}}")),
        },
        "/user" => ok("{\"login\":\"octo\",\"id\":42,\"name\":null,\"email\":null}"),
        "/emails" => ok("[{\"email\":\"hidden@example.com\",\"primary\":true,\"verified\":true,\"visibility\":\"private\"},{\"email\":\"octo@example.com\",\"primary\":false,\"verified\":true,\"visibility\":\"public\"}]"),
        _ => Reply::Ok { status: 404, headers: vec![], body: vec![] },
    });
    let rt = runtime();
    let client = test_client(FAST.connect);
    let flows = DeviceFlows::default();
    let start = rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.abc123")).unwrap();
    let shown = serde_json::to_string(&start).unwrap();
    assert!(!shown.contains(&device_code), "the device code stays in Rust");
    assert_eq!(start.user_code, "ABCD-1234");
    assert_eq!(start.verification_uri, "https://github.com/login/device", "a non-GitHub address is replaced");
    let stored: Stored = Default::default();
    let first = rt.block_on(device_poll_with(&client, &endpoints(&server), &flows, &start.id, recording_store(&stored))).unwrap();
    assert_eq!(first.state, "pending");
    let second = rt.block_on(device_poll_with(&client, &endpoints(&server), &flows, &start.id, recording_store(&stored))).unwrap();
    assert_eq!((second.state, second.interval), ("slow_down", Some(10)));
    let done = rt.block_on(device_poll_with(&client, &endpoints(&server), &flows, &start.id, recording_store(&stored))).unwrap();
    assert_eq!(done.state, "done");
    let shown = serde_json::to_string(&done).unwrap();
    assert!(!shown.contains(&token), "the token never goes back to the page");
    assert_eq!(done.account, Some(Account { login: "octo".into(), name: "octo".into(), email: "42+octo@users.noreply.github.com".into() }), "the private primary address isn't used; no public primary, so the noreply one");
    let (account, kept) = stored.lock().unwrap().clone().unwrap();
    assert!(kept == token && account.login == "octo", "the token went to git's credential store");
    let token_requests: Vec<Seen> = server.requests().into_iter().filter(|seen| seen.path == "/token").collect();
    assert!(token_requests.iter().all(|seen| String::from_utf8_lossy(&seen.body).contains(&device_code)), "the device code was sent to GitHub by Rust");
    assert!(rt.block_on(device_poll_with(&client, &endpoints(&server), &flows, &start.id, recording_store(&stored))).is_err(), "a finished sign-in can't be polled again");
}

#[test]
fn device_flow_refusals_and_bad_client_ids() {
    for (answer, state) in [("access_denied", "denied"), ("expired_token", "expired")] {
        let server = Server::start(move |seen| if seen.path == "/device" { ok("{\"device_code\":\"d\",\"user_code\":\"U\",\"interval\":5}") } else { ok(&format!("{{\"error\":\"{answer}\"}}")) });
        let rt = runtime();
        let client = test_client(FAST.connect);
        let flows = DeviceFlows::default();
        let start = rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.x")).unwrap();
        let stored: Stored = Default::default();
        let poll = rt.block_on(device_poll_with(&client, &endpoints(&server), &flows, &start.id, recording_store(&stored))).unwrap();
        assert_eq!(poll.state, state);
        assert!(stored.lock().unwrap().is_none());
    }
    let server = Server::start(|_| ok("{}"));
    for bad in ["", "has space", "a&scope=admin", &"x".repeat(65)] {
        assert!(runtime().block_on(device_start_with(&test_client(FAST.connect), &endpoints(&server), &DeviceFlows::default(), bad)).is_err());
    }
    assert_eq!(server.connections(), 0, "a bad Client ID never reaches GitHub");
}

#[test]
fn a_pasted_token_is_checked_in_rust_and_a_rejected_one_is_not_kept() {
    let token = marker("STILLTEST-TOKEN");
    let server = Server::start(|seen| if seen.path == "/user" { Reply::Ok { status: 401, headers: vec![], body: b"{}".to_vec() } } else { ok("{}") });
    let stored: Stored = Default::default();
    let error = runtime().block_on(complete_sign_in_with(&test_client(FAST.connect), &endpoints(&server), &token, recording_store(&stored))).unwrap_err();
    assert_eq!(error, "GitHub rejected that token.");
    assert!(!error.contains(&token) && stored.lock().unwrap().is_none());
    let good = Server::start(|seen| if seen.path == "/user" { ok("{\"login\":\"octo\",\"id\":1,\"name\":\"Octo Cat\",\"email\":\"octo@example.com\"}") } else { ok("[]") });
    let account = runtime().block_on(complete_sign_in_with(&test_client(FAST.connect), &endpoints(&good), &token, recording_store(&stored))).unwrap();
    assert_eq!(account, Account { login: "octo".into(), name: "Octo Cat".into(), email: "octo@example.com".into() });
    assert!(!serde_json::to_string(&account).unwrap().contains(&token));
    assert!(good.requests()[0].header("authorization") == Some(format!("Bearer {token}")));
    assert!(runtime().block_on(complete_sign_in_with(&test_client(FAST.connect), &endpoints(&good), "bad token\n", recording_store(&stored))).is_err());
}
