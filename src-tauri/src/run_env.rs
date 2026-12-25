//! Run environment variables (a file's "Run configuration" variables, `NAME=value` lines), kept in
//! the system credential store, with Rust as the only authority over where they are, who may use
//! them and when.
//!
//! - **Values** live in the OS credential store (Linux: the Secret Service only; never the kernel
//!   keyring). One credential per file: `runenv:v2:<SHA-256 of root, server slot, destination,
//!   path, generation>`, value `{"v":2,"rev":n,"vars":"…"}`.
//! - **The index** (`index.rs`) records names, states and revisions, generations, tombstones,
//!   forget operations and the per-path records for old shared settings (`legacy.rs`). No values.
//! - **Launches** get variables only through a single-use ticket (`launch.rs`): resolved here,
//!   redeemed inside the launch command, and every process that receives them is started through a
//!   permit that re-checks the shared index under the shared lock.
//! - Nothing here logs or returns a value inside an error: reasons are fixed phrases.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, Manager};

pub mod dest;
pub(crate) mod forget;
pub(crate) mod index;
pub(crate) mod instance;
pub mod launch;
pub(crate) mod legacy;
pub(crate) mod locks;
pub(crate) mod maintenance;
pub(crate) mod rebind;
pub mod secret;
pub(crate) mod store;

use index::{Binding, Entry, EntryState, Index, IndexFiles, Phase, PrevValue, Project};
use instance::Owner;
use legacy::{LegacyRecord, LegacyState};
use secret::SecretBytes;
use store::{Store, StoreError};

pub(crate) const SERVICE: &str = "dev.still.editor";
/// The Windows Credential Manager's limit, in UTF-16 units, for the stored (JSON-wrapped) value.
pub(crate) const WINDOWS_LIMIT: usize = 1280;

pub(crate) const REASON_UNAVAILABLE: &str = "no system credential store is available";
pub(crate) const REASON_LOCKED: &str = "the system credential store is locked or not responding";
pub(crate) const REASON_REFUSED: &str = "the system credential store refused the request";
pub(crate) const REASON_TOO_LONG: &str = "the saved variables (with Still's wrapping) exceed the Windows Credential Manager limit of 1,280 UTF-16 characters";
pub(crate) const REASON_MISMATCH: &str =
    "the system credential store didn't return what was written";
pub(crate) const REASON_UNREADABLE: &str = "the entry in the system credential store can't be read";
pub(crate) const REASON_AMBIGUOUS: &str =
    "more than one entry in the system credential store matches";
pub(crate) const REASON_MISSING: &str =
    "the saved variables are no longer in the system credential store";
pub(crate) const REASON_SESSION_ENDED: &str =
    "the variables were kept only for a session that has ended";
pub(crate) const REASON_STALE: &str =
    "the copy in the system credential store is older than the last one Still saved";
pub(crate) const REASON_CONTESTED: &str =
    "the copy in the system credential store was written by an operation Still can't vouch for";
pub(crate) const REASON_BUSY: &str =
    "another Still operation is writing these variables; try again";

/// A fresh write identity (stored with the value and recorded in the index before the write).
pub(crate) fn new_wid() -> String {
    hex(SecretBytes::random("wid", 16).as_bytes())
}
/// A fresh operation id (owner of a pending write).
pub(crate) fn new_op() -> String {
    hex(SecretBytes::random("op", 12).as_bytes())
}

/// A name written under a lineage that was replaced meanwhile: inherited as an orphan, for the
/// sweep, unless live state refers to it.
pub(crate) fn orphan_after_lineage_change(index: &mut Index, name: &str) {
    if !index::live_refs(index).contains(name) {
        index
            .inherited_orphans
            .entry(name.to_owned())
            .or_insert_with(|| "lineage-changed".to_owned());
    }
}

/// A refusal or a state that stops a launch: a fixed code, an optional fixed reason, and optional
/// non-secret detail (destination labels, record states).
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    pub code: &'static str,
    pub reason: Option<&'static str>,
    pub detail: Option<serde_json::Value>,
}

impl Block {
    pub fn new(code: &'static str) -> Block {
        Block {
            code,
            reason: None,
            detail: None,
        }
    }
    pub fn because(code: &'static str, reason: &'static str) -> Block {
        Block {
            code,
            reason: Some(reason),
            detail: None,
        }
    }
    pub fn with(mut self, detail: serde_json::Value) -> Block {
        self.detail = Some(detail);
        self
    }
}

// ---- digests and names ----

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
pub(crate) fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}
pub(crate) fn sha256(bytes: &[u8]) -> Vec<u8> {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .to_vec()
}
/// SHA-256 of the fields, each prefixed with its length, so no two field lists hash alike.
pub(crate) fn digest(fields: &[&str]) -> String {
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    for field in fields {
        context.update(&(field.len() as u64).to_le_bytes());
        context.update(field.as_bytes());
    }
    hex(context.finish().as_ref())
}

pub(crate) fn project_key(root: &str, slot: &str) -> String {
    digest(&["project", root, slot])
}
pub(crate) fn entry_name(
    root: &str,
    slot: &str,
    destination: &str,
    path: &str,
    generation: &str,
) -> String {
    format!(
        "runenv:v2:{}",
        digest(&["name", root, slot, destination, path, generation])
    )
}
pub(crate) fn legacy_root_key(root: &str) -> String {
    digest(&["legacy", root])
}

/// A file path relative to its project: `/` separators, no `..`, not absolute, not empty.
pub(crate) fn norm_path(path: &str) -> std::result::Result<String, Block> {
    let path = path.replace('\\', "/");
    if path.starts_with('/') || path.contains(':') {
        return Err(Block::new("path-invalid"));
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() || parts.contains(&"..") {
        return Err(Block::new("path-invalid"));
    }
    Ok(parts.join("/"))
}

/// A remote root as typed on the server: repeated `/` collapsed, no trailing `/`; absolute or `~`.
pub(crate) fn norm_remote_root(root: &str) -> std::result::Result<String, Block> {
    let mut out = String::new();
    for character in root.trim().chars() {
        if character == '/' && out.ends_with('/') {
            continue;
        }
        out.push(character);
    }
    while out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    if !(out.starts_with('/') || out.starts_with('~')) {
        return Err(Block::new("path-invalid"));
    }
    Ok(out)
}

/// The variable names in a run configuration text, or the first name given twice.
pub(crate) fn duplicate_name(text: &str) -> Option<String> {
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let Some((name, _)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if !seen.insert(name.to_owned()) {
            return Some(name.to_owned());
        }
    }
    None
}

#[derive(Serialize, Deserialize)]
struct Stored {
    v: u32,
    rev: u64,
    #[serde(default)]
    wid: Option<String>,
    vars: String,
}

/// Parses a stored value without leaving an unzeroed copy of the variables behind in Still's own
/// structures (serde's internal buffers are outside this).
fn parse_stored(raw: &SecretBytes) -> Option<(u64, Option<String>, SecretBytes)> {
    let parsed: Stored = serde_json::from_slice(raw.as_bytes()).ok()?;
    if parsed.v != 2 {
        let _ = SecretBytes::from_string("stored.vars", parsed.vars);
        return None;
    }
    Some((
        parsed.rev,
        parsed.wid,
        SecretBytes::from_string("stored.vars", parsed.vars),
    ))
}

#[derive(Serialize)]
struct StoredRef<'a> {
    v: u32,
    rev: u64,
    wid: &'a str,
    vars: &'a str,
}

/// Serialises straight into a buffer sized for the worst case (every byte escaped as `\u00XX`), so
/// the buffer never reallocates and the only copy of the variables is the returned secret.
fn encode_stored(rev: u64, wid: &str, text: &str) -> SecretBytes {
    let capacity = 64 + wid.len() * 6 + text.len() * 6;
    let mut buffer = Vec::with_capacity(capacity);
    if serde_json::to_writer(
        &mut buffer,
        &StoredRef {
            v: 2,
            rev,
            wid,
            vars: text,
        },
    )
    .is_err()
    {
        buffer.clear();
    }
    debug_assert_eq!(
        buffer.capacity(),
        capacity,
        "the stored value never reallocates"
    );
    SecretBytes::new("stored.raw", buffer)
}

// ---- identity ----

/// Which file: the project root, the saved SSH host for remote projects, and the file path.
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FileRef {
    pub root: String,
    pub host_id: Option<String>,
    pub path: String,
}

/// Old shared settings for this file, as the page read them from local storage just now.
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LegacyIn {
    /// The root string the old key used (`still.runconfig.<root>`).
    pub root: String,
    pub args: Option<String>,
    pub env: Option<String>,
}

impl std::fmt::Debug for LegacyIn {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "LegacyIn {{ root: {:?}, args: [redacted], env: [redacted] }}",
            self.root
        )
    }
}

impl Drop for LegacyIn {
    /// The old settings arrive over IPC as plain strings; they are zeroed when dropped.
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.args.zeroize();
        self.env.zeroize();
    }
}

impl LegacyIn {
    fn present(&self) -> bool {
        self.args
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
            || self
                .env
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Ident {
    pub root: String,
    pub slot: String,
    pub host_id: Option<String>,
    pub project: String,
    pub path: String,
    pub destination: Option<dest::Destination>,
}

impl Ident {
    pub fn kind(&self) -> &'static str {
        if self.host_id.is_some() {
            "remote"
        } else {
            "local"
        }
    }
    pub fn dest_digest(&self) -> String {
        self.destination
            .as_ref()
            .map(|destination| destination.digest())
            .unwrap_or_else(|| "local".into())
    }
    pub fn name(&self, generation: &str) -> String {
        entry_name(
            &self.root,
            &self.slot,
            &self.dest_digest(),
            &self.path,
            generation,
        )
    }
}

/// What Rust needs from the rest of the app, behind a trait so tests can change it.
pub(crate) trait Probes: Send + Sync {
    fn canonical_root(&self, root: &str) -> std::result::Result<String, Block>;
    fn destination(&self, host_id: &str) -> std::result::Result<dest::Destination, Block>;
    fn docker(&self, root: &str) -> std::result::Result<dest::DockerIdentity, Block>;
    /// The `loadDotEnv` setting from Rust's own config store.
    fn dotenv(&self) -> std::result::Result<bool, Block>;
}

pub(crate) trait Clock: Send + Sync {
    fn now(&self) -> std::time::Instant;
    /// Wall-clock time in milliseconds since the Unix epoch (durable timestamps, `late_watch`).
    fn wall_ms(&self) -> u64 {
        index::wall_now_ms()
    }
}
pub(crate) struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }
}

pub(crate) struct SessionValue {
    pub project: String,
    pub rev: u64,
    pub text: SecretBytes,
}

/// Everything run-variable code works with. One per process (tests make several, sharing files).
pub(crate) struct Runtime {
    pub store: Box<dyn Store>,
    pub index: IndexFiles,
    pub session: Mutex<HashMap<String, SessionValue>>,
    pub tickets: launch::TicketTable,
    pub probes: Box<dyn Probes>,
    pub clock: Box<dyn Clock>,
    /// This process's liveness lock (another process can tell when it stops).
    pub instance: instance::Instance,
    /// Operations of this runtime that are still running (leases).
    pub live_ops: instance::LiveOps,
    /// Credential-name write locks (Rule W).
    pub stripes: locks::Stripes,
    pub maintenance: maintenance::Maintenance,
    /// A weak reference to itself, for background maintenance threads.
    pub me: OnceLock<std::sync::Weak<Runtime>>,
}

impl Runtime {
    pub fn new(
        store: Box<dyn Store>,
        dir: PathBuf,
        probes: Box<dyn Probes>,
        clock: Box<dyn Clock>,
    ) -> Arc<Runtime> {
        Self::with_checker(
            store,
            dir,
            probes,
            clock,
            maintenance::FolderChecker::real(),
        )
    }
    pub fn with_checker(
        store: Box<dyn Store>,
        dir: PathBuf,
        probes: Box<dyn Probes>,
        clock: Box<dyn Clock>,
        checker: maintenance::FolderChecker,
    ) -> Arc<Runtime> {
        let runtime = Arc::new(Runtime {
            store: Box::new(store::RuleW(store)),
            instance: instance::Instance::new(&dir),
            live_ops: instance::LiveOps::default(),
            stripes: locks::Stripes::new(dir.clone()),
            maintenance: maintenance::Maintenance::new(checker),
            me: OnceLock::new(),
            index: IndexFiles::new(dir),
            session: Mutex::new(HashMap::new()),
            tickets: launch::TicketTable::default(),
            probes,
            clock,
        });
        let _ = runtime.me.set(Arc::downgrade(&runtime));
        runtime
    }
    fn session(&self) -> std::sync::MutexGuard<'_, HashMap<String, SessionValue>> {
        match self.session.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
    pub fn session_rev(&self, name: &str) -> Option<u64> {
        self.session().get(name).map(|value| value.rev)
    }

