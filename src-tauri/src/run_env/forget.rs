//! Forget operations (B3): Rust's first durable step (R-1, `requested`) is the linearisation point.
//!
//! - Operations are `remove` (variables only) or `delete` (with the project folder). Several may
//!   be active; they are processed one at a time in `(at, id)` order (the head).
//! - A request joins an active operation only while that operation is `Requested`; otherwise it is
//!   queued as its own operation.
//! - Isolation rotates the project's generation and epoch (tombstoning every credential), unless
//!   the epoch already moved since the request (`superseded`), or a confirmed target covered it.
//!   A first-attempt `delete` is isolated only after its folder was reported trashed or found gone
//!   (`trash-first`), on behalf of a joiner that is a retry or has its folder trashed or gone, or by
//!   the person's explicit override.
//! - Confirmation (after the page's clean-up) settles the operation as `done`, listing exactly the
//!   joiners it covers, which become `done-via`. Cancellation (only while `requested`) settles it as
//!   `cancelled` and promotes its joiners. Nothing completes implicitly.
//! - A `delete` operation's folder outcome (`pending`, `trashed`, `notTrashed`, `gone`) is recorded
//!   independently of its variables, and never changes them.

use super::index::{Baseline, FolderOutcome, FolderState, ForgetOp, Join, Settlement};
use super::maintenance::Check;
use super::*;

/// What the page asks for, to request a forget.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ForgetArgs {
    pub root: String,
    pub host_id: Option<String>,
    pub op_id: String,
    /// "remove" or "delete".
    pub kind: Option<String>,
    pub retry: bool,
    /// The folder the page will trash (delete only).
    pub folder_path: Option<String>,
    /// For `isolate`: the joiner this isolation is performed for.
    pub on_behalf_of: Option<String>,
    /// For `isolate`: the person's explicit "forget them anyway" (first-attempt delete only).
    pub user_override: bool,
    /// For `folder`: "trashed" or "notTrashed". For `acknowledge`: "keep-folder" or "stop-checking".
    pub value: Option<String>,
    /// For `request`: the person asked for this forget themselves ("Remove all", "Delete project"),
    /// so it decides a forget waiting for their decision (F-4). Automatic requests (New Project's
    /// cleanup of its path) never do.
    pub explicit: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Variables {
    /// "active", "queued", "joined", "settled" or "unknown".
    pub state: &'static str,
    pub phase: Option<&'static str>,
    pub target: Option<String>,
    pub outcome: Option<String>,
    pub via: Option<String>,
    pub isolated_by: Option<String>,
    /// M2: isolating it needs the person's explicit decision.
    pub decision: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    pub outcome: &'static str,
    pub path: String,
    pub ack: Vec<String>,
    /// "present", "absent" or "unavailable" (pending and not-trashed only).
    pub check: Option<&'static str>,
    pub reason: Option<&'static str>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpStatus {
    pub op: String,
    pub root: String,
    pub host_id: Option<String>,
    pub kind: String,
    pub retry: bool,
    pub variables: Variables,
    pub folder: Option<FolderView>,
    /// Why it needs attention: "variables", "folder" (pending/not-trashed, not handed back).
    pub attention: Vec<&'static str>,
}

/// The folder is recorded as moved to the trash, or found gone: the forget can't be cancelled.
pub(crate) fn folder_moved(folder: &Option<FolderState>) -> bool {
    folder.as_ref().is_some_and(|folder| {
        matches!(folder.outcome, FolderOutcome::Trashed | FolderOutcome::Gone)
    })
}

fn phase_code(phase: Phase) -> &'static str {
    match phase {
        Phase::Requested => "requested",
        Phase::Isolated => "isolated",
    }
}

fn head(project: &Project) -> Option<String> {
    project
        .forget
        .iter()
        .min_by(|(a_id, a), (b_id, b)| (a.at, *a_id).cmp(&(b.at, *b_id)))
        .map(|(id, _)| id.clone())
}

