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
        // Far longer than it takes: a busy test machine can stall for seconds.
        let end = Instant::now() + Duration::from_secs(20);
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

const FAST: Timeouts = Timeouts { connect: Duration::from_secs(5), first_response: Duration::from_secs(10), idle: Duration::from_secs(10), overall: Duration::from_secs(60) };

/// A stand-in credential store: records every source asked for and answers from `keys`
/// ("github-account" stands for the signed-in account). Nothing real is ever read.
struct FakeCredentials {
    keys: Vec<(String, String)>,
    asked: Mutex<Vec<KeySource>>,
    fail: bool,
}

impl Credentials for FakeCredentials {
    fn read(&self, source: &KeySource) -> std::result::Result<Option<Zeroizing<String>>, Failure> {
        self.asked.lock().unwrap().push(source.clone());
        if self.fail {
            return Err(match source {
                KeySource::GitAccount => Failure::AccountUnreadable,
                KeySource::Keychain(_) => Failure::KeyUnreadable,
            });
        }
        let name = match source {
            KeySource::GitAccount => "github-account".to_owned(),
            KeySource::Keychain(entry) => entry.clone(),
        };
        Ok(self.keys.iter().find(|(entry, _)| entry == &name).map(|(_, value)| Zeroizing::new(value.clone())))
    }
}

fn fake_store(keys: &[(&str, &str)]) -> Arc<FakeCredentials> {
    Arc::new(FakeCredentials { keys: keys.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), asked: Mutex::new(Vec::new()), fail: false })
}

fn fake(keys: &[(&str, &str)]) -> Arc<dyn Credentials> {
    fake_store(keys)
}

fn get(url: String) -> Outgoing {
    Outgoing { method: "GET".into(), url, headers: vec![("accept".into(), "application/vnd.github+json".into())], body: None }
}

/// A deadline far enough away not to matter.
fn far() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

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
    assert_eq!(Policy::for_provider("github-models").unwrap().key_source(), KeySource::Keychain("github".into()), "GitHub Models uses the Settings → AI token");
    assert_eq!(Policy::for_provider("github-api").unwrap().key_source(), KeySource::GitAccount, "pull requests use only the signed-in account");
    for name in ["anthropic", "openai", "gemini", "deepseek", "kimi"] {
        assert_eq!(Policy::for_provider(name).unwrap().key_source(), KeySource::Keychain(name.into()));
    }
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
    assert_eq!(rt.block_on(next_chunk(&mut response, &cancel, FAST.idle, far())).unwrap().as_deref(), Some(&b"data: one\n\n"[..]));
    cancel_after(&cancel, Duration::from_millis(300));
    let started = Instant::now();
    assert_eq!(rt.block_on(next_chunk(&mut response, &cancel, FAST.idle, far())).unwrap_err(), Failure::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(3));
    drop(response);
    settle(&rt);
    assert!(server.wait_closed(1), "the connection was closed");
}

