//! Step 9: AI provider requests go through Rust, so saved keys never reach the page.
//!
//! The page keeps its provider logic (the Anthropic SDK, stream parsing, tool loops, messages) and
//! hands each request here through a `fetch`-shaped wrapper. Rust decides everything that matters:
//!
//! - **Where:** each provider has a fixed list of host names (`ai_http_policy.json`): HTTPS on the
//!   default port only, no IP addresses, no `localhost`, no user name in the address. `github-api`
//!   is further limited to the few GitHub operations Still uses.
//! - **What:** `GET` or `POST`, and only the headers listed for that provider. Anything else the page
//!   sends, every credential header included, is dropped; Rust adds the saved key itself.
//! - **Redirects:** never followed automatically. Each `Location` must pass the same checks for the
//!   same provider before anything is sent to it, at most 3 hops; otherwise the request fails and
//!   neither the key nor the body goes anywhere else.
//! - **Time:** connect 15 s, first response 60 s, then at most 120 s between body chunks.
//! - **Cancellation:** at any point (connecting, waiting for headers, between redirects, streaming).
//!
//! The body is pulled by the page one chunk at a time (`ai_fetch_read`), so it only gets what it
//! reads. Errors are fixed sentences: never a key, a header, a body or an address.

use crate::workspace::Result;
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE, LOCATION},
    Method, Url,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// At most this many redirects are followed (each one checked first).
const MAX_REDIRECTS: usize = 3;
/// Request bodies larger than this are refused.
const MAX_BODY: usize = 32 * 1024 * 1024;
/// Header values longer than this are refused.
const MAX_HEADER_VALUE: usize = 512;

// ---- Policy ------------------------------------------------------------------------------------

const POLICY_JSON: &str = include_str!("ai_http_policy.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyFile {
    /// Notes for people reading the file.
    #[serde(default, rename = "comment")]
    _comment: Option<String>,
    providers: HashMap<String, Spec>,
}

/// Every policy struct rejects unknown fields: a misspelt field (say "operation" for "operations")
/// makes the whole file invalid, so every provider is refused, instead of silently dropping a rule.
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Spec {
    hosts: Vec<String>,
    headers: Vec<String>,
    key: String,
    key_required: bool,
    #[serde(default)]
    operations: Option<Vec<Operation>>,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Operation {
    method: String,
    path: Vec<String>,
    query: HashMap<String, QueryRule>,
}

#[derive(Deserialize, Clone)]
#[serde(untagged)]
enum QueryRule {
    /// One of these exact values.
    Values(Vec<String>),
    /// "number": 1 to 100.
    Kind(String),
}

/// Parses a policy file. Err for anything malformed, unknown fields included.
fn parse_policy(text: &str) -> std::result::Result<HashMap<String, Spec>, ()> {
    serde_json::from_str::<PolicyFile>(text).map(|file| file.providers).map_err(|_| ())
}

/// The built-in policy; empty (every provider refused) if it doesn't parse.
fn specs() -> &'static HashMap<String, Spec> {
    static SPECS: OnceLock<HashMap<String, Spec>> = OnceLock::new();
    SPECS.get_or_init(|| parse_policy(POLICY_JSON).unwrap_or_default())
}

/// Where and how one provider's requests may go.
#[derive(Clone)]
pub(crate) struct Policy {
    spec: Spec,
    /// Tests only: plain-HTTP `(host, port)` pairs (IP addresses included) used instead of the
    /// HTTPS rules. The field doesn't exist outside test builds.
    #[cfg(test)]
    test_hosts: Option<Vec<(String, u16)>>,
}

/// Where a provider's credential comes from (Step 9). Each provider has exactly one source and
/// never falls back to another: GitHub Models uses the "github" key saved in Settings → AI; the
/// pull-request API uses only the GitHub account git is signed in to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum KeySource {
    /// An entry in Still's own keychain service (ai.rs).
    Keychain(String),
    /// The token git's credential helper keeps for github.com (git.rs).
    GitAccount,
}

/// Reads credentials; tests supply a stand-in so no real store is ever touched.
pub(crate) trait Credentials: Send + Sync {
    fn read(&self, source: &KeySource) -> std::result::Result<Option<Zeroizing<String>>, Failure>;
}

/// The real stores.
pub(crate) struct SystemCredentials;

impl Credentials for SystemCredentials {
    fn read(&self, source: &KeySource) -> std::result::Result<Option<Zeroizing<String>>, Failure> {
        match source {
            KeySource::Keychain(entry) => crate::ai::stored_key(entry).map_err(|_| Failure::KeyUnreadable),
            KeySource::GitAccount => crate::git::github_account_token().map_err(|_| Failure::AccountUnreadable),
        }
    }
}

impl Policy {
    /// The fixed policy for a provider id; anything not in the list (Ollama included) is refused.
    pub(crate) fn for_provider(provider: &str) -> std::result::Result<Policy, Failure> {
        specs()
            .get(provider)
            .cloned()
            .map(|spec| Policy {
                spec,
                #[cfg(test)]
                test_hosts: None,
            })
            .ok_or(Failure::BadRequest("that provider isn't one Still sends keys to"))
    }

    /// Where this provider's credential comes from: "github-account" is git's signed-in account,
    /// anything else an entry in Still's keychain.
    pub(crate) fn key_source(&self) -> KeySource {
        if self.spec.key == "github-account" {
            KeySource::GitAccount
        } else {
            KeySource::Keychain(self.spec.key.clone())
        }
    }