    pub fn ident(&self, file: &FileRef) -> std::result::Result<Ident, Block> {
        let path = norm_path(&file.path)?;
        match file.host_id.as_deref().filter(|id| !id.is_empty()) {
            Some(host_id) => {
                let root = norm_remote_root(&file.root)?;
                let slot = format!("ssh:{host_id}");
                let destination = self.probes.destination(host_id)?;
                Ok(Ident {
                    project: project_key(&root, &slot),
                    root,
                    slot,
                    host_id: Some(host_id.to_owned()),
                    path,
                    destination: Some(destination),
                })
            }
            None => {
                let root = self.probes.canonical_root(&file.root)?;
                Ok(Ident {
                    project: project_key(&root, "local"),
                    root,
                    slot: "local".into(),
                    host_id: None,
                    path,
                    destination: None,
                })
            }
        }
    }

    /// The project record for an identity, made on first use (bound to the current destination).
    fn project<'a>(index: &'a mut Index, ident: &Ident) -> &'a mut Project {
        let project = index
            .projects
            .entry(ident.project.clone())
            .or_insert_with(|| Project {
                extra: Default::default(),
                root: ident.root.clone(),
                slot: ident.slot.clone(),
                epoch: 0,
                generation: index::new_generation(),
                server: ident.destination.as_ref().map(|destination| Binding {
                    extra: Default::default(),
                    digest: destination.digest(),
                    display: destination.display(),
                }),
                ..Default::default()
            });
        // N2: a record created without a binding (by a forget) is bound on first use.
        if project.server.is_none() && project.entries.is_empty() {
            if let Some(destination) = &ident.destination {
                project.server = Some(Binding {
                    extra: Default::default(),
                    digest: destination.digest(),
                    display: destination.display(),
                });
            }
        }
        project
    }

    /// Checks that block everything for a project: forget operations and a changed destination.
    fn project_gate(project: &Project, ident: &Ident) -> std::result::Result<(), Block> {
        if !project.forget.is_empty() || !project.joiners.is_empty() {
            return Err(Block::new("forget-pending"));
        }
        if project.rebind.is_some() {
            if let Some(destination) = &ident.destination {
                return Err(Block::new("destination-changed").with(serde_json::json!({
                    "inProgress": true,
                    "old": project.server.as_ref().map(|server| server.display.clone()),
                    "oldDigest": project.server.as_ref().map(|server| server.digest.clone()),
                    "new": destination.display(),
                    "newDigest": destination.digest(),
                })));
            }
        }
        if let Some(destination) = &ident.destination {
            let changed = project.server_conflict
                || project
                    .server
                    .as_ref()
                    .map(|server| server.digest != destination.digest())
                    .unwrap_or(false);
            if changed {
                return Err(Block::new("destination-changed").with(serde_json::json!({
                    "old": project.server.as_ref().map(|server| server.display.clone()),
                    "oldDigest": project.server.as_ref().map(|server| server.digest.clone()),
                    "new": destination.display(),
                    "newDigest": destination.digest(),
                })));
            }
        }
        Ok(())
    }
}

// ---- evaluation: what a file's variables are, and whether they may be used ----

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Source {
    None,
    Credential,
    Session,
    ClaimedLocal,
}

/// The result of evaluating a file. `text` is the variables (for a launch or the dialog).
pub(crate) struct Eval {
    pub state: &'static str,
    pub source: Source,
    pub text: Option<SecretBytes>,
    /// SHA-256 of the raw credential (or of the session text, or the old settings' tag).
    pub digest: Option<SecretBytes>,
    pub rev: u64,
    pub name: String,
    pub legacy: Option<LegacyView>,
    pub legacy_tag: Option<String>,
    /// The entry as phase C left it (state, revision, write identity): a ticket's snapshot.
    pub entry: Option<(EntryState, u64, Option<String>)>,
}

/// What the page needs to know about a path's old shared settings. No values.
#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct LegacyView {
    pub state: String,
    pub round: u64,
    pub tag: String,
    pub salt: String,
    pub by_kind: Option<String>,
    pub mine: bool,
    pub declined: bool,
    pub acknowledged: bool,
    pub op: Option<String>,
    /// "remove": the page may remove this path from the old key (resurrected or forgotten data).
    /// "finish-claim" / "finish-delete": this project's unfinished operation.
    pub action: Option<&'static str>,
    pub candidates: Vec<String>,
}

fn view(record: &LegacyRecord, project: &str, action: Option<&'static str>) -> LegacyView {
    LegacyView {
        state: record.state.code().into(),
        round: record.round,
        tag: record.tag.clone(),
        salt: record.salt.clone(),
        by_kind: record.by_kind.clone(),
        mine: record.by_project.as_deref() == Some(project),
        declined: record.declined_by.get(project) == Some(&record.tag),
        acknowledged: record.acknowledged_by.contains(project),
        op: record.op.clone(),
        action,
        candidates: record
            .candidates
            .iter()
            .map(|candidate| {
                format!(
                    "{}:{}",
                    candidate.state.code(),
                    candidate.by_kind.clone().unwrap_or_default()
                )
            })
            .collect(),
    }
}

/// The outcome of looking at the old settings for a path.
enum LegacyEval {
    Nothing,
    /// Proceed without them (declined, acknowledged, or settled elsewhere already acknowledged).
    Without(Option<LegacyView>),
    /// This project owns them in plain text (claimed while the store was unavailable).
    Plain(LegacyView),
    /// This project's claim moved them into its credential (finish the page's steps).
    Credential(LegacyView),
    Blocked(Block),
}

/// Registers a record for data seen for the first time (under the lock). Never overwrites a tag.
fn register<'a>(index: &'a mut Index, legacy: &LegacyIn, path: &str) -> &'a mut LegacyRecord {
    let records = index
        .legacy
        .entry(legacy_root_key(&legacy.root))
        .or_default();
    records.entry(path.to_owned()).or_insert_with(|| {
        let salt = legacy::new_salt();
        let tag = legacy::tag(&salt, legacy.args.as_deref(), legacy.env.as_deref());
        LegacyRecord {
            extra: Default::default(),
            salt,
            tag,
            at: index::unix_now(),
            root: legacy.root.clone(),
            ..Default::default()
        }
    })
}

fn legacy_eval(index: &mut Index, ident: &Ident, legacy: Option<&LegacyIn>) -> LegacyEval {
    let data = legacy.filter(|legacy| legacy.present());
    let record = match (legacy, data) {
        (Some(legacy), Some(_)) => register(index, legacy, &ident.path).clone(),
        (Some(legacy), None) => match index
            .legacy
            .get(&legacy_root_key(&legacy.root))
            .and_then(|records| records.get(&ident.path))
        {
            Some(record) => record.clone(),
            None => return LegacyEval::Nothing,
        },
        (None, _) => return LegacyEval::Nothing,
    };
    let me = ident.project.as_str();
    let mine = record.by_project.as_deref() == Some(me);
    if record.state == LegacyState::Conflict {
        return LegacyEval::Blocked(
            Block::new("legacy-conflict")
                .with(serde_json::to_value(view(&record, me, None)).unwrap_or_default()),
        );
    }
    let detail = |action| serde_json::to_value(view(&record, me, action)).unwrap_or_default();
    if let Some(found) = data {
        let now = legacy::tag(&record.salt, found.args.as_deref(), found.env.as_deref());
        if now != record.tag {
            return LegacyEval::Blocked(Block::new("legacy-changed").with(detail(None)));
        }
        return match record.state {
            LegacyState::Open if record.declined_by.get(me) == Some(&record.tag) => {
                LegacyEval::Without(Some(view(&record, me, None)))
            }
            LegacyState::Open => {
                LegacyEval::Blocked(Block::new("legacy-unclaimed").with(detail(None)))
            }
            LegacyState::ClaimedLocal | LegacyState::Migrating if mine => {
                LegacyEval::Plain(view(&record, me, None))
            }
            LegacyState::Claiming if mine => LegacyEval::Blocked(
                Block::new("legacy-in-progress").with(detail(Some("finish-claim"))),
            ),
            LegacyState::Migrated if mine => {
                LegacyEval::Credential(view(&record, me, Some("finish-claim")))
            }
            LegacyState::Deleting if mine => LegacyEval::Blocked(
                Block::new("legacy-in-progress").with(detail(Some("finish-delete"))),
            ),
            LegacyState::Claiming
            | LegacyState::Migrating
            | LegacyState::Migrated
            | LegacyState::Deleting => {
                LegacyEval::Blocked(Block::new("legacy-in-progress").with(detail(None)))
            }
            LegacyState::ForgottenLocal => {
                LegacyEval::Blocked(Block::new("legacy-forgotten").with(detail(Some("remove"))))
            }
            LegacyState::Claimed if mine => {
                LegacyEval::Credential(view(&record, me, Some("remove")))
            }
            LegacyState::Claimed | LegacyState::Deleted | LegacyState::ClaimedLocal => {
                if record.acknowledged_by.contains(me)
                    || (record.state == LegacyState::Deleted && mine)
                {
                    LegacyEval::Without(Some(view(
                        &record,
                        me,
                        if record.state == LegacyState::ClaimedLocal {
                            None
                        } else {
                            Some("remove")
                        },
                    )))
                } else {
                    LegacyEval::Blocked(Block::new("legacy-settled-elsewhere").with(detail(None)))
                }
            }
            LegacyState::Conflict => LegacyEval::Blocked(Block::new("legacy-conflict")),
        };
    }
    // No data on the page now.
    match record.state {
        LegacyState::Open | LegacyState::ForgottenLocal => LegacyEval::Nothing,
        LegacyState::ClaimedLocal if mine => {
            LegacyEval::Blocked(Block::new("legacy-changed").with(detail(None)))
        }
        LegacyState::Migrating if mine => LegacyEval::Credential(view(&record, me, None)),
        LegacyState::Migrated if mine => {
            LegacyEval::Credential(view(&record, me, Some("finish-claim")))
        }
        LegacyState::Deleting if mine => LegacyEval::Blocked(
            Block::new("legacy-in-progress").with(detail(Some("finish-delete"))),
        ),
        LegacyState::Claiming
        | LegacyState::Migrating
        | LegacyState::Migrated
        | LegacyState::Deleting => {
            LegacyEval::Blocked(Block::new("legacy-in-progress").with(detail(None)))
        }
        LegacyState::Claimed if mine => LegacyEval::Credential(view(&record, me, None)),
        LegacyState::Claimed | LegacyState::Deleted | LegacyState::ClaimedLocal => {
            if record.acknowledged_by.contains(me) || mine {
                LegacyEval::Without(None)
            } else {
                LegacyEval::Blocked(Block::new("legacy-settled-elsewhere").with(detail(None)))
            }
        }
        LegacyState::Conflict => LegacyEval::Blocked(Block::new("legacy-conflict")),
    }
}

/// What phase A decided needs the store.
enum Need {
    Nothing,
    Read {
        name: String,
        state: EntryState,
        rev: u64,
        wid: Option<String>,
        writer: Option<Owner>,
        prev: Option<PrevValue>,
        contested: bool,
    },
    /// Move old plain text claimed by this project into its credential.
    Migrate {
        name: String,
        rev: u64,
        wid: String,
    },
}

pub(crate) struct Snapshot {
    pub epoch: u64,
    pub generation: String,
}