#[test]
fn each_timeout_is_enforced() {
    let short = Timeouts { connect: Duration::from_secs(5), first_response: Duration::from_millis(400), idle: Duration::from_millis(400), overall: Duration::from_secs(60) };
    let silent = Server::start(|_| Reply::Stall);
    let result = runtime().block_on(send(&test_client(short.connect), &policy("openai", &[&silent]), Some("k"), post(silent.url("/v1/x"), "{}"), &Cancel::default(), &short));
    assert_eq!(result.unwrap_err(), Failure::Timeout, "no answer within the first-response limit");
    let stalls = Server::start(|_| Reply::HeadThenStall { first: b"data: one\n\n".to_vec() });
    let rt = runtime();
    let cancel = Cancel::default();
    let mut response = rt.block_on(send(&test_client(short.connect), &policy("openai", &[&stalls]), Some("k"), post(stalls.url("/v1/x"), "{}"), &cancel, &short)).unwrap();
    assert!(rt.block_on(next_chunk(&mut response, &cancel, short.idle, far())).unwrap().is_some());
    assert_eq!(rt.block_on(next_chunk(&mut response, &cancel, short.idle, far())).unwrap_err(), Failure::Timeout, "nothing within the idle limit");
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
    let head = rt.block_on(requests.start("req-1", &client, &p, fake(&[("openai", "k")]), post(server.url("/v1/x"), "{}"), &FAST)).unwrap();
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
    assert_eq!(rt.block_on(requests.start("req-2", &client, &policy("openai", &[&quiet]), fake(&[("openai", "k")]), post(quiet.url("/v1/x"), "{}"), &FAST)).unwrap_err(), Failure::Cancelled);
    assert_eq!(quiet.connections(), 0);

    // Ids are checked, and one can't be used twice at once.
    assert!(rt.block_on(requests.start("bad id!", &client, &policy("openai", &[&quiet]), fake(&[("openai", "k")]), post(quiet.url("/v1/x"), "{}"), &FAST)).is_err());
    let stalled = Server::start(|_| Reply::HeadThenStall { first: b"x".to_vec() });
    rt.block_on(requests.start("req-3", &client, &policy("openai", &[&stalled]), fake(&[("openai", "k")]), post(stalled.url("/v1/x"), "{}"), &FAST)).unwrap();
    assert!(rt.block_on(requests.start("req-3", &client, &policy("openai", &[&stalled]), fake(&[("openai", "k")]), post(stalled.url("/v1/x"), "{}"), &FAST)).is_err());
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
        Failure::AccountUnreadable,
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

// ---- Step 9 audit fixes ------------------------------------------------------------------------

/// Starts and reads `id` to the end through the registry.
fn run_to_end(rt: &tokio::runtime::Runtime, requests: &Requests, id: &str, policy: &Policy, credentials: Arc<dyn Credentials>, outgoing: Outgoing) -> std::result::Result<(u16, Vec<u8>), Failure> {
    let client = test_client(FAST.connect);
    let head = rt.block_on(requests.start(id, &client, policy, credentials, outgoing, &FAST))?;
    let mut body = Vec::new();
    loop {
        let chunk = rt.block_on(requests.read(id, FAST.idle))?;
        if chunk.is_empty() {
            return Ok((head.status, body));
        }
        body.extend(chunk);
    }
}

#[test]
fn each_github_provider_reads_only_its_own_credential() {
    let models_token = marker("STILLTEST-MODELS");
    let account_token = marker("STILLTEST-ACCOUNT");
    let rt = runtime();
    let requests = Requests::default();
    let server = Server::start(|_| ok("{}"));

    // GitHub Models: only the Settings → AI token, never the account.
    let store = fake_store(&[("github", &models_token), ("github-account", &account_token)]);
    let models = policy("github-models", &[&server]);
    run_to_end(&rt, &requests, "m-1", &models, store.clone(), post(server.url("/inference/chat/completions"), "{}")).unwrap();
    assert_eq!(*store.asked.lock().unwrap(), vec![KeySource::Keychain("github".into())], "GitHub Models asks for its own token only");
    let seen = server.requests().pop().unwrap();
    assert_eq!(seen.header("authorization"), Some(format!("Bearer {models_token}")));
    assert!(!seen.contains(&account_token), "the account token never goes to GitHub Models");

    // Pull requests: only the signed-in account, never the Models token.
    let store = fake_store(&[("github", &models_token), ("github-account", &account_token)]);
    let api = policy("github-api", &[&server]);
    run_to_end(&rt, &requests, "p-1", &api, store.clone(), get(server.url("/repos/my-org/my_repo.js/pulls?state=open&per_page=50"))).unwrap();
    assert_eq!(*store.asked.lock().unwrap(), vec![KeySource::GitAccount], "pull requests ask for the account only");
    let seen = server.requests().pop().unwrap();
    assert_eq!(seen.header("authorization"), Some(format!("Bearer {account_token}")));
    assert!(!seen.contains(&models_token), "the Models token never goes to the pull-request API");
}

#[test]
fn a_missing_credential_never_falls_back_to_the_other_one() {
    let models_token = marker("STILLTEST-MODELS");
    let account_token = marker("STILLTEST-ACCOUNT");
    let rt = runtime();
    let requests = Requests::default();
    let server = Server::start(|_| ok("[]"));

    // No Models token, though an account is signed in: nothing is sent at all.
    let store = fake_store(&[("github-account", &account_token)]);
    let failure = run_to_end(&rt, &requests, "m-2", &policy("github-models", &[&server]), store.clone(), post(server.url("/inference/chat/completions"), "{}")).unwrap_err();
    assert_eq!(failure, Failure::NoKey);
    assert_eq!(*store.asked.lock().unwrap(), vec![KeySource::Keychain("github".into())], "the account was never asked for");
    assert_eq!(server.connections(), 0);

    // Not signed in, though a Models token is saved: the request goes without any credential
    // (public repositories still work), and the Models token is never read.
    let store = fake_store(&[("github", &models_token)]);
    let (status, _) = run_to_end(&rt, &requests, "p-2", &policy("github-api", &[&server]), store.clone(), get(server.url("/repos/octo/hello-world/pulls?state=open&per_page=50"))).unwrap();
    assert_eq!(status, 200);
    assert_eq!(*store.asked.lock().unwrap(), vec![KeySource::GitAccount], "the Models token was never asked for");
    let seen = server.requests().pop().unwrap();
    assert_eq!(seen.header("authorization"), None, "no credential at all");
    assert!(!seen.contains(&models_token));

    // If git can't be asked, the request fails; nothing else is tried and nothing is sent.
    let failing = Arc::new(FakeCredentials { keys: vec![("github".into(), models_token.clone())], asked: Mutex::new(Vec::new()), fail: true });
    let before = server.connections();
    let failure = run_to_end(&rt, &requests, "p-3", &policy("github-api", &[&server]), failing.clone(), get(server.url("/repos/octo/hello/pulls?state=open&per_page=50"))).unwrap_err();
    assert_eq!(failure, Failure::AccountUnreadable);
    assert_eq!(*failing.asked.lock().unwrap(), vec![KeySource::GitAccount]);
    assert_eq!(server.connections(), before);
    assert!(!failure.message().contains(&models_token));
    assert_eq!(requests.live_count(), 0);
}

#[test]
fn an_invalid_request_never_reads_a_credential() {
    let rt = runtime();
    let requests = Requests::default();
    let server = Server::start(|_| ok("{}"));
    let api = policy("github-api", &[&server]);
    let openai = policy("openai", &[&server]);
    let mut bad_header = post(server.url("/v1/x"), "{}");
    bad_header.headers.push(("accept".into(), "bad\nvalue".into()));
    let cases: Vec<(&Policy, Outgoing)> = vec![
        (&openai, Outgoing { method: "TRACE".into(), ..post(server.url("/v1/x"), "{}") }),
        (&openai, Outgoing { method: "BAD METHOD".into(), ..post(server.url("/v1/x"), "{}") }),
        (&openai, post("https://evil.example/v1/x".into(), "{}")),
        (&openai, post("not a url".into(), "{}")),
        (&openai, Outgoing { method: "GET".into(), ..post(server.url("/v1/x"), "{}") }),
        (&openai, post(server.url("/v1/x"), &"x".repeat(MAX_BODY + 1))),
        (&openai, bad_header),
        (&api, get(server.url("/user"))),
        (&api, get(server.url("/repos/a/b/pulls?state=closed&per_page=5"))),
        (&api, Outgoing { method: "DELETE".into(), ..get(server.url("/repos/a/b/issues/1/comments")) }),
    ];
    for (index, (policy, outgoing)) in cases.into_iter().enumerate() {
        let store = fake_store(&[("openai", "k"), ("github-account", "a")]);
        assert!(rt.block_on(requests.start(&format!("bad-{index}"), &test_client(FAST.connect), policy, store.clone(), outgoing, &FAST)).is_err(), "case {index}");
        assert!(store.asked.lock().unwrap().is_empty(), "case {index}: no credential was read");
    }
    assert_eq!(server.connections(), 0);
    assert_eq!(requests.live_count(), 0, "refused requests are forgotten");
}

#[test]
fn pull_request_paths_with_dots_dashes_and_underscores_pass_the_policy() {
    // The exact paths PullRequests.tsx builds (scripts/check-provider-fetch.mjs checks the page
    // side) for https://github.com/my-org/my_repo.js.git.
    let api = Policy::for_provider("github-api").unwrap();
    for (method, path) in [
        (Method::GET, "/repos/my-org/my_repo.js/pulls?state=open&per_page=50"),
        (Method::GET, "/repos/my-org/my_repo.js/pulls/12/files?per_page=100"),
        (Method::GET, "/repos/my-org/my_repo.js/issues/12/comments?per_page=100"),
        (Method::POST, "/repos/my-org/my_repo.js/issues/12/comments"),
        (Method::GET, "/repos/a.b_c-d/e-f.g_h/pulls?state=open&per_page=50"),
        (Method::GET, "/repos/octo/.github/pulls?state=open&per_page=50"),
    ] {
        let url = Url::parse(&format!("https://api.github.com{path}")).unwrap();
        assert!(api.check_url(&method, &url).is_ok(), "{method} {path}");
    }
    for path in ["/repos/my-org/../pulls?state=open&per_page=50", "/repos/my-org/my_repo.js/pulls/1.5/files?per_page=100", "/repos/my%2Forg/x/pulls?state=open&per_page=50"] {
        let url = Url::parse(&format!("https://api.github.com{path}")).unwrap();
        assert!(api.check_url(&Method::GET, &url).is_err(), "{path}");
    }
}

#[test]
fn cancelling_at_any_moment_of_a_start_leaves_nothing_behind() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let requests = Arc::new(Requests::default());
    let server = Server::start(|_| Reply::DelayThen(Duration::from_millis(40), Box::new(Reply::HeadThenStall { first: b"x".to_vec() })));
    let p = Arc::new(policy("openai", &[&server]));
    let client = test_client(FAST.connect);
    let mut cancelled = 0;
    for round in 0..24u64 {
        let id = format!("race-{round}");
        let (r, c, pol, url) = (requests.clone(), client.clone(), p.clone(), server.url("/v1/x"));
        let task_id = id.clone();
        let task = rt.spawn(async move { r.start(&task_id, &c, &pol, fake(&[("openai", "k")]), post(url, "{}"), &FAST).await.map(|_| ()) });
        // Cancel before, during and after the start, at varied moments.
        thread::sleep(Duration::from_millis(round * 5 % 90));
        requests.cancel(&id);
        if let Err(failure) = rt.block_on(task).unwrap() {
            assert_eq!(failure, Failure::Cancelled);
            cancelled += 1;
        }
        // Whatever happened, the request is gone and a read reports it cancelled.
        assert_eq!(rt.block_on(requests.read(&id, FAST.idle)).unwrap_err(), Failure::Cancelled, "round {round}");
    }
    assert!(cancelled > 0, "some cancels landed during the start");
    assert_eq!(requests.live_count(), 0);
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(300)).await });
    assert!(server.wait_closed(server.connections()), "every connection that was opened was closed");
}

