//! The index of run-variable credentials (`run-env-index.json`, with `run-env-index.bak.json`).
//!
//! It holds credential names (hashes), their state, revision and write identity, each project's
//! generation, epoch, tombstones, orphans, forget operations and settlements, rebind attempts,
//! sweep reservations, the per-path records for old shared settings, and non-secret destination
//! labels. No values.
//!
//! Every change happens under an in-process mutex and an exclusive lock on `run-env-index.lock`
//! (other Still processes take it too), on a fresh read of both files, and is written durably:
//! temp file, fsync, rename, folder fsync (not on Windows), read back; first the main file, then the
//! backup. A write is "committed" once the main file is renamed and read back; a backup failure is
//! repaired later. A write whose outcome can't be told is resolved by re-reading under the lock.
//!
//! Each record has a lineage (random) and the lineages it replaced (`predecessors`). Sequence
//! numbers only order states within one lineage; a new lineage is accepted only when it names the
//! current one as a predecessor, or when the person chooses it. Copies of one lineage that disagree
//! are merged by rules that never undo a forget and never drop a tombstone.

use super::instance::Owner;
use super::legacy::{LegacyRecord, LegacyState};
use super::*;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::time::{Duration, Instant};

pub(crate) const LOCK_WAIT: Duration = Duration::from_secs(5);
const DONE_KEEP: usize = 256;
const DONE_DAYS: u64 = 180;
const PREDECESSORS_KEEP: usize = 64;
/// How many set-aside records are read back (newest first).
const REPLACED_KEEP: usize = 32;
const REPAIR_BACKOFF: Duration = Duration::from_secs(300);

/// Fields a record object carries that this build doesn't know (written by another version).
/// They are kept with the object they belong to and written back unchanged, so reading and
/// rewriting a record never drops them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(transparent)]
pub(crate) struct Extra(pub BTreeMap<String, serde_json::Value>);

// JSON values hold no NaN, so equality is reflexive.
impl Eq for Extra {}