    /// Checks an address (the first one, and every redirect) for this provider and method.
    fn check_url(&self, method: &Method, url: &Url) -> std::result::Result<(), &'static str> {
        if !url.username().is_empty() || url.password().is_some() {
            return Err("addresses with a user name aren't allowed");
        }
        #[cfg(test)]
        let tested = match &self.test_hosts {
            Some(allowed) => {
                if url.scheme() != "http" {
                    return Err("only the test servers are allowed");
                }
                let host = url.host_str().unwrap_or_default().trim_end_matches('.').to_ascii_lowercase();
                if host == "localhost" || host.ends_with(".localhost") {
                    return Err("local addresses aren't allowed");
                }
                let port = url.port_or_known_default().unwrap_or(0);
                if !allowed.iter().any(|(name, number)| name == &host && *number == port) {
                    return Err("that host isn't on this provider's list");
                }
                true
            }
            None => false,
        };
        #[cfg(not(test))]
        let tested = false;
        if !tested {
            if url.scheme() != "https" {
                return Err("only HTTPS addresses are allowed");
            }
            let host = match url.host() {
                Some(url::Host::Domain(name)) => name.trim_end_matches('.').to_ascii_lowercase(),
                Some(_) => return Err("IP addresses aren't allowed"),
                None => return Err("the address has no host"),
            };
            if host == "localhost" || host.ends_with(".localhost") {
                return Err("local addresses aren't allowed");
            }
            if !self.spec.hosts.iter().any(|allowed| allowed == &host) {
                return Err("that host isn't on this provider's list");
            }
            if url.port().is_some() {
                return Err("only the standard HTTPS port is allowed");
            }
        }
        if method != Method::GET && method != Method::POST {
            return Err("only GET and POST are allowed");
        }
        if let Some(operations) = &self.spec.operations {
            if !operations.iter().any(|operation| operation_matches(operation, method, url)) {
                return Err("that GitHub operation isn't one Still uses");
            }
        }
        Ok(())
    }

    /// Keeps only this provider's listed headers (credentials are never listed), with plain values.
    fn filter_headers(&self, given: &[(String, String)]) -> std::result::Result<HeaderMap, Failure> {
        let mut headers = HeaderMap::new();
        for (name, value) in given {
            let name = name.trim().to_ascii_lowercase();
            if !self.spec.headers.iter().any(|allowed| allowed == &name) {
                continue;
            }
            if value.len() > MAX_HEADER_VALUE || !value.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
                return Err(Failure::BadRequest("a header value isn't allowed"));
            }
            let (Ok(name), Ok(value)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(value)) else {
                return Err(Failure::BadRequest("a header isn't allowed"));
            };
            headers.insert(name, value);
        }
        Ok(headers)
    }
}

fn segment_matches(template: &str, segment: &str) -> bool {
    match template {
        "{owner}" | "{repo}" => {
            !segment.is_empty() && segment.len() <= 100 && segment != "." && segment != ".." && segment.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        }
        "{number}" => !segment.is_empty() && segment.len() <= 12 && segment.bytes().all(|byte| byte.is_ascii_digit()),
        literal => literal == segment,
    }
}

fn operation_matches(operation: &Operation, method: &Method, url: &Url) -> bool {
    if operation.method != method.as_str() {
        return false;
    }
    let segments: Vec<&str> = match url.path_segments() {
        Some(segments) => segments.collect(),
        None => return false,
    };
    if segments.len() != operation.path.len() || !operation.path.iter().zip(&segments).all(|(template, segment)| segment_matches(template, segment)) {
        return false;
    }
    let mut seen = Vec::new();
    for (name, value) in url.query_pairs() {
        if seen.contains(&name) {
            return false;
        }
        let ok = match operation.query.get(name.as_ref()) {
            Some(QueryRule::Values(values)) => values.iter().any(|allowed| allowed == value.as_ref()),
            Some(QueryRule::Kind(kind)) if kind == "number" => value.len() <= 3 && value.bytes().all(|byte| byte.is_ascii_digit()) && value.parse::<u32>().is_ok_and(|number| (1..=100).contains(&number)),
            _ => false,
        };
        if !ok {
            return false;
        }
        seen.push(name);
    }
    true
}

