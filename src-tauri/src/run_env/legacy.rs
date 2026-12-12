//! Records for old shared settings (one per folder root and file), kept in Rust's index.
//!
//! Earlier versions kept a file's arguments and variables in the page's local storage under
//! `still.runconfig.<root>`, shared by every project with that path, local or remote, without
//! recording which project they were for. These records make every claim, decline and deletion an
//! explicit, durable, per-path decision. The old data itself stays in the page's storage; Rust only
//! sees what the page sends, and identifies it by a salted tag.

use super::*;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum LegacyState {
    Open,
    Claiming,
    Migrating,
    Migrated,
    Claimed,
    ClaimedLocal,
    ForgottenLocal,
    Deleting,
    Deleted,
    Conflict,
}

impl LegacyState {
    pub fn code(self) -> &'static str {
        match self {
            LegacyState::Open => "open",
            LegacyState::Claiming => "claiming",
            LegacyState::Migrating => "migrating",
            LegacyState::Migrated => "migrated",
            LegacyState::Claimed => "claimed",
            LegacyState::ClaimedLocal => "claimed-local",
            LegacyState::ForgottenLocal => "forgotten-local",
            LegacyState::Deleting => "deleting",
            LegacyState::Deleted => "deleted",
            LegacyState::Conflict => "conflict",
        }
    }
    fn branch(self) -> u8 {
        match self {
            LegacyState::Open => 0,
            LegacyState::Claiming
            | LegacyState::Migrating
            | LegacyState::Migrated
            | LegacyState::Claimed
            | LegacyState::ClaimedLocal
            | LegacyState::ForgottenLocal => 1,
            LegacyState::Deleting | LegacyState::Deleted => 2,
            LegacyState::Conflict => 3,
        }
    }
    fn rank(self) -> u8 {
        match self {
            LegacyState::Open => 0,
            LegacyState::Claiming | LegacyState::ClaimedLocal | LegacyState::Deleting => 1,
            LegacyState::Migrating => 2,
            LegacyState::Migrated | LegacyState::Deleted => 3,
            LegacyState::Claimed => 4,
            LegacyState::ForgottenLocal => 5,
            LegacyState::Conflict => 9,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct Target {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: super::index::Extra,
    pub project: String,
    pub generation: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub(crate) struct LegacyRecord {
    /// Fields from another version of Still, kept as they are.
    #[serde(flatten)]
    pub extra: super::index::Extra,
    /// The root string of the old key (`still.runconfig.<root>`), so a forget can tell the page
    /// which path to remove.
    pub root: String,
    pub round: u64,
    pub state: LegacyState,
    pub salt: String,
    pub tag: String,
    pub op: Option<String>,
    /// "local" or "remote": shown to other projects, no host id.
    pub by_kind: Option<String>,
    pub by_project: Option<String>,
    pub target: Option<Target>,
    pub declined_by: BTreeMap<String, String>,
    pub acknowledged_by: BTreeSet<String>,
    pub candidates: Vec<LegacyRecord>,
    pub history: BTreeMap<u64, String>,
    pub at: u64,
}

impl Default for LegacyRecord {
    fn default() -> Self {
        LegacyRecord {
            extra: Default::default(),
            root: String::new(),
            round: 1,
            state: LegacyState::Open,
            salt: String::new(),
            tag: String::new(),
            op: None,
            by_kind: None,
            by_project: None,
            target: None,
            declined_by: BTreeMap::new(),
            acknowledged_by: BTreeSet::new(),
            candidates: Vec::new(),
            history: BTreeMap::new(),
            at: 0,
        }
    }
}

/// `SHA-256(salt ‖ enc(args) ‖ enc(env))`, where `enc(x)` is the UTF-8 length as a little-endian
/// u64 followed by the bytes, and an absent value is the length `u64::MAX` with no bytes. The page
/// computes the same with WebCrypto (shared vectors in `tag_vectors.json`).
pub(crate) fn tag(salt_hex: &str, args: Option<&str>, env: Option<&str>) -> String {
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    context.update(&unhex(salt_hex).unwrap_or_default());
    for part in [args, env] {
        match part {
            Some(text) => {
                context.update(&(text.len() as u64).to_le_bytes());
                context.update(text.as_bytes());
            }
            None => context.update(&u64::MAX.to_le_bytes()),
        }
    }
    hex(context.finish().as_ref())
}

pub(crate) fn new_salt() -> String {
    hex(super::secret::SecretBytes::random("salt", 32).as_bytes())
}

/// Two index copies disagree about a path's record. Never silently picks a branch.
/// Merges two copies of one record; fields from another version of Still found in either copy
/// are kept.
pub(crate) fn merge_records(x: &LegacyRecord, y: &LegacyRecord) -> LegacyRecord {
    let mut out = merge_records_known(x, y);
    out.extra.absorb(&x.extra);
    out.extra.absorb(&y.extra);
    out
}

fn merge_records_known(x: &LegacyRecord, y: &LegacyRecord) -> LegacyRecord {
    if x == y {
        return x.clone();
    }
    if x.round != y.round {
        let (newer, older) = if x.round > y.round { (x, y) } else { (y, x) };
        let mut result = newer.clone();
        result.history.extend(older.history.clone());
        return result;
    }
    let same_line = x.state.branch() == y.state.branch()
        || x.state == LegacyState::Open
        || y.state == LegacyState::Open;
    let same_owner = x.state == LegacyState::Open
        || y.state == LegacyState::Open
        || (x.op == y.op && x.by_project == y.by_project);
    let forgot = |a: &LegacyRecord, b: &LegacyRecord| {
        a.state == LegacyState::ForgottenLocal && b.state == LegacyState::Deleted && a.op == b.op
    };
    if x.state != LegacyState::Conflict
        && y.state != LegacyState::Conflict
        && x.tag == y.tag
        && x.salt == y.salt
        && ((same_line && same_owner) || forgot(x, y) || forgot(y, x))
    {
        let (later, other) = if x.state.rank() >= y.state.rank() {
            (x, y)
        } else {
            (y, x)
        };
        let mut result = later.clone();
        result.declined_by.extend(other.declined_by.clone());
        result.acknowledged_by.extend(other.acknowledged_by.clone());
        return result;
    }
    let mut candidates = Vec::new();
    for record in [x, y] {
        if record.state == LegacyState::Conflict {
            candidates.extend(record.candidates.clone());
        } else {
            candidates.push(record.clone());
        }
    }
    LegacyRecord {
        extra: Default::default(),
        root: x.root.clone(),
        round: x.round,
        state: LegacyState::Conflict,
        salt: x.salt.clone(),
        tag: x.tag.clone(),
        candidates,
        at: index::unix_now(),
        ..Default::default()
    }
}
