//! Rebinding a remote project's variables after its SSH destination changed (B1).
//!
//! - **copy**: R0 registers the attempt (a lease) and writes a `RebindOp` naming every committed
//!   entry and an attempt-unique staged name for it (generation `staged_generation`), without
//!   touching `entries`. R2 copies each value under its staged name, inside the name's stripe,
//!   after re-verifying the attempt (Rule W), with a fresh write identity. R3 re-checks everything
//!   (the attempt, no forget, the base epoch and generation, the binding, the destination just
//!   recomputed) and commits in one write: the staged names become the entries, every old name is
//!   tombstoned, the binding moves. Any failure rolls back (RB): staged names are tombstoned, the
//!   binding stays, the old values stay usable at the old destination only.
//! - **fresh / delete** (R4): one write tombstones every entry and any leftover staged name, rotates
//!   the generation and moves the binding. No store write happens before it.
//! - A leftover attempt is rolled back only by takeover: its owner instance is dead, or the owner is
//!   this runtime and the attempt's command is no longer running.

use super::index::{Binding, RebindItem, RebindOp};
use super::instance::Owner;
use super::*;

impl Runtime {
    fn rollback_rebind(project: &mut Project) {
        if let Some(op) = project.rebind.take() {
            project
                .tombstones
                .extend(op.items.into_iter().map(|item| item.staged_name));
        }
    }

    /// Rolls back a leftover attempt whose owner has stopped (never a live one).
    pub(crate) fn rebind_recover(&self, ident: &Ident) {
        let live = self.live_ops.lock();
        let _ = self.index.transact(|index| {
            if let Some(project) = index.projects.get_mut(&ident.project) {
                if let Some(op) = &project.rebind {
                    if self.owner_stopped(&op.owner, &live) {
                        Self::rollback_rebind(project);
                    }
                }
            }
            Ok(())
        });
    }

    pub(crate) fn owner_stopped(&self, owner: &Owner, live: &BTreeSet<String>) -> bool {
        if owner.instance == self.instance.id {
            !live.contains(&owner.op)
        } else {
            instance::is_dead(&self.index.dir, &owner.instance)
        }
    }