impl Extra {
    pub fn absorb(&mut self, other: &Extra) {
        for (key, value) in &other.0 {
            self.0.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub(crate) struct Index {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub v: u32,
    pub seq: u64,
    pub sum: String,
    pub lineage: String,
    /// The lineages this record replaced, most recent first (bounded).
    pub predecessors: Vec<String>,
    pub projects: BTreeMap<String, Project>,
    pub legacy: BTreeMap<String, BTreeMap<String, LegacyRecord>>,
    pub forget_done: BTreeMap<String, Done>,
    /// Credential names inherited from replaced records that may have been written by unfinished
    /// operations: never usable; deleted by the maintenance sweep (name → lineage it came from).
    pub inherited_orphans: BTreeMap<String, String>,
    /// Sweep reservations for inherited orphans.
    pub sweeping: BTreeMap<String, Owner>,
    /// Names a store write may still reach after its outcome was settled: a call that timed out or
    /// was interrupted (its process stopped, its stripe was released) may be processed by the
    /// provider later. Name → when the outcome was settled (milliseconds since the Unix epoch).
    /// The sweep keeps such a name tracked for deletion until a deletion that started at least
    /// `LATE_WRITE_WINDOW_MS` after that time found it empty; only then is the name dropped.
    pub late_watch: BTreeMap<String, u64>,
}

/// How long after an uncertain write the store is still watched for it (see `late_watch`). A
/// write a provider holds for longer than this is not covered: see SECURITY-REMEDIATION.md.
pub(crate) const LATE_WRITE_WINDOW_MS: u64 = 15 * 60 * 1000;

/// Watches a name for a late write (keeps the latest time).
pub(crate) fn watch_late(index: &mut Index, name: &str, now_ms: u64) {
    let since = index.late_watch.entry(name.to_owned()).or_insert(now_ms);
    *since = (*since).max(now_ms);
}

/// Names a store write may still be on its way to: pending and session-only entries (their write's
/// outcome was never confirmed), staged rebind names, and the targets of claims and migrations
/// still writing.
pub(crate) fn in_flight(index: &Index) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for project in index.projects.values() {
        for (name, entry) in &project.entries {
            if matches!(entry.state, EntryState::Pending | EntryState::Session) {
                names.insert(name.clone());
            }
        }
        if let Some(op) = &project.rebind {
            names.extend(op.items.iter().map(|item| item.staged_name.clone()));
        }
    }
    for records in index.legacy.values() {
        for record in records.values() {
            if matches!(record.state, LegacyState::Claiming | LegacyState::Migrating) {
                if let Some(target) = &record.target {
                    names.insert(target.name.clone());
                }
            }
        }
    }
    names
}

/// The write identities in flight per name (`None` where no identity is recorded: claim and
/// migration targets without an entry).
pub(crate) fn in_flight_ids(index: &Index) -> BTreeMap<String, Option<String>> {
    let mut ids: BTreeMap<String, Option<String>> = BTreeMap::new();
    for name in in_flight(index) {
        ids.insert(name, None);
    }
    for project in index.projects.values() {
        for (name, entry) in &project.entries {
            if matches!(entry.state, EntryState::Pending | EntryState::Session) {
                ids.insert(name.clone(), entry.wid.clone());
            }
        }
        if let Some(op) = &project.rebind {
            for item in &op.items {
                ids.insert(item.staged_name.clone(), Some(item.wid.clone()));
            }
        }
    }
    ids
}

/// The write identity a live name has now (entries and staged rebind names).
fn live_ids(index: &Index) -> BTreeMap<String, Option<String>> {
    let mut ids = BTreeMap::new();
    for project in index.projects.values() {
        for (name, entry) in &project.entries {
            ids.insert(name.clone(), entry.wid.clone());
        }
        if let Some(op) = &project.rebind {
            for item in &op.items {
                ids.insert(item.staged_name.clone(), Some(item.wid.clone()));
            }
        }
    }
    ids
}

/// Must a name a write (`wid`) may still reach be watched, given the result? Yes when it is no
/// longer live, and (M1) when another write took it over: a live entry with a different identity
/// (a new save over a stopped writer's pending or session-only entry; a merge keeping the other
/// copy's entry). The old write can still land after that.
fn needs_watch(
    name: &str,
    wid: &Option<String>,
    refs: &BTreeSet<String>,
    live: &BTreeMap<String, Option<String>>,
) -> bool {
    if !refs.contains(name) {
        return true;
    }
    match (wid, live.get(name)) {
        (Some(wid), Some(now)) => now.as_deref() != Some(wid.as_str()),
        _ => false,
    }
}

/// P1, applied to every change: a name a write may still be on its way to that stops being live
/// (a forget, a rebind rolled back, a stopped writer's entry resolved, a claim interrupted) is
/// watched for a late write, whichever path removed it.
pub(crate) fn watch_settled_writes(before: &Index, after: &mut Index, now_ms: u64) {
    watch_dropped(after, &[before], now_ms);
}

/// G-1: the files were replaced with an older copy of this lineage than this process already saw
/// (a rollback: a restored backup, a copied file). The newer copy is authoritative: its project
/// generations and entries are kept as they are (a rebind there changed the generation without
/// changing the epoch, so a plain merge would treat the two as a conflict). The older copy can only
/// add safety state, exactly as a record chosen over another receives it: forgets, settlements and
/// joiners it holds that the newer copy never saw (waiting for the person's decision where the
/// newer copy holds variables it didn't know), its tombstones and orphans for names not live, its
/// unfinished writes (watched), its watches and its held variables. Nothing is tombstoned that the
/// newer copy holds.
pub(crate) fn merge_rollback(newer: &Index, older: &Index) -> Index {
    let mut out = newer.clone();
    carry_safety(&mut out, older);
    let refs = live_refs(&out);
    // K-2: the older copy's deletions are stale for names the newer copy holds (held after that
    // copy was written): they never delete a held name.
    let held: BTreeSet<String> = newer
        .projects
        .values()
        .flat_map(|project| project.held.iter().cloned())
        .collect();
    let keep = |name: &String| !refs.contains(name) && !held.contains(name);
    for (key, source) in &older.projects {
        if let Some(target) = out.projects.get_mut(key) {
            target
                .tombstones
                .extend(source.tombstones.iter().filter(|name| keep(name)).cloned());
            target
                .orphans
                .extend(source.orphans.iter().filter(|name| keep(name)).cloned());
        }
    }
    for (name, from) in &older.inherited_orphans {
        if keep(name) {
            out.inherited_orphans
                .entry(name.clone())
                .or_insert_with(|| from.clone());
        }
    }
    out.extra.absorb(&older.extra);
    normalize(&mut out);
    watch_dropped(&mut out, &[older, newer], wall_now_ms());
    out
}

/// D-B: names a write may still be on its way to in any source record (copies being merged, records
/// a successor is built from, a process's older copy) that are not live in the result are watched,
/// whichever merge or reconstruction step dropped them. Existing watches are kept (latest time).
pub(crate) fn watch_dropped(out: &mut Index, sources: &[&Index], now_ms: u64) {
    let refs = live_refs(out);
    let live = live_ids(out);
    for source in sources {
        for (name, wid) in in_flight_ids(source) {
            if needs_watch(&name, &wid, &refs, &live) {
                watch_late(out, &name, now_ms);
            }
        }
    }
}

pub(crate) fn wall_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn merge_watch(out: &mut BTreeMap<String, u64>, from: &BTreeMap<String, u64>) {
    for (name, since) in from {
        let current = out.entry(name.clone()).or_insert(*since);
        *current = (*current).max(*since);
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub(crate) struct Project {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    /// Canonical root and server slot ("local" or "ssh:<host id>").
    pub root: String,
    pub slot: String,
    pub epoch: u64,
    pub generation: String,
    /// Remote projects: the SSH destination their credentials are bound to.
    pub server: Option<Binding>,
    /// Two index copies disagreed about the binding: the person must rebind.
    pub server_conflict: bool,
    pub entries: BTreeMap<String, Entry>,
    pub tombstones: BTreeSet<String>,
    /// Names whose write may or may not have happened; deleted when the store can be used.
    pub orphans: BTreeSet<String>,
    /// Active forget operations (processed one at a time, ordered by `(at, id)`).
    pub forget: BTreeMap<String, ForgetOp>,
    /// Requests that joined an active `Requested` operation.
    pub joiners: BTreeMap<String, Join>,
    /// Settled forget operations of this project (never pruned).
    pub settled: BTreeMap<String, Settlement>,
    pub rebind: Option<RebindOp>,
    /// Sweep reservations for this project's tombstones and orphans.
    pub sweeping: BTreeMap<String, Owner>,
    /// G-1: credential names of variables two copies held in different generations (one copy
    /// rebound, the other saved): never usable, never swept, listed with the retained credentials
    /// until the person deletes them ("Delete them") or forgets the project.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub held: BTreeSet<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct Binding {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub digest: String,
    pub display: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EntryState {
    Pending,
    Committed,
    Session,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct PrevValue {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub rev: u64,
    pub wid: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub state: EntryState,
    pub rev: u64,
    /// The file (relative). Kept so a rebind can derive the new name.
    pub path: String,
    /// The write identity of the stored value (recorded before the write).
    #[serde(default)]
    pub wid: Option<String>,
    /// The writer (process instance and operation) that owns a `Pending` write. While it is
    /// alive nobody else resolves or replaces the entry; once it has stopped, the entry is
    /// resolved only inside the name's stripe.
    #[serde(default)]
    pub writer: Option<Owner>,
    /// The committed value a `Pending` write replaces, so an interrupted write can be undone.
    #[serde(default)]
    pub prev: Option<PrevValue>,
    /// Inherited from a replaced record where another copy had an unfinished write to this name:
    /// evaluated only under the name's stripe, with an exact identity match.
    #[serde(default)]
    pub contested: bool,
}

impl Entry {
    pub fn new(state: EntryState, rev: u64, path: &str) -> Entry {
        Entry {
            extra: Default::default(),
            state,
            rev,
            path: path.to_owned(),
            wid: None,
            writer: None,
            prev: None,
            contested: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Phase {
    #[default]
    Requested,
    Isolated,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum FolderOutcome {
    Pending,
    NotTrashed,
    Gone,
    Trashed,
}

impl FolderOutcome {
    pub fn code(self) -> &'static str {
        match self {
            FolderOutcome::Pending => "pending",
            FolderOutcome::NotTrashed => "notTrashed",
            FolderOutcome::Gone => "gone",
            FolderOutcome::Trashed => "trashed",
        }
    }
    /// The monotonic transitions: Pending → any; NotTrashed → Gone | Trashed; Gone → Trashed.
    pub fn may_become(self, next: FolderOutcome) -> bool {
        self != next
            && matches!(
                (self, next),
                (FolderOutcome::Pending, _)
                    | (FolderOutcome::NotTrashed, FolderOutcome::Gone)
                    | (FolderOutcome::NotTrashed, FolderOutcome::Trashed)
                    | (FolderOutcome::Gone, FolderOutcome::Trashed)
            )
    }
}

/// The parent folder's identity when a delete was requested, so absence can be told from an
/// unmounted drive or a replaced parent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub(crate) struct Baseline {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub dev: u64,
    pub ino: u64,
    pub created: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct FolderState {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub outcome: FolderOutcome,
    /// The folder the page acts on (validated against the project root at request time).
    pub path: String,
    pub baseline: Option<Baseline>,
    /// "keep-folder" and/or "stop-checking": the person handed it back.
    #[serde(default)]
    pub ack: BTreeSet<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub(crate) struct ForgetOp {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub phase: Phase,
    /// "delete" (with the project folder) or "remove" (variables only).
    pub kind: String,
    pub at: u64,
    #[serde(default)]
    pub requested_epoch: u64,
    /// How isolation was satisfied: "rotated:<epoch>", "superseded:<epoch>",
    /// "covered:<target>:<epoch>" or "override".
    #[serde(default)]
    pub isolated_by: Option<String>,
    #[serde(default)]
    pub retry: bool,
    #[serde(default)]
    pub folder: Option<FolderState>,
    /// M2: a forget the record holding this project's saved variables never saw (from a diverged
    /// copy or a record the person didn't keep). It blocks the project like any active forget, but
    /// it is isolated (and the variables deleted) only on the person's explicit decision or a new
    /// forget they request for the project, never automatically, and it can't be cancelled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decision: bool,
    /// N-1: the person asked for this forget ("Remove all", "Delete project", or a request of
    /// theirs that joined it). Only an explicit forget deletes the variables held from a
    /// generation conflict; an automatic one (New Project's cleanup, reconciliation) leaves them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct Join {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub target: String,
    pub kind: String,
    pub requested_epoch: u64,
    #[serde(default)]
    pub retry: bool,
    pub at: u64,
    #[serde(default)]
    pub folder: Option<FolderState>,
    /// N-1: the joining request was the person's own (carried when it is promoted).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct Settlement {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    /// "done", "done-via" or "cancelled".
    pub outcome: String,
    pub kind: String,
    pub at: u64,
    #[serde(default)]
    pub via: Option<String>,
    /// For "done": exactly the joiners covered by this confirmation.
    #[serde(default)]
    pub covered: BTreeSet<String>,
    /// For "done": the project epoch right after this operation's isolation.
    #[serde(default)]
    pub isolated_epoch: Option<u64>,
    #[serde(default)]
    pub folder: Option<FolderState>,
}

impl Settlement {
    fn rank(&self) -> u8 {
        match self.outcome.as_str() {
            "done" => 3,
            "done-via" => 2,
            _ => 1,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct Done {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub at: u64,
    pub cancelled: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct RebindItem {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub old_name: String,
    pub staged_name: String,
    pub path: String,
    /// The source entry's revision; the copy must come from a stored value with exactly this
    /// revision and `source_wid`, or the attempt is refused.
    pub rev: u64,
    /// The copy's new write identity.
    pub wid: String,
    #[serde(default)]
    pub source_wid: Option<String>,
}

/// A copy to a new destination, staged under attempt-unique names until it commits.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct RebindOp {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
    pub owner: Owner,
    pub old_digest: String,
    pub new_digest: String,
    pub new_display: String,
    pub base_epoch: u64,
    pub base_generation: String,
    pub staged_generation: String,
    pub items: Vec<RebindItem>,
    pub aborted: bool,
    pub at: u64,
}

/// What a reply was computed from (global per record lineage).
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Revision {
    pub lineage: String,
    pub seq: u64,
    pub sum: String,
    pub predecessors: Vec<String>,
}

impl Index {
    pub fn empty() -> Index {
        Index {
            extra: Default::default(),
            v: 2,
            lineage: new_lineage(),
            ..Default::default()
        }
    }
    pub fn revision(&self) -> Revision {
        Revision {
            lineage: self.lineage.clone(),
            seq: self.seq,
            sum: self.sum.clone(),
            predecessors: self.predecessors.clone(),
        }
    }
    pub fn remember_done(&mut self, op: &str, cancelled: bool) {
        let now = unix_now();
        self.forget_done.insert(
            op.to_owned(),
            Done {
                extra: Default::default(),
                at: now,
                cancelled,
            },
        );
        self.forget_done
            .retain(|_, done| now.saturating_sub(done.at) <= DONE_DAYS * 86_400);
        while self.forget_done.len() > DONE_KEEP {
            let oldest = self
                .forget_done
                .iter()
                .min_by_key(|(_, done)| done.at)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => self.forget_done.remove(&key),
                None => break,
            };
        }
    }
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_secs())
        .unwrap_or(0)
}

pub(crate) fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_millis() as u64)
        .unwrap_or(0)
}

/// The checksum of a record: `c1:` + SHA-256 over the canonical form of the record's JSON value
/// without its top-level `sum` field. It covers every field the record holds, including fields
/// this build doesn't know (kept in `extra`), so it never depends on this build's struct layout.
pub(crate) fn compute_sum(index: &Index) -> String {
    match serde_json::to_value(index) {
        Ok(value) => canonical_sum(&value),
        Err(_) => String::new(),
    }
}

/// Canonical form (version 1): compact JSON, object keys sorted by their UTF-8 bytes at every
/// level, array order kept, strings escaped as serde_json escapes them, numbers as serde_json
/// prints them (integers in decimal; any other number in its shortest round-trip form). Only the
/// top-level `sum` key is left out.
pub(crate) fn canonical_sum(value: &serde_json::Value) -> String {
    let mut bytes = Vec::new();
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().filter(|key| key.as_str() != "sum").collect();
            keys.sort();
            bytes.push(b'{');
            for (position, key) in keys.into_iter().enumerate() {
                if position > 0 {
                    bytes.push(b',');
                }
                canonical_write(&serde_json::Value::String(key.clone()), &mut bytes);
                bytes.push(b':');
                canonical_write(&map[key], &mut bytes);
            }
            bytes.push(b'}');
        }
        other => canonical_write(other, &mut bytes),
    }
    format!("{SUM_CANONICAL}{}", hex(&sha256(&bytes)))
}

const SUM_CANONICAL: &str = "c1:";

fn canonical_write(value: &serde_json::Value, out: &mut Vec<u8>) {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push(b'{');
            for (position, key) in keys.into_iter().enumerate() {
                if position > 0 {
                    out.push(b',');
                }
                canonical_write(&serde_json::Value::String(key.clone()), out);
                out.push(b':');
                canonical_write(&map[key], out);
            }
            out.push(b'}');
        }
        serde_json::Value::Array(items) => {
            out.push(b'[');
            for (position, item) in items.iter().enumerate() {
                if position > 0 {
                    out.push(b',');
                }
                canonical_write(item, out);
            }
            out.push(b']');
        }
        // Scalars: serde_json's own compact form (deterministic for a given value).
        scalar => out.extend_from_slice(&serde_json::to_vec(scalar).unwrap_or_default()),
    }
}

/// A record written by an earlier build (checksum without the `c1:` prefix): that checksum was
/// SHA-256 over the file's own bytes with the checksum value emptied. It is verified on the raw
/// bytes, so it doesn't depend on which fields this build knows.
fn earlier_sum_matches(bytes: &[u8], stated: &str) -> bool {
    if stated.len() != 64 || !stated.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let field = format!("\"sum\":\"{stated}\"");
    if text.matches(&field).count() != 1 {
        return false;
    }
    let emptied = text.replacen(&field, "\"sum\":\"\"", 1);
    hex(&sha256(emptied.as_bytes())) == stated
}

/// Does the record's stated checksum match what the file holds?
pub(crate) fn sum_matches(bytes: &[u8], value: &serde_json::Value) -> bool {
    let Some(stated) = value.get("sum").and_then(|sum| sum.as_str()) else {
        return false;
    };
    if stated.starts_with(SUM_CANONICAL) {
        canonical_sum(value) == stated
    } else {
        earlier_sum_matches(bytes, stated)
    }
}

pub(crate) fn new_generation() -> String {
    let random = super::secret::SecretBytes::random("generation", 16);
    hex(random.as_bytes())
}

pub(crate) fn new_lineage() -> String {
    let random = super::secret::SecretBytes::random("lineage", 16);
    hex(random.as_bytes())
}

/// The state of the record as a whole, for this process.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Status {
    Unchecked,
    Ok,
    /// Both files are missing, but the page shows Still was used here before.
    Lost,
    /// Both files exist but neither is valid.
    Damaged,
    /// The best copy is older than what this process or the page has seen, or of a lineage that
    /// was replaced.
    Regressed,
    /// A lineage that isn't authorised: unrelated main and backup copies, an unlinked record on
    /// disk, or conflicting evidence.
    LineageConflict,
}

impl Status {
    pub fn code(self) -> &'static str {
        match self {
            Status::Unchecked | Status::Ok => "ok",
            Status::Lost => "index-lost",
            Status::Damaged => "index-damaged",
            Status::Regressed => "index-regressed",
            Status::LineageConflict => "index-lineage-conflict",
        }
    }
    fn block(self) -> Option<Block> {
        match self {
            Status::Unchecked | Status::Ok => None,
            other => Some(Block::new(other.code())),
        }
    }
}

/// One Still instance's high-water mark, as the page keeps it.
#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct HighWater {
    pub lineage: String,
    pub seq: u64,
    pub sum: String,
    pub retired: Vec<String>,
}

impl HighWater {
    /// Versions up to 0.9.46 also remembered the empty record of a new installation, which is only
    /// ever in memory (its first write makes it number 1). It shows nothing about earlier use.
    fn never_written(&self) -> bool {
        self.seq == 0 && self.retired.is_empty()
    }
}

/// What the page remembers that shows Still kept a record here before.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Evidence {
    /// A plain-number mark (no lineage): evidence of earlier use and a sequence floor only.
    pub high_water: Option<u64>,
    pub prior_use: bool,
    pub keys: Vec<HighWater>,
}

#[derive(Clone, Debug, Default)]
struct EvidenceView {
    any: bool,
    current: Option<(String, u64)>,
    retired: BTreeSet<String>,
    conflict: bool,
    max_seq: u64,
    lineages: BTreeSet<String>,
}

fn view_evidence(evidence: &Evidence) -> EvidenceView {
    let mut view = EvidenceView {
        any: evidence.prior_use
            || evidence.high_water.is_some()
            || evidence.keys.iter().any(|key| !key.never_written()),
        max_seq: evidence.high_water.unwrap_or(0),
        ..Default::default()
    };
    for key in &evidence.keys {
        view.retired.extend(key.retired.iter().cloned());
        view.max_seq = view.max_seq.max(key.seq);
    }
    let mut current: BTreeMap<String, u64> = BTreeMap::new();
    for key in evidence.keys.iter().filter(|key| !key.lineage.is_empty() && key.seq > 0) {
        view.lineages.insert(key.lineage.clone());
        if view.retired.contains(&key.lineage) {
            continue;
        }
        let seq = current.entry(key.lineage.clone()).or_insert(0);
        *seq = (*seq).max(key.seq);
    }
    view.conflict = current.len() > 1;
    if current.len() == 1 {
        view.current = current.into_iter().next();
    }
    view
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fault {
    MainTemp,
    MainRename,
    /// The main file is renamed, but reading it back fails (the outcome looks unknown).
    MainReadback,
    /// After the main file is renamed, it is overwritten with other bytes before the read-back.
    MainCorruptAfterRename,
    BakTemp,
    BakRename,
    BakReadback,
    /// Stops (as if killed) after the main file is written, before the backup.
    StopAfterMain,
    /// Copying a record aside (before a choice writes its successor) fails.
    CopyAside,
}

struct Mem {
    status: Status,
    evidence: EvidenceView,
    lineage: Option<String>,
    retired: BTreeSet<String>,
    last_seq: u64,
    last: Option<Index>,
    /// The highest sequence number seen anywhere (files, evidence, own writes).
    floor: u64,
    /// The lineage a brand-new record will get, so replies before its first write agree.
    fresh: Option<String>,
    notice: Option<&'static str>,
    /// The last load merged or restored copies (the sweep waits for a calm record).
    recovered: bool,
    repair_after: Option<Instant>,
    #[cfg(test)]
    faults: Vec<Fault>,
    #[cfg(test)]
    now_ms: Option<u64>,
}

pub(crate) struct IndexFiles {
    pub dir: PathBuf,
    mem: Mutex<Mem>,
}

#[derive(Clone)]
enum Raw {
    Missing,
    Invalid(String),
    Valid(Box<Index>, Vec<u8>),
}

impl Raw {
    fn describe(&self) -> String {
        match self {
            Raw::Missing => "missing".into(),
            Raw::Invalid(hash) => format!("invalid:{hash}"),
            Raw::Valid(index, _) => format!("valid:{}:{}:{}", index.lineage, index.seq, index.sum),
        }
    }
    fn index(&self) -> Option<&Index> {
        match self {
            Raw::Valid(index, _) => Some(index),
            _ => None,
        }
    }
}

fn read_raw(path: &Path) -> Raw {
    match std::fs::read(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Raw::Missing,
        Err(_) => Raw::Invalid("unreadable".into()),
        // The checksum is checked on the JSON value itself (every field, known or not), then the
        // record is read into this build's structs; fields it doesn't know go into `extra`.
        Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .filter(|value| sum_matches(&bytes, value))
            .and_then(|value| serde_json::from_value::<Index>(value).ok())
        {
            Some(mut index) if index.v == 2 && index.seq >= 1 => {
                if index.lineage.is_empty() {
                    // A record written before lineages existed (development data only).
                    index.lineage = format!("legacy-{}", &index.sum[..32.min(index.sum.len())]);
                }
                Raw::Valid(Box::new(index), bytes)
            }
            _ => Raw::Invalid(hex(&sha256(&bytes))),
        },
    }
}

/// What the files hold, before any lineage check.
enum Selection {
    Empty,
    Damaged,
    Conflict,
    Chosen {
        index: Box<Index>,
        repair: Repair,
        notice: Option<&'static str>,
    },
}

#[derive(Clone)]
enum Repair {
    Nothing,
    /// Copy these exact bytes to the backup (no new sequence number).
    ToBak(Vec<u8>),
    ToMain(Vec<u8>),
    /// The content changed (a merge): a new durable write.
    Rewrite,
}

fn lists(index: &Index, lineage: &str) -> bool {
    index.predecessors.iter().any(|item| item == lineage)
}

const RESTORED: &str = "Still restored its record of saved variables from a backup.";

fn select(main: &Raw, bak: &Raw) -> Selection {
    match (main, bak) {
        (Raw::Valid(m, mb), Raw::Valid(b, bb)) => {
            if m.lineage == b.lineage {
                if m.seq > b.seq {
                    Selection::Chosen {
                        index: m.clone(),
                        repair: Repair::ToBak(mb.clone()),
                        notice: None,
                    }
                } else if b.seq > m.seq {
                    Selection::Chosen {
                        index: b.clone(),
                        repair: Repair::ToMain(bb.clone()),
                        notice: Some(RESTORED),
                    }
                } else if m.sum == b.sum {
                    Selection::Chosen {
                        index: m.clone(),
                        repair: Repair::Nothing,
                        notice: None,
                    }
                } else {
                    Selection::Chosen {
                        index: Box::new(merge(m, b)),
                        repair: Repair::Rewrite,
                        notice: Some(
                            "Still merged two differing copies of its record of saved variables.",
                        ),
                    }
                }
            } else {
                match (lists(m, &b.lineage), lists(b, &m.lineage)) {
                    (true, false) => Selection::Chosen {
                        index: m.clone(),
                        repair: Repair::ToBak(mb.clone()),
                        notice: None,
                    },
                    (false, true) => Selection::Chosen {
                        index: b.clone(),
                        repair: Repair::ToMain(bb.clone()),
                        notice: Some(RESTORED),
                    },
                    _ => Selection::Conflict,
                }
            }
        }
        (Raw::Valid(m, mb), _) => Selection::Chosen {
            index: m.clone(),
            repair: Repair::ToBak(mb.clone()),
            notice: None,
        },
        (_, Raw::Valid(b, bb)) => Selection::Chosen {
            index: b.clone(),
            repair: Repair::ToMain(bb.clone()),
            notice: Some(RESTORED),
        },
        (Raw::Missing, Raw::Missing) => Selection::Empty,
        _ => Selection::Damaged,
    }
}

/// A record that can be chosen by the person.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    #[serde(rename = "where")]
    pub place: &'static str,
    pub lineage: String,
    pub seq: u64,
    pub sum: String,
    pub projects: usize,
}

/// The record's state for the page: status, revision and (for choices) basis and candidates.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct IndexState {
    pub status: &'static str,
    pub revision: Option<Revision>,
    pub notice: Option<&'static str>,
    pub basis: String,
    pub candidates: Vec<Candidate>,
    /// Saved variable sets that only replaced records refer to: kept (unusable) in the
    /// credential store so a replaced record can still be chosen, until the person deletes them.
    pub retained: usize,
}

