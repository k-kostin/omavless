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
mod tests {
    use super::*;
    use crate::cutover::MigrationLock;
    use crate::desired::DesiredState;
    use crate::restore_staging_candidate::stage_private_pair;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    use std::os::unix::process::ExitStatusExt;
    use std::path::PathBuf;
    use std::process::Command;

    const OLD_STORE: &[u8] = b"synthetic old store\n";
    const OLD_TEMPLATE: &[u8] = b"synthetic old template\n";
    const NEW_STORE: &[u8] = b"synthetic new store\n";
    const NEW_TEMPLATE: &[u8] = b"synthetic new template\n";

    struct Fixture {
        root: PathBuf,
        config: PathBuf,
        paths: CutoverPaths,
        uid: u32,
    }

    impl Fixture {
        fn new() -> Self {
            let home = std::env::var_os("HOME").expect("test needs home");
            let root =
                crate::test_temp::directory_under(Path::new(&home), "restore-executor").unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            let config = root.join("config");
            let runtime = root.join("runtime");
            let state_base = root.join("state");
            for path in [&config, &runtime, &state_base] {
                fs::create_dir(path).unwrap();
                fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            let uid = fs::metadata(&root).unwrap().uid();
            let paths = CutoverPaths::below(&runtime, &state_base, uid);
            fs::create_dir(&paths.state_directory).unwrap();
            fs::set_permissions(&paths.state_directory, fs::Permissions::from_mode(0o700)).unwrap();
            Self::member(
                &paths.ownership_marker,
                br#"{"schemaVersion":1,"generation":2,"phase":"rust"}"#,
            );
            Self::member(
                &paths.state_directory.join("desired.json"),
                &serde_json::to_vec(&DesiredState::default()).unwrap(),
            );
            Self::member(&config.join(LIVE[0]), OLD_STORE);
            Self::member(&config.join(LIVE[1]), OLD_TEMPLATE);
            stage_private_pair(
                &paths.state_directory,
                uid,
                OLD_STORE,
                OLD_TEMPLATE,
                NEW_STORE,
                NEW_TEMPLATE,
            )
            .unwrap();
            Self {
                root,
                config,
                paths,
                uid,
            }
        }

        fn member(path: &Path, bytes: &[u8]) {
            fs::write(path, bytes).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }

        fn reopen(root: PathBuf) -> Self {
            let uid = fs::metadata(&root).unwrap().uid();
            let paths = CutoverPaths::below(&root.join("runtime"), &root.join("state"), uid);
            Self {
                config: root.join("config"),
                root,
                paths,
                uid,
            }
        }

        fn lock(&self) -> MigrationLock {
            MigrationLock::acquire(&self.paths, self.uid).unwrap()
        }

        fn assert_pair(&self, old: bool) {
            assert_eq!(
                fs::read(self.config.join(LIVE[0])).unwrap(),
                if old { OLD_STORE } else { NEW_STORE }
            );
            assert_eq!(
                fs::read(self.config.join(LIVE[1])).unwrap(),
                if old { OLD_TEMPLATE } else { NEW_TEMPLATE }
            );
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).unwrap();
        }
    }

    fn candidate_intent(fixture: &Fixture) -> DecisionRecord {
        let lock = fixture.lock();
        let desired = read_desired_for_decision(&fixture.paths, fixture.uid, &lock).unwrap();
        let stage = inspect_stage_identity(&fixture.paths.state_directory, fixture.uid).unwrap();
        DecisionRecord::intent(2, desired.as_ref().map(|v| v.as_slice()), &stage, [31; 16]).unwrap()
    }

    #[test]
    fn created_abort_retains_exclusive_inode_and_refuses_replay_or_other_phase() {
        let f = Fixture::new();
        let intent = candidate_intent(&f);
        for refused in [&intent, &intent.terminal(TerminalChoice::Commit).unwrap()] {
            assert!(matches!(
                write_abort_owned(&f.paths, f.uid, refused),
                Err(ExecutionError::Admission)
            ));
            assert!(!f.paths.state_directory.join(TERMINAL).exists());
        }
        let terminal = intent.terminal(TerminalChoice::Abort).unwrap();
        let created = write_abort_owned(&f.paths, f.uid, &terminal).unwrap();
        created.recheck(&f.paths, f.uid).unwrap();
        assert_eq!(
            fs::metadata(f.paths.state_directory.join(TERMINAL))
                .unwrap()
                .ino(),
            created.0.file.metadata().unwrap().ino()
        );
        assert!(write_abort_owned(&f.paths, f.uid, &terminal).is_err());
        created.recheck(&f.paths, f.uid).unwrap();
        f.assert_pair(true);
    }

