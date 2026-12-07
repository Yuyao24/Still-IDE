//! Launch tickets and permits: the only way run variables reach a process.
//!
//! 1. `resolve` (the page's `run_env_resolve`) evaluates the file under the index lock and stores
//!    the variables in a ticket in this process's memory; the page gets only a token (slot + nonce).
//! 2. A launch command redeems the token: the ticket is taken out of its slot first (single use),
//!    then its binding (project, file, operation, target, `.env` setting), freshness (the credential
//!    re-read and compared by digest) and stamp (the index state) are checked. The result is a
//!    `LaunchPermit` owned by the launch's worker.
//! 3. Every spawn that passes the variables to a process goes through `LaunchPermit::spawn`, which
//!    re-checks the shared index under the shared lock and spawns while holding it, so no process can
//!    start after a forget's first durable step (R-1), in any Still process.
//!
//! Tickets expire after 15 s, permits after 120 s. Both hold their secrets in `SecretBytes`, which
//! are zeroed when dropped. Another process's tickets and permits can't be erased from here; they
//! become unusable through the shared index.

use super::secret::SecretBytes;
use super::*;
use std::time::{Duration, Instant};

pub(crate) const TICKET_LIFETIME: Duration = Duration::from_secs(15);
pub(crate) const PERMIT_LIFETIME: Duration = Duration::from_secs(120);
pub(crate) const SLOTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Debugger {
    Python,
    Java,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileMode {
    Cpu,
    Memory,
}
/// The operation, derived by Rust (from the request at resolution, from the command at redemption).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Run,
    Build,
    Debug(Debugger),
    Profile(ProfileMode),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Local {
        root: String,
    },
    Container {
        identity: String,
    },
    Ssh {
        host_id: String,
        root: String,
        destination: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct BindingKey {
    pub project: String,
    pub path: String,
    pub op: Op,
    pub dotenv: bool,
    pub target: Target,
}

pub(crate) fn debugger_for(path: &str) -> Option<Debugger> {
    if path.ends_with(".py") {
        Some(Debugger::Python)
    } else if path.ends_with(".java") {
        Some(Debugger::Java)
    } else {
        None
    }
}

struct Ticket {
    nonce: SecretBytes,
    created: Instant,
    window: &'static str,
    binding: BindingKey,
    stamp: SecretBytes,
    source: Source,
    digest: SecretBytes,
    text: SecretBytes,
    name: String,
    legacy_key: Option<(String, String)>,
    destination: String,
}

impl std::fmt::Debug for Ticket {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Ticket {{ op: {:?}, source: {:?}, nonce: [redacted], digest: [redacted], stamp: [redacted], text: [redacted] }}", self.binding.op, self.source)
    }
}

/// This process's tickets: a fixed array of slots, allocated once and never moved, so a ticket's
/// nonce is never copied by a reallocation; looked up by slot number, compared in constant time.
pub(crate) struct TicketTable {
    slots: Mutex<Vec<Option<Ticket>>>,
    sweeping: std::sync::atomic::AtomicBool,
}

impl Default for TicketTable {
    fn default() -> Self {
        let mut slots = Vec::with_capacity(SLOTS);
        slots.resize_with(SLOTS, || None);
        TicketTable {
            slots: Mutex::new(slots),
            sweeping: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl TicketTable {
    fn slots(&self) -> std::sync::MutexGuard<'_, Vec<Option<Ticket>>> {
        match self.slots.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
    /// Drops (zeroes) every ticket for a project.
    pub fn release(&self, project: &str) {
        let mut slots = self.slots();
        for slot in slots.iter_mut() {
            if slot
                .as_ref()
                .is_some_and(|ticket| ticket.binding.project == project && ticket.window == "main")
            {
                *slot = None;
            }
        }
    }
    pub fn clear(&self) {
        let mut slots = self.slots();
        for slot in slots.iter_mut() {
            *slot = None;
        }
    }
    pub fn expire(&self, now: Instant) -> usize {
        let mut slots = self.slots();
        for slot in slots.iter_mut() {
            if slot
                .as_ref()
                .is_some_and(|ticket| now.duration_since(ticket.created) > TICKET_LIFETIME)
            {
                *slot = None;
            }
        }
        slots.iter().filter(|slot| slot.is_some()).count()
    }
    #[cfg(test)]
    pub fn occupied(&self) -> usize {
        self.slots().iter().filter(|slot| slot.is_some()).count()
    }
    fn insert(&self, ticket: Ticket) -> usize {
        let mut slots = self.slots();
        let index = match slots.iter().position(|slot| slot.is_none()) {
            Some(index) => index,
            // Full: the oldest is evicted (zeroed).
            None => slots
                .iter()
                .enumerate()
                .min_by_key(|(_, slot)| slot.as_ref().map(|ticket| ticket.created))
                .map(|(index, _)| index)
                .unwrap_or(0),
        };
        slots[index] = Some(ticket);
        index
    }
    /// Takes the ticket out of its slot (single use). A wrong nonce also discards it.
    fn take(&self, slot: usize, nonce: &[u8]) -> Option<Ticket> {
        let mut slots = self.slots();
        let ticket = slots.get_mut(slot)?.take()?;
        if ticket.nonce.ct_eq(nonce) {
            Some(ticket)
        } else {
            None
        }
    }
}

fn start_sweeper(runtime: &Arc<Runtime>) {
    use std::sync::atomic::Ordering;
    if runtime.tickets.sweeping.swap(true, Ordering::SeqCst) {
        return;
    }
    let weak = Arc::downgrade(runtime);
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(5));
        let Some(runtime) = weak.upgrade() else {
            return;
        };
        if runtime.tickets.expire(runtime.clock.now()) == 0 {
            runtime.tickets.sweeping.store(false, Ordering::SeqCst);
            return;
        }
    });
}

/// What the page asks to launch.
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LaunchRequest {
    /// "run", "build", "debug" or "profile".
    pub kind: String,
    /// "local", "container" or "ssh".
    pub target: String,
    #[serde(default)]
    pub memory: bool,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    pub state: &'static str,
    pub block: Option<Block>,
    pub token: Option<String>,
    /// For variables used from old plain text: the salt the page needs to prove, at launch, that
    /// the old value is unchanged. Nothing for any other source.
    pub proof_salt: Option<String>,
    pub legacy: Option<LegacyView>,
    pub revision: Option<index::Revision>,
}

fn derive_op(request: &LaunchRequest, path: &str) -> std::result::Result<Op, Block> {
    match request.kind.as_str() {
        "run" => Ok(Op::Run),
        "build" => Ok(Op::Build),
        "debug" => debugger_for(path)
            .map(Op::Debug)
            .ok_or(Block::new("unsupported-launch")),
        "profile" if path.ends_with(".py") => Ok(Op::Profile(if request.memory {
            ProfileMode::Memory
        } else {
            ProfileMode::Cpu
        })),
        _ => Err(Block::new("unsupported-launch")),
    }
}

fn target_for(runtime: &Runtime, ident: &Ident, kind: &str) -> std::result::Result<Target, Block> {
    match (kind, &ident.host_id) {
        ("local", None) => Ok(Target::Local {
            root: ident.root.clone(),
        }),
        ("container", None) => Ok(Target::Container {
            identity: runtime.probes.docker(&ident.root)?.digest(),
        }),
        ("ssh", Some(host_id)) => Ok(Target::Ssh {
            host_id: host_id.clone(),
            root: ident.root.clone(),
            destination: ident.dest_digest(),
        }),
        _ => Err(Block::new("unsupported-launch")),
    }
}

pub(crate) fn resolve(
    runtime: &Arc<Runtime>,
    file: &FileRef,
    request: &LaunchRequest,
    legacy: Option<&LegacyIn>,
) -> Resolved {
    match resolve_inner(runtime, file, request, legacy) {
        Ok(resolved) => resolved,
        Err(block) => Resolved {
            state: block.code,
            block: Some(block),
            token: None,
            proof_salt: None,
            legacy: None,
            revision: runtime.index.revision(),
        },
    }
}

fn resolve_inner(
    runtime: &Arc<Runtime>,
    file: &FileRef,
    request: &LaunchRequest,
    legacy: Option<&LegacyIn>,
) -> std::result::Result<Resolved, Block> {
    runtime.tickets.expire(runtime.clock.now());
    let ident = runtime.ident(file)?;
    runtime.rebind_recover(&ident);
    runtime.request_maintenance();
    let op = derive_op(request, &ident.path)?;
    if matches!(op, Op::Profile(_) | Op::Build) && request.target != "local" {
        return Err(Block::new("unsupported-launch"));
    }
    let dotenv = runtime.probes.dotenv()?;
    let target = target_for(runtime, &ident, &request.target)?;
    let eval = runtime.evaluate(&ident, legacy)?;
    let legacy_key = legacy.map(|legacy| (legacy_root_key(&legacy.root), ident.path.clone()));
    let destination = ident.dest_digest();
    let stamp = runtime.index.transact(|index| {
        // The stamp is taken under the lock together with the gates: never from a state in which a
        // forget has begun or the destination changed.
        Runtime::project_gate(&Runtime::project(index, &ident).clone(), &ident)?;
        // N3: the entry must still be exactly what the evaluation used.
        let now = index
            .projects
            .get(&ident.project)
            .and_then(|project| project.entries.get(&eval.name))
            .map(|entry| (entry.state, entry.rev, entry.wid.clone()));
        if now != eval.entry {
            return Err(Block::new("stale-state"));
        }
        Ok(stamp(
            index,
            &ident.project,
            &eval.name,
            legacy_key
                .as_ref()
                .map(|(root, path)| (root.as_str(), path.as_str())),
            runtime.session_rev(&eval.name),
            &destination,
        ))
    })?;
    let proof_salt = if eval.source == Source::ClaimedLocal {
        eval.legacy.as_ref().map(|view| view.salt.clone())
    } else {
        None
    };
    let Eval {
        state,
        source,
        text,
        digest,
        name,
        legacy: legacy_view,
        legacy_tag,
        ..
    } = eval;
    let nonce = SecretBytes::random("ticket.nonce", 32);
    let token_nonce = hex(nonce.as_bytes());
    let ticket = Ticket {
        nonce,
        created: runtime.clock.now(),
        window: "main",
        binding: BindingKey {
            project: ident.project.clone(),
            path: ident.path.clone(),
            op,
            dotenv,
            target,
        },
        stamp: SecretBytes::new("ticket.stamp", stamp),
        source,
        digest: match (source, legacy_tag) {
            (Source::ClaimedLocal, Some(tag)) => {
                SecretBytes::copy_of("ticket.digest", tag.as_bytes())
            }
            _ => digest
                .map(|digest| SecretBytes::copy_of("ticket.digest", digest.as_bytes()))
                .unwrap_or_else(|| SecretBytes::new("ticket.digest", Vec::new())),
        },
        text: match text {
            Some(text) => SecretBytes::copy_of("ticket.text", text.as_bytes()),
            None => SecretBytes::new("ticket.text", Vec::new()),
        },
        name,
        legacy_key,
        destination,
    };
    let slot = runtime.tickets.insert(ticket);
    start_sweeper(runtime);
    Ok(Resolved {
        state,
        block: None,
        token: Some(format!("{slot:02x}{token_nonce}")),
        proof_salt,
        legacy: legacy_view,
        revision: runtime.index.revision(),
    })
}

/// What a launch command actually is, computed by the command itself from its own arguments.
pub struct Actual<'a> {
    pub file: &'a FileRef,
    pub op: Op,
    /// "local", "container" or "ssh".
    pub target: &'a str,
}