fn folder_view(folder: &Option<FolderState>) -> Option<FolderView> {
    folder.as_ref().map(|folder| FolderView {
        outcome: folder.outcome.code(),
        path: folder.path.clone(),
        ack: folder.ack.iter().cloned().collect(),
        check: None,
        reason: None,
    })
}

/// Where an operation id is, in a project.
fn op_status(project: &Project, id: &str) -> Option<OpStatus> {
    let host_id = project.slot.strip_prefix("ssh:").map(str::to_owned);
    let base = |kind: &str, retry: bool, variables: Variables, folder: &Option<FolderState>| {
        let mut attention = Vec::new();
        if variables.state != "settled" {
            attention.push("variables");
        }
        if let Some(state) = folder {
            if matches!(
                state.outcome,
                FolderOutcome::Pending | FolderOutcome::NotTrashed
            ) && state.ack.is_empty()
                && variables.state == "settled"
                // A cancelled delete moved nothing: there is no folder question to ask.
                && variables.outcome.as_deref() != Some("cancelled")
            {
                attention.push("folder");
            }
        }
        OpStatus {
            op: id.to_owned(),
            root: project.root.clone(),
            host_id: host_id.clone(),
            kind: kind.to_owned(),
            retry,
            variables,
            folder: folder_view(folder),
            attention,
        }
    };
    if let Some(op) = project.forget.get(id) {
        let is_head = head(project).as_deref() == Some(id);
        return Some(base(
            &op.kind,
            op.retry,
            Variables {
                state: if is_head || op.phase == Phase::Isolated {
                    "active"
                } else {
                    "queued"
                },
                phase: Some(phase_code(op.phase)),
                target: None,
                outcome: None,
                via: None,
                isolated_by: op.isolated_by.clone(),
                decision: op.decision,
            },
            &op.folder,
        ));
    }
    if let Some(join) = project.joiners.get(id) {
        return Some(base(
            &join.kind,
            join.retry,
            Variables {
                state: "joined",
                phase: project
                    .forget
                    .get(&join.target)
                    .map(|target| phase_code(target.phase)),
                target: Some(join.target.clone()),
                outcome: None,
                via: None,
                isolated_by: None,
                decision: false,
            },
            &join.folder,
        ));
    }
    if let Some(settled) = project.settled.get(id) {
        return Some(base(
            &settled.kind,
            false,
            Variables {
                state: "settled",
                phase: None,
                target: None,
                outcome: Some(settled.outcome.clone()),
                via: settled.via.clone(),
                isolated_by: None,
                decision: false,
            },
            &settled.folder,
        ));
    }
    None
}

/// The folder's identity (parent folder) for a later absence check.
pub(crate) fn baseline_of(path: &Path) -> Option<Baseline> {
    let parent = path.parent()?;
    let metadata = std::fs::metadata(parent).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(Baseline {
            extra: Default::default(),
            dev: metadata.dev(),
            ino: metadata.ino(),
            created: 0,
        })
    }
    #[cfg(not(unix))]
    {
        let created = metadata
            .created()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|time| time.as_nanos() as u64)?;
        Some(Baseline {
            extra: Default::default(),
            dev: 0,
            ino: 0,
            created,
        })
    }
}

impl Runtime {
    pub(crate) fn forget_project_key(
        &self,
        root: &str,
        host_id: Option<&str>,
    ) -> std::result::Result<(String, String, String), Block> {
        match host_id.filter(|id| !id.is_empty()) {
            Some(id) => {
                let root = norm_remote_root(root)?;
                let slot = format!("ssh:{id}");
                Ok((project_key(&root, &slot), root, slot))
            }
            None => {
                let root = self.probes.canonical_root(root)?;
                Ok((project_key(&root, "local"), root, "local".into()))
            }
        }
    }

    fn status_of(&self, key: &str, id: &str) -> std::result::Result<OpStatus, Block> {
        self.index
            .locked(|index| {
                index
                    .projects
                    .get(key)
                    .and_then(|project| op_status(project, id))
            })?
            .ok_or(Block::new("forget-unknown"))
    }