// ---- Failures (fixed sentences only) ----------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Failure {
    NotAllowed(&'static str),
    RedirectRefused,
    TooManyRedirects,
    NoKey,
    KeyUnreadable,
    AccountUnreadable,
    Timeout,
    Cancelled,
    Network(&'static str),
    BadRequest(&'static str),
}

/// What the page sees for a cancelled request; it turns this into an `AbortError`.
pub(crate) const CANCELLED: &str = "STILL_REQUEST_CANCELLED";

impl Failure {
    fn message(&self) -> String {
        match self {
            Failure::NotAllowed(reason) => format!("Still didn't send this request: {reason}."),
            Failure::RedirectRefused => "The provider redirected the request to an address outside its allowed list, so Still stopped it. Nothing was sent there.".into(),
            Failure::TooManyRedirects => "The provider redirected the request too many times, so Still stopped it.".into(),
            Failure::NoKey => "No key is saved for this provider. Add one in Settings → AI.".into(),
            Failure::KeyUnreadable => "The saved key couldn't be read from the system keychain.".into(),
            Failure::AccountUnreadable => "Couldn't ask git for the signed-in GitHub account.".into(),
            Failure::Timeout => "The provider didn't answer in time.".into(),
            Failure::Cancelled => CANCELLED.into(),
            Failure::Network(what) => format!("Couldn't reach the provider ({what})."),
            Failure::BadRequest(reason) => format!("Still didn't send this request: {reason}."),
        }
    }
}

/// A transport error as a fixed phrase: never the error's own text, which can contain an address.
fn network(error: &reqwest::Error) -> Failure {
    if error.is_timeout() {
        Failure::Timeout
    } else if error.is_connect() {
        Failure::Network("the connection failed")
    } else if error.is_body() || error.is_decode() {
        Failure::Network("the answer was cut off")
    } else {
        Failure::Network("the request failed")
    }
}

// ---- Cancellation and timeouts ----------------------------------------------------------------

#[derive(Clone, Default)]
pub(crate) struct Cancel(Arc<CancelInner>);

#[derive(Default)]
struct CancelInner {
    flag: AtomicBool,
    notify: tokio::sync::Notify,
}

impl Cancel {
    pub(crate) fn cancel(&self) {
        self.0.flag.store(true, Ordering::SeqCst);
        self.0.notify.notify_waiters();
    }

    fn is_cancelled(&self) -> bool {
        self.0.flag.load(Ordering::SeqCst)
    }

    /// Resolves once cancelled. A `Notified` future receives `notify_waiters` from the moment it is
    /// created, so a cancel between the check and the await isn't missed.
    async fn cancelled(&self) {
        let notified = self.0.notify.notified();
        if self.is_cancelled() {
            return;
        }
        notified.await;
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Timeouts {
    pub(crate) connect: Duration,
    /// Per hop, for the status and headers.
    pub(crate) first_response: Duration,
    /// Between body chunks.
    pub(crate) idle: Duration,
    /// For the whole request, from the start to the last byte of the body: credential, every
    /// redirect and every chunk count against it; it is never restarted.
    pub(crate) overall: Duration,
}

/// Overall: 15 minutes. Long streamed replies (large outputs, extended thinking) can take several
/// minutes; 15 is well beyond those while still ending a response that trickles forever.
pub(crate) const TIMEOUTS: Timeouts = Timeouts { connect: Duration::from_secs(15), first_response: Duration::from_secs(60), idle: Duration::from_secs(120), overall: Duration::from_secs(15 * 60) };

/// The shorter of `limit` and the time left before `deadline` (zero once it has passed).
fn within(limit: Duration, deadline: Instant) -> Duration {
    limit.min(deadline.saturating_duration_since(Instant::now()))
}

/// The one client for provider requests: no automatic redirects, HTTPS only, no cookies, no Referer.
fn client() -> std::result::Result<&'static reqwest::Client, Failure> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).https_only(true).referer(false).connect_timeout(TIMEOUTS.connect).user_agent(concat!("Still/", env!("CARGO_PKG_VERSION"))).build().ok())
        .as_ref()
        .ok_or(Failure::Network("the HTTP client couldn't start"))
}

// ---- Sending ----------------------------------------------------------------------------------

/// One request as the page asked for it. Nothing in it is trusted.
pub(crate) struct Outgoing {
    pub(crate) method: String,
    pub(crate) url: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Option<String>,
}

/// A request that has passed every check (method, address, operation, body, headers). Only a
/// prepared request makes Still read a credential.
pub(crate) struct Prepared {
    method: Method,
    url: Url,
    headers: HeaderMap,
    body: Option<String>,
}

/// Checks everything about a request without touching any credential store.
pub(crate) fn prepare(policy: &Policy, outgoing: Outgoing) -> std::result::Result<Prepared, Failure> {
    let method = Method::from_bytes(outgoing.method.trim().to_ascii_uppercase().as_bytes()).map_err(|_| Failure::BadRequest("that method isn't allowed"))?;
    let mut url = Url::parse(outgoing.url.trim()).map_err(|_| Failure::BadRequest("the address isn't valid"))?;
    url.set_fragment(None);
    let body = outgoing.body;
    if body.as_ref().is_some_and(|text| text.len() > MAX_BODY) {
        return Err(Failure::BadRequest("the request is too large"));
    }
    if method == Method::GET && body.is_some() {
        return Err(Failure::BadRequest("a GET request can't carry a body"));
    }
    policy.check_url(&method, &url).map_err(Failure::NotAllowed)?;
    let headers = policy.filter_headers(&outgoing.headers)?;
    Ok(Prepared { method, url, headers, body })
}

/// Reads the one credential this provider uses (never another one), off the async threads.
pub(crate) async fn read_credential(policy: &Policy, credentials: Arc<dyn Credentials>) -> std::result::Result<Option<Zeroizing<String>>, Failure> {
    let source = policy.key_source();
    tokio::task::spawn_blocking(move || credentials.read(&source)).await.map_err(|_| Failure::KeyUnreadable)?
}

/// Validates, adds the key and sends (tests and callers that already hold the key).
#[cfg(test)]
pub(crate) async fn send(client: &reqwest::Client, policy: &Policy, key: Option<&str>, outgoing: Outgoing, cancel: &Cancel, timeouts: &Timeouts) -> std::result::Result<reqwest::Response, Failure> {
    let prepared = prepare(policy, outgoing)?;
    send_prepared(client, policy, key, prepared, cancel, timeouts, Instant::now() + timeouts.overall).await
}

/// Adds the key and sends a prepared request, following only allowed redirects. The key is added
/// fresh on each allowed hop; a refused redirect is never contacted, so it gets neither key nor body.
pub(crate) async fn send_prepared(client: &reqwest::Client, policy: &Policy, key: Option<&str>, prepared: Prepared, cancel: &Cancel, timeouts: &Timeouts, deadline: Instant) -> std::result::Result<reqwest::Response, Failure> {
    let Prepared { mut method, mut url, headers, mut body } = prepared;
    if policy.spec.key_required && key.is_none() {
        return Err(Failure::NoKey);
    }
    let credential = match key {
        Some(key) => {
            // The header text is wiped; the HTTP library's own copies can't be.
            let text = Zeroizing::new(format!("Bearer {key}"));
            let mut value = HeaderValue::from_str(&text).map_err(|_| Failure::BadRequest("the saved key has characters that can't be sent"))?;
            value.set_sensitive(true);
            Some(value)
        }
        None => None,
    };
    for hop in 0..=MAX_REDIRECTS {
        if cancel.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        let mut hop_headers = headers.clone();
        if let Some(value) = &credential {
            hop_headers.insert(AUTHORIZATION, value.clone());
        }
        if body.is_none() {
            hop_headers.remove(CONTENT_TYPE);
        }
        let mut request = client.request(method.clone(), url.clone()).headers(hop_headers);
        if let Some(text) = &body {
            request = request.body(text.clone());
        }
        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Failure::Cancelled),
            answer = tokio::time::timeout(within(timeouts.first_response, deadline), request.send()) => match answer {
                Err(_) => return Err(Failure::Timeout),
                Ok(Err(error)) => return Err(network(&error)),
                Ok(Ok(response)) => response,
            },
        };
        let status = response.status().as_u16();
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let Some(location) = response.headers().get(LOCATION).and_then(|value| value.to_str().ok()).map(str::to_owned) else {
            return Ok(response);
        };
        drop(response);
        if hop == MAX_REDIRECTS {
            return Err(Failure::TooManyRedirects);
        }
        let mut next = url.join(&location).map_err(|_| Failure::RedirectRefused)?;
        next.set_fragment(None);
        // As browsers do: 303 always becomes GET; 301 and 302 turn a POST into a GET.
        let next_method = if status == 303 || (matches!(status, 301 | 302) && method == Method::POST) { Method::GET } else { method.clone() };
        policy.check_url(&next_method, &next).map_err(|_| Failure::RedirectRefused)?;
        if next_method == Method::GET {
            body = None;
        }
        method = next_method;
        url = next;
    }
    Err(Failure::TooManyRedirects)
}

/// The next chunk of a body, or None at the end; Timeout after `idle` without one, or at `deadline`.
pub(crate) async fn next_chunk(response: &mut reqwest::Response, cancel: &Cancel, idle: Duration, deadline: Instant) -> std::result::Result<Option<Vec<u8>>, Failure> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(Failure::Cancelled),
        chunk = tokio::time::timeout(within(idle, deadline), response.chunk()) => match chunk {
            Err(_) => Err(Failure::Timeout),
            Ok(Err(error)) => Err(network(&error)),
            Ok(Ok(chunk)) => Ok(chunk.map(|bytes| bytes.to_vec())),
        },
    }
}