    #[test]
    fn created_abort_original_descriptor_refuses_same_byte_substitution() {
        for fault in 0..5 {
            let f = Fixture::new();
            let terminal = candidate_intent(&f)
                .terminal(TerminalChoice::Abort)
                .unwrap();
            let created = write_abort_owned(&f.paths, f.uid, &terminal).unwrap();
            let name = f.paths.state_directory.join(TERMINAL);
            match fault {
                0 => {
                    let replacement = f.paths.state_directory.join("replacement");
                    Fixture::member(&replacement, &terminal.encode());
                    fs::rename(replacement, &name).unwrap();
                }
                1 => fs::set_permissions(&name, fs::Permissions::from_mode(0o644)).unwrap(),
                2 => fs::hard_link(&name, f.paths.state_directory.join("extra-link")).unwrap(),
                3 => Fixture::member(&name, &[0; RECORD_BYTES]),
                4 => {
                    fs::rename(&f.paths.state_directory, f.root.join("detached-state")).unwrap();
                    fs::create_dir(&f.paths.state_directory).unwrap();
                    fs::set_permissions(
                        &f.paths.state_directory,
                        fs::Permissions::from_mode(0o700),
                    )
                    .unwrap();
                    Fixture::member(&name, &terminal.encode());
                }
                _ => unreachable!(),
            }
            assert_eq!(
                created.recheck(&f.paths, f.uid),
                Err(ExecutionError::Ambiguous)
            );
            f.assert_pair(true);
        }
    }

    #[test]
    fn explicit_abort_owned_restores_mixed_pair_and_refuses_both_terminals() {
        let f = Fixture::new();
        let lock = f.lock();
        assert!(
            execute_with_hook(
                &f.config,
                &f.paths,
                f.uid,
                2,
                &lock,
                [41; 16],
                || true,
                |step| step != EffectStep::Renamed(0)
            )
            .is_err()
        );
        assert_eq!(fs::read(f.config.join(LIVE[0])).unwrap(), NEW_STORE);
        assert_eq!(fs::read(f.config.join(LIVE[1])).unwrap(), OLD_TEMPLATE);
        let created =
            abort_staged_pair_owned(&f.config, &f.paths, f.uid, 2, &lock, || true).unwrap();
        created.recheck(&f.paths, f.uid).unwrap();
        f.assert_pair(true);
        assert!(abort_staged_pair_owned(&f.config, &f.paths, f.uid, 2, &lock, || true).is_err());
        created.recheck(&f.paths, f.uid).unwrap();
        drop(lock);
        let committed = Fixture::new();
        let lock = committed.lock();
        execute_staged_pair(
            &committed.config,
            &committed.paths,
            committed.uid,
            2,
            &lock,
            [42; 16],
            || true,
        )
        .unwrap();
        assert!(
            abort_staged_pair_owned(
                &committed.config,
                &committed.paths,
                committed.uid,
                2,
                &lock,
                || panic!("Commit must refuse before external gate")
            )
            .is_err()
        );
        committed.assert_pair(false);
    }