/// The person's choice for a record that needs one.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ChooseArgs {
    /// "new", "use" or "retry".
    pub choice: String,
    pub basis: String,
    pub target: Option<ChooseTarget>,
    pub evidence: Evidence,
}

#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ChooseTarget {
    pub lineage: String,
    pub seq: u64,
    pub sum: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ChooseOutcome {
    /// False when the basis changed: nothing was written, see `state`.
    pub applied: bool,
    pub state: IndexState,
}

enum WriteFail {
    Unwritten,
    Unknown,
    #[cfg(test)]
    Crash,
}

enum Stage {
    Before,
    After,
}

struct Loaded {
    index: Index,
    repair: Repair,
}

/// The file lock, released on drop.
pub(crate) struct LockGuard(File);
impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl IndexFiles {
    pub fn new(dir: PathBuf) -> IndexFiles {
        IndexFiles {
            dir,
            mem: Mutex::new(Mem {
                status: Status::Unchecked,
                evidence: EvidenceView::default(),
                lineage: None,
                retired: BTreeSet::new(),
                last_seq: 0,
                last: None,
                floor: 0,
                fresh: None,
                notice: None,
                recovered: false,
                repair_after: None,
                #[cfg(test)]
                faults: Vec::new(),
                #[cfg(test)]
                now_ms: None,
            }),
        }
    }
    fn main(&self) -> PathBuf {
        self.dir.join("run-env-index.json")
    }
    fn bak(&self) -> PathBuf {
        self.dir.join("run-env-index.bak.json")
    }
    fn lock_file(&self) -> std::result::Result<LockGuard, Block> {
        let _ = std::fs::create_dir_all(&self.dir);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.dir.join("run-env-index.lock"))
            .map_err(|_| Block::new("index-unwritable"))?;
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(LockGuard(file)),
                Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < LOCK_WAIT => {
                    std::thread::sleep(Duration::from_millis(15))
                }
                Err(_) => return Err(Block::new("index-busy")),
            }
        }
    }
    fn mem(&self) -> std::sync::MutexGuard<'_, Mem> {
        match self.mem.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    #[cfg(test)]
    pub fn inject(&self, faults: &[Fault]) {
        self.mem().faults = faults.to_vec();
    }
    #[cfg(test)]
    fn fault(mem: &mut Mem, fault: Fault) -> bool {
        if let Some(position) = mem.faults.iter().position(|item| *item == fault) {
            mem.faults.remove(position);
            return true;
        }
        false
    }
    #[cfg(test)]
    pub fn set_now_ms(&self, now: Option<u64>) {
        self.mem().now_ms = now;
    }
    fn now_ms(_mem: &Mem) -> u64 {
        #[cfg(test)]
        if let Some(now) = _mem.now_ms {
            return now;
        }
        unix_ms()
    }

    /// The page's evidence of earlier use, at start-up. Decides the record's status.
    pub fn open(&self, evidence: &Evidence) -> Status {
        let mut mem = self.mem();
        mem.evidence = view_evidence(evidence);
        mem.floor = mem.floor.max(mem.evidence.max_seq);
        if mem.lineage.is_none() {
            let status = self.evaluate_startup(&mem);
            mem.status = status;
        }
        mem.status
    }

    /// Start-up decision with no in-memory state: main/backup selection, then the evidence.
    fn evaluate_startup(&self, mem: &Mem) -> Status {
        let (main, bak) = (read_raw(&self.main()), read_raw(&self.bak()));
        match select(&main, &bak) {
            Selection::Empty => {
                // Records set aside by an earlier choice are evidence of earlier use too: their
                // safety state must be carried into whatever record starts now (the person chooses).
                if mem.evidence.any || !self.replaced_records().is_empty() {
                    Status::Lost
                } else {
                    Status::Ok
                }
            }
            Selection::Damaged => Status::Damaged,
            Selection::Conflict => Status::LineageConflict,
            Selection::Chosen { index, .. } => Self::check_evidence(&mem.evidence, &index),
        }
    }

    fn check_evidence(evidence: &EvidenceView, index: &Index) -> Status {
        if !evidence.any {
            return Status::Ok;
        }
        if evidence.conflict {
            return Status::LineageConflict;
        }
        if evidence.retired.contains(&index.lineage) {
            return Status::Regressed;
        }
        match &evidence.current {
            Some((lineage, seq)) if *lineage == index.lineage => {
                if index.seq < *seq {
                    Status::Regressed
                } else {
                    Status::Ok
                }
            }
            Some((lineage, _)) => {
                if lists(index, lineage) {
                    Status::Ok
                } else {
                    Status::LineageConflict
                }
            }
            // Only a plain-number mark: a sequence floor, no lineage to compare.
            None => {
                if index.seq < evidence.max_seq {
                    Status::Regressed
                } else {
                    Status::Ok
                }
            }
        }
    }

    /// The start-up judgement of a record against the page's evidence (for the shared vectors).
    #[cfg(test)]
    pub(crate) fn evidence_status(evidence: &Evidence, index: &Index) -> Status {
        Self::check_evidence(&view_evidence(evidence), index)
    }

    pub fn revision(&self) -> Option<Revision> {
        Self::written(&self.mem())
    }
    /// The revision for the page to remember: none while the record is empty and was never written.
    fn written(mem: &Mem) -> Option<Revision> {
        mem.last.as_ref().filter(|index| index.seq > 0).map(|index| index.revision())
    }
    #[cfg(test)]
    pub fn take_notice(&self) -> Option<&'static str> {
        self.mem().notice.take()
    }
    pub fn take_recovered(&self) -> bool {
        std::mem::take(&mut self.mem().recovered)
    }

    /// The record's state for the page (status, revision, basis, candidates), read under the locks.
    pub fn state(&self) -> std::result::Result<IndexState, Block> {
        let mut mem = self.mem();
        let _lock = self.lock_file()?;
        let _held = locks::IndexHeld::new();
        Ok(self.state_locked(&mut mem))
    }

    fn state_locked(&self, mem: &mut Mem) -> IndexState {
        if matches!(mem.status, Status::Ok | Status::Unchecked) {
            // A load may discover a regression or an unauthorised lineage.
            if let Ok(loaded) = self.load(mem) {
                if matches!(loaded.repair, Repair::Rewrite) {
                    let mut target = loaded.index.clone();
                    if let Err(WriteFail::Unknown) = self.write_durable(mem, &mut target) {
                        let _ = self.resolve_unknown(mem, &target);
                    }
                } else {
                    self.repair_copy(mem, &loaded.repair);
                    self.remember(mem, &loaded.index);
                }
            }
        }
        let (main, bak) = (read_raw(&self.main()), read_raw(&self.bak()));
        let status = mem.status;
        let mut candidates = Vec::new();
        for (place, raw) in [("main", &main), ("backup", &bak)] {
            if let Some(index) = raw.index() {
                candidates.push(Candidate {
                    place,
                    lineage: index.lineage.clone(),
                    seq: index.seq,
                    sum: index.sum.clone(),
                    projects: index.projects.len(),
                });
            }
        }
        let mut retained = 0;
        if matches!(status, Status::Ok | Status::Unchecked) {
            if let Some(current) = mem.last.as_ref() {
                retained = self.retained_names(current).len();
            }
        } else {
            for (_, index) in self.replaced_records() {
                if candidates.iter().any(|c| c.sum == index.sum) {
                    continue;
                }
                candidates.push(Candidate {
                    place: "replaced",
                    lineage: index.lineage.clone(),
                    seq: index.seq,
                    sum: index.sum.clone(),
                    projects: index.projects.len(),
                });
            }
        }
        IndexState {
            status: status.code(),
            revision: if matches!(status, Status::Ok | Status::Unchecked) {
                Self::written(mem)
            } else {
                None
            },
            notice: mem.notice.take(),
            basis: Self::basis(&main, &bak, status, mem),
            candidates,
            retained,
        }
    }

    fn basis(main: &Raw, bak: &Raw, status: Status, mem: &Mem) -> String {
        hex(&sha256(
            format!(
                "{}|{}|{}|{}",
                main.describe(),
                bak.describe(),
                status.code(),
                mem.lineage.clone().unwrap_or_default()
            )
            .as_bytes(),
        ))
    }

    /// The person's choice, under the locks, against the basis they saw. A changed basis writes
    /// nothing and returns the fresh state.
    pub fn choose(&self, args: &ChooseArgs) -> std::result::Result<ChooseOutcome, Block> {
        let mut mem = self.mem();
        let _lock = self.lock_file()?;
        let _held = locks::IndexHeld::new();
        mem.evidence = view_evidence(&args.evidence);
        mem.floor = mem.floor.max(mem.evidence.max_seq);
        if mem.lineage.is_none() && mem.status != Status::Ok {
            let status = self.evaluate_startup(&mem);
            mem.status = status;
        }
        let current = self.state_locked(&mut mem);
        if current.basis != args.basis {
            return Ok(ChooseOutcome {
                applied: false,
                state: current,
            });
        }
        let (main, bak) = (read_raw(&self.main()), read_raw(&self.bak()));
        match args.choice.as_str() {
            "retry" => {
                mem.status = if mem.lineage.is_some() {
                    Status::Unchecked
                } else {
                    self.evaluate_startup(&mem)
                };
            }
            "new" | "use" => {
                let replaced: Vec<Index> = self
                    .replaced_records()
                    .into_iter()
                    .map(|(_, index)| index)
                    .collect();
                let chosen: Option<Index> = if args.choice == "use" {
                    let target = args.target.clone().unwrap_or_default();
                    let found = [&main, &bak]
                        .into_iter()
                        .filter_map(|raw| raw.index())
                        .chain(replaced.iter())
                        .find(|index| {
                            index.lineage == target.lineage
                                && index.seq == target.seq
                                && index.sum == target.sum
                        })
                        .cloned();
                    Some(found.ok_or(Block::new("index-choice-invalid"))?)
                } else {
                    None
                };
                let differs =
                    |index: &Index| chosen.as_ref().map(|c| c.sum != index.sum).unwrap_or(true);
                let mut others: Vec<Index> = [&main, &bak]
                    .into_iter()
                    .filter_map(|raw| raw.index())
                    .filter(|index| differs(index))
                    .cloned()
                    .collect();
                if let Some(last) = mem.last.clone() {
                    if differs(&last) {
                        others.push(last);
                    }
                }
                // Records set aside by earlier choices stay sources of safety state (their
                // settlements, active forgets and unfinished names are never dropped).
                others.extend(replaced.iter().filter(|index| differs(index)).cloned());
                let mut seen: Vec<String> = Vec::new();
                for index in [&main, &bak].into_iter().filter_map(|raw| raw.index()) {
                    seen.push(index.lineage.clone());
                    seen.extend(index.predecessors.iter().cloned());
                }
                if let Some(lineage) = &mem.lineage {
                    seen.push(lineage.clone());
                }
                seen.extend(mem.retired.iter().cloned());
                seen.extend(mem.evidence.lineages.iter().cloned());
                seen.extend(mem.evidence.retired.iter().cloned());
                for index in &others {
                    seen.push(index.lineage.clone());
                }
                // Both current files are copied aside (durably) before the successor replaces
                // them: the originals are never moved or changed until the successor is written.
                // A record that was set aside stays recoverable (and its unfinished names
                // accounted for) whatever happens next.
                let copies = match self.copy_aside(&mut mem) {
                    Ok(copies) => copies,
                    Err(()) => return Err(Block::new("index-unwritable")),
                };
                let mut successor = build_successor(chosen.as_ref(), &others, &seen);
                match self.write_durable(&mut mem, &mut successor) {
                    Ok(()) => {}
                    Err(WriteFail::Unwritten) => {
                        // Nothing was replaced: the copies are redundant.
                        for (copy, _, _) in copies {
                            let _ = std::fs::remove_file(copy);
                        }
                        return Err(Block::new("index-unwritable"));
                    }
                    Err(WriteFail::Unknown) => {
                        if !self.resolve_unknown(&mut mem, &successor) {
                            // The main file may hold neither record: put the original back, so
                            // the choice can be made again on exactly what the person saw (the
                            // copies stay as recovery sources either way).
                            for (_, original, bytes) in &copies {
                                if *original == self.main() {
                                    let _ = self.write_one(&mut mem, original, bytes, true);
                                }
                            }
                            return Err(Block::new("index-outcome-unknown"));
                        }
                    }
                    #[cfg(test)]
                    Err(WriteFail::Crash) => return Err(Block::new("test-crash")),
                }
                mem.retired.extend(successor.predecessors.iter().cloned());
                mem.status = Status::Ok;
            }
            _ => return Err(Block::new("index-choice-invalid")),
        }
        let state = self.state_locked(&mut mem);
        Ok(ChooseOutcome {
            applied: true,
            state,
        })
    }

    /// Records set aside by earlier choices (`run-env-index.replaced-*.json`), newest first.
    pub(crate) fn replaced_records(&self) -> Vec<(PathBuf, Index)> {
        let mut out: Vec<(PathBuf, Index)> = Vec::new();
        let Ok(listing) = std::fs::read_dir(&self.dir) else {
            return out;
        };
        for entry in listing.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("run-env-index.replaced-") && name.ends_with(".json")) {
                continue;
            }
            if let Raw::Valid(index, _) = read_raw(&entry.path()) {
                out.push((entry.path(), *index));
            }
        }
        out.sort_by_key(|(_, index)| std::cmp::Reverse(index.seq));
        out.truncate(REPLACED_KEEP);
        out
    }

    /// Copies the current main and backup files (whatever they hold) aside, durably, under the
    /// locks. Returns the copies made; an error means nothing should be written.
    fn copy_aside(
        &self,
        _mem: &mut Mem,
    ) -> std::result::Result<Vec<(PathBuf, PathBuf, Vec<u8>)>, ()> {
        #[cfg(test)]
        if Self::fault(_mem, Fault::CopyAside) {
            return Err(());
        }
        let stamp = unix_ms();
        let mut copies = Vec::new();
        for (from, kind) in [(self.main(), "main"), (self.bak(), "bak")] {
            let bytes = match std::fs::read(&from) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(()),
            };
            let to = self
                .dir
                .join(format!("run-env-index.replaced-{stamp}-{kind}.json"));
            let temporary = to.with_extension("json.tmp");
            let written = (|| -> std::io::Result<()> {
                let mut options = OpenOptions::new();
                options.create(true).write(true).truncate(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = options.open(&temporary)?;
                file.write_all(&bytes)?;
                file.sync_all()?;
                drop(file);
                std::fs::rename(&temporary, &to)?;
                if std::fs::read(&to)? != bytes {
                    return Err(std::io::Error::other("read-back"));
                }
                Ok(())
            })();
            if written.is_err() {
                let _ = std::fs::remove_file(&temporary);
                for (copy, _, _) in &copies {
                    let _ = std::fs::remove_file(copy);
                }
                return Err(());
            }
            copies.push((to, from, bytes));
        }
        if let Ok(folder) = File::open(&self.dir) {
            let _ = folder.sync_all();
        }
        Ok(copies)
    }

    /// Committed credentials only replaced records refer to (not live in `current`, not already
    /// waiting for deletion). They are kept so a replaced record stays a real choice.
    pub(crate) fn retained_names(&self, current: &Index) -> BTreeSet<String> {
        let refs = live_refs(current);
        let mut waiting: BTreeSet<String> = current.inherited_orphans.keys().cloned().collect();
        for project in current.projects.values() {
            waiting.extend(project.tombstones.iter().cloned());
            waiting.extend(project.orphans.iter().cloned());
        }
        let mut names = BTreeSet::new();
        for project in current.projects.values() {
            for name in &project.held {
                if !refs.contains(name) && !waiting.contains(name) {
                    names.insert(name.clone());
                }
            }
        }
        for (_, record) in self.replaced_records() {
            for project in record.projects.values() {
                for (name, entry) in &project.entries {
                    if entry.state == EntryState::Committed
                        && !refs.contains(name)
                        && !waiting.contains(name)
                    {
                        names.insert(name.clone());
                    }
                }
            }
        }
        names
    }

    /// The person's explicit decision: the credentials kept for replaced records are deleted (the
    /// sweep removes them), and those records stop being choices.
    pub fn discard_retained(&self) -> std::result::Result<usize, Block> {
        let count = self.transact(|index| {
            let names = self.retained_names(index);
            for name in &names {
                index
                    .inherited_orphans
                    .entry(name.clone())
                    .or_insert_with(|| "retained".into());
            }
            for project in index.projects.values_mut() {
                project.held.retain(|name| !names.contains(name));
            }
            Ok(names.len())
        })?;
        // Only after the deletion is durably recorded do the records stop being choices.
        for (path, _) in self.replaced_records() {
            if let Some(file) = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
            {
                let _ = std::fs::rename(
                    &path,
                    self.dir.join(file.replacen(
                        "run-env-index.replaced-",
                        "run-env-index.discarded-",
                        1,
                    )),
                );
            }
        }
        Ok(count)
    }

    /// Reads both files and recovers the current index (under the locks).
    fn load(&self, mem: &mut Mem) -> std::result::Result<Loaded, Block> {
        if mem.status == Status::Unchecked && mem.lineage.is_none() {
            mem.status = self.evaluate_startup(mem);
        }
        if let Some(block) = mem.status.block() {
            return Err(block);
        }
        let (main, bak) = (read_raw(&self.main()), read_raw(&self.bak()));
        for raw in [&main, &bak] {
            if let Some(index) = raw.index() {
                mem.floor = mem.floor.max(index.seq);
            }
        }
        let (mut index, mut repair, notice) = match select(&main, &bak) {
            Selection::Chosen {
                index,
                repair,
                notice,
            } => (*index, repair, notice),
            Selection::Empty => match (&mem.lineage, mem.last.clone()) {
                // Deleted while running: this process's copy is the newest it knows. (A fresh
                // record that was never written is not a deletion.)
                (Some(_), Some(last)) if last.seq > 0 => (
                    last,
                    Repair::Rewrite,
                    Some("Still's record of saved variables was missing; it was rewritten from this window's copy."),
                ),
                _ => {
                    let lineage = mem.fresh.get_or_insert_with(new_lineage).clone();
                    let mut fresh = Index::empty();
                    fresh.lineage = lineage;
                    (fresh, Repair::Nothing, None)
                }
            },
            Selection::Damaged => {
                mem.status = Status::Damaged;
                return Err(Block::new("index-damaged"));
            }
            Selection::Conflict => {
                mem.status = Status::LineageConflict;
                return Err(Block::new("index-lineage-conflict"));
            }
        };
        if notice.is_some() {
            mem.notice = notice;
            mem.recovered = true;
        }
        match mem.lineage.clone() {
            None => {
                // First load after a start-up check that passed.
                mem.retired.extend(index.predecessors.iter().cloned());
                let evidence_retired: Vec<String> = mem.evidence.retired.iter().cloned().collect();
                mem.retired.extend(evidence_retired);
                mem.lineage = Some(index.lineage.clone());
            }
            Some(current) if current == index.lineage => {
                if index.seq < mem.last_seq {
                    if let Some(last) = mem.last.clone() {
                        mem.notice = Some("Still's record of saved variables was replaced with an older copy; it was merged with the current one.");
                        index = merge_rollback(&last, &index);
                        repair = Repair::Rewrite;
                        mem.recovered = true;
                    }
                }
            }
            Some(current) => {
                if mem.retired.contains(&index.lineage) {
                    mem.status = Status::Regressed;
                    return Err(Block::new("index-regressed"));
                }
                if !lists(&index, &current) {
                    mem.status = Status::LineageConflict;
                    return Err(Block::new("index-lineage-conflict"));
                }
                // An authorised successor: follow it, and contribute this process's safety state.
                mem.notice = Some(
                    "Another Still window started a new record of saved variables; this window follows it.",
                );
                mem.recovered = true;
                mem.retired.insert(current);
                mem.retired.extend(index.predecessors.iter().cloned());
                mem.lineage = Some(index.lineage.clone());
                if let Some(old) = mem.last.take() {
                    let before = index.clone();
                    contribute_safety(&mut index, &old);
                    if index != before {
                        repair = Repair::Rewrite;
                    }
                }
                mem.last_seq = 0;
            }
        }
        let before = index.clone();
        normalize(&mut index);
        if index != before {
            repair = Repair::Rewrite;
        }
        Ok(Loaded { index, repair })
    }

    fn remember(&self, mem: &mut Mem, index: &Index) {
        if mem.last.is_none() || index.seq >= mem.last_seq {
            mem.last_seq = mem.last_seq.max(index.seq);
            mem.last = Some(index.clone());
        }
        mem.lineage = Some(index.lineage.clone());
    }

    fn repair_copy(&self, mem: &mut Mem, repair: &Repair) {
        let (path, bytes, main) = match repair {
            Repair::ToBak(bytes) => (self.bak(), bytes, false),
            Repair::ToMain(bytes) => (self.main(), bytes, true),
            _ => return,
        };
        if mem.repair_after.is_some_and(|after| Instant::now() < after) {
            return;
        }
        if self.write_one(mem, &path, bytes, main).is_err() {
            mem.repair_after = Some(Instant::now() + REPAIR_BACKOFF);
        } else {
            mem.repair_after = None;
        }
    }

    /// Runs `change` on a fresh read of the index, under both locks; writes durably if it changed.
    pub fn transact<T>(
        &self,
        change: impl FnOnce(&mut Index) -> std::result::Result<T, Block>,
    ) -> std::result::Result<T, Block> {
        let mut mem = self.mem();
        let _lock = self.lock_file()?;
        let _held = locks::IndexHeld::new();
        let loaded = self.load(&mut mem)?;
        let before = loaded.index.clone();
        let mut index = loaded.index;
        let result = change(&mut index);
        let rewrite = matches!(loaded.repair, Repair::Rewrite);
        let changed = result.is_ok() && index != before;
        if changed || rewrite {
            // A failed change keeps the repair of the files but not the change itself.
            let mut target = if result.is_ok() {
                index
            } else {
                before.clone()
            };
            normalize(&mut target);
            if result.is_ok() {
                watch_settled_writes(&before, &mut target, wall_now_ms());
            }
            match self.write_durable(&mut mem, &mut target) {
                Ok(()) => {}
                Err(WriteFail::Unwritten) => return Err(Block::new("index-unwritable")),
                Err(WriteFail::Unknown) => {
                    if !self.resolve_unknown(&mut mem, &target) {
                        return Err(Block::new("index-outcome-unknown"));
                    }
                }
                #[cfg(test)]
                Err(WriteFail::Crash) => return Err(Block::new("test-crash")),
            }
        } else {
            self.repair_copy(&mut mem, &loaded.repair);
            self.remember(&mut mem, &before);
        }
        result
    }

    /// Runs `view` on the current index under both locks, without writing (unless the files need
    /// repairing). Used for spawning and for Rule W's checks under the same ordering.
    pub fn locked<T>(&self, view: impl FnOnce(&Index) -> T) -> std::result::Result<T, Block> {
        let mut mem = self.mem();
        let _lock = self.lock_file()?;
        let _held = locks::IndexHeld::new();
        let loaded = self.load(&mut mem)?;
        let mut index = loaded.index;
        if matches!(loaded.repair, Repair::Rewrite) {
            match self.write_durable(&mut mem, &mut index) {
                Ok(()) => {}
                Err(WriteFail::Unknown) if self.resolve_unknown(&mut mem, &index) => {}
                Err(WriteFail::Unknown) => return Err(Block::new("index-outcome-unknown")),
                Err(_) => return Err(Block::new("index-unwritable")),
            }
        } else {
            self.repair_copy(&mut mem, &loaded.repair);
            self.remember(&mut mem, &index);
        }
        Ok(view(&index))
    }

    /// An unknown write outcome, settled by re-reading under the same locks.
    fn resolve_unknown(&self, mem: &mut Mem, target: &Index) -> bool {
        if let Raw::Valid(found, _) = read_raw(&self.main()) {
            if found.sum == target.sum && found.lineage == target.lineage {
                mem.last_seq = found.seq;
                mem.last = Some((*found).clone());
                mem.lineage = Some(found.lineage.clone());
                return true;
            }
        }
        false
    }

    fn write_durable(
        &self,
        mem: &mut Mem,
        index: &mut Index,
    ) -> std::result::Result<(), WriteFail> {
        index.v = 2;
        if index.lineage.is_empty() {
            index.lineage = new_lineage();
        }
        let previous = index.seq.max(mem.last_seq).max(mem.floor);
        index.seq = (previous + 1).max(Self::now_ms(mem));
        index.sum = compute_sum(index);
        let bytes = serde_json::to_vec(index).map_err(|_| WriteFail::Unwritten)?;
        match self.write_one(mem, &self.main(), &bytes, true) {
            Ok(()) => {}
            Err(Stage::Before) => return Err(WriteFail::Unwritten),
            Err(Stage::After) => {
                mem.floor = mem.floor.max(index.seq);
                return Err(WriteFail::Unknown);
            }
        }
        mem.floor = mem.floor.max(index.seq);
        mem.last_seq = index.seq;
        mem.last = Some(index.clone());
        mem.lineage = Some(index.lineage.clone());
        mem.fresh = None;
        #[cfg(test)]
        if Self::fault(mem, Fault::StopAfterMain) {
            return Err(WriteFail::Crash);
        }
        if self.write_one(mem, &self.bak(), &bytes, false).is_err() {
            mem.notice = Some("Still couldn't update the backup of its record of saved variables; it will try again.");
            mem.repair_after = Some(Instant::now() + REPAIR_BACKOFF);
        }
        Ok(())
    }

    fn write_one(
        &self,
        _mem: &mut Mem,
        path: &Path,
        bytes: &[u8],
        _main: bool,
    ) -> std::result::Result<(), Stage> {
        std::fs::create_dir_all(&self.dir).map_err(|_| Stage::Before)?;
        let temporary = path.with_extension("json.tmp");
        #[cfg(test)]
        if Self::fault(
            _mem,
            if _main {
                Fault::MainTemp
            } else {
                Fault::BakTemp
            },
        ) {
            return Err(Stage::Before);
        }
        {
            let mut options = OpenOptions::new();
            options.create(true).write(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary).map_err(|_| Stage::Before)?;
            file.write_all(bytes).map_err(|_| Stage::Before)?;
            file.sync_all().map_err(|_| Stage::Before)?;
        }
        #[cfg(test)]
        if Self::fault(
            _mem,
            if _main {
                Fault::MainRename
            } else {
                Fault::BakRename
            },
        ) {
            let _ = std::fs::remove_file(&temporary);
            return Err(Stage::Before);
        }
        std::fs::rename(&temporary, path).map_err(|_| Stage::Before)?;
        #[cfg(unix)]
        if let Ok(folder) = File::open(&self.dir) {
            let _ = folder.sync_all();
        }
        #[cfg(test)]
        if _main && Self::fault(_mem, Fault::MainCorruptAfterRename) {
            let _ = std::fs::write(path, b"{corrupted after rename}");
            return Err(Stage::After);
        }
        #[cfg(test)]
        if Self::fault(
            _mem,
            if _main {
                Fault::MainReadback
            } else {
                Fault::BakReadback
            },
        ) {
            return Err(Stage::After);
        }
        if std::fs::read(path).map_err(|_| Stage::After)? != bytes {
            return Err(Stage::After);
        }
        Ok(())
    }
}