/// Status and headers for the page, minus cookies and authentication challenges.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Head {
    status: u16,
    status_text: String,
    headers: Vec<(String, String)>,
}

fn head(response: &reqwest::Response) -> Head {
    let headers = response
        .headers()
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "set-cookie" | "set-cookie2" | "www-authenticate" | "proxy-authenticate"))
        .filter_map(|(name, value)| value.to_str().ok().map(|value| (name.as_str().to_owned(), value.to_owned())))
        .collect();
    Head { status: response.status().as_u16(), status_text: response.status().canonical_reason().unwrap_or("").to_owned(), headers }
}

// ---- Requests in flight -----------------------------------------------------------------------

struct Live {
    cancel: Cancel,
    response: tokio::sync::Mutex<Option<reqwest::Response>>,
    /// When the request started or its body was last read.
    used: Mutex<Instant>,
    /// The end of the request's overall time (Timeouts::overall from its start).
    deadline: Instant,
}

/// At most this many cancels for requests that haven't started yet are remembered.
const EARLY_CANCEL_LIMIT: usize = 1000;

/// What a cancel did.
#[derive(Debug, PartialEq)]
enum Cancelled {
    /// The request was running and is now cancelled.
    Running,
    /// It hasn't started; it will be refused when it does.
    Noted,
    /// It hasn't started and too many such cancels are waiting, so this one couldn't be noted.
    NotNoted,
    /// Not a valid id: no request can have it.
    InvalidId,
}

/// A request whose body hasn't been read for this long is treated as abandoned and cancelled.
/// Longer than the 120-second idle limit, so a request that is being read is never cut off here.
const ABANDONED_AFTER: Duration = Duration::from_secs(300);
/// How often the background sweep looks for abandoned requests.
const SWEEP_EVERY: Duration = Duration::from_secs(60);