    #[test]
    fn retained_abort_refuses_slot_and_live_swaps_at_owned_transition_hooks() {
        for step in [
            EffectStep::Linked(0),
            EffectStep::RenameApplied(0),
            EffectStep::Renamed(0),
            EffectStep::Terminal,
        ] {
            for swap_live in [false, true] {
                if !swap_live && step != EffectStep::Linked(0) {
                    continue;
                }
                let f = Fixture::new();
                let lock = f.lock();
                assert!(
                    execute_with_hook(
                        &f.config,
                        &f.paths,
                        f.uid,
                        2,
                        &lock,
                        [89; 16],
                        || true,
                        |s| s != EffectStep::Renamed(0)
                    )
                    .is_err()
                );
                let retained = RefCell::new(RetainedPair::capture(&f.config, f.uid).unwrap());
                let mut seen = false;
                assert!(
                    abort_retained_with_hook(
                        &f.config,
                        &f.paths,
                        f.uid,
                        2,
                        &lock,
                        || true,
                        |s| {
                            if s == step {
                                let path =
                                    f.config.join(if swap_live { LIVE[0] } else { OLD_SLOT[0] });
                                let bytes = fs::read(&path).unwrap();
                                let replacement = f.config.join("synthetic-swap");
                                Fixture::member(&replacement, &bytes);
                                fs::rename(replacement, path).unwrap();
                                seen = true;
                            }
                            true
                        },
                        &retained
                    )
                    .is_err()
                );
                assert!(seen);
            }
        }
    }

    #[test]
    fn explicit_abort_owned_never_adopts_terminal_replaced_in_post_write_gate() {
        for in_hook in [false, true] {
            let f = Fixture::new();
            let lock = f.lock();
            assert!(
                execute_with_hook(
                    &f.config,
                    &f.paths,
                    f.uid,
                    2,
                    &lock,
                    [43; 16],
                    || true,
                    |step| step != EffectStep::Renamed(0)
                )
                .is_err()
            );
            let terminal = f.paths.state_directory.join(TERMINAL);
            let swap = || {
                let raw = fs::read(&terminal).unwrap();
                let next = terminal.with_extension("swap");
                Fixture::member(&next, &raw);
                fs::rename(next, &terminal).unwrap();
            };
            let mut gate_swapped = false;
            let mut hook_seen = false;
            let result = abort_owned_with_hook(
                &f.config,
                &f.paths,
                f.uid,
                2,
                &lock,
                || {
                    if !in_hook
                        && !gate_swapped
                        && fs::metadata(&terminal).is_ok_and(|m| m.len() == RECORD_BYTES as u64)
                    {
                        swap();
                        gate_swapped = true;
                    }
                    true
                },
                |step| {
                    if step == EffectStep::Terminal {
                        hook_seen = true;
                        if in_hook {
                            swap();
                        }
                    }
                    true
                },
            );
            assert!(!in_hook || hook_seen);
            assert!(in_hook || gate_swapped);
            assert!(result.is_err());
            f.assert_pair(true);
            assert!(
                f.paths
                    .state_directory
                    .join("restore-pair.pending")
                    .exists()
            );
            assert!(terminal.exists());
        }
    }

    #[test]
    fn abort_terminal_checked_writer_stops_at_first_failed_gate_and_keeps_prefix() {
        for fail_at in 1..=5 {
            let f = Fixture::new();
            let terminal = candidate_intent(&f)
                .terminal(TerminalChoice::Abort)
                .unwrap();
            let mut calls = 0;
            let result =
                write_record_owned_checked(&f.paths, f.uid, TERMINAL, &terminal.encode(), || {
                    calls += 1;
                    calls != fail_at
                });
            assert!(result.is_err());
            assert_eq!(calls, fail_at, "no later effect gate after refusal");
            let member = f.paths.state_directory.join(TERMINAL);
            if fail_at == 1 {
                assert!(!member.exists());
            } else {
                assert_eq!(
                    fs::metadata(member).unwrap().len(),
                    if fail_at == 2 { 0 } else { RECORD_BYTES as u64 }
                );
            }
            f.assert_pair(true);
        }
    }

    #[test]
    fn abort_terminal_checked_writer_never_rebaselines_pre_post_write_sync_swaps() {
        for swap_at in 2..=5 {
            let f = Fixture::new();
            let terminal = candidate_intent(&f)
                .terminal(TerminalChoice::Abort)
                .unwrap();
            let member = f.paths.state_directory.join(TERMINAL);
            let mut calls = 0;
            let result =
                write_record_owned_checked(&f.paths, f.uid, TERMINAL, &terminal.encode(), || {
                    calls += 1;
                    if calls == swap_at {
                        let bytes = fs::read(&member).unwrap();
                        let replacement = member.with_extension("replacement");
                        Fixture::member(&replacement, &bytes);
                        fs::rename(replacement, &member).unwrap();
                    }
                    true
                });
            assert!(matches!(result, Err(ExecutionError::Ambiguous)));
            assert_eq!(calls, swap_at);
            assert_eq!(
                fs::metadata(member).unwrap().len(),
                if swap_at == 2 { 0 } else { RECORD_BYTES as u64 }
            );
            f.assert_pair(true);
        }
    }