/// The permission to start processes with a file's variables, owned by the launch's worker.
pub struct LaunchPermit {
    runtime: Arc<Runtime>,
    /// The verified target: the container identity digest, the SSH destination digest, or the root.
    target: String,
    project: String,
    name: String,
    legacy_key: Option<(String, String)>,
    destination: String,
    stamp: SecretBytes,
    text: SecretBytes,
    dotenv: bool,
    deadline: Instant,
}

impl std::fmt::Debug for LaunchPermit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LaunchPermit { stamp: [redacted], text: [redacted] }")
    }
}

impl LaunchPermit {
    pub fn text(&self) -> &str {
        self.text.as_str()
    }
    pub fn dotenv(&self) -> bool {
        self.dotenv
    }
    /// The digest of the container identity or SSH destination this permit was redeemed for.
    pub fn target_digest(&self) -> &str {
        &self.target
    }
    /// The state check: under the shared index lock, the index must still be what the resolution
    /// saw; then `spawn` runs while the lock is held.
    pub fn spawn<T>(
        &self,
        spawn: impl FnOnce() -> std::io::Result<T>,
    ) -> std::result::Result<T, Block> {
        if self.runtime.clock.now() > self.deadline {
            return Err(Block::new("permit-expired"));
        }
        let session_rev = self.runtime.session_rev(&self.name);
        let outcome =
            self.runtime.index.locked(|index| {
                if index.projects.get(&self.project).is_some_and(|project| {
                    !project.forget.is_empty() || !project.joiners.is_empty()
                }) {
                    return Err(Block::new("forget-pending"));
                }
                let current = stamp(
                    index,
                    &self.project,
                    &self.name,
                    self.legacy_key
                        .as_ref()
                        .map(|(root, path)| (root.as_str(), path.as_str())),
                    session_rev,
                    &self.destination,
                );
                if !self.stamp.ct_eq(&current) {
                    let forgetting = index.projects.get(&self.project).is_some_and(|project| {
                        !project.forget.is_empty() || !project.joiners.is_empty()
                    });
                    return Err(Block::new(if forgetting {
                        "forget-pending"
                    } else {
                        "stale-state"
                    }));
                }
                spawn().map_err(|_| Block::new("spawn-failed"))
            })?;
        outcome
    }
}