/// Requests in flight, by the id the page chose. A cancel that arrives before its request starts
/// is remembered briefly, so that request is refused when it does start.
///
/// Lock order: `live`, then `early`. `register` and `cancel` hold `live` while they look at
/// `early`, so a cancel is either noted before the start checks for it or finds the request
/// registered; it can't fall between the two.
#[derive(Default)]
pub struct Requests {
    live: Mutex<HashMap<String, Arc<Live>>>,
    early: Mutex<HashMap<String, Instant>>,
    /// Tests only: runs inside `register`, between the early-cancel check and the insert.
    #[cfg(test)]
    between_check_and_insert: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

impl Requests {
    /// Registers `id` before any network activity. Err if it was already cancelled or is in use.
    fn register(&self, id: &str, overall: Duration) -> std::result::Result<Arc<Live>, Failure> {
        if !valid_id(id) {
            return Err(Failure::BadRequest("the request id isn't valid"));
        }
        let now = Instant::now();
        self.sweep_at(now);
        let mut live = self.live.lock().map_err(|_| Failure::Network("internal state"))?;
        if let Ok(mut early) = self.early.lock() {
            early.retain(|_, when| now.duration_since(*when) < Duration::from_secs(300));
            if early.remove(id).is_some() {
                return Err(Failure::Cancelled);
            }
        }
        #[cfg(test)]
        if let Some(hook) = self.between_check_and_insert.lock().ok().as_ref().and_then(|hook| hook.as_ref()) {
            hook();
        }
        if live.contains_key(id) {
            return Err(Failure::BadRequest("that request id is already in use"));
        }
        let entry = Arc::new(Live { cancel: Cancel::default(), response: tokio::sync::Mutex::new(None), used: Mutex::new(now), deadline: now + overall });
        live.insert(id.to_owned(), entry.clone());
        Ok(entry)
    }

    fn get(&self, id: &str) -> Option<Arc<Live>> {
        self.live.lock().ok()?.get(id).cloned()
    }

    /// Cancels and forgets requests nobody has read for ABANDONED_AFTER (as of `now`), and old
    /// early-cancel notes. Run on every new request and by the background sweep.
    fn sweep_at(&self, now: Instant) {
        if let Ok(mut early) = self.early.lock() {
            early.retain(|_, when| now.saturating_duration_since(*when) < Duration::from_secs(300));
        }
        if let Ok(mut live) = self.live.lock() {
            live.retain(|_, entry| {
                let used = entry.used.lock().map(|used| *used).unwrap_or(now);
                let keep = now.saturating_duration_since(used) < ABANDONED_AFTER && now < entry.deadline;
                if !keep {
                    entry.cancel.cancel();
                }
                keep
            });
        }
    }

    #[cfg(test)]
    fn live_count(&self) -> usize {
        self.live.lock().map(|live| live.len()).unwrap_or(0)
    }

    /// Forgets `entry`, if it is still the one registered under `id`. A newer request that reused
    /// the id after this one was cancelled is left alone.
    fn forget(&self, id: &str, entry: &Arc<Live>) {
        if let Ok(mut live) = self.live.lock() {
            if live.get(id).is_some_and(|current| Arc::ptr_eq(current, entry)) {
                live.remove(id);
            }
        }
    }

    /// Cancels `id` wherever it is: starting, redirecting or streaming; or notes it for a start that
    /// hasn't arrived yet (unless too many are noted already, which is reported, not hidden).
    fn cancel(&self, id: &str) -> Cancelled {
        if !valid_id(id) {
            return Cancelled::InvalidId;
        }
        // `live` stays locked until the cancel is noted (see the lock order on `Requests`).
        let mut live = self.live.lock().ok();
        if let Some(entry) = live.as_mut().and_then(|live| live.remove(id)) {
            entry.cancel.cancel();
            return Cancelled::Running;
        }
        let Ok(mut early) = self.early.lock() else { return Cancelled::NotNoted };
        let now = Instant::now();
        early.retain(|_, when| now.saturating_duration_since(*when) < Duration::from_secs(300));
        if early.len() < EARLY_CANCEL_LIMIT || early.contains_key(id) {
            early.insert(id.to_owned(), now);
            Cancelled::Noted
        } else {
            Cancelled::NotNoted
        }
    }

    pub fn cancel_all(&self) {
        if let Ok(mut live) = self.live.lock() {
            for (_, entry) in live.drain() {
                entry.cancel.cancel();
            }
        }
    }

    /// Starts a request: registers it (so a cancel works from here on), checks it, then reads its
    /// one credential, sends it and keeps the response for `read`. An invalid request never reads
    /// a credential.
    async fn start(&self, id: &str, client: &reqwest::Client, policy: &Policy, credentials: Arc<dyn Credentials>, outgoing: Outgoing, timeouts: &Timeouts) -> std::result::Result<Head, Failure> {
        let entry = self.register(id, timeouts.overall)?;
        let result = async {
            let prepared = prepare(policy, outgoing)?;
            let key = tokio::select! {
                biased;
                _ = entry.cancel.cancelled() => return Err(Failure::Cancelled),
                key = tokio::time::timeout(within(timeouts.overall, entry.deadline), read_credential(policy, credentials)) => key.map_err(|_| Failure::Timeout)??,
            };
            send_prepared(client, policy, key.as_deref().map(String::as_str), prepared, &entry.cancel, timeouts, entry.deadline).await
        }
        .await;
        match result {
            Ok(response) => {
                if entry.cancel.is_cancelled() {
                    self.forget(id, &entry);
                    return Err(Failure::Cancelled);
                }
                let head = head(&response);
                *entry.response.lock().await = Some(response);
                if let Ok(mut used) = entry.used.lock() {
                    *used = Instant::now();
                }
                Ok(head)
            }
            Err(failure) => {
                self.forget(id, &entry);
                Err(failure)
            }
        }
    }