#[test]
fn abandoned_requests_are_swept_and_shutdown_cancels_everything() {
    let rt = runtime();
    let requests = Requests::default();
    let server = Server::start(|_| Reply::HeadThenStall { first: b"x".to_vec() });
    let client = test_client(FAST.connect);
    let p = policy("openai", &[&server]);
    for id in ["s-1", "s-2"] {
        rt.block_on(requests.start(id, &client, &p, fake(&[("openai", "k")]), post(server.url("/v1/x"), "{}"), &FAST)).unwrap();
    }
    // s-2 is being read; s-1 isn't.
    assert_eq!(rt.block_on(requests.read("s-2", FAST.idle)).unwrap(), b"x");
    let s1 = requests.get("s-1").unwrap();
    *s1.used.lock().unwrap() -= ABANDONED_AFTER + Duration::from_secs(1);
    requests.sweep_at(Instant::now());
    assert!(requests.get("s-1").is_none() && s1.cancel.is_cancelled(), "the unread request was cancelled and forgotten");
    assert!(requests.get("s-2").is_some(), "the request being read is kept");
    assert_eq!(rt.block_on(requests.read("s-1", FAST.idle)).unwrap_err(), Failure::Cancelled);
    // A sweep with an earlier clock reading removes nothing (and doesn't panic).
    requests.sweep_at(Instant::now() - Duration::from_secs(1));
    assert_eq!(requests.live_count(), 1);

    // Shutting down cancels every live request and closes its connection.
    rt.block_on(requests.start("s-3", &client, &p, fake(&[("openai", "k")]), post(server.url("/v1/x"), "{}"), &FAST)).unwrap();
    let s2 = requests.get("s-2").unwrap();
    let s3 = requests.get("s-3").unwrap();
    requests.cancel_all();
    assert_eq!(requests.live_count(), 0);
    assert!(s2.cancel.is_cancelled() && s3.cancel.is_cancelled());
    drop((s1, s2, s3));
    settle(&rt);
    assert!(server.wait_closed(3), "all three connections were closed");
    // Old early-cancel notes are swept too.
    requests.cancel("never-started");
    assert_eq!(requests.early.lock().unwrap().len(), 1);
    requests.sweep_at(Instant::now() + Duration::from_secs(301));
    assert!(requests.early.lock().unwrap().is_empty());
}

