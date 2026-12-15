// SPDX-License-Identifier: MIT

//! Restore a store and template under one migration lease. An intent without
//! a terminal permits only rollback on recovery. A terminal permits verification
//! only. The caller supplies the disconnected/idle gate throughout execution.

use crate::backup_source_candidate::open_private_directory;
use crate::cutover::{CutoverPaths, MigrationLock, OwnershipPhase, read_marker_existing};
use crate::restore_decision_candidate::{
    DecisionPhase, DecisionRecord, RECORD_BYTES, RecoveryReview, TerminalChoice,
};
use crate::restore_journal_candidate::{inspect_decision_journal, read_desired_for_decision};
use crate::restore_staging_candidate::{
    LivePairClass, StageIdentity, VerifiedStage, classify_live_pair_bound, inspect_stage_identity,
    read_member, read_staged_pair, same_directory, same_member,
};
use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag, openat, renameat};
use nix::sys::stat::Mode;
use nix::unistd::linkat;
use omavless_domain::{config::MAX_TEMPLATE_BYTES, private_store::MAX_PRIVATE_STORE_BYTES};
use std::cell::RefCell;
use std::fs::{File, Metadata};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use zeroize::Zeroizing;

#[path = "restore_successor_executor_candidate.rs"]
pub(crate) mod successor;

const INTENT: &str = "restore-decision.intent";
const TERMINAL: &str = "restore-decision.terminal";
const LIVE: [&str; 2] = ["profiles.json", "route-template.yaml"];
pub(crate) const NEW_SLOT: [&str; 2] = [".restore-profiles.new", ".restore-template.new"];
pub(crate) const OLD_SLOT: [&str; 2] = [".restore-profiles.old", ".restore-template.old"];

struct RetainedMember {
    file: File,
    metadata: Metadata,
    bytes: Zeroizing<Vec<u8>>,
}

/// Original-to-recovery live/slot descriptors; only owned link/rename may
/// advance this proof. Never cloneable or reconstructed after a callback.
pub(crate) struct RetainedPair {
    directory: File,
    parent: Metadata,
    members: Vec<Option<RetainedMember>>,
}

impl RetainedPair {
    const NAMES: [&'static str; 6] = [
        LIVE[0],
        LIVE[1],
        OLD_SLOT[0],
        OLD_SLOT[1],
        NEW_SLOT[0],
        NEW_SLOT[1],
    ];

    pub(crate) fn capture(config: &Path, uid: u32) -> Result<Self, ExecutionError> {
        let directory =
            open_private_directory(config, uid).map_err(|_| ExecutionError::Admission)?;
        let parent = directory
            .metadata()
            .map_err(|_| ExecutionError::Admission)?;
        let mut members = Vec::new();
        for (index, name) in Self::NAMES.into_iter().enumerate() {
            let file = match openat(
                &directory,
                name,
                OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
                Mode::empty(),
            ) {
                Ok(fd) => File::from(fd),
                Err(Errno::ENOENT) if index >= 2 => {
                    members.push(None);
                    continue;
                }
                Err(_) => return Err(ExecutionError::Admission),
            };
            let metadata = file.metadata().map_err(|_| ExecutionError::Admission)?;
            let bytes = read_member(
                &directory,
                name,
                uid,
                if index % 2 == 0 {
                    MAX_PRIVATE_STORE_BYTES
                } else {
                    MAX_TEMPLATE_BYTES
                },
            )
            .map_err(|_| ExecutionError::Admission)?;
            members.push(Some(RetainedMember {
                file,
                metadata,
                bytes,
            }));
        }
        let this = Self {
            directory,
            parent,
            members,
        };
        this.recheck(config, uid)?;
        Ok(this)
    }

    pub(crate) fn recheck(&self, config: &Path, uid: u32) -> Result<(), ExecutionError> {
        let error = ExecutionError::Ambiguous;
        let current = open_private_directory(config, uid).map_err(|_| error)?;
        if !same_parent(&self.parent, &current.metadata().map_err(|_| error)?)
            || !same_parent(&self.parent, &self.directory.metadata().map_err(|_| error)?)
        {
            return Err(error);
        }
        for (name, held) in Self::NAMES.into_iter().zip(&self.members) {
            let opened = openat(
                &self.directory,
                name,
                OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
                Mode::empty(),
            );
            match (held, opened) {
                (None, Err(Errno::ENOENT)) => {}
                (Some(held), Ok(fd)) => {
                    if !same_member(&held.metadata, &held.file.metadata().map_err(|_| error)?)
                        || !same_member(
                            &held.metadata,
                            &File::from(fd).metadata().map_err(|_| error)?,
                        )
                        || read_member(&self.directory, name, uid, held.bytes.len())
                            .map_err(|_| error)?
                            != held.bytes
                    {
                        return Err(error);
                    }
                }
                _ => return Err(error),
            }
        }
        Ok(())
    }

    fn linked(
        &mut self,
        index: usize,
        original: &File,
        target: &[u8],
    ) -> Result<(), ExecutionError> {
        if self.members[index + 2].is_some() {
            return Err(ExecutionError::Ambiguous);
        }
        let file = original
            .try_clone()
            .map_err(|_| ExecutionError::Ambiguous)?;
        let metadata = file.metadata().map_err(|_| ExecutionError::Ambiguous)?;
        self.members[index + 2] = Some(RetainedMember {
            file,
            metadata,
            bytes: Zeroizing::new(target.to_vec()),
        });
        Ok(())
    }