    /// R-1: records the operation (or joins/queues it) and drops this process's tickets for the
    /// project, in the same lock section.
    pub(crate) fn forget_request(&self, args: &ForgetArgs) -> std::result::Result<OpStatus, Block> {
        let (key, root, slot) = self.forget_project_key(&args.root, args.host_id.as_deref())?;
        let kind = match args.kind.as_deref().unwrap_or("remove") {
            "delete" => "delete",
            "remove" => "remove",
            _ => return Err(Block::new("forget-kind-invalid")),
        };
        let folder = if kind == "delete" {
            let path = args.folder_path.clone().unwrap_or_else(|| root.clone());
            let local = slot == "local";
            // The page's folder must lead to this project (a link to it is fine).
            let valid =
                !local || self.probes.canonical_root(&path).ok().as_deref() == Some(root.as_str());
            if !valid {
                return Err(Block::new("forget-folder-invalid"));
            }
            Some(FolderState {
                extra: Default::default(),
                outcome: FolderOutcome::Pending,
                baseline: if local {
                    baseline_of(Path::new(&path))
                } else {
                    None
                },
                path,
                ack: BTreeSet::new(),
            })
        } else {
            None
        };
        self.index.transact(|index| {
            let project = index
                .projects
                .entry(key.clone())
                .or_insert_with(|| Project {
                    extra: Default::default(),
                    root: root.clone(),
                    slot: slot.clone(),
                    generation: index::new_generation(),
                    ..Default::default()
                });
            if op_status(project, &args.op_id).is_none() {
                let at = index::unix_now();
                let requested_epoch = project.epoch;
                // Join the first `Requested` operation in order; otherwise queue a new one.
                let mut order: Vec<(&String, &ForgetOp)> = project.forget.iter().collect();
                order.sort_by(|(a_id, a), (b_id, b)| (a.at, *a_id).cmp(&(b.at, *b_id)));
                let target = order
                    .iter()
                    .find(|(_, op)| op.phase == Phase::Requested)
                    .map(|(id, _)| (*id).clone());
                match target {
                    Some(target) => {
                        project.joiners.insert(
                            args.op_id.clone(),
                            Join {
                                extra: Default::default(),
                                explicit: args.explicit,
                                target: target.clone(),
                                kind: kind.to_owned(),
                                requested_epoch,
                                retry: args.retry,
                                at,
                                folder: folder.clone(),
                            },
                        );
                        // M2: the person asked to forget this project's variables themselves: that
                        // is the decision a carried forget waits for (F-4: an automatic request
                        // never is).
                        if args.explicit {
                            if let Some(op) = project.forget.get_mut(&target) {
                                op.decision = false;
                                op.explicit = true;
                            }
                        }
                    }
                    None => {
                        project.forget.insert(
                            args.op_id.clone(),
                            ForgetOp {
                                extra: Default::default(),
                                decision: false,
                                explicit: args.explicit,
                                phase: Phase::Requested,
                                kind: kind.to_owned(),
                                at,
                                requested_epoch,
                                isolated_by: None,
                                retry: args.retry,
                                folder: folder.clone(),
                            },
                        );
                    }
                }
                // Same lock section: this process's tickets for the project are dropped (zeroed).
                self.tickets.release(&key);
            }
            Ok(())
        })?;
        self.status_of(&key, &args.op_id)
    }

