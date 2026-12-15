// SPDX-License-Identifier: MIT
//! Shared retained file operations for native Restore and developer fixtures.
//! Only the native engine receives product session and recovery gates.
//! All lower reported Files remain in the original actor's pre-reserved ledger.
//! No existing unsafe top-level stager/journal helper, error cleanup or retry.

use super::retained_io::{ChildPlan, FileIo, IO_SLOTS, Slot};
use super::{Unavailable, tick};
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

const REPLACEMENT_SLOTS: [Slot; 2] = [Slot::ReplacementStore, Slot::ReplacementTemplate];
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
const INTENT: &str = "restore-decision.intent";
const TERMINAL: &str = "restore-decision.terminal";
#[cfg(feature = "t4-manager-actor-service")]
include!("manager_actor_stage/fixture.rs");
#[derive(Clone, Copy, PartialEq, Eq)]
enum LiveRole {
    Old,
    ReplacementReady,
    Renamed,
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

pub(crate) struct Stage {
    io: FileIo,
    original: [Option<Metadata>; IO_SLOTS],
    // One fixed scratch buffer before READY, not a growing directory listing.
    directory_buffer: [MaybeUninit<u8>; 8192],
    #[cfg(feature = "t4-manager-actor-service")]
    consumed: bool,
    #[cfg(feature = "t4-manager-actor-service")]
    completed: bool,
    #[cfg(feature = "t4-manager-actor-service")]
    diagnostic: Diagnostic,
    live: [LiveRole; 2],
    #[cfg(feature = "t4-manager-actor-service")]
    rollback: [LiveRole; 2],
}

impl Stage {
    pub fn reserve_canonical() -> Self {
        Self {
            io: FileIo::reserve_canonical(),
            original: std::array::from_fn(|_| None),
            directory_buffer: [MaybeUninit::uninit(); 8192],
            #[cfg(feature = "t4-manager-actor-service")]
            consumed: false,
            #[cfg(feature = "t4-manager-actor-service")]
            completed: false,
            #[cfg(feature = "t4-manager-actor-service")]
            diagnostic: Diagnostic {
                enabled: true,
                attempted: false,
                first: None,
            },
            live: [LiveRole::Old; 2],
            #[cfg(feature = "t4-manager-actor-service")]
            rollback: [LiveRole::Old; 2],
        }
    }
    pub fn revoke(&mut self) {
        #[cfg(feature = "t4-manager-actor-service")]
        {
            self.completed = false;
            self.consumed = true;
        }
        self.io.revoke();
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

    fn verify_member(
        &mut self,
        parent: Slot,
        slot: Slot,
        name: &'static str,
        expected: &[u8],
        until: Instant,
    ) -> Result<(), Unavailable> {
        let result = self.verify_member_inner(parent, slot, name, expected, until);
        #[cfg(feature = "t4-manager-actor-service")]
        {
            self.cut(StageCut::MemberVerify, result, until)
        }
        #[cfg(not(feature = "t4-manager-actor-service"))]
        result.inspect_err(|_| self.io.revoke())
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

    fn advance_own_rename(&mut self, index: usize, until: Instant) -> Result<(), Unavailable> {
        if self.live[index] != LiveRole::Renamed {
            return Err(Unavailable);
        }
        for (slot, links) in [(LIVE[index].0, 0), (REPLACEMENT_SLOTS[index], 1)] {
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
}