/// A stamp over everything a launch's resolution depended on, from the current index.
pub(crate) fn stamp(
    index: &Index,
    ident_project: &str,
    name: &str,
    legacy_key: Option<(&str, &str)>,
    session_rev: Option<u64>,
    dest_digest: &str,
) -> Vec<u8> {
    let mut parts: Vec<String> = vec!["stamp".into()];
    match index.projects.get(ident_project) {
        Some(project) => {
            parts.push(format!("p:{}:{}", project.epoch, project.generation));
            parts.push(format!(
                "f:{:?}",
                project
                    .forget
                    .iter()
                    .map(|(op, value)| format!("{op}={:?}", value.phase))
                    .collect::<Vec<_>>()
            ));
            parts.push(format!(
                "j:{:?}",
                project.joiners.keys().collect::<Vec<_>>()
            ));
            parts.push(format!("r:{}", project.rebind.is_some()));
            parts.push(format!(
                "e:{:?}",
                project.entries.get(name).map(|entry| (
                    entry.state,
                    entry.rev,
                    entry.wid.clone(),
                    entry.contested
                ))
            ));
            parts.push(format!("t:{}", project.tombstones.contains(name)));
            parts.push(format!(
                "s:{:?}:{}",
                project.server.as_ref().map(|server| server.digest.clone()),
                project.server_conflict
            ));
        }
        None => parts.push("p:none".into()),
    }
    if let Some((root_key, path)) = legacy_key {
        let record = index
            .legacy
            .get(root_key)
            .and_then(|records| records.get(path));
        parts.push(format!(
            "l:{:?}",
            record.map(|record| (
                record.round,
                record.state.code(),
                record.tag.clone(),
                record.by_project.clone(),
                record.op.clone(),
                record.declined_by.get(ident_project).cloned(),
                record.acknowledged_by.contains(ident_project)
            ))
        ));
    }
    parts.push(format!("v:{session_rev:?}"));
    parts.push(format!("d:{dest_digest}"));
    sha256(parts.join("\u{1e}").as_bytes())
}

impl Runtime {
    /// Evaluates a file: phase A under the lock (gates, old settings, entry), phase B outside it
    /// (the store), phase C under the lock again (commit what phase B found, then re-check).
    /// Registers old shared data seen for the first time, in its own durable write, so a record (its
    /// salt and tag) shown to the person exists even when the evaluation that saw it is blocked.
    fn register_seen(
        &self,
        ident: &Ident,
        legacy: Option<&LegacyIn>,
    ) -> std::result::Result<(), Block> {
        match legacy.filter(|legacy| legacy.present()) {
            Some(legacy) => self.index.transact(|index| {
                register(index, legacy, &ident.path);
                Ok(())
            }),
            None => Ok(()),
        }
    }