#[test]
fn the_idle_limit_applies_between_streamed_chunks() {
    // Each gap is far from the limit on either side, as a busy test machine can stall for a second.
    let idle = Timeouts { connect: Duration::from_secs(5), first_response: Duration::from_secs(5), idle: Duration::from_secs(2), overall: Duration::from_secs(60) };
    let steady = Server::start(|_| Reply::Chunks((0..4).map(|n| (Duration::from_millis(if n == 0 { 0 } else { 700 }), format!("c{n}").into_bytes())).collect()));
    let rt = runtime();
    let requests = Requests::default();
    rt.block_on(requests.start("i-1", &test_client(idle.connect), &policy("openai", &[&steady]), fake(&[("openai", "k")]), post(steady.url("/v1/x"), "{}"), &idle)).unwrap();
    let mut body = Vec::new();
    loop {
        let chunk = rt.block_on(requests.read("i-1", idle.idle)).expect("gaps shorter than the idle limit are fine");
        if chunk.is_empty() {
            break;
        }
        body.extend(chunk);
    }
    assert_eq!(body, b"c0c1c2c3", "2.1 s in total, longer than the idle limit, but no single gap is");
    let gap = Server::start(|_| Reply::Chunks(vec![(Duration::ZERO, b"a".to_vec()), (Duration::from_millis(300), b"b".to_vec()), (Duration::from_secs(4), b"c".to_vec())]));
    rt.block_on(requests.start("i-2", &test_client(idle.connect), &policy("openai", &[&gap]), fake(&[("openai", "k")]), post(gap.url("/v1/x"), "{}"), &idle)).unwrap();
    let mut seen = Vec::new();
    let failure = loop {
        match rt.block_on(requests.read("i-2", idle.idle)) {
            Ok(chunk) => seen.extend(chunk),
            Err(failure) => break failure,
        }
    };
    assert_eq!((seen, failure), (b"ab".to_vec(), Failure::Timeout), "a 4 s gap is over the 2 s idle limit");
    assert!(requests.get("i-2").is_none());
}