    /// R-Cancel: only while `requested` (nothing rotated). Joiners are promoted, not cancelled.
    pub(crate) fn forget_cancel(&self, args: &ForgetArgs) -> std::result::Result<OpStatus, Block> {
        let (key, _, _) = self.forget_project_key(&args.root, args.host_id.as_deref())?;
        // T1 / D-A: whatever was reported, a delete whose folder is found gone now is never
        // cancelled (a failed report or a move that failed late can't make it cancellable).
        self.establish_absence(&key, &args.op_id)?;
        let allowed = self.index.transact(|index| {
            let project = index
                .projects
                .get_mut(&key)
                .ok_or(Block::new("forget-unknown"))?;
            let Some(op) = project.forget.get(&args.op_id).cloned() else {
                return Ok(false);
            };
            if op.phase != Phase::Requested {
                return Ok(false);
            }
            // Once the folder is recorded as moved to the trash (or gone), cancelling would leave
            // the variables usable by a project recreated at the same path: never allowed.
            if folder_moved(&op.folder) {
                return Ok(false);
            }
            // M2: cancelling a forget the saved variables never saw would make them usable again.
            if op.decision {
                return Ok(false);
            }
            project.forget.remove(&args.op_id);
            let mut joiners: Vec<(String, Join)> = project
                .joiners
                .iter()
                .filter(|(_, join)| join.target == args.op_id)
                .map(|(id, join)| (id.clone(), join.clone()))
                .collect();
            joiners.sort_by(|(a_id, a), (b_id, b)| (a.at, a_id).cmp(&(b.at, b_id)));
            for (id, _) in &joiners {
                project.joiners.remove(id);
            }
            if let Some(((first_id, first), rest)) =
                joiners.split_first().map(|(f, r)| (f.clone(), r))
            {
                project.forget.insert(
                    first_id.clone(),
                    ForgetOp {
                        extra: Default::default(),
                        decision: false,
                        explicit: first.explicit,
                        phase: Phase::Requested,
                        kind: first.kind.clone(),
                        at: first.at,
                        requested_epoch: first.requested_epoch,
                        isolated_by: None,
                        retry: first.retry,
                        folder: first.folder.clone(),
                    },
                );
                for (id, join) in rest {
                    let mut join = join.clone();
                    join.target = first_id.clone();
                    project.joiners.insert(id.clone(), join);
                }
            }
            project.settled.insert(
                args.op_id.clone(),
                Settlement {
                    extra: Default::default(),
                    outcome: "cancelled".into(),
                    kind: op.kind.clone(),
                    at: index::unix_now(),
                    via: None,
                    covered: BTreeSet::new(),
                    isolated_epoch: None,
                    folder: op.folder.clone(),
                },
            );
            index.remember_done(&args.op_id, true);
            Ok(true)
        })?;
        let status = self.status_of(&key, &args.op_id)?;
        if allowed {
            Ok(status)
        } else {
            Err(Block::new("cancel-not-allowed")
                .with(serde_json::to_value(&status).unwrap_or_default()))
        }
    }

