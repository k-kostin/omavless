// SPDX-License-Identifier: MIT
//! Developer fixture admission only. Native Restore uses NativeGate.
use super::{Canonical, FileIo, Instant, Retained, Unavailable};

pub(super) enum Action {
    Record,
    Commit,
    Inspect,
    Mixed,
    Rollback,
}

pub(super) enum StageOwner<'a> {
    Classic(&'a mut Retained),
    Canonical(&'a mut Canonical, Action),
}
impl StageOwner<'_> {
    pub(super) fn admit(&mut self, io: &mut FileIo, until: Instant) -> Result<(), Unavailable> {
        match self {
            Self::Classic(owner) => io.admit(owner, until),
            Self::Canonical(owner, action) => match action {
                Action::Record => io.admit_canonical(owner, until),
                Action::Commit => io.admit_canonical_commit(owner, until),
                Action::Inspect => io.admit_canonical_inspection(owner, until),
                Action::Mixed => io.admit_canonical_mixed(owner, until),
                Action::Rollback => io.admit_canonical_rollback(owner, until),
            },
        }
    }
    pub(super) fn fence(&mut self, until: Instant) -> Result<(), Unavailable> {
        match self {
            Self::Classic(owner) => owner.transaction_fence(until).map_err(|_| Unavailable),
            Self::Canonical(owner, _) => owner.stage_origin(until),
        }
    }
    pub(super) fn final_fence(&mut self, until: Instant) -> Result<(), Unavailable> {
        match self {
            Self::Classic(owner) => owner.transaction_fence(until).map_err(|_| Unavailable),
            Self::Canonical(owner, _) => owner.complete_stage(until),
        }
    }
    pub(super) fn revoke(&mut self) {
        match self {
            Self::Classic(_) => (),
            Self::Canonical(owner, _) => owner.revoke(),
        }
    }
    pub(super) fn canonical(&self) -> bool {
        !matches!(self, Self::Classic(_))
    }
    pub(super) fn commits(&self) -> bool {
        matches!(self, Self::Canonical(_, Action::Commit | Action::Mixed))
    }
    pub(super) fn mixed(&self) -> bool {
        matches!(self, Self::Canonical(_, Action::Mixed))
    }
    pub(super) fn rolls_back(&self) -> bool {
        matches!(self, Self::Canonical(_, Action::Rollback))
    }
}