#[test]
fn a_cancelled_or_expired_sign_in_can_no_longer_be_polled() {
    let token = marker("STILLTEST-TOKEN");
    let t = token.clone();
    let server = Server::start(move |seen| match seen.path.as_str() {
        "/device" if String::from_utf8_lossy(&seen.body).contains("client_id=Iv1.short") => ok("{\"device_code\":\"d1\",\"user_code\":\"U1\",\"interval\":5,\"expires_in\":1}"),
        "/device" => ok("{\"device_code\":\"d2\",\"user_code\":\"U2\",\"interval\":5,\"expires_in\":900}"),
        "/token" => ok(&format!("{{\"access_token\":\"{t}\"}}")),
        "/user" => ok("{\"login\":\"octo\",\"id\":1,\"name\":\"O\",\"email\":\"o@example.com\"}"),
        _ => ok("[]"),
    });
    let rt = runtime();
    let client = test_client(FAST.connect);
    let flows = DeviceFlows::default();
    let stored: Stored = Default::default();

    // Cancelled: polling fails and GitHub is never asked for the token.
    let cancelled = rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.long")).unwrap();
    cancel_flow(&flows, &cancelled.id);
    assert_eq!(rt.block_on(device_poll_with(&client, &endpoints(&server), &flows, &cancelled.id, recording_store(&stored))).unwrap_err(), "This sign-in is no longer running.");

    // Expired: polling fails, and polling any sign-in sweeps out every expired one.
    let short = rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.short")).unwrap();
    let other_short = rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.short")).unwrap();
    let live = rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.long")).unwrap();
    thread::sleep(Duration::from_millis(1100));
    assert_eq!(rt.block_on(device_poll_with(&client, &endpoints(&server), &flows, &short.id, recording_store(&stored))).unwrap_err(), "This sign-in is no longer running.");
    {
        let map = flows.0.lock().unwrap();
        assert!(!map.contains_key(&other_short.id), "the other expired sign-in was swept too");
        assert!(map.contains_key(&live.id));
    }
    assert!(server.requests().iter().all(|seen| seen.path != "/token"), "no token was asked for a cancelled or expired sign-in");
    assert!(stored.lock().unwrap().is_none());
    // The live one still completes.
    assert_eq!(rt.block_on(device_poll_with(&client, &endpoints(&server), &flows, &live.id, recording_store(&stored))).unwrap().state, "done");
    assert!(flows.0.lock().unwrap().is_empty());
}

#[test]
fn sign_in_uses_https_only_outside_tests() {
    // The real sign-in client refuses plain HTTP before connecting.
    let server = Server::start(|_| ok("{}"));
    let flows = DeviceFlows::default();
    let result = runtime().block_on(device_start_with(&auth_client(Duration::from_secs(5)).unwrap(), &endpoints(&server), &flows, "Iv1.abc"));
    assert!(result.is_err());
    assert_eq!(server.connections(), 0, "plain HTTP is never contacted by the real sign-in client");
}

#[test]
fn sensitive_commands_are_limited_to_the_main_window() {
    assert!(main_window_label("main").is_ok());
    for label in ["", "Main", "preview", "main-2", "devtools"] {
        assert!(main_window_label(label).is_err(), "{label:?}");
    }
    // Every command that reaches credentials or provider requests checks the window first.
    // Line endings are normalised first: a Windows checkout (core.autocrlf) has CRLF, and
    // include_str! embeds the file exactly as it is on disk.
    let sources = [include_str!("ai_http.rs"), include_str!("ai.rs"), include_str!("git.rs")].map(|source| source.replace("\r\n", "\n"));
    for name in ["ai_fetch_start", "ai_fetch_read", "ai_fetch_cancel", "github_device_start", "github_device_poll", "github_device_cancel", "github_sign_in_token", "ai_key_status", "ai_key_set", "github_account_set", "github_account_signed_in", "github_account_clear", "git_identity_everywhere", "git_signing_set", "git_signing_register", "git_signing_check"] {
        let source = sources.iter().find(|source| source.contains(&format!("pub async fn {name}(")) || source.contains(&format!("pub fn {name}("))).unwrap_or_else(|| panic!("{name} not found"));
        let start = source.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("{name}: no function"));
        let end = source[start..].find("\n}\n").unwrap_or_else(|| panic!("{name}: the end of its body wasn't found"));
        let body = &source[start..start + end];
        assert!(body.contains("main_window_only(&webview)?"), "{name} must check the window");
    }
}

// ---- Follow-up to the read-only review -----------------------------------------------------------