    /// The next chunk of `id`'s body; an empty one at the end (the request is then forgotten).
    async fn read(&self, id: &str, idle: Duration) -> std::result::Result<Vec<u8>, Failure> {
        let Some(entry) = self.get(id) else {
            return Err(Failure::Cancelled);
        };
        if let Ok(mut used) = entry.used.lock() {
            *used = Instant::now();
        }
        let mut slot = entry.response.lock().await;
        let Some(response) = slot.as_mut() else {
            return Err(Failure::Cancelled);
        };
        match next_chunk(response, &entry.cancel, idle, entry.deadline).await {
            Ok(Some(chunk)) => {
                if let Ok(mut used) = entry.used.lock() {
                    *used = Instant::now();
                }
                Ok(chunk)
            }
            Ok(None) => {
                *slot = None;
                drop(slot);
                self.forget(id, &entry);
                Ok(Vec::new())
            }
            Err(failure) => {
                *slot = None;
                drop(slot);
                self.forget(id, &entry);
                Err(failure)
            }
        }
    }
}

/// Only Still's own main window may make provider requests or use the key commands.
pub(crate) fn main_window_only(webview: &tauri::Webview) -> Result<()> {
    main_window_label(webview.label())
}

fn main_window_label(label: &str) -> Result<()> {
    if label == "main" {
        Ok(())
    } else {
        Err("Only Still's main window can do this.".into())
    }
}

/// Sweeps abandoned requests every minute, so they are cleaned up even when no new request starts.
pub fn start_sweeper(app: &tauri::AppHandle) {
    use tauri::Manager;
    let app = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(SWEEP_EVERY);
        match app.try_state::<Requests>() {
            Some(requests) => requests.sweep_at(Instant::now()),
            None => return,
        }
    });
}

// ---- Commands ---------------------------------------------------------------------------------

/// Sends a provider request (see the module comment) and returns its status and headers.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn ai_fetch_start(webview: tauri::Webview, requests: tauri::State<'_, Requests>, id: String, provider: String, method: String, url: String, headers: Vec<(String, String)>, body: Option<String>) -> Result<Head> {
    main_window_only(&webview)?;
    let policy = Policy::for_provider(&provider).map_err(|failure| failure.message())?;
    let client = client().map_err(|failure| failure.message())?;
    requests.start(&id, client, &policy, Arc::new(SystemCredentials), Outgoing { method, url, headers, body }, &TIMEOUTS).await.map_err(|failure| failure.message())
}

/// The next chunk of a response body, as raw bytes; empty at the end.
#[tauri::command]
pub async fn ai_fetch_read(webview: tauri::Webview, requests: tauri::State<'_, Requests>, id: String) -> Result<tauri::ipc::Response> {
    main_window_only(&webview)?;
    requests.read(&id, TIMEOUTS.idle).await.map(tauri::ipc::Response::new).map_err(|failure| failure.message())
}

/// Cancels a request at whatever stage it is in.
#[tauri::command]
pub fn ai_fetch_cancel(webview: tauri::Webview, requests: tauri::State<'_, Requests>, id: String) -> Result<()> {
    main_window_only(&webview)?;
    match requests.cancel(&id) {
        Cancelled::Running | Cancelled::Noted => Ok(()),
        Cancelled::NotNoted => Err("Too many requests are being cancelled before they start; this one couldn't be noted.".into()),
        Cancelled::InvalidId => Err(Failure::BadRequest("the request id isn't valid").message()),
    }
}

// ---- GitHub sign-in in Rust (the access token never returns to the page) ----------------------

#[derive(Clone)]
pub(crate) struct GithubEndpoints {
    device_code: String,
    access_token: String,
    user: String,
    emails: String,
}

impl GithubEndpoints {
    fn production() -> Self {
        GithubEndpoints {
            device_code: "https://github.com/login/device/code".into(),
            access_token: "https://github.com/login/oauth/access_token".into(),
            user: "https://api.github.com/user".into(),
            emails: "https://api.github.com/user/emails".into(),
        }
    }
}

/// The scopes Still asks for, fixed here rather than taken from the page.
const DEVICE_SCOPE: &str = "repo read:user user:email write:ssh_signing_key";

struct Flow {
    client_id: String,
    device_code: Zeroizing<String>,
    expires: Instant,
}

#[derive(Default)]
pub struct DeviceFlows(Mutex<HashMap<String, Flow>>);

/// At most this many sign-ins can be waiting for approval at once.
const MAX_DEVICE_FLOWS: usize = 4;
const TOO_MANY_FLOWS: &str = "Too many GitHub sign-ins are waiting. Finish or cancel one first.";