    #[test]
    fn exact_commit_keeps_stage_and_terminal_fenced() {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        assert_eq!(
            execute_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [1; 16],
                || true,
            ),
            Ok(PendingOutcome::Committed)
        );
        fixture.assert_pair(false);
        assert!(crate::pending_private_transaction::pending_at(
            &fixture.paths.state_directory
        ));
        assert_eq!(
            recover_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true
            ),
            Ok(PendingOutcome::Committed)
        );
        fixture.assert_pair(false);
    }

    #[test]
    fn terminal_only_verification_refuses_undecided_intent_without_live_write() {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        let stage = read_staged_pair(&fixture.paths.state_directory, fixture.uid).unwrap();
        let desired = fs::read(fixture.paths.state_directory.join("desired.json")).unwrap();
        let intent = DecisionRecord::intent(2, Some(&desired), stage.identity(), [19; 16]).unwrap();
        Fixture::member(
            &fixture
                .paths
                .state_directory
                .join("restore-decision.intent"),
            &intent.encode(),
        );
        assert_eq!(
            verify_terminal_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true,
            ),
            Err(ExecutionError::ManualRecovery)
        );
        fixture.assert_pair(true);
        assert!(
            !fixture
                .paths
                .state_directory
                .join("restore-decision.terminal")
                .exists()
        );
    }

    #[test]
    fn each_forward_interruption_reopens_to_exact_old_or_durable_new() {
        for stop in [
            EffectStep::Intent,
            EffectStep::Linked(0),
            EffectStep::RenameApplied(0),
            EffectStep::Renamed(0),
            EffectStep::Linked(1),
            EffectStep::RenameApplied(1),
            EffectStep::Renamed(1),
            EffectStep::Terminal,
        ] {
            let fixture = Fixture::new();
            let lock = fixture.lock();
            assert_eq!(
                execute_with_hook(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    [2; 16],
                    || true,
                    |step| step != stop,
                ),
                Err(ExecutionError::Ambiguous),
                "interrupted at {stop:?}"
            );
            drop(lock);
            let restarted_lock = fixture.lock();
            // A verification pass must leave even a mixed or fully replaced
            // pair untouched. Only explicit recovery may undo an open intent.
            let snapshot = || {
                LIVE.map(|name| {
                    let path = fixture.config.join(name);
                    (fs::metadata(&path).unwrap().ino(), fs::read(path).unwrap())
                })
            };
            let before = snapshot();
            let verified = verify_terminal_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &restarted_lock,
                || true,
            );
            if stop == EffectStep::Terminal {
                assert_eq!(verified, Ok(PendingOutcome::Committed));
            } else {
                assert_eq!(verified, Err(ExecutionError::ManualRecovery), "{stop:?}");
                assert!(
                    !fixture
                        .paths
                        .state_directory
                        .join(TERMINAL)
                        .try_exists()
                        .unwrap()
                );
            }
            assert_eq!(snapshot(), before, "{stop:?}");
            let outcome = recover_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &restarted_lock,
                || true,
            );
            if stop == EffectStep::Terminal {
                assert_eq!(outcome, Ok(PendingOutcome::Committed));
                fixture.assert_pair(false);
            } else {
                assert_eq!(outcome, Ok(PendingOutcome::Aborted), "at {stop:?}");
                fixture.assert_pair(true);
            }
            assert!(fixture.paths.state_directory.join(INTENT).is_file());
            assert!(fixture.paths.state_directory.join(TERMINAL).is_file());
        }
    }

    #[test]
    fn interrupted_rollback_is_idempotent_after_reopen() {
        for stop in [
            EffectStep::Linked(0),
            EffectStep::RenameApplied(0),
            EffectStep::Renamed(0),
            EffectStep::Linked(1),
            EffectStep::RenameApplied(1),
            EffectStep::Renamed(1),
            EffectStep::Terminal,
        ] {
            let fixture = Fixture::new();
            let lock = fixture.lock();
            assert_eq!(
                execute_with_hook(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    [3; 16],
                    || true,
                    |step| step != EffectStep::Renamed(1),
                ),
                Err(ExecutionError::Ambiguous)
            );
            drop(lock);
            let lock = fixture.lock();
            assert_eq!(
                recover_with_hook(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    (|| true, RecoveryMode::RollBackUndecided),
                    |step| step != stop,
                ),
                Err(ExecutionError::Ambiguous),
                "rollback stopped at {stop:?}"
            );
            drop(lock);
            let lock = fixture.lock();
            assert_eq!(
                recover_staged_pair(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    || true
                ),
                Ok(PendingOutcome::Aborted)
            );
            fixture.assert_pair(true);
        }
    }

    #[test]
    fn changed_owner_desired_or_live_file_never_becomes_a_restore_effect() {
        for change in 0..4 {
            let fixture = Fixture::new();
            let lock = fixture.lock();
            assert_eq!(
                execute_with_hook(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    [4; 16],
                    || true,
                    |step| step != EffectStep::Intent,
                ),
                Err(ExecutionError::Ambiguous)
            );
            match change {
                0 => change_owner(&fixture),
                1 => Fixture::member(
                    &fixture.paths.state_directory.join("desired.json"),
                    &serde_json::to_vec(&DesiredState {
                        generation: 1,
                        ..DesiredState::default()
                    })
                    .unwrap(),
                ),
                2 => Fixture::member(&fixture.config.join(LIVE[0]), b"unrelated diverged data"),
                _ => {
                    fs::remove_file(fixture.config.join(LIVE[0])).unwrap();
                    symlink(fixture.config.join(LIVE[1]), fixture.config.join(LIVE[0])).unwrap();
                }
            }
            assert!(matches!(
                recover_staged_pair(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    || true
                ),
                Err(ExecutionError::Admission | ExecutionError::ManualRecovery)
            ));
            assert!(fixture.paths.state_directory.join(INTENT).exists());
            assert!(!fixture.paths.state_directory.join(TERMINAL).exists());
        }
    }

    #[test]
    fn substituted_intent_identity_cannot_authorize_live_replacement() {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        let stage = inspect_stage_identity(&fixture.paths.state_directory, fixture.uid).unwrap();
        let desired = fs::read(fixture.paths.state_directory.join("desired.json")).unwrap();
        let substitute = DecisionRecord::intent(2, Some(&desired), &stage, [9; 16]).unwrap();
        assert_eq!(
            execute_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [4; 16],
                || true,
                |step| {
                    if step == EffectStep::Intent {
                        Fixture::member(
                            &fixture.paths.state_directory.join(INTENT),
                            &substitute.encode(),
                        );
                    }
                    true
                },
            ),
            Err(ExecutionError::ManualRecovery)
        );
        fixture.assert_pair(true);
        assert!(!fixture.paths.state_directory.join(TERMINAL).exists());
    }

    #[test]
    fn altered_replacement_slot_never_reaches_a_live_member() {
        for mutation in 0..3 {
            let fixture = Fixture::new();
            let lock = fixture.lock();
            assert_eq!(
                execute_with_hook(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    [5; 16],
                    || true,
                    |step| {
                        if step == EffectStep::Linked(0) {
                            let slot = fixture.config.join(NEW_SLOT[0]);
                            fs::remove_file(&slot).unwrap();
                            match mutation {
                                0 => Fixture::member(&slot, b"safe but wrong content"),
                                1 => symlink(fixture.config.join(LIVE[1]), slot).unwrap(),
                                _ => fs::hard_link(fixture.config.join(LIVE[1]), slot).unwrap(),
                            }
                        }
                        true
                    },
                ),
                Err(ExecutionError::ManualRecovery)
            );
            fixture.assert_pair(true);
            assert!(!fixture.paths.state_directory.join(TERMINAL).exists());
        }
    }

    #[test]
    fn absent_off_desired_and_identical_pair_have_durable_terminal_records() {
        let fixture = Fixture::new();
        fs::remove_file(fixture.paths.state_directory.join("desired.json")).unwrap();
        fs::remove_dir_all(fixture.paths.state_directory.join("restore-pair.pending")).unwrap();
        stage_private_pair(
            &fixture.paths.state_directory,
            fixture.uid,
            OLD_STORE,
            OLD_TEMPLATE,
            OLD_STORE,
            OLD_TEMPLATE,
        )
        .unwrap();
        let lock = fixture.lock();
        assert_eq!(
            execute_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [6; 16],
                || true,
            ),
            Ok(PendingOutcome::Committed)
        );
        fixture.assert_pair(true);
        drop(lock);
        let lock = fixture.lock();
        assert_eq!(
            recover_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true
            ),
            Ok(PendingOutcome::Committed)
        );
        assert!(!fixture.paths.state_directory.join("desired.json").exists());
    }

    #[test]
    fn changed_config_directory_or_host_gate_refuses_after_intent() {
        for change in 0..2 {
            let fixture = Fixture::new();
            let lock = fixture.lock();
            let gate_open = std::cell::Cell::new(true);
            assert!(matches!(
                execute_with_hook(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    [7; 16],
                    || gate_open.get(),
                    |step| {
                        if step == EffectStep::Intent {
                            if change == 0 {
                                gate_open.set(false);
                            } else {
                                let moved = fixture.root.join("config-moved");
                                fs::rename(&fixture.config, &moved).unwrap();
                                fs::create_dir(&fixture.config).unwrap();
                                fs::set_permissions(
                                    &fixture.config,
                                    fs::Permissions::from_mode(0o700),
                                )
                                .unwrap();
                                for name in LIVE {
                                    Fixture::member(
                                        &fixture.config.join(name),
                                        &fs::read(moved.join(name)).unwrap(),
                                    );
                                }
                            }
                        }
                        true
                    },
                ),
                Err(ExecutionError::Admission | ExecutionError::ManualRecovery)
            ));
            fixture.assert_pair(true);
            assert!(!fixture.paths.state_directory.join(TERMINAL).exists());
        }
    }

    fn change_owner(fixture: &Fixture) {
        Fixture::member(
            &fixture.paths.ownership_marker,
            br#"{"schemaVersion":1,"generation":3,"phase":"rust"}"#,
        );
    }

    #[test]
    fn abrupt_process_loss_at_durable_effect_boundaries_recovers() {
        for (code, committed) in [
            ("intent", false),
            ("linked0", false),
            ("applied0", false),
            ("renamed0", false),
            ("linked1", false),
            ("applied1", false),
            ("renamed1", false),
            ("terminal", true),
        ] {
            let fixture = Fixture::new();
            let child = Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg("restore_executor_candidate::tests::crash_worker")
                .env("OMAVLESS_RESTORE_TEST_ROOT", &fixture.root)
                .env("OMAVLESS_RESTORE_TEST_STEP", code)
                .status()
                .unwrap();
            assert_eq!(child.signal(), Some(9), "worker did not die at {code}");
            let lock = fixture.lock();
            assert_eq!(
                recover_staged_pair(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    || true
                ),
                Ok(if committed {
                    PendingOutcome::Committed
                } else {
                    PendingOutcome::Aborted
                }),
                "reopen after {code}"
            );
            fixture.assert_pair(!committed);
        }
    }

    #[test]
    fn abrupt_process_loss_during_rollback_reopens_to_exact_old_pair() {
        for code in [
            "linked0", "applied0", "renamed0", "linked1", "applied1", "renamed1", "terminal",
        ] {
            let fixture = Fixture::new();
            let lock = fixture.lock();
            assert_eq!(
                execute_with_hook(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    [10; 16],
                    || true,
                    |step| step != EffectStep::Renamed(1),
                ),
                Err(ExecutionError::Ambiguous)
            );
            drop(lock);
            let child = Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg("restore_executor_candidate::tests::crash_worker")
                .env("OMAVLESS_RESTORE_TEST_ROOT", &fixture.root)
                .env("OMAVLESS_RESTORE_TEST_PHASE", "rollback")
                .env("OMAVLESS_RESTORE_TEST_STEP", code)
                .status()
                .unwrap();
            assert_eq!(child.signal(), Some(9), "worker did not die at {code}");
            let lock = fixture.lock();
            assert_eq!(
                recover_staged_pair(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    || true
                ),
                Ok(PendingOutcome::Aborted),
                "reopen rollback after {code}"
            );
            fixture.assert_pair(true);
        }
    }

    #[test]
    fn torn_terminal_refuses_instead_of_guessing_rollback_or_commit() {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        assert_eq!(
            execute_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [11; 16],
                || true,
                |step| step != EffectStep::Renamed(1),
            ),
            Err(ExecutionError::Ambiguous)
        );
        Fixture::member(&fixture.paths.state_directory.join(TERMINAL), b"torn");
        assert_eq!(
            recover_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true
            ),
            Err(ExecutionError::ManualRecovery)
        );
        assert!(crate::pending_private_transaction::pending_at(
            &fixture.paths.state_directory
        ));
    }

    #[test]
    fn byte_identical_journal_replacement_after_sync_is_not_durable_success() {
        for (after_sync, swapped_member) in
            [(INTENT, INTENT), (TERMINAL, TERMINAL), (TERMINAL, INTENT)]
        {
            let fixture = Fixture::new();
            let lock = fixture.lock();
            assert_eq!(
                execute_staged_pair(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    [12; 16],
                    || true,
                ),
                Ok(PendingOutcome::Committed)
            );
            let stage = read_staged_pair(&fixture.paths.state_directory, fixture.uid).unwrap();
            let desired = read_desired_for_decision(&fixture.paths, fixture.uid, &lock).unwrap();
            let chain = inspect_decision_journal(&fixture.paths, fixture.uid, &lock).unwrap();
            let mut bound = Bound {
                config: &fixture.config,
                paths: &fixture.paths,
                uid: fixture.uid,
                generation: 2,
                lock: &lock,
                desired,
                stage: *stage.identity(),
                intent: chain.intent(),
                config_before: fs::metadata(&fixture.config).unwrap(),
                gate: || true,
            };
            assert_eq!(
                sync_decision_journal_with_hook(&mut bound, DecisionPhase::Committed, |member| {
                    if member == after_sync {
                        let path = fixture.paths.state_directory.join(swapped_member);
                        let bytes = fs::read(&path).unwrap();
                        fs::remove_file(&path).unwrap();
                        Fixture::member(&path, &bytes);
                    }
                }),
                Err(ExecutionError::ManualRecovery)
            );
            fixture.assert_pair(false);
        }
    }

    #[test]
    fn crash_worker() {
        let Some(root) = std::env::var_os("OMAVLESS_RESTORE_TEST_ROOT") else {
            return;
        };
        let fixture = Fixture::reopen(PathBuf::from(root));
        let lock = fixture.lock();
        let target = std::env::var("OMAVLESS_RESTORE_TEST_STEP").unwrap();
        let step_name = |step| match step {
            EffectStep::Intent => "intent",
            EffectStep::Linked(0) => "linked0",
            EffectStep::RenameApplied(0) => "applied0",
            EffectStep::Renamed(0) => "renamed0",
            EffectStep::Linked(1) => "linked1",
            EffectStep::RenameApplied(1) => "applied1",
            EffectStep::Renamed(1) => "renamed1",
            EffectStep::Terminal => "terminal",
            _ => "invalid",
        };
        let mut crash_at_step = |step| {
            if step_name(step) == target {
                nix::sys::signal::kill(nix::unistd::Pid::this(), nix::sys::signal::Signal::SIGKILL)
                    .unwrap();
            }
            true
        };
        if std::env::var("OMAVLESS_RESTORE_TEST_PHASE").as_deref() == Ok("rollback") {
            let _ = recover_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                (|| true, RecoveryMode::RollBackUndecided),
                &mut crash_at_step,
            );
        } else {
            let _ = execute_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [8; 16],
                || true,
                &mut crash_at_step,
            );
        }
        panic!("expected an abrupt worker termination");
    }
}