#[test]
fn unknown_policy_fields_are_rejected_at_every_level() {
    // The real file parses, with every provider and the GitHub operation limit intact.
    let parsed = parse_policy(POLICY_JSON).expect("the built-in policy is valid");
    assert_eq!(parsed.len(), 7);
    assert!(parsed["github-api"].operations.as_ref().is_some_and(|operations| operations.len() == 8));
    let base: serde_json::Value = serde_json::from_str(POLICY_JSON).unwrap();
    let with = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut value = base.clone();
        change(&mut value);
        parse_policy(&value.to_string())
    };
    assert!(with(&|_| {}).is_ok(), "unchanged, it still parses");
    assert!(with(&|v| { v["extra"] = serde_json::json!(true); }).is_err(), "an unknown top-level field");
    assert!(with(&|v| { v["providers"]["openai"]["header"] = serde_json::json!(["x"]); }).is_err(), "an unknown provider field");
    // The audit's example: "operations" misspelt would otherwise drop the pull-request limit.
    assert!(with(&|v| {
        let operations = v["providers"]["github-api"].as_object_mut().unwrap().remove("operations").unwrap();
        v["providers"]["github-api"]["operation"] = operations;
    }).is_err(), "a misspelt operations field");
    assert!(with(&|v| { v["providers"]["github-api"]["operations"][0]["querry"] = serde_json::json!({}); }).is_err(), "an unknown operation field");
    assert!(with(&|v| { v["providers"]["github-api"]["operations"][0]["query"]["state"] = serde_json::json!(5); }).is_err(), "a query rule of the wrong type");
}

#[test]
fn forgetting_an_old_request_never_removes_a_newer_one_with_the_same_id() {
    let requests = Requests::default();
    let first = requests.register("same-id", FAST.overall).unwrap();
    assert_eq!(requests.cancel("same-id"), Cancelled::Running);
    assert!(first.cancel.is_cancelled());
    let second = requests.register("same-id", FAST.overall).unwrap();
    requests.forget("same-id", &first);
    assert!(requests.get("same-id").is_some_and(|current| Arc::ptr_eq(&current, &second)), "the newer request is still registered");
    requests.forget("same-id", &second);
    assert!(requests.get("same-id").is_none());
    // Ids are still checked.
    assert!(requests.register("bad id", FAST.overall).is_err());
}

#[test]
fn the_overall_deadline_ends_a_response_that_keeps_trickling() {
    // A chunk every 200 ms (well within the 1.5 s idle limit) for 4 s; the overall limit is 2 s.
    let limits = Timeouts { connect: Duration::from_secs(5), first_response: Duration::from_secs(5), idle: Duration::from_millis(1500), overall: Duration::from_secs(2) };
    let server = Server::start(|_| Reply::Chunks((0..20).map(|_| (Duration::from_millis(200), b"data: x\n\n".to_vec())).collect()));
    let rt = runtime();
    let requests = Requests::default();
    let started = Instant::now();
    rt.block_on(requests.start("t-1", &test_client(limits.connect), &policy("openai", &[&server]), fake(&[("openai", "k")]), post(server.url("/v1/x"), "{}"), &limits)).unwrap();
    let mut chunks = 0;
    let failure = loop {
        match rt.block_on(requests.read("t-1", limits.idle)) {
            Ok(chunk) if chunk.is_empty() => panic!("the body should not have finished"),
            Ok(_) => chunks += 1,
            Err(failure) => break failure,
        }
    };
    let took = started.elapsed();
    assert_eq!(failure, Failure::Timeout);
    assert_eq!(failure.message(), "The provider didn't answer in time.", "a fixed message");
    assert!(chunks >= 2, "chunks arrived before the deadline ({chunks})");
    assert!(took >= Duration::from_millis(1900) && took < Duration::from_millis(3500), "{took:?}");
    assert!(requests.get("t-1").is_none(), "the request is forgotten");
    settle(&rt);
    assert!(server.wait_closed(1), "and its connection closed");
}

#[test]
fn the_overall_deadline_spans_redirects_and_is_not_restarted_per_hop() {
    // Each hop answers after 450 ms (within the 1 s first-response limit); three hops need 1.35 s,
    // more than the 1.2 s overall limit, so the third hop times out.
    let limits = Timeouts { connect: Duration::from_secs(5), first_response: Duration::from_secs(1), idle: Duration::from_secs(1), overall: Duration::from_millis(1200) };
    let port = Arc::new(Mutex::new(0u16));
    let p = port.clone();
    let server = Server::start(move |seen| {
        let next = match seen.path.as_str() { "/v1/a" => Some("/v1/b"), "/v1/b" => Some("/v1/c"), _ => None };
        let delay = Duration::from_millis(450);
        match next {
            Some(path) => Reply::DelayThen(delay, Box::new(Reply::Redirect { status: 307, location: format!("http://127.0.0.1:{}{path}", *p.lock().unwrap()) })),
            None => Reply::DelayThen(delay, Box::new(ok("{}"))),
        }
    });
    *port.lock().unwrap() = server.port;
    let started = Instant::now();
    let result = runtime().block_on(send(&test_client(limits.connect), &policy("openai", &[&server]), Some("k"), post(server.url("/v1/a"), "{}"), &Cancel::default(), &limits));
    let took = started.elapsed();
    assert_eq!(result.unwrap_err(), Failure::Timeout);
    assert!(took < Duration::from_millis(1600), "{took:?}");
}