    pub(crate) fn evaluate(
        &self,
        ident: &Ident,
        legacy: Option<&LegacyIn>,
    ) -> std::result::Result<Eval, Block> {
        self.register_seen(ident, legacy)?;
        self.maintenance_idle(locks::STRIPE_WAIT);
        // A live writer's pending entry is waited for (never resolved by a reader), up to the
        // stripe wait; stale observations are retried a few times.
        let wait_until = std::time::Instant::now() + self.stripes.wait();
        let mut stale = 0;
        loop {
            if stale >= 3 {
                break;
            }
            // A migration of claimed plain text is a write: its lease exists before its entry.
            let migrate_op = new_op();
            let _migrate_lease = self.live_ops.register(&migrate_op);
            let migrate_writer = self.writer(&migrate_op);
            // Phase A.
            let (need, snapshot, name, legacy_result, lineage) = self.index.transact(|index| {
                let lineage = index.lineage.clone();
                let project = Self::project(index, ident).clone();
                Self::project_gate(&project, ident)?;
                let legacy_result = legacy_eval(index, ident, legacy);
                if let LegacyEval::Blocked(block) = legacy_result {
                    return Err(block);
                }
                let name = ident.name(&project.generation);
                if project.tombstones.contains(&name) {
                    return Err(Block::new("deletion-pending"));
                }
                let entry = project.entries.get(&name).cloned();
                let need = match (&entry, &legacy_result) {
                    (Some(entry), _) => Need::Read {
                        name: name.clone(),
                        state: entry.state,
                        rev: entry.rev,
                        wid: entry.wid.clone(),
                        writer: entry.writer.clone(),
                        prev: entry.prev.clone(),
                        contested: entry.contested,
                    },
                    (None, LegacyEval::Plain(_)) => {
                        // Claimed in plain text: try to move it into the credential store now.
                        Self::claim_name(index, &ident.project, &name)?;
                        let wid = new_wid();
                        let record = index
                            .legacy
                            .get_mut(&legacy_root_key(
                                &legacy.map(|legacy| legacy.root.clone()).unwrap_or_default(),
                            ))
                            .and_then(|records| records.get_mut(&ident.path));
                        if let Some(record) = record {
                            record.state = LegacyState::Migrating;
                            record.target = Some(legacy::Target {
                                extra: Default::default(),
                                project: ident.project.clone(),
                                generation: project.generation.clone(),
                                name: name.clone(),
                            });
                        }
                        let mut pending = Entry::new(EntryState::Pending, 1, &ident.path);
                        pending.wid = Some(wid.clone());
                        pending.writer = Some(migrate_writer.clone());
                        Self::project(index, ident)
                            .entries
                            .insert(name.clone(), pending);
                        Need::Migrate {
                            name: name.clone(),
                            rev: 1,
                            wid,
                        }
                    }
                    (None, _) => Need::Nothing,
                };
                Ok((
                    need,
                    Snapshot {
                        epoch: project.epoch,
                        generation: project.generation.clone(),
                    },
                    name,
                    legacy_result,
                    lineage,
                ))
            })?;
            // Phase B (outside the index locks). Store mutations, contested reads and the
            // resolution of a stopped writer's pending entry happen inside the name's stripe,
            // which is then kept until phase C has recorded the outcome.
            let mut held: Option<locks::StripeGuard<'_>> = None;
            let found = match &need {
                Need::Nothing => None,
                Need::Read {
                    name,
                    state: EntryState::Pending,
                    rev,
                    wid,
                    writer,
                    contested,
                    ..
                } => {
                    // The snapshot is taken after the entry was observed.
                    if self.writer_live(writer, &self.live_snapshot()) {
                        if std::time::Instant::now() >= wait_until {
                            return Err(Block::new("write-in-progress"));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        continue;
                    }
                    match self.pending_read(
                        ident, name, &lineage, &snapshot, *rev, wid, writer, *contested,
                    ) {
                        Ok((found, stripe)) => {
                            held = Some(stripe);
                            Some(found)
                        }
                        Err(block) if block.code == "stale-state" => {
                            stale += 1;
                            continue;
                        }
                        Err(block) => return Err(block),
                    }
                }
                Need::Read {
                    name,
                    state,
                    rev,
                    wid,
                    contested: true,
                    ..
                } => match self.contested_read(ident, name, &lineage, &snapshot, *state, *rev, wid)
                {
                    Ok((found, stripe)) => {
                        held = Some(stripe);
                        Some(found)
                    }
                    Err(block) if block.code == "stale-state" => {
                        stale += 1;
                        continue;
                    }
                    Err(block) => return Err(block),
                },
                Need::Read { name, .. } => Some(self.store.get(name)),
                Need::Migrate { name, rev, wid } => {
                    let text = legacy
                        .and_then(|legacy| legacy.env.clone())
                        .unwrap_or_default();
                    let value = encode_stored(*rev, wid, &text);
                    let key = ident.project.clone();
                    let root_key = legacy.map(|legacy| legacy_root_key(&legacy.root));
                    let path = ident.path.clone();
                    let writer = migrate_writer.clone();
                    let verify = |index: &Index| -> std::result::Result<(), Block> {
                        if index.lineage != lineage {
                            return Err(Block::new("lineage-changed"));
                        }
                        let project = index.projects.get(&key).ok_or(Block::new("stale-state"))?;
                        if project.epoch != snapshot.epoch
                            || project.generation != snapshot.generation
                            || !project.forget.is_empty()
                            || !project.joiners.is_empty()
                        {
                            return Err(Block::new("stale-state"));
                        }
                        let ours = project.entries.get(name).is_some_and(|entry| {
                            entry.state == EntryState::Pending
                                && entry.wid.as_deref() == Some(wid.as_str())
                                && entry.writer.as_ref() == Some(&writer)
                        });
                        let record_ok = root_key
                            .as_ref()
                            .and_then(|root| index.legacy.get(root))
                            .and_then(|records| records.get(&path))
                            .is_some_and(|record| {
                                record.state == LegacyState::Migrating
                                    && record.target.as_ref().map(|t| t.name.as_str())
                                        == Some(name.as_str())
                            });
                        if ours && record_ok {
                            Ok(())
                        } else {
                            Err(Block::new("stale-state"))
                        }
                    };
                    let written = match self.guarded_keep(name, verify, |store| {
                        store
                            .set(name, value.as_str())
                            .and_then(|()| store.get(name))
                    }) {
                        Ok((result, stripe)) => {
                            held = Some(stripe);
                            result
                        }
                        Err(block) if block.code == "credential-busy" => {
                            Err(StoreError::Unavailable(REASON_BUSY))
                        }
                        // The authority is gone: nothing was written; phase C sees the change.
                        Err(_) => Err(StoreError::Unavailable(REASON_MISMATCH)),
                    };
                    Some(match written {
                        Ok(Some(back)) if back.ct_eq(value.as_bytes()) => Ok(Some(back)),
                        Ok(_) => Err(StoreError::Unavailable(REASON_MISMATCH)),
                        Err(error) => Err(error),
                    })
                }
            };
            // Phase C.
            let legacy_key_owned =
                legacy.map(|legacy| (legacy_root_key(&legacy.root), ident.path.clone()));
            let now_ms = self.clock.wall_ms();
            let result = self.index.transact(|index| {
                if index.lineage != lineage {
                    if let Need::Migrate { name, .. } = &need {
                        orphan_after_lineage_change(index, name);
                        index::watch_late(index, name, now_ms);
                        return Ok(Err(Block::new("lineage-changed")));
                    }
                    return Err(Block::new("lineage-changed"));
                }
                // The gates again, in this lock section: a forget or a destination change that
                // committed since phase A wins.
                Self::project_gate(&Self::project(index, ident).clone(), ident)?;
                let project = Self::project(index, ident);
                if project.epoch != snapshot.epoch || project.generation != snapshot.generation {
                    return Err(Block::new("stale-state"));
                }
                let mut legacy_view = match &legacy_result {
                    LegacyEval::Without(view) => view.clone(),
                    LegacyEval::Plain(view) | LegacyEval::Credential(view) => Some(view.clone()),
                    _ => None,
                };
                let outcome: std::result::Result<
                    (Source, Option<SecretBytes>, Option<SecretBytes>, u64),
                    Block,
                > = match (&need, found) {
                    (Need::Nothing, _) => match &legacy_result {
                        LegacyEval::Credential(_) => Err(Block::because("missing", REASON_MISSING)),
                        _ => Ok((Source::None, None, None, 0)),
                    },
                    (Need::Migrate { name, wid, .. }, Some(Ok(Some(_))))
                        if !project.entries.get(name).is_some_and(|entry| {
                            entry.state == EntryState::Pending
                                && entry.wid.as_deref() == Some(wid.as_str())
                                && entry.writer.as_ref() == Some(&migrate_writer)
                        }) =>
                    {
                        // Written, but the entry is no longer this migration's: the value is
                        // nobody's (unless another live entry names it), so it is orphaned.
                        project.orphans.insert(name.clone());
                        return Ok(Err(Block::new("stale-state")));
                    }
                    (Need::Migrate { name, rev, wid, .. }, Some(Ok(Some(raw)))) => {
                        let mut entry = Entry::new(EntryState::Committed, *rev, &ident.path);
                        entry.wid = Some(wid.clone());
                        project.entries.insert(name.clone(), entry);
                        if let Some((root_key, path)) = &legacy_key_owned {
                            if let Some(record) = index
                                .legacy
                                .get_mut(root_key)
                                .and_then(|records| records.get_mut(path))
                            {
                                record.state = LegacyState::Migrated;
                                legacy_view =
                                    Some(view(record, &ident.project, Some("finish-claim")));
                            }
                        }
                        let (_, _, text) = parse_stored(&raw)
                            .ok_or(Block::because("unreadable", REASON_UNREADABLE))?;
                        Ok((
                            Source::Credential,
                            Some(text),
                            Some(SecretBytes::new("digest", sha256(raw.as_bytes()))),
                            *rev,
                        ))
                    }
                    (Need::Migrate { name, wid, .. }, _) => {
                        // Couldn't move it: keep using the verified plain text, as claimed. Only
                        // this migration's own entry and record are changed; the write may have
                        // happened, so the name is orphaned either way (a no-op if it is live).
                        let ours = project.entries.get(name).is_some_and(|entry| {
                            entry.state == EntryState::Pending
                                && entry.wid.as_deref() == Some(wid.as_str())
                                && entry.writer.as_ref() == Some(&migrate_writer)
                        });
                        if ours {
                            project.entries.remove(name);
                        }
                        project.orphans.insert(name.clone());
                        // The move may still land later (a timed-out call): watched (P1).
                        index::watch_late(index, name, now_ms);
                        let record_ours =
                            legacy_key_owned.as_ref().is_some_and(|(root_key, path)| {
                                index
                                    .legacy
                                    .get(root_key)
                                    .and_then(|records| records.get(path))
                                    .is_some_and(|record| {
                                        record.state == LegacyState::Migrating
                                            && record.target.as_ref().map(|t| t.name.as_str())
                                                == Some(name.as_str())
                                    })
                            });
                        if !ours || !record_ours {
                            return Ok(Err(Block::new("stale-state")));
                        }
                        if let Some((root_key, path)) = &legacy_key_owned {
                            if let Some(record) = index
                                .legacy
                                .get_mut(root_key)
                                .and_then(|records| records.get_mut(path))
                            {
                                record.state = LegacyState::ClaimedLocal;
                                record.target = None;
                            }
                        }
                        let env = legacy
                            .and_then(|legacy| legacy.env.clone())
                            .unwrap_or_default();
                        let record_tag = legacy_key_owned
                            .as_ref()
                            .and_then(|(root_key, path)| {
                                index
                                    .legacy
                                    .get(root_key)
                                    .and_then(|records| records.get(path))
                                    .map(|record| record.tag.clone())
                            })
                            .unwrap_or_default();
                        Ok((
                            Source::ClaimedLocal,
                            Some(SecretBytes::from_string("legacy.text", env)),
                            Some(SecretBytes::copy_of("digest", record_tag.as_bytes())),
                            0,
                        ))
                    }
                    (
                        Need::Read {
                            name,
                            state,
                            rev,
                            wid,
                            writer,
                            prev,
                            contested,
                        },
                        found,
                    ) => {
                        let current = project.entries.get(name).cloned();
                        if current.as_ref().map(|entry| {
                            (
                                entry.state,
                                entry.rev,
                                entry.wid.clone(),
                                entry.writer.clone(),
                                entry.contested,
                            )
                        }) != Some((*state, *rev, wid.clone(), writer.clone(), *contested))
                        {
                            return Err(Block::new("stale-state"));
                        }
                        match (state, found) {
                            (EntryState::Session, _) => match self.session().get(name) {
                                Some(value) if value.rev == *rev => Ok((
                                    Source::Session,
                                    Some(SecretBytes::copy_of(
                                        "session.copy",
                                        value.text.as_bytes(),
                                    )),
                                    Some(SecretBytes::new("digest", sha256(value.text.as_bytes()))),
                                    *rev,
                                )),
                                _ => Err(Block::because("session-ended", REASON_SESSION_ENDED)),
                            },
                            (_, Some(Err(StoreError::Unavailable(reason)))) => {
                                Err(Block::because("unavailable", reason))
                            }
                            (_, Some(Err(StoreError::Unreadable(reason)))) => {
                                Err(Block::because("unreadable", reason))
                            }
                            (EntryState::Pending, Some(Ok(None))) => {
                                // The writer stopped and its write isn't in the store now: forget
                                // the pending entry. Its call may still be processed later (a
                                // timed-out or interrupted request, after its stripe was
                                // released), so the name is orphaned and watched for a late write
                                // (P1): a late value is never usable (no entry names it) and is
                                // deleted by the sweep.
                                project.entries.remove(name);
                                project.orphans.insert(name.clone());
                                index::watch_late(index, name, now_ms);
                                if matches!(legacy_result, LegacyEval::Plain(_)) {
                                    // An interrupted move of claimed plain text: back to the plain text.
                                    let record_tag = legacy_key_owned
                                        .as_ref()
                                        .and_then(|(root_key, path)| {
                                            index
                                                .legacy
                                                .get_mut(root_key)
                                                .and_then(|records| records.get_mut(path))
                                        })
                                        .map(|record| {
                                            record.state = LegacyState::ClaimedLocal;
                                            record.target = None;
                                            record.tag.clone()
                                        });
                                    let env = legacy
                                        .and_then(|legacy| legacy.env.clone())
                                        .unwrap_or_default();
                                    Ok((
                                        Source::ClaimedLocal,
                                        Some(SecretBytes::from_string("legacy.text", env)),
                                        Some(SecretBytes::copy_of(
                                            "digest",
                                            record_tag.unwrap_or_default().as_bytes(),
                                        )),
                                        0,
                                    ))
                                } else {
                                    Ok((Source::None, None, None, 0))
                                }
                            }
                            (EntryState::Committed, Some(Ok(None))) => {
                                Err(Block::because("missing", REASON_MISSING))
                            }
                            (_, Some(Ok(Some(raw)))) => {
                                let (stored_rev, stored_wid, text) = parse_stored(&raw)
                                    .ok_or(Block::because("unreadable", REASON_UNREADABLE))?;
                                let identity = stored_wid == *wid;
                                let mut use_rev = *rev;
                                match state {
                                    EntryState::Committed => {
                                        if identity && (wid.is_some() || stored_rev >= *rev) {
                                            if *contested {
                                                if let Some(entry) = project.entries.get_mut(name) {
                                                    entry.contested = false;
                                                }
                                            }
                                        } else if stored_rev < *rev {
                                            return Ok(Err(Block::because("stale", REASON_STALE)
                                                .with(serde_json::json!({
                                                    "stored": stored_rev,
                                                    "expected": rev,
                                                    // Which exact value the person is shown: "use the
                                                    // stored copy" adopts only this one.
                                                    "storedDigest": hex(&sha256(raw.as_bytes())),
                                                }))));
                                        } else {
                                            return Ok(Err(Block::because(
                                                "unreadable",
                                                REASON_CONTESTED,
                                            )));
                                        }
                                    }
                                    _ => {
                                        let restores_prev = prev.as_ref().is_some_and(|prev| {
                                            prev.wid == stored_wid && prev.rev == stored_rev
                                        });
                                        if identity && !*contested {
                                            let mut entry = Entry::new(
                                                EntryState::Committed,
                                                *rev,
                                                &ident.path,
                                            );
                                            entry.wid = wid.clone();
                                            project.entries.insert(name.clone(), entry);
                                        } else if restores_prev && !*contested {
                                            let prev = prev.clone().unwrap_or(PrevValue {
                                                extra: Default::default(),
                                                rev: stored_rev,
                                                wid: None,
                                            });
                                            let mut entry = Entry::new(
                                                EntryState::Committed,
                                                prev.rev,
                                                &ident.path,
                                            );
                                            entry.wid = prev.wid.clone();
                                            project.entries.insert(name.clone(), entry);
                                            use_rev = prev.rev;
                                        } else if identity {
                                            let mut entry = Entry::new(
                                                EntryState::Committed,
                                                *rev,
                                                &ident.path,
                                            );
                                            entry.wid = wid.clone();
                                            project.entries.insert(name.clone(), entry);
                                        } else {
                                            return Ok(Err(Block::because(
                                                "unreadable",
                                                REASON_CONTESTED,
                                            )));
                                        }
                                    }
                                }
                                if matches!(legacy_result, LegacyEval::Plain(_)) {
                                    if let Some(record) =
                                        legacy_key_owned.as_ref().and_then(|(root_key, path)| {
                                            index
                                                .legacy
                                                .get_mut(root_key)
                                                .and_then(|records| records.get_mut(path))
                                        })
                                    {
                                        if record.state == LegacyState::Migrating {
                                            record.state = LegacyState::Migrated;
                                            legacy_view = Some(view(
                                                record,
                                                &ident.project,
                                                Some("finish-claim"),
                                            ));
                                        }
                                    }
                                }
                                Ok((
                                    Source::Credential,
                                    Some(text),
                                    Some(SecretBytes::new("digest", sha256(raw.as_bytes()))),
                                    use_rev,
                                ))
                            }
                            (_, None) => Err(Block::new("stale-state")),
                        }
                    }
                };
                let entry_now = Self::project(index, ident)
                    .entries
                    .get(&name)
                    .map(|entry| (entry.state, entry.rev, entry.wid.clone()));
                Ok(outcome.map(|outcome| (outcome, legacy_view, entry_now)))
            });
            drop(held);
            match result {
                Err(block) if matches!(block.code, "stale-state" | "lineage-changed") => {
                    stale += 1;
                    continue;
                }
                Err(block) => return Err(block),
                Ok(Err(block)) if matches!(block.code, "lineage-changed" | "stale-state") => {
                    stale += 1;
                    continue;
                }
                Ok(Err(block)) => return Err(block),
                Ok(Ok(((source, text, digest, rev), legacy_view, entry_now))) => {
                    let state = match source {
                        Source::None => "none",
                        Source::Credential => "secure",
                        Source::Session => "session",
                        Source::ClaimedLocal => "claimed-local",
                    };
                    let legacy_tag = if source == Source::ClaimedLocal {
                        legacy_view.as_ref().map(|view| view.tag.clone())
                    } else {
                        None
                    };
                    return Ok(Eval {
                        state,
                        source,
                        text,
                        digest,
                        rev,
                        name,
                        legacy: legacy_view,
                        legacy_tag,
                        entry: entry_now,
                    });
                }
            }
        }
        Err(Block::new("stale-state"))
    }

    /// Rule W: a credential-store mutation for `name`, inside its stripe, after re-verifying the
    /// operation's authority under the index locks. The store is never called under those locks.
    pub(crate) fn guarded<R>(
        &self,
        name: &str,
        verify: impl FnOnce(&Index) -> std::result::Result<(), Block>,
        op: impl FnOnce(&dyn Store) -> R,
    ) -> std::result::Result<R, Block> {
        self.guarded_keep(name, verify, op)
            .map(|(result, _stripe)| result)
    }

    /// `guarded`, keeping the stripe: the caller records the outcome (phase C) before any other
    /// writer, reader-resolver or sweeper can touch the name.
    pub(crate) fn guarded_keep<R>(
        &self,
        name: &str,
        verify: impl FnOnce(&Index) -> std::result::Result<(), Block>,
        op: impl FnOnce(&dyn Store) -> R,
    ) -> std::result::Result<(R, locks::StripeGuard<'_>), Block> {
        let stripe = self.stripes.acquire(name)?;
        self.index.locked(verify)??;
        locks::mark_verified(name);
        let result = op(self.store.as_ref());
        locks::clear_verified();
        Ok((result, stripe))
    }

    /// This process's identity for a write operation.
    pub(crate) fn writer(&self, op: &str) -> Owner {
        Owner {
            extra: Default::default(),
            instance: self.instance.id.clone(),
            op: op.to_owned(),
        }
    }

    /// Is the writer of a pending entry still running? `live` is a snapshot of this process's
    /// leases taken after the entry was observed (a writer registers its lease before recording
    /// its entry, so it can't be missing from the snapshot). Another process counts as running
    /// until its liveness lock is free. No writer recorded: not running.
    pub(crate) fn writer_live(&self, writer: &Option<Owner>, live: &BTreeSet<String>) -> bool {
        match writer {
            None => false,
            Some(writer) if writer.instance == self.instance.id => live.contains(&writer.op),
            Some(writer) => !instance::is_dead(&self.index.dir, &writer.instance),
        }
    }

    fn live_snapshot(&self) -> BTreeSet<String> {
        self.live_ops.lock().clone()
    }

    /// A contested entry is read only inside its name's stripe, after re-reading and validating the
    /// current index entry (lineage, project epoch and generation, state, revision, write identity,
    /// contested flag) under the index locks; never on an earlier observation.
    #[allow(clippy::too_many_arguments)]
    fn contested_read(
        &self,
        ident: &Ident,
        name: &str,
        lineage: &str,
        snapshot: &Snapshot,
        state: EntryState,
        rev: u64,
        wid: &Option<String>,
    ) -> std::result::Result<
        (
            std::result::Result<Option<SecretBytes>, StoreError>,
            locks::StripeGuard<'_>,
        ),
        Block,
    > {
        let stripe = self.stripes.acquire(name)?;
        let valid = self.index.locked(|index| {
            index.lineage == lineage
                && index.projects.get(&ident.project).is_some_and(|project| {
                    project.epoch == snapshot.epoch
                        && project.generation == snapshot.generation
                        && project.entries.get(name).is_some_and(|entry| {
                            entry.state == state
                                && entry.rev == rev
                                && entry.wid == *wid
                                && entry.contested
                        })
                })
        })?;
        if !valid {
            return Err(Block::new("stale-state"));
        }
        Ok((self.store.get(name), stripe))
    }

    /// The pending entry of a writer that has stopped: inside the name's stripe (so no write can
    /// land meanwhile), the entry is re-read and must be exactly the one observed (state,
    /// revision, write identity, writer, contested flag) in the same lineage, epoch and
    /// generation; only then is the store read. The stripe is returned and kept through phase C.
    #[allow(clippy::too_many_arguments)]
    fn pending_read(
        &self,
        ident: &Ident,
        name: &str,
        lineage: &str,
        snapshot: &Snapshot,
        rev: u64,
        wid: &Option<String>,
        writer: &Option<Owner>,
        contested: bool,
    ) -> std::result::Result<
        (
            std::result::Result<Option<SecretBytes>, StoreError>,
            locks::StripeGuard<'_>,
        ),
        Block,
    > {
        let stripe = self.stripes.acquire(name)?;
        let valid = self.index.locked(|index| {
            index.lineage == lineage
                && index.projects.get(&ident.project).is_some_and(|project| {
                    project.epoch == snapshot.epoch
                        && project.generation == snapshot.generation
                        && project.entries.get(name).is_some_and(|entry| {
                            entry.state == EntryState::Pending
                                && entry.rev == rev
                                && entry.wid == *wid
                                && entry.writer == *writer
                                && entry.contested == contested
                        })
                })
        })?;
        if !valid {
            return Err(Block::new("stale-state"));
        }
        Ok((self.store.get(name), stripe))
    }

    /// A writer claims its credential name: it stops being an orphan; a sweep reservation blocks.
    fn claim_name(index: &mut Index, key: &str, name: &str) -> std::result::Result<(), Block> {
        let reserved = index.sweeping.contains_key(name)
            || index
                .projects
                .get(key)
                .is_some_and(|project| project.sweeping.contains_key(name));
        if reserved {
            return Err(Block::new("cleanup-in-progress"));
        }
        // The writer takes an orphaned name over: no sweep may delete it from now on (it holds no
        // reservation, and the entry written next is a live reference). A tombstoned name is
        // never taken over: the writer is refused with `deletion-pending` until it is swept.
        if let Some(project) = index.projects.get_mut(key) {
            project.orphans.remove(name);
        }
        index.inherited_orphans.remove(name);
        Ok(())
    }

    pub(crate) fn save(
        &self,
        ident: &Ident,
        legacy: Option<&LegacyIn>,
        text: &str,
        expected_rev: u64,
        replace_token: Option<&str>,
    ) -> std::result::Result<Saved, Block> {
        if let Some(name) = duplicate_name(text) {
            return Err(Block::new("duplicate-name").with(serde_json::json!({ "name": name })));
        }
        self.register_seen(ident, legacy)?;
        self.maintenance_idle(locks::STRIPE_WAIT);
        let wid = new_wid();
        let op = new_op();
        // The lease exists before the pending entry, for as long as this save runs.
        let _lease = self.live_ops.register(&op);
        let writer = self.writer(&op);
        let filled = !text.trim().is_empty();
        let live = self.live_snapshot();
        // Phase A: gates, compare-and-swap, claim the name, record the write intent.
        let (name, rev, previous, lineage, snapshot, pending) = self.index.transact(|index| {
            let lineage = index.lineage.clone();
            let project = Self::project(index, ident).clone();
            Self::project_gate(&project, ident)?;
            if let LegacyEval::Blocked(block) = legacy_eval(index, ident, legacy) {
                if !matches!(block.code, "legacy-settled-elsewhere") {
                    return Err(block);
                }
            }
            let name = ident.name(&project.generation);
            if project.tombstones.contains(&name) {
                return Err(Block::new("deletion-pending"));
            }
            Self::claim_name(index, &ident.project, &name)?;
            let current = project.entries.get(&name).cloned();
            // Another writer's pending entry is never replaced while that writer runs.
            if let Some(entry) = &current {
                if entry.state == EntryState::Pending && self.writer_live(&entry.writer, &live) {
                    return Err(Block::new("write-in-progress"));
                }
            }
            let current_rev = current.as_ref().map(|entry| entry.rev).unwrap_or(0);
            if current_rev != expected_rev {
                return Err(Block::new("save-conflict"));
            }
            let rev = current_rev + 1;
            let pending = if filled {
                let mut pending = Entry::new(EntryState::Pending, rev, &ident.path);
                pending.wid = Some(wid.clone());
                pending.writer = Some(writer.clone());
                pending.prev = match &current {
                    Some(entry) if entry.state == EntryState::Committed => Some(PrevValue {
                        extra: Default::default(),
                        rev: entry.rev,
                        wid: entry.wid.clone(),
                    }),
                    Some(entry) if entry.state == EntryState::Pending => entry.prev.clone(),
                    _ => None,
                };
                Self::project(index, ident)
                    .entries
                    .insert(name.clone(), pending.clone());
                Some(pending)
            } else {
                None
            };
            Ok((
                name,
                rev,
                current,
                lineage,
                Snapshot {
                    epoch: project.epoch,
                    generation: project.generation.clone(),
                },
                pending,
            ))
        })?;
        let expected_entry = if filled {
            pending.clone()
        } else {
            previous.clone()
        };
        let key = ident.project.clone();
        let verify = |index: &Index| -> std::result::Result<(), Block> {
            if index.lineage != lineage {
                return Err(Block::new("lineage-changed"));
            }
            let project = index.projects.get(&key).ok_or(Block::new("stale-state"))?;
            if project.epoch != snapshot.epoch || project.generation != snapshot.generation {
                return Err(Block::new("stale-state"));
            }
            if !project.forget.is_empty() || !project.joiners.is_empty() {
                return Err(Block::new("forget-pending"));
            }
            if project.entries.get(&name) != expected_entry.as_ref() {
                return Err(Block::new("stale-state"));
            }
            Ok(())
        };
        // Phase B: an unreadable or contested entry may only be replaced with the token the
        // person saw.
        let existing = self.store.get(&name);
        let unreadable = match &existing {
            Err(StoreError::Unreadable(_)) => true,
            Ok(Some(raw)) => match parse_stored(raw) {
                None => true,
                Some((_, stored_wid, _)) => previous.as_ref().is_some_and(|entry| {
                    entry.state == EntryState::Committed && entry.wid != stored_wid
                }),
            },
            _ => false,
        };
        drop(existing);
        if unreadable {
            let token = self.store.unreadable_token(&name);
            if replace_token.is_none() || token.as_deref() != replace_token {
                self.restore_entry(ident, &name, previous.clone(), &wid);
                return Err(Block::new("replace-confirmation-needed")
                    .with(serde_json::json!({ "token": token })));
            }
            match self.guarded(&name, verify, |store| store.delete_all(&name)) {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {
                    self.restore_entry(ident, &name, previous.clone(), &wid);
                    return Err(Block::because("unavailable", REASON_REFUSED));
                }
                Err(block) => {
                    self.restore_entry(ident, &name, previous.clone(), &wid);
                    return Err(block);
                }
            }
        } else if replace_token.is_some() {
            // Nothing unreadable to replace any more: the person must look again.
            self.restore_entry(ident, &name, previous.clone(), &wid);
            return Err(Block::new("replace-token-stale"));
        }
        if !filled {
            let outcome = self.guarded_keep(&name, verify, |store| {
                store.delete(&name).and_then(|()| store.get(&name))
            });
            return match outcome {
                Err(block) => Err(block),
                Ok((Ok(None), _stripe)) => {
                    self.session().remove(&name);
                    self.index.transact(|index| {
                        if index.lineage != lineage {
                            return Err(Block::new("lineage-changed"));
                        }
                        let project = Self::project(index, ident);
                        // Only the entry this deletion was verified against.
                        if project.entries.get(&name) == previous.as_ref() {
                            project.entries.remove(&name);
                        }
                        Ok(())
                    })?;
                    self.maintenance.reset_backoff();
                    Ok(Saved {
                        state: "none",
                        rev: 0,
                        reason: None,
                    })
                }
                Ok((Ok(Some(_)), _stripe)) => Err(Block::because("unavailable", REASON_REFUSED)),
                Ok((Err(StoreError::Unavailable(reason)), _stripe))
                | Ok((Err(StoreError::Unreadable(reason)), _stripe)) => {
                    self.index.transact(|index| {
                        let project = Self::project(index, ident);
                        if project.entries.get(&name) != previous.as_ref() {
                            return Err(Block::new("stale-state"));
                        }
                        let mut entry = Entry::new(EntryState::Session, rev, &ident.path);
                        entry.wid = previous.as_ref().and_then(|entry| entry.wid.clone());
                        project.entries.insert(name.clone(), entry);
                        Ok(())
                    })?;
                    self.session().insert(
                        name.clone(),
                        SessionValue {
                            project: ident.project.clone(),
                            rev,
                            text: SecretBytes::from_string("session.text", String::new()),
                        },
                    );
                    Ok(Saved {
                        state: "session",
                        rev,
                        reason: None,
                    }
                    .reason(reason))
                }
            };
        }
        let value = encode_stored(rev, &wid, text);
        // The stripe is kept until phase C has recorded the outcome.
        let (written, _stripe) = match self.guarded_keep(&name, verify, |store| {
            store
                .set(&name, value.as_str())
                .and_then(|()| store.get(&name))
        }) {
            Ok(written) => written,
            Err(block) => {
                // No store call was made.
                self.restore_entry(ident, &name, previous.clone(), &wid);
                return Err(block);
            }
        };
        let ours = |entry: Option<&Entry>| {
            entry.is_some_and(|entry| {
                entry.state == EntryState::Pending
                    && entry.rev == rev
                    && entry.wid.as_deref() == Some(wid.as_str())
                    && entry.writer.as_ref() == Some(&writer)
            })
        };
        let verified = matches!(&written, Ok(Some(back)) if back.ct_eq(value.as_bytes()));
        // Phase C.
        if verified {
            self.session().remove(&name);
            self.index.transact(|index| {
                if index.lineage != lineage {
                    orphan_after_lineage_change(index, &name);
                    return Ok(Err(Block::new("lineage-changed")));
                }
                let project = Self::project(index, ident);
                if ours(project.entries.get(&name)) {
                    let mut committed = Entry::new(EntryState::Committed, rev, &ident.path);
                    committed.wid = Some(wid.clone());
                    project.entries.insert(name.clone(), committed);
                    Ok(Ok(()))
                } else {
                    // The entry was changed or removed meanwhile (a forget, a newer save): the
                    // value just written belongs to nobody, so it is orphaned in this same write
                    // (a no-op if a live entry names it; a forget's tombstone also covers it).
                    project.orphans.insert(name.clone());
                    Ok(Err(Block::new("stale-state")))
                }
            })??;
            self.maintenance.reset_backoff();
            return Ok(Saved {
                state: "secure",
                rev,
                reason: None,
            });
        }
        let reason = match written {
            Err(StoreError::Unavailable(reason)) | Err(StoreError::Unreadable(reason)) => reason,
            _ => REASON_MISMATCH,
        };
        // The store refused: keep it for this session only, recorded durably as session-only. The
        // write may have happened, so the identity is kept with the entry.
        let now_ms = self.clock.wall_ms();
        self.index.transact(|index| {
            if index.lineage != lineage {
                orphan_after_lineage_change(index, &name);
                index::watch_late(index, &name, now_ms);
                return Ok(Err(Block::new("lineage-changed")));
            }
            let project = Self::project(index, ident);
            if !ours(project.entries.get(&name)) {
                // The write may have happened (or still happen: a timed-out call) and the entry
                // is no longer ours: orphan the name and watch it for a late write (P1).
                project.orphans.insert(name.clone());
                index::watch_late(index, &name, now_ms);
                return Ok(Err(Block::new("stale-state")));
            }
            let mut entry = Entry::new(EntryState::Session, rev, &ident.path);
            entry.wid = Some(wid.clone());
            project.entries.insert(name.clone(), entry);
            Ok(Ok(()))
        })??;
        self.session().insert(
            name.clone(),
            SessionValue {
                project: ident.project.clone(),
                rev,
                text: SecretBytes::copy_of("session.text", text.as_bytes()),
            },
        );
        Ok(Saved {
            state: "session",
            rev,
            reason: None,
        }
        .reason(reason))
    }

    /// Undoes this save's own pending entry (only if it is still ours).
    fn restore_entry(&self, ident: &Ident, name: &str, previous: Option<Entry>, wid: &str) {
        let _ = self.index.transact(|index| {
            let project = Self::project(index, ident);
            let ours = project
                .entries
                .get(name)
                .is_some_and(|entry| entry.wid.as_deref() == Some(wid));
            if ours {
                match previous {
                    Some(entry) => project.entries.insert(name.to_owned(), entry),
                    None => project.entries.remove(name),
                };
            }
            Ok(())
        });
    }

    /// The person chose to use the copy in the store (an older one, or a contested one): read
    /// inside the name's stripe, then adopted with its own identity.
    pub(crate) fn use_stored(
        &self,
        ident: &Ident,
        stored_rev: u64,
        stored_digest: &str,
    ) -> std::result::Result<(), Block> {
        let name = self.index.transact(|index| {
            let project = Self::project(index, ident).clone();
            Self::project_gate(&project, ident)?;
            Ok(ident.name(&project.generation))
        })?;
        let _stripe = self.stripes.acquire(&name)?;
        let raw = self
            .store
            .get(&name)
            .map_err(|_| Block::because("unavailable", REASON_UNAVAILABLE))?
            .ok_or(Block::because("missing", REASON_MISSING))?;
        let (rev, wid, _) =
            parse_stored(&raw).ok_or(Block::because("unreadable", REASON_UNREADABLE))?;
        // Exactly the value the person was shown (read inside the stripe, so it can't change
        // before the adoption is recorded).
        let digest_matches =
            SecretBytes::new("use.digest", hex(&sha256(raw.as_bytes())).into_bytes())
                .ct_eq(stored_digest.as_bytes());
        drop(raw);
        if rev != stored_rev || !digest_matches {
            return Err(Block::new("stale-state"));
        }
        self.index.transact(|index| {
            let project = Self::project(index, ident).clone();
            Self::project_gate(&project, ident)?;
            let entry = project
                .entries
                .get(&name)
                .cloned()
                .ok_or(Block::new("stale-state"))?;
            if entry.state != EntryState::Committed || (entry.rev < stored_rev && !entry.contested)
            {
                return Err(Block::new("stale-state"));
            }
            let mut adopted = Entry::new(EntryState::Committed, stored_rev, &ident.path);
            adopted.wid = wid.clone();
            Self::project(index, ident)
                .entries
                .insert(name.clone(), adopted);
            Ok(())
        })
    }
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub state: &'static str,
    pub rev: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}
impl Saved {
    fn reason(mut self, reason: &'static str) -> Saved {
        self.reason = Some(reason);
        self
    }
}

// ---- old shared settings: explicit, per-path decisions ----

impl Runtime {
    fn with_record<T>(
        index: &mut Index,
        legacy: &LegacyIn,
        path: &str,
        change: impl FnOnce(&mut LegacyRecord) -> std::result::Result<T, Block>,
    ) -> std::result::Result<T, Block> {
        let record = index
            .legacy
            .get_mut(&legacy_root_key(&legacy.root))
            .and_then(|records| records.get_mut(path))
            .ok_or(Block::new("legacy-missing"))?;
        change(record)
    }