    pub(crate) fn rebind(
        &self,
        ident: &Ident,
        mode: &str,
        expected_old: Option<&str>,
        expected_new: &str,
    ) -> std::result::Result<(), Block> {
        let destination = ident.destination.clone().ok_or(Block::new("not-remote"))?;
        if destination.digest() != expected_new {
            return Err(Block::new("destination-changed"));
        }
        let new_binding = Binding {
            extra: Default::default(),
            digest: destination.digest(),
            display: destination.display(),
        };
        let op_id = hex(SecretBytes::random("rebind-op", 12).as_bytes());
        let _lease = self.live_ops.register(&op_id);
        let owner = Owner {
            extra: Default::default(),
            instance: self.instance.id.clone(),
            op: op_id.clone(),
        };
        // R0 / R1 (and R4 for fresh/delete), in one lock section after the lease.
        let plan = {
            let live = self.live_ops.lock();
            let writers = live.clone();
            let result = self.index.transact(|index| {
                let lineage = index.lineage.clone();
                let project = Self::project(index, ident);
                if !project.forget.is_empty() || !project.joiners.is_empty() {
                    return Err(Block::new("forget-pending"));
                }
                if let Some(existing) = &project.rebind {
                    if self.owner_stopped(&existing.owner, &live) {
                        Self::rollback_rebind(project);
                    } else {
                        return Err(Block::new("rebind-in-progress"));
                    }
                }
                if project.server.as_ref().map(|server| server.digest.as_str()) != expected_old
                    && !project.server_conflict
                {
                    return Err(Block::new("stale-state"));
                }
                let old_digest = project
                    .server
                    .as_ref()
                    .map(|server| server.digest.clone())
                    .unwrap_or_default();
                let key = ident.project.clone();
                let legacy_busy = index.legacy.values().any(|records| {
                    records.values().any(|record| {
                        record.by_project.as_deref() == Some(key.as_str())
                            && matches!(
                                record.state,
                                LegacyState::Claiming
                                    | LegacyState::Migrating
                                    | LegacyState::Deleting
                            )
                    })
                });
                if legacy_busy {
                    return Err(Block::new("rebind-legacy-busy"));
                }
                let project = Self::project(index, ident);
                if mode != "copy" {
                    // R4: no store write before this commit.
                    let names: Vec<String> = project.entries.keys().cloned().collect();
                    project.tombstones.extend(names);
                    project.entries.clear();
                    project.generation = index::new_generation();
                    project.server = Some(new_binding.clone());
                    project.server_conflict = false;
                    return Ok(None);
                }
                // Only values Still can vouch for are copied: a contested entry (or one a running
                // writer is still writing) must be resolved first; copying it would give an
                // unverified value a new, trusted identity.
                if project.entries.values().any(|entry| entry.contested) {
                    return Err(Block::new("rebind-contested"));
                }
                if project.entries.values().any(|entry| {
                    entry.state == EntryState::Pending && self.writer_live(&entry.writer, &writers)
                }) {
                    return Err(Block::new("write-in-progress"));
                }
                let staged_generation = index::new_generation();
                let mut items = Vec::new();
                for (old_name, entry) in &project.entries {
                    let expected = entry_name(
                        &ident.root,
                        &ident.slot,
                        &old_digest,
                        &entry.path,
                        &project.generation,
                    );
                    if &expected != old_name || entry.state != EntryState::Committed {
                        continue;
                    }
                    items.push(RebindItem {
                        extra: Default::default(),
                        old_name: old_name.clone(),
                        staged_name: entry_name(
                            &ident.root,
                            &ident.slot,
                            &new_binding.digest,
                            &entry.path,
                            &staged_generation,
                        ),
                        path: entry.path.clone(),
                        rev: entry.rev,
                        wid: hex(SecretBytes::random("wid", 16).as_bytes()),
                        source_wid: entry.wid.clone(),
                    });
                }
                let op = RebindOp {
                    extra: Default::default(),
                    owner: owner.clone(),
                    old_digest,
                    new_digest: new_binding.digest.clone(),
                    new_display: new_binding.display.clone(),
                    base_epoch: project.epoch,
                    base_generation: project.generation.clone(),
                    staged_generation,
                    items,
                    aborted: false,
                    at: index::unix_now(),
                };
                project.rebind = Some(op.clone());
                Ok(Some((op, lineage)))
            });
            drop(live);
            result?
        };
        let Some((op, lineage)) = plan else {
            self.session()
                .retain(|_, value| value.project != ident.project);
            self.maintenance_now(std::time::Duration::from_secs(2));
            return Ok(());
        };
        // R2: copy each value under its staged name (Rule W per name).
        let mut failed: Option<Block> = None;
        for item in &op.items {
            let key = ident.project.clone();
            let verify = |index: &Index| -> std::result::Result<(), Block> {
                if index.lineage != lineage {
                    return Err(Block::new("lineage-changed"));
                }
                let project = index.projects.get(&key).ok_or(Block::new("stale-state"))?;
                match &project.rebind {
                    Some(current)
                        if current.owner == owner
                            && !current.aborted
                            && project.epoch == op.base_epoch
                            && project.generation == op.base_generation
                            && current
                                .items
                                .iter()
                                .any(|i| i.staged_name == item.staged_name) =>
                    {
                        Ok(())
                    }
                    _ => Err(Block::new("rebind-aborted")),
                }
            };
            let outcome = self.guarded(&item.staged_name, verify, |store| {
                let value = match store.get(&item.old_name) {
                    Ok(Some(value)) => value,
                    Ok(None) => return Err(Block::because("missing", REASON_MISSING)),
                    Err(_) => return Err(Block::because("unavailable", REASON_UNAVAILABLE)),
                };
                let (stored_rev, stored_wid, text) =
                    parse_stored(&value).ok_or(Block::because("unreadable", REASON_UNREADABLE))?;
                // Exactly the value the source entry recorded: same write identity, same
                // revision. Anything else (a foreign write, an older copy) is never copied.
                if stored_rev < item.rev {
                    return Err(Block::because("stale", REASON_STALE));
                }
                if stored_wid != item.source_wid || stored_rev != item.rev {
                    return Err(Block::because("unreadable", REASON_CONTESTED));
                }
                let fresh = encode_stored(item.rev, &item.wid, text.as_str());
                match store
                    .set(&item.staged_name, fresh.as_str())
                    .and_then(|()| store.get(&item.staged_name))
                {
                    Ok(Some(back)) if back.ct_eq(fresh.as_bytes()) => Ok(()),
                    _ => Err(Block::because("unavailable", REASON_MISMATCH)),
                }
            });
            match outcome {
                Ok(Ok(())) => {}
                Ok(Err(block)) | Err(block) => {
                    failed = Some(block);
                    break;
                }
            }
        }
        // R3: the destination, recomputed just before the commit.
        let now_digest = ident
            .host_id
            .as_deref()
            .and_then(|host| self.probes.destination(host).ok())
            .map(|destination| destination.digest());
        if failed.is_none() && now_digest.as_deref() != Some(op.new_digest.as_str()) {
            failed = Some(Block::new("destination-changed"));
        }
        let key = ident.project.clone();
        let committed = self.index.transact(|index| {
            let same_lineage = index.lineage == lineage;
            let Some(project) = index.projects.get_mut(&key) else {
                return Ok(false);
            };
            let ours = project
                .rebind
                .as_ref()
                .is_some_and(|current| current.owner == owner);
            if !ours {
                return Ok(false);
            }
            let current = project.rebind.clone().unwrap_or(op.clone());
            let valid = failed.is_none()
                && same_lineage
                && !current.aborted
                && project.forget.is_empty()
                && project.joiners.is_empty()
                && project.epoch == op.base_epoch
                && project.generation == op.base_generation
                && (project.server.as_ref().map(|s| s.digest.as_str())
                    == Some(op.old_digest.as_str())
                    || project.server_conflict
                    || op.old_digest.is_empty());
            if !valid {
                Self::rollback_rebind(project);
                return Ok(false);
            }
            let old: Vec<String> = project.entries.keys().cloned().collect();
            project.tombstones.extend(old);
            project.entries.clear();
            for item in &current.items {
                let mut entry = Entry::new(EntryState::Committed, item.rev, &item.path);
                entry.wid = Some(item.wid.clone());
                project.entries.insert(item.staged_name.clone(), entry);
            }
            project.generation = current.staged_generation.clone();
            project.server = Some(Binding {
                extra: Default::default(),
                digest: current.new_digest.clone(),
                display: current.new_display.clone(),
            });
            project.server_conflict = false;
            project.rebind = None;
            Ok(true)
        })?;
        self.maintenance_now(std::time::Duration::from_secs(2));
        if committed {
            let staged: BTreeSet<String> = op.items.iter().map(|i| i.staged_name.clone()).collect();
            self.session()
                .retain(|name, value| value.project != ident.project || staged.contains(name));
            Ok(())
        } else {
            Err(failed.unwrap_or(Block::new("stale-state")))
        }
    }
}