#[test]
fn cancelling_while_streaming_is_still_immediate_under_an_overall_deadline() {
    let limits = Timeouts { connect: Duration::from_secs(5), first_response: Duration::from_secs(5), idle: Duration::from_secs(5), overall: Duration::from_secs(30) };
    let server = Server::start(|_| Reply::HeadThenStall { first: b"data: one\n\n".to_vec() });
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let requests = Arc::new(Requests::default());
    rt.block_on(requests.start("c-1", &test_client(limits.connect), &policy("openai", &[&server]), fake(&[("openai", "k")]), post(server.url("/v1/x"), "{}"), &limits)).unwrap();
    assert_eq!(rt.block_on(requests.read("c-1", limits.idle)).unwrap(), b"data: one\n\n");
    let canceller = requests.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        assert_eq!(canceller.cancel("c-1"), Cancelled::Running);
    });
    let started = Instant::now();
    assert_eq!(rt.block_on(requests.read("c-1", limits.idle)).unwrap_err(), Failure::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(300)).await });
    assert!(server.wait_closed(1));
}

/// A cancel that arrives while its request is registering is never lost (review finding 1). The
/// test hook pauses `register` between its early-cancel check and its insert, the moment the race
/// needs, and cancels from another thread meanwhile. Before the fix that cancel found the request
/// neither running nor noted in time: it was noted, the request was registered anyway and ran.
/// Now the cancel waits for the registration and then cancels the running request.
#[test]
fn a_cancel_arriving_while_a_request_registers_is_never_lost() {
    let requests = Arc::new(Requests::default());
    let (sender, outcome) = std::sync::mpsc::channel::<Cancelled>();
    let sender = Mutex::new(sender);
    let canceller = Arc::downgrade(&requests);
    *requests.between_check_and_insert.lock().unwrap() = Some(Box::new(move || {
        let (canceller, sender) = (canceller.clone(), sender.lock().unwrap().clone());
        std::thread::spawn(move || {
            if let Some(requests) = canceller.upgrade() {
                let _ = sender.send(requests.cancel("racing-id"));
            }
        });
        // Far longer than the cancel needs when nothing makes it wait.
        std::thread::sleep(Duration::from_millis(300));
    }));
    let registered = requests.register("racing-id", FAST.overall);
    let cancelled = outcome.recv_timeout(Duration::from_secs(10)).expect("the cancel finished");
    *requests.between_check_and_insert.lock().unwrap() = None;
    match registered {
        Ok(entry) => {
            assert_eq!(cancelled, Cancelled::Running, "the cancel found the request registered");
            assert!(entry.cancel.is_cancelled(), "the registered request was cancelled, not left running");
        }
        Err(Failure::Cancelled) => assert_eq!(cancelled, Cancelled::Noted),
        Err(other) => panic!("unexpected: {other:?}"),
    }
    assert!(requests.get("racing-id").is_none(), "nothing is left registered");
    // The request itself is refused before anything is sent: a start that registers now and then
    // finds the cancel already noted fails with Cancelled and leaves nothing behind.
    assert_eq!(requests.cancel("racing-id-2"), Cancelled::Noted);
    assert!(matches!(requests.register("racing-id-2", FAST.overall), Err(Failure::Cancelled)));
    assert_eq!(requests.live_count(), 0);
}

#[test]
fn early_cancel_capacity_is_explicit() {
    let requests = Requests::default();
    for n in 0..EARLY_CANCEL_LIMIT {
        assert_eq!(requests.cancel(&format!("early-{n}")), Cancelled::Noted);
    }
    assert_eq!(requests.cancel("one-too-many"), Cancelled::NotNoted, "a full list is reported, not hidden");
    assert_eq!(requests.cancel("early-7"), Cancelled::Noted, "an id already noted stays noted");
    assert_eq!(requests.cancel("not valid!"), Cancelled::InvalidId);
    // A noted id is refused when it starts; the one that couldn't be noted isn't.
    assert!(matches!(requests.register("early-7", FAST.overall), Err(Failure::Cancelled)));
    assert!(requests.register("one-too-many", FAST.overall).is_ok());
    assert_eq!(requests.cancel("one-too-many"), Cancelled::Running, "a running request can always be cancelled");
    // Old notes expire, making room again.
    requests.sweep_at(Instant::now() + Duration::from_secs(301));
    assert_eq!(requests.cancel("after-expiry"), Cancelled::Noted);
}