/// Refuses a new sign-in when MAX_DEVICE_FLOWS unexpired ones are waiting (expired ones are removed).
fn flow_room(map: &mut HashMap<String, Flow>) -> std::result::Result<(), String> {
    let now = Instant::now();
    map.retain(|_, flow| flow.expires > now);
    if map.len() >= MAX_DEVICE_FLOWS {
        Err(TOO_MANY_FLOWS.into())
    } else {
        Ok(())
    }
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStart {
    id: String,
    user_code: String,
    verification_uri: String,
    interval: u64,
    expires_in: u64,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Account {
    login: String,
    name: String,
    email: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DevicePoll {
    /// pending, slow_down, done, denied or expired.
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    interval: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account: Option<Account>,
}

fn random_id() -> std::result::Result<String, String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| "Couldn't start the sign-in.".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn auth_client(timeout: Duration) -> std::result::Result<reqwest::Client, String> {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).https_only(true).referer(false).connect_timeout(TIMEOUTS.connect).timeout(timeout).user_agent(concat!("Still/", env!("CARGO_PKG_VERSION"))).build().map_err(|_| "Couldn't start the sign-in.".to_string())
}

fn form(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish()
}

async fn post_form(client: &reqwest::Client, url: &str, body: String) -> std::result::Result<(u16, serde_json::Value), String> {
    let response = client.post(url).header("accept", "application/json").header("content-type", "application/x-www-form-urlencoded").body(body).send().await.map_err(|error| network(&error).message())?;
    let status = response.status().as_u16();
    let json = read_json(response).await;
    Ok((status, json))
}

/// The most read_json reads.
const MAX_JSON: usize = 1024 * 1024;

/// The answer's JSON (Null if it isn't JSON or is larger than MAX_JSON), read a chunk at a time and
/// stopped as soon as it is too large. The raw bytes (which can hold a token) are wiped.
async fn read_json(mut response: reqwest::Response) -> serde_json::Value {
    let mut bytes = Zeroizing::new(Vec::new());
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len() + chunk.len() > MAX_JSON {
                    return serde_json::Value::Null;
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return serde_json::Value::Null,
        }
    }
    serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
}

/// A fixed message for a GitHub device-flow error. Only known error codes are recognised; GitHub's
/// own `error_description` and any unknown code are never shown (they are provider-controlled
/// text), only the HTTP status.
fn device_error(json: &serde_json::Value, status: u16, starting: bool) -> String {
    match json.get("error").and_then(|value| value.as_str()) {
        Some("incorrect_client_credentials") => "GitHub didn't recognise that Client ID. Check it in Settings → Projects.".into(),
        Some("device_flow_disabled") => "Device Flow isn't enabled for that GitHub app. Turn it on in the app's settings on GitHub.".into(),
        Some("incorrect_device_code") => "GitHub didn't recognise this sign-in. Start again.".into(),
        Some("unsupported_grant_type") => "GitHub refused the sign-in request. Start again.".into(),
        Some("access_denied") => "The sign-in was cancelled on GitHub.".into(),
        Some("expired_token") => "The sign-in code expired. Start again.".into(),
        _ if starting => format!("GitHub didn't start the sign-in ({status}). Check the Client ID and that Device Flow is enabled on the app."),
        _ => format!("GitHub couldn't complete the sign-in ({status}). Start again."),
    }
}

fn text(json: &serde_json::Value, name: &str) -> Option<String> {
    json.get(name).and_then(|value| value.as_str()).filter(|value| !value.is_empty()).map(str::to_owned)
}

async fn device_start_with(client: &reqwest::Client, endpoints: &GithubEndpoints, flows: &DeviceFlows, client_id: &str) -> std::result::Result<DeviceStart, String> {
    let client_id = client_id.trim();
    if client_id.is_empty() || client_id.len() > 64 || !client_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)) {
        return Err("That Client ID doesn't look right.".into());
    }
    // Checked before asking GitHub, and again before keeping the new one.
    flow_room(&mut *flows.0.lock().map_err(|_| "Couldn't start the sign-in.".to_string())?)?;
    let (status, json) = post_form(client, &endpoints.device_code, form(&[("client_id", client_id), ("scope", DEVICE_SCOPE)])).await?;
    let (Some(device_code), Some(user_code)) = (text(&json, "device_code"), text(&json, "user_code")) else {
        return Err(device_error(&json, status, true));
    };
    let verification_uri = text(&json, "verification_uri").filter(|uri| uri.starts_with("https://github.com/")).unwrap_or_else(|| "https://github.com/login/device".into());
    let interval = json.get("interval").and_then(|value| value.as_u64()).unwrap_or(5).clamp(5, 60);
    let expires_in = json.get("expires_in").and_then(|value| value.as_u64()).unwrap_or(900).min(3600);
    let id = random_id()?;
    let mut map = flows.0.lock().map_err(|_| "Couldn't start the sign-in.".to_string())?;
    flow_room(&mut map)?;
    let now = Instant::now();
    map.insert(id.clone(), Flow { client_id: client_id.to_owned(), device_code: Zeroizing::new(device_code), expires: now + Duration::from_secs(expires_in) });
    Ok(DeviceStart { id, user_code, verification_uri, interval, expires_in })
}

/// Looks the account up with `token` and hands it to `store`; returns only login, name and email.
async fn complete_sign_in_with(client: &reqwest::Client, endpoints: &GithubEndpoints, token: &str, store: impl FnOnce(Account, Zeroizing<String>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>>) -> std::result::Result<Account, String> {
    if token.is_empty() || !token.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
        return Err("That token doesn't look right.".into());
    }
    let header = Zeroizing::new(format!("Bearer {token}"));
    let mut bearer = HeaderValue::from_str(&header).map_err(|_| "That token doesn't look right.".to_string())?;
    bearer.set_sensitive(true);
    let get = |url: &str| client.get(url).header(AUTHORIZATION, bearer.clone()).header("accept", "application/vnd.github+json").header("x-github-api-version", "2022-11-28").send();
    let response = get(&endpoints.user).await.map_err(|error| network(&error).message())?;
    if response.status().as_u16() == 401 {
        return Err("GitHub rejected that token.".into());
    }
    if !response.status().is_success() {
        return Err(format!("GitHub answered {}.", response.status().as_u16()));
    }
    let user = read_json(response).await;
    let login = text(&user, "login").ok_or_else(|| "GitHub's answer couldn't be read.".to_string())?;
    let id = user.get("id").and_then(|value| value.as_u64()).unwrap_or(0);
    let mut email = text(&user, "email").unwrap_or_default();
    if email.is_empty() {
        if let Ok(response) = get(&endpoints.emails).await {
            if response.status().is_success() {
                if let serde_json::Value::Array(list) = read_json(response).await {
                    email = list
                        .iter()
                        .find(|item| item.get("primary").and_then(|value| value.as_bool()) == Some(true) && item.get("verified").and_then(|value| value.as_bool()) == Some(true) && item.get("visibility").and_then(|value| value.as_str()) != Some("private"))
                        .and_then(|item| text(item, "email"))
                        .unwrap_or_default();
                }
            }
        }
    }
    if email.is_empty() {
        email = format!("{id}+{login}@users.noreply.github.com");
    }
    let name = text(&user, "name").unwrap_or_else(|| login.clone());
    let account = Account { login, name, email };
    store(account.clone(), Zeroizing::new(token.to_owned())).await?;
    Ok(account)
}

