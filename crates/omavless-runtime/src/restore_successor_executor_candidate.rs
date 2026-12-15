// SPDX-License-Identifier: MIT

//! Inactive successor execution. Immutable handoff evidence is distinct from
//! mutable live-pair classification. No retirement or normal-owner authority.

use super::*;
use crate::restore_cleanup_candidate::read_optional;
use crate::restore_records::closure::{
    CLOSURE_MEMBER, ClosureRecord, RECORD_BYTES as CLOSURE_BYTES,
};
use crate::restore_records::handoff::{
    RECORD_BYTES as HANDOFF_BYTES, SUCCESSOR_MEMBER, SuccessorHandoff,
};
use crate::restore_retirement_candidate::RECEIPT_MEMBER;
use crate::restore_staging_candidate::{MEMBERS, PENDING_DIRECTORY, READY_BYTES, READY_MEMBER};
use crate::restore_successor_coexistence_candidate::{
    PreparationPhase, preparation::recover_successor_preparation,
};
use omavless_domain::private_backup::OpenedBackup;

const REFUSE: ExecutionError = ExecutionError::ManualRecovery;
#[path = "restore_successor_receipt_candidate.rs"]
pub(crate) mod receipt;
#[path = "restore_successor_rotation_candidate.rs"]
pub(crate) mod rotation;
struct Evidence {
    directories: [Metadata; 3],
    members: Vec<(Zeroizing<Vec<u8>>, Metadata)>,
    terminal: Option<(Zeroizing<Vec<u8>>, Metadata)>,
    intent: DecisionRecord,
}

fn absent(directory: &File, name: &str) -> Result<(), ExecutionError> {
    match openat(
        directory,
        Path::new(name),
        OFlag::O_PATH | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    ) {
        Err(Errno::ENOENT) => Ok(()),
        _ => Err(REFUSE),
    }
}

#[allow(clippy::too_many_arguments)]
fn observe(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    new_store: &[u8],
    new_template: &[u8],
) -> Result<Evidence, ExecutionError> {
    let state = open_private_directory(&paths.state_directory, uid).map_err(|_| REFUSE)?;
    absent(&state, RECEIPT_MEMBER)?;
    absent(&state, crate::restore_records::closure::NEXT_CLOSURE_MEMBER)?;
    let evidence = observe_evidence(
        config,
        paths,
        uid,
        generation,
        lock,
        new_store,
        new_template,
    )?;
    let state = open_private_directory(&paths.state_directory, uid).map_err(|_| REFUSE)?;
    absent(&state, RECEIPT_MEMBER)?;
    Ok(evidence)
}