// ---- merge (one lineage only) ----

/// Merges two copies of one lineage that disagree, conservatively.
pub(crate) fn merge(a: &Index, b: &Index) -> Index {
    let mut out = Index {
        extra: Default::default(),
        v: 2,
        seq: a.seq.max(b.seq),
        sum: String::new(),
        lineage: a.lineage.clone(),
        predecessors: merge_predecessors(&a.predecessors, &b.predecessors),
        ..Default::default()
    };
    let keys: BTreeSet<&String> = a.projects.keys().chain(b.projects.keys()).collect();
    for key in keys {
        let merged = match (a.projects.get(key), b.projects.get(key)) {
            (Some(x), None) | (None, Some(x)) => x.clone(),
            (Some(x), Some(y)) => merge_project(x, y),
            (None, None) => continue,
        };
        out.projects.insert(key.clone(), merged);
    }
    let roots: BTreeSet<&String> = a.legacy.keys().chain(b.legacy.keys()).collect();
    for root in roots {
        let empty = BTreeMap::new();
        let (left, right) = (
            a.legacy.get(root).unwrap_or(&empty),
            b.legacy.get(root).unwrap_or(&empty),
        );
        let paths: BTreeSet<&String> = left.keys().chain(right.keys()).collect();
        let mut records = BTreeMap::new();
        for path in paths {
            let record = match (left.get(path), right.get(path)) {
                (Some(x), None) | (None, Some(x)) => x.clone(),
                (Some(x), Some(y)) => super::legacy::merge_records(x, y),
                (None, None) => continue,
            };
            records.insert(path.clone(), record);
        }
        out.legacy.insert(root.clone(), records);
    }
    out.forget_done = a.forget_done.clone();
    for (op, done) in &b.forget_done {
        out.forget_done
            .entry(op.clone())
            .or_insert_with(|| done.clone());
    }
    out.inherited_orphans = a.inherited_orphans.clone();
    for (name, from) in &b.inherited_orphans {
        out.inherited_orphans
            .entry(name.clone())
            .or_insert_with(|| from.clone());
    }
    out.sweeping = merge_owners(&a.sweeping, &b.sweeping);
    out.late_watch = a.late_watch.clone();
    merge_watch(&mut out.late_watch, &b.late_watch);
    // Fields from another version of Still, from either copy.
    out.extra = a.extra.clone();
    out.extra.absorb(&b.extra);
    normalize(&mut out);
    watch_dropped(&mut out, &[a, b], wall_now_ms());
    out
}