    pub(crate) fn legacy_status(
        &self,
        ident: &Ident,
        legacy: &LegacyIn,
    ) -> std::result::Result<Option<LegacyView>, Block> {
        self.index.transact(|index| {
            if legacy.present() {
                register(index, legacy, &ident.path);
            }
            Ok(index
                .legacy
                .get(&legacy_root_key(&legacy.root))
                .and_then(|records| records.get(&ident.path))
                .map(|record| view(record, &ident.project, None)))
        })
    }

    /// Claim (W1) or delete (W2) one path. Compare-and-swap on `(round, tag)` from `open`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn legacy_begin(
        &self,
        ident: &Ident,
        legacy: &LegacyIn,
        op: &str,
        round: u64,
        tag: &str,
        op_id: &str,
        allow_local: bool,
    ) -> std::result::Result<LegacyView, Block> {
        let kind = ident.kind().to_owned();
        let has_env = legacy
            .env
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
        self.maintenance_idle(locks::STRIPE_WAIT);
        let claim_wid = new_wid();
        // A claim is a write: its lease exists before its pending entry.
        let _lease = self.live_ops.register(op_id);
        let writer = self.writer(op_id);
        let live = self.live_snapshot();
        let plan = self.index.transact(|index| {
            let project = Self::project(index, ident).clone();
            Self::project_gate(&project, ident)?;
            let name = ident.name(&project.generation);
            if let Some(entry) = project.entries.get(&name) {
                if entry.state == EntryState::Pending && self.writer_live(&entry.writer, &live) {
                    return Err(Block::new("write-in-progress"));
                }
            }
            let now_tag = {
                let record = register(index, legacy, &ident.path);
                legacy::tag(&record.salt, legacy.args.as_deref(), legacy.env.as_deref())
            };
            let committed = project
                .entries
                .get(&name)
                .map(|entry| entry.state != EntryState::Pending)
                .unwrap_or(false);
            Self::with_record(index, legacy, &ident.path, |record| {
                if record.state != LegacyState::Open
                    || record.round != round
                    || record.tag != tag
                    || now_tag != tag
                {
                    return Err(Block::new("legacy-changed").with(
                        serde_json::to_value(view(record, &ident.project, None))
                            .unwrap_or_default(),
                    ));
                }
                record.op = Some(op_id.to_owned());
                record.by_kind = Some(kind.clone());
                record.by_project = Some(ident.project.clone());
                record.at = index::unix_now();
                match op {
                    "delete" => record.state = LegacyState::Deleting,
                    "claim" => {
                        if committed {
                            return Err(Block::new("legacy-claim-has-variables"));
                        }
                        record.state = LegacyState::Claiming;
                        record.target = Some(legacy::Target {
                            extra: Default::default(),
                            project: ident.project.clone(),
                            generation: project.generation.clone(),
                            name: name.clone(),
                        });
                    }
                    _ => return Err(Block::new("legacy-op-invalid")),
                }
                Ok(())
            })?;
            if op == "claim" && has_env {
                Self::claim_name(index, &ident.project, &name)?;
                let mut pending = Entry::new(EntryState::Pending, 1, &ident.path);
                pending.wid = Some(claim_wid.clone());
                pending.writer = Some(writer.clone());
                Self::project(index, ident)
                    .entries
                    .insert(name.clone(), pending);
            }
            Ok((
                name,
                index.lineage.clone(),
                Snapshot {
                    epoch: project.epoch,
                    generation: project.generation.clone(),
                },
            ))
        })?;
        if op == "delete" {
            return self.legacy_view(ident, legacy);
        }
        // Claim, phase B: move the variables into this project's credential, verified.
        let (name, lineage, snapshot) = plan;
        let mut held: Option<locks::StripeGuard<'_>> = None;
        let outcome = if has_env {
            let value = encode_stored(1, &claim_wid, legacy.env.as_deref().unwrap_or(""));
            let key = ident.project.clone();
            let root_key = legacy_root_key(&legacy.root);
            let path = ident.path.clone();
            let verify = |index: &Index| -> std::result::Result<(), Block> {
                if index.lineage != lineage {
                    return Err(Block::new("lineage-changed"));
                }
                let project = index.projects.get(&key).ok_or(Block::new("stale-state"))?;
                if project.epoch != snapshot.epoch
                    || project.generation != snapshot.generation
                    || !project.forget.is_empty()
                    || !project.joiners.is_empty()
                {
                    return Err(Block::new("stale-state"));
                }
                let ours = project.entries.get(&name).is_some_and(|entry| {
                    entry.state == EntryState::Pending
                        && entry.wid.as_deref() == Some(claim_wid.as_str())
                        && entry.writer.as_ref() == Some(&writer)
                });
                let record_ok = index
                    .legacy
                    .get(&root_key)
                    .and_then(|records| records.get(&path))
                    .is_some_and(|record| {
                        record.state == LegacyState::Claiming
                            && record.op.as_deref() == Some(op_id)
                            && record.target.as_ref().map(|t| t.name.as_str())
                                == Some(name.as_str())
                    });
                if ours && record_ok {
                    Ok(())
                } else {
                    Err(Block::new("stale-state"))
                }
            };
            match self.guarded_keep(&name, verify, |store| {
                store
                    .set(&name, value.as_str())
                    .and_then(|()| store.get(&name))
            }) {
                Ok((written, stripe)) => {
                    held = Some(stripe);
                    match written {
                        Ok(Some(back)) if back.ct_eq(value.as_bytes()) => Ok(()),
                        Ok(_) => Err(REASON_MISMATCH),
                        Err(StoreError::Unavailable(reason))
                        | Err(StoreError::Unreadable(reason)) => Err(reason),
                    }
                }
                Err(block) if block.code == "credential-busy" => Err(REASON_BUSY),
                Err(block) => return Err(block),
            }
        } else {
            Ok(())
        };
        // The record's outcome is written in all cases; a refusal is reported after it is durable.
        let now_ms = self.clock.wall_ms();
        let refusal = self.index.transact(|index| {
            if index.lineage != lineage {
                if has_env {
                    orphan_after_lineage_change(index, &name);
                    index::watch_late(index, &name, now_ms);
                }
                return Ok(Some(Block::new("lineage-changed")));
            }
            // Phase C re-checks everything the claim's authority rests on. Anything else (a forget
            // isolated meanwhile, a new generation, another operation on the record) wins: the
            // record is left exactly as it is now and the written value, if any, is orphaned.
            let root_key = legacy_root_key(&legacy.root);
            let record_ours = index
                .legacy
                .get(&root_key)
                .and_then(|records| records.get(&ident.path))
                .is_some_and(|record| {
                    record.state == LegacyState::Claiming
                        && record.op.as_deref() == Some(op_id)
                        && record.target.as_ref().map(|t| t.name.as_str()) == Some(name.as_str())
                });
            let project_ok = index.projects.get(&ident.project).is_some_and(|project| {
                project.epoch == snapshot.epoch
                    && project.generation == snapshot.generation
                    && project.forget.is_empty()
                    && project.joiners.is_empty()
            });
            let entry_ours = !has_env
                || index
                    .projects
                    .get(&ident.project)
                    .and_then(|project| project.entries.get(&name))
                    .is_some_and(|entry| {
                        entry.state == EntryState::Pending
                            && entry.wid.as_deref() == Some(claim_wid.as_str())
                            && entry.writer.as_ref() == Some(&writer)
                    });
            if !(record_ours && project_ok && entry_ours) {
                if has_env {
                    let project = Self::project(index, ident);
                    if entry_ours {
                        project.entries.remove(&name);
                    }
                    project.orphans.insert(name.clone());
                    index::watch_late(index, &name, now_ms);
                }
                return Ok(Some(Block::new("legacy-claim-interrupted")));
            }
            let project = Self::project(index, ident);
            match outcome {
                Ok(()) => {
                    if has_env {
                        let mut entry = Entry::new(EntryState::Committed, 1, &ident.path);
                        entry.wid = Some(claim_wid.clone());
                        project.entries.insert(name.clone(), entry);
                    }
                    Self::with_record(index, legacy, &ident.path, |record| {
                        record.state = LegacyState::Migrated;
                        Ok(None)
                    })
                }
                Err(reason) => {
                    if project.entries.remove(&name).is_some() {
                        project.orphans.insert(name.clone());
                        index::watch_late(index, &name, now_ms);
                    }
                    Self::with_record(index, legacy, &ident.path, |record| {
                        record.target = None;
                        if allow_local {
                            record.state = LegacyState::ClaimedLocal;
                            Ok(None)
                        } else {
                            record.state = LegacyState::Open;
                            record.round += 1;
                            record.op = None;
                            record.by_kind = None;
                            record.by_project = None;
                            Ok(Some(
                                Block::because("unavailable", reason)
                                    .with(serde_json::json!({ "localPossible": true })),
                            ))
                        }
                    })
                }
            }
        })?;
        drop(held);
        if let Some(block) = refusal {
            return Err(block);
        }
        self.request_maintenance();
        self.legacy_view(ident, legacy)
    }