/// Immutable evidence only, not execution or receipt admission. The receipt
/// publisher separately owns and checks its exclusive publication inode.
#[allow(clippy::too_many_arguments)]
fn observe_evidence(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    new_store: &[u8],
    new_template: &[u8],
) -> Result<Evidence, ExecutionError> {
    if !lock.authorizes(paths, uid) {
        return Err(REFUSE);
    }
    let marker = read_marker_existing(paths, uid).map_err(|_| REFUSE)?;
    if marker.phase() != OwnershipPhase::Rust || marker.generation() != generation {
        return Err(REFUSE);
    }
    let state = open_private_directory(&paths.state_directory, uid).map_err(|_| REFUSE)?;
    let config_dir = open_private_directory(config, uid).map_err(|_| REFUSE)?;
    let stage_dir = open_private_directory(&paths.state_directory.join(PENDING_DIRECTORY), uid)
        .map_err(|_| REFUSE)?;
    absent(&state, "routing-preset.pending.json")?;
    absent(&state, crate::restore_records::ticket::TICKET_MEMBER)?;
    absent(&state, crate::restore_records::complete::COMPLETE_MEMBER)?;
    absent(&state, crate::restore_records::closure::NEXT_CLOSURE_MEMBER)?;
    let desired = read_desired_for_decision(paths, uid, lock).map_err(|_| REFUSE)?;
    let stage = read_staged_pair(&paths.state_directory, uid).map_err(|_| REFUSE)?;
    if stage.new_store() != new_store || stage.new_template() != new_template {
        return Err(REFUSE);
    }
    for (old, slots) in [(false, NEW_SLOT), (true, OLD_SLOT)] {
        for (index, name) in slots.into_iter().enumerate() {
            if let Some((raw, _)) = read_optional(
                &config_dir,
                name,
                uid,
                if index == 0 {
                    MAX_PRIVATE_STORE_BYTES
                } else {
                    MAX_TEMPLATE_BYTES
                },
            )
            .map_err(|_| REFUSE)?
                && raw.as_slice() != stage_bytes(&stage, old, index)
            {
                return Err(REFUSE);
            }
        }
    }
    let mut members = Vec::new();
    for (name, limit) in [
        (CLOSURE_MEMBER, CLOSURE_BYTES),
        (SUCCESSOR_MEMBER, HANDOFF_BYTES),
        (INTENT, RECORD_BYTES),
    ] {
        members.push(
            read_optional(&state, name, uid, limit)
                .map_err(|_| REFUSE)?
                .ok_or(REFUSE)?,
        );
    }
    let prior = ClosureRecord::decode(&members[0].0).map_err(|_| REFUSE)?;
    let handoff = SuccessorHandoff::decode(&members[1].0).map_err(|_| REFUSE)?;
    let intent = DecisionRecord::decode(&members[2].0).map_err(|_| REFUSE)?;
    if !handoff.matches_verified_plan(
        &prior,
        &intent,
        generation,
        desired.as_ref().map(|v| v.as_slice()),
        [
            stage.old_store(),
            stage.old_template(),
            new_store,
            new_template,
        ],
    ) {
        return Err(REFUSE);
    }
    for (index, name) in MEMBERS.into_iter().enumerate() {
        let expected = stage_bytes(&stage, index < 2, index % 2);
        let member = read_optional(
            &stage_dir,
            name,
            uid,
            if index % 2 == 0 {
                MAX_PRIVATE_STORE_BYTES
            } else {
                MAX_TEMPLATE_BYTES
            },
        )
        .map_err(|_| REFUSE)?
        .ok_or(REFUSE)?;
        if member.0.as_slice() != expected {
            return Err(REFUSE);
        }
        members.push(member);
    }
    let ready = read_optional(&stage_dir, READY_MEMBER, uid, READY_BYTES)
        .map_err(|_| REFUSE)?
        .ok_or(REFUSE)?;
    if !intent.matches_stage_ready(&ready.0) {
        return Err(REFUSE);
    }
    members.push(ready);
    let terminal = read_optional(&state, TERMINAL, uid, RECORD_BYTES).map_err(|_| REFUSE)?;
    let journal = inspect_decision_journal(paths, uid, lock).map_err(|_| REFUSE)?;
    if journal.intent().encode() != intent.encode()
        || journal.active().encode().as_slice()
            != terminal
                .as_ref()
                .map_or(members[2].0.as_slice(), |v| v.0.as_slice())
    {
        return Err(REFUSE);
    }
    if read_marker_existing(paths, uid).ok() != Some(marker)
        || read_desired_for_decision(paths, uid, lock).map_err(|_| REFUSE)? != desired
    {
        return Err(REFUSE);
    }
    Ok(Evidence {
        directories: [
            state.metadata().map_err(|_| REFUSE)?,
            config_dir.metadata().map_err(|_| REFUSE)?,
            stage_dir.metadata().map_err(|_| REFUSE)?,
        ],
        members,
        terminal,
        intent,
    })
}

impl Evidence {
    fn accept(&mut self, other: Self) -> bool {
        if self.members.len() != other.members.len()
            || !self
                .directories
                .iter()
                .zip(&other.directories)
                .all(|(a, b)| same_directory(a, b))
            || !self
                .members
                .iter()
                .zip(&other.members)
                .all(|(a, b)| a.0 == b.0 && same_member(&a.1, &b.1))
        {
            return false;
        }
        match (&self.terminal, &other.terminal) {
            (Some(a), Some(b)) if a.0 == b.0 && same_member(&a.1, &b.1) => (),
            (None, _) => (),
            _ => return false,
        }
        // A newly published terminal is valid only as the exact journal's
        // transaction; Bound additionally requires the expected execution phase.
        self.terminal = other.terminal;
        true
    }
}

/// This is not a product entry point. Fresh authenticated input remains
/// required even for rollback of an interrupted successor.
#[allow(dead_code, clippy::too_many_arguments)]
pub(crate) fn execute_successor(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    backup: &OpenedBackup,
    gate: impl FnMut() -> bool,
) -> Result<PendingOutcome, ExecutionError> {
    run(
        config,
        paths,
        uid,
        generation,
        lock,
        backup,
        false,
        gate,
        |_| true,
        |_| true,
    )
}

#[allow(dead_code, clippy::too_many_arguments)]
pub(crate) fn recover_successor(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    backup: &OpenedBackup,
    gate: impl FnMut() -> bool,
) -> Result<PendingOutcome, ExecutionError> {
    run(
        config,
        paths,
        uid,
        generation,
        lock,
        backup,
        true,
        gate,
        |_| true,
        |_| true,
    )
}