    fn renamed(&mut self, index: usize) -> Result<(), ExecutionError> {
        let mut member = self.members[index + 2]
            .take()
            .ok_or(ExecutionError::Ambiguous)?;
        let after = member
            .file
            .metadata()
            .map_err(|_| ExecutionError::Ambiguous)?;
        // Rename may update ctime, never the descriptor, content or other identity.
        if member.metadata.dev() != after.dev()
            || member.metadata.ino() != after.ino()
            || member.metadata.uid() != after.uid()
            || member.metadata.mode() != after.mode()
            || member.metadata.nlink() != after.nlink()
            || member.metadata.len() != after.len()
            || member.metadata.mtime() != after.mtime()
            || member.metadata.mtime_nsec() != after.mtime_nsec()
        {
            return Err(ExecutionError::Ambiguous);
        }
        member.metadata = after;
        self.members[index] = Some(member);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExecutionError {
    Admission,
    ManualRecovery,
    /// An effect or its synchronization may have happened. Preserve all
    /// staged and journal bytes; never blindly repeat this call.
    Ambiguous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingOutcome {
    Committed,
    Aborted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EffectStep {
    Intent,
    Linked(usize),
    RenameApplied(usize),
    Renamed(usize),
    Terminal,
}

fn same_parent(left: &Metadata, right: &Metadata) -> bool {
    same_directory(left, right)
}

fn live_bytes(
    directory: &File,
    index: usize,
    uid: u32,
) -> Result<Zeroizing<Vec<u8>>, ExecutionError> {
    let limit = if index == 0 {
        MAX_PRIVATE_STORE_BYTES
    } else {
        MAX_TEMPLATE_BYTES
    };
    read_member(directory, LIVE[index], uid, limit).map_err(|_| ExecutionError::ManualRecovery)
}

fn stage_bytes(stage: &VerifiedStage, old: bool, index: usize) -> &[u8] {
    match (old, index) {
        (true, 0) => stage.old_store(),
        (true, _) => stage.old_template(),
        (false, 0) => stage.new_store(),
        (false, _) => stage.new_template(),
    }
}

fn write_record(
    paths: &CutoverPaths,
    uid: u32,
    name: &str,
    bytes: &[u8],
) -> Result<(), ExecutionError> {
    write_record_owned(paths, uid, name, bytes).map(drop)
}

// Only the exclusive writer constructs this. A reopened pathname is never
// promoted to proof that this invocation created the journal member.
struct CreatedRecord {
    directory: File,
    directory_before: Metadata,
    file: File,
    member: Metadata,
    name: String,
    bytes: [u8; RECORD_BYTES],
    complete: bool,
}

/// Original exclusive-created Abort identity, never a recaptured terminal.
/// Private prerequisite only: no normal owner or recovery caller is connected.
#[allow(dead_code)]
pub(crate) struct CreatedAbort(CreatedRecord);

#[allow(dead_code)]
impl CreatedAbort {
    pub(crate) fn recheck(&self, paths: &CutoverPaths, uid: u32) -> Result<(), ExecutionError> {
        self.0.recheck(paths, uid)
    }
}

#[allow(dead_code)]
fn write_abort_owned(
    paths: &CutoverPaths,
    uid: u32,
    terminal: &DecisionRecord,
) -> Result<CreatedAbort, ExecutionError> {
    if terminal.phase() != DecisionPhase::Aborted {
        return Err(ExecutionError::Admission);
    }
    write_record_owned(paths, uid, TERMINAL, &terminal.encode()).map(CreatedAbort)
}

/// Intent-only lower primitive. The eventual private recovery boundary must
/// authenticate NEW, retain and resync original stage/intent/boundary members,
/// and supply fresh host admission. No normal caller is connected here.
#[allow(dead_code)]
pub(crate) fn abort_staged_pair_owned(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    gate: impl FnMut() -> bool,
) -> Result<CreatedAbort, ExecutionError> {
    abort_owned_with_hook(config, paths, uid, generation, lock, gate, |_| true)
}

pub(crate) fn abort_staged_pair_retained(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    gate: impl FnMut() -> bool,
    retained: &RefCell<RetainedPair>,
) -> Result<CreatedAbort, ExecutionError> {
    abort_retained_with_hook(
        config,
        paths,
        uid,
        generation,
        lock,
        gate,
        |_| true,
        retained,
    )
}

/// Existing Abort stays a read-only observation, never a CreatedAbort value.
pub(crate) fn verify_aborted_staged_pair_checked(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    gate: impl FnMut() -> bool,
) -> Result<(), ExecutionError> {
    let stage = read_staged_pair(&paths.state_directory, uid)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let chain =
        inspect_decision_journal(paths, uid, lock).map_err(|_| ExecutionError::ManualRecovery)?;
    if chain.active().phase() != DecisionPhase::Aborted {
        return Err(ExecutionError::Admission);
    }
    let desired =
        read_desired_for_decision(paths, uid, lock).map_err(|_| ExecutionError::ManualRecovery)?;
    let mut bound = Bound {
        config,
        paths,
        uid,
        generation,
        lock,
        desired,
        stage: *stage.identity(),
        intent: chain.intent(),
        gate,
        config_before: open_private_directory(config, uid)
            .map_err(|_| ExecutionError::ManualRecovery)?
            .metadata()
            .map_err(|_| ExecutionError::ManualRecovery)?,
    };
    bound.check(DecisionPhase::Aborted)?;
    sync_and_verify_pair_checked(&mut bound, &stage, true, DecisionPhase::Aborted, true)?;
    sync_decision_journal_checked(&mut bound, DecisionPhase::Aborted, |_| {}, true)
}

fn abort_owned_with_hook<G: FnMut() -> bool, H: FnMut(EffectStep) -> bool>(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    gate: G,
    hook: H,
) -> Result<CreatedAbort, ExecutionError> {
    let retained = RefCell::new(RetainedPair::capture(config, uid)?);
    abort_retained_with_hook(config, paths, uid, generation, lock, gate, hook, &retained)
}

#[allow(clippy::too_many_arguments)]
fn abort_retained_with_hook<G: FnMut() -> bool, H: FnMut(EffectStep) -> bool>(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    mut gate: G,
    mut hook: H,
    retained: &RefCell<RetainedPair>,
) -> Result<CreatedAbort, ExecutionError> {
    let check = || {
        retained
            .try_borrow()
            .is_ok_and(|p| p.recheck(config, uid).is_ok())
    };
    let mut gate = || check() && gate() && check();
    let stage = read_staged_pair(&paths.state_directory, uid)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let chain =
        inspect_decision_journal(paths, uid, lock).map_err(|_| ExecutionError::ManualRecovery)?;
    if chain.active().phase() != DecisionPhase::Intent {
        return Err(ExecutionError::Admission);
    }
    let desired =
        read_desired_for_decision(paths, uid, lock).map_err(|_| ExecutionError::ManualRecovery)?;
    let config_before = open_private_directory(config, uid)
        .map_err(|_| ExecutionError::ManualRecovery)?
        .metadata()
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let mut bound = Bound {
        config,
        paths,
        uid,
        generation,
        lock,
        desired,
        stage: *stage.identity(),
        intent: chain.intent(),
        config_before,
        gate: &mut gate,
    };
    bound.check(DecisionPhase::Intent)?;
    let live = classify_live_pair_bound(config, paths, uid, generation, lock)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    if chain.review(
        generation,
        bound.desired.as_ref().map(|v| v.as_slice()),
        &live,
    ) != RecoveryReview::OldRollbackCandidate
    {
        return Err(ExecutionError::ManualRecovery);
    }
    for (index, slot) in OLD_SLOT.iter().enumerate() {
        replace_member_checked(
            &mut bound,
            index,
            stage_bytes(&stage, true, index),
            stage_bytes(&stage, false, index),
            slot,
            &mut hook,
            true,
            Some(retained),
        )?;
    }
    sync_and_verify_pair_checked(&mut bound, &stage, true, DecisionPhase::Intent, true)?;
    bound.check(DecisionPhase::Intent)?;
    let terminal = chain
        .intent()
        .terminal(TerminalChoice::Abort)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    // Keep the original stage, desired bytes and directory identity through publication.
    let mut publication = bound;
    // A newly exclusive-created empty terminal is an expected prefix, not a
    // parseable journal. Keep common owner/stage gates and exact Intent bytes;
    // the writer itself pins empty/full terminal identity around every gate.
    let created = CreatedAbort(write_record_owned_checked(
        paths,
        uid,
        TERMINAL,
        &terminal.encode(),
        || {
            publication.check_common().is_ok()
                && open_private_directory(&paths.state_directory, uid)
                    .ok()
                    .is_some_and(|state| {
                        read_member(&state, INTENT, uid, RECORD_BYTES)
                            .ok()
                            .is_some_and(|bytes| bytes.as_slice() == chain.intent().encode())
                    })
        },
    )?);
    let Bound {
        desired,
        config_before,
        ..
    } = publication;
    if !hook(EffectStep::Terminal) {
        return Err(ExecutionError::Ambiguous);
    }
    created.recheck(paths, uid)?;
    // The original created descriptor remains alive through every external
    // callback, journal/live synchronization and the final read, then moves to
    // the caller. Never adopt a terminal discovered after a callback.
    let guarded =
        || created.recheck(paths, uid).is_ok() && gate() && created.recheck(paths, uid).is_ok();
    let mut bound = Bound {
        config,
        paths,
        uid,
        generation,
        lock,
        desired,
        stage: *stage.identity(),
        intent: chain.intent(),
        config_before,
        gate: guarded,
    };
    bound.check(DecisionPhase::Aborted)?;
    sync_and_verify_pair_checked(&mut bound, &stage, true, DecisionPhase::Aborted, true)?;
    sync_decision_journal_checked(&mut bound, DecisionPhase::Aborted, |_| {}, true)?;
    bound.check(DecisionPhase::Aborted)?;
    created.recheck(paths, uid)?;
    Ok(created)
}

impl CreatedRecord {
    fn recheck(&self, paths: &CutoverPaths, uid: u32) -> Result<(), ExecutionError> {
        let refuse = ExecutionError::Ambiguous;
        let directory = open_private_directory(&paths.state_directory, uid).map_err(|_| refuse)?;
        let current = File::from(
            openat(
                &self.directory,
                Path::new(&self.name),
                OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| refuse)?,
        );
        if !same_directory(
            &self.directory_before,
            &directory.metadata().map_err(|_| refuse)?,
        ) || !same_directory(
            &self.directory_before,
            &self.directory.metadata().map_err(|_| refuse)?,
        ) || !same_member(&self.member, &self.file.metadata().map_err(|_| refuse)?)
            || !same_member(&self.member, &current.metadata().map_err(|_| refuse)?)
            || (self.complete
                && read_member(&self.directory, &self.name, uid, RECORD_BYTES)
                    .map_err(|_| refuse)?
                    .as_slice()
                    != self.bytes)
        {
            return Err(refuse);
        }
        Ok(())
    }
}

fn write_record_owned(
    paths: &CutoverPaths,
    uid: u32,
    name: &str,
    bytes: &[u8],
) -> Result<CreatedRecord, ExecutionError> {
    write_record_owned_checked(paths, uid, name, bytes, || true)
}

fn write_record_owned_checked(
    paths: &CutoverPaths,
    uid: u32,
    name: &str,
    bytes: &[u8],
    mut gate: impl FnMut() -> bool,
) -> Result<CreatedRecord, ExecutionError> {
    let bytes: [u8; RECORD_BYTES] = bytes.try_into().map_err(|_| ExecutionError::Admission)?;
    if !matches!(name, INTENT | TERMINAL) {
        return Err(ExecutionError::Admission);
    }
    let directory = open_private_directory(&paths.state_directory, uid)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let before = directory
        .metadata()
        .map_err(|_| ExecutionError::ManualRecovery)?;
    if !gate() {
        return Err(ExecutionError::Admission);
    }
    if !same_directory(
        &before,
        &open_private_directory(&paths.state_directory, uid)
            .map_err(|_| ExecutionError::Admission)?
            .metadata()
            .map_err(|_| ExecutionError::Admission)?,
    ) {
        return Err(ExecutionError::Admission);
    }
    let file = File::from(
        openat(
            &directory,
            Path::new(name),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::S_IRUSR | Mode::S_IWUSR,
        )
        .map_err(|_| ExecutionError::Ambiguous)?,
    );
    let metadata = file.metadata().map_err(|_| ExecutionError::Ambiguous)?;
    if !metadata.is_file()
        || metadata.uid() != uid
        || metadata.mode() & 0o7777 != 0o600
        || metadata.nlink() != 1
        || metadata.len() != 0
    {
        return Err(ExecutionError::Ambiguous);
    }
    let mut created = CreatedRecord {
        directory,
        directory_before: before,
        file,
        member: metadata.clone(),
        name: name.to_owned(),
        bytes,
        complete: false,
    };
    let mut guarded = |created: &CreatedRecord| -> Result<(), ExecutionError> {
        created.recheck(paths, uid)?;
        if !gate() {
            return Err(ExecutionError::Ambiguous);
        }
        created.recheck(paths, uid)
    };
    guarded(&created)?;
    created
        .file
        .write_all(&bytes)
        .map_err(|_| ExecutionError::Ambiguous)?;
    // Only this owned write may advance the expected metadata, immediately
    // from the original descriptor and before any external callback.
    let member = created
        .file
        .metadata()
        .map_err(|_| ExecutionError::Ambiguous)?;
    if metadata.dev() != member.dev()
        || metadata.ino() != member.ino()
        || metadata.uid() != member.uid()
        || metadata.mode() != member.mode()
        || metadata.nlink() != member.nlink()
        || member.len() != RECORD_BYTES as u64
    {
        return Err(ExecutionError::Ambiguous);
    }
    created.member = member;
    created.complete = true;
    guarded(&created)?;
    created
        .file
        .sync_all()
        .map_err(|_| ExecutionError::Ambiguous)?;
    guarded(&created)?;
    created
        .directory
        .sync_all()
        .map_err(|_| ExecutionError::Ambiguous)?;
    guarded(&created)?;
    Ok(created)
}

struct Bound<'a, G: FnMut() -> bool> {
    config: &'a Path,
    paths: &'a CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &'a MigrationLock,
    desired: Option<Zeroizing<Vec<u8>>>,
    stage: StageIdentity,
    intent: &'a DecisionRecord,
    config_before: Metadata,
    gate: G,
}

impl<G: FnMut() -> bool> Bound<'_, G> {
    fn check_common(&mut self) -> Result<(), ExecutionError> {
        if !(self.gate)()
            || !self.lock.authorizes(self.paths, self.uid)
            || crate::pending_private_transaction::disposition_pending(&self.paths.state_directory)
        {
            return Err(ExecutionError::Admission);
        }
        let marker =
            read_marker_existing(self.paths, self.uid).map_err(|_| ExecutionError::Admission)?;
        if marker.phase() != OwnershipPhase::Rust || marker.generation() != self.generation {
            return Err(ExecutionError::Admission);
        }
        let desired = read_desired_for_decision(self.paths, self.uid, self.lock)
            .map_err(|_| ExecutionError::ManualRecovery)?;
        if desired.as_ref().map(|value| value.as_slice())
            != self.desired.as_ref().map(|value| value.as_slice())
            || inspect_stage_identity(&self.paths.state_directory, self.uid)
                .map_err(|_| ExecutionError::ManualRecovery)?
                .digest()
                != self.stage.digest()
        {
            return Err(ExecutionError::ManualRecovery);
        }
        if !same_parent(
            &self.config_before,
            &open_private_directory(self.config, self.uid)
                .map_err(|_| ExecutionError::ManualRecovery)?
                .metadata()
                .map_err(|_| ExecutionError::ManualRecovery)?,
        ) {
            return Err(ExecutionError::ManualRecovery);
        }
        Ok(())
    }

    fn check(&mut self, phase: DecisionPhase) -> Result<(), ExecutionError> {
        self.check_common()?;
        let chain = inspect_decision_journal(self.paths, self.uid, self.lock)
            .map_err(|_| ExecutionError::ManualRecovery)?;
        if chain.active().phase() != phase || !chain.intent().same_transaction(self.intent) {
            return Err(ExecutionError::ManualRecovery);
        }
        Ok(())
    }

    fn classify(&self) -> Result<LivePairClass, ExecutionError> {
        let pair = classify_live_pair_bound(
            self.config,
            self.paths,
            self.uid,
            self.generation,
            self.lock,
        )
        .map_err(|_| ExecutionError::ManualRecovery)?;
        if pair.stage().digest() != self.stage.digest() {
            return Err(ExecutionError::ManualRecovery);
        }
        Ok(pair.class())
    }
}

fn replace_member<G: FnMut() -> bool, H: FnMut(EffectStep) -> bool>(
    bound: &mut Bound<'_, G>,
    index: usize,
    target: &[u8],
    other: &[u8],
    slot: &str,
    hook: &mut H,
) -> Result<(), ExecutionError> {
    replace_member_checked(bound, index, target, other, slot, hook, false, None)
}

#[allow(clippy::too_many_arguments)]
fn replace_member_checked<G: FnMut() -> bool, H: FnMut(EffectStep) -> bool>(
    bound: &mut Bound<'_, G>,
    index: usize,
    target: &[u8],
    other: &[u8],
    slot: &str,
    hook: &mut H,
    strict: bool,
    retained: Option<&RefCell<RetainedPair>>,
) -> Result<(), ExecutionError> {
    bound.check(DecisionPhase::Intent)?;
    let directory = open_private_directory(bound.config, bound.uid)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let before = directory
        .metadata()
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let current = live_bytes(&directory, index, bound.uid)?;
    if current.as_slice() == target {
        return Ok(());
    }
    if current.as_slice() != other {
        return Err(ExecutionError::ManualRecovery);
    }
    if strict {
        bound.check(DecisionPhase::Intent)?;
    }
    let mut temporary = File::from(
        openat(
            &directory,
            Path::new("."),
            OFlag::O_TMPFILE | OFlag::O_RDWR | OFlag::O_CLOEXEC,
            Mode::S_IRUSR | Mode::S_IWUSR,
        )
        .map_err(|_| ExecutionError::ManualRecovery)?,
    );
    let tmp_before = temporary
        .metadata()
        .map_err(|_| ExecutionError::ManualRecovery)?;
    if !tmp_before.is_file()
        || tmp_before.uid() != bound.uid
        || tmp_before.mode() & 0o7777 != 0o600
        || tmp_before.nlink() != 0
    {
        return Err(ExecutionError::ManualRecovery);
    }
    if strict {
        bound.check(DecisionPhase::Intent)?;
    }
    temporary
        .write_all(target)
        .map_err(|_| ExecutionError::Ambiguous)?;
    if strict {
        bound.check(DecisionPhase::Intent)?;
    }
    temporary
        .sync_all()
        .map_err(|_| ExecutionError::Ambiguous)?;
    if strict {
        bound.check(DecisionPhase::Intent)?;
    }
    if temporary
        .metadata()
        .map_err(|_| ExecutionError::Ambiguous)?
        .len()
        != target.len() as u64
    {
        return Err(ExecutionError::Ambiguous);
    }
    bound.check(DecisionPhase::Intent)?;
    match linkat(
        &temporary,
        Path::new(""),
        &directory,
        Path::new(slot),
        AtFlags::AT_EMPTY_PATH,
    ) {
        Ok(()) => {
            if let Some(retained) = retained {
                retained
                    .try_borrow_mut()
                    .map_err(|_| ExecutionError::Ambiguous)?
                    .linked(index, &temporary, target)?;
                retained
                    .try_borrow()
                    .map_err(|_| ExecutionError::Ambiguous)?
                    .recheck(bound.config, bound.uid)?;
            }
        }
        Err(Errno::EEXIST) => {
            if let Some(retained) = retained {
                retained
                    .try_borrow()
                    .map_err(|_| ExecutionError::Ambiguous)?
                    .recheck(bound.config, bound.uid)?;
            }
            if read_member(
                &directory,
                slot,
                bound.uid,
                if index == 0 {
                    MAX_PRIVATE_STORE_BYTES
                } else {
                    MAX_TEMPLATE_BYTES
                },
            )
            .map_err(|_| ExecutionError::ManualRecovery)?
            .as_slice()
                != target
            {
                return Err(ExecutionError::ManualRecovery);
            }
        }
        Err(_) => return Err(ExecutionError::Ambiguous),
    }
    if strict {
        bound.check(DecisionPhase::Intent)?;
    }
    directory
        .sync_all()
        .map_err(|_| ExecutionError::Ambiguous)?;
    let selected_slot = File::from(
        openat(
            &directory,
            Path::new(slot),
            OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| ExecutionError::ManualRecovery)?,
    );
    let slot_before = selected_slot
        .metadata()
        .map_err(|_| ExecutionError::ManualRecovery)?;
    if !hook(EffectStep::Linked(index)) {
        return Err(ExecutionError::Ambiguous);
    }
    bound.check(DecisionPhase::Intent)?;
    if !same_parent(
        &before,
        &open_private_directory(bound.config, bound.uid)
            .map_err(|_| ExecutionError::ManualRecovery)?
            .metadata()
            .map_err(|_| ExecutionError::ManualRecovery)?,
    ) || live_bytes(&directory, index, bound.uid)? != current
        || !same_member(
            &slot_before,
            &selected_slot
                .metadata()
                .map_err(|_| ExecutionError::ManualRecovery)?,
        )
        || !same_member(
            &slot_before,
            &File::from(
                openat(
                    &directory,
                    Path::new(slot),
                    OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|_| ExecutionError::ManualRecovery)?,
            )
            .metadata()
            .map_err(|_| ExecutionError::ManualRecovery)?,
        )
        || read_member(
            &directory,
            slot,
            bound.uid,
            if index == 0 {
                MAX_PRIVATE_STORE_BYTES
            } else {
                MAX_TEMPLATE_BYTES
            },
        )
        .map_err(|_| ExecutionError::ManualRecovery)?
        .as_slice()
            != target
    {
        return Err(ExecutionError::ManualRecovery);
    }
    renameat(&directory, slot, &directory, LIVE[index]).map_err(|_| ExecutionError::Ambiguous)?;
    if let Some(retained) = retained {
        retained
            .try_borrow_mut()
            .map_err(|_| ExecutionError::Ambiguous)?
            .renamed(index)?;
        retained
            .try_borrow()
            .map_err(|_| ExecutionError::Ambiguous)?
            .recheck(bound.config, bound.uid)?;
    }
    if !hook(EffectStep::RenameApplied(index)) {
        return Err(ExecutionError::Ambiguous);
    }
    bound.check(DecisionPhase::Intent)?;
    directory
        .sync_all()
        .map_err(|_| ExecutionError::Ambiguous)?;
    if !hook(EffectStep::Renamed(index)) {
        return Err(ExecutionError::Ambiguous);
    }
    bound.check(DecisionPhase::Intent)?;
    if live_bytes(&directory, index, bound.uid)?.as_slice() != target
        || !same_parent(
            &before,
            &open_private_directory(bound.config, bound.uid)
                .map_err(|_| ExecutionError::Ambiguous)?
                .metadata()
                .map_err(|_| ExecutionError::Ambiguous)?,
        )
    {
        return Err(ExecutionError::Ambiguous);
    }
    Ok(())
}

/// A skipped replacement may follow an interrupted directory sync from a
/// previous process. Synchronize both exact live inodes and the directory
/// again before any terminal decision, then independently classify the pair.
fn sync_and_verify_pair<G: FnMut() -> bool>(
    bound: &mut Bound<'_, G>,
    stage: &VerifiedStage,
    old: bool,
    phase: DecisionPhase,
) -> Result<(), ExecutionError> {
    sync_and_verify_pair_checked(bound, stage, old, phase, false)
}

fn sync_and_verify_pair_checked<G: FnMut() -> bool>(
    bound: &mut Bound<'_, G>,
    stage: &VerifiedStage,
    old: bool,
    phase: DecisionPhase,
    strict: bool,
) -> Result<(), ExecutionError> {
    bound.check(phase)?;
    let directory = open_private_directory(bound.config, bound.uid)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let before = directory
        .metadata()
        .map_err(|_| ExecutionError::ManualRecovery)?;
    for (index, name) in LIVE.iter().enumerate() {
        if live_bytes(&directory, index, bound.uid)?.as_slice() != stage_bytes(stage, old, index) {
            return Err(ExecutionError::ManualRecovery);
        }
        let file = File::from(
            openat(
                &directory,
                Path::new(name),
                OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| ExecutionError::ManualRecovery)?,
        );
        let inode_before = file
            .metadata()
            .map_err(|_| ExecutionError::ManualRecovery)?;
        if strict {
            bound.check(phase)?;
        }
        file.sync_all().map_err(|_| ExecutionError::Ambiguous)?;
        if strict {
            bound.check(phase)?;
        }
        let reopened = File::from(
            openat(
                &directory,
                Path::new(name),
                OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| ExecutionError::ManualRecovery)?,
        );
        if !same_member(
            &inode_before,
            &file
                .metadata()
                .map_err(|_| ExecutionError::ManualRecovery)?,
        ) || !same_member(
            &inode_before,
            &reopened
                .metadata()
                .map_err(|_| ExecutionError::ManualRecovery)?,
        ) || live_bytes(&directory, index, bound.uid)?.as_slice()
            != stage_bytes(stage, old, index)
        {
            return Err(ExecutionError::ManualRecovery);
        }
    }
    if strict {
        bound.check(phase)?;
    }
    directory
        .sync_all()
        .map_err(|_| ExecutionError::Ambiguous)?;
    if !same_parent(
        &before,
        &open_private_directory(bound.config, bound.uid)
            .map_err(|_| ExecutionError::ManualRecovery)?
            .metadata()
            .map_err(|_| ExecutionError::ManualRecovery)?,
    ) {
        return Err(ExecutionError::ManualRecovery);
    }
    bound.check(phase)?;
    let class = bound.classify()?;
    if (old && !matches!(class, LivePairClass::Old | LivePairClass::Identical))
        || (!old && !matches!(class, LivePairClass::New | LivePairClass::Identical))
    {
        return Err(ExecutionError::ManualRecovery);
    }
    Ok(())
}

fn sync_decision_journal<G: FnMut() -> bool>(
    bound: &mut Bound<'_, G>,
    phase: DecisionPhase,
) -> Result<(), ExecutionError> {
    sync_decision_journal_with_hook(bound, phase, |_| {})
}

fn sync_decision_journal_with_hook<G: FnMut() -> bool, H: FnMut(&str)>(
    bound: &mut Bound<'_, G>,
    phase: DecisionPhase,
    hook: H,
) -> Result<(), ExecutionError> {
    sync_decision_journal_checked(bound, phase, hook, false)
}

fn sync_decision_journal_checked<G: FnMut() -> bool, H: FnMut(&str)>(
    bound: &mut Bound<'_, G>,
    phase: DecisionPhase,
    mut hook: H,
    strict: bool,
) -> Result<(), ExecutionError> {
    bound.check(phase)?;
    let directory = open_private_directory(&bound.paths.state_directory, bound.uid)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let directory_before = directory
        .metadata()
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let mut synced_members = Vec::with_capacity(2);
    for member in [INTENT, TERMINAL] {
        let file = File::from(
            openat(
                &directory,
                Path::new(member),
                OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| ExecutionError::ManualRecovery)?,
        );
        let metadata = file
            .metadata()
            .map_err(|_| ExecutionError::ManualRecovery)?;
        if !metadata.is_file()
            || metadata.uid() != bound.uid
            || metadata.mode() & 0o7777 != 0o600
            || metadata.nlink() != 1
            || metadata.len() != RECORD_BYTES as u64
        {
            return Err(ExecutionError::ManualRecovery);
        }
        if strict {
            bound.check(phase)?;
        }
        file.sync_all().map_err(|_| ExecutionError::Ambiguous)?;
        hook(member);
        if strict {
            bound.check(phase)?;
        }
        let reopened = File::from(
            openat(
                &directory,
                Path::new(member),
                OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| ExecutionError::ManualRecovery)?,
        );
        if !same_member(
            &metadata,
            &file
                .metadata()
                .map_err(|_| ExecutionError::ManualRecovery)?,
        ) || !same_member(
            &metadata,
            &reopened
                .metadata()
                .map_err(|_| ExecutionError::ManualRecovery)?,
        ) {
            return Err(ExecutionError::ManualRecovery);
        }
        synced_members.push((member, file, metadata));
    }
    if strict {
        bound.check(phase)?;
    }
    directory
        .sync_all()
        .map_err(|_| ExecutionError::Ambiguous)?;
    for (member, synced_file, before) in synced_members {
        let current = File::from(
            openat(
                &directory,
                Path::new(member),
                OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| ExecutionError::ManualRecovery)?,
        );
        if !same_member(
            &before,
            &synced_file
                .metadata()
                .map_err(|_| ExecutionError::ManualRecovery)?,
        ) || !same_member(
            &before,
            &current
                .metadata()
                .map_err(|_| ExecutionError::ManualRecovery)?,
        ) {
            return Err(ExecutionError::ManualRecovery);
        }
    }
    if !same_parent(
        &directory_before,
        &open_private_directory(&bound.paths.state_directory, bound.uid)
            .map_err(|_| ExecutionError::ManualRecovery)?
            .metadata()
            .map_err(|_| ExecutionError::ManualRecovery)?,
    ) {
        return Err(ExecutionError::ManualRecovery);
    }
    bound.check(phase)
}

/// Execute only an already complete synthetic stage. Even after durable
/// commit the pending stage/journal fence is retained for a separate, reviewed
/// finalization policy. There is intentionally no production caller.
#[allow(dead_code)]
pub(crate) fn execute_staged_pair(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    transaction_id: [u8; 16],
    gate: impl FnMut() -> bool,
) -> Result<PendingOutcome, ExecutionError> {
    execute_with_hook(
        config,
        paths,
        uid,
        generation,
        lock,
        transaction_id,
        gate,
        |_| true,
    )
}

// The final parameter is a test-only crash hook; the public candidate keeps
// the fixed owner/lease identity explicit at its security boundary.
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_with_hook<G: FnMut() -> bool, H: FnMut(EffectStep) -> bool>(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    transaction_id: [u8; 16],
    gate: G,
    mut hook: H,
) -> Result<PendingOutcome, ExecutionError> {
    if !lock.authorizes(paths, uid) {
        return Err(ExecutionError::Admission);
    }
    let stage = read_staged_pair(&paths.state_directory, uid)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let desired =
        read_desired_for_decision(paths, uid, lock).map_err(|_| ExecutionError::ManualRecovery)?;
    let intent = DecisionRecord::intent(
        generation,
        desired.as_ref().map(|value| value.as_slice()),
        stage.identity(),
        transaction_id,
    )
    .map_err(|_| ExecutionError::Admission)?;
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
            .map_err(|_| ExecutionError::ManualRecovery)?
            .metadata()
            .map_err(|_| ExecutionError::ManualRecovery)?,
        gate,
    };
    bound.check_common()?;
    if !matches!(
        bound.classify()?,
        LivePairClass::Old | LivePairClass::Identical
    ) {
        return Err(ExecutionError::Admission);
    }
    // Existing or unreadable decisions are never overwritten. The stage stays
    // fenced even when intent publication itself fails.
    write_record(paths, uid, INTENT, &intent.encode())?;
    bound.check(DecisionPhase::Intent)?;
    if !hook(EffectStep::Intent) {
        return Err(ExecutionError::Ambiguous);
    }
    finish_execution(&mut bound, &stage, TerminalChoice::Commit, &mut hook)
}

/// The target determines both slot names and byte direction. Never select
/// the outcome from the live bytes: old and new can be identical.
fn finish_execution<G: FnMut() -> bool, H: FnMut(EffectStep) -> bool>(
    bound: &mut Bound<'_, G>,
    stage: &VerifiedStage,
    choice: TerminalChoice,
    hook: &mut H,
) -> Result<PendingOutcome, ExecutionError> {
    let (slots, expected, outcome) = match choice {
        TerminalChoice::Commit => (NEW_SLOT, LivePairClass::New, PendingOutcome::Committed),
        TerminalChoice::Abort => (OLD_SLOT, LivePairClass::Old, PendingOutcome::Aborted),
    };
    let restore_old = choice == TerminalChoice::Abort;
    for (index, slot) in slots.iter().enumerate() {
        replace_member(
            bound,
            index,
            stage_bytes(stage, restore_old, index),
            stage_bytes(stage, !restore_old, index),
            slot,
            hook,
        )?;
    }
    sync_and_verify_pair(bound, stage, restore_old, DecisionPhase::Intent)?;
    bound.check(DecisionPhase::Intent)?;
    let live = bound.classify()?;
    if live != expected && live != LivePairClass::Identical {
        return Err(ExecutionError::ManualRecovery);
    }
    let terminal = bound
        .intent
        .terminal(choice)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    write_record(bound.paths, bound.uid, TERMINAL, &terminal.encode())?;
    bound.check(terminal.phase())?;
    if !hook(EffectStep::Terminal) {
        return Err(ExecutionError::Ambiguous);
    }
    verify_outcome(bound, stage, outcome)
}

/// Shared by a freshly written decision and a reopened terminal. No writes
/// or rollback hooks are available here. Sync the pair before its journal.
fn verify_outcome<G: FnMut() -> bool>(
    bound: &mut Bound<'_, G>,
    stage: &VerifiedStage,
    outcome: PendingOutcome,
) -> Result<PendingOutcome, ExecutionError> {
    let (old, phase) = match outcome {
        PendingOutcome::Committed => (false, DecisionPhase::Committed),
        PendingOutcome::Aborted => (true, DecisionPhase::Aborted),
    };
    sync_and_verify_pair(bound, stage, old, phase)?;
    sync_decision_journal(bound, phase)?;
    Ok(outcome)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecoveryMode {
    VerifyOnly,
    RollBackUndecided,
}

/// Independent reopen/recovery entry. Intent without a durable terminal is
/// always rolled back to exact old bytes. A terminal is verified, never
/// reversed. A surviving stage/journal continues to fence startup.
#[allow(dead_code)]
pub(crate) fn recover_staged_pair(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    gate: impl FnMut() -> bool,
) -> Result<PendingOutcome, ExecutionError> {
    recover_with_hook(
        config,
        paths,
        uid,
        generation,
        lock,
        (gate, RecoveryMode::RollBackUndecided),
        |_| true,
    )
}

/// Verify and re-synchronize an existing terminal pair only. This variant
/// never interprets an undecided intent as authority to write old bytes.
#[allow(dead_code)]
pub(crate) fn verify_terminal_staged_pair(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    gate: impl FnMut() -> bool,
) -> Result<PendingOutcome, ExecutionError> {
    recover_with_hook(
        config,
        paths,
        uid,
        generation,
        lock,
        (gate, RecoveryMode::VerifyOnly),
        |_| true,
    )
}

fn recover_with_hook<G: FnMut() -> bool, H: FnMut(EffectStep) -> bool>(
    config: &Path,
    paths: &CutoverPaths,
    uid: u32,
    generation: u64,
    lock: &MigrationLock,
    (gate, mode): (G, RecoveryMode),
    mut hook: H,
) -> Result<PendingOutcome, ExecutionError> {
    let stage = read_staged_pair(&paths.state_directory, uid)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    let chain =
        inspect_decision_journal(paths, uid, lock).map_err(|_| ExecutionError::ManualRecovery)?;
    let desired =
        read_desired_for_decision(paths, uid, lock).map_err(|_| ExecutionError::ManualRecovery)?;
    let mut bound = Bound {
        config,
        paths,
        uid,
        generation,
        lock,
        desired,
        stage: *stage.identity(),
        intent: chain.intent(),
        config_before: open_private_directory(config, uid)
            .map_err(|_| ExecutionError::ManualRecovery)?
            .metadata()
            .map_err(|_| ExecutionError::ManualRecovery)?,
        gate,
    };
    let phase = chain.active().phase();
    bound.check(phase)?;
    let observed = classify_live_pair_bound(config, paths, uid, generation, lock)
        .map_err(|_| ExecutionError::ManualRecovery)?;
    match chain.review(
        generation,
        bound.desired.as_ref().map(|value| value.as_slice()),
        &observed,
    ) {
        RecoveryReview::VerifyCommittedCandidate => {
            verify_outcome(&mut bound, &stage, PendingOutcome::Committed)
        }
        RecoveryReview::VerifyAbortedCandidate => {
            verify_outcome(&mut bound, &stage, PendingOutcome::Aborted)
        }
        RecoveryReview::OldRollbackCandidate if mode == RecoveryMode::RollBackUndecided => {
            finish_execution(&mut bound, &stage, TerminalChoice::Abort, &mut hook)
        }
        RecoveryReview::OldRollbackCandidate | RecoveryReview::ManualRecovery => {
            Err(ExecutionError::ManualRecovery)
        }
    }
}

#[cfg(test)]
#[path = "restore_tests/executor.rs"]
mod tests;