/// The variables as name/value pairs (the `.env` file first when the setting is on, then the run
/// configuration). Values are kept in `SecretBytes` until handed to the process builder.
pub fn project_env(cwd: &Path, dotenv: bool, extra: &str) -> Vec<(String, SecretBytes)> {
    let parse = |text: &str| -> Vec<(String, SecretBytes)> {
        text.lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    return None;
                }
                let line = line.strip_prefix("export ").unwrap_or(line);
                let (key, value) = line.split_once('=')?;
                let key = key.trim();
                if key.is_empty()
                    || !key
                        .chars()
                        .all(|char| char.is_ascii_alphanumeric() || char == '_')
                {
                    return None;
                }
                let value = value.trim();
                let value = if value.len() >= 2
                    && ((value.starts_with('"') && value.ends_with('"'))
                        || (value.starts_with('\'') && value.ends_with('\'')))
                {
                    &value[1..value.len() - 1]
                } else {
                    value.split(" #").next().unwrap_or(value).trim()
                };
                Some((
                    key.to_owned(),
                    SecretBytes::from_string("env.value", value.replace("\\n", "\n")),
                ))
            })
            .collect()
    };
    // The file's text is held as a secret too, so it is zeroed once parsed.
    let mut vars = if dotenv {
        std::fs::read_to_string(cwd.join(".env"))
            .map(|text| parse(SecretBytes::from_string("dotenv.text", text).as_str()))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    vars.extend(parse(extra));
    vars
}

