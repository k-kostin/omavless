// SPDX-License-Identifier: MIT
//! Shared retained file operations for native Restore and developer fixtures.
//! Only the native engine receives product session and recovery gates.
//! All lower reported Files remain in the original actor's pre-reserved ledger.
//! No existing unsafe top-level stager/journal helper, error cleanup or retry.

use super::protocol::Kind;
use super::retained_io::{ChildPlan, FileIo, IO_SLOTS, Slot};
use super::{Unavailable, emit_actor, tick};
use crate::restore_abort_cli::stopped_owner::actor_canonical::Canonical;
use crate::restore_abort_cli::stopped_owner::actor_capture::Retained;
use crate::restore_decision_candidate::{
    DecisionChain, DecisionPhase, DecisionRecord, RECORD_BYTES, RecoveryReview, TerminalChoice,
};
use crate::restore_staging_candidate::{
    LivePairClass, MEMBERS, PENDING_DIRECTORY, READY_MEMBER, class_from_matches,
    planned_stage_identity, ready_bytes, same_directory, same_member,
};
use nix::fcntl::{AtFlags, OFlag, renameat};
use nix::sys::stat::{Mode, fstatat, mkdirat};
use rustix::fs::{RawDir, SeekFrom, flistxattr, seek};
use sha2::{Digest, Sha256};
use std::fs::Metadata;
use std::io::Write;
use std::mem::MaybeUninit;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::time::Instant;

#[path = "manager_actor_stage/native.rs"]
mod native;
pub(crate) use native::NativeStep;
pub(crate) use native::{NATIVE_HISTORY_SLOTS, NativeEngine, NativeIntentPaused, NativeStageView};

const TRANSACTION: &str = "authenticated-transaction";
const LIVE: [(Slot, &str); 2] = [
    (Slot::OldStore, "profiles.json"),
    (Slot::OldTemplate, "route-template.yaml"),
];
const STAGED: [Slot; 5] = [
    Slot::StageOldStore,
    Slot::StageOldTemplate,
    Slot::StageNewStore,
    Slot::StageNewTemplate,
    Slot::StageReady,
];
const CREATED_DIRECTORIES: [Slot; 4] = [
    Slot::Transaction,
    Slot::Config,
    Slot::State,
    Slot::StageDirectory,
];
pub(super) const ORIGIN_FENCES: usize =
    2 * CREATED_DIRECTORIES.len() + 2 * (LIVE.len() + MEMBERS.len() + 1 + 2);
pub(super) const COMMIT_ORIGIN_FENCES: usize = ORIGIN_FENCES + 8;
pub(super) const INSPECT_ORIGIN_FENCES: usize = 18 * 2;
pub(super) const MIXED_ORIGIN_FENCES: usize = COMMIT_ORIGIN_FENCES - 4;
pub(super) const ROLLBACK_ORIGIN_FENCES: usize = INSPECT_ORIGIN_FENCES + 10;
pub(super) const ROLLED_BACK_PHASE: &[u8] = b"t4_actor_fixture_intent_mixed_rolled_back\n";
pub(super) const COMMITTED_PHASE: &[u8] = b"t4_actor_fixture_pair_committed\n";
pub(super) const MIXED_PHASE: &[u8] = b"t4_actor_fixture_mixed_interruption_checked\n";
pub(super) const INSPECTION_PHASES: [&[u8]; 2] = [
    b"t4_actor_before_interrupted_inspection\n",
    b"t4_actor_fixture_intent_mixed_inspected\n",
];
const REPLACEMENTS: [(Slot, &str); 2] = [
    (Slot::ReplacementStore, "restore-store.new"),
    (Slot::ReplacementTemplate, "restore-template.new"),
];
const ROLLBACKS: [(Slot, &str); 2] = [
    (Slot::RollbackStore, "restore-store.old"),
    (Slot::RollbackTemplate, "restore-template.old"),
];
pub(super) const SUCCESS_PHASES: [&[u8]; 6] = [
    b"t4_actor_before_fixture_stage\n",
    b"t4_actor_before_fixture_transaction_directory\n",
    b"t4_actor_fixture_ready_inspected\n",
    b"t4_actor_fixture_intent_written\n",
    b"t4_actor_fixture_terminal_written\n",
    b"t4_actor_fixture_stage_recorded\n",
];
const INTENT: &str = "restore-decision.intent";
const TERMINAL: &str = "restore-decision.terminal";
const EPOCH_MEMBERS: [&str; 5] = [
    "actor",
    "first.stdout",
    "first.stderr",
    "reserved",
    "channel",
];

#[path = "manager_actor_stage/fixture_owner.rs"]
mod fixture_owner;
use fixture_owner::{Action, StageOwner};