#[test]
fn only_a_few_device_sign_ins_can_wait_at_once() {
    let server = Server::start(|_| ok("{\"device_code\":\"d\",\"user_code\":\"U\",\"interval\":5,\"expires_in\":900}"));
    let rt = runtime();
    let client = test_client(FAST.connect);
    let flows = DeviceFlows::default();
    let mut started = Vec::new();
    for _ in 0..MAX_DEVICE_FLOWS {
        started.push(rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.abc")).unwrap());
    }
    let asked = server.connections();
    assert_eq!(rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.abc")).unwrap_err(), TOO_MANY_FLOWS);
    assert_eq!(server.connections(), asked, "GitHub isn't asked for one over the limit");
    cancel_flow(&flows, &started[0].id);
    assert!(rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.abc")).is_ok(), "cancelling one makes room");
}

#[test]
fn read_json_stops_at_its_limit() {
    let small = Server::start(|_| ok("{\"a\":1}"));
    let large = Server::start(|_| Reply::Chunks((0..40).map(|_| (Duration::ZERO, vec![b' '; 64 * 1024])).collect()));
    let rt = runtime();
    let client = test_client(FAST.connect);
    let response = rt.block_on(client.get(small.url("/")).send()).unwrap();
    assert_eq!(rt.block_on(read_json(response)), serde_json::json!({"a": 1}));
    let response = rt.block_on(client.get(large.url("/")).send()).unwrap();
    assert_eq!(rt.block_on(read_json(response)), serde_json::Value::Null, "2.5 MiB is over the 1 MiB limit");
}

#[test]
fn device_flow_errors_are_fixed_messages_without_githubs_text() {
    let secret = marker("STILLTEST-DESC");
    let rt = runtime();
    let client = test_client(FAST.connect);
    // Starting: known codes get our own words; GitHub's description and unknown codes never appear.
    for (code, expected) in [
        ("incorrect_client_credentials", "GitHub didn't recognise that Client ID. Check it in Settings → Projects."),
        ("device_flow_disabled", "Device Flow isn't enabled for that GitHub app. Turn it on in the app's settings on GitHub."),
        ("unknown_code_STILLTEST", "GitHub didn't start the sign-in (400). Check the Client ID and that Device Flow is enabled on the app."),
    ] {
        let s = secret.clone();
        let server = Server::start(move |_| Reply::Ok { status: 400, headers: vec![("content-type", "application/json".into())], body: format!("{{\"error\":\"{code}\",\"error_description\":\"token {s} https://github.com/x?code={s}\"}}").into_bytes() });
        let message = rt.block_on(device_start_with(&client, &endpoints(&server), &DeviceFlows::default(), "Iv1.abc")).unwrap_err();
        assert_eq!(message, expected);
        assert!(!message.contains(&secret) && !message.contains("STILLTEST") && !message.contains("https://"), "{message}");
    }
    // Polling: the same, for an approved-or-not sign-in.
    for (code, expected) in [
        ("incorrect_device_code", "GitHub didn't recognise this sign-in. Start again."),
        ("incorrect_client_credentials", "GitHub didn't recognise that Client ID. Check it in Settings → Projects."),
        ("unsupported_grant_type", "GitHub refused the sign-in request. Start again."),
        ("unknown_code_STILLTEST", "GitHub couldn't complete the sign-in (400). Start again."),
    ] {
        let s = secret.clone();
        let server = Server::start(move |seen| {
            if seen.path == "/device" {
                ok("{\"device_code\":\"d\",\"user_code\":\"U\",\"interval\":5,\"expires_in\":900}")
            } else {
                Reply::Ok { status: 400, headers: vec![("content-type", "application/json".into())], body: format!("{{\"error\":\"{code}\",\"error_description\":\"{s}\"}}").into_bytes() }
            }
        });
        let flows = DeviceFlows::default();
        let start = rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.abc")).unwrap();
        let stored: Stored = Default::default();
        let message = rt.block_on(device_poll_with(&client, &endpoints(&server), &flows, &start.id, recording_store(&stored))).unwrap_err();
        assert_eq!(message, expected);
        assert!(!message.contains(&secret) && !message.contains("STILLTEST"), "{message}");
        assert!(stored.lock().unwrap().is_none());
        assert!(flows.0.lock().unwrap().is_empty(), "a failed sign-in is forgotten");
    }
    // The states the page handles itself are unchanged.
    let server = Server::start(|seen| if seen.path == "/device" { ok("{\"device_code\":\"d\",\"user_code\":\"U\",\"interval\":5}") } else { ok("{\"error\":\"authorization_pending\",\"error_description\":\"wait\"}") });
    let flows = DeviceFlows::default();
    let start = rt.block_on(device_start_with(&client, &endpoints(&server), &flows, "Iv1.abc")).unwrap();
    let stored: Stored = Default::default();
    assert_eq!(rt.block_on(device_poll_with(&client, &endpoints(&server), &flows, &start.id, recording_store(&stored))).unwrap().state, "pending");
}