#[allow(clippy::too_many_arguments)]
fn run(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    backup: &OpenedBackup,
    recovery: bool,
    mut gate: impl FnMut() -> bool,
    hook: impl FnMut(EffectStep) -> bool,
    mut sync_hook: impl FnMut(usize) -> bool,
) -> Result<PendingOutcome, ExecutionError> {
    if !gate() {
        return Err(ExecutionError::Admission);
    }
    if !recovery {
        recover_successor_preparation(
            config,
            paths,
            uid,
            generation,
            lock,
            backup,
            PreparationPhase::StageWithIntent,
            &mut gate,
        )
        .map_err(|_| REFUSE)?;
    }
    let off = backup.restore_store_off().map_err(|_| REFUSE)?;
    let mut evidence = observe(
        config,
        paths,
        uid,
        generation,
        lock,
        &off,
        backup.template(),
    )?;
    let intent = DecisionRecord::decode(&evidence.intent.encode()).map_err(|_| REFUSE)?;
    if !gate()
        || !evidence.accept(observe(
            config,
            paths,
            uid,
            generation,
            lock,
            &off,
            backup.template(),
        )?)
    {
        return Err(REFUSE);
    }
    // Re-establish durability of all immutable evidence before any live effect.
    // Recovery deliberately permits old/mixed/new live bytes and matching slots;
    // they are classified independently by the existing transaction engine.
    // A live rename may not have been directory-synced before the crash. No
    // pre-rollback durability claim is needed: durable staged OLD is the source,
    // and both restored live inodes + config directory are synced before Abort.
    // A second rollback crash therefore still has Intent and remains fenced.
    let state = open_private_directory(&paths.state_directory, uid).map_err(|_| REFUSE)?;
    let stage_dir = open_private_directory(&paths.state_directory.join(PENDING_DIRECTORY), uid)
        .map_err(|_| REFUSE)?;
    let entries: Vec<(&File, &str)> = [CLOSURE_MEMBER, SUCCESSOR_MEMBER, INTENT]
        .into_iter()
        .map(|n| (&state, n))
        .chain(
            MEMBERS
                .into_iter()
                .chain([READY_MEMBER])
                .map(|n| (&stage_dir, n)),
        )
        .collect();
    if entries.len() != evidence.members.len() {
        return Err(REFUSE);
    }
    for (index, (directory, name)) in entries.iter().enumerate() {
        if !gate()
            || !evidence.accept(observe(
                config,
                paths,
                uid,
                generation,
                lock,
                &off,
                backup.template(),
            )?)
        {
            return Err(REFUSE);
        }
        let file = File::from(
            openat(
                *directory,
                Path::new(name),
                OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| REFUSE)?,
        );
        if !same_member(
            &file.metadata().map_err(|_| REFUSE)?,
            &evidence.members[index].1,
        ) {
            return Err(REFUSE);
        }
        if !sync_hook(index) {
            return Err(ExecutionError::Ambiguous);
        }
        file.sync_all().map_err(|_| ExecutionError::Ambiguous)?;
    }
    stage_dir
        .sync_all()
        .and_then(|_| state.sync_all())
        .map_err(|_| ExecutionError::Ambiguous)?;
    if !sync_hook(entries.len()) {
        return Err(ExecutionError::Ambiguous);
    }
    let mut guarded = || {
        gate()
            && observe(
                config,
                paths,
                uid,
                generation,
                lock,
                &off,
                backup.template(),
            )
            .is_ok_and(|next| evidence.accept(next))
    };
    if !guarded() {
        return Err(REFUSE);
    }
    if recovery {
        return recover_with_hook(
            config,
            paths,
            uid,
            generation,
            lock,
            (guarded, RecoveryMode::RollBackUndecided),
            hook,
        );
    }
    let stage = read_staged_pair(&paths.state_directory, uid).map_err(|_| REFUSE)?;
    let desired = read_desired_for_decision(paths, uid, lock).map_err(|_| REFUSE)?;
    let mut bound = Bound {
        config,
        paths,
        uid,
        generation,
        lock,
        desired,
        stage: *stage.identity(),
        intent: &intent,
        config_before: open_private_directory(config, uid)
            .map_err(|_| REFUSE)?
            .metadata()
            .map_err(|_| REFUSE)?,
        gate: guarded,
    };
    bound.check(DecisionPhase::Intent)?;
    if !matches!(
        bound.classify()?,
        LivePairClass::Old | LivePairClass::Identical
    ) {
        return Err(ExecutionError::Admission);
    }
    // The pinned eight-member durability pass above already synced intent;
    // terminal-oriented journal resync is only applicable after a decision.
    finish_execution(&mut bound, &stage, TerminalChoice::Commit, &mut { hook })
}

#[cfg(test)]
#[path = "restore_tests/successor_executor.rs"]
pub(crate) mod tests;
