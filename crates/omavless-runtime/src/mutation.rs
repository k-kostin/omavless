// SPDX-License-Identifier: MIT

//! Bounded mutation serialization primitives for the future R5 owner.
//!
//! This module stores only scheduling metadata, a fixed digest, and stable
//! public outcomes. It never stores request bodies, credentials, profile IDs,
//! or method-specific payloads and performs no VPN lifecycle operation.

use omavless_control_protocol::{MAX_ID_LENGTH, MAX_REVISION, StableErrorCode};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

// Separate bounded capacity: a controller wait never occupies the ordinary
// lifecycle slot, and uncertain receipts never evict into resend eligibility.
const EXTERNAL_CLOSE_LIMIT: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExternalCloseOutcome {
    Closed,
    Missing,
    Changed,
    Unsupported,
    Unknown,
    RefusedBeforeWrite,
    MissingAttestation,
}

impl From<crate::conditional_close_candidate::Outcome> for ExternalCloseOutcome {
    fn from(value: crate::conditional_close_candidate::Outcome) -> Self {
        use crate::conditional_close_candidate::Outcome;
        match value {
            Outcome::Closed => Self::Closed,
            Outcome::Missing => Self::Missing,
            Outcome::Changed => Self::Changed,
            Outcome::Unsupported => Self::Unsupported,
            Outcome::Unknown => Self::Unknown,
            Outcome::RefusedBeforeWrite => Self::RefusedBeforeWrite,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExternalCloseReceipt {
    pub(crate) outcome: ExternalCloseOutcome,
    pub(crate) revision: u64,
}

#[derive(Clone)]
pub(crate) struct ExternalCloseToken(Arc<()>);

pub(crate) enum ExternalCloseAdmission {
    Reserved(ExternalCloseToken),
    Replay(ExternalCloseReceipt),
}

#[cfg(feature = "product-image-witness")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExternalSetMember {
    Closed,
    Missing,
    Changed,
    Unsupported,
    Unknown,
    NotAttempted,
}
#[cfg(feature = "product-image-witness")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExternalSetReceipt {
    pub(crate) members: Vec<ExternalSetMember>,
    pub(crate) revision: u64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExternalFamily {
    Single,
    #[cfg(feature = "product-image-witness")]
    Set(usize),
}
#[derive(Clone)]
enum ExternalReceipt {
    Single(ExternalCloseReceipt),
    #[cfg(feature = "product-image-witness")]
    Set(ExternalSetReceipt),
}
enum ExternalAdmission {
    Reserved(ExternalCloseToken),
    Replay(ExternalReceipt),
}
#[cfg(feature = "product-image-witness")]
pub(crate) enum ExternalSetAdmission {
    Reserved(ExternalCloseToken),
    Replay(ExternalSetReceipt),
}

struct ExternalCloseEntry {
    operation_id: OperationId,
    digest: MutationDigest,
    token: ExternalCloseToken,
    base_revision: u64,
    receipt: Option<ExternalReceipt>,
    family: ExternalFamily,
}

pub const DEFAULT_QUEUE_LIMIT: usize = 64;
pub const MAX_QUEUE_LIMIT: usize = 256;
pub const DEFAULT_RESULT_CACHE_LIMIT: usize = 128;
pub const MAX_RESULT_CACHE_LIMIT: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationKind {
    Disconnect,
    Other,
}

struct OperationId(String);

impl OperationId {
    fn parse(value: &str) -> Result<Self, CoordinatorError> {
        if value.is_empty()
            || value.len() > MAX_ID_LENGTH
            || !value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
        {
            return Err(CoordinatorError::InvalidOperationId);
        }
        Ok(Self(value.to_owned()))
    }
}

/// Caller-computed digest of canonical method + params. It is fixed-size and
/// deliberately has no formatting implementation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MutationDigest([u8; 32]);

impl MutationDigest {
    #[must_use]
    pub const fn new(value: [u8; 32]) -> Self {
        Self(value)
    }

    #[must_use]
    pub fn from_semantic_bytes(value: &[u8]) -> Self {
        Self(Sha256::digest(value).into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinatorError {
    InvalidBounds,
    InvalidOperationId,
    RevisionConflict,
    OperationConflict,
    Busy,
    InvalidToken,
    RevisionExhausted,
}

impl CoordinatorError {
    #[must_use]
    pub const fn stable_code(self) -> StableErrorCode {
        match self {
            Self::RevisionConflict | Self::OperationConflict => StableErrorCode::Conflict,
            Self::Busy => StableErrorCode::Busy,
            Self::InvalidBounds | Self::InvalidOperationId | Self::InvalidToken => {
                StableErrorCode::InvalidArgument
            }
            Self::RevisionExhausted => StableErrorCode::InternalError,
        }
    }
}

impl fmt::Display for CoordinatorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidBounds => "Mutation coordinator bounds are invalid",
            Self::InvalidOperationId => "Mutation operation ID is invalid",
            Self::RevisionConflict => "Mutation revision conflicts with current state",
            Self::OperationConflict => "Mutation operation ID was reused for different input",
            Self::Busy => "Mutation coordinator is busy",
            Self::InvalidToken => "Mutation token is invalid",
            Self::RevisionExhausted => "Mutation revision is exhausted",
        })
    }
}

impl std::error::Error for CoordinatorError {}

pub struct MutationRequest {
    kind: MutationKind,
    operation_id: Option<OperationId>,
    expected_revision: Option<u64>,
    digest: MutationDigest,
}

impl MutationRequest {
    pub fn new(
        kind: MutationKind,
        operation_id: Option<&str>,
        expected_revision: Option<u64>,
        digest: MutationDigest,
    ) -> Result<Self, CoordinatorError> {
        if expected_revision.is_some_and(|revision| revision > MAX_REVISION) {
            return Err(CoordinatorError::RevisionConflict);
        }
        Ok(Self {
            kind,
            operation_id: operation_id.map(OperationId::parse).transpose()?,
            expected_revision,
            digest,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MutationToken(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachedOutcome {
    pub revision: u64,
    pub error: Option<StableErrorCode>,
    pub import_summary: Option<omavless_domain::subscription_feed::ImportSummary>,
    pub stop_outcome: Option<crate::core::StopOutcome>,
}

impl CachedOutcome {
    #[must_use]
    pub const fn succeeded(self) -> bool {
        self.error.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitOutcome {
    Queued { token: MutationToken },
    Replay(CachedOutcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalWorkPreflight {
    Ready,
    Replay(CachedOutcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveMutation {
    pub token: MutationToken,
    pub kind: MutationKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeginOutcome {
    Started(ActiveMutation),
    Rejected {
        token: MutationToken,
        outcome: CachedOutcome,
    },
    Empty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationResult {
    Success,
    /// Durable semantic state changed, but a bounded follow-up failed. Cache
    /// the stable error and advance revision so clients cannot act on the old
    /// precondition.
    CommittedFailure(StableErrorCode),
    NoChange,
    Failure(StableErrorCode),
}

struct QueuedMutation {
    token: MutationToken,
    request: MutationRequest,
}

struct CachedOperation {
    operation_id: OperationId,
    digest: MutationDigest,
    outcome: CachedOutcome,
}

pub struct MutationCoordinator {
    revision: u64,
    next_token: u64,
    queue_limit: usize,
    result_cache_limit: usize,
    queue: VecDeque<QueuedMutation>,
    active: Option<QueuedMutation>,
    result_cache: VecDeque<CachedOperation>,
    external_closes: Vec<ExternalCloseEntry>,
    #[cfg(feature = "t4-manager-actor-service")]
    pair_operations: crate::pair_operation::PairOperations,
}
#[cfg(feature = "t4-manager-actor-service")]
pub(crate) struct RetainedRestoreRevision(u64);

impl Default for MutationCoordinator {
    fn default() -> Self {
        Self::with_limits(DEFAULT_QUEUE_LIMIT, DEFAULT_RESULT_CACHE_LIMIT)
            .expect("default mutation bounds are valid")
    }
}

impl MutationCoordinator {
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn preview_pair_idle(&self) -> bool {
        !self.pair_operations.unresolved() && self.prepare_retained_restore().is_ok()
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn pair_abandoned(&self) -> bool {
        self.pair_operations.abandoned()
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn replay_pair(
        &self,
        id: &str,
        digest: MutationDigest,
    ) -> Result<Option<CachedOutcome>, CoordinatorError> {
        OperationId::parse(id)?;
        self.pair_operations.replay(id, digest)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn reserve_pair(
        &mut self,
        id: &str,
        revision: u64,
        digest: MutationDigest,
    ) -> Result<crate::pair_operation::Admission, CoordinatorError> {
        let id = OperationId::parse(id)?;
        if let Some(result) = self.pair_operations.replay(&id.0, digest)? {
            return Ok(crate::pair_operation::Admission::Replay(result));
        }
        if self.matching_operation(&id).is_some()
            || self
                .external_closes
                .iter()
                .any(|e| e.operation_id.0 == id.0)
        {
            return Err(CoordinatorError::OperationConflict);
        }
        if revision != self.revision {
            return Err(CoordinatorError::RevisionConflict);
        }
        self.prepare_retained_restore()?;
        self.pair_operations
            .reserve(&id.0, digest)
            .map(crate::pair_operation::Admission::Reserved)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn finish_pair(
        &mut self,
        token: crate::pair_operation::Reservation,
        outcome: crate::pair_operation::Outcome,
    ) -> Result<CachedOutcome, CoordinatorError> {
        // Restore's actual disposition already advanced revision exactly once;
        // Backup publication never changes the live private-pair revision.
        self.pair_operations.finish(token, self.revision, outcome)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn prepare_retained_restore(
        &self,
    ) -> Result<RetainedRestoreRevision, CoordinatorError> {
        if self.pair_operations.abandoned() {
            return Err(CoordinatorError::Busy);
        }
        if self.active()
            || self.queued() != 0
            || self
                .external_closes
                .iter()
                .any(|entry| entry.receipt.is_none())
        {
            return Err(CoordinatorError::Busy);
        }
        if self.revision == MAX_REVISION {
            return Err(CoordinatorError::RevisionExhausted);
        }
        Ok(RetainedRestoreRevision(self.revision))
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn finish_retained_restore(
        &mut self,
        revision: RetainedRestoreRevision,
        proof: crate::native_coordinator::NativeCommittedDisposition,
    ) -> Result<(), CoordinatorError> {
        if self.prepare_retained_restore()?.0 != revision.0 || !proof.matches(self, revision.0) {
            return Err(CoordinatorError::RevisionConflict);
        }
        // Like ordinary Success: historical operation receipts remain history;
        // uncached stale work must not act on the pre-replacement revision.
        self.revision += 1;
        Ok(())
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn finish_retained_abort(
        &mut self,
        revision: RetainedRestoreRevision,
        proof: crate::native_coordinator::NativeAbortedDisposition,
    ) -> Result<(), CoordinatorError> {
        if self.prepare_retained_restore()?.0 != revision.0 || !proof.matches(self, revision.0) {
            return Err(CoordinatorError::RevisionConflict);
        }
        self.revision += 1;
        Ok(())
    }
    pub fn with_limits(
        queue_limit: usize,
        result_cache_limit: usize,
    ) -> Result<Self, CoordinatorError> {
        if queue_limit == 0
            || queue_limit > MAX_QUEUE_LIMIT
            || result_cache_limit == 0
            || result_cache_limit > MAX_RESULT_CACHE_LIMIT
        {
            return Err(CoordinatorError::InvalidBounds);
        }
        Ok(Self {
            revision: 0,
            next_token: 1,
            queue_limit,
            result_cache_limit,
            queue: VecDeque::new(),
            active: None,
            result_cache: VecDeque::new(),
            external_closes: Vec::new(),
            #[cfg(feature = "t4-manager-actor-service")]
            pair_operations: crate::pair_operation::PairOperations::default(),
        })
    }

    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    #[must_use]
    pub const fn active(&self) -> bool {
        self.active.is_some()
    }

    fn matching_operation(
        &self,
        operation_id: &OperationId,
    ) -> Option<(&MutationDigest, Option<CachedOutcome>)> {
        if let Some(cached) = self
            .result_cache
            .iter()
            .rev()
            .find(|cached| cached.operation_id.0 == operation_id.0)
        {
            return Some((&cached.digest, Some(cached.outcome)));
        }
        if let Some(active) = self.active.as_ref().filter(|active| {
            active
                .request
                .operation_id
                .as_ref()
                .is_some_and(|active_id| active_id.0 == operation_id.0)
        }) {
            return Some((&active.request.digest, None));
        }
        self.queue
            .iter()
            .find(|queued| {
                queued
                    .request
                    .operation_id
                    .as_ref()
                    .is_some_and(|queued_id| queued_id.0 == operation_id.0)
            })
            .map(|queued| (&queued.request.digest, None))
    }

    /// Query the ordinary replay namespace while the future composite owner
    /// lock is held. Long-operation admission uses this together with its own
    /// registry so one client ID cannot name two operation families.
    pub fn operation_id_in_use(&self, operation_id: &str) -> Result<bool, CoordinatorError> {
        let operation_id = OperationId::parse(operation_id)?;
        #[cfg(feature = "t4-manager-actor-service")]
        if self.pair_operations.known(&operation_id.0) {
            return Ok(true);
        }
        Ok(self.matching_operation(&operation_id).is_some()
            || self
                .external_closes
                .iter()
                .any(|entry| entry.operation_id.0 == operation_id.0))
    }

    fn external_id(&self, operation_id: Option<&OperationId>) -> bool {
        #[cfg(feature = "t4-manager-actor-service")]
        if operation_id.is_some_and(|id| self.pair_operations.known(&id.0)) {
            return true;
        }
        operation_id.is_some_and(|id| {
            self.external_closes
                .iter()
                .any(|entry| entry.operation_id.0 == id.0)
        })
    }

    #[cfg(feature = "product-image-witness")]
    pub(crate) fn close_receipt_capacity_available(&self) -> bool {
        self.external_closes.len() < EXTERNAL_CLOSE_LIMIT
    }

    #[cfg(feature = "product-image-witness")]
    pub(crate) fn external_close_reservation_current(&self, token: &ExternalCloseToken) -> bool {
        self.external_closes.iter().any(|entry| {
            Arc::ptr_eq(&entry.token.0, &token.0)
                && entry.receipt.is_none()
                && entry.base_revision == self.revision
        })
    }

    pub(crate) fn reserve_external_close(
        &mut self,
        operation_id: &str,
        expected_revision: u64,
        digest: MutationDigest,
        long_operation_id_in_use: bool,
    ) -> Result<ExternalCloseAdmission, CoordinatorError> {
        match self.reserve_external_close_common(
            operation_id,
            expected_revision,
            digest,
            long_operation_id_in_use,
            ExternalFamily::Single,
        )? {
            ExternalAdmission::Reserved(token) => Ok(ExternalCloseAdmission::Reserved(token)),
            ExternalAdmission::Replay(ExternalReceipt::Single(receipt)) => {
                Ok(ExternalCloseAdmission::Replay(receipt))
            }
            #[cfg(feature = "product-image-witness")]
            _ => Err(CoordinatorError::OperationConflict),
        }
    }

    fn reserve_external_close_common(
        &mut self,
        operation_id: &str,
        expected_revision: u64,
        digest: MutationDigest,
        long_operation_id_in_use: bool,
        family: ExternalFamily,
    ) -> Result<ExternalAdmission, CoordinatorError> {
        let operation_id = OperationId::parse(operation_id)?;
        #[cfg(feature = "t4-manager-actor-service")]
        if self.pair_operations.known(&operation_id.0) {
            return Err(CoordinatorError::OperationConflict);
        }
        if long_operation_id_in_use || self.matching_operation(&operation_id).is_some() {
            return Err(CoordinatorError::OperationConflict);
        }
        if let Some(entry) = self
            .external_closes
            .iter()
            .find(|entry| entry.operation_id.0 == operation_id.0)
        {
            if entry.digest != digest || entry.family != family {
                return Err(CoordinatorError::OperationConflict);
            }
            return entry
                .receipt
                .clone()
                .map(ExternalAdmission::Replay)
                .ok_or(CoordinatorError::Busy);
        }
        if expected_revision != self.revision {
            return Err(CoordinatorError::RevisionConflict);
        }
        if self.revision == MAX_REVISION {
            return Err(CoordinatorError::RevisionExhausted);
        }
        if self.active.is_some()
            || !self.queue.is_empty()
            || self.external_closes.len() == EXTERNAL_CLOSE_LIMIT
            || self
                .external_closes
                .iter()
                .any(|entry| entry.receipt.is_none())
        {
            return Err(CoordinatorError::Busy);
        }
        #[cfg(feature = "t4-manager-actor-service")]
        if self.pair_operations.unresolved() {
            return Err(CoordinatorError::Busy);
        }
        let token = ExternalCloseToken(Arc::new(()));
        self.external_closes.push(ExternalCloseEntry {
            operation_id,
            digest,
            token: token.clone(),
            base_revision: self.revision,
            receipt: None,
            family,
        });
        Ok(ExternalAdmission::Reserved(token))
    }

    /// Product preview confirmations with an older revision cannot enter an
    /// effect. Retain that proven refusal in the SAME non-evicting namespace so
    /// a lost response can be resolved by receipt, never by resending Confirm.
    /// This wrapper never relaxes ordinary admission or returns a new token on
    /// its stale path. Future revisions remain errors, not fabricated receipts.
    #[cfg(feature = "product-image-witness")]
    pub(crate) fn reserve_product_external_close(
        &mut self,
        operation_id: &str,
        expected_revision: u64,
        digest: MutationDigest,
        long_operation_id_in_use: bool,
    ) -> Result<ExternalCloseAdmission, CoordinatorError> {
        match self.reserve_external_close(
            operation_id,
            expected_revision,
            digest,
            long_operation_id_in_use,
        ) {
            Err(CoordinatorError::RevisionConflict) if expected_revision < self.revision => {
                // The original admission already checked valid IDs, all replay
                // namespaces and digest equality BEFORE its revision refusal.
                // Keep its remaining capacity/serialization fences as well.
                if self.revision == MAX_REVISION {
                    return Err(CoordinatorError::RevisionExhausted);
                }
                if self.active.is_some()
                    || !self.queue.is_empty()
                    || self.external_closes.len() == EXTERNAL_CLOSE_LIMIT
                    || self
                        .external_closes
                        .iter()
                        .any(|entry| entry.receipt.is_none())
                {
                    return Err(CoordinatorError::Busy);
                }
                #[cfg(feature = "t4-manager-actor-service")]
                if self.pair_operations.unresolved() {
                    return Err(CoordinatorError::Busy);
                }
                let receipt = ExternalCloseReceipt {
                    outcome: ExternalCloseOutcome::RefusedBeforeWrite,
                    revision: self.revision,
                };
                self.external_closes.push(ExternalCloseEntry {
                    operation_id: OperationId::parse(operation_id)?,
                    digest,
                    // Metadata identity only: never returned to the effect
                    // scheduler; its entry is already terminal at publication.
                    token: ExternalCloseToken(Arc::new(())),
                    base_revision: self.revision,
                    receipt: Some(ExternalReceipt::Single(receipt)),
                    family: ExternalFamily::Single,
                });
                Ok(ExternalCloseAdmission::Replay(receipt))
            }
            result => result,
        }
    }

    pub(crate) fn finish_external_close(
        &mut self,
        token: &ExternalCloseToken,
        outcome: ExternalCloseOutcome,
    ) -> Result<ExternalCloseReceipt, CoordinatorError> {
        let entry = self
            .external_closes
            .iter_mut()
            .find(|entry| Arc::ptr_eq(&entry.token.0, &token.0))
            .ok_or(CoordinatorError::InvalidToken)?;
        if entry.family != ExternalFamily::Single {
            return Err(CoordinatorError::InvalidToken);
        }
        if let Some(ExternalReceipt::Single(receipt)) = &entry.receipt {
            return Ok(*receipt);
        }
        // An effect may have changed controller state. Advance once only when
        // still on this reservation's revision; never overwrite a successor.
        if matches!(
            outcome,
            ExternalCloseOutcome::Closed | ExternalCloseOutcome::Unknown
        ) && entry.base_revision == self.revision
        {
            self.revision = self
                .revision
                .checked_add(1)
                .filter(|revision| *revision <= MAX_REVISION)
                .ok_or(CoordinatorError::RevisionExhausted)?;
        }
        let receipt = ExternalCloseReceipt {
            outcome,
            revision: self.revision,
        };
        entry.receipt = Some(ExternalReceipt::Single(receipt));
        Ok(receipt)
    }

    #[cfg(feature = "developer-conditional-close")]
    pub(crate) fn external_close_receipt(
        &self,
        operation_id: &str,
    ) -> Result<Option<Option<ExternalCloseReceipt>>, CoordinatorError> {
        let id = OperationId::parse(operation_id)?;
        self.external_closes
            .iter()
            .find(|entry| entry.operation_id.0 == id.0)
            .map(|entry| {
                if entry.family != ExternalFamily::Single {
                    return Err(CoordinatorError::OperationConflict);
                }
                Ok(match &entry.receipt {
                    Some(ExternalReceipt::Single(receipt)) => Some(*receipt),
                    None => None,
                    #[cfg(feature = "product-image-witness")]
                    _ => return Err(CoordinatorError::OperationConflict),
                })
            })
            .transpose()
    }

    #[cfg(feature = "product-image-witness")]
    pub(crate) fn reserve_external_set(
        &mut self,
        operation: &str,
        revision: u64,
        digest: MutationDigest,
        long_id: bool,
        count: usize,
    ) -> Result<ExternalSetAdmission, CoordinatorError> {
        if !(1..=128).contains(&count) {
            return Err(CoordinatorError::InvalidBounds);
        }
        match self.reserve_external_close_common(
            operation,
            revision,
            digest,
            long_id,
            ExternalFamily::Set(count),
        ) {
            Ok(ExternalAdmission::Reserved(token)) => Ok(ExternalSetAdmission::Reserved(token)),
            Ok(ExternalAdmission::Replay(ExternalReceipt::Set(receipt))) => {
                Ok(ExternalSetAdmission::Replay(receipt))
            }
            Ok(_) => Err(CoordinatorError::OperationConflict),
            Err(CoordinatorError::RevisionConflict) if revision < self.revision => {
                // Replay/cross-family namespaces were checked first. Preserve the
                // same bounded pending/capacity/revision fences on stale refusal.
                if self.active.is_some()
                    || !self.queue.is_empty()
                    || self.external_closes.len() == EXTERNAL_CLOSE_LIMIT
                    || self.external_closes.iter().any(|e| e.receipt.is_none())
                {
                    return Err(CoordinatorError::Busy);
                }
                if self.revision == MAX_REVISION {
                    return Err(CoordinatorError::RevisionExhausted);
                }
                #[cfg(feature = "t4-manager-actor-service")]
                if self.pair_operations.unresolved() {
                    return Err(CoordinatorError::Busy);
                }
                let receipt = ExternalSetReceipt {
                    members: vec![ExternalSetMember::NotAttempted; count],
                    revision: self.revision,
                };
                self.external_closes.push(ExternalCloseEntry {
                    operation_id: OperationId::parse(operation)?,
                    digest,
                    token: ExternalCloseToken(Arc::new(())),
                    base_revision: self.revision,
                    family: ExternalFamily::Set(count),
                    receipt: Some(ExternalReceipt::Set(receipt.clone())),
                });
                Ok(ExternalSetAdmission::Replay(receipt))
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(feature = "product-image-witness")]
    pub(crate) fn finish_external_set(
        &mut self,
        token: &ExternalCloseToken,
        members: Vec<ExternalSetMember>,
    ) -> Result<ExternalSetReceipt, CoordinatorError> {
        let entry = self
            .external_closes
            .iter_mut()
            .find(|e| Arc::ptr_eq(&e.token.0, &token.0))
            .ok_or(CoordinatorError::InvalidToken)?;
        if entry.family != ExternalFamily::Set(members.len()) {
            return Err(CoordinatorError::InvalidToken);
        }
        if let Some(ExternalReceipt::Set(receipt)) = &entry.receipt {
            return Ok(receipt.clone());
        }
        if members
            .iter()
            .any(|m| matches!(m, ExternalSetMember::Closed | ExternalSetMember::Unknown))
            && entry.base_revision == self.revision
        {
            self.revision = self
                .revision
                .checked_add(1)
                .filter(|r| *r <= MAX_REVISION)
                .ok_or(CoordinatorError::RevisionExhausted)?;
        }
        let receipt = ExternalSetReceipt {
            members,
            revision: self.revision,
        };
        entry.receipt = Some(ExternalReceipt::Set(receipt.clone()));
        Ok(receipt)
    }
    #[cfg(feature = "product-image-witness")]
    pub(crate) fn external_set_receipt(
        &self,
        operation: &str,
    ) -> Result<Option<Option<ExternalSetReceipt>>, CoordinatorError> {
        let id = OperationId::parse(operation)?;
        self.external_closes
            .iter()
            .find(|e| e.operation_id.0 == id.0)
            .map(|e| {
                if !matches!(e.family, ExternalFamily::Set(_)) {
                    return Err(CoordinatorError::OperationConflict);
                }
                Ok(match &e.receipt {
                    Some(ExternalReceipt::Set(r)) => Some(r.clone()),
                    None => None,
                    _ => return Err(CoordinatorError::OperationConflict),
                })
            })
            .transpose()
    }

    /// Check whether bounded work outside the serialized owner may begin.
    ///
    /// This deliberately does not enqueue or reserve a mutation slot. The
    /// caller must submit the original request again after external work and
    /// compare against the then-current revision before any commit. Cached
    /// retries are returned immediately so they never repeat external work.
    pub fn preflight_external_work(
        &self,
        request: &MutationRequest,
    ) -> Result<ExternalWorkPreflight, CoordinatorError> {
        if self.external_id(request.operation_id.as_ref()) {
            return Err(CoordinatorError::OperationConflict);
        }
        if let Some(operation_id) = &request.operation_id
            && let Some((digest, cached)) = self.matching_operation(operation_id)
        {
            if digest != &request.digest {
                return Err(CoordinatorError::OperationConflict);
            }
            return cached.map_or(Err(CoordinatorError::Busy), |outcome| {
                Ok(ExternalWorkPreflight::Replay(outcome))
            });
        }
        if request
            .expected_revision
            .is_some_and(|expected| expected != self.revision)
        {
            return Err(CoordinatorError::RevisionConflict);
        }
        if self.revision == MAX_REVISION {
            return Err(CoordinatorError::RevisionExhausted);
        }
        #[cfg(feature = "t4-manager-actor-service")]
        if self.pair_operations.unresolved() {
            return Err(CoordinatorError::Busy);
        }
        if self.active.is_some() || !self.queue.is_empty() {
            return Err(CoordinatorError::Busy);
        }
        Ok(ExternalWorkPreflight::Ready)
    }

    pub fn submit(&mut self, request: MutationRequest) -> Result<SubmitOutcome, CoordinatorError> {
        if self.external_id(request.operation_id.as_ref()) {
            return Err(CoordinatorError::OperationConflict);
        }
        // Operation replay is checked before current-revision preconditions.
        // An exact retry necessarily carries the revision from the original
        // request and must recover its cached result after that mutation has
        // advanced the daemon revision. Different input under the same ID is
        // still a conflict, regardless of revision.
        if let Some(operation_id) = &request.operation_id
            && let Some((digest, cached)) = self.matching_operation(operation_id)
        {
            if digest != &request.digest {
                return Err(CoordinatorError::OperationConflict);
            }
            return cached.map_or(Err(CoordinatorError::Busy), |outcome| {
                Ok(SubmitOutcome::Replay(outcome))
            });
        }
        if request
            .expected_revision
            .is_some_and(|expected| expected != self.revision)
        {
            return Err(CoordinatorError::RevisionConflict);
        }
        #[cfg(feature = "t4-manager-actor-service")]
        if self.pair_operations.unresolved() {
            return Err(CoordinatorError::Busy);
        }
        if self.queue.len() >= self.queue_limit {
            return Err(CoordinatorError::Busy);
        }
        let token = MutationToken(self.next_token);
        self.next_token = self.next_token.checked_add(1).unwrap_or(1);
        let queued = QueuedMutation { token, request };
        if queued.request.kind == MutationKind::Disconnect {
            let position = self
                .queue
                .iter()
                .position(|pending| pending.request.kind != MutationKind::Disconnect)
                .unwrap_or(self.queue.len());
            self.queue.insert(position, queued);
        } else {
            self.queue.push_back(queued);
        }
        Ok(SubmitOutcome::Queued { token })
    }

    /// Reverse collision hook for the same future composite owner lock. The
    /// long-operation registry must be queried immediately before this call.
    /// Current production dispatch passes through [`Self::submit`] because no
    /// long-operation method is registered yet.
    pub fn submit_with_operation_namespace(
        &mut self,
        request: MutationRequest,
        long_operation_id_in_use_under_owner_lock: bool,
    ) -> Result<SubmitOutcome, CoordinatorError> {
        if long_operation_id_in_use_under_owner_lock && request.operation_id.is_some() {
            return Err(CoordinatorError::OperationConflict);
        }
        self.submit(request)
    }

    fn cache(
        &mut self,
        operation_id: Option<OperationId>,
        digest: MutationDigest,
        outcome: CachedOutcome,
    ) {
        let Some(operation_id) = operation_id else {
            return;
        };
        self.result_cache.push_back(CachedOperation {
            operation_id,
            digest,
            outcome,
        });
        while self.result_cache.len() > self.result_cache_limit {
            self.result_cache.pop_front();
        }
    }

    pub fn begin_next(&mut self) -> Result<BeginOutcome, CoordinatorError> {
        if self.active.is_some() {
            return Err(CoordinatorError::Busy);
        }
        let Some(queued) = self.queue.pop_front() else {
            return Ok(BeginOutcome::Empty);
        };
        if self.revision == MAX_REVISION {
            let outcome = CachedOutcome {
                import_summary: None,
                stop_outcome: None,
                revision: self.revision,
                error: Some(StableErrorCode::InternalError),
            };
            let token = queued.token;
            self.cache(queued.request.operation_id, queued.request.digest, outcome);
            return Ok(BeginOutcome::Rejected { token, outcome });
        }
        if queued
            .request
            .expected_revision
            .is_some_and(|expected| expected != self.revision)
        {
            let outcome = CachedOutcome {
                import_summary: None,
                stop_outcome: None,
                revision: self.revision,
                error: Some(StableErrorCode::Conflict),
            };
            let token = queued.token;
            self.cache(queued.request.operation_id, queued.request.digest, outcome);
            return Ok(BeginOutcome::Rejected { token, outcome });
        }
        let active = ActiveMutation {
            token: queued.token,
            kind: queued.request.kind,
        };
        self.active = Some(queued);
        Ok(BeginOutcome::Started(active))
    }

    pub fn finish(
        &mut self,
        token: MutationToken,
        result: MutationResult,
    ) -> Result<CachedOutcome, CoordinatorError> {
        self.finish_with_details(token, result, None, None)
    }

    pub(crate) fn finish_with_details(
        &mut self,
        token: MutationToken,
        result: MutationResult,
        import_summary: Option<omavless_domain::subscription_feed::ImportSummary>,
        stop_outcome: Option<crate::core::StopOutcome>,
    ) -> Result<CachedOutcome, CoordinatorError> {
        if self.active.as_ref().map(|active| active.token) != Some(token) {
            return Err(CoordinatorError::InvalidToken);
        }
        if matches!(
            result,
            MutationResult::Success | MutationResult::CommittedFailure(_)
        ) && self.revision == MAX_REVISION
        {
            return Err(CoordinatorError::RevisionExhausted);
        }
        let active = self.active.take().ok_or(CoordinatorError::InvalidToken)?;
        let error = match result {
            MutationResult::Success => {
                self.revision += 1;
                None
            }
            MutationResult::CommittedFailure(error) => {
                self.revision += 1;
                Some(error)
            }
            MutationResult::NoChange => None,
            MutationResult::Failure(error) => Some(error),
        };
        let outcome = CachedOutcome {
            revision: self.revision,
            error,
            import_summary,
            stop_outcome,
        };
        self.cache(active.request.operation_id, active.request.digest, outcome);
        Ok(outcome)
    }

    /// Retires the active slot without changing revision or recording a replay
    /// result. This is only for failures that happen before the caller can
    /// perform any externally observable mutation. In particular, a busy
    /// owner-exclusion lock must remain retryable under the same operation ID.
    pub(crate) fn abort_active_uncached(
        &mut self,
        token: MutationToken,
    ) -> Result<(), CoordinatorError> {
        if self.active.as_ref().map(|active| active.token) != Some(token) {
            return Err(CoordinatorError::InvalidToken);
        }
        self.active.take().ok_or(CoordinatorError::InvalidToken)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn preview_pair_idle_observes_running_unknown_and_queue_without_reservation() {
        let mut c = MutationCoordinator::default();
        assert!(c.preview_pair_idle());
        let token = match c
            .reserve_pair("running", 0, MutationDigest::new([1; 32]))
            .unwrap()
        {
            crate::pair_operation::Admission::Reserved(t) => t,
            _ => panic!("replay"),
        };
        assert!(!c.pair_abandoned());
        assert!(!c.preview_pair_idle()); // unresolved BEFORE abandonment as well
        c.finish_pair(token, crate::pair_operation::Outcome::Unknown)
            .unwrap();
        assert!(!c.preview_pair_idle());
        let mut c = MutationCoordinator::default();
        c.submit(
            MutationRequest::new(
                MutationKind::Other,
                Some("queued"),
                Some(0),
                MutationDigest::new([2; 32]),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(!c.preview_pair_idle());
        assert_eq!(c.revision(), 0);
    }

    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn normal_pair_uses_shared_ids_without_second_revision_advance() {
        let mut c = MutationCoordinator::default();
        let crate::pair_operation::Admission::Reserved(token) =
            c.reserve_pair("pair", 0, digest(1)).unwrap()
        else {
            panic!("missing reservation")
        };
        assert!(c.operation_id_in_use("pair").unwrap());
        assert!(matches!(
            c.submit(request(MutationKind::Other, Some("pair"), Some(0), 1)),
            Err(CoordinatorError::OperationConflict)
        ));
        assert!(matches!(
            c.submit(request(MutationKind::Other, Some("ordinary"), Some(0), 2)),
            Err(CoordinatorError::Busy)
        ));
        // Actual retained Restore performs this one advance with its sealed
        // proof. This metadata test doesn't fabricate that proof or engine.
        c.revision = 1;
        let original = c
            .finish_pair(token, crate::pair_operation::Outcome::Completed)
            .unwrap();
        assert_eq!(original.revision, 1);
        assert_eq!(c.revision(), 1);
        assert!(
            matches!(c.reserve_pair("pair",0,digest(1)).unwrap(),crate::pair_operation::Admission::Replay(r) if r==original)
        );
        assert!(matches!(
            c.reserve_pair("pair", 0, digest(2)),
            Err(CoordinatorError::OperationConflict)
        ));
        assert!(matches!(
            c.reserve_pair("new", 0, digest(3)),
            Err(CoordinatorError::RevisionConflict)
        ));
        assert!(
            c.submit(request(MutationKind::Other, Some("ordinary"), Some(1), 2))
                .is_ok()
        );
        assert!(matches!(
            c.reserve_pair("ordinary", 1, digest(2)),
            Err(CoordinatorError::OperationConflict)
        ));
    }
    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn normal_pair_unknown_or_abandoned_blocks_other_operation_families() {
        for completed in [false, true] {
            let mut c = MutationCoordinator::default();
            let crate::pair_operation::Admission::Reserved(token) =
                c.reserve_pair("pair", 0, digest(1)).unwrap()
            else {
                panic!("missing reservation")
            };
            if completed {
                drop(token);
            } else {
                c.finish_pair(token, crate::pair_operation::Outcome::Unknown)
                    .unwrap();
            }
            assert!(c.pair_abandoned());
            assert!(c.prepare_retained_restore().is_err());
            assert!(
                c.submit(request(
                    MutationKind::Disconnect,
                    Some("disconnect"),
                    Some(0),
                    2
                ))
                .is_err()
            );
            assert!(
                c.preflight_external_work(&request(MutationKind::Other, Some("fetch"), Some(0), 2))
                    .is_err()
            );
            assert!(
                c.reserve_external_close("close", 0, digest(2), false)
                    .is_err()
            );
            assert!(c.reserve_pair("next", 0, digest(2)).is_err());
        }
    }

    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn retained_restore_revision_preflight_refuses_busy_pending_and_exhausted() {
        let mut coordinator = MutationCoordinator::default();
        assert!(coordinator.prepare_retained_restore().is_ok());
        let pending = token(
            coordinator
                .submit(request(MutationKind::Other, Some("queued"), Some(0), 1))
                .unwrap(),
        );
        assert!(coordinator.prepare_retained_restore().is_err());
        assert!(matches!(
            coordinator.begin_next().unwrap(),
            BeginOutcome::Started(_)
        ));
        assert!(coordinator.prepare_retained_restore().is_err());
        coordinator
            .finish(pending, MutationResult::NoChange)
            .unwrap();
        assert!(coordinator.prepare_retained_restore().is_ok());
        let ExternalCloseAdmission::Reserved(original) = coordinator
            .reserve_external_close("close", 0, digest(2), false)
            .unwrap()
        else {
            panic!("reservation missing");
        };
        assert!(coordinator.prepare_retained_restore().is_err());
        coordinator
            .finish_external_close(&original, ExternalCloseOutcome::Missing)
            .unwrap();
        assert!(coordinator.prepare_retained_restore().is_ok());
        coordinator.revision = MAX_REVISION;
        assert!(matches!(
            coordinator.prepare_retained_restore(),
            Err(CoordinatorError::RevisionExhausted)
        ));
    }

    fn digest(value: u8) -> MutationDigest {
        MutationDigest::new([value; 32])
    }

    #[cfg(feature = "product-image-witness")]
    #[test]
    fn product_stale_close_is_terminal_data_replay_not_an_effect_reservation() {
        let mut coordinator = MutationCoordinator {
            revision: 2,
            ..MutationCoordinator::default()
        };
        let expected = ExternalCloseReceipt {
            outcome: ExternalCloseOutcome::RefusedBeforeWrite,
            revision: 2,
        };
        assert!(matches!(
            coordinator.reserve_product_external_close("stale", 1, digest(9), false),
            Ok(ExternalCloseAdmission::Replay(receipt)) if receipt == expected
        ));
        assert_eq!(coordinator.revision(), 2);
        assert_eq!(coordinator.external_closes.len(), 1);
        assert_eq!(
            coordinator.external_close_receipt("stale").unwrap(),
            Some(Some(expected))
        );
        assert!(
            !coordinator.external_close_reservation_current(&coordinator.external_closes[0].token)
        );
        coordinator.revision = 3;
        assert!(matches!(
            coordinator.reserve_product_external_close("stale", 1, digest(9), false),
            Ok(ExternalCloseAdmission::Replay(receipt)) if receipt == expected
        ));
        assert_eq!(coordinator.external_closes.len(), 1);
        assert!(matches!(
            coordinator.reserve_product_external_close("stale", 1, digest(10), false),
            Err(CoordinatorError::OperationConflict)
        ));
        assert!(matches!(
            coordinator.reserve_external_close("ordinary-stale", 1, digest(9), false),
            Err(CoordinatorError::RevisionConflict)
        ));
        assert!(matches!(
            coordinator.reserve_product_external_close("future", 4, digest(9), false),
            Err(CoordinatorError::RevisionConflict)
        ));
        assert!(matches!(
            coordinator.reserve_product_external_close("current", 3, digest(9), false),
            Ok(ExternalCloseAdmission::Reserved(_))
        ));
        assert_eq!(coordinator.external_closes.len(), 2);
    }

    #[cfg(feature = "product-image-witness")]
    #[test]
    fn product_stale_close_keeps_namespace_capacity_and_serialization_fences() {
        for state in [
            "queued",
            "active",
            "unfinished",
            "full",
            "ordinary-id",
            "long-id",
            "malformed",
            "exhausted",
        ] {
            let mut coordinator = MutationCoordinator {
                revision: 1,
                ..MutationCoordinator::default()
            };
            let operation = if state == "malformed" {
                "contains space"
            } else {
                "stale"
            };
            let wanted = match state {
                "queued" | "active" | "ordinary-id" => {
                    let id = if state == "ordinary-id" {
                        "stale"
                    } else {
                        "mutation"
                    };
                    coordinator
                        .submit(request(MutationKind::Other, Some(id), Some(1), 1))
                        .unwrap();
                    if state == "active" {
                        coordinator.begin_next().unwrap();
                    }
                    if state == "ordinary-id" {
                        CoordinatorError::OperationConflict
                    } else {
                        CoordinatorError::Busy
                    }
                }
                "unfinished" => {
                    coordinator
                        .reserve_external_close("original", 1, digest(1), false)
                        .unwrap();
                    CoordinatorError::Busy
                }
                "full" => {
                    for index in 0..EXTERNAL_CLOSE_LIMIT {
                        coordinator
                            .reserve_product_external_close(
                                &format!("stale-{index}"),
                                0,
                                digest(1),
                                false,
                            )
                            .unwrap();
                    }
                    CoordinatorError::Busy
                }
                "long-id" => CoordinatorError::OperationConflict,
                "malformed" => CoordinatorError::InvalidOperationId,
                _ => {
                    coordinator.revision = MAX_REVISION;
                    CoordinatorError::RevisionExhausted
                }
            };
            let count = coordinator.external_closes.len();
            let revision = coordinator.revision();
            assert!(
                matches!(
                    coordinator.reserve_product_external_close(operation, 0, digest(9), state == "long-id"),
                    Err(error) if error == wanted
                ),
                "{state}"
            );
            assert_eq!(coordinator.external_closes.len(), count, "{state}");
            assert_eq!(coordinator.revision(), revision, "{state}");
        }
    }

    #[cfg(all(
        feature = "product-image-witness",
        feature = "t4-manager-actor-service"
    ))]
    #[test]
    fn product_stale_close_preserves_pair_namespace_and_unresolved_fence() {
        for state in ["running", "unknown", "abandoned", "completed"] {
            let mut coordinator = MutationCoordinator {
                revision: 2,
                ..MutationCoordinator::default()
            };
            let crate::pair_operation::Admission::Reserved(token) =
                coordinator.reserve_pair("pair", 2, digest(1)).unwrap()
            else {
                panic!("original pair reservation required");
            };
            let retained = match state {
                "running" => Some(token),
                "unknown" => {
                    coordinator
                        .finish_pair(token, crate::pair_operation::Outcome::Unknown)
                        .unwrap();
                    None
                }
                "abandoned" => {
                    drop(token);
                    None
                }
                "completed" => {
                    coordinator
                        .finish_pair(token, crate::pair_operation::Outcome::Completed)
                        .unwrap();
                    None
                }
                _ => unreachable!(),
            };
            let unresolved = coordinator.pair_operations.unresolved();
            assert_eq!(unresolved, state != "completed");
            assert!(matches!(
                coordinator.reserve_product_external_close("pair", 1, digest(2), false),
                Err(CoordinatorError::OperationConflict)
            ));
            assert!(coordinator.external_closes.is_empty());
            let result = coordinator.reserve_product_external_close("stale", 1, digest(2), false);
            if state == "completed" {
                let ExternalCloseAdmission::Replay(receipt) = result.unwrap() else {
                    panic!("completed pair allows only terminal refusal data");
                };
                assert_eq!(receipt.outcome, ExternalCloseOutcome::RefusedBeforeWrite);
                assert_eq!(receipt.revision, 2);
                assert_eq!(coordinator.external_closes.len(), 1);
                assert!(
                    !coordinator
                        .external_close_reservation_current(&coordinator.external_closes[0].token)
                );
            } else {
                assert!(matches!(result, Err(CoordinatorError::Busy)));
                assert!(coordinator.external_closes.is_empty());
            }
            assert_eq!(coordinator.revision(), 2);
            assert_eq!(coordinator.pair_operations.unresolved(), unresolved);
            drop(retained);
        }
    }

    #[cfg(feature = "product-image-witness")]
    #[test]
    fn product_stale_wrapper_replays_unknown_without_reclassification() {
        let mut coordinator = MutationCoordinator {
            revision: 1,
            ..MutationCoordinator::default()
        };
        let ExternalCloseAdmission::Reserved(token) = coordinator
            .reserve_product_external_close("original", 1, digest(9), false)
            .unwrap()
        else {
            panic!("original current-revision reservation required");
        };
        let unknown = coordinator
            .finish_external_close(&token, ExternalCloseOutcome::Unknown)
            .unwrap();
        assert_eq!(unknown.outcome, ExternalCloseOutcome::Unknown);
        assert_eq!(unknown.revision, 2);
        assert!(matches!(
            coordinator.reserve_product_external_close("original", 1, digest(9), false),
            Ok(ExternalCloseAdmission::Replay(receipt)) if receipt == unknown
        ));
        assert!(matches!(
            coordinator.reserve_product_external_close("original", 1, digest(10), false),
            Err(CoordinatorError::OperationConflict)
        ));
        assert_eq!(
            coordinator.external_close_receipt("original").unwrap(),
            Some(Some(unknown))
        );
        assert_eq!(coordinator.external_closes.len(), 1);
        assert_eq!(coordinator.revision(), 2);
        assert!(!coordinator.external_close_reservation_current(&token));
    }

    #[test]
    fn semantic_digest_is_deterministic_and_not_formattable() {
        assert!(
            MutationDigest::from_semantic_bytes(b"connection.disconnect")
                == MutationDigest::from_semantic_bytes(b"connection.disconnect")
        );
        assert!(
            MutationDigest::from_semantic_bytes(b"connection.disconnect")
                != MutationDigest::from_semantic_bytes(b"connection.connect")
        );
    }

    fn request(
        kind: MutationKind,
        operation_id: Option<&str>,
        expected_revision: Option<u64>,
        digest_value: u8,
    ) -> MutationRequest {
        MutationRequest::new(kind, operation_id, expected_revision, digest(digest_value)).unwrap()
    }

    fn token(outcome: SubmitOutcome) -> MutationToken {
        match outcome {
            SubmitOutcome::Queued { token } => token,
            SubmitOutcome::Replay(_) => panic!("unexpected replay"),
        }
    }

    #[test]
    fn one_active_mutation_and_urgent_disconnect_order_are_enforced() {
        let mut coordinator = MutationCoordinator::default();
        let first = token(
            coordinator
                .submit(request(MutationKind::Other, Some("one"), Some(0), 1))
                .unwrap(),
        );
        assert_eq!(
            coordinator.begin_next().unwrap(),
            BeginOutcome::Started(ActiveMutation {
                token: first,
                kind: MutationKind::Other
            })
        );
        let second = token(
            coordinator
                .submit(request(MutationKind::Other, Some("two"), None, 2))
                .unwrap(),
        );
        let disconnect = token(
            coordinator
                .submit(request(
                    MutationKind::Disconnect,
                    Some("disconnect"),
                    None,
                    3,
                ))
                .unwrap(),
        );
        assert_eq!(coordinator.begin_next(), Err(CoordinatorError::Busy));
        assert!(
            coordinator
                .finish(first, MutationResult::Success)
                .unwrap()
                .succeeded()
        );
        assert_eq!(coordinator.revision(), 1);
        assert_eq!(
            coordinator.begin_next().unwrap(),
            BeginOutcome::Started(ActiveMutation {
                token: disconnect,
                kind: MutationKind::Disconnect
            })
        );
        coordinator
            .finish(disconnect, MutationResult::Success)
            .unwrap();
        assert_eq!(
            coordinator.begin_next().unwrap(),
            BeginOutcome::Started(ActiveMutation {
                token: second,
                kind: MutationKind::Other
            })
        );
    }

    #[test]
    fn external_work_preflight_is_replay_aware_and_reservation_free() {
        let mut coordinator = MutationCoordinator::default();
        assert_eq!(
            coordinator
                .preflight_external_work(&request(
                    MutationKind::Other,
                    Some("remote-1"),
                    Some(0),
                    1,
                ))
                .unwrap(),
            ExternalWorkPreflight::Ready
        );
        assert_eq!(coordinator.queued(), 0);
        assert!(!coordinator.active());

        let token = token(
            coordinator
                .submit(request(MutationKind::Other, Some("remote-1"), Some(0), 1))
                .unwrap(),
        );
        assert!(matches!(
            coordinator.preflight_external_work(&request(
                MutationKind::Other,
                Some("remote-2"),
                None,
                2,
            )),
            Err(CoordinatorError::Busy)
        ));
        assert_eq!(
            coordinator.begin_next().unwrap(),
            BeginOutcome::Started(ActiveMutation {
                token,
                kind: MutationKind::Other,
            })
        );
        assert!(
            coordinator
                .finish(token, MutationResult::Success)
                .unwrap()
                .succeeded()
        );

        assert_eq!(
            coordinator
                .preflight_external_work(&request(
                    MutationKind::Other,
                    Some("remote-1"),
                    Some(0),
                    1,
                ))
                .unwrap(),
            ExternalWorkPreflight::Replay(CachedOutcome {
                import_summary: None,
                stop_outcome: None,
                revision: 1,
                error: None,
            })
        );
        assert_eq!(
            coordinator.preflight_external_work(&request(
                MutationKind::Other,
                Some("remote-1"),
                Some(1),
                9,
            )),
            Err(CoordinatorError::OperationConflict)
        );
        assert_eq!(
            coordinator.preflight_external_work(&request(
                MutationKind::Other,
                Some("remote-3"),
                Some(0),
                3,
            )),
            Err(CoordinatorError::RevisionConflict)
        );

        coordinator.revision = MAX_REVISION;
        assert_eq!(
            coordinator.preflight_external_work(&request(
                MutationKind::Other,
                Some("remote-4"),
                Some(MAX_REVISION),
                4,
            )),
            Err(CoordinatorError::RevisionExhausted)
        );
    }

    #[test]
    fn queued_expected_revision_is_rechecked_immediately_before_side_effects() {
        let mut coordinator = MutationCoordinator::default();
        let first = token(
            coordinator
                .submit(request(MutationKind::Other, Some("one"), Some(0), 1))
                .unwrap(),
        );
        let stale = token(
            coordinator
                .submit(request(MutationKind::Other, Some("stale"), Some(0), 2))
                .unwrap(),
        );
        let BeginOutcome::Started(active) = coordinator.begin_next().unwrap() else {
            panic!("first mutation did not start");
        };
        assert_eq!(active.token, first);
        coordinator.finish(first, MutationResult::Success).unwrap();
        assert_eq!(
            coordinator.begin_next().unwrap(),
            BeginOutcome::Rejected {
                token: stale,
                outcome: CachedOutcome {
                    import_summary: None,
                    stop_outcome: None,
                    revision: 1,
                    error: Some(StableErrorCode::Conflict)
                }
            }
        );
    }

    #[test]
    fn operation_id_replays_same_digest_and_conflicts_on_different_input() {
        let mut coordinator = MutationCoordinator::default();
        let queued = coordinator
            .submit(request(MutationKind::Other, Some("retry-safe"), None, 7))
            .unwrap();
        assert_eq!(
            coordinator.submit(request(MutationKind::Other, Some("retry-safe"), None, 7)),
            Err(CoordinatorError::Busy)
        );
        let active = coordinator.begin_next().unwrap();
        let BeginOutcome::Started(active) = active else {
            panic!("mutation did not start");
        };
        let completed = coordinator
            .finish(active.token, MutationResult::Success)
            .unwrap();
        assert_eq!(
            queued,
            SubmitOutcome::Queued {
                token: active.token
            }
        );
        assert_eq!(
            coordinator
                .submit(request(MutationKind::Other, Some("retry-safe"), None, 7))
                .unwrap(),
            SubmitOutcome::Replay(completed)
        );
        assert_eq!(
            coordinator.submit(request(MutationKind::Other, Some("retry-safe"), None, 8)),
            Err(CoordinatorError::OperationConflict)
        );
    }

    #[test]
    fn future_long_operations_can_share_the_operation_id_namespace_atomically() {
        let mut coordinator = MutationCoordinator::default();
        let ordinary = request(MutationKind::Other, Some("ordinary-1"), None, 1);
        coordinator.submit(ordinary).unwrap();
        assert!(coordinator.operation_id_in_use("ordinary-1").unwrap());
        assert!(!coordinator.operation_id_in_use("available-1").unwrap());
        assert_eq!(
            coordinator.operation_id_in_use("has space"),
            Err(CoordinatorError::InvalidOperationId)
        );
        assert_eq!(
            coordinator.submit_with_operation_namespace(
                request(MutationKind::Other, Some("long-1"), None, 2),
                true,
            ),
            Err(CoordinatorError::OperationConflict)
        );
        assert!(matches!(
            coordinator.submit_with_operation_namespace(
                request(MutationKind::Other, None, None, 3),
                true,
            ),
            Ok(SubmitOutcome::Queued { .. })
        ));
    }

    #[test]
    fn failed_mutations_do_not_increment_revision_and_are_replayed() {
        let mut coordinator = MutationCoordinator::default();
        let token = token(
            coordinator
                .submit(request(MutationKind::Other, Some("failed"), None, 9))
                .unwrap(),
        );
        let BeginOutcome::Started(active) = coordinator.begin_next().unwrap() else {
            panic!("mutation did not start");
        };
        assert_eq!(active.token, token);
        let outcome = coordinator
            .finish(
                token,
                MutationResult::Failure(StableErrorCode::TransitionFailedRestored),
            )
            .unwrap();
        assert_eq!(outcome.revision, 0);
        assert_eq!(
            outcome.error,
            Some(StableErrorCode::TransitionFailedRestored)
        );
        assert_eq!(
            coordinator
                .submit(request(MutationKind::Other, Some("failed"), None, 9))
                .unwrap(),
            SubmitOutcome::Replay(outcome)
        );
    }

    #[test]
    fn committed_failure_advances_revision_and_replays_the_stable_error() {
        let mut coordinator = MutationCoordinator::default();
        let token = token(
            coordinator
                .submit(request(
                    MutationKind::Disconnect,
                    Some("committed-error"),
                    Some(0),
                    10,
                ))
                .unwrap(),
        );
        let BeginOutcome::Started(active) = coordinator.begin_next().unwrap() else {
            panic!("mutation did not start");
        };
        assert_eq!(active.token, token);
        let outcome = coordinator
            .finish(
                token,
                MutationResult::CommittedFailure(StableErrorCode::InternalError),
            )
            .unwrap();
        assert_eq!(outcome.revision, 1);
        assert_eq!(outcome.error, Some(StableErrorCode::InternalError));
        assert_eq!(coordinator.revision(), 1);
        assert_eq!(
            coordinator
                .submit(request(
                    MutationKind::Disconnect,
                    Some("committed-error"),
                    Some(0),
                    10,
                ))
                .unwrap(),
            SubmitOutcome::Replay(outcome)
        );
    }

    #[test]
    fn successful_no_op_is_cached_without_incrementing_revision() {
        let mut coordinator = MutationCoordinator::default();
        let token = token(
            coordinator
                .submit(request(MutationKind::Other, Some("no-change"), None, 6))
                .unwrap(),
        );
        let BeginOutcome::Started(active) = coordinator.begin_next().unwrap() else {
            panic!("mutation did not start");
        };
        assert_eq!(active.token, token);
        let outcome = coordinator.finish(token, MutationResult::NoChange).unwrap();
        assert!(outcome.succeeded());
        assert_eq!(outcome.revision, 0);
        assert_eq!(coordinator.revision(), 0);
        assert_eq!(
            coordinator
                .submit(request(MutationKind::Other, Some("no-change"), None, 6))
                .unwrap(),
            SubmitOutcome::Replay(outcome)
        );
    }

    #[test]
    fn pre_effect_abort_is_uncached_and_preserves_revision_and_queue() {
        let mut coordinator = MutationCoordinator::default();
        let first_request = || request(MutationKind::Other, Some("retryable"), Some(0), 6);
        let first = token(coordinator.submit(first_request()).unwrap());
        let second = token(
            coordinator
                .submit(request(MutationKind::Other, Some("next"), Some(0), 7))
                .unwrap(),
        );
        let BeginOutcome::Started(active) = coordinator.begin_next().unwrap() else {
            panic!("first mutation did not start");
        };
        assert_eq!(active.token, first);

        coordinator.abort_active_uncached(first).unwrap();

        assert!(!coordinator.active());
        assert_eq!(coordinator.revision(), 0);
        assert_eq!(coordinator.queued(), 1);
        assert_eq!(
            coordinator.begin_next().unwrap(),
            BeginOutcome::Started(ActiveMutation {
                token: second,
                kind: MutationKind::Other,
            })
        );
        coordinator
            .finish(second, MutationResult::NoChange)
            .unwrap();
        assert!(matches!(
            coordinator.submit(first_request()).unwrap(),
            SubmitOutcome::Queued { .. }
        ));
        assert_eq!(coordinator.revision(), 0);
    }

    #[test]
    fn uncached_abort_rejects_wrong_token_without_retiring_active_slot() {
        let mut coordinator = MutationCoordinator::default();
        let token = token(
            coordinator
                .submit(request(MutationKind::Other, Some("active"), None, 1))
                .unwrap(),
        );
        let BeginOutcome::Started(active) = coordinator.begin_next().unwrap() else {
            panic!("mutation did not start");
        };
        assert_eq!(active.token, token);
        assert_eq!(
            coordinator.abort_active_uncached(MutationToken(999)),
            Err(CoordinatorError::InvalidToken)
        );
        assert!(coordinator.active());
        coordinator.finish(token, MutationResult::NoChange).unwrap();
    }

    #[test]
    fn queue_and_result_cache_are_bounded() {
        let mut coordinator = MutationCoordinator::with_limits(1, 1).unwrap();
        coordinator
            .submit(request(MutationKind::Other, Some("one"), None, 1))
            .unwrap();
        assert_eq!(
            coordinator.submit(request(MutationKind::Other, Some("two"), None, 2)),
            Err(CoordinatorError::Busy)
        );
        let BeginOutcome::Started(one) = coordinator.begin_next().unwrap() else {
            panic!("first mutation did not start");
        };
        coordinator
            .finish(one.token, MutationResult::Success)
            .unwrap();
        coordinator
            .submit(request(MutationKind::Other, Some("two"), None, 2))
            .unwrap();
        let BeginOutcome::Started(two) = coordinator.begin_next().unwrap() else {
            panic!("second mutation did not start");
        };
        coordinator
            .finish(two.token, MutationResult::Success)
            .unwrap();
        assert!(matches!(
            coordinator
                .submit(request(MutationKind::Other, Some("one"), None, 1))
                .unwrap(),
            SubmitOutcome::Queued { .. }
        ));
    }

    #[test]
    fn ids_tokens_revisions_and_public_errors_fail_closed() {
        for invalid in ["", "contains space", &"x".repeat(MAX_ID_LENGTH + 1)] {
            assert!(matches!(
                MutationRequest::new(MutationKind::Other, Some(invalid), None, digest(1)),
                Err(CoordinatorError::InvalidOperationId)
            ));
        }
        let private = "private.example password=secret";
        let error = MutationRequest::new(MutationKind::Other, Some(private), None, digest(1))
            .err()
            .unwrap();
        assert!(!format!("{error:?} {error}").contains("private"));
        let mut coordinator = MutationCoordinator::default();
        assert_eq!(
            coordinator.submit(request(MutationKind::Other, None, Some(1), 1)),
            Err(CoordinatorError::RevisionConflict)
        );
        assert_eq!(
            coordinator.finish(MutationToken(999), MutationResult::Success),
            Err(CoordinatorError::InvalidToken)
        );
    }

    #[test]
    fn exhausted_revision_is_rejected_before_any_side_effect_can_begin() {
        let mut coordinator = MutationCoordinator {
            revision: MAX_REVISION,
            ..MutationCoordinator::default()
        };
        let token = token(
            coordinator
                .submit(request(MutationKind::Other, Some("last"), None, 9))
                .unwrap(),
        );
        assert_eq!(
            coordinator.begin_next().unwrap(),
            BeginOutcome::Rejected {
                token,
                outcome: CachedOutcome {
                    import_summary: None,
                    stop_outcome: None,
                    revision: MAX_REVISION,
                    error: Some(StableErrorCode::InternalError),
                },
            }
        );
        assert!(!coordinator.active());
    }
    #[cfg(feature = "product-image-witness")]
    #[test]
    fn selected_set_shared_typed_ledger_partial_revision_replay_and_capacity() {
        let mut c = MutationCoordinator::default();
        let digest = MutationDigest::from_semantic_bytes(b"group");
        let token = match c
            .reserve_external_set("shared", 0, digest, false, 3)
            .unwrap()
        {
            ExternalSetAdmission::Reserved(t) => t,
            _ => panic!(),
        };
        assert!(matches!(
            c.reserve_external_close("shared", 0, digest, false),
            Err(CoordinatorError::OperationConflict)
        ));
        assert!(matches!(
            c.reserve_external_set("pending-other", 0, digest, false, 1),
            Err(CoordinatorError::Busy)
        ));
        let receipt = c
            .finish_external_set(
                &token,
                vec![
                    ExternalSetMember::Closed,
                    ExternalSetMember::Changed,
                    ExternalSetMember::NotAttempted,
                ],
            )
            .unwrap();
        assert_eq!(receipt.revision, 1);
        assert_eq!(c.revision(), 1);
        assert_eq!(
            c.finish_external_set(&token, receipt.members.clone())
                .unwrap(),
            receipt
        );
        assert_eq!(c.revision(), 1);
        assert!(c.external_close_receipt("shared").is_err());
        for index in 1..EXTERNAL_CLOSE_LIMIT {
            let id = format!("capacity-{index}");
            let token = match c.reserve_external_close(&id, 1, digest, false).unwrap() {
                ExternalCloseAdmission::Reserved(t) => t,
                _ => panic!(),
            };
            c.finish_external_close(&token, ExternalCloseOutcome::Missing)
                .unwrap();
        }
        assert_eq!(c.external_closes.len(), EXTERNAL_CLOSE_LIMIT);
        assert!(matches!(
            c.reserve_external_set("overflow", 1, digest, false, 1),
            Err(CoordinatorError::Busy)
        ));
        assert!(
            matches!(c.reserve_external_set("shared",0,digest,false,3),Ok(ExternalSetAdmission::Replay(r)) if r==receipt)
        );
        assert!(matches!(
            c.reserve_external_set("shared", 0, digest, false, 2),
            Err(CoordinatorError::OperationConflict)
        ));
    }
}