#[derive(Clone, Copy, PartialEq, Eq)]
enum LiveRole {
    Old,
    ReplacementReady,
    Renamed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Inspection {
    review: RecoveryReview,
    class: LivePairClass,
    phase: DecisionPhase,
}
impl Inspection {
    pub fn mixed_intent_candidate(self) -> bool {
        self.review == RecoveryReview::OldRollbackCandidate
            && self.class == LivePairClass::Mixed
            && self.phase == DecisionPhase::Intent
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CommitStep {
    Write(usize),
    Rename(usize),
}
fn pair_steps(
    mut step: impl FnMut(CommitStep) -> Result<(), Unavailable>,
) -> Result<(), Unavailable> {
    // One fixed order, no retry branch. The actual owned-I/O implementation
    // below and fault-cut controls use this same continuation boundary.
    for operation in [
        CommitStep::Write(0),
        CommitStep::Write(1),
        CommitStep::Rename(0),
        CommitStep::Rename(1),
    ] {
        step(operation)?;
    }
    Ok(())
}

fn mixed_steps(
    mut step: impl FnMut(CommitStep) -> Result<(), Unavailable>,
) -> Result<(), Unavailable> {
    for operation in [
        CommitStep::Write(0),
        CommitStep::Write(1),
        CommitStep::Rename(0),
    ] {
        step(operation)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RollbackStep {
    Pair(CommitStep),
    Terminal,
}
fn rollback_steps(
    mut step: impl FnMut(RollbackStep) -> Result<(), Unavailable>,
) -> Result<(), Unavailable> {
    pair_steps(|operation| step(RollbackStep::Pair(operation)))?;
    step(RollbackStep::Terminal)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RenameShape {
    identity: (u64, u64, u32, u32, u32),
    content: (u64, i64, i64),
    ctime: (i64, i64),
    links: u64,
}
impl RenameShape {
    fn of(metadata: &Metadata) -> Self {
        Self {
            identity: (
                metadata.dev(),
                metadata.ino(),
                metadata.uid(),
                metadata.gid(),
                metadata.mode(),
            ),
            content: (metadata.len(), metadata.mtime(), metadata.mtime_nsec()),
            ctime: (metadata.ctime(), metadata.ctime_nsec()),
            links: metadata.nlink(),
        }
    }
    fn own_successor(self, after: Self, links: u64) -> bool {
        self.identity == after.identity
            && self.content == after.content
            && self.links == 1
            && after.links == links
            && after.ctime >= self.ctime
    }
}

// An own rename may change ONLY ctime and link count of the held originals.
// This check is reached once, directly after that exact positive rename, never
// as a generic refresh exemption or a way to adopt an externally changed file.
fn same_after_own_rename(before: &Metadata, after: &Metadata, links: u64) -> bool {
    RenameShape::of(before).own_successor(RenameShape::of(after), links)
}

#[derive(Clone, Copy)]
enum StageCut {
    Admission,
    Origin,
    Directory,
    MemberWrite,
    MemberVerify,
    Catalogue,
    Journal,
    FinalOwner,
}
impl StageCut {
    fn label(self) -> &'static [u8] {
        match self {
            Self::Admission => b"t4_actor_stage_admission_refused\n",
            Self::Origin => b"t4_actor_stage_origin_refused\n",
            Self::Directory => b"t4_actor_stage_directory_refused\n",
            Self::MemberWrite => b"t4_actor_stage_member_write_refused\n",
            Self::MemberVerify => b"t4_actor_stage_member_verify_refused\n",
            Self::Catalogue => b"t4_actor_stage_catalogue_refused\n",
            Self::Journal => b"t4_actor_stage_journal_refused\n",
            Self::FinalOwner => b"t4_actor_stage_final_owner_refused\n",
        }
    }
}
#[derive(Default)]
struct Diagnostic {
    enabled: bool,
    attempted: bool,
    first: Option<StageCut>,
}
impl Diagnostic {
    fn result<T>(
        &mut self,
        original: Result<T, Unavailable>,
        emit: impl FnOnce(&'static [u8]) -> Result<(), Unavailable>,
    ) -> Result<T, Unavailable> {
        if self.enabled && original.is_err() && !self.attempted {
            self.attempted = true; // BEFORE output; preserve original Err on failed emission
            if let Some(cut) = self.first {
                let _ = emit(cut.label());
            }
        }
        original
    }
}

struct Catalogue<'a> {
    expected: &'a [&'a str],
    seen: [bool; 8],
}

impl<'a> Catalogue<'a> {
    fn new(expected: &'a [&'a str]) -> Result<Self, Unavailable> {
        if expected.len() > 6
            || expected
                .iter()
                .any(|name| name.is_empty() || *name == "." || *name == "..")
        {
            return Err(Unavailable);
        }
        for (index, name) in expected.iter().enumerate() {
            if expected[..index].contains(name) {
                return Err(Unavailable);
            }
        }
        Ok(Self {
            expected,
            seen: [false; 8],
        })
    }
    fn accept(&mut self, name: &[u8]) -> Result<(), Unavailable> {
        let index = if name == b"." {
            0
        } else if name == b".." {
            1
        } else {
            self.expected
                .iter()
                .position(|expected| name == expected.as_bytes())
                .map(|index| index + 2)
                .ok_or(Unavailable)?
        };
        if self.seen[index] {
            return Err(Unavailable);
        }
        self.seen[index] = true;
        Ok(())
    }
    fn finish(&self) -> Result<(), Unavailable> {
        if self.seen[..self.expected.len() + 2]
            .iter()
            .all(|value| *value)
        {
            Ok(())
        } else {
            Err(Unavailable)
        }
    }
}

pub(super) struct Stage {
    io: FileIo,
    original: [Option<Metadata>; IO_SLOTS],
    // One fixed scratch buffer before READY, not a growing directory listing.
    directory_buffer: [MaybeUninit<u8>; 8192],
    consumed: bool,
    completed: bool,
    diagnostic: Diagnostic,
    live: [LiveRole; 2],
    rollback: [LiveRole; 2],
}

impl Stage {
    pub fn reserve() -> Result<Self, Unavailable> {
        Ok(Self {
            io: FileIo::reserve()?,
            original: std::array::from_fn(|_| None),
            directory_buffer: [MaybeUninit::uninit(); 8192],
            consumed: false,
            completed: false,
            diagnostic: Diagnostic::default(),
            live: [LiveRole::Old; 2],
            rollback: [LiveRole::Old; 2],
        })
    }

    pub fn reserve_canonical() -> Self {
        Self {
            io: FileIo::reserve_canonical(),
            original: std::array::from_fn(|_| None),
            directory_buffer: [MaybeUninit::uninit(); 8192],
            consumed: false,
            completed: false,
            diagnostic: Diagnostic {
                enabled: true,
                attempted: false,
                first: None,
            },
            live: [LiveRole::Old; 2],
            rollback: [LiveRole::Old; 2],
        }
    }
    pub fn revoke(&mut self) {
        self.completed = false;
        self.consumed = true;
        self.io.revoke();
    }

    fn cut<T>(
        &mut self,
        category: StageCut,
        result: Result<T, Unavailable>,
        until: Instant,
    ) -> Result<T, Unavailable> {
        let _ = until; // the original operation's deadline is used at final emission
        if result.is_err() {
            self.io.revoke();
            self.completed = false;
            if self.diagnostic.first.is_none() {
                self.diagnostic.first = Some(category);
            }
        }
        result
    }

    pub fn permit_request(&mut self, kind: Kind) -> Result<(), Unavailable> {
        // Private admission uses one classic17-FD owner OR the complete
        // canonical original owner. Neither plan admits another acquisition.
        // Once consumed, no request may append another capture or transaction.
        // Only the separately valid normal Halt follows a completed stage.
        if self.consumed && (!self.completed || kind != Kind::Halt) {
            self.completed = false;
            self.io.revoke();
            return Err(Unavailable);
        }
        Ok(())
    }

    fn capture_shape(
        &mut self,
        slot: Slot,
        directory: bool,
        exact_mode: Option<u32>,
        until: Instant,
    ) -> Result<(), Unavailable> {
        self.io.perform(
            slot,
            || tick(until),
            |file| {
                self.original[slot as usize] = Some(file.metadata().map_err(|_| Unavailable)?);
                Ok(()) // keep the positive metadata return before the post-tick
            },
        )?;
        let original = self.original[slot as usize].as_ref().ok_or(Unavailable)?;
        if original.uid() != 0
            || original.gid() != 0
            || (directory && !original.is_dir())
            || (!directory && (!original.is_file() || original.nlink() != 1))
            || exact_mode.is_some_and(|mode| original.mode() & 0o7777 != mode)
            || (exact_mode.is_none() && original.mode() & 0o022 != 0)
        {
            return Err(Unavailable);
        }
        self.io.perform(
            slot,
            || tick(until),
            |file| {
                let mut buffer = [0_u8; 1];
                if flistxattr(file, &mut buffer).map_err(|_| Unavailable)? != 0 {
                    return Err(Unavailable);
                }
                Ok(())
            },
        )
    }

    fn binding(
        &mut self,
        parent: Slot,
        slot: Slot,
        name: &'static str,
        directory: bool,
        until: Instant,
    ) -> Result<(), Unavailable> {
        let original = self.original[slot as usize].as_ref().ok_or(Unavailable)?;
        self.io.perform(
            slot,
            || tick(until),
            |file| {
                let held = file.metadata().map_err(|_| Unavailable)?;
                if !(if directory {
                    same_directory(original, &held) && original.gid() == held.gid()
                } else {
                    same_member(original, &held) && original.gid() == held.gid()
                }) {
                    return Err(Unavailable);
                }
                Ok(())
            },
        )?;
        self.io.perform(
            parent,
            || tick(until),
            |file| {
                let named =
                    fstatat(file, name, AtFlags::AT_SYMLINK_NOFOLLOW).map_err(|_| Unavailable)?;
                if original.dev() != named.st_dev
                    || original.ino() != named.st_ino
                    || original.mode() != named.st_mode
                    || original.uid() != named.st_uid
                    || original.gid() != named.st_gid
                    || (!directory
                        && (original.nlink()
                            != crate::file_link_count::link_count_u64(named.st_nlink)
                            || original.len() != named.st_size as u64
                            || original.mtime() != named.st_mtime
                            || original.mtime_nsec() != named.st_mtime_nsec
                            || original.ctime() != named.st_ctime
                            || original.ctime_nsec() != named.st_ctime_nsec))
                {
                    return Err(Unavailable);
                }
                Ok(())
            },
        )?;
        self.io.perform(
            slot,
            || tick(until),
            |file| {
                let mut buffer = [0_u8; 1];
                if flistxattr(file, &mut buffer).map_err(|_| Unavailable)? != 0 {
                    return Err(Unavailable);
                }
                Ok(())
            },
        )
    }

    fn hierarchy(&mut self, until: Instant) -> Result<(), Unavailable> {
        if let Some(original) = self.original[Slot::Root as usize].as_ref() {
            self.io.perform(
                Slot::Root,
                || tick(until),
                |file| {
                    if !same_directory(original, &file.metadata().map_err(|_| Unavailable)?) {
                        return Err(Unavailable);
                    }
                    Ok(())
                },
            )?;
            self.io.perform(
                Slot::Root,
                || tick(until),
                |_| {
                    let current = std::fs::symlink_metadata("/").map_err(|_| Unavailable)?;
                    if !same_directory(original, &current) || original.gid() != current.gid() {
                        return Err(Unavailable);
                    }
                    Ok(())
                },
            )?;
            self.io.perform(
                Slot::Root,
                || tick(until),
                |file| {
                    let mut buffer = [0_u8; 1];
                    if flistxattr(file, &mut buffer).map_err(|_| Unavailable)? != 0 {
                        return Err(Unavailable);
                    }
                    Ok(())
                },
            )?;
        }
        for (parent, slot, name) in [
            (Slot::Root, Slot::Run, "run"),
            (Slot::Run, Slot::Epoch, "omavless-t4-actor-development"),
            (Slot::Epoch, Slot::Transaction, TRANSACTION),
            (Slot::Transaction, Slot::Config, "config"),
            (Slot::Transaction, Slot::State, "state"),
            (Slot::State, Slot::StageDirectory, PENDING_DIRECTORY),
        ] {
            if self.original[slot as usize].is_some() {
                self.binding(parent, slot, name, true, until)?;
            }
        }
        Ok(())
    }

    fn directory(
        &mut self,
        parent: Slot,
        slot: Slot,
        name: &'static str,
        create: bool,
        held: &mut StageOwner<'_>,
        until: Instant,
    ) -> Result<(), Unavailable> {
        let result = self.directory_inner(parent, slot, name, create, held, until);
        self.cut(StageCut::Directory, result, until)
    }

    fn directory_inner(
        &mut self,
        parent: Slot,
        slot: Slot,
        name: &'static str,
        create: bool,
        held: &mut StageOwner<'_>,
        until: Instant,
    ) -> Result<(), Unavailable> {
        if create {
            let result = held.fence(until);
            self.cut(StageCut::Origin, result, until)?;
            self.hierarchy(until)?;
            self.io.perform(
                parent,
                || tick(until),
                |file| mkdirat(file, name, Mode::S_IRWXU).map_err(|_| Unavailable),
            )?;
            self.io.perform(
                parent,
                || tick(until),
                |file| file.sync_all().map_err(|_| Unavailable),
            )?;
            let result = held.fence(until);
            self.cut(StageCut::Origin, result, until)?;
            self.hierarchy(until)?;
        }
        self.io.child(
            ChildPlan {
                parent,
                slot,
                name,
                flags: OFlag::O_RDONLY | OFlag::O_DIRECTORY,
                mode: Mode::empty(),
            },
            || tick(until),
            |_| Ok(()),
        )?;
        self.capture_shape(
            slot,
            true,
            if create || matches!(slot, Slot::Epoch) {
                Some(0o700)
            } else {
                None
            },
            until,
        )?;
        self.binding(parent, slot, name, true, until)
    }

    fn write_member(
        &mut self,
        parent: Slot,
        slot: Slot,
        name: &'static str,
        bytes: &[u8],
        held: &mut StageOwner<'_>,
        until: Instant,
    ) -> Result<(), Unavailable> {
        let result = self.write_member_inner(parent, slot, name, bytes, held, until);
        self.cut(
            if matches!(slot, Slot::Intent | Slot::Terminal) {
                StageCut::Journal
            } else {
                StageCut::MemberWrite
            },
            result,
            until,
        )
    }

    fn write_member_inner(
        &mut self,
        parent: Slot,
        slot: Slot,
        name: &'static str,
        bytes: &[u8],
        held: &mut StageOwner<'_>,
        until: Instant,
    ) -> Result<(), Unavailable> {
        if bytes.is_empty() {
            return Err(Unavailable);
        }
        let result = held.fence(until);
        self.cut(StageCut::Origin, result, until)?;
        self.hierarchy(until)?;
        self.io.child(
            ChildPlan {
                parent,
                slot,
                name,
                flags: OFlag::O_RDWR | OFlag::O_NONBLOCK | OFlag::O_CREAT | OFlag::O_EXCL,
                mode: Mode::S_IRUSR | Mode::S_IWUSR,
            },
            || tick(until),
            |_| Ok(()),
        )?;
        self.capture_shape(slot, false, Some(0o600), until)?;
        let mut done = 0;
        while done < bytes.len() {
            self.io.perform(
                slot,
                || tick(until),
                |mut file| {
                    let written = file.write(&bytes[done..]).map_err(|_| Unavailable)?;
                    if written == 0 || written > bytes.len() - done {
                        return Err(Unavailable);
                    }
                    done += written;
                    Ok(())
                },
            )?;
        }
        self.io.perform(
            slot,
            || tick(until),
            |file| file.sync_all().map_err(|_| Unavailable),
        )?;
        self.capture_shape(slot, false, Some(0o600), until)?;
        if self.original[slot as usize]
            .as_ref()
            .ok_or(Unavailable)?
            .len()
            != bytes.len() as u64
        {
            return Err(Unavailable);
        }
        self.io.perform(
            parent,
            || tick(until),
            |file| file.sync_all().map_err(|_| Unavailable),
        )?;
        self.verify_member(parent, slot, name, bytes, until)?;
        let result = held.fence(until);
        self.cut(StageCut::Origin, result, until)
    }

    fn verify_member(
        &mut self,
        parent: Slot,
        slot: Slot,
        name: &'static str,
        expected: &[u8],
        until: Instant,
    ) -> Result<(), Unavailable> {
        let result = self.verify_member_inner(parent, slot, name, expected, until);
        self.cut(StageCut::MemberVerify, result, until)
    }

    fn verify_member_inner(
        &mut self,
        parent: Slot,
        slot: Slot,
        name: &'static str,
        expected: &[u8],
        until: Instant,
    ) -> Result<(), Unavailable> {
        self.binding(parent, slot, name, false, until)?;
        self.verify_bytes(slot, expected, until)?;
        self.binding(parent, slot, name, false, until)
    }

    fn verify_bytes(
        &mut self,
        slot: Slot,
        expected: &[u8],
        until: Instant,
    ) -> Result<(), Unavailable> {
        let mut offset = 0;
        let mut digest = Sha256::new();
        loop {
            let mut buffer = [0; 4096];
            let mut read = 0;
            self.io.perform(
                slot,
                || tick(until),
                |file| {
                    let remaining = expected
                        .len()
                        .checked_add(1)
                        .and_then(|n| n.checked_sub(offset))
                        .ok_or(Unavailable)?;
                    if remaining == 0 {
                        return Err(Unavailable);
                    }
                    read = file
                        .read_at(
                            &mut buffer[..remaining.min(4096)],
                            u64::try_from(offset).map_err(|_| Unavailable)?,
                        )
                        .map_err(|_| Unavailable)?;
                    if read > remaining.min(4096) {
                        return Err(Unavailable);
                    }
                    Ok(())
                },
            )?;
            if read == 0 {
                break;
            }
            offset = offset.checked_add(read).ok_or(Unavailable)?;
            if offset > expected.len() {
                return Err(Unavailable);
            }
            digest.update(&buffer[..read]);
        }
        if offset != expected.len() || digest.finalize()[..] != Sha256::digest(expected)[..] {
            return Err(Unavailable);
        }
        Ok(())
    }

    fn verify_unlinked_old(
        &mut self,
        slot: Slot,
        expected: &[u8],
        until: Instant,
    ) -> Result<(), Unavailable> {
        for read_bytes in [true, false] {
            let original = self.original[slot as usize].as_ref().ok_or(Unavailable)?;
            if original.nlink() != 0 {
                return Err(Unavailable);
            }
            self.io.perform(
                slot,
                || tick(until),
                |file| {
                    let current = file.metadata().map_err(|_| Unavailable)?;
                    if !same_member(original, &current) || original.gid() != current.gid() {
                        return Err(Unavailable);
                    }
                    let mut xattrs = [0; 1];
                    if flistxattr(file, &mut xattrs).map_err(|_| Unavailable)? != 0 {
                        return Err(Unavailable);
                    }
                    Ok(())
                },
            )?;
            if read_bytes {
                self.verify_bytes(slot, expected, until)?;
            }
        }
        Ok(())
    }

    fn commit_sources(
        &mut self,
        members: [&[u8]; 4],
        intent: &[u8],
        until: Instant,
    ) -> Result<LivePairClass, Unavailable> {
        self.hierarchy(until)?;
        for (index, name) in MEMBERS.into_iter().enumerate() {
            self.verify_member(
                Slot::StageDirectory,
                STAGED[index],
                name,
                members[index],
                until,
            )?;
        }
        self.verify_member(
            Slot::StageDirectory,
            Slot::StageReady,
            READY_MEMBER,
            &ready_bytes(members),
            until,
        )?;
        self.verify_member(Slot::State, Slot::Intent, INTENT, intent, until)?;
        let mut config_names = [""; 4];
        let mut count = 2;
        config_names[0] = LIVE[0].1;
        config_names[1] = LIVE[1].1;
        let mut current_is_new = [false; 2];
        for index in 0..2 {
            let (old, live_name) = LIVE[index];
            let (new, temporary_name) = REPLACEMENTS[index];
            match self.live[index] {
                LiveRole::Old => {
                    self.verify_member(Slot::Config, old, live_name, members[index], until)?
                }
                LiveRole::ReplacementReady => {
                    self.verify_member(Slot::Config, old, live_name, members[index], until)?;
                    self.verify_member(
                        Slot::Config,
                        new,
                        temporary_name,
                        members[index + 2],
                        until,
                    )?;
                    config_names[count] = temporary_name;
                    count += 1;
                }
                LiveRole::Renamed => {
                    self.verify_unlinked_old(old, members[index], until)?;
                    self.verify_member(Slot::Config, new, live_name, members[index + 2], until)?;
                    current_is_new[index] = true;
                }
            }
        }
        self.catalogue(Slot::Config, &config_names[..count], until)?;
        self.catalogue(
            Slot::StageDirectory,
            &[MEMBERS[0], MEMBERS[1], MEMBERS[2], MEMBERS[3], READY_MEMBER],
            until,
        )?;
        self.catalogue(Slot::State, &[PENDING_DIRECTORY, INTENT], until)?;
        self.catalogue(Slot::Transaction, &["config", "state"], until)?;
        self.catalogue(
            Slot::Epoch,
            &[
                EPOCH_MEMBERS[0],
                EPOCH_MEMBERS[1],
                EPOCH_MEMBERS[2],
                EPOCH_MEMBERS[3],
                EPOCH_MEMBERS[4],
                TRANSACTION,
            ],
            until,
        )?;
        let actual = [
            members[usize::from(current_is_new[0]) * 2],
            members[1 + usize::from(current_is_new[1]) * 2],
        ];
        // The byte comparisons are backed by the held/name-bound exact reads
        // above, not an imported detached class or invented VerifiedLivePair.
        Ok(class_from_matches(
            actual[0] == members[0],
            actual[1] == members[1],
            actual[0] == members[2],
            actual[1] == members[3],
        ))
    }

    fn advance_own_rename(&mut self, index: usize, until: Instant) -> Result<(), Unavailable> {
        if self.live[index] != LiveRole::Renamed {
            return Err(Unavailable);
        }
        for (slot, links) in [(LIVE[index].0, 0), (REPLACEMENTS[index].0, 1)] {
            self.io.perform(
                slot,
                || tick(until),
                |file| {
                    let after = file.metadata().map_err(|_| Unavailable)?;
                    let before = self.original[slot as usize].as_ref().ok_or(Unavailable)?;
                    if !same_after_own_rename(before, &after, links) {
                        return Err(Unavailable);
                    }
                    // This is the only mutation-specific advancement. It cannot
                    // run from a sweep, after Err, or for a second own rename.
                    self.original[slot as usize] = Some(after);
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    fn commit_pair(
        &mut self,
        members: [&[u8]; 4],
        intent: &[u8],
        held: &mut StageOwner<'_>,
        until: Instant,
    ) -> Result<(), Unavailable> {
        let result = (|| {
            if !held.commits() || self.live != [LiveRole::Old; 2] {
                return Err(Unavailable);
            }
            if !matches!(
                self.commit_sources(members, intent, until)?,
                LivePairClass::Old | LivePairClass::Identical
            ) {
                return Err(Unavailable);
            }
            let mixed = held.mixed();
            let operation = |operation| {
                let index = match operation {
                    CommitStep::Write(index) | CommitStep::Rename(index) => index,
                };
                if matches!(operation, CommitStep::Write(_)) {
                    if self.live[index] != LiveRole::Old {
                        return Err(Unavailable);
                    }
                    let (slot, name) = REPLACEMENTS[index];
                    self.write_member(Slot::Config, slot, name, members[index + 2], held, until)?;
                    self.live[index] = LiveRole::ReplacementReady;
                    self.commit_sources(members, intent, until)?;
                    return Ok(());
                }
                let result = held.fence(until);
                self.cut(StageCut::Origin, result, until)?;
                self.commit_sources(members, intent, until)?;
                if self.live[index] != LiveRole::ReplacementReady {
                    return Err(Unavailable);
                }
                self.io.perform(
                    Slot::Config,
                    || tick(until),
                    |directory| {
                        renameat(directory, REPLACEMENTS[index].1, directory, LIVE[index].1)
                            .map_err(|_| Unavailable)?;
                        self.live[index] = LiveRole::Renamed; // BEFORE post-tick
                        Ok(())
                    },
                )?;
                self.advance_own_rename(index, until)?;
                self.io.perform(
                    REPLACEMENTS[index].0,
                    || tick(until),
                    |file| file.sync_all().map_err(|_| Unavailable),
                )?;
                self.io.perform(
                    Slot::Config,
                    || tick(until),
                    |file| file.sync_all().map_err(|_| Unavailable),
                )?;
                self.commit_sources(members, intent, until)?;
                let result = held.fence(until);
                self.cut(StageCut::Origin, result, until)?;
                Ok(())
            };
            if mixed {
                mixed_steps(operation)?;
            } else {
                pair_steps(operation)?;
            }
            if mixed {
                if self.live != [LiveRole::Renamed, LiveRole::ReplacementReady]
                    || self.commit_sources(members, intent, until)? != LivePairClass::Mixed
                {
                    return Err(Unavailable);
                }
            } else if self.live != [LiveRole::Renamed; 2]
                || !matches!(
                    self.commit_sources(members, intent, until)?,
                    LivePairClass::New | LivePairClass::Identical
                )
            {
                return Err(Unavailable);
            }
            Ok(())
        })();
        self.cut(StageCut::MemberWrite, result, until)
    }

    fn catalogue(
        &mut self,
        slot: Slot,
        expected: &[&str],
        until: Instant,
    ) -> Result<(), Unavailable> {
        let result = self.catalogue_inner(slot, expected, until);
        self.cut(StageCut::Catalogue, result, until)
    }

    fn catalogue_inner(
        &mut self,
        slot: Slot,
        expected: &[&str],
        until: Instant,
    ) -> Result<(), Unavailable> {
        self.io.perform(
            slot,
            || tick(until),
            |file| {
                if seek(file, SeekFrom::Start(0)).map_err(|_| Unavailable)? != 0 {
                    return Err(Unavailable);
                }
                Ok(())
            },
        )?;
        self.io.perform(
            slot,
            || tick(until),
            |file| {
                let mut iterator = RawDir::new(file, &mut self.directory_buffer);
                let mut catalogue = Catalogue::new(expected)?;
                for _ in 0..expected.len() + 3 {
                    tick(until)?;
                    let entry = iterator.next();
                    tick(until)?;
                    let Some(entry) = entry else {
                        return catalogue.finish();
                    };
                    let entry = entry.map_err(|_| Unavailable)?;
                    let name = entry.file_name().to_bytes();
                    catalogue.accept(name)?;
                }
                Err(Unavailable)
            },
        )
    }

    pub fn record(
        &mut self,
        members: [&[u8]; 4],
        nonce: &[u8; 32],
        held: &mut Retained,
        until: Instant,
    ) -> Result<(), Unavailable> {
        self.record_owned(members, nonce, &mut StageOwner::Classic(held), until)
    }

    pub fn record_canonical(
        &mut self,
        members: [&[u8]; 4],
        nonce: &[u8; 32],
        held: &mut Canonical,
        until: Instant,
    ) -> Result<(), Unavailable> {
        self.record_owned(
            members,
            nonce,
            &mut StageOwner::Canonical(held, Action::Record),
            until,
        )
    }

    pub fn commit_canonical(
        &mut self,
        members: [&[u8]; 4],
        nonce: &[u8; 32],
        held: &mut Canonical,
        until: Instant,
    ) -> Result<(), Unavailable> {
        self.record_owned(
            members,
            nonce,
            &mut StageOwner::Canonical(held, Action::Commit),
            until,
        )
    }

    pub fn mixed_canonical(
        &mut self,
        members: [&[u8]; 4],
        nonce: &[u8; 32],
        held: &mut Canonical,
        until: Instant,
    ) -> Result<(), Unavailable> {
        if members[0] == members[2] || members[1] == members[3] {
            self.revoke();
            held.revoke();
            return Err(Unavailable);
        }
        self.record_owned(
            members,
            nonce,
            &mut StageOwner::Canonical(held, Action::Mixed),
            until,
        )
    }

    fn inspection_capture(
        &mut self,
        location: (Slot, Slot, &'static str),
        directory: bool,
        optional: bool,
        held: &mut StageOwner<'_>,
        until: Instant,
    ) -> Result<bool, Unavailable> {
        let (parent, slot, name) = location;
        let result = held.fence(until);
        self.cut(StageCut::Origin, result, until)?;
        self.hierarchy(until)?;
        let mut present = true;
        if optional {
            self.io.perform(
                parent,
                || tick(until),
                |file| {
                    present = match fstatat(file, name, AtFlags::AT_SYMLINK_NOFOLLOW) {
                        Ok(_) => true,
                        Err(nix::errno::Errno::ENOENT) => false,
                        Err(_) => return Err(Unavailable),
                    };
                    Ok(())
                },
            )?;
        }
        if present {
            self.io.child(
                ChildPlan {
                    parent,
                    slot,
                    name,
                    flags: OFlag::O_RDONLY
                        | OFlag::O_NONBLOCK
                        | if directory {
                            OFlag::O_DIRECTORY
                        } else {
                            OFlag::empty()
                        },
                    mode: Mode::empty(),
                },
                || tick(until),
                |_| Ok(()),
            )?;
            self.capture_shape(
                slot,
                directory,
                Some(if directory { 0o700 } else { 0o600 }),
                until,
            )?;
            self.binding(parent, slot, name, directory, until)?;
        }
        let result = held.fence(until);
        self.cut(StageCut::Origin, result, until)?;
        Ok(present)
    }

    fn inspection_digest(
        &mut self,
        slot: Slot,
        limit: usize,
        until: Instant,
    ) -> Result<[u8; 32], Unavailable> {
        if self.original[slot as usize]
            .as_ref()
            .ok_or(Unavailable)?
            .len()
            > limit as u64
        {
            return Err(Unavailable);
        }
        let mut digest = Sha256::new();
        let mut offset = 0_usize;
        loop {
            let mut buffer = [0_u8; 4096];
            let mut read = 0;
            self.io.perform(
                slot,
                || tick(until),
                |file| {
                    let remaining = limit
                        .checked_add(1)
                        .and_then(|n| n.checked_sub(offset))
                        .ok_or(Unavailable)?;
                    read = file
                        .read_at(&mut buffer[..remaining.min(4096)], offset as u64)
                        .map_err(|_| Unavailable)?;
                    Ok(())
                },
            )?;
            if read == 0 {
                break;
            }
            offset = offset.checked_add(read).ok_or(Unavailable)?;
            if offset > limit {
                return Err(Unavailable);
            }
            digest.update(&buffer[..read]);
        }
        Ok(digest.finalize().into())
    }

    fn inspection_records(
        &mut self,
        terminal: bool,
        until: Instant,
    ) -> Result<([u8; RECORD_BYTES], Option<[u8; RECORD_BYTES]>), Unavailable> {
        let mut intent = [0; RECORD_BYTES];
        let mut final_record = [0; RECORD_BYTES];
        for (slot, bytes) in [
            (Slot::Intent, &mut intent),
            (Slot::Terminal, &mut final_record),
        ] {
            if slot as usize == Slot::Terminal as usize && !terminal {
                continue;
            }
            if self.original[slot as usize]
                .as_ref()
                .ok_or(Unavailable)?
                .len()
                != RECORD_BYTES as u64
            {
                return Err(Unavailable);
            }
            self.io.perform(
                slot,
                || tick(until),
                |file| file.read_exact_at(bytes, 0).map_err(|_| Unavailable),
            )?;
        }
        Ok((intent, terminal.then_some(final_record)))
    }

    fn inspect_inner(
        &mut self,
        members: [&[u8]; 4],
        transaction: [u8; 16],
        held: &mut StageOwner<'_>,
        until: Instant,
    ) -> Result<Inspection, Unavailable> {
        tick(until)?;
        let planned = planned_stage_identity(members).map_err(|_| Unavailable)?;
        let expected_intent = DecisionRecord::intent(1, None, &planned, transaction)
            .map_err(|_| Unavailable)?
            .encode();
        held.admit(&mut self.io, until)?;
        held.fence(until)?;
        self.io.root(|| tick(until), |_| Ok(()))?;
        self.capture_shape(Slot::Root, true, None, until)?;
        held.fence(until)?;
        // Exact same originals throughout this inspection; no create flag.
        for (parent, slot, name) in [
            (Slot::Root, Slot::Run, "run"),
            (Slot::Run, Slot::Epoch, "omavless-t4-actor-development"),
            (Slot::Epoch, Slot::Transaction, TRANSACTION),
            (Slot::Transaction, Slot::Config, "config"),
            (Slot::Transaction, Slot::State, "state"),
            (Slot::State, Slot::StageDirectory, PENDING_DIRECTORY),
        ] {
            // /run is trusted non-writable rather than a fresh0700 directory.
            if slot as usize == Slot::Run as usize {
                held.fence(until)?;
                self.directory(parent, slot, name, false, held, until)?;
                held.fence(until)?;
            } else {
                self.inspection_capture((parent, slot, name), true, false, held, until)?;
            }
        }
        for (slot, name) in LIVE {
            self.inspection_capture((Slot::Config, slot, name), false, false, held, until)?;
        }
        for (index, name) in MEMBERS.into_iter().enumerate() {
            self.inspection_capture(
                (Slot::StageDirectory, STAGED[index], name),
                false,
                false,
                held,
                until,
            )?;
        }
        self.inspection_capture(
            (Slot::StageDirectory, Slot::StageReady, READY_MEMBER),
            false,
            false,
            held,
            until,
        )?;
        self.inspection_capture(
            (Slot::State, Slot::Intent, INTENT),
            false,
            false,
            held,
            until,
        )?;
        let terminal = self.inspection_capture(
            (Slot::State, Slot::Terminal, TERMINAL),
            false,
            true,
            held,
            until,
        )?;
        let mut temporary = [false; 2];
        for (index, (slot, name)) in REPLACEMENTS.into_iter().enumerate() {
            temporary[index] =
                self.inspection_capture((Slot::Config, slot, name), false, true, held, until)?;
        }
        let mut inspection = None;
        // Two complete same-original passes. Optional absence is checked again
        // by the exact directory sets, not inferred from an earlier ENOENT.
        for pass in 0..2 {
            self.hierarchy(until)?;
            for (index, name) in MEMBERS.into_iter().enumerate() {
                self.verify_member(
                    Slot::StageDirectory,
                    STAGED[index],
                    name,
                    members[index],
                    until,
                )?;
            }
            self.verify_member(
                Slot::StageDirectory,
                Slot::StageReady,
                READY_MEMBER,
                &ready_bytes(members),
                until,
            )?;
            self.verify_member(Slot::State, Slot::Intent, INTENT, &expected_intent, until)?;
            let (intent, final_record) = self.inspection_records(terminal, until)?;
            let chain =
                DecisionChain::decode(&intent, final_record.as_ref().map(|bytes| bytes.as_slice()))
                    .map_err(|_| Unavailable)?;
            if let Some(bytes) = &final_record {
                self.verify_member(Slot::State, Slot::Terminal, TERMINAL, bytes, until)?;
            }
            let mut actual = [[0; 32]; 2];
            let mut names = [LIVE[0].1, LIVE[1].1, "", ""];
            let mut count = 2;
            for index in 0..2 {
                self.binding(Slot::Config, LIVE[index].0, LIVE[index].1, false, until)?;
                actual[index] = self.inspection_digest(
                    LIVE[index].0,
                    members[index].len().max(members[index + 2].len()),
                    until,
                )?;
                self.binding(Slot::Config, LIVE[index].0, LIVE[index].1, false, until)?;
                if temporary[index] {
                    self.verify_member(
                        Slot::Config,
                        REPLACEMENTS[index].0,
                        REPLACEMENTS[index].1,
                        members[index + 2],
                        until,
                    )?;
                    names[count] = REPLACEMENTS[index].1;
                    count += 1;
                }
            }
            let class = class_from_matches(
                actual[0] == <[u8; 32]>::from(Sha256::digest(members[0])),
                actual[1] == <[u8; 32]>::from(Sha256::digest(members[1])),
                actual[0] == <[u8; 32]>::from(Sha256::digest(members[2])),
                actual[1] == <[u8; 32]>::from(Sha256::digest(members[3])),
            );
            let current = Inspection {
                review: chain.active().review_inspection(1, None, &planned, class),
                class,
                phase: chain.active().phase(),
            };
            if pass != 0 && Some(current) != inspection {
                return Err(Unavailable);
            }
            inspection = Some(current);
            self.catalogue(Slot::Config, &names[..count], until)?;
            self.catalogue(
                Slot::StageDirectory,
                &[MEMBERS[0], MEMBERS[1], MEMBERS[2], MEMBERS[3], READY_MEMBER],
                until,
            )?;
            self.catalogue(
                Slot::State,
                if terminal {
                    &[PENDING_DIRECTORY, INTENT, TERMINAL]
                } else {
                    &[PENDING_DIRECTORY, INTENT]
                },
                until,
            )?;
            self.catalogue(Slot::Transaction, &["config", "state"], until)?;
            self.catalogue(
                Slot::Epoch,
                &[
                    EPOCH_MEMBERS[0],
                    EPOCH_MEMBERS[1],
                    EPOCH_MEMBERS[2],
                    EPOCH_MEMBERS[3],
                    EPOCH_MEMBERS[4],
                    TRANSACTION,
                ],
                until,
            )?;
        }
        let inspection = inspection.ok_or(Unavailable)?;
        if held.rolls_back() {
            if terminal || !inspection.mixed_intent_candidate() {
                return Err(Unavailable);
            }
            // The returned observation is NOT an effect capability. Only this
            // still-active original operation can consume its own held proof.
            self.rollback_pair(members, &expected_intent, temporary, held, until)?;
        }
        self.hierarchy(until)?;
        let result = held.final_fence(until);
        self.cut(StageCut::FinalOwner, result, until)?;
        Ok(inspection)
    }

    // Selected fixed writer orientation: current store NEW, template OLD.
    // Every source and optional NEW original remains checked after each own
    // effect. No rollback-target/path/class is supplied by the supervisor.
    fn rollback_sources(
        &mut self,
        members: [&[u8]; 4],
        intent: &[u8],
        temporary: [bool; 2],
        terminal: Option<&[u8; RECORD_BYTES]>,
        until: Instant,
    ) -> Result<(), Unavailable> {
        self.hierarchy(until)?;
        for (index, name) in MEMBERS.into_iter().enumerate() {
            self.verify_member(
                Slot::StageDirectory,
                STAGED[index],
                name,
                members[index],
                until,
            )?;
        }
        self.verify_member(
            Slot::StageDirectory,
            Slot::StageReady,
            READY_MEMBER,
            &ready_bytes(members),
            until,
        )?;
        self.verify_member(Slot::State, Slot::Intent, INTENT, intent, until)?;
        let original_live = [members[2], members[1]];
        let mut names = [""; 6];
        names[..2].copy_from_slice(&[LIVE[0].1, LIVE[1].1]);
        let mut count = 2;
        for index in 0..2 {
            match self.rollback[index] {
                LiveRole::Old | LiveRole::ReplacementReady => {
                    self.verify_member(
                        Slot::Config,
                        LIVE[index].0,
                        LIVE[index].1,
                        original_live[index],
                        until,
                    )?;
                    if self.rollback[index] == LiveRole::ReplacementReady {
                        self.verify_member(
                            Slot::Config,
                            ROLLBACKS[index].0,
                            ROLLBACKS[index].1,
                            members[index],
                            until,
                        )?;
                        names[count] = ROLLBACKS[index].1;
                        count += 1;
                    }
                }
                LiveRole::Renamed => {
                    self.verify_unlinked_old(LIVE[index].0, original_live[index], until)?;
                    self.verify_member(
                        Slot::Config,
                        ROLLBACKS[index].0,
                        LIVE[index].1,
                        members[index],
                        until,
                    )?;
                }
            }
            if temporary[index] {
                self.verify_member(
                    Slot::Config,
                    REPLACEMENTS[index].0,
                    REPLACEMENTS[index].1,
                    members[index + 2],
                    until,
                )?;
                names[count] = REPLACEMENTS[index].1;
                count += 1;
            }
        }
        self.catalogue(Slot::Config, &names[..count], until)?;
        self.catalogue(
            Slot::StageDirectory,
            &[MEMBERS[0], MEMBERS[1], MEMBERS[2], MEMBERS[3], READY_MEMBER],
            until,
        )?;
        let (actual, final_record) = self.inspection_records(terminal.is_some(), until)?;
        if actual.as_slice() != intent || final_record.as_ref() != terminal {
            return Err(Unavailable);
        }
        let chain =
            DecisionChain::decode(&actual, final_record.as_ref().map(|bytes| bytes.as_slice()))
                .map_err(|_| Unavailable)?;
        if let Some(bytes) = terminal {
            self.verify_member(Slot::State, Slot::Terminal, TERMINAL, bytes, until)?;
            if self.rollback != [LiveRole::Renamed; 2]
                || chain.active().phase() != DecisionPhase::Aborted
                || chain.active().review_inspection(
                    1,
                    None,
                    &planned_stage_identity(members).map_err(|_| Unavailable)?,
                    LivePairClass::Old,
                ) != RecoveryReview::VerifyAbortedCandidate
            {
                return Err(Unavailable);
            }
        }
        self.catalogue(
            Slot::State,
            if terminal.is_some() {
                &[PENDING_DIRECTORY, INTENT, TERMINAL]
            } else {
                &[PENDING_DIRECTORY, INTENT]
            },
            until,
        )?;
        self.catalogue(Slot::Transaction, &["config", "state"], until)?;
        self.catalogue(
            Slot::Epoch,
            &[
                EPOCH_MEMBERS[0],
                EPOCH_MEMBERS[1],
                EPOCH_MEMBERS[2],
                EPOCH_MEMBERS[3],
                EPOCH_MEMBERS[4],
                TRANSACTION,
            ],
            until,
        )
    }

    fn rollback_pair(
        &mut self,
        members: [&[u8]; 4],
        intent: &[u8],
        temporary: [bool; 2],
        held: &mut StageOwner<'_>,
        until: Instant,
    ) -> Result<(), Unavailable> {
        let result = (|| {
            if !held.rolls_back() || self.rollback != [LiveRole::Old; 2] {
                return Err(Unavailable);
            }
            // Refuse even another MIXED orientation before any effect.
            self.rollback_sources(members, intent, temporary, None, until)?;
            let mut terminal_written = None;
            rollback_steps(|step| {
                if step == RollbackStep::Terminal {
                    if self.rollback != [LiveRole::Renamed; 2] {
                        return Err(Unavailable);
                    }
                    self.rollback_sources(members, intent, temporary, None, until)?;
                    let terminal = DecisionRecord::decode(intent)
                        .map_err(|_| Unavailable)?
                        .terminal(TerminalChoice::Abort)
                        .map_err(|_| Unavailable)?
                        .encode();
                    self.write_member(
                        Slot::State,
                        Slot::Terminal,
                        TERMINAL,
                        &terminal,
                        held,
                        until,
                    )?;
                    terminal_written = Some(terminal); // reported original already in its ledger
                    return self.rollback_sources(
                        members,
                        intent,
                        temporary,
                        terminal_written.as_ref(),
                        until,
                    );
                }
                let RollbackStep::Pair(operation) = step else {
                    return Err(Unavailable);
                };
                let index = match operation {
                    CommitStep::Write(index) | CommitStep::Rename(index) => index,
                };
                self.rollback_sources(members, intent, temporary, None, until)?;
                if matches!(operation, CommitStep::Write(_)) {
                    if self.rollback[index] != LiveRole::Old {
                        return Err(Unavailable);
                    }
                    self.write_member(
                        Slot::Config,
                        ROLLBACKS[index].0,
                        ROLLBACKS[index].1,
                        members[index],
                        held,
                        until,
                    )?;
                    self.rollback[index] = LiveRole::ReplacementReady;
                } else {
                    let result = held.fence(until);
                    self.cut(StageCut::Origin, result, until)?;
                    self.rollback_sources(members, intent, temporary, None, until)?;
                    if self.rollback[index] != LiveRole::ReplacementReady {
                        return Err(Unavailable);
                    }
                    self.rollback_rename(index, until)?;
                    self.rollback_sources(members, intent, temporary, None, until)?;
                    let result = held.fence(until);
                    self.cut(StageCut::Origin, result, until)?;
                }
                self.rollback_sources(members, intent, temporary, None, until)
            })?;
            if self.rollback != [LiveRole::Renamed; 2] {
                return Err(Unavailable);
            }
            self.rollback_sources(
                members,
                intent,
                temporary,
                Some(terminal_written.as_ref().ok_or(Unavailable)?),
                until,
            )
        })();
        self.cut(StageCut::MemberWrite, result, until)
    }

    fn rollback_rename(&mut self, index: usize, until: Instant) -> Result<(), Unavailable> {
        let result = (|| {
            if self.rollback.get(index) != Some(&LiveRole::ReplacementReady) {
                return Err(Unavailable);
            }
            self.io.perform(
                Slot::Config,
                || tick(until),
                |directory| {
                    renameat(directory, ROLLBACKS[index].1, directory, LIVE[index].1)
                        .map_err(|_| Unavailable)?;
                    self.rollback[index] = LiveRole::Renamed; // BEFORE post-return gate
                    Ok(())
                },
            )?;
            for (slot, links) in [(LIVE[index].0, 0), (ROLLBACKS[index].0, 1)] {
                self.io.perform(
                    slot,
                    || tick(until),
                    |file| {
                        let after = file.metadata().map_err(|_| Unavailable)?;
                        let before = self.original[slot as usize].as_ref().ok_or(Unavailable)?;
                        if !same_after_own_rename(before, &after, links) {
                            return Err(Unavailable);
                        }
                        self.original[slot as usize] = Some(after);
                        Ok(())
                    },
                )?;
            }
            for slot in [ROLLBACKS[index].0, Slot::Config] {
                self.io.perform(
                    slot,
                    || tick(until),
                    |file| file.sync_all().map_err(|_| Unavailable),
                )?;
            }
            Ok(())
        })();
        self.cut(StageCut::MemberWrite, result, until)
    }

    pub fn rollback_canonical(
        &mut self,
        members: [&[u8]; 4],
        transaction: [u8; 16],
        held: &mut Canonical,
        until: Instant,
    ) -> Result<(), Unavailable> {
        if self.consumed || !self.diagnostic.enabled {
            self.revoke();
            held.revoke();
            return Err(Unavailable);
        }
        self.consumed = true; // before capture or any effect
        let mut original = StageOwner::Canonical(held, Action::Rollback);
        let result = self
            .inspect_inner(members, transaction, &mut original, until)
            .map(|_| ());
        if result.is_err() {
            self.revoke();
            original.revoke();
        } else {
            self.completed = true;
        }
        self.diagnostic
            .result(result, |label| emit_actor(label, until))
    }

    pub fn inspect_canonical(
        &mut self,
        members: [&[u8]; 4],
        transaction: [u8; 16],
        held: &mut Canonical,
        until: Instant,
    ) -> Result<Inspection, Unavailable> {
        if self.consumed || !self.diagnostic.enabled {
            self.revoke();
            held.revoke();
            return Err(Unavailable);
        }
        self.consumed = true;
        let mut original = StageOwner::Canonical(held, Action::Inspect);
        let result = self.inspect_inner(members, transaction, &mut original, until);
        if result.is_err() {
            self.revoke();
            original.revoke();
        } else {
            self.completed = true;
        }
        self.diagnostic
            .result(result, |label| emit_actor(label, until))
    }

    fn record_owned(
        &mut self,
        members: [&[u8]; 4],
        nonce: &[u8; 32],
        held: &mut StageOwner<'_>,
        until: Instant,
    ) -> Result<(), Unavailable> {
        if self.consumed || held.canonical() != self.diagnostic.enabled {
            self.revoke();
            held.revoke();
            return Err(Unavailable);
        }
        self.consumed = true; // before admission, manager checks, or any effect
        let result = self.record_inner(members, nonce, held, until);
        if result.is_err() {
            self.io.revoke();
            held.revoke();
        } else {
            self.completed = true;
        }
        // Both original owners are sealed before this one diagnostic attempt.
        self.diagnostic
            .result(result, |label| emit_actor(label, until))
    }

    fn record_inner(
        &mut self,
        members: [&[u8]; 4],
        nonce: &[u8; 32],
        held: &mut StageOwner<'_>,
        until: Instant,
    ) -> Result<(), Unavailable> {
        tick(until)?;
        let planned = planned_stage_identity(members).map_err(|_| Unavailable)?;
        let ready = ready_bytes(members);
        let transaction_id: [u8; 16] = Sha256::digest(nonce)[..16]
            .try_into()
            .map_err(|_| Unavailable)?;
        // These are developer-fixture bindings, never a product owner/lease.
        let intent = DecisionRecord::intent(1, None, &planned, transaction_id)
            .map_err(|_| Unavailable)?
            .encode();
        let terminal = DecisionRecord::decode(&intent)
            .map_err(|_| Unavailable)?
            .terminal(if held.commits() {
                TerminalChoice::Commit
            } else {
                TerminalChoice::Abort
            })
            .map_err(|_| Unavailable)?
            .encode();
        tick(until)?;
        let result = held.admit(&mut self.io, until);
        self.cut(StageCut::Admission, result, until)?;
        self.io.root(|| tick(until), |_| Ok(()))?;
        self.capture_shape(Slot::Root, true, None, until)?;
        self.directory(Slot::Root, Slot::Run, "run", false, held, until)?;
        self.directory(
            Slot::Run,
            Slot::Epoch,
            "omavless-t4-actor-development",
            false,
            held,
            until,
        )?;
        self.catalogue(Slot::Epoch, &EPOCH_MEMBERS, until)?;
        emit_actor(SUCCESS_PHASES[1], until)?;
        self.directory(
            Slot::Epoch,
            Slot::Transaction,
            TRANSACTION,
            true,
            held,
            until,
        )?;
        self.directory(Slot::Transaction, Slot::Config, "config", true, held, until)?;
        self.directory(Slot::Transaction, Slot::State, "state", true, held, until)?;
        for (index, (slot, name)) in LIVE.into_iter().enumerate() {
            self.write_member(Slot::Config, slot, name, members[index], held, until)?;
        }
        self.directory(
            Slot::State,
            Slot::StageDirectory,
            PENDING_DIRECTORY,
            true,
            held,
            until,
        )?;
        for (index, name) in MEMBERS.into_iter().enumerate() {
            self.write_member(
                Slot::StageDirectory,
                STAGED[index],
                name,
                members[index],
                held,
                until,
            )?;
        }
        self.write_member(
            Slot::StageDirectory,
            Slot::StageReady,
            READY_MEMBER,
            &ready,
            held,
            until,
        )?;
        self.catalogue(
            Slot::StageDirectory,
            &[MEMBERS[0], MEMBERS[1], MEMBERS[2], MEMBERS[3], READY_MEMBER],
            until,
        )?;
        emit_actor(SUCCESS_PHASES[2], until)?;
        self.write_member(Slot::State, Slot::Intent, INTENT, &intent, held, until)?;
        emit_actor(SUCCESS_PHASES[3], until)?;
        if held.commits() {
            self.commit_pair(members, &intent, held, until)?;
        }
        if !held.mixed() {
            self.write_member(
                Slot::State,
                Slot::Terminal,
                TERMINAL,
                &terminal,
                held,
                until,
            )?;
            emit_actor(SUCCESS_PHASES[4], until)?;
        }
        // Full positive reinspection. No terminal marker/prefix supplies success.
        for (index, name) in MEMBERS.into_iter().enumerate() {
            self.verify_member(
                Slot::StageDirectory,
                STAGED[index],
                name,
                members[index],
                until,
            )?;
        }
        self.verify_member(
            Slot::StageDirectory,
            Slot::StageReady,
            READY_MEMBER,
            &ready,
            until,
        )?;
        for (index, (slot, name)) in LIVE.into_iter().enumerate() {
            let (slot, expected) = if held.commits() && self.live[index] == LiveRole::Renamed {
                (REPLACEMENTS[index].0, members[index + 2])
            } else {
                (slot, members[index])
            };
            self.verify_member(Slot::Config, slot, name, expected, until)?;
            if held.commits() && self.live[index] == LiveRole::Renamed {
                self.verify_unlinked_old(LIVE[index].0, members[index], until)?;
            }
        }
        self.verify_member(Slot::State, Slot::Intent, INTENT, &intent, until)?;
        if !held.mixed() {
            self.verify_member(Slot::State, Slot::Terminal, TERMINAL, &terminal, until)?;
        }
        let chain =
            DecisionChain::decode(&intent, if held.mixed() { None } else { Some(&terminal) })
                .map_err(|_| Unavailable)?;
        if !chain.active().matches_current_bindings(1, None, &planned)
            || chain.active().phase()
                != if held.mixed() {
                    DecisionPhase::Intent
                } else if held.commits() {
                    DecisionPhase::Committed
                } else {
                    DecisionPhase::Aborted
                }
        {
            return Err(Unavailable);
        }
        if held.mixed() && self.commit_sources(members, &intent, until)? != LivePairClass::Mixed {
            return Err(Unavailable);
        }
        self.catalogue(
            Slot::StageDirectory,
            &[MEMBERS[0], MEMBERS[1], MEMBERS[2], MEMBERS[3], READY_MEMBER],
            until,
        )?;
        self.catalogue(
            Slot::Config,
            if held.mixed() {
                &[LIVE[0].1, LIVE[1].1, REPLACEMENTS[1].1]
            } else {
                &[LIVE[0].1, LIVE[1].1]
            },
            until,
        )?;
        self.catalogue(
            Slot::State,
            if held.mixed() {
                &[PENDING_DIRECTORY, INTENT]
            } else {
                &[PENDING_DIRECTORY, INTENT, TERMINAL]
            },
            until,
        )?;
        self.catalogue(Slot::Transaction, &["config", "state"], until)?;
        self.catalogue(
            Slot::Epoch,
            &[
                EPOCH_MEMBERS[0],
                EPOCH_MEMBERS[1],
                EPOCH_MEMBERS[2],
                EPOCH_MEMBERS[3],
                EPOCH_MEMBERS[4],
                TRANSACTION,
            ],
            until,
        )?;
        for (parent, slot, name) in [
            (Slot::Root, Slot::Run, "run"),
            (Slot::Run, Slot::Epoch, "omavless-t4-actor-development"),
            (Slot::Epoch, Slot::Transaction, TRANSACTION),
            (Slot::Transaction, Slot::Config, "config"),
            (Slot::Transaction, Slot::State, "state"),
            (Slot::State, Slot::StageDirectory, PENDING_DIRECTORY),
        ] {
            self.binding(parent, slot, name, true, until)?;
        }
        let result = held.final_fence(until);
        self.cut(StageCut::FinalOwner, result, until)
    }

    pub fn finish(&mut self) -> Result<(), Unavailable> {
        if self.consumed && !self.completed {
            self.io.revoke();
            return Err(Unavailable);
        }
        self.io.finish()
    }
}

#[cfg(test)]
pub(super) fn test_failure_projection(
    original: Result<(), Unavailable>,
    frames: &mut Vec<&'static [u8]>,
) -> Result<(), Unavailable> {
    let mut diagnostic = Diagnostic {
        enabled: true,
        attempted: false,
        first: Some(StageCut::Admission),
    };
    // Called after the outer operation has revoked both owners; no native IO.
    let result = diagnostic.result(original, |label| {
        frames.push(label);
        Err(Unavailable)
    });
    assert!(
        diagnostic
            .result::<()>(Err(Unavailable), |_| panic!("secondary stage error"))
            .is_err()
    );
    result
}

#[cfg(test)]
#[path = "manager_actor_stage/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "manager_actor_stage/filesystem_controls.rs"]
mod filesystem_controls;