type Storing = std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>>;

fn store_in_git(keep: Option<crate::git_account::Keep>) -> impl FnOnce(Account, Zeroizing<String>) -> Storing {
    move |account, token| Box::pin(async move { crate::git::github_account_store(account.login, account.name, account.email, Some(token), keep).await })
}

async fn device_poll_with(client: &reqwest::Client, endpoints: &GithubEndpoints, flows: &DeviceFlows, id: &str, store: impl FnOnce(Account, Zeroizing<String>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>>) -> std::result::Result<DevicePoll, String> {
    let (client_id, device_code) = {
        let mut map = flows.0.lock().map_err(|_| "This sign-in is no longer running.".to_string())?;
        // Expired flows (abandoned or never finished) go now, not only when another sign-in starts.
        let now = Instant::now();
        map.retain(|_, flow| flow.expires > now);
        let flow = map.get(id).ok_or_else(|| "This sign-in is no longer running.".to_string())?;
        (flow.client_id.clone(), flow.device_code.clone())
    };
    let forget = || {
        if let Ok(mut map) = flows.0.lock() {
            map.remove(id);
        }
    };
    let (status, json) = post_form(client, &endpoints.access_token, form(&[("client_id", &client_id), ("device_code", &device_code), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code")])).await?;
    if let Some(token) = text(&json, "access_token").map(Zeroizing::new) {
        forget();
        let account = complete_sign_in_with(client, endpoints, &token, store).await?;
        return Ok(DevicePoll { state: "done", interval: None, account: Some(account) });
    }
    match text(&json, "error").as_deref() {
        Some("authorization_pending") => Ok(DevicePoll { state: "pending", interval: None, account: None }),
        Some("slow_down") => Ok(DevicePoll { state: "slow_down", interval: json.get("interval").and_then(|value| value.as_u64()), account: None }),
        Some("access_denied") => {
            forget();
            Ok(DevicePoll { state: "denied", interval: None, account: None })
        }
        Some("expired_token") => {
            forget();
            Ok(DevicePoll { state: "expired", interval: None, account: None })
        }
        _ => {
            forget();
            Err(device_error(&json, status, false))
        }
    }
}

/// Starts GitHub's device flow; the device code stays in Rust.
#[tauri::command]
pub async fn github_device_start(webview: tauri::Webview, flows: tauri::State<'_, DeviceFlows>, client_id: String) -> Result<DeviceStart> {
    main_window_only(&webview)?;
    device_start_with(&auth_client(Duration::from_secs(30))?, &GithubEndpoints::production(), &flows, &client_id).await
}

/// Asks GitHub once whether the code was approved. On success Rust signs git in; the page gets
/// only the account's login, name and email.
#[tauri::command]
pub async fn github_device_poll(webview: tauri::Webview, flows: tauri::State<'_, DeviceFlows>, id: String, keep: Option<crate::git_account::Keep>) -> Result<DevicePoll> {
    main_window_only(&webview)?;
    device_poll_with(&auth_client(Duration::from_secs(30))?, &GithubEndpoints::production(), &flows, &id, store_in_git(keep)).await
}

#[tauri::command]
pub fn github_device_cancel(webview: tauri::Webview, flows: tauri::State<'_, DeviceFlows>, id: String) -> Result<()> {
    main_window_only(&webview)?;
    cancel_flow(&flows, &id);
    Ok(())
}

/// Forgets a sign-in, so polling it again fails and its device code is dropped.
fn cancel_flow(flows: &DeviceFlows, id: &str) {
    if let Ok(mut map) = flows.0.lock() {
        map.remove(id);
    }
}

/// Signs in with a pasted token: checked with GitHub in Rust, kept by git, never returned.
#[tauri::command]
pub async fn github_sign_in_token(webview: tauri::Webview, token: String, keep: Option<crate::git_account::Keep>) -> Result<Account> {
    // Wiped when dropped, whether or not the window may do this.
    let typed = Zeroizing::new(token);
    main_window_only(&webview)?;
    let token = Zeroizing::new(typed.trim().to_owned());
    complete_sign_in_with(&auth_client(Duration::from_secs(30))?, &GithubEndpoints::production(), &token, store_in_git(keep)).await
}

/// Cancels every provider request (the app is quitting).
pub fn shut_down(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(requests) = app.try_state::<Requests>() {
        requests.cancel_all();
    }
}

#[cfg(test)]
#[path = "ai_http_tests.rs"]
mod tests;