    fn legacy_view(
        &self,
        ident: &Ident,
        legacy: &LegacyIn,
    ) -> std::result::Result<LegacyView, Block> {
        self.index.transact(|index| {
            Self::with_record(index, legacy, &ident.path, |record| {
                Ok(view(record, &ident.project, None))
            })
        })
    }

    /// May the page remove this path from the old key now? Only for the operation that owns it, in
    /// `migrated`, `deleting` or `forgotten-local`, and never in a conflict.
    pub(crate) fn legacy_check(
        &self,
        legacy_root: &str,
        path: &str,
        op_id: &str,
    ) -> std::result::Result<bool, Block> {
        self.index.transact(|index| {
            Ok(index
                .legacy
                .get(&legacy_root_key(legacy_root))
                .and_then(|records| records.get(path))
                .is_some_and(|record| {
                    record.op.as_deref() == Some(op_id)
                        && matches!(
                            record.state,
                            LegacyState::Migrated
                                | LegacyState::Deleting
                                | LegacyState::ForgottenLocal
                        )
                }))
        })
    }

    /// The page removed the path: `migrated` → `claimed`, `deleting` / `forgotten-local` → `deleted`.
    pub(crate) fn legacy_finish(
        &self,
        legacy_root: &str,
        path: &str,
        op_id: &str,
    ) -> std::result::Result<String, Block> {
        self.index.transact(|index| {
            let record = index
                .legacy
                .get_mut(&legacy_root_key(legacy_root))
                .and_then(|records| records.get_mut(path))
                .ok_or(Block::new("legacy-missing"))?;
            if record.op.as_deref() != Some(op_id) {
                return Err(Block::new("legacy-changed"));
            }
            record.state = match record.state {
                LegacyState::Migrated | LegacyState::Claimed => LegacyState::Claimed,
                LegacyState::Deleting | LegacyState::ForgottenLocal | LegacyState::Deleted => {
                    LegacyState::Deleted
                }
                _ => return Err(Block::new("legacy-changed")),
            };
            Ok(record.state.code().to_owned())
        })
    }