    /// R-2: isolates the head operation (one durable write), under the guards described above.
    pub(crate) fn forget_isolate(&self, args: &ForgetArgs) -> std::result::Result<OpStatus, Block> {
        let (key, _, _) = self.forget_project_key(&args.root, args.host_id.as_deref())?;
        let rotated = self.index.transact(|index| {
            let project = index
                .projects
                .get_mut(&key)
                .ok_or(Block::new("forget-unknown"))?;
            let Some(op) = project.forget.get(&args.op_id).cloned() else {
                // Settled or joined: nothing to isolate here.
                return if project.settled.contains_key(&args.op_id)
                    || project.joiners.contains_key(&args.op_id)
                {
                    Ok(false)
                } else {
                    Err(Block::new("forget-unknown"))
                };
            };
            if op.phase == Phase::Isolated {
                return Ok(false);
            }
            if head(project).as_deref() != Some(args.op_id.as_str()) {
                return Err(Block::new("forget-queued"));
            }
            // M2: never isolated (and its variables deleted) without the person's decision. The
            // project stays blocked meanwhile, as for any active forget.
            if op.decision && !args.user_override {
                return Err(Block::new("decision-needed"));
            }
            let trashed = |folder: &Option<FolderState>| {
                folder.as_ref().is_some_and(|folder| {
                    matches!(folder.outcome, FolderOutcome::Trashed | FolderOutcome::Gone)
                })
            };
            if op.kind == "delete" && !op.retry && !trashed(&op.folder) && !args.user_override {
                let helper = args
                    .on_behalf_of
                    .as_ref()
                    .and_then(|id| project.joiners.get(id));
                let allowed = helper.is_some_and(|join| {
                    join.target == args.op_id && (join.retry || trashed(&join.folder))
                });
                if !allowed {
                    return Err(Block::new("trash-first"));
                }
            }
            let mut rotated = false;
            let isolated_by = if args.user_override && op.kind == "delete" && !trashed(&op.folder) {
                "override".to_owned()
            } else if op.requested_epoch < project.epoch {
                format!("superseded:{}", project.epoch)
            } else {
                rotated = true;
                String::new()
            };
            let isolated_by = if rotated {
                let names: Vec<String> = project.entries.keys().cloned().collect();
                project.tombstones.extend(names);
                let orphans = std::mem::take(&mut project.orphans);
                project.tombstones.extend(orphans);
                project.entries.clear();
                project.generation = index::new_generation();
                project.epoch += 1;
                // A rebind running now can never commit (its base epoch is gone): abort it.
                if let Some(rebind) = project.rebind.as_mut() {
                    rebind.aborted = true;
                    project
                        .tombstones
                        .extend(rebind.items.iter().map(|item| item.staged_name.clone()));
                }
                format!("rotated:{}", project.epoch)
            } else if isolated_by == "override" {
                // The person chose to forget them without the folder outcome: isolate fully.
                let names: Vec<String> = project.entries.keys().cloned().collect();
                project.tombstones.extend(names);
                let orphans = std::mem::take(&mut project.orphans);
                project.tombstones.extend(orphans);
                project.entries.clear();
                project.generation = index::new_generation();
                project.epoch += 1;
                if let Some(rebind) = project.rebind.as_mut() {
                    rebind.aborted = true;
                    project
                        .tombstones
                        .extend(rebind.items.iter().map(|item| item.staged_name.clone()));
                }
                rotated = true;
                "override".to_owned()
            } else {
                isolated_by
            };
            if let Some(stored) = project.forget.get_mut(&args.op_id) {
                stored.phase = Phase::Isolated;
                stored.isolated_by = Some(isolated_by);
            }
            // K-3: whichever way isolation was satisfied (rotated, override, superseded), the
            // variables held from a generation conflict are deleted with the project's variables,
            // but only for the person's own forget or override (N-1: never an automatic one).
            if op.explicit || args.user_override {
                let held = std::mem::take(&mut project.held);
                project.tombstones.extend(held);
            }
            for records in index.legacy.values_mut() {
                for record in records.values_mut() {
                    if record.by_project.as_deref() != Some(key.as_str()) {
                        continue;
                    }
                    match record.state {
                        LegacyState::ClaimedLocal
                        | LegacyState::Migrating
                        | LegacyState::Migrated => {
                            record.state = LegacyState::ForgottenLocal;
                            record.op = Some(args.op_id.clone());
                            // The credential it pointed at was just tombstoned: it must not stay
                            // a live reference, or the sweep could never delete it.
                            record.target = None;
                        }
                        LegacyState::Claiming => {
                            record.state = LegacyState::Open;
                            record.round += 1;
                            record.op = None;
                            record.by_kind = None;
                            record.by_project = None;
                            record.target = None;
                        }
                        _ => {}
                    }
                }
            }
            Ok(rotated)
        })?;
        if rotated {
            self.session().retain(|_, value| value.project != key);
            self.tickets.release(&key);
        }
        self.maintenance_now(std::time::Duration::from_secs(2));
        self.status_of(&key, &args.op_id)
    }