/// Redeems a ticket inside a launch command. The ticket is consumed first, whatever happens next.
pub(crate) fn redeem(
    runtime: &Arc<Runtime>,
    token: &str,
    legacy_proof: Option<&str>,
    actual: Actual<'_>,
) -> std::result::Result<LaunchPermit, Block> {
    // 1. Consume (single use; at most one concurrent redemption can win).
    let slot = token
        .get(..2)
        .and_then(|text| usize::from_str_radix(text, 16).ok())
        .ok_or(Block::new("ticket-missing"))?;
    let nonce = SecretBytes::new(
        "redeem.nonce",
        token.get(2..).and_then(unhex).unwrap_or_default(),
    );
    let ticket = runtime
        .tickets
        .take(slot, nonce.as_bytes())
        .ok_or(Block::new("ticket-missing"))?;
    drop(nonce);
    // 2. Expiry.
    if runtime.clock.now().duration_since(ticket.created) > TICKET_LIFETIME {
        return Err(Block::new("ticket-expired"));
    }
    // 3. The command's own operation and target kind; the `.env` setting re-read from Rust's config.
    let target_kind = match ticket.binding.target {
        Target::Local { .. } => "local",
        Target::Container { .. } => "container",
        Target::Ssh { .. } => "ssh",
    };
    if actual.op != ticket.binding.op || actual.target != target_kind {
        return Err(Block::new("binding-mismatch"));
    }
    if runtime.probes.dotenv()? != ticket.binding.dotenv {
        return Err(Block::new("settings-changed"));
    }
    // 4. Target identity, recomputed by the command (slow lookups, outside the index lock).
    let ident = runtime.ident(actual.file).map_err(|block| {
        if block.code.starts_with("destination") {
            block
        } else {
            Block::new("binding-mismatch")
        }
    })?;
    let target = target_for(runtime, &ident, actual.target).map_err(|block| {
        if block.code == "container-unknown" {
            block
        } else {
            Block::new("binding-mismatch")
        }
    })?;
    if ident.project != ticket.binding.project
        || ident.path != ticket.binding.path
        || target != ticket.binding.target
        || ident.dest_digest() != ticket.destination
    {
        return Err(Block::new("binding-mismatch"));
    }
    // 5. Freshness (outside the index lock).
    match ticket.source {
        Source::Credential => {
            if legacy_proof.is_some() {
                return Err(Block::new("legacy-proof-unexpected"));
            }
            let raw = runtime
                .store
                .get(&ticket.name)
                .map_err(|_| Block::new("credential-changed"))?
                .ok_or(Block::new("credential-changed"))?;
            if !ticket.digest.ct_eq(&sha256(raw.as_bytes())) {
                return Err(Block::new("credential-changed"));
            }
        }
        Source::Session => {
            if legacy_proof.is_some() {
                return Err(Block::new("legacy-proof-unexpected"));
            }
            let fresh = runtime
                .session()
                .get(&ticket.name)
                .map(|value| sha256(value.text.as_bytes()));
            if !fresh.is_some_and(|fresh| ticket.digest.ct_eq(&fresh)) {
                return Err(Block::new("credential-changed"));
            }
        }
        Source::ClaimedLocal => {
            let proof = legacy_proof.ok_or(Block::new("legacy-proof-missing"))?;
            if !ticket.digest.ct_eq(proof.as_bytes()) {
                return Err(Block::new("credential-changed"));
            }
        }
        Source::None => {
            if legacy_proof.is_some() {
                return Err(Block::new("legacy-proof-unexpected"));
            }
        }
    }
    // 6. The stamp, under the index lock (and the record's current tag for old plain text).
    let session_rev = runtime.session_rev(&ticket.name);
    runtime.index.locked(|index| {
        if index
            .projects
            .get(&ticket.binding.project)
            .is_some_and(|project| !project.forget.is_empty() || !project.joiners.is_empty())
        {
            return Err(Block::new("forget-pending"));
        }
        let current = stamp(
            index,
            &ticket.binding.project,
            &ticket.name,
            ticket
                .legacy_key
                .as_ref()
                .map(|(root, path)| (root.as_str(), path.as_str())),
            session_rev,
            &ticket.destination,
        );
        if !ticket.stamp.ct_eq(&current) {
            let forgetting = index
                .projects
                .get(&ticket.binding.project)
                .is_some_and(|project| !project.forget.is_empty() || !project.joiners.is_empty());
            return Err(Block::new(if forgetting {
                "forget-pending"
            } else {
                "stale-state"
            }));
        }
        if ticket.source == Source::ClaimedLocal {
            let record_tag = ticket
                .legacy_key
                .as_ref()
                .and_then(|(root, path)| {
                    index.legacy.get(root).and_then(|records| records.get(path))
                })
                .map(|record| record.tag.clone())
                .unwrap_or_default();
            if !ticket.digest.ct_eq(record_tag.as_bytes()) {
                return Err(Block::new("credential-changed"));
            }
        }
        Ok(())
    })??;
    // 7. The permit takes the text; the rest of the ticket is dropped (zeroed) here.
    let Ticket {
        text,
        stamp: ticket_stamp,
        binding,
        name,
        legacy_key,
        destination,
        ..
    } = ticket;
    let target_digest = match &binding.target {
        Target::Local { root } => root.clone(),
        Target::Container { identity } => identity.clone(),
        Target::Ssh { destination, .. } => destination.clone(),
    };
    Ok(LaunchPermit {
        runtime: runtime.clone(),
        target: target_digest,
        project: binding.project,
        name,
        legacy_key,
        destination,
        stamp: SecretBytes::copy_of("permit.stamp", ticket_stamp.as_bytes()),
        text: SecretBytes::copy_of("permit.text", text.as_bytes()),
        dotenv: binding.dotenv,
        deadline: runtime.clock.now() + PERMIT_LIFETIME,
    })
}