    /// Cancels an unfinished claim or delete while the old data is still there (tag matches). A
    /// claim's partly written credential is tombstoned only under its own generation.
    pub(crate) fn legacy_cancel(
        &self,
        ident: &Ident,
        legacy: &LegacyIn,
    ) -> std::result::Result<LegacyView, Block> {
        self.index.transact(|index| {
            let target = {
                let record = index
                    .legacy
                    .get(&legacy_root_key(&legacy.root))
                    .and_then(|records| records.get(&ident.path))
                    .ok_or(Block::new("legacy-missing"))?;
                if !matches!(record.state, LegacyState::Claiming | LegacyState::Deleting)
                    || legacy::tag(&record.salt, legacy.args.as_deref(), legacy.env.as_deref())
                        != record.tag
                {
                    return Err(Block::new("legacy-cancel-not-allowed"));
                }
                record.target.clone()
            };
            if let Some(target) = target {
                if let Some(project) = index.projects.get_mut(&target.project) {
                    if project.generation == target.generation
                        && project.entries.remove(&target.name).is_some()
                    {
                        project.orphans.insert(target.name.clone());
                    }
                }
            }
            Self::with_record(index, legacy, &ident.path, |record| {
                record.state = LegacyState::Open;
                record.round += 1;
                record.op = None;
                record.by_kind = None;
                record.by_project = None;
                record.target = None;
                Ok(view(record, &ident.project, None))
            })
        })
    }

    pub(crate) fn legacy_decline(
        &self,
        ident: &Ident,
        legacy: &LegacyIn,
        round: u64,
        tag: &str,
    ) -> std::result::Result<LegacyView, Block> {
        self.index.transact(|index| {
            register(index, legacy, &ident.path);
            Self::with_record(index, legacy, &ident.path, |record| {
                let now = legacy::tag(&record.salt, legacy.args.as_deref(), legacy.env.as_deref());
                if record.state != LegacyState::Open
                    || record.round != round
                    || record.tag != tag
                    || now != tag
                {
                    return Err(Block::new("legacy-changed"));
                }
                record
                    .declined_by
                    .insert(ident.project.clone(), tag.to_owned());
                Ok(view(record, &ident.project, None))
            })
        })
    }

    pub(crate) fn legacy_acknowledge(
        &self,
        ident: &Ident,
        legacy_root: &str,
    ) -> std::result::Result<(), Block> {
        self.index.transact(|index| {
            if let Some(record) = index
                .legacy
                .get_mut(&legacy_root_key(legacy_root))
                .and_then(|records| records.get_mut(&ident.path))
            {
                if matches!(
                    record.state,
                    LegacyState::Claimed | LegacyState::Deleted | LegacyState::ClaimedLocal
                ) {
                    record.acknowledged_by.insert(ident.project.clone());
                }
            }
            Ok(())
        })
    }

    /// The old data changed: start a new round for it, by explicit action, compare-and-swap.
    pub(crate) fn legacy_reregister(
        &self,
        ident: &Ident,
        legacy: &LegacyIn,
        expected_tag: &str,
    ) -> std::result::Result<LegacyView, Block> {
        self.index.transact(|index| {
            Self::with_record(index, legacy, &ident.path, |record| {
                let owner = record.by_project.as_deref() == Some(ident.project.as_str());
                let allowed = matches!(
                    record.state,
                    LegacyState::Open | LegacyState::Claimed | LegacyState::Deleted
                ) || (record.state == LegacyState::ClaimedLocal && owner);
                if !allowed || record.tag != expected_tag {
                    return Err(Block::new("legacy-reregister-not-allowed"));
                }
                record
                    .history
                    .insert(record.round, record.state.code().to_owned());
                let salt = legacy::new_salt();
                record.tag = legacy::tag(&salt, legacy.args.as_deref(), legacy.env.as_deref());
                record.salt = salt;
                record.round += 1;
                record.state = LegacyState::Open;
                record.op = None;
                record.by_kind = None;
                record.by_project = None;
                record.target = None;
                record.declined_by.clear();
                record.acknowledged_by.clear();
                Ok(view(record, &ident.project, None))
            })
        })
    }

    /// Resolves a merge conflict by explicit choice. `legacy` carries the data if it's still there.
    pub(crate) fn legacy_resolve(
        &self,
        ident: &Ident,
        legacy: &LegacyIn,
        choice: &str,
        op_id: &str,
    ) -> std::result::Result<LegacyView, Block> {
        self.index.transact(|index| {
            let record = index
                .legacy
                .get(&legacy_root_key(&legacy.root))
                .and_then(|records| records.get(&ident.path))
                .cloned()
                .ok_or(Block::new("legacy-missing"))?;
            if record.state != LegacyState::Conflict {
                return Err(Block::new("legacy-changed"));
            }
            let present = legacy.present()
                && record.candidates.iter().any(|candidate| {
                    legacy::tag(
                        &candidate.salt,
                        legacy.args.as_deref(),
                        legacy.env.as_deref(),
                    ) == candidate.tag
                });
            let committed_claim = record
                .candidates
                .iter()
                .find(|candidate| {
                    matches!(
                        candidate.state,
                        LegacyState::Migrated | LegacyState::Claimed
                    ) && candidate.target.as_ref().is_some_and(|target| {
                        index.projects.get(&target.project).is_some_and(|project| {
                            project.generation == target.generation
                                && project
                                    .entries
                                    .get(&target.name)
                                    .is_some_and(|entry| entry.state == EntryState::Committed)
                        })
                    })
                })
                .cloned();
            let tombstone_targets = |index: &mut Index, keep: Option<&legacy::Target>| {
                for candidate in &record.candidates {
                    if let Some(target) = &candidate.target {
                        if Some(target) == keep {
                            continue;
                        }
                        if let Some(project) = index.projects.get_mut(&target.project) {
                            if project.generation == target.generation
                                && project.entries.remove(&target.name).is_some()
                            {
                                project.tombstones.insert(target.name.clone());
                            }
                        }
                    }
                }
            };
            let base = record.candidates.first().cloned().unwrap_or_default();
            let round = record
                .candidates
                .iter()
                .map(|candidate| candidate.round)
                .max()
                .unwrap_or(record.round)
                + 1;
            let mut next = LegacyRecord {
                extra: record.extra.clone(),
                round,
                salt: base.salt.clone(),
                tag: base.tag.clone(),
                root: legacy.root.clone(),
                at: index::unix_now(),
                ..Default::default()
            };
            match (choice, present) {
                ("cancel-both", true) => {
                    tombstone_targets(index, None);
                    next.state = LegacyState::Open;
                }
                ("delete", true) => {
                    tombstone_targets(index, None);
                    next.state = LegacyState::Deleting;
                    next.op = Some(op_id.to_owned());
                    next.by_kind = Some(ident.kind().to_owned());
                    next.by_project = Some(ident.project.clone());
                }
                ("use-for-claimer", true) => {
                    let mine = record
                        .candidates
                        .iter()
                        .find(|candidate| {
                            candidate.by_project.as_deref() == Some(ident.project.as_str())
                                && candidate.state.code() != "deleting"
                        })
                        .cloned()
                        .ok_or(Block::new("legacy-resolve-not-allowed"))?;
                    tombstone_targets(index, mine.target.as_ref());
                    next = LegacyRecord {
                        extra: Default::default(),
                        round,
                        ..mine
                    };
                }
                ("keep-claimed", false) => {
                    let claim = committed_claim.ok_or(Block::new("legacy-resolve-not-allowed"))?;
                    tombstone_targets(index, claim.target.as_ref());
                    next = LegacyRecord {
                        extra: Default::default(),
                        round,
                        state: LegacyState::Claimed,
                        ..claim
                    };
                }
                ("treat-deleted", false) | ("acknowledge", false) => {
                    if choice == "acknowledge" && committed_claim.is_some() {
                        return Err(Block::new("legacy-resolve-not-allowed"));
                    }
                    tombstone_targets(index, None);
                    next.state = LegacyState::Deleted;
                    next.by_kind = Some(ident.kind().to_owned());
                    next.by_project = Some(ident.project.clone());
                }
                _ => return Err(Block::new("legacy-resolve-not-allowed")),
            }
            let result = view(&next, &ident.project, None);
            index
                .legacy
                .entry(legacy_root_key(&legacy.root))
                .or_default()
                .insert(ident.path.clone(), next);
            Ok(result)
        })
    }
}

// ---- the app's runtime and commands ----

struct AppProbes {
    app: AppHandle,
}

/// A local project's identity. An existing folder is canonicalised; a folder that no longer
/// exists (a project being deleted) keeps its absolute path as given. Every caller passes the
/// canonical path Still stored for the project (`projects::canonical`, `workspace::root`), so the
/// identity is the same before and after the folder is deleted (P3).
pub(crate) fn canonical_local_root(root: &str) -> std::result::Result<String, Block> {
    if let Ok(path) = crate::workspace::folder(root) {
        return Ok(crate::projects::canonical(&path));
    }
    let path = Path::new(root);
    if path.is_absolute() {
        Ok(crate::projects::canonical(path))
    } else {
        Err(Block::new("path-invalid"))
    }
}

impl Probes for AppProbes {
    fn canonical_root(&self, root: &str) -> std::result::Result<String, Block> {
        canonical_local_root(root)
    }
    fn destination(&self, host_id: &str) -> std::result::Result<dest::Destination, Block> {
        crate::ssh::effective_destination(&self.app, host_id)
    }
    fn docker(&self, root: &str) -> std::result::Result<dest::DockerIdentity, Block> {
        let path = crate::workspace::folder(root).map_err(|_| Block::new("path-invalid"))?;
        crate::container::daemon_identity(&path)
    }
    fn dotenv(&self) -> std::result::Result<bool, Block> {
        let store = self.app.state::<crate::config::Store>();
        let value = store
            .read(|config| config.settings.get("loadDotEnv").cloned())
            .map_err(|_| Block::new("settings-invalid"))?;
        match value {
            None | Some(serde_json::Value::Null) => Ok(true),
            Some(serde_json::Value::Bool(value)) => Ok(value),
            Some(_) => Err(Block::new("settings-invalid")),
        }
    }
}

static RUNTIME: OnceLock<Arc<Runtime>> = OnceLock::new();

pub(crate) fn runtime(app: &AppHandle) -> Arc<Runtime> {
    RUNTIME
        .get_or_init(|| {
            // F21: the record lives in the local (non-roaming) app data folder.
            let dir = app
                .path()
                .app_local_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("dev.still.editor"));
            // A record left in the roaming folder by an earlier build (Windows) moves here once.
            if let Ok(roaming) = app.path().app_data_dir() {
                if roaming != dir {
                    let _ = std::fs::create_dir_all(&dir);
                    for name in ["run-env-index.json", "run-env-index.bak.json"] {
                        let (from, to) = (roaming.join(name), dir.join(name));
                        if from.exists() && !to.exists() {
                            let _ = std::fs::rename(&from, &to);
                        }
                    }
                }
            }
            Runtime::new(
                Box::new(store::Keyring {
                    service: SERVICE.into(),
                }),
                dir,
                Box::new(AppProbes { app: app.clone() }),
                Box::new(SystemClock),
            )
        })
        .clone()
}