    /// FE-2: the page cleaned up its local data. Settles the operation and the joiners it covers.
    pub(crate) fn forget_confirm(&self, args: &ForgetArgs) -> std::result::Result<OpStatus, Block> {
        let (key, _, _) = self.forget_project_key(&args.root, args.host_id.as_deref())?;
        self.index.transact(|index| {
            let project = index
                .projects
                .get_mut(&key)
                .ok_or(Block::new("forget-unknown"))?;
            if project.settled.contains_key(&args.op_id) {
                project.forget.remove(&args.op_id);
                return Ok(());
            }
            let op = match project.forget.get(&args.op_id) {
                Some(op) if op.phase == Phase::Isolated => op.clone(),
                _ => return Err(Block::new("forget-confirm-not-allowed")),
            };
            project.forget.remove(&args.op_id);
            // K-3: also when the operation was isolated without passing through `forget_isolate`
            // (a joiner promoted as covered by an earlier isolation): confirming a forget deletes
            // the project's held variables, if it is the person's own forget (N-1).
            if op.explicit {
                let held = std::mem::take(&mut project.held);
                project.tombstones.extend(held);
            }
            let covered: Vec<(String, Join)> = project
                .joiners
                .iter()
                .filter(|(_, join)| join.target == args.op_id)
                .map(|(id, join)| (id.clone(), join.clone()))
                .collect();
            let epoch = project.epoch;
            for (id, join) in &covered {
                project.joiners.remove(id);
                project.settled.insert(
                    id.clone(),
                    Settlement {
                        extra: Default::default(),
                        outcome: "done-via".into(),
                        kind: join.kind.clone(),
                        at: index::unix_now(),
                        via: Some(args.op_id.clone()),
                        covered: BTreeSet::new(),
                        isolated_epoch: None,
                        folder: join.folder.clone(),
                    },
                );
            }
            project.settled.insert(
                args.op_id.clone(),
                Settlement {
                    extra: Default::default(),
                    outcome: "done".into(),
                    kind: op.kind.clone(),
                    at: index::unix_now(),
                    via: None,
                    covered: covered.iter().map(|(id, _)| id.clone()).collect(),
                    isolated_epoch: Some(epoch),
                    folder: op.folder.clone(),
                },
            );
            index.remember_done(&args.op_id, false);
            for (id, _) in &covered {
                index.remember_done(id, false);
            }
            Ok(())
        })?;
        self.status_of(&key, &args.op_id)
    }

    fn with_folder<T>(
        project: &mut Project,
        id: &str,
        change: impl FnOnce(&mut FolderState, bool) -> std::result::Result<T, Block>,
    ) -> std::result::Result<T, Block> {
        // `retry_requested`: a retry whose own op (or join target) isn't isolated yet.
        if let Some(op) = project.forget.get_mut(id) {
            let retry_requested = op.retry && op.phase == Phase::Requested;
            return match op.folder.as_mut() {
                Some(folder) => change(folder, retry_requested),
                None => Err(Block::new("not-a-delete")),
            };
        }
        if let Some(join) = project.joiners.get(id).cloned() {
            let target_isolated = project
                .forget
                .get(&join.target)
                .is_some_and(|target| target.phase == Phase::Isolated);
            let retry_requested = join.retry && !target_isolated;
            let join = project
                .joiners
                .get_mut(id)
                .ok_or(Block::new("forget-unknown"))?;
            return match join.folder.as_mut() {
                Some(folder) => change(folder, retry_requested),
                None => Err(Block::new("not-a-delete")),
            };
        }
        if let Some(settled) = project.settled.get_mut(id) {
            return match settled.folder.as_mut() {
                Some(folder) => change(folder, false),
                None => Err(Block::new("not-a-delete")),
            };
        }
        Err(Block::new("forget-unknown"))
    }

    /// The page's folder report for a delete operation: changes only that operation's folder state.
    pub(crate) fn forget_folder(&self, args: &ForgetArgs) -> std::result::Result<OpStatus, Block> {
        let (key, _, _) = self.forget_project_key(&args.root, args.host_id.as_deref())?;
        let next = match args.value.as_deref() {
            Some("trashed") => FolderOutcome::Trashed,
            Some("notTrashed") => FolderOutcome::NotTrashed,
            _ => return Err(Block::new("folder-outcome-invalid")),
        };
        if next == FolderOutcome::NotTrashed {
            // T1: the page reports "not moved" when moving failed, but a move can fail after the
            // folder went. A conclusive absence wins (recorded `gone`; outcomes never go back).
            self.establish_absence(&key, &args.op_id)?;
        }
        self.index.transact(|index| {
            let project = index
                .projects
                .get_mut(&key)
                .ok_or(Block::new("forget-unknown"))?;
            Self::with_folder(project, &args.op_id, |folder, retry_requested| {
                if retry_requested {
                    return Err(Block::new("isolate-first"));
                }
                if folder.outcome.may_become(next) {
                    folder.outcome = next;
                }
                Ok(())
            })
        })?;
        self.status_of(&key, &args.op_id)
    }