fn merge_predecessors(a: &[String], b: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in a.iter().chain(b.iter()) {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    out.truncate(PREDECESSORS_KEEP);
    out
}

fn merge_owners(
    a: &BTreeMap<String, Owner>,
    b: &BTreeMap<String, Owner>,
) -> BTreeMap<String, Owner> {
    let mut out = a.clone();
    for (name, owner) in b {
        out.entry(name.clone())
            .and_modify(|current| {
                if owner.op < current.op {
                    *current = owner.clone()
                }
            })
            .or_insert_with(|| owner.clone());
    }
    out
}

pub(crate) fn merge_folder(
    a: &Option<FolderState>,
    b: &Option<FolderState>,
) -> Option<FolderState> {
    match (a, b) {
        (None, None) => None,
        (Some(x), None) | (None, Some(x)) => Some(x.clone()),
        (Some(x), Some(y)) => {
            let mut out = if y.outcome > x.outcome {
                y.clone()
            } else {
                x.clone()
            };
            out.ack = x.ack.union(&y.ack).cloned().collect();
            if out.baseline.is_none() {
                out.baseline = x.baseline.clone().or_else(|| y.baseline.clone());
            }
            Some(out)
        }
    }
}

pub(crate) fn merge_settlement(x: &Settlement, y: &Settlement) -> Settlement {
    let mut out = if y.rank() > x.rank() {
        y.clone()
    } else {
        x.clone()
    };
    out.covered = x.covered.union(&y.covered).cloned().collect();
    out.isolated_epoch = match (x.isolated_epoch, y.isolated_epoch) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    out.folder = merge_folder(&x.folder, &y.folder);
    out
}

/// The forgets `from` holds (active, joined, or settled other than cancelled) that `to` never saw.
fn unseen_forgets(from: &Project, to: &Project) -> Vec<String> {
    let seen = |id: &String| {
        to.forget.contains_key(id) || to.joiners.contains_key(id) || to.settled.contains_key(id)
    };
    let mut ids: Vec<String> = from.forget.keys().filter(|id| !seen(id)).cloned().collect();
    ids.extend(from.joiners.keys().filter(|id| !seen(id)).cloned());
    ids.extend(
        from.settled
            .iter()
            .filter(|(id, settlement)| settlement.outcome != "cancelled" && !seen(id))
            .map(|(id, _)| id.clone()),
    );
    ids
}

/// Does `survivor` hold variables `other` doesn't know (an entry it lacks or holds with another
/// write identity, or a staged rebind it doesn't share)? Those are what a forget `survivor` never
/// saw could delete although they may be newer than it.
fn holds_unknown(survivor: &Project, other: &Project, tombstones: &BTreeSet<String>) -> bool {
    let entries = survivor.entries.iter().any(|(name, entry)| {
        !tombstones.contains(name)
            && other
                .entries
                .get(name)
                .is_none_or(|known| known.wid != entry.wid)
    });
    let staged = survivor.rebind.is_some() && survivor.rebind != other.rebind;
    entries || staged
}

/// T2 + M2: forgets the record holding the project's variables never saw. An active one (not
/// settled there) is requested again at its current epoch so its isolation rotates the generation;
/// a joined request whose target that record already settled is promoted to a forget of its own
/// (F-1: never "covered" by a settlement that didn't list it); a finished one is requested again.
/// When that record holds variables the other copy didn't know (`protect`), they are kept but
/// blocked, and isolating needs the person's decision. With nothing to protect (F-3), an operation
/// already isolated is left as it is and nothing waits for the person.
fn activate_unseen(
    unseen: Vec<String>,
    forget: &mut BTreeMap<String, ForgetOp>,
    joiners: &mut BTreeMap<String, Join>,
    reopen: &mut BTreeMap<String, Settlement>,
    settled_ids: &BTreeSet<String>,
    epoch: u64,
    protect: bool,
) {
    let active = |forget: &BTreeMap<String, ForgetOp>, id: &String| {
        forget.contains_key(id) && !settled_ids.contains(id)
    };
    for id in unseen {
        let target = if active(forget, &id) {
            Some(id.clone())
        } else {
            joiners
                .get(&id)
                .map(|join| join.target.clone())
                .filter(|target| active(forget, target))
        };
        if let Some(target) = target {
            if let Some(op) = forget.get_mut(&target) {
                if protect {
                    op.phase = Phase::Requested;
                    op.isolated_by = None;
                    op.requested_epoch = epoch;
                    op.decision = true;
                } else if op.phase == Phase::Requested {
                    op.requested_epoch = op.requested_epoch.max(epoch);
                }
            }
            continue;
        }
        if !protect {
            continue;
        }
        if let Some(join) = joiners.remove(&id) {
            // F-1: its target is settled (or gone) here; promoted itself, so normalisation can't
            // settle it as covered by a forget that never listed it.
            forget.insert(
                id,
                ForgetOp {
                    extra: join.extra.clone(),
                    decision: true,
                    explicit: join.explicit,
                    phase: Phase::Requested,
                    kind: join.kind.clone(),
                    at: join.at,
                    requested_epoch: epoch,
                    isolated_by: None,
                    retry: join.retry,
                    folder: join.folder.clone(),
                },
            );
            continue;
        }
        if let Some(settlement) = reopen.get(&id).cloned() {
            if settlement.outcome == "cancelled" {
                continue;
            }
            reopen.remove(&id);
            forget.insert(
                id,
                ForgetOp {
                    extra: settlement.extra.clone(),
                    decision: true,
                    explicit: false,
                    phase: Phase::Requested,
                    kind: settlement.kind.clone(),
                    at: settlement.at,
                    requested_epoch: epoch,
                    isolated_by: None,
                    retry: false,
                    folder: settlement.folder.clone(),
                },
            );
        }
    }
}

fn merge_project(x: &Project, y: &Project) -> Project {
    let mut settled = x.settled.clone();
    for (op, value) in &y.settled {
        settled
            .entry(op.clone())
            .and_modify(|current| *current = merge_settlement(current, value))
            .or_insert_with(|| value.clone());
    }
    let mut forget = x.forget.clone();
    for (op, value) in &y.forget {
        forget
            .entry(op.clone())
            .and_modify(|current| {
                if value.phase == Phase::Isolated && current.phase != Phase::Isolated {
                    current.phase = Phase::Isolated;
                    current.isolated_by = value.isolated_by.clone();
                }
                current.folder = merge_folder(&current.folder, &value.folder);
                current.decision |= value.decision;
                current.explicit |= value.explicit;
            })
            .or_insert_with(|| value.clone());
    }
    let mut joiners = x.joiners.clone();
    for (op, value) in &y.joiners {
        joiners
            .entry(op.clone())
            .and_modify(|current| {
                current.folder = merge_folder(&current.folder, &value.folder);
                current.explicit |= value.explicit;
            })
            .or_insert_with(|| value.clone());
    }
    let mut tombstones: BTreeSet<String> = x.tombstones.union(&y.tombstones).cloned().collect();
    // G-1: variables held from a generation conflict stay held, unless a copy deleted them itself
    // (its own tombstone: a forget or "Delete them" there). The merge's own tombstones below never
    // include held names.
    let mut held: BTreeSet<String> = x
        .held
        .union(&y.held)
        .filter(|name| !tombstones.contains(*name))
        .cloned()
        .collect();
    let orphans: BTreeSet<String> = x.orphans.union(&y.orphans).cloned().collect();
    let server_conflict = x.server_conflict
        || y.server_conflict
        || (x.server.is_some() && y.server.is_some() && x.server != y.server);
    let rebind = match (&x.rebind, &y.rebind) {
        (Some(a), Some(b)) if a != b => {
            // Two different attempts: keep one deterministically; the other's staged names can
            // never commit (its verification fails) and are tombstoned.
            let (keep, drop) = if (a.at, &a.owner.op) <= (b.at, &b.owner.op) {
                (a, b)
            } else {
                (b, a)
            };
            for item in &drop.items {
                tombstones.insert(item.staged_name.clone());
            }
            Some(keep.clone())
        }
        (Some(a), _) | (None, Some(a)) => Some(a.clone()),
        (None, None) => None,
    };
    // T2: forgets one copy holds that the copy whose entries survive never saw, with whether that
    // copy holds variables the other didn't know (they are protected by a decision).
    let mut unseen: Vec<(Vec<String>, bool)> = Vec::new();
    let mut result = if x.epoch != y.epoch {
        let (winner, loser) = if x.epoch > y.epoch { (x, y) } else { (y, x) };
        tombstones.extend(
            loser
                .entries
                .keys()
                .filter(|name| !held.contains(*name))
                .cloned(),
        );
        unseen.push((
            unseen_forgets(loser, winner),
            holds_unknown(winner, loser, &tombstones),
        ));
        winner.clone()
    } else if x.generation != y.generation {
        // G-1: same epoch, different generations (one copy rebound, the other kept saving). Which
        // set is current can't be told, so neither is usable and neither is deleted: both are
        // held, unusable and unswept, until the person deletes them or forgets the project. The
        // project continues in a new generation.
        // K-1: every live entry of either copy, even one the other copy tombstoned: at the same
        // epoch a tombstone comes from a rebind, a legacy cleanup or normalisation, never from a
        // forget (a forget raises the epoch), so it says nothing about a newer save the other copy
        // made under the same name.
        held.extend(x.entries.keys().chain(y.entries.keys()).cloned());
        let mut fresh = x.clone();
        fresh.epoch = x.epoch + 1;
        fresh.generation = new_generation();
        fresh.entries.clear();
        fresh
    } else {
        // F-2: same epoch and generation: entries from both copies survive, so each direction.
        unseen.push((unseen_forgets(x, y), holds_unknown(y, x, &tombstones)));
        unseen.push((unseen_forgets(y, x), holds_unknown(x, y, &tombstones)));
        let mut both = x.clone();
        for (name, entry) in &y.entries {
            both.entries
                .entry(name.clone())
                .and_modify(|current| {
                    if entry.rev > current.rev {
                        *current = entry.clone();
                    } else if entry.rev == current.rev && entry.wid != current.wid {
                        // Same revision, different writes: neither may be trusted silently.
                        current.contested = true;
                    }
                })
                .or_insert_with(|| entry.clone());
        }
        both
    };
    // A cancellation never wins over a folder recorded as moved (in either copy): the forget
    // continues. An operation that exists only as such a settlement is requested again, at the
    // current epoch, so its isolation rotates the generation.
    let moved = |folder: &Option<FolderState>| {
        folder.as_ref().is_some_and(|folder| {
            matches!(folder.outcome, FolderOutcome::Trashed | FolderOutcome::Gone)
        })
    };
    let reopened: Vec<String> = settled
        .iter()
        .filter(|(id, settlement)| {
            settlement.outcome == "cancelled"
                && (moved(&settlement.folder)
                    || forget.get(*id).is_some_and(|op| moved(&op.folder)))
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in reopened {
        let Some(settlement) = settled.remove(&id) else {
            continue;
        };
        forget
            .entry(id)
            .and_modify(|op| op.folder = merge_folder(&op.folder, &settlement.folder))
            .or_insert_with(|| ForgetOp {
                extra: Default::default(),
                decision: false,
                explicit: false,
                phase: Phase::Requested,
                kind: settlement.kind.clone(),
                at: settlement.at,
                requested_epoch: result.epoch,
                isolated_by: None,
                retry: false,
                folder: settlement.folder.clone(),
            });
    }
    let settled_ids: BTreeSet<String> = settled.keys().cloned().collect();
    for (ids, protect) in unseen {
        activate_unseen(
            ids,
            &mut forget,
            &mut joiners,
            &mut settled,
            &settled_ids,
            result.epoch,
            protect,
        );
    }
    result.entries.retain(|name, _| !tombstones.contains(name));
    // A held name is never deleted by the merge itself (K-1); a copy's own explicit deletion was
    // applied above (such a name isn't held).
    tombstones.retain(|name| !held.contains(name));
    result.tombstones = tombstones;
    result.held = held;
    result.orphans = orphans;
    result.forget = forget;
    result.joiners = joiners;
    result.settled = settled;
    result.rebind = rebind;
    result.sweeping = merge_owners(&x.sweeping, &y.sweeping);
    // N-2: a reservation can't outlive its name's deletion mark: a name held now is never swept.
    result
        .sweeping
        .retain(|name, _| !result.held.contains(name));
    result.extra.absorb(&x.extra);
    result.extra.absorb(&y.extra);
    result.server_conflict = server_conflict;
    if result.server.is_none() {
        result.server = x.server.clone().or_else(|| y.server.clone());
    }
    result
}

// ---- invariants ----

/// Names live state refers to: entries (any state), old-settings targets, staged rebind names.
#[cfg(test)]
pub(crate) fn live_refs_contains(runtime: &super::Runtime, name: &str) -> bool {
    runtime
        .index
        .locked(|index| live_refs(index).contains(name))
        .unwrap_or(false)
}

pub(crate) fn live_refs(index: &Index) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for project in index.projects.values() {
        names.extend(project.entries.keys().cloned());
        if let Some(op) = &project.rebind {
            names.extend(op.items.iter().map(|item| item.staged_name.clone()));
        }
    }
    for records in index.legacy.values() {
        for record in records.values() {
            // Only a claim or migration still writing keeps its target alive; a settled record's
            // credential (if any) is referenced by its entry.
            if matches!(record.state, LegacyState::Claiming | LegacyState::Migrating) {
                if let Some(target) = &record.target {
                    names.insert(target.name.clone());
                }
            }
        }
    }
    names
}

/// Applies the invariants after every load, merge and change. Idempotent; never touches the store.
pub(crate) fn normalize(index: &mut Index) {
    let in_flight_before = in_flight(index);
    let refs = live_refs(index);
    for project in index.projects.values_mut() {
        project.orphans.retain(|name| !refs.contains(name));
        project.held.retain(|name| !refs.contains(name));
        normalize_forget(project);
        // Entries whose current name can't be derived (B1 defence), unless a rebind is running.
        if project.rebind.is_none() {
            let dest = if project.slot == "local" {
                Some("local".to_owned())
            } else {
                project.server.as_ref().map(|server| server.digest.clone())
            };
            if let Some(dest) = dest {
                let stray: Vec<String> = project
                    .entries
                    .iter()
                    .filter(|(name, entry)| {
                        **name
                            != super::entry_name(
                                &project.root,
                                &project.slot,
                                &dest,
                                &entry.path,
                                &project.generation,
                            )
                    })
                    .map(|(name, _)| name.clone())
                    .collect();
                for name in stray {
                    project.entries.remove(&name);
                    project.tombstones.insert(name);
                }
            }
        }
        let tombstones = project.tombstones.clone();
        project.entries.retain(|name, _| !tombstones.contains(name));
    }
    index
        .inherited_orphans
        .retain(|name, _| !refs.contains(name));
    // D-B: an entry this normalisation dropped (tombstoned, stray) whose write may still arrive.
    let live = live_refs(index);
    let dropped: Vec<String> = in_flight_before
        .into_iter()
        .filter(|name| !live.contains(name))
        .collect();
    if !dropped.is_empty() {
        let now = wall_now_ms();
        for name in dropped {
            watch_late(index, &name, now);
        }
    }
}

/// The forget rules applied on every normalisation: settled operations are dropped; joiners whose
/// target is gone are settled only when the target's confirmation listed them, otherwise kept as
/// unresolved (isolation covered by the target, awaiting their own confirmation) or promoted.
fn normalize_forget(project: &mut Project) {
    let settled = project.settled.clone();
    project.forget.retain(|id, _| !settled.contains_key(id));
    let joiners = std::mem::take(&mut project.joiners);
    for (id, join) in joiners {
        if settled.contains_key(&id) {
            continue;
        }
        if project.forget.contains_key(&join.target) {
            project.joiners.insert(id, join);
            continue;
        }
        let promoted = |phase: Phase, isolated_by: Option<String>| ForgetOp {
            extra: Default::default(),
            decision: false,
            explicit: join.explicit,
            phase,
            kind: join.kind.clone(),
            at: join.at,
            requested_epoch: join.requested_epoch,
            isolated_by,
            retry: join.retry,
            folder: join.folder.clone(),
        };
        match settled.get(&join.target) {
            Some(target) if target.outcome == "done" && target.covered.contains(&id) => {
                project.settled.insert(
                    id,
                    Settlement {
                        extra: Default::default(),
                        outcome: "done-via".into(),
                        kind: join.kind.clone(),
                        at: unix_now(),
                        via: Some(join.target.clone()),
                        covered: BTreeSet::new(),
                        isolated_epoch: None,
                        folder: join.folder.clone(),
                    },
                );
            }
            Some(target)
                if target.outcome == "done"
                    && target
                        .isolated_epoch
                        .is_some_and(|epoch| join.requested_epoch < epoch) =>
            {
                let epoch = target.isolated_epoch.unwrap_or(0);
                let op = promoted(
                    Phase::Isolated,
                    Some(format!("covered:{}:{epoch}", join.target)),
                );
                project.forget.insert(id, op);
            }
            _ => {
                let op = promoted(Phase::Requested, None);
                project.forget.insert(id, op);
            }
        }
    }
}

// ---- succession ----

/// Names an unfinished operation in `from` may have written (or that `from` meant to delete).
pub(crate) fn inventory(from: &Index) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for project in from.projects.values() {
        for (name, entry) in &project.entries {
            if matches!(entry.state, EntryState::Pending | EntryState::Session) {
                names.insert(name.clone());
            }
        }
        names.extend(project.tombstones.iter().cloned());
        names.extend(project.orphans.iter().cloned());
        names.extend(project.sweeping.keys().cloned());
        if let Some(op) = &project.rebind {
            names.extend(op.items.iter().map(|item| item.staged_name.clone()));
        }
    }
    for records in from.legacy.values() {
        for record in records.values() {
            if matches!(record.state, LegacyState::Claiming | LegacyState::Migrating) {
                if let Some(target) = &record.target {
                    names.insert(target.name.clone());
                }
            }
        }
    }
    names.extend(from.inherited_orphans.keys().cloned());
    names.extend(from.sweeping.keys().cloned());
    names.extend(from.late_watch.keys().cloned());
    names
}

/// Safety state from `from` into `out`: settlements, active forget operations and joiners, and the
/// epoch rule. Never entries.
pub(crate) fn carry_safety(out: &mut Index, from: &Index) {
    // A late write may still reach a name the other record was watching, whichever record wins.
    merge_watch(&mut out.late_watch, &from.late_watch);
    for (key, source) in &from.projects {
        let has_safety = !source.settled.is_empty()
            || !source.forget.is_empty()
            || !source.joiners.is_empty()
            || !source.held.is_empty();
        if !out.projects.contains_key(key) {
            if !has_safety {
                continue;
            }
            out.projects.insert(
                key.clone(),
                Project {
                    extra: Default::default(),
                    root: source.root.clone(),
                    slot: source.slot.clone(),
                    epoch: source.epoch,
                    generation: new_generation(),
                    server: source.server.clone(),
                    ..Default::default()
                },
            );
        }
        let Some(target) = out.projects.get_mut(key) else {
            continue;
        };
        // G-1: held variables are kept wherever the record goes (unusable, unswept).
        target.held.extend(
            source
                .held
                .iter()
                .filter(|name| !target.tombstones.contains(*name))
                .cloned(),
        );
        // M2: this record's saved variables for the project are kept (they may be newer than a
        // forget the other record holds) but blocked; isolating them needs the person's decision.
        let protect = holds_unknown(target, source, &target.tombstones);
        let unseen = unseen_forgets(source, target);
        for (op, value) in &source.settled {
            if protect && value.outcome != "cancelled" && unseen.contains(op) {
                continue; // requested again below, instead of being recorded as finished here
            }
            target
                .settled
                .entry(op.clone())
                .and_modify(|current| *current = merge_settlement(current, value))
                .or_insert_with(|| value.clone());
        }
        let mut carried: Vec<String> = Vec::new();
        for (op, value) in &source.forget {
            if !target.settled.contains_key(op) && !target.forget.contains_key(op) {
                target.forget.insert(op.clone(), value.clone());
                carried.push(op.clone());
            }
        }
        for (op, value) in &source.joiners {
            if !target.settled.contains_key(op) {
                target
                    .joiners
                    .entry(op.clone())
                    .or_insert_with(|| value.clone());
            }
        }
        if protect && !unseen.is_empty() {
            // T2 + M2: requested again at this record's epoch (its isolation rotates this
            // generation), waiting for the person; nothing is tombstoned here. The epoch isn't
            // raised: that would make this record's own forgets count as superseded.
            let mut settled_unseen: BTreeMap<String, Settlement> = source
                .settled
                .iter()
                .filter(|(id, _)| unseen.contains(id))
                .map(|(id, value)| (id.clone(), value.clone()))
                .collect();
            let settled_ids: BTreeSet<String> = target.settled.keys().cloned().collect();
            activate_unseen(
                unseen,
                &mut target.forget,
                &mut target.joiners,
                &mut settled_unseen,
                &settled_ids,
                target.epoch,
                true,
            );
            continue;
        }
        if source.epoch > target.epoch {
            let names: Vec<String> = target.entries.keys().cloned().collect();
            target.tombstones.extend(names);
            target.entries.clear();
            target.epoch = source.epoch;
            target.generation = new_generation();
        }
        // T2: an operation this record never saw was never applied to its entries. It is requested
        // again at this record's epoch, so its isolation rotates this generation (it can never
        // count as superseded here, nor as already isolated by the other record's rotation).
        // F-3: nothing of this record's to protect: an operation already isolated is left as it is
        // (it completes without the person); a requested one is requested at this epoch.
        for op in carried {
            if let Some(op) = target.forget.get_mut(&op) {
                if op.phase == Phase::Requested {
                    op.requested_epoch = op.requested_epoch.max(target.epoch);
                }
            }
        }
    }
}

/// A running process followed a successor: its in-memory copy's safety state and unfinished names
/// are added to the successor (same lineage; never entries).
pub(crate) fn contribute_safety(successor: &mut Index, old: &Index) {
    carry_safety(successor, old);
    watch_dropped(successor, &[old], wall_now_ms());
    let refs = live_refs(successor);
    for name in inventory(old) {
        if refs.contains(&name) {
            for project in successor.projects.values_mut() {
                if let Some(entry) = project.entries.get_mut(&name) {
                    entry.contested = true;
                }
            }
        } else {
            successor
                .inherited_orphans
                .entry(name)
                .or_insert_with(|| old.lineage.clone());
        }
    }
}

/// A successor record: the chosen content (or empty), with safety carried over from every other
/// source and their unfinished names inherited as orphans (or marking chosen entries contested).
pub(crate) fn build_successor(chosen: Option<&Index>, others: &[Index], seen: &[String]) -> Index {
    let mut out = chosen.cloned().unwrap_or_default();
    let previous_lineage = out.lineage.clone();
    out.v = 2;
    out.lineage = new_lineage();
    out.sweeping.clear();
    for project in out.projects.values_mut() {
        // An attempt from a replaced record can never commit: roll it back.
        if let Some(op) = project.rebind.take() {
            project
                .tombstones
                .extend(op.items.into_iter().map(|item| item.staged_name));
        }
        project.sweeping.clear();
    }
    // A credential committed in any source record stays recoverable by choosing that record: it is
    // never treated as an unfinished write (orphaned and swept) because another record listed it.
    let committed_elsewhere: BTreeSet<String> = others
        .iter()
        .flat_map(|other| other.projects.values())
        .flat_map(|project| project.entries.iter())
        .filter(|(_, entry)| entry.state == EntryState::Committed)
        .map(|(name, _)| name.clone())
        .collect();
    let mut unfinished: BTreeMap<String, String> = BTreeMap::new();
    for other in others {
        for name in inventory(other) {
            if committed_elsewhere.contains(&name) {
                continue;
            }
            unfinished
                .entry(name)
                .or_insert_with(|| other.lineage.clone());
        }
    }
    for project in out.projects.values_mut() {
        for (name, entry) in project.entries.iter_mut() {
            if unfinished.contains_key(name) {
                entry.contested = true;
            }
        }
    }
    let refs = live_refs(&out);
    for (name, lineage) in unfinished {
        if !refs.contains(&name) {
            out.inherited_orphans.entry(name).or_insert(lineage);
        }
    }
    for other in others {
        carry_safety(&mut out, other);
    }
    let mut predecessors: Vec<String> = Vec::new();
    if !previous_lineage.is_empty() {
        predecessors.push(previous_lineage);
    }
    for lineage in seen {
        if !lineage.is_empty() && !predecessors.contains(lineage) && *lineage != out.lineage {
            predecessors.push(lineage.clone());
        }
    }
    for lineage in out.predecessors.clone() {
        if !predecessors.contains(&lineage) {
            predecessors.push(lineage);
        }
    }
    predecessors.truncate(PREDECESSORS_KEEP);
    out.predecessors = predecessors;
    normalize(&mut out);
    let mut sources: Vec<&Index> = others.iter().collect();
    sources.extend(chosen);
    watch_dropped(&mut out, &sources, wall_now_ms());
    out
}