/// Called when the app exits: every ticket in this process is dropped (zeroed).
pub fn shutdown() {
    if let Some(runtime) = RUNTIME.get() {
        runtime.tickets.clear();
        runtime.session().clear();
    }
}

/// Keeps AI keys and database passwords where they were. Turning on the Secret Service feature for
/// run variables would otherwise make it keyring's default on Linux too.
pub fn keep_default_store() {
    #[cfg(target_os = "linux")]
    keyring::set_default_credential_builder(keyring::keyutils::default_credential_builder());
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::result::Result<T, Block> + Send + 'static,
) -> std::result::Result<T, Block> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| Err(Block::new("internal")))
}

#[tauri::command]
pub async fn run_env_index_open(
    app: AppHandle,
    evidence: index::Evidence,
) -> std::result::Result<index::IndexState, Block> {
    let runtime = runtime(&app);
    blocking(move || {
        runtime.index.open(&evidence);
        runtime.index.state()
    })
    .await
}

#[tauri::command]
pub async fn run_env_index_state(app: AppHandle) -> std::result::Result<index::IndexState, Block> {
    let runtime = runtime(&app);
    blocking(move || runtime.index.state()).await
}

#[tauri::command]
pub async fn run_env_index_choose(
    app: AppHandle,
    args: index::ChooseArgs,
) -> std::result::Result<index::ChooseOutcome, Block> {
    let runtime = runtime(&app);
    blocking(move || runtime.index.choose(&args)).await
}

/// The person's explicit decision to delete the saved variables that only replaced records refer
/// to (after which those records can no longer be chosen).
#[tauri::command]
pub async fn run_env_index_discard_retained(
    app: AppHandle,
) -> std::result::Result<index::IndexState, Block> {
    let runtime = runtime(&app);
    blocking(move || {
        runtime.index.discard_retained()?;
        runtime.request_maintenance();
        runtime.index.state()
    })
    .await
}

/// The dialog's view of a file: state, the variables for editing, the revision for a save.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspect {
    pub state: &'static str,
    pub block: Option<Block>,
    /// N6: held as a secret, zeroed when dropped (serialised as text for the page).
    pub text: Option<secret::SecretText>,
    pub rev: u64,
    pub dotenv: bool,
    pub destination: Option<String>,
    pub legacy: Option<LegacyView>,
    pub revision: Option<index::Revision>,
}

impl std::fmt::Debug for Inspect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Inspect {{ state: {:?}, block: {:?}, text: [redacted], rev: {} }}",
            self.state, self.block, self.rev
        )
    }
}

pub(crate) fn inspect(
    runtime: &Runtime,
    file: &FileRef,
    legacy: Option<&LegacyIn>,
) -> std::result::Result<Inspect, Block> {
    let ident = runtime.ident(file)?;
    runtime.rebind_recover(&ident);
    runtime.request_maintenance();
    let dotenv = runtime.probes.dotenv().unwrap_or(true);
    let destination = ident
        .destination
        .as_ref()
        .map(|destination| destination.display());
    let current_rev = runtime
        .index
        .transact(|index| {
            Ok(index
                .projects
                .get(&ident.project)
                .and_then(|project| {
                    project
                        .entries
                        .get(&ident.name(&project.generation))
                        .map(|entry| entry.rev)
                })
                .unwrap_or(0))
        })
        .unwrap_or(0);
    match runtime.evaluate(&ident, legacy) {
        Ok(eval) => Ok(Inspect {
            state: eval.state,
            block: None,
            text: eval.text.as_ref().map(|text| {
                secret::SecretText(SecretBytes::copy_of("inspect.text", text.as_bytes()))
            }),
            rev: if eval.source == Source::ClaimedLocal {
                current_rev
            } else {
                eval.rev.max(current_rev)
            },
            dotenv,
            destination,
            legacy: eval.legacy.clone(),
            revision: runtime.index.revision(),
        }),
        Err(mut block) => {
            if block.code == "unreadable" {
                let name = runtime
                    .index
                    .transact(|index| {
                        Ok(index
                            .projects
                            .get(&ident.project)
                            .map(|project| ident.name(&project.generation)))
                    })
                    .ok()
                    .flatten();
                let token = name.and_then(|name| runtime.store.unreadable_token(&name));
                block.detail = Some(serde_json::json!({ "token": token }));
            }
            Ok(Inspect {
                state: block.code,
                block: Some(block),
                text: None,
                rev: current_rev,
                dotenv,
                destination,
                legacy: None,
                revision: runtime.index.revision(),
            })
        }
    }
}

#[tauri::command]
pub async fn run_env_inspect(
    app: AppHandle,
    file: FileRef,
    legacy: Option<LegacyIn>,
) -> std::result::Result<Inspect, Block> {
    let runtime = runtime(&app);
    blocking(move || inspect(&runtime, &file, legacy.as_ref())).await
}

#[tauri::command]
pub async fn run_env_save(
    app: AppHandle,
    file: FileRef,
    legacy: Option<LegacyIn>,
    text: String,
    expected_rev: u64,
    replace_token: Option<String>,
) -> std::result::Result<Saved, Block> {
    let runtime = runtime(&app);
    let text = SecretBytes::from_string("ipc.text", text);
    blocking(move || {
        let ident = runtime.ident(&file)?;
        runtime.save(
            &ident,
            legacy.as_ref(),
            text.as_str(),
            expected_rev,
            replace_token.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn run_env_use_stored(
    app: AppHandle,
    file: FileRef,
    stored_rev: u64,
    stored_digest: String,
) -> std::result::Result<(), Block> {
    let runtime = runtime(&app);
    blocking(move || {
        let ident = runtime.ident(&file)?;
        runtime.use_stored(&ident, stored_rev, &stored_digest)
    })
    .await
}

#[tauri::command]
pub async fn run_env_rebind(
    app: AppHandle,
    file: FileRef,
    mode: String,
    expected_old: Option<String>,
    expected_new: String,
) -> std::result::Result<(), Block> {
    let runtime = runtime(&app);
    blocking(move || {
        let ident = runtime.ident(&file)?;
        if !matches!(mode.as_str(), "copy" | "fresh" | "delete") {
            return Err(Block::new("rebind-mode-invalid"));
        }
        runtime.rebind(&ident, &mode, expected_old.as_deref(), &expected_new)
    })
    .await
}

pub use forget::ForgetArgs;

/// Every forget command returns the operation's full status with the record's revision.
/// Tells every window that a forget operation changed (they refresh their attention set).
fn forget_changed(app: &AppHandle, result: &std::result::Result<serde_json::Value, Block>) {
    if result.is_ok() {
        let _ = app.emit("run-env-forget-changed", ());
    }
}

fn with_revision(
    runtime: &Runtime,
    status: std::result::Result<forget::OpStatus, Block>,
) -> std::result::Result<serde_json::Value, Block> {
    let status = status?;
    let mut value = serde_json::to_value(&status).map_err(|_| Block::new("internal"))?;
    value["revision"] = serde_json::to_value(runtime.index.revision()).unwrap_or_default();
    Ok(value)
}

#[tauri::command]
pub async fn run_env_forget_request(
    app: AppHandle,
    args: ForgetArgs,
) -> std::result::Result<serde_json::Value, Block> {
    let runtime = runtime(&app);
    let result = blocking(move || with_revision(&runtime, runtime.forget_request(&args))).await;
    forget_changed(&app, &result);
    result
}
#[tauri::command]
pub async fn run_env_forget_cancel(
    app: AppHandle,
    args: ForgetArgs,
) -> std::result::Result<serde_json::Value, Block> {
    let runtime = runtime(&app);
    let result = blocking(move || with_revision(&runtime, runtime.forget_cancel(&args))).await;
    forget_changed(&app, &result);
    result
}
#[tauri::command]
pub async fn run_env_forget_isolate(
    app: AppHandle,
    args: ForgetArgs,
) -> std::result::Result<serde_json::Value, Block> {
    let runtime = runtime(&app);
    let result = blocking(move || with_revision(&runtime, runtime.forget_isolate(&args))).await;
    forget_changed(&app, &result);
    result
}
#[tauri::command]
pub async fn run_env_forget_confirm(
    app: AppHandle,
    args: ForgetArgs,
) -> std::result::Result<serde_json::Value, Block> {
    let runtime = runtime(&app);
    let result = blocking(move || with_revision(&runtime, runtime.forget_confirm(&args))).await;
    forget_changed(&app, &result);
    result
}
#[tauri::command]
pub async fn run_env_forget_folder(
    app: AppHandle,
    args: ForgetArgs,
) -> std::result::Result<serde_json::Value, Block> {
    let runtime = runtime(&app);
    let result = blocking(move || with_revision(&runtime, runtime.forget_folder(&args))).await;
    forget_changed(&app, &result);
    result
}
/// Kept for the page's "withdraw" wording: the same as reporting the folder not trashed.
#[tauri::command]
pub async fn run_env_forget_withdraw(
    app: AppHandle,
    mut args: ForgetArgs,
) -> std::result::Result<serde_json::Value, Block> {
    let runtime = runtime(&app);
    args.value = Some("notTrashed".into());
    let result = blocking(move || with_revision(&runtime, runtime.forget_folder(&args))).await;
    forget_changed(&app, &result);
    result
}
#[tauri::command]
pub async fn run_env_forget_acknowledge(
    app: AppHandle,
    args: ForgetArgs,
) -> std::result::Result<serde_json::Value, Block> {
    let runtime = runtime(&app);
    let result = blocking(move || with_revision(&runtime, runtime.forget_acknowledge(&args))).await;
    forget_changed(&app, &result);
    result
}
#[tauri::command]
pub async fn run_env_forget_status(
    app: AppHandle,
    op_ids: Vec<String>,
) -> std::result::Result<serde_json::Value, Block> {
    let runtime = runtime(&app);
    blocking(move || runtime.forget_status(&op_ids)).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyArgs {
    pub file: FileRef,
    pub legacy: LegacyIn,
    pub op: Option<String>,
    pub op_id: Option<String>,
    pub round: Option<u64>,
    pub tag: Option<String>,
    pub allow_local: Option<bool>,
    pub choice: Option<String>,
}

#[tauri::command]
pub async fn run_env_legacy(
    app: AppHandle,
    action: String,
    args: LegacyArgs,
) -> std::result::Result<serde_json::Value, Block> {
    let runtime = runtime(&app);
    blocking(move || {
        let ident = runtime.ident(&args.file)?;
        let legacy = &args.legacy;
        let value = match action.as_str() {
            "status" => serde_json::to_value(runtime.legacy_status(&ident, legacy)?),
            "begin" => serde_json::to_value(runtime.legacy_begin(
                &ident,
                legacy,
                args.op.as_deref().unwrap_or(""),
                args.round.unwrap_or(0),
                args.tag.as_deref().unwrap_or(""),
                args.op_id.as_deref().unwrap_or(""),
                args.allow_local.unwrap_or(false),
            )?),
            "check" => serde_json::to_value(runtime.legacy_check(
                &legacy.root,
                &ident.path,
                args.op_id.as_deref().unwrap_or(""),
            )?),
            "finish" => serde_json::to_value(runtime.legacy_finish(
                &legacy.root,
                &ident.path,
                args.op_id.as_deref().unwrap_or(""),
            )?),
            "cancel" => serde_json::to_value(runtime.legacy_cancel(&ident, legacy)?),
            "decline" => serde_json::to_value(runtime.legacy_decline(
                &ident,
                legacy,
                args.round.unwrap_or(0),
                args.tag.as_deref().unwrap_or(""),
            )?),
            "acknowledge" => {
                serde_json::to_value(runtime.legacy_acknowledge(&ident, &legacy.root)?)
            }
            "reregister" => serde_json::to_value(runtime.legacy_reregister(
                &ident,
                legacy,
                args.tag.as_deref().unwrap_or(""),
            )?),
            "resolve" => serde_json::to_value(runtime.legacy_resolve(
                &ident,
                legacy,
                args.choice.as_deref().unwrap_or(""),
                args.op_id.as_deref().unwrap_or(""),
            )?),
            _ => return Err(Block::new("legacy-op-invalid")),
        };
        value.map_err(|_| Block::new("internal"))
    })
    .await
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_fixes;
#[cfg(test)]
mod tests_index;
#[cfg(test)]
mod tests_launch;
#[cfg(test)]
mod tests_legacy;
#[cfg(test)]
mod tests_r9;