    /// A fresh check of a local delete's folder (not one already recorded as moved): a conclusive
    /// absence (parent readable, same identity as at the request, folder not there) records `gone`.
    /// Anything else changes nothing: an unknown outcome stays unknown.
    fn establish_absence(&self, key: &str, op_id: &str) -> std::result::Result<(), Block> {
        let target = self.index.locked(|index| {
            let project = index.projects.get(key)?;
            if project.slot != "local" {
                return None;
            }
            let folder = match project.forget.get(op_id) {
                Some(op) => op.folder.clone(),
                None => project
                    .joiners
                    .get(op_id)
                    .and_then(|join| join.folder.clone()),
            }?;
            if folder.outcome == FolderOutcome::Trashed || folder.outcome == FolderOutcome::Gone {
                return None;
            }
            Some((folder.path, folder.baseline))
        })?;
        let Some((path, baseline)) = target else {
            return Ok(());
        };
        if self.maintenance.checker.fresh(&path, baseline.as_ref()) != Check::Absent {
            return Ok(());
        }
        self.index.transact(|index| {
            if let Some(project) = index.projects.get_mut(key) {
                let _ = Self::with_folder(project, op_id, |folder, _| {
                    if folder.ack.is_empty() && folder.outcome.may_become(FolderOutcome::Gone) {
                        folder.outcome = FolderOutcome::Gone;
                    }
                    Ok(())
                });
            }
            Ok(())
        })
    }

    /// The person's decision about a delete operation's folder: never changes facts or variables.
    pub(crate) fn forget_acknowledge(
        &self,
        args: &ForgetArgs,
    ) -> std::result::Result<OpStatus, Block> {
        let (key, _, _) = self.forget_project_key(&args.root, args.host_id.as_deref())?;
        let ack = match args.value.as_deref() {
            Some("keep-folder") => "keep-folder",
            Some("stop-checking") => "stop-checking",
            _ => return Err(Block::new("acknowledge-invalid")),
        };
        self.index.transact(|index| {
            let project = index
                .projects
                .get_mut(&key)
                .ok_or(Block::new("forget-unknown"))?;
            Self::with_folder(project, &args.op_id, |folder, _| {
                folder.ack.insert(ack.to_owned());
                Ok(())
            })
        })?;
        self.status_of(&key, &args.op_id)
    }