// ---- commands ----

#[tauri::command]
pub async fn run_env_resolve(
    app: AppHandle,
    file: FileRef,
    launch: LaunchRequest,
    legacy: Option<LegacyIn>,
) -> std::result::Result<Resolved, Block> {
    let runtime = runtime(&app);
    tauri::async_runtime::spawn_blocking(move || resolve(&runtime, &file, &launch, legacy.as_ref()))
        .await
        .map_err(|_| Block::new("internal"))
}

#[tauri::command]
pub fn run_env_release(
    app: AppHandle,
    root: String,
    host_id: Option<String>,
) -> std::result::Result<(), Block> {
    let runtime = runtime(&app);
    let key = match host_id.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => project_key(&norm_remote_root(&root)?, &format!("ssh:{id}")),
        None => project_key(&runtime.probes.canonical_root(&root)?, "local"),
    };
    runtime.tickets.release(&key);
    Ok(())
}

/// Used by the six launch commands: redeems the page's token for this exact launch.
pub fn redeem_for(
    app: &AppHandle,
    token: &str,
    legacy_proof: Option<&str>,
    file: &FileRef,
    op: Op,
    target: &str,
) -> crate::workspace::Result<LaunchPermit> {
    let runtime = runtime(app);
    redeem(&runtime, token, legacy_proof, Actual { file, op, target })
        .map_err(|block| launch_message(&block))
}

/// The message a refused launch shows (fixed text; the page maps codes to its own wording too).
pub fn launch_message(block: &Block) -> String {
    format!("RUNENV:{}", block.code)
}