    /// Statuses for the page: its own op ids, every operation needing attention (with folder
    /// checks; a conclusive absence records `gone`), the active projects and forgotten old settings.
    pub(crate) fn forget_status(
        &self,
        op_ids: &[String],
    ) -> std::result::Result<serde_json::Value, Block> {
        // Folder checks run outside the index locks (cached, never blocking for long).
        let candidates: Vec<(String, String, String, Option<Baseline>)> =
            self.index.locked(|index| {
                let mut out = Vec::new();
                for (key, project) in &index.projects {
                    let mut push = |id: &String, folder: &Option<FolderState>| {
                        if let Some(folder) = folder {
                            if matches!(
                                folder.outcome,
                                FolderOutcome::Pending | FolderOutcome::NotTrashed
                            ) && !folder.ack.contains("stop-checking")
                                && !folder.ack.contains("keep-folder")
                            {
                                out.push((
                                    key.clone(),
                                    id.clone(),
                                    folder.path.clone(),
                                    folder.baseline.clone(),
                                ));
                            }
                        }
                    };
                    for (id, op) in &project.forget {
                        push(id, &op.folder);
                    }
                    for (id, join) in &project.joiners {
                        push(id, &join.folder);
                    }
                    for (id, settled) in &project.settled {
                        push(id, &settled.folder);
                    }
                }
                out
            })?;
        let mut checks: BTreeMap<String, Check> = BTreeMap::new();
        let mut absent: Vec<(String, String)> = Vec::new();
        for (key, id, path, baseline) in &candidates {
            let local = self
                .index
                .locked(|index| index.projects.get(key).map(|p| p.slot == "local"))?
                .unwrap_or(false);
            let check = if local {
                self.maintenance.checker.check(path, baseline.as_ref())
            } else {
                Check::Unavailable("not-local")
            };
            if check == Check::Absent {
                absent.push((key.clone(), id.clone()));
            }
            checks.insert(id.clone(), check);
        }
        if !absent.is_empty() {
            self.index.transact(|index| {
                for (key, id) in &absent {
                    if let Some(project) = index.projects.get_mut(key) {
                        let _ = Self::with_folder(project, id, |folder, _| {
                            if folder.ack.is_empty()
                                && folder.outcome.may_become(FolderOutcome::Gone)
                            {
                                folder.outcome = FolderOutcome::Gone;
                            }
                            Ok(())
                        });
                    }
                }
                Ok(())
            })?;
        }
        let (ops, attention, projects, forgotten, revision) = self.index.locked(|index| {
            let mut ops = Vec::new();
            let mut attention = Vec::new();
            let mut projects = Vec::new();
            let with_check = |mut status: OpStatus| {
                if let (Some(folder), Some(check)) = (status.folder.as_mut(), checks.get(&status.op)) {
                    if matches!(folder.outcome, "pending" | "notTrashed") {
                        folder.check = Some(check.code());
                        folder.reason = check.reason();
                    }
                }
                status
            };
            for project in index.projects.values() {
                for id in op_ids {
                    if let Some(status) = op_status(project, id) {
                        ops.push(with_check(status));
                    }
                }
                let ids: BTreeSet<&String> = project
                    .forget
                    .keys()
                    .chain(project.joiners.keys())
                    .chain(project.settled.keys())
                    .collect();
                for id in ids {
                    if let Some(status) = op_status(project, id) {
                        if !status.attention.is_empty() {
                            attention.push(with_check(status));
                        }
                    }
                }
                if !project.forget.is_empty() || !project.joiners.is_empty() {
                    projects.push(serde_json::json!({
                        "root": project.root,
                        "hostId": project.slot.strip_prefix("ssh:"),
                        "ops": project.forget.iter().map(|(id, op)| serde_json::json!({ "op": id, "phase": phase_code(op.phase), "kind": op.kind, "retry": op.retry, "head": head(project).as_deref() == Some(id.as_str()) })).collect::<Vec<_>>(),
                        "joiners": project.joiners.iter().map(|(id, join)| serde_json::json!({ "op": id, "target": join.target, "kind": join.kind })).collect::<Vec<_>>(),
                    }));
                }
            }
            let forgotten: Vec<serde_json::Value> = index
                .legacy
                .values()
                .flat_map(|records| records.iter())
                .filter(|(_, record)| record.state == LegacyState::ForgottenLocal)
                .map(|(path, record)| serde_json::json!({ "root": record.root, "path": path, "op": record.op }))
                .collect();
            (ops, attention, projects, forgotten, index.revision())
        })?;
        let done: Vec<serde_json::Value> = ops
            .iter()
            .filter(|status| status.variables.state == "settled")
            .map(|status| serde_json::json!({ "op": status.op, "cancelled": status.variables.outcome.as_deref() == Some("cancelled") }))
            .collect();
        Ok(serde_json::json!({
            "ops": ops,
            "attention": attention,
            "projects": projects,
            "done": done,
            "forgottenLegacy": forgotten,
            "revision": revision,
        }))
    }
}
