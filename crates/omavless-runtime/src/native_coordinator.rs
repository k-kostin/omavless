// SPDX-License-Identifier: MIT

//! One offline coordinator for native connection, profile and subscription
//! transactions.
//!
//! This is the first composition boundary that gives all mutation families
//! one revision, replay cache, lifecycle executor, migration lock namespace and
//! manual-recovery barrier. It never registers itself with `RuntimeServer`;
//! the production owner is the only ownership-gated registration boundary.
//! Subscription network work uses a fixed, bounded transport and never runs
//! while the Python/Rust migration lock is held.

mod backup_candidate;
mod batch;
mod batch_admission;
pub(crate) mod connection_admission;
#[allow(dead_code)]
pub(crate) mod connection_close;
mod dns;
mod onboarding;
mod probe;
mod profile_admission;
mod provider;
mod restore_candidate;
mod schedule;
#[cfg(all(test, feature = "t4-manager-actor-service"))]
pub(crate) use restore_candidate::HeldExecutionSlot as NativeVmReservation;
mod restore_retirement_candidate;
mod startup;
pub use batch::{NativeBatchTicket, NativeSubscriptionBatch};
pub use probe::{NativeSubscriptionProbe, ProbeCancellation};
pub use provider::{NativeProviderRefresh, ProviderRefreshAdmission, ProviderRefreshSnapshot};
#[cfg(feature = "t4-manager-actor-service")]
pub(crate) use restore_candidate::FreshRecovery;
#[cfg(feature = "t4-manager-actor-service")]
pub(crate) use restore_candidate::NativeSessionOrigin;
#[cfg(feature = "t4-manager-actor-service")]
pub(crate) use restore_candidate::{NativeAbortedDisposition, NativeCommittedDisposition};
#[cfg(feature = "t4-manager-actor-service")]
pub(crate) use restore_candidate::{NativeCompletedOff, NativeRecoveryOrigin};
#[cfg(feature = "t4-manager-actor-service")]
pub(crate) use restore_candidate::{NativeFirstError, PreparedRestorePair};

/// Closed cut composition: qualification cannot silently replace the original
/// authenticated graph. Returns no capability or replacement observation.
#[cfg(feature = "t4-manager-actor-service")]
pub(crate) fn qualify_then_recheck_cut(
    original: &crate::restore_recovery_preview::Preview,
    qualify: impl FnOnce() -> Result<(), NativeFirstError>,
    inspect: impl FnOnce() -> Result<crate::restore_recovery_preview::Preview, NativeFirstError>,
) -> Result<(), NativeFirstError> {
    qualify()?;
    let current = inspect()?;
    if !original.same(&current) {
        return Err(NativeFirstError::Admission);
    }
    Ok(())
}
#[cfg(feature = "t4-manager-actor-service")]
pub(crate) use restore_candidate::{
    HeldExecution, NativeLeaseError, NativeMigrationBorrow, NativeMutationLease,
    NativeOrdinaryLease, NativeSteadyCompletion,
};

use crate::connection_transaction::{
    Completion, ConnectionTransactionError, ConnectionTransactionOutcome,
    ConnectionTransactionState,
};
use crate::cutover::{MigrationLock, OwnershipPhase, read_marker};
use crate::desired::DesiredPaths;
use crate::lifecycle::{ActualState, LifecycleError, LifecycleHost};
use crate::mutation::{
    BeginOutcome, CachedOutcome, CoordinatorError, ExternalWorkPreflight, MutationCoordinator,
    MutationKind, MutationRequest, MutationResult, MutationToken, SubmitOutcome,
};
use crate::mutation_protocol::MutationProtocolError;
use crate::owner::{OwnerAction, OwnerRequest};
use crate::profile_mutation::prepare_profile_mutation;
use crate::profile_mutation_protocol::parse_profile_mutation_request;
use crate::profile_transaction::{
    ProfileMutationOutcome, ProfileTransactionError, apply_transaction, mutation_identity,
    store_error,
};
use crate::subscription_mutation::{
    SubscriptionMutationCommit, SubscriptionMutationCommitError, SubscriptionRefreshCommit,
    commit_subscription_mutation, commit_subscription_refresh, read_subscription_edit_input,
    snapshot_subscription_refresh,
};
use crate::subscription_mutation_protocol::{
    SubscriptionMutationIntent, parse_subscription_mutation_request,
};
use crate::subscription_read_protocol::parse_subscription_edit_input_request;
use crate::subscription_refresh_protocol::parse_subscription_refresh_request;
use crate::subscription_transport::{SubscriptionTransport, SubscriptionTransportError};
#[cfg(feature = "t4-manager-actor-service")]
use omavless_control_protocol::PrivatePreviewRefusal;
use omavless_control_protocol::StableErrorCode;
use omavless_domain::private_store::{
    PrivateStoreError, SubscriptionEditInput, SubscriptionMutation, SubscriptionMutationContext,
    SubscriptionRefreshSnapshot,
};
use omavless_domain::subscription_feed::{PrivateSubscriptionBody, decode_subscription_feed};
use serde_json::Value;
use std::cell::RefCell;
use std::fmt;
use std::path::Path;

#[cfg(feature = "t4-manager-actor-service")]
fn normal_backup_outcome(
    result: Result<(), backup_candidate::BackupCreateError>,
) -> crate::pair_operation::Outcome {
    use crate::backup_destination_candidate::PublishError;
    use crate::backup_source_candidate::SnapshotError;
    use crate::pair_operation::Outcome;
    use backup_candidate::BackupCreateError;
    match result {
        Ok(()) => Outcome::Completed,
        // These original variants precede publication, or are linkat EEXIST
        // with no replacement. No authority-loss or ambiguous tail is waived.
        Err(BackupCreateError::Source(SnapshotError::InvalidBackupInput))
        | Err(BackupCreateError::Publish(PublishError::InvalidDestination)) => Outcome::InputDenied,
        Err(BackupCreateError::Publish(PublishError::Exists)) => Outcome::DestinationExists,
        Err(_) => Outcome::Unknown,
    }
}

#[cfg(feature = "t4-manager-actor-service")]
fn normal_restore_outcome(result: Result<(), NativeFirstError>) -> crate::pair_operation::Outcome {
    use crate::pair_operation::Outcome;
    match result {
        Ok(()) => Outcome::Completed,
        // The ONLY retained-engine Prepare return is open_existing, BEFORE
        // installing the execution slot or acquiring its original lease.
        // Wrong secret, corrupt/unsafe archive and changed read share one code.
        Err(NativeFirstError::Prepare | NativeFirstError::CiphertextMismatch) => {
            Outcome::InputDenied
        }
        Err(NativeFirstError::Admission | NativeFirstError::StillFenced) => Outcome::Unknown,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeMutationOutcome {
    Connection(ConnectionTransactionOutcome),
    Profile(ProfileMutationOutcome),
    Subscription(SubscriptionMutationCommit),
    SubscriptionRefresh(SubscriptionRefreshCommit),
}

impl NativeMutationOutcome {
    const fn changed(self) -> bool {
        match self {
            Self::Connection(outcome) => outcome.changed,
            Self::Profile(outcome) => outcome.changed,
            Self::Subscription(outcome) => outcome.changed,
            Self::SubscriptionRefresh(_) => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionTransactionError {
    Busy,
    NotFound,
    InvalidArgument,
    Conflict,
    Transport,
    Store,
    ManualRecoveryRequired,
}

impl SubscriptionTransactionError {
    #[must_use]
    pub const fn stable_code(self) -> StableErrorCode {
        match self {
            Self::Busy => StableErrorCode::Busy,
            Self::NotFound => StableErrorCode::NotFound,
            Self::InvalidArgument => StableErrorCode::InvalidArgument,
            Self::Conflict => StableErrorCode::Conflict,
            Self::Transport => StableErrorCode::SubscriptionUnavailable,
            Self::Store => StableErrorCode::InternalError,
            Self::ManualRecoveryRequired => StableErrorCode::ManualRecoveryRequired,
        }
    }
}

impl fmt::Display for SubscriptionTransactionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Busy => "Another OmaVLESS operation is active",
            Self::NotFound => "Requested subscription was not found",
            Self::InvalidArgument => "Subscription mutation is not permitted",
            Self::Conflict => "Subscription mutation conflicts with current state",
            Self::Transport => "Subscription provider response could not be accepted",
            Self::Store => "Subscription store transaction failed",
            Self::ManualRecoveryRequired => "Manual recovery is required",
        })
    }
}

impl std::error::Error for SubscriptionTransactionError {}

fn subscription_lock_error(error: ConnectionTransactionError) -> SubscriptionTransactionError {
    match error {
        ConnectionTransactionError::Busy => SubscriptionTransactionError::Busy,
        _ => SubscriptionTransactionError::Store,
    }
}

fn subscription_store_error(
    error: SubscriptionMutationCommitError,
) -> SubscriptionTransactionError {
    match error {
        SubscriptionMutationCommitError::Busy => SubscriptionTransactionError::Busy,
        SubscriptionMutationCommitError::Mutation(PrivateStoreError::SubscriptionNotFound) => {
            SubscriptionTransactionError::NotFound
        }
        SubscriptionMutationCommitError::Mutation(
            PrivateStoreError::DuplicateSubscriptionUrl
            | PrivateStoreError::SubscriptionChanged
            | PrivateStoreError::ActiveSubscription,
        ) => SubscriptionTransactionError::Conflict,
        SubscriptionMutationCommitError::Mutation(
            PrivateStoreError::InvalidName | PrivateStoreError::InvalidSubscriptionUrl,
        ) => SubscriptionTransactionError::InvalidArgument,
        SubscriptionMutationCommitError::UnsafeStore
        | SubscriptionMutationCommitError::StoreIo
        | SubscriptionMutationCommitError::UnsafeLock
        | SubscriptionMutationCommitError::Mutation(_) => SubscriptionTransactionError::Store,
    }
}

fn subscription_lifecycle_error(error: LifecycleError) -> SubscriptionTransactionError {
    match error {
        LifecycleError::ManualRecoveryRequired
        | LifecycleError::StopCleanupUnverified(_)
        | LifecycleError::RecoveryFailed => SubscriptionTransactionError::ManualRecoveryRequired,
        LifecycleError::InvalidRequest
        | LifecycleError::DnsPairRequired
        | LifecycleError::UnsupportedProfile
        | LifecycleError::State
        | LifecycleError::TransitionFailedRestored
        | LifecycleError::RouteBaselineUnavailable(_) => SubscriptionTransactionError::Store,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeTransactionError {
    ImportRejected(omavless_domain::subscription_feed::ImportSummary),
    Connection(ConnectionTransactionError),
    Profile(ProfileTransactionError),
    Subscription(SubscriptionTransactionError),
}

impl NativeTransactionError {
    #[must_use]
    pub const fn stable_code(self) -> StableErrorCode {
        match self {
            Self::ImportRejected(_) => StableErrorCode::InvalidArgument,
            Self::Connection(error) => error.stable_code(),
            Self::Profile(error) => error.stable_code(),
            Self::Subscription(error) => error.stable_code(),
        }
    }

    const fn requires_manual_recovery(self) -> bool {
        matches!(
            self,
            Self::Connection(
                ConnectionTransactionError::ManualRecoveryRequired
                    | ConnectionTransactionError::StopCleanupUnverified(_)
            ) | Self::Profile(ProfileTransactionError::ManualRecoveryRequired)
                | Self::Subscription(SubscriptionTransactionError::ManualRecoveryRequired)
        )
    }
}

impl fmt::Display for NativeTransactionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ImportRejected(_) => formatter.write_str("No supported profiles were accepted"),
            Self::Connection(error) => error.fmt(formatter),
            Self::Profile(error) => error.fmt(formatter),
            Self::Subscription(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for NativeTransactionError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOwnerExecution {
    Applied {
        cached: CachedOutcome,
        outcome: Result<NativeMutationOutcome, NativeTransactionError>,
    },
    UncachedPreflightFailure {
        revision: u64,
        error: NativeTransactionError,
    },
    Replay(CachedOutcome),
    Rejected(CachedOutcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOwnerError {
    ImportRejected(omavless_domain::subscription_feed::ImportSummary),
    Probe(StableErrorCode),
    Provider(crate::provider_refresh::ProviderRefreshError),
    Protocol(MutationProtocolError),
    LongOperation(crate::long_operation::LongOperationError),
    Coordinator(CoordinatorError),
    Subscription(SubscriptionTransactionError),
    OwnershipBusy,
    RecordNotFound,
    PrivateDataUnavailable,
    OwnershipUnavailable,
    ManualRecoveryRequired,
    Invariant,
}

impl NativeOwnerError {
    #[must_use]
    pub const fn stable_code(self) -> StableErrorCode {
        match self {
            Self::ImportRejected(_) => StableErrorCode::InvalidArgument,
            Self::Probe(code) => code,
            Self::Provider(error) => match error {
                crate::provider_refresh::ProviderRefreshError::Unavailable
                | crate::provider_refresh::ProviderRefreshError::NoRemoteProviders => {
                    StableErrorCode::CapabilityUnavailable
                }
                crate::provider_refresh::ProviderRefreshError::Cancelled => {
                    StableErrorCode::Conflict
                }
                _ => StableErrorCode::CoreRejected,
            },
            Self::Protocol(error) => error.stable_code(),
            Self::LongOperation(error) => error.stable_code(),
            Self::Coordinator(error) => error.stable_code(),
            Self::Subscription(error) => error.stable_code(),
            Self::OwnershipBusy => StableErrorCode::Busy,
            Self::RecordNotFound => StableErrorCode::NotFound,
            Self::PrivateDataUnavailable => StableErrorCode::CapabilityUnavailable,
            Self::OwnershipUnavailable => StableErrorCode::CapabilityUnavailable,
            Self::ManualRecoveryRequired => StableErrorCode::ManualRecoveryRequired,
            Self::Invariant => StableErrorCode::InternalError,
        }
    }
}

impl fmt::Display for NativeOwnerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ImportRejected(_) => "No supported profiles were accepted",
            Self::Probe(_) => "Native subscription probe failed",
            Self::Provider(_) => "Native rule provider refresh failed",
            Self::Protocol(_) => "Native mutation request is invalid",
            Self::LongOperation(_) => "Native batch operation failed",
            Self::Coordinator(_) => "Native mutation scheduling failed",
            Self::Subscription(_) => "Native subscription refresh failed",
            Self::OwnershipBusy => "Native mutation ownership is being changed",
            Self::RecordNotFound => "Requested record was not found",
            Self::PrivateDataUnavailable => {
                "Private profile data is unavailable for this operation"
            }
            Self::OwnershipUnavailable => "Native mutation ownership is unavailable",
            Self::ManualRecoveryRequired => "Native mutation requires manual recovery",
            Self::Invariant => "Native mutation coordinator invariant failed",
        })
    }
}

impl std::error::Error for NativeOwnerError {}

impl From<MutationProtocolError> for NativeOwnerError {
    fn from(value: MutationProtocolError) -> Self {
        Self::Protocol(value)
    }
}

impl From<CoordinatorError> for NativeOwnerError {
    fn from(value: CoordinatorError) -> Self {
        Self::Coordinator(value)
    }
}

enum Admission {
    Execute(MutationToken),
    Replay(CachedOutcome),
    Rejected(CachedOutcome),
}

enum LockAdmission {
    Locked(crate::connection_transaction::MigrationLease),
    Uncached(NativeOwnerExecution),
}

/// Private remote target accepted for one bounded subscription fetch. It is a
/// reservation-free snapshot: the original request must be admitted again
/// after fetch before any commit, so a concurrent mutation wins by revision.
pub(crate) struct PreparedSubscriptionFetch {
    url: String,
}

impl PreparedSubscriptionFetch {
    pub(crate) fn private_url(&self) -> &str {
        &self.url
    }
}

pub(crate) enum SubscriptionFetchPreflight {
    Ready(PreparedSubscriptionFetch),
    Replay(CachedOutcome),
}

/// Private optimistic snapshot carried across one bounded provider refresh.
/// It deliberately has no formatting, cloning, or serialization boundary.
pub(crate) struct PreparedSubscriptionRefresh {
    snapshot: SubscriptionRefreshSnapshot,
}

impl PreparedSubscriptionRefresh {
    pub(crate) fn private_url(&self) -> &str {
        self.snapshot.private_url()
    }
}

pub(crate) enum SubscriptionRefreshPreflight {
    Ready(PreparedSubscriptionRefresh),
    Replay(CachedOutcome),
}

struct FetchedSubscriptionTransport(
    RefCell<Option<Result<PrivateSubscriptionBody, SubscriptionTransportError>>>,
);

impl SubscriptionTransport for FetchedSubscriptionTransport {
    fn fetch(&self, _url: &str) -> Result<PrivateSubscriptionBody, SubscriptionTransportError> {
        self.0
            .borrow_mut()
            .take()
            .unwrap_or(Err(SubscriptionTransportError::Unavailable))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OwnershipFence {
    phase: OwnershipPhase,
    generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CandidatePromotion {
    Pending,
    Promoted { rust_generation: u64 },
    Stale,
}

/// Socket-independent composition of the accepted native mutation
/// transactions. There is deliberately no socket constructor or registration
/// side effect in this type.
pub struct OfflineNativeCoordinator<H> {
    #[cfg(test)]
    research_identity: std::sync::Arc<()>,
    coordinator: MutationCoordinator,
    transaction: ConnectionTransactionState<H>,
    required_ownership: Option<OwnershipFence>,
    batch: Option<batch::BatchOwnerState>,
    probe_results: std::collections::VecDeque<probe::RetainedProbeResults>,
    auxiliary_recovery_required: bool,
    connection_close: connection_close::CloseState,
    #[cfg(feature = "t4-manager-actor-service")]
    held_restore_execution: restore_candidate::HeldExecutionSlot,
    #[cfg(feature = "t4-manager-actor-service")]
    native_completed_origin: Option<NativeSteadyCompletion>,
}

impl<H: LifecycleHost> OfflineNativeCoordinator<H> {
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn activate_native_ordinary_lease(&mut self) -> Result<(), NativeOwnerError> {
        if self.retained_restore_busy() || !self.transaction.original_lease_vacant() {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        let completion = self
            .native_completed_origin
            .as_ref()
            .ok_or(NativeOwnerError::ManualRecoveryRequired)?;
        let original = completion
            .ordinary_origin()
            .map_err(|_| NativeOwnerError::ManualRecoveryRequired)?;
        self.transaction
            .install_original_lease(original)
            .map_err(|_| NativeOwnerError::ManualRecoveryRequired)?;
        // Actual original graph stays in the installed ordinary lease keeper.
        // Old completion consultation cannot serve as a cached-Off exception.
        self.native_completed_origin = None;
        Ok(())
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn transfer_native_completion(
        &mut self,
        source: &NativeSteadyCompletion,
        target: NativeSteadyCompletion,
    ) -> Result<(), NativeOwnerError> {
        if !self
            .native_completed_origin
            .as_ref()
            .is_some_and(|held| held.same_original(source))
            || source.same_original(&target)
            || self.retained_restore_busy()
        {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        self.native_completed_origin = Some(target);
        Ok(())
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn install_native_completed(
        &mut self,
        origin: NativeSteadyCompletion,
    ) -> Result<(), NativeOwnerError> {
        if self.native_completed_origin.is_some() || self.retained_restore_busy() {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        self.native_completed_origin = Some(origin);
        Ok(())
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn native_completed_recheck(&self) -> Result<(), NativeOwnerError> {
        self.native_completed_origin
            .as_ref()
            .ok_or(NativeOwnerError::ManualRecoveryRequired)?
            .recheck()
            .map_err(|_| NativeOwnerError::ManualRecoveryRequired)
    }
    #[must_use]
    pub fn new(
        host: H,
        desired_paths: DesiredPaths,
        store_path: &Path,
        cutover_paths: crate::cutover::CutoverPaths,
        uid: u32,
    ) -> Self {
        Self {
            #[cfg(test)]
            research_identity: std::sync::Arc::new(()),
            coordinator: MutationCoordinator::default(),
            transaction: ConnectionTransactionState::new(
                host,
                desired_paths,
                store_path,
                cutover_paths,
                uid,
            ),
            required_ownership: None,
            batch: None,
            probe_results: std::collections::VecDeque::new(),
            auxiliary_recovery_required: false,
            connection_close: connection_close::CloseState::default(),
            #[cfg(feature = "t4-manager-actor-service")]
            held_restore_execution: restore_candidate::HeldExecutionSlot::default(),
            #[cfg(feature = "t4-manager-actor-service")]
            native_completed_origin: None,
        }
    }

    /// Construct the same coordinator with a fail-closed ownership gate.
    /// Every mutation re-reads the private marker while holding the shared
    /// Python/Rust migration lock. This does not register the coordinator with
    /// the production socket by itself.
    #[must_use]
    pub fn new_ownership_gated(
        host: H,
        desired_paths: DesiredPaths,
        store_path: &Path,
        cutover_paths: crate::cutover::CutoverPaths,
        uid: u32,
        ownership_generation: u64,
    ) -> Self {
        let mut owner = Self::new(host, desired_paths, store_path, cutover_paths, uid);
        owner.required_ownership = Some(OwnershipFence {
            phase: OwnershipPhase::Rust,
            generation: ownership_generation,
        });
        owner
    }

    /// Construct a transition candidate pinned to one exact durable
    /// `cutoverPreparing` generation. The candidate can reconcile lifecycle
    /// state under the migration lock, but every mutation remains unavailable
    /// until [`Self::try_promote_candidate`] observes the immediate committed
    /// Rust successor.
    #[must_use]
    pub(crate) fn new_transition_candidate(
        host: H,
        desired_paths: DesiredPaths,
        store_path: &Path,
        cutover_paths: crate::cutover::CutoverPaths,
        uid: u32,
        preparing_generation: u64,
    ) -> Self {
        let mut owner = Self::new(host, desired_paths, store_path, cutover_paths, uid);
        owner.required_ownership = Some(OwnershipFence {
            phase: OwnershipPhase::CutoverPreparing,
            generation: preparing_generation,
        });
        owner
    }

    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.coordinator.revision()
    }

    #[must_use]
    pub const fn actual(&self) -> ActualState {
        if self.auxiliary_recovery_required {
            ActualState::ManualRecoveryRequired
        } else {
            self.transaction.actual()
        }
    }

    pub(crate) fn desired(
        &self,
    ) -> Result<crate::desired::DesiredState, ConnectionTransactionError> {
        #[cfg(feature = "t4-manager-actor-service")]
        if let Some(origin) = &self.native_completed_origin {
            return origin
                .desired(self.transaction.desired_paths(), self.uid())
                .map_err(|_| ConnectionTransactionError::Store);
        }
        self.transaction.desired()
    }

    pub(crate) fn desired_for_status(
        &self,
    ) -> Result<crate::desired::DesiredState, ConnectionTransactionError> {
        #[cfg(feature = "t4-manager-actor-service")]
        if self.native_completed_origin.is_some() {
            // Keep the SAME installed completion origin's exact loan checks.
            return self.desired();
        }
        self.transaction.desired_for_status()
    }

    pub(crate) fn store_path(&self) -> &Path {
        self.transaction.store_path()
    }

    pub(crate) const fn uid(&self) -> u32 {
        self.transaction.uid()
    }

    pub(crate) fn rust_ownership_available(&self) -> bool {
        #[cfg(feature = "t4-manager-actor-service")]
        if self.coordinator.pair_abandoned() {
            return false;
        }
        #[cfg(feature = "t4-manager-actor-service")]
        if let Some(origin) = &self.native_completed_origin {
            return self.required_ownership.is_some_and(|fence| {
                fence.phase == OwnershipPhase::Rust
                    && origin.ownership(
                        self.transaction.cutover_paths(),
                        self.uid(),
                        fence.generation,
                    )
            });
        }
        self.required_ownership.is_some_and(|fence| {
            fence.phase == OwnershipPhase::Rust
                && self
                    .transaction
                    .ownership_available(fence.phase, fence.generation)
        })
    }

    /// Promote one already reconciled candidate without reconstructing its
    /// lifecycle host, revision, or replay state. Promotion is a pure in-memory
    /// fence update after the exact durable successor is observed under the
    /// shared lock. A rollback, later attempt, malformed marker, or generation
    /// gap makes this candidate permanently stale at the caller.
    pub(crate) fn try_promote_candidate(&mut self) -> Result<CandidatePromotion, NativeOwnerError> {
        if self.retained_restore_busy() {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        let Some(fence) = self.required_ownership else {
            return Ok(CandidatePromotion::Stale);
        };
        if fence.phase == OwnershipPhase::Rust {
            return Ok(CandidatePromotion::Promoted {
                rust_generation: fence.generation,
            });
        }
        if fence.phase != OwnershipPhase::CutoverPreparing {
            return Ok(CandidatePromotion::Stale);
        }
        let expected_rust_generation = match fence.generation.checked_add(1) {
            Some(generation) => generation,
            None => return Ok(CandidatePromotion::Stale),
        };
        let lock = self
            .transaction
            .acquire_lock()
            .map_err(|error| match error {
                ConnectionTransactionError::Busy => NativeOwnerError::OwnershipBusy,
                _ => NativeOwnerError::OwnershipUnavailable,
            })?;
        let marker = read_marker(self.transaction.cutover_paths(), self.transaction.uid());
        let promotion = match marker {
            Ok(marker)
                if marker.phase() == OwnershipPhase::CutoverPreparing
                    && marker.generation() == fence.generation =>
            {
                CandidatePromotion::Pending
            }
            Ok(marker)
                if marker.phase() == OwnershipPhase::Rust
                    && marker.generation() == expected_rust_generation =>
            {
                self.required_ownership = Some(OwnershipFence {
                    phase: OwnershipPhase::Rust,
                    generation: expected_rust_generation,
                });
                CandidatePromotion::Promoted {
                    rust_generation: expected_rust_generation,
                }
            }
            Ok(_) | Err(_) => CandidatePromotion::Stale,
        };
        drop(lock);
        Ok(promotion)
    }

    #[must_use]
    pub const fn host(&self) -> &H {
        self.transaction.host()
    }

    pub fn host_mut(&mut self) -> &mut H {
        // This developer-only occupied slot is irreversible. Do not yield a
        // mutable host reference after an uncertain/StillFenced execution.
        #[cfg(feature = "t4-manager-actor-service")]
        assert!(
            !self.retained_restore_busy(),
            "restore_execution_unavailable"
        );
        self.transaction.host_mut()
    }

    pub(super) fn retained_restore_busy(&self) -> bool {
        #[cfg(feature = "t4-manager-actor-service")]
        {
            self.held_restore_execution.unavailable() || self.coordinator.pair_abandoned()
        }
        #[cfg(not(feature = "t4-manager-actor-service"))]
        {
            false
        }
    }
    #[cfg(all(
        test,
        feature = "product-image-witness",
        feature = "t4-manager-actor-service"
    ))]
    pub(crate) fn record_unknown_pair_for_test(&mut self) {
        // Synthetic scheduler state only: no current-owner issuer, archive,
        // engine, host operation or reconstructed effect authority.
        let crate::pair_operation::Admission::Reserved(token) = self
            .coordinator
            .reserve_pair(
                "beta3-unknown",
                self.revision(),
                crate::mutation::MutationDigest::new([17; 32]),
            )
            .unwrap()
        else {
            panic!("synthetic pair reservation missing");
        };
        self.coordinator
            .finish_pair(token, crate::pair_operation::Outcome::Unknown)
            .unwrap();
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn normal_pair_replay(
        &self,
        request: &crate::private_pair_api::Request,
        action: crate::private_pair_api::Action,
    ) -> Result<Option<crate::mutation::CachedOutcome>, CoordinatorError> {
        self.coordinator
            .replay_pair(request.operation_id(), request.digest(action))
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn execute_normal_pair(
        &mut self,
        request: &crate::private_pair_api::Request,
        action: crate::private_pair_api::Action,
    ) -> Result<crate::mutation::CachedOutcome, NativeOwnerError> {
        self.execute_normal_pair_bound(request, action, request.digest(action), None)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn replay_previewed_pair(
        &self,
        request: &crate::private_pair_api::PreviewedRestoreRequest,
    ) -> Result<Option<crate::mutation::CachedOutcome>, CoordinatorError> {
        self.coordinator
            .replay_pair(request.pair.operation_id(), request.digest())
    }
    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn execute_previewed_pair(
        &mut self,
        request: &crate::private_pair_api::PreviewedRestoreRequest,
    ) -> Result<crate::mutation::CachedOutcome, NativeOwnerError> {
        self.execute_normal_pair_bound(
            &request.pair,
            crate::private_pair_api::Action::Restore,
            request.digest(),
            Some(&request.expected),
        )
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn execute_normal_pair_bound(
        &mut self,
        request: &crate::private_pair_api::Request,
        action: crate::private_pair_api::Action,
        digest: crate::mutation::MutationDigest,
        expected: Option<&[u8; 32]>,
    ) -> Result<crate::mutation::CachedOutcome, NativeOwnerError> {
        if action == crate::private_pair_api::Action::Restore
            && !crate::product_scope::restore_enabled()
        {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        // Historical result data first, never an engine invocation or grant.
        if let Some(result) = self
            .coordinator
            .replay_pair(request.operation_id(), digest)?
        {
            return Ok(result);
        }
        if action == crate::private_pair_api::Action::Restore
            && !self.transaction.original_lease_vacant()
        {
            // The occupied original keeper cannot yield a second owned Flock.
            // Refuse before reservation, authentication, slot install or effects;
            // do not poison that still-usable ordinary owner as UNKNOWN.
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        if self
            .batch
            .as_ref()
            .is_some_and(|batch| batch.active.is_some())
        {
            return Err(NativeOwnerError::Coordinator(CoordinatorError::Busy));
        }
        self.check_batch_operation_id(Some(request.operation_id()))?;
        self.invalidate_close_for_new_operation(Some(request.operation_id()));
        let token = match self.coordinator.reserve_pair(
            request.operation_id(),
            request.revision(),
            digest,
        )? {
            crate::pair_operation::Admission::Reserved(token) => token,
            crate::pair_operation::Admission::Replay(result) => return Ok(result),
        };
        // One synchronous body under the existing owner mutex. A Running
        // reservation is not the ordinary active mutation: the retained engine
        // independently demands idle and consumes its OWN typed revision proof.
        // Token Drop marks abandonment on unwind; no take/reinsert or retries.
        let outcome = match action {
            crate::private_pair_api::Action::Create => normal_backup_outcome(
                self.create_backup_candidate(request.archive(), request.passphrase()),
            ),
            crate::private_pair_api::Action::Restore => {
                normal_restore_outcome(if let Some(expected) = expected {
                    self.execute_previewed_restore_completed(
                        request.archive(),
                        request.passphrase(),
                        expected,
                    )
                } else {
                    self.execute_first_restore_completed(request.archive(), request.passphrase())
                })
            }
        };
        self.coordinator
            .finish_pair(token, outcome)
            .map_err(Into::into)
    }

    #[cfg(feature = "t4-manager-actor-service")]
    pub(crate) fn preview_current_pair(
        &mut self,
        source: &Path,
        passphrase: &[u8],
        revision: u64,
        detailed: bool,
    ) -> Result<(usize, usize, [u8; 32]), PrivatePreviewRefusal> {
        self.preview_current_pair_checked(source, passphrase, revision, detailed, |_| {})
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn preview_current_pair_checked(
        &mut self,
        source: &Path,
        passphrase: &[u8],
        revision: u64,
        detailed: bool,
        after_auth: impl FnOnce(&mut Self),
    ) -> Result<(usize, usize, [u8; 32]), PrivatePreviewRefusal> {
        use crate::backup_destination_candidate::ReadError;
        let before = self.preview_current_readiness(revision, detailed)?;
        let instance = self.batch.as_ref().map(|batch| batch.instance.clone());
        let (opened, digest) = crate::backup_destination_candidate::open_existing_with_digest(
            source,
            self.uid(),
            passphrase,
        )
        .map_err(|error| match error {
            ReadError::UnsafeSource | ReadError::Changed => {
                PrivatePreviewRefusal::ArchiveSourceUnavailable
            }
            ReadError::Unreadable => PrivatePreviewRefusal::ArchiveUnreadable,
        })?;
        after_auth(self); // Synthetic test seam; production callback is a no-op.
        let after = self.preview_current_readiness(revision, detailed)?;
        if before != after || self.batch.as_ref().map(|batch| &batch.instance) != instance.as_ref()
        {
            return Err(PrivatePreviewRefusal::Unavailable);
        }
        Ok((opened.profile_count(), opened.subscription_count(), digest))
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn preview_current_readiness(
        &mut self,
        revision: u64,
        detailed: bool,
    ) -> Result<
        (
            restore_candidate::RestoreReadiness,
            crate::desired::DesiredState,
        ),
        PrivatePreviewRefusal,
    > {
        use restore_candidate::RestoreAdmissionError;
        if !self.transaction.original_lease_vacant() {
            if detailed && self.settled_restore_reentry(revision) {
                return Err(PrivatePreviewRefusal::ReentryRequired);
            }
            return Err(if detailed && self.retained_restore_busy() {
                PrivatePreviewRefusal::Recovery
            } else {
                PrivatePreviewRefusal::Unavailable
            });
        }
        if self.retained_restore_busy() {
            return Err(if detailed {
                PrivatePreviewRefusal::Recovery
            } else {
                PrivatePreviewRefusal::Unavailable
            });
        }
        if self.coordinator.revision() != revision {
            return Err(PrivatePreviewRefusal::Conflict);
        }
        if !self.coordinator.preview_pair_idle() {
            return Err(PrivatePreviewRefusal::Busy);
        }
        let desired =
            crate::desired::read_desired_snapshot(self.transaction.desired_paths(), self.uid())
                .map_err(|_| PrivatePreviewRefusal::Unavailable)?;
        // The existing check owns/drops its short-lived admission lock locally.
        let readiness =
            self.restore_readiness_candidate()
                .map_err(|error| match (detailed, error) {
                    (true, RestoreAdmissionError::Busy) => PrivatePreviewRefusal::Busy,
                    (true, RestoreAdmissionError::RecoveryRequired) => {
                        PrivatePreviewRefusal::Recovery
                    }
                    _ => PrivatePreviewRefusal::Unavailable,
                })?;
        if crate::desired::read_desired_snapshot(self.transaction.desired_paths(), self.uid())
            .map_err(|_| PrivatePreviewRefusal::Unavailable)?
            != desired
        {
            return Err(PrivatePreviewRefusal::Unavailable);
        }
        Ok((readiness, desired))
    }

    /// Validate a network-backed subscription request before the caller
    /// releases the serialized owner for bounded transport work. This method
    /// performs no fetch, queue reservation, store write, or lifecycle work.
    /// The final mutation path must parse and admit the same request again.
    pub(crate) fn preflight_subscription_fetch(
        &mut self,
        request: &Value,
    ) -> Result<SubscriptionFetchPreflight, NativeOwnerError> {
        if !self.mutation_operation_known(request) {
            self.invalidate_connection_close();
        }
        let parsed = parse_subscription_mutation_request(request)?;
        let url = parsed.remote_url().ok_or(NativeOwnerError::Protocol(
            MutationProtocolError::InvalidArgument,
        ))?;
        self.check_batch_operation_id(request["params"]["operationId"].as_str())?;
        let scheduling = parsed.external_work_request()?;

        let lock = self
            .transaction
            .acquire_lock()
            .map_err(|error| match error {
                ConnectionTransactionError::Busy => NativeOwnerError::OwnershipBusy,
                _ => NativeOwnerError::OwnershipUnavailable,
            })?;
        if self.required_ownership.is_some_and(|fence| {
            fence.phase != OwnershipPhase::Rust
                || !self
                    .transaction
                    .ownership_matches(fence.phase, fence.generation)
        }) {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        if self.transaction.blocked() {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        let preflight = self.coordinator.preflight_external_work(&scheduling)?;
        drop(lock);

        match preflight {
            ExternalWorkPreflight::Ready => Ok(SubscriptionFetchPreflight::Ready(
                PreparedSubscriptionFetch {
                    url: url.to_owned(),
                },
            )),
            ExternalWorkPreflight::Replay(outcome) => {
                Ok(SubscriptionFetchPreflight::Replay(outcome))
            }
        }
    }

    /// Capture the existing subscription's private optimistic snapshot before
    /// releasing the serialized owner for provider I/O. Cached exact retries
    /// return without re-reading the store or repeating the fetch.
    pub(crate) fn preflight_subscription_refresh(
        &mut self,
        request: &Value,
    ) -> Result<SubscriptionRefreshPreflight, NativeOwnerError> {
        if !self.mutation_operation_known(request) {
            self.invalidate_connection_close();
        }
        let parsed = parse_subscription_refresh_request(request)?;
        self.check_batch_operation_id(request["params"]["operationId"].as_str())?;
        let scheduling = parsed.external_work_request()?;

        let _lock = self
            .transaction
            .acquire_lock()
            .map_err(|error| match error {
                ConnectionTransactionError::Busy => NativeOwnerError::OwnershipBusy,
                _ => NativeOwnerError::OwnershipUnavailable,
            })?;
        if self.required_ownership.is_some_and(|fence| {
            fence.phase != OwnershipPhase::Rust
                || !self
                    .transaction
                    .ownership_matches(fence.phase, fence.generation)
        }) {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        if self.transaction.blocked() {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        match self.coordinator.preflight_external_work(&scheduling)? {
            ExternalWorkPreflight::Replay(outcome) => {
                Ok(SubscriptionRefreshPreflight::Replay(outcome))
            }
            ExternalWorkPreflight::Ready => {
                let snapshot = snapshot_subscription_refresh(
                    self.transaction.store_path(),
                    self.transaction.uid(),
                    parsed.private_subscription_id(),
                )
                .map_err(|error| NativeOwnerError::Subscription(subscription_store_error(error)))?;
                Ok(SubscriptionRefreshPreflight::Ready(
                    PreparedSubscriptionRefresh { snapshot },
                ))
            }
        }
    }

    /// Classify private import input against the current store while exact native
    /// ownership and the shared private-store lock are continuously held.
    pub(crate) fn import_preview(&mut self, request: &Value) -> Result<Value, NativeOwnerError> {
        let parsed = crate::import_read_protocol::parse_import_preview_request(request)?;
        self.with_owned_read(|owner| {
            crate::private_store_transaction::validate_store_path(
                owner.transaction.store_path(), owner.transaction.uid())
                .map_err(|_| NativeOwnerError::Invariant)?;
            let original = omavless_store::read_private_utf8(
                owner.transaction.store_path(), owner.transaction.uid())
                .map_err(|_| NativeOwnerError::Invariant)?;
            let store = omavless_domain::private_store::parse_private_store(&original)
                .map_err(|_| NativeOwnerError::Invariant)?;
            if let Ok(preview) = store.preview_import(parsed.private_input()) {
                if matches!(&preview, omavless_domain::import::ImportPreview::Profile(_))
                    && !crate::profile_import_protocol::admitted_profile_input(parsed.private_input()) {
                    return Err(NativeOwnerError::Protocol(MutationProtocolError::InvalidArgument));
                }
                return Ok(preview.private_ui_value());
            }
            let plan = store.plan_local_bundle(parsed.private_input())
                .map_err(|_| crate::import_read_protocol::rejected_import(parsed.private_input())
                    .map(NativeOwnerError::ImportRejected)
                    .unwrap_or(NativeOwnerError::Protocol(MutationProtocolError::InvalidArgument)))?;
            let counts = plan.counts();
            Ok(serde_json::json!({"version":1,"kind":"bundle", "counts":{
                "accepted":counts.accepted,"duplicates":counts.duplicates,"skipped":counts.skipped},
                "skipReasons":plan.skip_reasons().value(),
                "previewFingerprint":crate::profile_bundle_protocol::fingerprint(&original, parsed.private_input())}))
        })
    }

    /// Hold exact ownership and the store lease through projection creation.
    fn with_owned_private_store<T>(
        &mut self,
        project: impl FnOnce(
            &omavless_domain::private_store::PrivateStore,
        ) -> Result<T, NativeOwnerError>,
    ) -> Result<T, NativeOwnerError> {
        self.with_owned_read(|owner| {
            crate::private_store_transaction::validate_store_path(
                owner.transaction.store_path(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            let input = omavless_store::read_private_utf8(
                owner.transaction.store_path(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            let store = omavless_domain::private_store::parse_private_store(&input)
                .map_err(|_| NativeOwnerError::Invariant)?;
            project(&store)
        })
    }

    /// Hold the migration lease and exact ownership through a bounded read.
    /// Runtime observation deliberately does not depend on parsing the store.
    fn with_owned_read<T>(
        &mut self,
        project: impl FnOnce(&mut Self) -> Result<T, NativeOwnerError>,
    ) -> Result<T, NativeOwnerError> {
        if self.retained_restore_busy() {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        let _lock = self
            .transaction
            .acquire_lock()
            .map_err(|error| match error {
                ConnectionTransactionError::Busy => NativeOwnerError::OwnershipBusy,
                _ => NativeOwnerError::OwnershipUnavailable,
            })?;
        if self.required_ownership.is_none_or(|fence| {
            fence.phase != OwnershipPhase::Rust
                || !self
                    .transaction
                    .ownership_matches(fence.phase, fence.generation)
        }) {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        let result = project(self)?;
        if self.required_ownership.is_none_or(|fence| {
            !self
                .transaction
                .ownership_matches(fence.phase, fence.generation)
        }) {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        Ok(result)
    }

    pub(crate) fn runtime_observation(
        &mut self,
        request: &Value,
    ) -> Result<Value, NativeOwnerError> {
        crate::runtime_observation::validate(request)?;
        self.with_owned_read(|owner| {
            if request["method"] == "diagnostics.setup" {
                return Ok(crate::core_diagnostics::CoreDiagnostics::setup_projection(
                    owner.host_mut().core_diagnostics(),
                ));
            }
            let desired = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            let actual = owner.actual();
            let observation = owner.host_mut().fresh_observation(&desired).ok();
            // Do not hide an independently changed desired file behind a valid
            // ownership marker, even though cooperating writers share this lock.
            let after = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            if after != desired {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
            let mut result = crate::runtime_observation::project(&desired, actual, observation);
            result["coreDiagnostics"] = serde_json::json!(owner.host_mut().core_diagnostics());
            result["coreLogHints"] = crate::core_diagnostics::CoreLogHints::projection(
                owner.host_mut().core_log_hints(),
            );
            Ok(result)
        })
    }

    /// Memory-only authorization snapshot. The detached caller checks durable
    /// ownership and desired bytes outside the dispatcher before/after I/O.
    pub(crate) fn stats_capture(&self) -> Option<crate::traffic_statistics::collection::Capture> {
        let fence = self.required_ownership?;
        if fence.phase != OwnershipPhase::Rust || self.retained_restore_busy() {
            return None;
        }
        Some(crate::traffic_statistics::collection::Capture {
            desired: self.transaction.desired_paths().clone(),
            ownership: self.transaction.cutover_paths().clone(),
            uid: self.uid(),
            revision: self.revision(),
            owner_generation: fence.generation,
        })
    }
    pub(crate) fn stats_off_context(
        &self,
        capture: &crate::traffic_statistics::collection::Capture,
    ) -> Option<crate::native_host::StatsOffContext> {
        if !self.stats_off_current(capture) {
            return None;
        }
        self.transaction.host().statistics_off_context()
    }
    pub(crate) fn stats_off_current(
        &self,
        capture: &crate::traffic_statistics::collection::Capture,
    ) -> bool {
        self.revision() == capture.revision
            && !self.retained_restore_busy()
            && self.actual() == ActualState::Disconnected
            && self.required_ownership.is_some_and(|f| {
                f.phase == OwnershipPhase::Rust && f.generation == capture.owner_generation
            })
            && self.transaction.host().statistics_off_current()
    }
    fn stats_fence(&self, capture: &crate::traffic_statistics::collection::Capture) -> bool {
        self.revision() == capture.revision
            && !self.retained_restore_busy()
            && self.actual() == crate::lifecycle::ActualState::Connected
            && self.required_ownership.is_some_and(|f| {
                f.phase == OwnershipPhase::Rust && f.generation == capture.owner_generation
            })
    }
    pub(crate) fn stats_context(
        &self,
        capture: &crate::traffic_statistics::collection::Capture,
        desired: &crate::desired::DesiredState,
    ) -> Option<crate::native_host::StatsReadContext> {
        if !self.stats_fence(capture) {
            return None;
        }
        self.transaction.host().statistics_context(desired)
    }
    pub(crate) fn stats_current(
        &self,
        capture: &crate::traffic_statistics::collection::Capture,
        desired: &crate::desired::DesiredState,
        context: &crate::native_host::StatsReadContext,
    ) -> bool {
        self.stats_fence(capture)
            && self
                .transaction
                .host()
                .statistics_context_current(desired, context)
    }

    pub(crate) fn traffic(&mut self, request: &Value) -> Result<Value, NativeOwnerError> {
        crate::traffic::validate(request)?;
        self.with_owned_read(|owner| {
            let desired = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            let sample = if desired.connected
                && owner.actual() == crate::lifecycle::ActualState::Connected
            {
                owner.host_mut().traffic_counters(&desired).ok()
            } else {
                None
            };
            let after = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            if desired != after {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
            Ok(crate::traffic::project(sample))
        })
    }

    pub(crate) fn connections(&mut self, request: &Value) -> Result<Value, NativeOwnerError> {
        crate::connections_summary::validate(request)?;
        self.with_owned_read(|owner| {
            let desired = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            let count = if desired.connected
                && owner.actual() == crate::lifecycle::ActualState::Connected
            {
                owner.host_mut().active_connection_count(&desired).ok()
            } else {
                None
            };
            let after = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            if desired != after {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
            Ok(crate::connections_summary::project(count))
        })
    }

    pub(crate) fn connection_overview(
        &mut self,
        request: &Value,
    ) -> Result<Value, NativeOwnerError> {
        crate::connection_overview::validate(request)?;
        self.with_owned_read(|owner| {
            let desired = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            let overview = if desired.connected
                && owner.actual() == crate::lifecycle::ActualState::Connected
            {
                owner.host_mut().active_connection_overview(&desired).ok()
            } else {
                None
            };
            let after = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            if desired != after {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
            Ok(crate::connection_overview::project(overview))
        })
    }

    pub(crate) fn connection_rows(&mut self, request: &Value) -> Result<Value, NativeOwnerError> {
        crate::connection_rows::validate(request)?;
        self.with_owned_read(|owner| {
            let desired = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            let rows = if desired.connected
                && owner.actual() == crate::lifecycle::ActualState::Connected
            {
                owner.host_mut().active_connection_rows(&desired).ok()
            } else {
                None
            };
            let after = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            if desired != after {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
            Ok(crate::connection_rows::project(rows))
        })
    }

    pub(crate) fn connection_details(
        &mut self,
        request: &Value,
    ) -> Result<Value, NativeOwnerError> {
        crate::connection_rows::validate_details(request)?;
        self.with_owned_read(|owner| {
            let desired = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            let rows = if desired.connected
                && owner.actual() == crate::lifecycle::ActualState::Connected
            {
                owner.host_mut().active_connection_details(&desired).ok()
            } else {
                None
            };
            let after = crate::desired::read_desired_snapshot(
                owner.transaction.desired_paths(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            if desired != after {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
            Ok(crate::connection_rows::project_details(rows))
        })
    }

    pub(crate) fn ping_plan(
        &mut self,
        request: &Value,
        deadline: std::time::Instant,
    ) -> Result<crate::tun_ping::Context, NativeOwnerError> {
        crate::tun_ping::host(request)?;
        self.with_owned_read(|owner| {
            use sha2::{Digest, Sha256};
            if owner.transaction.blocked() || owner.actual() == ActualState::ManualRecoveryRequired
            {
                return Err(NativeOwnerError::ManualRecoveryRequired);
            }
            let desired = owner.desired().map_err(|_| NativeOwnerError::Invariant)?;
            if !desired.connected || owner.actual() != ActualState::Connected {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
            crate::private_store_transaction::validate_store_path(
                owner.transaction.store_path(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            let input = omavless_store::read_private_utf8(
                owner.transaction.store_path(),
                owner.transaction.uid(),
            )
            .map_err(|_| NativeOwnerError::Invariant)?;
            omavless_domain::private_store::parse_private_store(&input)
                .map_err(|_| NativeOwnerError::Invariant)?;
            let store_digest = Sha256::digest(input.as_bytes()).into();
            let (pid, config_digest) = owner
                .host_mut()
                .route_core_identity()
                .ok_or(NativeOwnerError::OwnershipUnavailable)?;
            let binding = owner
                .host_mut()
                .ping_binding(&desired, deadline)
                .map_err(|_| NativeOwnerError::OwnershipUnavailable)?;
            if owner.desired().map_err(|_| NativeOwnerError::Invariant)? != desired {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
            Ok(crate::tun_ping::Context {
                binding,
                desired,
                store_digest,
                config_digest,
                pid,
            })
        })
    }

    pub(crate) fn custom_rules(
        &mut self,
        request: &Value,
    ) -> Result<omavless_domain::private_store::PrivateCustomRules, NativeOwnerError> {
        crate::routing_read_protocol::validate_custom_rules_request(request)?;
        self.with_owned_private_store(|store| Ok(store.custom_rules_for_editor()))
    }

    pub(crate) fn support_report(&mut self, request: &Value) -> Result<Value, NativeOwnerError> {
        crate::support_diagnostics::validate(request)?;
        self.with_owned_read(|owner| {
            let uid = owner.transaction.uid();
            let store_path = owner.transaction.store_path().to_owned();
            let desired_paths = owner.transaction.desired_paths().clone();
            crate::private_store_transaction::validate_store_path(&store_path, uid)
                .map_err(|_| NativeOwnerError::Invariant)?;
            let input = omavless_store::read_private_utf8(&store_path, uid)
                .map_err(|_| NativeOwnerError::Invariant)?;
            let store = omavless_domain::private_store::parse_private_store(&input)
                .map_err(|_| NativeOwnerError::Invariant)?;
            let desired = crate::desired::read_desired_snapshot(&desired_paths, uid)
                .map_err(|_| NativeOwnerError::Invariant)?;
            let pending = crate::pending_private_transaction::pending(&desired_paths);
            let observation = owner.host_mut().fresh_observation(&desired).ok();
            let host = owner.host_mut().support_facts(desired.connected);
            // Preserve one coherent sample even if a non-cooperating writer
            // changes private input during the bounded host read.
            if crate::desired::read_desired_snapshot(&desired_paths, uid)
                .map_err(|_| NativeOwnerError::Invariant)?
                != desired
                || omavless_store::read_private_utf8(&store_path, uid)
                    .map_err(|_| NativeOwnerError::Invariant)?
                    != input
                || crate::pending_private_transaction::pending(&desired_paths) != pending
            {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
            Ok(crate::support_diagnostics::with_host(
                crate::support_diagnostics::report(
                    store.support_projection(),
                    &desired,
                    owner.actual(),
                    pending,
                    observation,
                ),
                host,
            ))
        })
    }

    pub(crate) fn ui_snapshot(&mut self, request: &Value) -> Result<Value, NativeOwnerError> {
        crate::ui_snapshot::validate(request)?;
        let actual = self.actual();
        let desired_paths = self.transaction.desired_paths().clone();
        let uid = self.transaction.uid();
        let template_path = self
            .transaction
            .store_path()
            .parent()
            .ok_or(NativeOwnerError::Invariant)?
            .join("route-template.yaml");
        self.with_owned_private_store(|store| {
            let desired = crate::desired::read_desired_snapshot(&desired_paths, uid)
                .map_err(|_| NativeOwnerError::Invariant)?;
            let mut snapshot = crate::ui_snapshot::project(store, &desired, actual);
            snapshot["dns"]["source"] = serde_json::json!(match omavless_store::read_private_utf8(
                &template_path,
                uid
            ) {
                Ok(template) if crate::managed_template::dns_editable(&template) => "bundled",
                Ok(_) => "custom",
                Err(_) => "unavailable",
            });
            Ok(snapshot)
        })
    }

    pub(crate) fn diagnostic_snapshot(&mut self) -> Result<Vec<String>, NativeOwnerError> {
        if self.actual() == ActualState::ManualRecoveryRequired {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        if self.actual() != ActualState::Connected {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        self.with_owned_private_store(|store| {
            let fragments = store.diagnostic_private_fragments();
            // Reject the whole diagnostic, never drop private redaction inputs.
            if !omavless_mihomo::diagnostics::private_fragment_budget(&fragments) {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
            Ok(fragments)
        })
    }

    pub(crate) fn check_route(
        &mut self,
        request: &Value,
    ) -> Result<omavless_domain::route_check::PrivateRouteCheck, NativeOwnerError> {
        let query = crate::route_check_protocol::query(request)?;
        if self.actual() == ActualState::ManualRecoveryRequired {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        let desired = self.desired().map_err(|_| NativeOwnerError::Invariant)?;
        let connected = self.actual() == ActualState::Connected;
        self.with_owned_private_store(|store| {
            store
                .check_route_fast_paths(desired.mode.as_str(), connected, query)
                .map_err(|_| NativeOwnerError::Protocol(MutationProtocolError::InvalidArgument))?
                .ok_or(NativeOwnerError::OwnershipUnavailable)
        })
    }

    pub(crate) fn route_plan(
        &mut self,
        request: &Value,
    ) -> Result<crate::route_probe::Plan, NativeOwnerError> {
        match self.check_route(request) {
            Ok(result) => return Ok(crate::route_probe::Plan::Fast(result.private_ui_value())),
            Err(NativeOwnerError::OwnershipUnavailable) => (),
            Err(error) => return Err(error),
        }
        // Recheck all owner/store fences: unavailable is also used by the
        // existing fast-path API for revoked ownership, not just unmatched Rule.
        use sha2::{Digest, Sha256};
        let _lock = self
            .transaction
            .acquire_lock()
            .map_err(|error| match error {
                ConnectionTransactionError::Busy => NativeOwnerError::OwnershipBusy,
                _ => NativeOwnerError::OwnershipUnavailable,
            })?;
        if self.required_ownership.is_none_or(|fence| {
            fence.phase != OwnershipPhase::Rust
                || !self
                    .transaction
                    .ownership_matches(fence.phase, fence.generation)
        }) {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        if self.transaction.blocked() || self.actual() == ActualState::ManualRecoveryRequired {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        let desired = self.desired().map_err(|_| NativeOwnerError::Invariant)?;
        if !desired.connected
            || desired.mode.as_str() != "rule"
            || self.actual() != ActualState::Connected
        {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        crate::private_store_transaction::validate_store_path(
            self.transaction.store_path(),
            self.transaction.uid(),
        )
        .map_err(|_| NativeOwnerError::Invariant)?;
        let input = omavless_store::read_private_utf8(
            self.transaction.store_path(),
            self.transaction.uid(),
        )
        .map_err(|_| NativeOwnerError::Invariant)?;
        let store = omavless_domain::private_store::parse_private_store(&input)
            .map_err(|_| NativeOwnerError::Invariant)?;
        let query = crate::route_check_protocol::query(request)?;
        // A writer may have added a custom rule between the initial pure read
        // and this snapshot lease. Preserve the no-probe custom fast path.
        if let Some(result) = store
            .check_route_fast_paths("rule", true, query)
            .map_err(|_| NativeOwnerError::Protocol(MutationProtocolError::InvalidArgument))?
        {
            return Ok(crate::route_probe::Plan::Fast(result.private_ui_value()));
        }
        let private = store.diagnostic_private_fragments();
        if !omavless_mihomo::diagnostics::private_fragment_budget(&private) {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        let store_digest = Sha256::digest(input.as_bytes()).into();
        let (pid, config_digest) = self
            .host_mut()
            .route_core_identity()
            .ok_or(NativeOwnerError::OwnershipUnavailable)?;
        let query = omavless_domain::route_check::canonical_query(query)
            .map_err(|_| NativeOwnerError::Protocol(MutationProtocolError::InvalidArgument))?;
        Ok(crate::route_probe::Plan::Live(
            crate::route_probe::Context {
                query,
                pid,
                private,
                desired,
                store_digest,
                config_digest,
            },
        ))
    }

    pub(crate) fn profile_export(
        &mut self,
        request: &Value,
    ) -> Result<omavless_domain::private_store::PrivateCredentialExport, NativeOwnerError> {
        let parsed = crate::profile_export_protocol::parse_profile_export_request(request)?;
        self.with_owned_private_store(|store| {
            let export = store
                .profile_credential_export(parsed.private_profile_id())
                .map_err(|_| NativeOwnerError::RecordNotFound)?;
            let text = std::str::from_utf8(export.expose_private_bytes())
                .map_err(|_| NativeOwnerError::Invariant)?;
            let native = export.format()
                != omavless_domain::private_store::ProfileCredentialExportFormat::Uri;
            if text.len() > omavless_control_protocol::MAX_STRING_BYTES
                || (native && !crate::profile_import_protocol::admitted_profile_input(text))
                || (parsed.purpose() == crate::profile_export_protocol::ProfileExportPurpose::Qr
                    && export.format()
                        != omavless_domain::private_store::ProfileCredentialExportFormat::Uri)
            {
                return Err(NativeOwnerError::PrivateDataUnavailable);
            }
            Ok(export)
        })
    }

    pub(crate) fn profile_edit_input(
        &mut self,
        request: &Value,
    ) -> Result<omavless_domain::private_store::ProfileEditInput, NativeOwnerError> {
        let parsed = crate::profile_read_protocol::parse_profile_edit_input_request(request)?;
        self.with_owned_private_store(|store| {
            let input = store
                .profile_edit_input(parsed.private_profile_id())
                .map_err(|error| match error {
                    PrivateStoreError::ProfileNotFound => NativeOwnerError::RecordNotFound,
                    PrivateStoreError::SubscribedProfile => {
                        MutationProtocolError::InvalidArgument.into()
                    }
                    _ => NativeOwnerError::Invariant,
                })?;
            let native = store
                .selected_wireguard_flavor(parsed.private_profile_id())
                .map_err(|_| NativeOwnerError::Invariant)?
                .is_some();
            if input.private_input().len() > omavless_control_protocol::MAX_STRING_BYTES
                || (native
                    && !crate::profile_import_protocol::admitted_profile_input(
                        input.private_input(),
                    ))
            {
                return Err(NativeOwnerError::PrivateDataUnavailable);
            }
            Ok(input)
        })
    }

    pub(crate) fn profile_details(
        &mut self,
        request: &Value,
    ) -> Result<omavless_domain::private_store::PrivateProfileDetails, NativeOwnerError> {
        let parsed = crate::profile_read_protocol::parse_profile_details_request(request)?;
        self.with_owned_private_store(|store| {
            store
                .profile_details(parsed.private_profile_id())
                .map_err(|error| match error {
                    PrivateStoreError::ProfileNotFound => NativeOwnerError::RecordNotFound,
                    _ => NativeOwnerError::Invariant,
                })
        })
    }

    /// Read one explicit subscription editor payload while exact native
    /// ownership and the shared private-store lock are continuously held.
    pub(crate) fn subscription_edit_input(
        &mut self,
        request: &Value,
    ) -> Result<SubscriptionEditInput, NativeOwnerError> {
        let parsed = parse_subscription_edit_input_request(request)?;
        let _lock = self
            .transaction
            .acquire_lock()
            .map_err(|error| match error {
                ConnectionTransactionError::Busy => NativeOwnerError::OwnershipBusy,
                _ => NativeOwnerError::OwnershipUnavailable,
            })?;
        if self.required_ownership.is_none_or(|fence| {
            fence.phase != OwnershipPhase::Rust
                || !self
                    .transaction
                    .ownership_matches(fence.phase, fence.generation)
        }) {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        read_subscription_edit_input(
            self.transaction.store_path(),
            self.transaction.uid(),
            parsed.private_subscription_id(),
        )
        .map_err(|error| NativeOwnerError::Subscription(subscription_store_error(error)))
    }

    pub fn reconcile_startup(
        &mut self,
    ) -> Result<ConnectionTransactionOutcome, ConnectionTransactionError> {
        if self.retained_restore_busy() {
            return Err(ConnectionTransactionError::ManualRecoveryRequired);
        }
        self.invalidate_connection_close();
        self.transaction.reconcile_startup()
    }

    pub(crate) fn reconcile_startup_locked(
        &mut self,
        lock: &MigrationLock,
    ) -> Result<ConnectionTransactionOutcome, ConnectionTransactionError> {
        if self.retained_restore_busy() {
            return Err(ConnectionTransactionError::ManualRecoveryRequired);
        }
        self.invalidate_connection_close();
        self.transaction.reconcile_startup_locked(lock)
    }

    pub(crate) fn reconcile_startup_admitted(
        &mut self,
        lock: &MigrationLock,
        admission: &mut crate::startup_admission::StartupAdmission<'_, '_>,
    ) -> Result<ConnectionTransactionOutcome, ConnectionTransactionError> {
        if self.retained_restore_busy() {
            return Err(ConnectionTransactionError::ManualRecoveryRequired);
        }
        self.invalidate_connection_close();
        self.transaction.reconcile_startup_admitted(lock, admission)
    }

    fn admit(
        &mut self,
        kind: MutationKind,
        operation_id: Option<&str>,
        expected_revision: Option<u64>,
        digest: crate::mutation::MutationDigest,
    ) -> Result<Admission, NativeOwnerError> {
        #[cfg(feature = "t4-manager-actor-service")]
        if let Some(origin) = &self.native_completed_origin {
            origin
                .recheck()
                .map_err(|_| NativeOwnerError::ManualRecoveryRequired)?;
            return Err(NativeOwnerError::OwnershipBusy); // continuous original lease, no duplicate OFD wrapper
        }
        if self.retained_restore_busy() {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        self.invalidate_close_for_new_operation(operation_id);
        if let Some(fence) = self.required_ownership {
            let lock = self
                .transaction
                .acquire_lock()
                .map_err(|error| match error {
                    ConnectionTransactionError::Busy => NativeOwnerError::OwnershipBusy,
                    _ => NativeOwnerError::OwnershipUnavailable,
                })?;
            let owned = fence.phase == OwnershipPhase::Rust
                && self
                    .transaction
                    .ownership_matches(fence.phase, fence.generation);
            drop(lock);
            if !owned {
                return Err(NativeOwnerError::OwnershipUnavailable);
            }
        }
        if crate::pending_private_transaction::pending(self.transaction.desired_paths()) {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        self.schedule(kind, operation_id, expected_revision, digest)
    }

    fn schedule(
        &mut self,
        kind: MutationKind,
        operation_id: Option<&str>,
        expected_revision: Option<u64>,
        digest: crate::mutation::MutationDigest,
    ) -> Result<Admission, NativeOwnerError> {
        if self.retained_restore_busy() {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        // Historical typed alternatives share this scheduler without ordinary
        // admit. They must revoke prior close authority before publication too.
        // Ordinary admit additionally retains its earlier pre-lease revocation.
        self.invalidate_close_for_new_operation(operation_id);
        self.check_batch_operation_id(operation_id)?;
        let scheduling = MutationRequest::new(kind, operation_id, expected_revision, digest)?;
        let token = match self.coordinator.submit(scheduling)? {
            SubmitOutcome::Queued { token } => token,
            SubmitOutcome::Replay(outcome) => return Ok(Admission::Replay(outcome)),
        };
        match self.coordinator.begin_next()? {
            BeginOutcome::Started(active) if active.token == token => Ok(Admission::Execute(token)),
            BeginOutcome::Rejected {
                token: rejected,
                outcome,
            } if rejected == token => Ok(Admission::Rejected(outcome)),
            _ => Err(NativeOwnerError::Invariant),
        }
    }

    fn invalidate_close_for_new_operation(&mut self, operation_id: Option<&str>) {
        if !operation_id.is_some_and(|id| {
            self.coordinator.operation_id_in_use(id).unwrap_or(false)
                || self
                    .batch
                    .as_ref()
                    .is_some_and(|state| state.registry.has_operation_id(id))
        }) {
            self.invalidate_connection_close();
        }
    }

    fn preflight_lock(
        &mut self,
        token: MutationToken,
        family: fn(ConnectionTransactionError) -> NativeTransactionError,
    ) -> Result<LockAdmission, NativeOwnerError> {
        if self.retained_restore_busy() {
            return Err(NativeOwnerError::ManualRecoveryRequired);
        }
        match self.transaction.acquire_lock() {
            Ok(lock) => {
                // A durable interrupted preset must also fence the effect
                // boundary, not only the earlier queue/replay admission.
                if crate::pending_private_transaction::pending(self.transaction.desired_paths()) {
                    self.coordinator.abort_active_uncached(token)?;
                    return Err(NativeOwnerError::ManualRecoveryRequired);
                }
                if self.required_ownership.is_some_and(|fence| {
                    fence.phase != OwnershipPhase::Rust
                        || !self
                            .transaction
                            .ownership_matches(fence.phase, fence.generation)
                }) {
                    drop(lock);
                    self.coordinator.abort_active_uncached(token)?;
                    return Err(NativeOwnerError::OwnershipUnavailable);
                }
                Ok(LockAdmission::Locked(lock))
            }
            Err(error) => {
                self.coordinator.abort_active_uncached(token)?;
                Ok(LockAdmission::Uncached(
                    NativeOwnerExecution::UncachedPreflightFailure {
                        revision: self.coordinator.revision(),
                        error: family(error),
                    },
                ))
            }
        }
    }

    fn finish(
        &mut self,
        token: MutationToken,
        outcome: Result<NativeMutationOutcome, NativeTransactionError>,
        committed_failure: bool,
    ) -> Result<NativeOwnerExecution, NativeOwnerError> {
        if outcome
            .as_ref()
            .is_err_and(|error| error.requires_manual_recovery())
            && !self.transaction.blocked()
        {
            if matches!(outcome, Err(NativeTransactionError::Connection(_))) {
                self.transaction.block_connection();
            } else {
                self.transaction.block();
            }
        }
        let result = match outcome {
            Ok(value) if value.changed() => MutationResult::Success,
            Ok(_) => MutationResult::NoChange,
            Err(error) if committed_failure => {
                MutationResult::CommittedFailure(error.stable_code())
            }
            Err(error) => MutationResult::Failure(error.stable_code()),
        };
        let import_summary = match outcome {
            Ok(NativeMutationOutcome::Subscription(value)) => value.import_summary,
            Ok(NativeMutationOutcome::SubscriptionRefresh(value)) => value.import_summary,
            Err(NativeTransactionError::ImportRejected(summary)) => Some(summary),
            _ => None,
        };
        let stop_outcome = match outcome {
            Ok(NativeMutationOutcome::Connection(value)) => value.stop_outcome,
            Err(NativeTransactionError::Connection(
                ConnectionTransactionError::StopCleanupUnverified(stop),
            )) => Some(stop),
            Err(NativeTransactionError::Connection(
                ConnectionTransactionError::ConnectCancelled(stop),
            )) => stop,
            _ => None,
        };
        let cached =
            self.coordinator
                .finish_with_details(token, result, import_summary, stop_outcome)?;
        if cached.error != outcome.as_ref().err().map(|error| error.stable_code()) {
            return Err(NativeOwnerError::Invariant);
        }
        Ok(NativeOwnerExecution::Applied { cached, outcome })
    }

    fn blocked(
        &mut self,
        token: MutationToken,
        error: NativeTransactionError,
    ) -> Result<Option<NativeOwnerExecution>, NativeOwnerError> {
        if !self.transaction.blocked() {
            return Ok(None);
        }
        self.finish(token, Err(error), false).map(Some)
    }

    pub fn execute_connection(
        &mut self,
        request: OwnerRequest,
    ) -> Result<NativeOwnerExecution, NativeOwnerError> {
        self.execute_connection_admitted(
            request,
            &mut connection_admission::ConnectionAdmission::ordinary(),
            None,
        )
    }

    pub(crate) fn execute_socket_connect(
        &mut self,
        request: OwnerRequest,
        cancellation: &crate::connect_cancellation::Slot,
    ) -> Result<NativeOwnerExecution, NativeOwnerError> {
        self.execute_connection_admitted(
            request,
            &mut connection_admission::ConnectionAdmission::ordinary(),
            Some(cancellation),
        )
    }

    #[cfg(test)]
    pub(crate) fn execute_connection_research(
        &mut self,
        request: OwnerRequest,
        context: &mut crate::restore_executor_candidate::successor::rotation::final_review::disposition::recovery::completion::historical::HistoricalConnection<'_>,
    ) -> Result<NativeOwnerExecution, NativeOwnerError> {
        self.execute_connection_admitted(
            request,
            &mut connection_admission::ConnectionAdmission::Historical(context),
            None,
        )
    }

    fn execute_connection_admitted(
        &mut self,
        request: OwnerRequest,
        admission_context: &mut connection_admission::ConnectionAdmission<'_, '_>,
        cancellation: Option<&crate::connect_cancellation::Slot>,
    ) -> Result<NativeOwnerExecution, NativeOwnerError> {
        let (action, operation_id, expected_revision, digest) = request.into_parts();
        // A valid new typed intent revokes close authority even when its
        // historical kind/proof later refuses. Known-ID retries retain the
        // successor confirmation; neither case bypasses admission checks.
        self.invalidate_close_for_new_operation(operation_id.as_deref());
        admission_context.kind(&action)?;
        let admission = admission_context.admit(
            self,
            action.kind(),
            operation_id.as_deref(),
            expected_revision,
            digest,
        )?;
        let token = match admission {
            Admission::Execute(token) => token,
            Admission::Replay(outcome) => return Ok(NativeOwnerExecution::Replay(outcome)),
            Admission::Rejected(outcome) => return Ok(NativeOwnerExecution::Rejected(outcome)),
        };
        let blocked = admission_context.blocked(self, matches!(action, OwnerAction::Disconnect));
        if blocked {
            return self.finish(
                token,
                Err(NativeTransactionError::Connection(
                    ConnectionTransactionError::ManualRecoveryRequired,
                )),
                false,
            );
        }
        let lock = match admission_context.preflight(self, token)? {
            Ok(lock) => lock,
            Err(outcome) => return Ok(outcome),
        };
        let completion = match action {
            OwnerAction::Connect { profile_id, mode } => {
                let registration = cancellation
                    .zip(operation_id.as_deref().zip(expected_revision))
                    .map(|(slot, (operation, revision))| {
                        slot.registration(operation, revision, digest, token)
                    });
                self.transaction.connect_admitted(
                    &lock,
                    profile_id,
                    mode,
                    admission_context,
                    registration,
                )
            }
            OwnerAction::Disconnect => self
                .transaction
                .disconnect_admitted(&lock, admission_context),
            OwnerAction::SetMode { mode } => self.transaction.set_mode(&lock, mode),
        };
        admission_context.completion(&completion);
        admission_context.latch(self);
        match completion {
            Completion::Ordinary(outcome) => self.finish(
                token,
                outcome
                    .map(NativeMutationOutcome::Connection)
                    .map_err(NativeTransactionError::Connection),
                false,
            ),
            Completion::CommittedFailure(error) => {
                self.finish(token, Err(NativeTransactionError::Connection(error)), true)
            }
        }
    }

    pub fn execute_profile(
        &mut self,
        request: &Value,
    ) -> Result<NativeOwnerExecution, NativeOwnerError> {
        self.execute_profile_admitted(
            request,
            &mut profile_admission::ProfileAdmission::ordinary(),
        )
    }

    #[cfg(test)]
    pub(crate) fn execute_profile_research(
        &mut self,
        request: &Value,
        context: &mut crate::restore_executor_candidate::successor::rotation::final_review::disposition::recovery::completion::historical::HistoricalProfile<'_>,
    ) -> Result<NativeOwnerExecution, NativeOwnerError> {
        self.execute_profile_admitted(
            request,
            &mut profile_admission::ProfileAdmission::Historical(context),
        )
    }

    fn execute_profile_admitted(
        &mut self,
        request: &Value,
        context: &mut profile_admission::ProfileAdmission<'_, '_>,
    ) -> Result<NativeOwnerExecution, NativeOwnerError> {
        let parsed = parse_profile_mutation_request(request)?;
        let (mutation, operation_id, expected_revision, digest) = parsed.into_parts();
        let (kind, profile_id) = mutation_identity(&mutation);
        // Parsing stays before intent admission. Historical kind/proof refusal
        // must not leave an older captured or detached close authorized.
        self.invalidate_close_for_new_operation(operation_id.as_deref());
        context.kind(kind)?;
        let profile_id = profile_id.to_owned();
        let admission = context.admit(self, operation_id.as_deref(), expected_revision, digest)?;
        let token = match admission {
            Admission::Execute(token) => token,
            Admission::Replay(outcome) => return Ok(NativeOwnerExecution::Replay(outcome)),
            Admission::Rejected(outcome) => return Ok(NativeOwnerExecution::Rejected(outcome)),
        };
        if let Some(outcome) = context.blocked(self, token)? {
            return Ok(outcome);
        }
        let lock = match context.preflight(self, token)? {
            Ok(lock) => lock,
            Err(outcome) => return Ok(outcome),
        };
        let plan = prepare_profile_mutation(
            self.transaction.store_path(),
            self.transaction.uid(),
            mutation,
        )
        .map_err(store_error);
        let outcome = plan
            .and_then(|plan| context.apply(&mut self.transaction, &plan, kind, &profile_id, &lock));
        self.finish(
            token,
            outcome
                .map(NativeMutationOutcome::Profile)
                .map_err(NativeTransactionError::Profile),
            false,
        )
    }

    pub fn execute_routing_preset(
        &mut self,
        request: &Value,
    ) -> Result<NativeOwnerExecution, NativeOwnerError> {
        let parsed = crate::routing_preset::parse(request)?;
        let token = match self.admit(
            MutationKind::Other,
            parsed.operation_id.as_deref(),
            parsed.expected_revision,
            parsed.digest,
        )? {
            Admission::Execute(token) => token,
            Admission::Replay(outcome) => return Ok(NativeOwnerExecution::Replay(outcome)),
            Admission::Rejected(outcome) => return Ok(NativeOwnerExecution::Rejected(outcome)),
        };
        if let Some(outcome) = self.blocked(
            token,
            NativeTransactionError::Profile(ProfileTransactionError::ManualRecoveryRequired),
        )? {
            return Ok(outcome);
        }
        let lock = match self.preflight_lock(token, |error| {
            NativeTransactionError::Profile(if error == ConnectionTransactionError::Busy {
                ProfileTransactionError::Busy
            } else {
                ProfileTransactionError::Store
            })
        })? {
            LockAdmission::Locked(lock) => lock,
            LockAdmission::Uncached(outcome) => return Ok(outcome),
        };
        let outcome = crate::routing_preset::PresetPlan::prepare(
            self.transaction.store_path(),
            self.transaction.desired_paths(),
            self.transaction.uid(),
            &parsed,
        )
        .map_err(store_error)
        .and_then(|plan| {
            let paths = self.transaction.cutover_paths().clone();
            if !plan.restart_required() && crate::profile_transaction::StorePlan::changed(&plan) {
                let outcome =
                    crate::profile_transaction::commit_store_only_profile(&plan, &lock, &paths);
                return plan.finish_outcome(outcome, &lock, &paths);
            }
            let desired = self
                .transaction
                .desired()
                .map_err(|_| ProfileTransactionError::Store)?;
            let outcome = apply_transaction(
                self.transaction.lifecycle_mut(),
                &plan,
                crate::profile_transaction::ActionKind::Replace,
                &desired.profile_id,
                &lock,
                &paths,
            );
            plan.finish_outcome(outcome, &lock, &paths)
        });
        self.finish(
            token,
            outcome
                .map(NativeMutationOutcome::Profile)
                .map_err(NativeTransactionError::Profile),
            false,
        )
    }

    /// Custom rules affect the current config regardless of profile identity.
    /// Reuse active replacement compensation, with the trusted desired target.
    pub fn execute_custom_rule<G: FnMut() -> String>(
        &mut self,
        request: &Value,
        mut next_record_id: G,
    ) -> Result<NativeOwnerExecution, NativeOwnerError> {
        let parsed = crate::custom_rule_protocol::parse(request)?;
        let token = match self.admit(
            MutationKind::Other,
            parsed.operation_id.as_deref(),
            parsed.expected_revision,
            parsed.digest,
        )? {
            Admission::Execute(token) => token,
            Admission::Replay(outcome) => return Ok(NativeOwnerExecution::Replay(outcome)),
            Admission::Rejected(outcome) => return Ok(NativeOwnerExecution::Rejected(outcome)),
        };
        if let Some(outcome) = self.blocked(
            token,
            NativeTransactionError::Profile(ProfileTransactionError::ManualRecoveryRequired),
        )? {
            return Ok(outcome);
        }
        let lock = match self.preflight_lock(token, |error| {
            NativeTransactionError::Profile(if error == ConnectionTransactionError::Busy {
                ProfileTransactionError::Busy
            } else {
                ProfileTransactionError::Store
            })
        })? {
            LockAdmission::Locked(lock) => lock,
            LockAdmission::Uncached(outcome) => return Ok(outcome),
        };
        let generated_id = if matches!(
            &parsed.mutation,
            omavless_domain::private_store::CustomRuleMutation::Add { .. }
        ) {
            next_record_id()
        } else {
            String::new()
        };
        let outcome = crate::profile_mutation::prepare_custom_rule_mutation(
            self.transaction.store_path(),
            self.transaction.uid(),
            parsed.mutation,
            &generated_id,
        )
        .map_err(store_error)
        .and_then(|plan| {
            let desired = self
                .transaction
                .desired()
                .map_err(|_| ProfileTransactionError::Store)?;
            let paths = self.transaction.cutover_paths().clone();
            apply_transaction(
                self.transaction.lifecycle_mut(),
                &plan,
                crate::profile_transaction::ActionKind::Replace,
                &desired.profile_id,
                &lock,
                &paths,
            )
        });
        self.finish(
            token,
            outcome
                .map(NativeMutationOutcome::Profile)
                .map_err(NativeTransactionError::Profile),
            false,
        )
    }

    /// Add a new profile only; never replace or reconnect an existing one.
    pub fn execute_profile_import<G>(
        &mut self,
        request: &Value,
        mut next_record_id: G,
    ) -> Result<NativeOwnerExecution, NativeOwnerError>
    where
        G: FnMut() -> String,
    {
        let parsed = crate::profile_import_protocol::parse_profile_import_request(request)
            .map_err(|error| match error {
                MutationProtocolError::ImportRejected(summary) => {
                    NativeOwnerError::ImportRejected(summary)
                }
                _ => NativeOwnerError::Protocol(error),
            })?;
        let token = match self.admit(
            MutationKind::Other,
            parsed.operation_id.as_deref(),
            parsed.expected_revision,
            parsed.digest,
        )? {
            Admission::Execute(token) => token,
            Admission::Replay(outcome) => return Ok(NativeOwnerExecution::Replay(outcome)),
            Admission::Rejected(outcome) => return Ok(NativeOwnerExecution::Rejected(outcome)),
        };
        if let Some(outcome) = self.blocked(
            token,
            NativeTransactionError::Profile(ProfileTransactionError::ManualRecoveryRequired),
        )? {
            return Ok(outcome);
        }
        let lock = match self.preflight_lock(token, |error| {
            NativeTransactionError::Profile(if error == ConnectionTransactionError::Busy {
                ProfileTransactionError::Busy
            } else {
                ProfileTransactionError::Store
            })
        })? {
            LockAdmission::Locked(lock) => lock,
            LockAdmission::Uncached(outcome) => return Ok(outcome),
        };
        let profile_id = next_record_id();
        let outcome = crate::profile_mutation::prepare_profile_import(
            self.transaction.store_path(),
            self.transaction.uid(),
            &profile_id,
            &parsed.name,
            &parsed.input,
        )
        .map_err(store_error)
        .and_then(|plan| {
            crate::profile_transaction::commit_store_only_profile(
                &plan,
                &lock,
                self.transaction.cutover_paths(),
            )
        });
        self.finish(
            token,
            outcome
                .map(NativeMutationOutcome::Profile)
                .map_err(NativeTransactionError::Profile),
            false,
        )
    }

    /// Commit a confirmed local snapshot through the existing store-only owner.
    pub fn execute_profile_bundle<G>(
        &mut self,
        request: &Value,
        next_record_id: G,
    ) -> Result<NativeOwnerExecution, NativeOwnerError>
    where
        G: FnMut() -> String,
    {
        let parsed = crate::profile_bundle_protocol::parse(request)?;
        let token = match self.admit(
            MutationKind::Other,
            Some(&parsed.operation_id),
            Some(parsed.revision),
            parsed.digest,
        )? {
            Admission::Execute(token) => token,
            Admission::Replay(outcome) => return Ok(NativeOwnerExecution::Replay(outcome)),
            Admission::Rejected(outcome) => return Ok(NativeOwnerExecution::Rejected(outcome)),
        };
        if let Some(outcome) = self.blocked(
            token,
            NativeTransactionError::Profile(ProfileTransactionError::ManualRecoveryRequired),
        )? {
            return Ok(outcome);
        }
        let lock = match self.preflight_lock(token, |error| {
            NativeTransactionError::Profile(if error == ConnectionTransactionError::Busy {
                ProfileTransactionError::Busy
            } else {
                ProfileTransactionError::Store
            })
        })? {
            LockAdmission::Locked(lock) => lock,
            LockAdmission::Uncached(outcome) => return Ok(outcome),
        };
        let outcome = crate::profile_mutation::prepare_confirmed_local_bundle(
            self.transaction.store_path(),
            self.transaction.uid(),
            &parsed.input,
            next_record_id,
            &parsed.fingerprint,
        )
        .map_err(store_error)
        .and_then(|(plan, _counts)| {
            if !plan.changed() {
                return plan
                    .commit_locked(&lock, self.transaction.cutover_paths())
                    .map_err(store_error)
                    .map(|_| crate::profile_transaction::ProfileMutationOutcome {
                        changed: false,
                    });
            }
            crate::profile_transaction::commit_store_only_profile(
                &plan,
                &lock,
                self.transaction.cutover_paths(),
            )
        });
        self.finish(
            token,
            outcome
                .map(NativeMutationOutcome::Profile)
                .map_err(NativeTransactionError::Profile),
            false,
        )
    }

    /// Execute one subscription mutation with injected trusted ID and time
    /// sources. The concrete transport is bounded and credential-private; no
    /// network work occurs while the shared Python/Rust migration lock is held.
    pub fn execute_subscription<T, G, N>(
        &mut self,
        request: &Value,
        transport: &T,
        mut next_record_id: G,
        now_millis: N,
    ) -> Result<NativeOwnerExecution, NativeOwnerError>
    where
        T: SubscriptionTransport,
        G: FnMut() -> String,
        N: FnOnce() -> u64,
    {
        let parsed = parse_subscription_mutation_request(request)?;
        let (intent, operation_id, expected_revision, digest) = parsed.into_parts();
        let admission = self.admit(
            MutationKind::Other,
            operation_id.as_deref(),
            expected_revision,
            digest,
        )?;
        let token = match admission {
            Admission::Execute(token) => token,
            Admission::Replay(outcome) => return Ok(NativeOwnerExecution::Replay(outcome)),
            Admission::Rejected(outcome) => return Ok(NativeOwnerExecution::Rejected(outcome)),
        };
        if let Some(outcome) = self.blocked(
            token,
            NativeTransactionError::Subscription(
                SubscriptionTransactionError::ManualRecoveryRequired,
            ),
        )? {
            return Ok(outcome);
        }

        let mut import_summary = None;
        let mutation_and_lock = match intent {
            SubscriptionMutationIntent::Add { name, url } => {
                // Reject an already-busy store owner before issuing a remote
                // request, then release the lease for the bounded fetch.
                let preflight = match self.preflight_lock(token, |error| {
                    NativeTransactionError::Subscription(subscription_lock_error(error))
                })? {
                    LockAdmission::Locked(lock) => lock,
                    LockAdmission::Uncached(outcome) => return Ok(outcome),
                };
                drop(preflight);
                let body = match transport.fetch(&url) {
                    Ok(body) => body,
                    Err(_error) => {
                        return self.finish(
                            token,
                            Err(NativeTransactionError::Subscription(
                                SubscriptionTransactionError::Transport,
                            )),
                            false,
                        );
                    }
                };
                let feed = match decode_subscription_feed(body) {
                    Ok(feed) => feed,
                    Err(error) => {
                        let rejected = match error {
                            omavless_domain::subscription_feed::SubscriptionFeedError::Rejected(
                                summary,
                            ) => NativeTransactionError::ImportRejected(summary),
                            _ => NativeTransactionError::Subscription(
                                SubscriptionTransactionError::Transport,
                            ),
                        };
                        return self.finish(token, Err(rejected), false);
                    }
                };
                let subscription_id = next_record_id();
                import_summary = Some(feed.import_summary());
                let entries = feed.into_private_entries(&mut next_record_id);
                let lock = match self.preflight_lock(token, |error| {
                    NativeTransactionError::Subscription(subscription_lock_error(error))
                })? {
                    LockAdmission::Locked(lock) => lock,
                    LockAdmission::Uncached(outcome) => return Ok(outcome),
                };
                (
                    SubscriptionMutation::Add {
                        subscription_id,
                        name,
                        url,
                        entries,
                        updated_at: now_millis(),
                    },
                    lock,
                )
            }
            SubscriptionMutationIntent::Update {
                subscription_id,
                name,
                url,
            } => {
                let preflight = match self.preflight_lock(token, |error| {
                    NativeTransactionError::Subscription(subscription_lock_error(error))
                })? {
                    LockAdmission::Locked(lock) => lock,
                    LockAdmission::Uncached(outcome) => return Ok(outcome),
                };
                drop(preflight);
                let body = match transport.fetch(&url) {
                    Ok(body) => body,
                    Err(_error) => {
                        return self.finish(
                            token,
                            Err(NativeTransactionError::Subscription(
                                SubscriptionTransactionError::Transport,
                            )),
                            false,
                        );
                    }
                };
                let feed = match decode_subscription_feed(body) {
                    Ok(feed) => feed,
                    Err(error) => {
                        let rejected = match error {
                            omavless_domain::subscription_feed::SubscriptionFeedError::Rejected(
                                summary,
                            ) => NativeTransactionError::ImportRejected(summary),
                            _ => NativeTransactionError::Subscription(
                                SubscriptionTransactionError::Transport,
                            ),
                        };
                        return self.finish(token, Err(rejected), false);
                    }
                };
                import_summary = Some(feed.import_summary());
                let entries = feed.into_private_entries(&mut next_record_id);
                let lock = match self.preflight_lock(token, |error| {
                    NativeTransactionError::Subscription(subscription_lock_error(error))
                })? {
                    LockAdmission::Locked(lock) => lock,
                    LockAdmission::Uncached(outcome) => return Ok(outcome),
                };
                (
                    SubscriptionMutation::Update {
                        subscription_id,
                        name,
                        url,
                        entries,
                        updated_at: now_millis(),
                    },
                    lock,
                )
            }
            SubscriptionMutationIntent::Delete { subscription_id } => {
                let lock = match self.preflight_lock(token, |error| {
                    NativeTransactionError::Subscription(subscription_lock_error(error))
                })? {
                    LockAdmission::Locked(lock) => lock,
                    LockAdmission::Uncached(outcome) => return Ok(outcome),
                };
                (SubscriptionMutation::Delete { subscription_id }, lock)
            }
        };

        let (mutation, _lock) = mutation_and_lock;
        let active_service = match self.transaction.lifecycle_mut().observe_active_service() {
            Ok(active) => active,
            Err(error) => {
                return self.finish(
                    token,
                    Err(NativeTransactionError::Subscription(
                        subscription_lifecycle_error(error),
                    )),
                    false,
                );
            }
        };
        let outcome = commit_subscription_mutation(
            self.transaction.store_path(),
            self.transaction.uid(),
            mutation,
            SubscriptionMutationContext {
                active_service,
                incomplete_feed: import_summary.is_some_and(|summary| summary.skipped > 0),
            },
        )
        .map(|mut value| {
            value.import_summary = import_summary;
            value
        })
        .map_err(subscription_store_error);
        self.finish(
            token,
            outcome
                .map(NativeMutationOutcome::Subscription)
                .map_err(NativeTransactionError::Subscription),
            false,
        )
    }

    /// Re-admit one request after its bounded provider fetch completed outside
    /// the serialized owner. The normal subscription transaction performs all
    /// ownership, replay, revision, lock, decode and commit checks again; the
    /// in-memory transport can be consumed at most once.
    pub(crate) fn execute_fetched_subscription<G, N>(
        &mut self,
        request: &Value,
        preflight_revision: u64,
        fetched: Result<PrivateSubscriptionBody, SubscriptionTransportError>,
        next_record_id: G,
        now_millis: N,
    ) -> Result<NativeOwnerExecution, NativeOwnerError>
    where
        G: FnMut() -> String,
        N: FnOnce() -> u64,
    {
        let parsed = parse_subscription_mutation_request(request)?;
        self.check_batch_operation_id(request["params"]["operationId"].as_str())?;
        let scheduling = parsed.external_work_request()?;
        match self.coordinator.preflight_external_work(&scheduling)? {
            ExternalWorkPreflight::Replay(outcome) => {
                return Ok(NativeOwnerExecution::Replay(outcome));
            }
            ExternalWorkPreflight::Ready => {}
        }
        if self.coordinator.revision() != preflight_revision {
            return Err(NativeOwnerError::Coordinator(
                CoordinatorError::RevisionConflict,
            ));
        }
        let transport = FetchedSubscriptionTransport(RefCell::new(Some(fetched)));
        self.execute_subscription(request, &transport, next_record_id, now_millis)
    }

    /// Re-admit and commit a single subscription refresh after provider I/O
    /// completed outside the serialized owner and migration lock.
    pub(crate) fn execute_fetched_subscription_refresh<G, N>(
        &mut self,
        request: &Value,
        preflight_revision: u64,
        prepared: PreparedSubscriptionRefresh,
        fetched: Result<PrivateSubscriptionBody, SubscriptionTransportError>,
        mut next_record_id: G,
        now_millis: N,
    ) -> Result<NativeOwnerExecution, NativeOwnerError>
    where
        G: FnMut() -> String,
        N: FnOnce() -> u64,
    {
        let parsed = parse_subscription_refresh_request(request)?;
        self.check_batch_operation_id(request["params"]["operationId"].as_str())?;
        let scheduling = parsed.external_work_request()?;
        match self.coordinator.preflight_external_work(&scheduling)? {
            ExternalWorkPreflight::Replay(outcome) => {
                return Ok(NativeOwnerExecution::Replay(outcome));
            }
            ExternalWorkPreflight::Ready => {}
        }
        if self.coordinator.revision() != preflight_revision {
            return Err(NativeOwnerError::Coordinator(
                CoordinatorError::RevisionConflict,
            ));
        }
        let (_subscription_id, operation_id, expected_revision, digest) = parsed.into_parts();
        let admission = self.admit(
            MutationKind::Other,
            operation_id.as_deref(),
            expected_revision,
            digest,
        )?;
        let token = match admission {
            Admission::Execute(token) => token,
            Admission::Replay(outcome) => return Ok(NativeOwnerExecution::Replay(outcome)),
            Admission::Rejected(outcome) => return Ok(NativeOwnerExecution::Rejected(outcome)),
        };
        if let Some(outcome) = self.blocked(
            token,
            NativeTransactionError::Subscription(
                SubscriptionTransactionError::ManualRecoveryRequired,
            ),
        )? {
            return Ok(outcome);
        }
        let body = match fetched {
            Ok(body) => body,
            Err(_error) => {
                return self.finish(
                    token,
                    Err(NativeTransactionError::Subscription(
                        SubscriptionTransactionError::Transport,
                    )),
                    false,
                );
            }
        };
        let feed = match decode_subscription_feed(body) {
            Ok(feed) => feed,
            Err(error) => {
                let rejected = match error {
                    omavless_domain::subscription_feed::SubscriptionFeedError::Rejected(
                        summary,
                    ) => NativeTransactionError::ImportRejected(summary),
                    _ => NativeTransactionError::Subscription(
                        SubscriptionTransactionError::Transport,
                    ),
                };
                return self.finish(token, Err(rejected), false);
            }
        };
        let skipped = feed.import_summary().skipped;
        let import_summary = Some(feed.import_summary());
        let entries = feed.into_private_entries(&mut next_record_id);
        let lock = match self.preflight_lock(token, |error| {
            NativeTransactionError::Subscription(subscription_lock_error(error))
        })? {
            LockAdmission::Locked(lock) => lock,
            LockAdmission::Uncached(outcome) => return Ok(outcome),
        };
        let outcome = commit_subscription_refresh(
            self.transaction.store_path(),
            self.transaction.uid(),
            prepared.snapshot,
            entries,
            now_millis(),
            skipped,
        )
        .map(|mut value| {
            value.import_summary = import_summary;
            value
        })
        .map_err(subscription_store_error);
        drop(lock);
        self.finish(
            token,
            outcome
                .map(NativeMutationOutcome::SubscriptionRefresh)
                .map_err(NativeTransactionError::Subscription),
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cutover::CutoverPaths;
    use crate::desired::{DesiredState, OwnedObservation, RoutingMode, write_desired};
    use crate::lifecycle::HostStepError;
    use crate::mutation::MutationDigest;
    use crate::subscription_transport::SubscriptionTransportError;
    use omavless_domain::subscription_feed::PrivateSubscriptionBody;
    use serde_json::json;
    use std::cell::Cell;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    const PROFILE: &str = "00000000-0000-4000-8000-000000000001";
    const SUBSCRIPTION: &str = "10000000-0000-4000-8000-000000000001";
    const SUBSCRIPTION_PROFILE: &str = "20000000-0000-4000-8000-000000000001";
    const SUBSCRIPTION_URL: &str = "https://provider.invalid/private-token";
    const SUBSCRIPTION_BODY: &str =
        "vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?security=none&type=tcp#Managed";

    struct FakeTransport {
        body: Option<&'static [u8]>,
        calls: Cell<usize>,
        lock_probe: Option<(CutoverPaths, u32)>,
        lock_was_free: Cell<bool>,
    }

    impl FakeTransport {
        fn success(owner: &OfflineNativeCoordinator<FakeHost>) -> Self {
            Self {
                body: Some(SUBSCRIPTION_BODY.as_bytes()),
                calls: Cell::new(0),
                lock_probe: Some((
                    owner.transaction.cutover_paths().clone(),
                    owner.transaction.uid(),
                )),
                lock_was_free: Cell::new(false),
            }
        }

        fn failure() -> Self {
            Self {
                body: None,
                calls: Cell::new(0),
                lock_probe: None,
                lock_was_free: Cell::new(false),
            }
        }
    }

    impl SubscriptionTransport for FakeTransport {
        fn fetch(&self, _url: &str) -> Result<PrivateSubscriptionBody, SubscriptionTransportError> {
            self.calls.set(self.calls.get() + 1);
            if let Some((paths, uid)) = &self.lock_probe {
                let probe = MigrationLock::acquire(paths, *uid)
                    .expect("subscription fetch ran while the migration lock was held");
                self.lock_was_free.set(true);
                drop(probe);
            }
            self.body
                .map(|body| PrivateSubscriptionBody::from_bytes(body.to_vec()).unwrap())
                .ok_or(SubscriptionTransportError::Unavailable)
        }
    }

    fn empty() -> OwnedObservation {
        OwnedObservation {
            service_active: false,
            controller_ready: false,
            core_count: 0,
            tun_count: 0,
            active_profile_matches: false,
        }
    }

    fn healthy() -> OwnedObservation {
        OwnedObservation {
            service_active: true,
            controller_ready: true,
            core_count: 1,
            tun_count: 1,
            active_profile_matches: true,
        }
    }

    struct FakeHost {
        observation: OwnedObservation,
        fail_stop: bool,
        fail_starts: usize,
        calls: usize,
        observation_calls: usize,
        support_observation: Option<crate::lifecycle::NativeLocalObservation>,
        support_read_change: Option<(PathBuf, Vec<u8>)>,
        support_late_read_change: Option<(usize, PathBuf, Vec<u8>)>,
        support_observation_calls: usize,
        diagnostic_reader: Option<crate::core_diagnostics::DiagnosticReader>,
        auxiliary: std::sync::Arc<crate::auxiliary_core::AuxiliarySlot>,
    }

    impl LifecycleHost for FakeHost {
        fn auxiliary_slot(&self) -> Option<std::sync::Arc<crate::auxiliary_core::AuxiliarySlot>> {
            Some(std::sync::Arc::clone(&self.auxiliary))
        }
        fn core_diagnostics(&self) -> Option<crate::core_diagnostics::CoreDiagnostics> {
            self.diagnostic_reader
                .as_ref()
                .map(|reader| reader.snapshot())
        }
        fn fresh_observation(
            &mut self,
            _desired: &DesiredState,
        ) -> Result<crate::lifecycle::NativeLocalObservation, HostStepError> {
            self.support_observation_calls += 1;
            if let Some((path, bytes)) = self.support_read_change.take() {
                fs::write(path, bytes).unwrap();
            }
            if self
                .support_late_read_change
                .as_ref()
                .is_some_and(|(call, _, _)| *call == self.support_observation_calls)
            {
                let (_, path, bytes) = self.support_late_read_change.take().unwrap();
                fs::write(path, bytes).unwrap();
            }
            self.support_observation.ok_or(HostStepError::Observation)
        }
        fn validate_startup(&mut self, _desired: &DesiredState) -> Result<(), HostStepError> {
            if self.fail_stop {
                Err(HostStepError::Prepare)
            } else {
                Ok(())
            }
        }
        fn observe(&mut self, _desired: &DesiredState) -> Result<OwnedObservation, HostStepError> {
            self.calls += 1;
            self.observation_calls += 1;
            Ok(self.observation)
        }

        fn prepare(&mut self, _desired: &DesiredState) -> Result<(), HostStepError> {
            self.calls += 1;
            Ok(())
        }

        fn start_prepared(&mut self) -> Result<(), HostStepError> {
            self.calls += 1;
            if self.fail_starts > 0 {
                self.fail_starts -= 1;
                return Err(HostStepError::Start);
            }
            self.observation = healthy();
            Ok(())
        }

        fn commit_prepared(&mut self) -> Result<(), HostStepError> {
            self.calls += 1;
            Ok(())
        }

        fn stop_owned(&mut self) -> Result<(), HostStepError> {
            self.calls += 1;
            if self.fail_stop {
                return Err(HostStepError::Stop);
            }
            self.observation = empty();
            Ok(())
        }

        fn discard_prepared(&mut self) -> Result<(), HostStepError> {
            self.calls += 1;
            Ok(())
        }
    }

    fn fixture_under(
        parent: &Path,
        label: &str,
    ) -> (PathBuf, PathBuf, OfflineNativeCoordinator<FakeHost>) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = parent.join(format!(
            "omavless-native-coordinator-{label}-{}-{nonce}",
            std::process::id()
        ));
        let config = root.join("config");
        let runtime = root.join("runtime");
        let state = root.join("state");
        for path in [&root, &config, &runtime, &state] {
            fs::create_dir_all(path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let uid = fs::metadata(&root).unwrap().uid();
        let store_path = config.join("profiles.json");
        let store = json!({
            "version": 3,
            "activeId": "",
            "lastId": "",
            "profiles": [{
                "id": PROFILE,
                "name": "Example",
                "uri": "vless://11111111-1111-4111-8111-111111111111@192.0.2.1:443?security=none&type=tcp#Example",
                "protocol": "vless",
                "favorite": false
            }],
            "subscriptions": [],
            "routingPreset": "custom",
            "customRules": [],
            "rulesUpdatedAt": 0,
            "startupConfigured": true,
            "startup": {"enabled": false, "target": "last", "profileId": "", "mode": "rule"},
            "onboardingComplete": true
        });
        fs::write(&store_path, serde_json::to_vec(&store).unwrap()).unwrap();
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o600)).unwrap();
        let desired_paths = DesiredPaths::below(&state);
        write_desired(
            &desired_paths,
            uid,
            &DesiredState {
                schema_version: 1,
                generation: 0,
                connected: false,
                profile_id: String::new(),
                mode: RoutingMode::Rule,
            },
        )
        .unwrap();
        let cutover = CutoverPaths::below(&runtime, &state, uid);
        let owner = OfflineNativeCoordinator::new(
            FakeHost {
                observation: empty(),
                fail_stop: false,
                fail_starts: 0,
                calls: 0,
                observation_calls: 0,
                support_observation: None,
                support_read_change: None,
                support_late_read_change: None,
                support_observation_calls: 0,
                diagnostic_reader: None,
                auxiliary: std::sync::Arc::default(),
            },
            desired_paths,
            &store_path,
            cutover,
            uid,
        );
        (root, store_path, owner)
    }

    fn fixture(label: &str) -> (PathBuf, PathBuf, OfflineNativeCoordinator<FakeHost>) {
        fixture_under(&std::env::temp_dir(), label)
    }

    #[test]
    fn ordinary_owner_native_preview_cancel_and_confirmed_import_have_no_connection_effects() {
        let (root, path, mut owner) = support_fixture("native-data-fence");
        let original = fs::read(&path).unwrap();
        let desired_path = owner.transaction.desired_paths().file.clone();
        let desired = fs::read(&desired_path).unwrap();
        let native = "[Interface]\nPrivateKey = BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=\nAddress = 10.8.0.2/32\n[Peer]\nPublicKey = CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 192.0.2.2:51820\n";
        let request = |method: &str, params: Value| json!({"api":"omavless.control","version":1,"id":"native-fence","method":method,"params":params});
        assert!(
            owner
                .import_preview(&request("imports.classify", json!({"input":native})))
                .is_ok()
        );
        assert!(fs::read(&path).unwrap() == original);
        assert_eq!(owner.revision(), 0);
        let mut generated = 0;
        let save = request(
            "profiles.import",
            json!({"name":"Native","input":native,"operationId":"native-save","expectedRevision":0}),
        );
        applied(
            owner
                .execute_profile_import(&save, || {
                    generated += 1;
                    "00000000-0000-4000-8000-000000000002".into()
                })
                .unwrap(),
        );
        assert_eq!(generated, 1);
        let after_save = fs::read(&path).unwrap();
        assert!(matches!(
            owner
                .execute_profile_import(&save, || panic!("replay generated a new id"))
                .unwrap(),
            NativeOwnerExecution::Replay(_)
        ));
        assert!(fs::read(&path).unwrap() == after_save);
        applied(owner
                .execute_profile(&request(
                    "profiles.replace",
                    json!({"profileId":PROFILE,"name":"Replaced","input":native,"expectedRevision":1})
                )).unwrap());
        let bytes = fs::read(&path).unwrap();
        let doc: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(doc["version"], 4);
        assert_eq!(doc["profiles"][0]["protocol"], "wireguard");
        assert!(fs::read(&desired_path).unwrap() == desired);
        assert_eq!(owner.revision(), 2);
        let file = owner
            .profile_export(&request(
                "profiles.export",
                json!({"profileId":PROFILE,"purpose":"file"}),
            ))
            .unwrap();
        assert_eq!(
            file.format(),
            omavless_domain::private_store::ProfileCredentialExportFormat::WireGuardConfig
        );
        let content = std::str::from_utf8(file.expose_private_bytes()).unwrap();
        assert!(content.contains("[Interface]"));
        assert!(crate::profile_import_protocol::admitted_profile_input(
            content
        ));
        assert_eq!(
            owner
                .profile_export(&request(
                    "profiles.export",
                    json!({"profileId":PROFILE,"purpose":"qr"})
                ))
                .err()
                .unwrap()
                .stable_code(),
            StableErrorCode::CapabilityUnavailable
        );
        assert!(
            owner
                .profile_edit_input(&request(
                    "profiles.edit_input",
                    json!({"profileId":PROFILE})
                ))
                .is_ok()
        );
        assert!(fs::read(&desired_path).unwrap() == desired);
        // Only read-only target observation is allowed for inactive replacement.
        assert!(owner.host_mut().calls <= 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_uri_private_reads_preserve_exact_whitespace_fragment_bytes() {
        let (root, path, mut owner) = support_fixture("legacy-uri-private-read");
        let uri = "trojan://synthetic@192.0.2.1:443#Legacy Label";
        let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        doc["profiles"][0]["uri"] = uri.into();
        doc["profiles"][0]["protocol"] = "trojan".into();
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let before = fs::read(&path).unwrap();
        let request = |method: &str, params: Value| json!({"api":"omavless.control","version":1,"id":"legacy-read","method":method,"params":params});
        for purpose in ["file", "qr"] {
            let export = owner
                .profile_export(&request(
                    "profiles.export",
                    json!({"profileId":PROFILE,"purpose":purpose}),
                ))
                .unwrap();
            assert!(export.expose_private_bytes() == uri.as_bytes());
        }
        let edit = owner
            .profile_edit_input(&request(
                "profiles.edit_input",
                json!({"profileId":PROFILE}),
            ))
            .unwrap();
        assert!(edit.private_input() == uri);
        assert!(fs::read(&path).unwrap() == before);
        assert_eq!(owner.revision(), 0);
        assert_eq!(owner.host_mut().calls, 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restored_oversized_native_profile_refuses_private_reads_without_rewriting_store() {
        let (root, path, mut owner) = support_fixture("oversized-native-read");
        let original = fs::read_to_string(&path).unwrap();
        let input = crate::profile_import_protocol::tests::oversized_native_fixture();
        let id = "00000000-0000-4000-8000-000000000002";
        let plan =
            omavless_domain::private_store::apply_profile_import(&original, id, "Large", &input)
                .unwrap();
        fs::write(&path, plan.payload()).unwrap();
        let before = fs::read(&path).unwrap();
        for (method, params) in [
            ("profiles.export", json!({"profileId":id,"purpose":"file"})),
            ("profiles.export", json!({"profileId":id,"purpose":"qr"})),
            ("profiles.edit_input", json!({"profileId":id})),
        ] {
            let request = json!({"api":"omavless.control","version":1,"id":"large","method":method,"params":params});
            let code = if method == "profiles.export" {
                owner.profile_export(&request).err().unwrap().stable_code()
            } else {
                owner
                    .profile_edit_input(&request)
                    .err()
                    .unwrap()
                    .stable_code()
            };
            assert_eq!(code, StableErrorCode::CapabilityUnavailable);
            assert!(fs::read(&path).unwrap() == before);
            assert_eq!(owner.revision(), 0);
        }
        assert_eq!(owner.host_mut().calls, 0);
        fs::remove_dir_all(root).unwrap();
    }

    fn support_fixture_under(
        parent: &Path,
        label: &str,
    ) -> (PathBuf, PathBuf, OfflineNativeCoordinator<FakeHost>) {
        let (root, store, mut owner) = fixture_under(parent, label);
        let paths = owner.transaction.cutover_paths();
        fs::create_dir_all(&paths.state_directory).unwrap();
        fs::set_permissions(&paths.state_directory, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            &paths.ownership_marker,
            br#"{"schemaVersion":1,"generation":2,"phase":"rust"}"#,
        )
        .unwrap();
        fs::set_permissions(&paths.ownership_marker, fs::Permissions::from_mode(0o600)).unwrap();
        owner.required_ownership = Some(OwnershipFence {
            phase: OwnershipPhase::Rust,
            generation: 2,
        });
        (root, store, owner)
    }

    fn support_fixture(label: &str) -> (PathBuf, PathBuf, OfflineNativeCoordinator<FakeHost>) {
        support_fixture_under(&std::env::temp_dir(), label)
    }

    fn private_support_fixture(
        label: &str,
    ) -> (PathBuf, PathBuf, OfflineNativeCoordinator<FakeHost>) {
        let home = std::env::var_os("HOME").expect("private restore fixture needs home");
        support_fixture_under(Path::new(&home), label)
    }

    fn empty_local_observation() -> crate::lifecycle::NativeLocalObservation {
        crate::lifecycle::NativeLocalObservation {
            owned_core_running: false,
            visible_mihomo_count: 0,
            owned_auxiliary_mihomo_count: 0,
            visible_tun_count: 0,
            managed_tun_count: 0,
            owned_controller_config_verified: false,
            desired_profile_matches_owned: false,
        }
    }

    #[test]
    fn inactive_restore_preflight_requires_exact_idle_disconnected_owner() {
        use super::restore_candidate::{RestoreAdmissionError, RestoreReadiness};

        let (root, _, mut owner) = support_fixture("restore-readiness");
        // A foreign VPN is observation, not authority to mutate or stop it.
        owner.host_mut().support_observation = Some(crate::lifecycle::NativeLocalObservation {
            visible_mihomo_count: 1,
            visible_tun_count: 1,
            ..empty_local_observation()
        });
        assert_eq!(
            owner.restore_readiness_candidate(),
            Ok(RestoreReadiness {
                revision: 0,
                desired_generation: 0,
                owner_generation: 2,
            })
        );

        owner.host_mut().support_observation = None;
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::ObservationUnavailable)
        );
        owner.host_mut().support_observation = Some(empty_local_observation());
        for observed in [
            crate::lifecycle::NativeLocalObservation {
                owned_core_running: true,
                ..empty_local_observation()
            },
            crate::lifecycle::NativeLocalObservation {
                managed_tun_count: 1,
                ..empty_local_observation()
            },
            crate::lifecycle::NativeLocalObservation {
                owned_auxiliary_mihomo_count: 1,
                ..empty_local_observation()
            },
        ] {
            owner.host_mut().support_observation = Some(observed);
            assert_eq!(
                owner.restore_readiness_candidate(),
                Err(RestoreAdmissionError::NotDisconnected)
            );
        }
        owner.host_mut().support_observation = Some(empty_local_observation());

        let mut desired = owner.desired().unwrap();
        desired.connected = true;
        desired.profile_id = PROFILE.to_owned();
        desired.generation = 1;
        write_desired(owner.transaction.desired_paths(), owner.uid(), &desired).unwrap();
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::NotDisconnected)
        );
        desired = DesiredState::default();
        write_desired(owner.transaction.desired_paths(), owner.uid(), &desired).unwrap();

        fs::write(
            owner
                .transaction
                .desired_paths()
                .directory
                .join("routing-preset.pending.json"),
            b"pending",
        )
        .unwrap();
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::RecoveryRequired)
        );
        fs::remove_file(
            owner
                .transaction
                .desired_paths()
                .directory
                .join("routing-preset.pending.json"),
        )
        .unwrap();
        owner
            .initialize_batch_operations("synthetic-owner")
            .unwrap();
        owner.batch.as_mut().unwrap().stopped = true;
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::RecoveryRequired)
        );
        owner.batch.as_mut().unwrap().stopped = false;

        let active = owner.host_mut().auxiliary.reserve().unwrap();
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::Busy)
        );
        drop(active);
        fs::write(
            &owner.transaction.cutover_paths().ownership_marker,
            br#"{"schemaVersion":1,"generation":3,"phase":"rust"}"#,
        )
        .unwrap();
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::OwnershipUnavailable)
        );
        fs::write(
            &owner.transaction.cutover_paths().ownership_marker,
            br#"{"schemaVersion":1,"generation":2,"phase":"rust"}"#,
        )
        .unwrap();
        owner.transaction.block();
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::RecoveryRequired)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inactive_restore_preflight_is_not_a_reservation() {
        use super::restore_candidate::RestoreAdmissionError;

        let (root, _, mut owner) = support_fixture("restore-stale-preview");
        owner.host_mut().support_observation = Some(empty_local_observation());
        let preview = owner.restore_readiness_candidate().unwrap();
        assert_eq!(preview.revision, 0);
        owner.host_mut().support_read_change = Some((
            owner.transaction.desired_paths().file.clone(),
            b"{}".to_vec(),
        ));
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::ObservationUnavailable)
        );
        // This stale preview is not a token that could authorize a write.
        assert_eq!(preview.owner_generation, 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inactive_restore_preflight_refuses_queued_and_active_work() {
        use super::restore_candidate::RestoreAdmissionError;

        let (root, _, mut owner) = support_fixture("restore-work-fence");
        owner.host_mut().support_observation = Some(empty_local_observation());
        let request = MutationRequest::new(
            MutationKind::Other,
            Some("synthetic-restore-fence"),
            Some(0),
            MutationDigest::from_semantic_bytes(b"synthetic-restore-fence"),
        )
        .unwrap();
        owner.coordinator.submit(request).unwrap();
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::Busy)
        );
        assert!(matches!(
            owner.coordinator.begin_next().unwrap(),
            BeginOutcome::Started(_)
        ));
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::Busy)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inactive_restore_preview_separates_backup_authentication_from_owner_readiness() {
        use super::restore_candidate::{RestoreAdmissionError, RestoreReadiness};
        use crate::backup_destination_candidate::{BackupPreview, ReadError};

        let (root, store, mut owner) = private_support_fixture("restore-preview");
        owner.host_mut().support_observation = Some(empty_local_observation());
        let before = fs::read(&store).unwrap();
        let desired_before = fs::read(&owner.transaction.desired_paths().file).unwrap();
        let backup = root.join("synthetic.ovb");
        let passphrase = b"synthetic passphrase only";
        let portable_store = br#"{"version":3,"profiles":[],"subscriptions":[],"activeId":"","lastId":"","routingPreset":"roscomvpn-default","customRules":[],"rulesUpdatedAt":0,"startup":{"enabled":false,"target":"last","profileId":"","mode":"rule"},"startupConfigured":true,"onboardingComplete":false}"#;
        fs::write(
            &backup,
            omavless_domain::private_backup::seal(
                portable_store,
                include_bytes!("../../../templates/default.yaml"),
                passphrase,
            )
            .unwrap(),
        )
        .unwrap();
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).unwrap();

        let preview = owner
            .restore_preview_candidate(&backup, passphrase)
            .unwrap();
        assert_eq!(
            preview.backup,
            BackupPreview {
                profiles: 0,
                subscriptions: 0
            }
        );
        assert_eq!(
            preview.readiness,
            Ok(RestoreReadiness {
                revision: 0,
                desired_generation: 0,
                owner_generation: 2,
            })
        );
        assert_eq!(
            fs::read(&owner.transaction.desired_paths().file).unwrap(),
            desired_before
        );

        let mut desired = owner.desired().unwrap();
        desired.connected = true;
        desired.profile_id = PROFILE.to_owned();
        desired.generation += 1;
        write_desired(owner.transaction.desired_paths(), owner.uid(), &desired).unwrap();
        let connected_desired = fs::read(&owner.transaction.desired_paths().file).unwrap();
        let preview = owner
            .restore_preview_candidate(&backup, passphrase)
            .unwrap();
        assert_eq!(preview.backup.profiles, 0);
        assert_eq!(
            preview.readiness,
            Err(RestoreAdmissionError::NotDisconnected)
        );

        assert!(matches!(
            owner.restore_preview_candidate(&backup, b"incorrect passphrase"),
            Err(ReadError::Unreadable)
        ));
        assert_eq!(fs::read(&store).unwrap(), before);
        assert_eq!(
            fs::read(&owner.transaction.desired_paths().file).unwrap(),
            connected_desired
        );
        assert_eq!(owner.host_mut().calls, 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn normal_preview_readonly_capacity_and_full_desired_drift_checks() {
        use crate::private_pair_api::{Action, Request};
        let (root, store, mut owner) = private_support_fixture("current-preview");
        owner.host_mut().support_observation = Some(empty_local_observation());
        let portable = br#"{"version":3,"profiles":[],"subscriptions":[],"activeId":"","lastId":"","routingPreset":"roscomvpn-default","customRules":[],"rulesUpdatedAt":0,"startup":{"enabled":false,"target":"last","profileId":"","mode":"rule"},"startupConfigured":true,"onboardingComplete":false}"#;
        let archive = root.join("synthetic.ovb");
        let password = b"synthetic passphrase only";
        fs::write(
            &archive,
            omavless_domain::private_backup::seal(
                portable,
                include_bytes!("../../../templates/default.yaml"),
                password,
            )
            .unwrap(),
        )
        .unwrap();
        fs::set_permissions(&archive, fs::Permissions::from_mode(0o600)).unwrap();
        let old = fs::read(&store).unwrap();
        // Repeated previews do not reserve any of the eight result slots.
        let (_, _, digest) = owner
            .preview_current_pair(&archive, password, 0, false)
            .unwrap();
        assert_eq!(
            owner
                .preview_current_pair(&archive, password, 0, false)
                .unwrap(),
            (0, 0, digest)
        );
        assert!(
            owner
                .preview_current_pair(&archive, b"wrong synthetic password", 0, false)
                .is_err()
        );
        assert!(
            owner
                .preview_current_pair(&archive, password, 1, false)
                .is_err()
        );
        assert!(owner.transaction.original_lease_vacant());
        assert!(!owner.held_restore_execution.occupied());
        assert_eq!(owner.revision(), 0);
        assert_eq!(fs::read(&store).unwrap(), old);
        assert!(!crate::pending_private_transaction::pending_at(
            &owner.transaction.desired_paths().directory
        ));
        // All eight actual metadata reservations remain available; none runs a
        // backend here. Completed historical DATA does not prevent preview.
        for n in 0..8 {
            let token = match owner
                .coordinator
                .reserve_pair(&format!("metadata-{n}"), 0, MutationDigest::new([n; 32]))
                .unwrap()
            {
                crate::pair_operation::Admission::Reserved(t) => t,
                _ => panic!("unexpected replay"),
            };
            owner
                .coordinator
                .finish_pair(token, crate::pair_operation::Outcome::InputDenied)
                .unwrap();
        }
        assert_eq!(
            owner
                .preview_current_pair(&archive, password, 0, false)
                .unwrap(),
            (0, 0, digest)
        );
        let refused = owner.preview_current_pair_checked(&archive, password, 0, false, |owner| {
            let mut desired = owner.desired().unwrap();
            desired.mode = crate::desired::RoutingMode::Global;
            // Same generation and disconnected still aren't SAME Desired.
            write_desired(owner.transaction.desired_paths(), owner.uid(), &desired).unwrap();
        });
        assert!(refused.is_err());
        assert_eq!(owner.revision(), 0);
        assert!(!owner.retained_restore_busy());
        owner
            .initialize_batch_operations("same-preview-instance")
            .unwrap();
        assert!(
            owner
                .preview_current_pair_checked(&archive, password, 0, false, |owner| {
                    owner.batch.as_mut().unwrap().instance = "foreign-preview-instance".into();
                })
                .is_err()
        );
        let create = Request::parse("backup.create", &json!({"schema":1,"archive":root.join("never.ovb"),"passphrase":"synthetic password","instanceId":"synthetic","operationId":"ninth","expectedRevision":0,"confirmation":"export-current-private-pair"})).unwrap().0;
        assert!(owner.execute_normal_pair(&create, Action::Create).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn normal_preview_pending_running_and_unknown_refuse_before_source_open() {
        for selected in ["pending", "running", "unknown", "connected", "queued"] {
            let (root, _, mut owner) = private_support_fixture("preview-preflight");
            owner.host_mut().support_observation = Some(empty_local_observation());
            let pending = owner
                .transaction
                .desired_paths()
                .directory
                .join("restore-pair.pending");
            let mut retained_token = None;
            match selected {
                "pending" => {
                    fs::create_dir(&pending).unwrap();
                }
                "running" | "unknown" => {
                    let token = match owner
                        .coordinator
                        .reserve_pair("unresolved", 0, MutationDigest::new([1; 32]))
                        .unwrap()
                    {
                        crate::pair_operation::Admission::Reserved(t) => t,
                        _ => panic!("replay"),
                    };
                    if selected == "unknown" {
                        owner
                            .coordinator
                            .finish_pair(token, crate::pair_operation::Outcome::Unknown)
                            .unwrap();
                    } else {
                        retained_token = Some(token);
                    }
                }
                "connected" => {
                    let mut desired = owner.desired().unwrap();
                    desired.connected = true;
                    desired.profile_id = PROFILE.into();
                    write_desired(owner.transaction.desired_paths(), owner.uid(), &desired)
                        .unwrap();
                }
                "queued" => {
                    owner
                        .coordinator
                        .submit(
                            MutationRequest::new(
                                MutationKind::Other,
                                Some("queued"),
                                Some(0),
                                MutationDigest::new([2; 32]),
                            )
                            .unwrap(),
                        )
                        .unwrap();
                }
                _ => unreachable!(),
            }
            let result = owner.preview_current_pair(
                &root.join("ABSENT.ovb"),
                b"synthetic password",
                0,
                false,
            );
            assert!(matches!(
                result,
                Err(PrivatePreviewRefusal::Unavailable | PrivatePreviewRefusal::Busy)
            ));
            let detailed = owner.preview_current_pair(
                &root.join("ABSENT.ovb"),
                b"synthetic password",
                0,
                true,
            );
            assert_eq!(
                detailed,
                Err(match selected {
                    "pending" | "unknown" => PrivatePreviewRefusal::Recovery,
                    "running" | "queued" => PrivatePreviewRefusal::Busy,
                    "connected" => PrivatePreviewRefusal::Unavailable,
                    _ => unreachable!(),
                })
            );
            assert!(!owner.held_restore_execution.occupied());
            assert_eq!(owner.revision(), 0);
            assert!(owner.transaction.original_lease_vacant());
            drop(retained_token);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn inactive_restore_preparation_holds_exact_old_and_authenticated_new_pair_without_writes() {
        use super::restore_candidate::{RestoreAdmissionError, RestorePrepareError};

        let (root, store, mut owner) = private_support_fixture("restore-pair-preparation");
        owner.host_mut().support_observation = Some(empty_local_observation());
        let original_store = fs::read(&store).unwrap();
        let template = store.parent().unwrap().join("route-template.yaml");
        let original_template = b"synthetic old custom template\n";
        fs::write(&template, original_template).unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let backup = root.join("synthetic.ovb");
        let passphrase = b"synthetic passphrase only";
        let portable_store = br#"{"version":3,"profiles":[],"subscriptions":[],"activeId":"","lastId":"","routingPreset":"roscomvpn-default","customRules":[],"rulesUpdatedAt":0,"startup":{"enabled":false,"target":"last","profileId":"","mode":"rule"},"startupConfigured":true,"onboardingComplete":false}"#;
        let portable_template = include_bytes!("../../../templates/default.yaml");
        fs::write(
            &backup,
            omavless_domain::private_backup::seal(portable_store, portable_template, passphrase)
                .unwrap(),
        )
        .unwrap();
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).unwrap();

        let prepared = owner
            .prepare_restore_candidate(&backup, passphrase)
            .unwrap();
        assert!(prepared.original_store() == original_store);
        assert!(prepared.original_template() == original_template);
        assert!(prepared.incoming_store() == portable_store);
        assert!(prepared.incoming_template() == portable_template);
        assert_eq!(prepared.readiness().revision, 0);
        assert_eq!(owner.host_mut().calls, 0);
        assert!(fs::read(&store).unwrap() == original_store);
        assert!(fs::read(&template).unwrap() == original_template);

        let mut desired = owner.desired().unwrap();
        desired.connected = true;
        desired.profile_id = PROFILE.to_owned();
        desired.generation += 1;
        let desired_path = owner.transaction.desired_paths().file.clone();
        let next_observation = owner.host_mut().support_observation_calls + 2;
        owner.host_mut().support_late_read_change = Some((
            next_observation,
            desired_path.clone(),
            serde_json::to_vec(&desired).unwrap(),
        ));
        assert!(matches!(
            owner.prepare_restore_candidate(&backup, passphrase),
            Err(RestorePrepareError::Owner(
                RestoreAdmissionError::OwnershipUnavailable
            ))
        ));
        assert_eq!(
            fs::read(&desired_path).unwrap(),
            serde_json::to_vec(&desired).unwrap()
        );
        assert!(matches!(
            owner.prepare_restore_candidate(&backup, passphrase),
            Err(RestorePrepareError::Owner(
                RestoreAdmissionError::NotDisconnected
            ))
        ));
        assert!(fs::read(&store).unwrap() == original_store);
        assert!(fs::read(&template).unwrap() == original_template);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inactive_restore_staging_preserves_live_pair_and_blocks_new_previews() {
        use super::restore_candidate::RestoreAdmissionError;
        use crate::restore_decision_candidate::{DecisionRecord, RecoveryReview, TerminalChoice};
        use crate::restore_journal_candidate::{JournalError, inspect_decision_journal};
        use crate::restore_staging_candidate::{
            ClassifyError, InspectError, LivePairClass, classify_live_pair,
            classify_live_pair_bound, inspect_stage_identity,
        };

        let (root, store, mut owner) = private_support_fixture("restore-stage-owner");
        owner.host_mut().support_observation = Some(empty_local_observation());
        let original_store = fs::read(&store).unwrap();
        let template = store.parent().unwrap().join("route-template.yaml");
        let original_template = b"synthetic old route template\n";
        fs::write(&template, original_template).unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let backup = root.join("synthetic.ovb");
        let passphrase = b"synthetic passphrase only";
        let portable_store = br#"{"version":3,"profiles":[],"subscriptions":[],"activeId":"","lastId":"","routingPreset":"roscomvpn-default","customRules":[],"rulesUpdatedAt":0,"startup":{"enabled":false,"target":"last","profileId":"","mode":"rule"},"startupConfigured":true,"onboardingComplete":false}"#;
        let portable_template = include_bytes!("../../../templates/default.yaml");
        fs::write(
            &backup,
            omavless_domain::private_backup::seal(portable_store, portable_template, passphrase)
                .unwrap(),
        )
        .unwrap();
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).unwrap();

        owner.stage_restore_candidate(&backup, passphrase).unwrap();
        let staged = owner
            .transaction
            .desired_paths()
            .directory
            .join("restore-pair.pending");
        assert!(fs::read(staged.join("old-profiles.json")).unwrap() == original_store);
        assert!(fs::read(staged.join("old-route-template.yaml")).unwrap() == original_template);
        assert!(fs::read(staged.join("new-profiles.json")).unwrap() == portable_store);
        assert!(fs::read(staged.join("new-route-template.yaml")).unwrap() == portable_template);
        assert!(fs::read(&store).unwrap() == original_store);
        assert!(fs::read(&template).unwrap() == original_template);
        assert_eq!(owner.host_mut().calls, 0);
        assert!(owner.transaction.stop_blocked());
        assert!(owner.transaction.blocked());
        assert_eq!(
            owner.transaction.reconcile_startup(),
            Err(ConnectionTransactionError::ManualRecoveryRequired)
        );
        assert_eq!(
            owner.restore_readiness_candidate(),
            Err(RestoreAdmissionError::RecoveryRequired)
        );
        let classify = |owner: &OfflineNativeCoordinator<FakeHost>| {
            let lock = owner.transaction.acquire_lock().unwrap();
            classify_live_pair(
                store.parent().unwrap(),
                owner.transaction.cutover_paths(),
                owner.transaction.uid(),
                2,
                &lock,
            )
        };
        assert_eq!(classify(&owner), Ok(LivePairClass::Old));
        let desired = fs::read(&owner.transaction.desired_paths().file).ok();
        let stage_identity = inspect_stage_identity(
            &owner.transaction.cutover_paths().state_directory,
            owner.transaction.uid(),
        )
        .unwrap();
        let decision =
            DecisionRecord::intent(2, desired.as_deref(), &stage_identity, [7; 16]).unwrap();
        let committed = decision.terminal(TerminalChoice::Commit).unwrap();
        let state = &owner.transaction.cutover_paths().state_directory;
        let intent_path = state.join("restore-decision.intent");
        let terminal_path = state.join("restore-decision.terminal");
        let inspect_journal = |owner: &OfflineNativeCoordinator<FakeHost>| {
            let lock = owner.transaction.acquire_lock().unwrap();
            inspect_decision_journal(
                owner.transaction.cutover_paths(),
                owner.transaction.uid(),
                &lock,
            )
        };
        assert!(matches!(
            inspect_journal(&owner),
            Err(JournalError::Missing)
        ));
        fs::write(&terminal_path, committed.encode()).unwrap();
        fs::set_permissions(&terminal_path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(matches!(
            inspect_journal(&owner),
            Err(JournalError::Invalid)
        ));
        fs::remove_file(&terminal_path).unwrap();
        fs::write(&intent_path, decision.encode()).unwrap();
        fs::set_permissions(&intent_path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            inspect_journal(&owner).unwrap().active().phase(),
            decision.phase()
        );
        fs::write(&terminal_path, committed.encode()).unwrap();
        fs::set_permissions(&terminal_path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            inspect_journal(&owner).unwrap().active().phase(),
            committed.phase()
        );
        fs::set_permissions(&intent_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            inspect_journal(&owner),
            Err(JournalError::UnsafeOrChanged)
        ));
        fs::set_permissions(&intent_path, fs::Permissions::from_mode(0o600)).unwrap();
        let alias = state.join("synthetic-hardlink-only-in-test");
        fs::hard_link(&intent_path, &alias).unwrap();
        assert!(matches!(
            inspect_journal(&owner),
            Err(JournalError::UnsafeOrChanged)
        ));
        fs::remove_file(&alias).unwrap();
        let different = DecisionRecord::intent(2, desired.as_deref(), &stage_identity, [8; 16])
            .unwrap()
            .terminal(TerminalChoice::Commit)
            .unwrap();
        fs::write(&terminal_path, different.encode()).unwrap();
        assert!(matches!(
            inspect_journal(&owner),
            Err(JournalError::Invalid)
        ));
        fs::write(&terminal_path, b"torn").unwrap();
        assert!(matches!(
            inspect_journal(&owner),
            Err(JournalError::UnsafeOrChanged)
        ));
        fs::remove_file(&terminal_path).unwrap();
        std::os::unix::fs::symlink(&intent_path, &terminal_path).unwrap();
        assert!(matches!(
            inspect_journal(&owner),
            Err(JournalError::UnsafeOrChanged)
        ));
        fs::remove_file(&terminal_path).unwrap();
        fs::write(&terminal_path, committed.encode()).unwrap();
        fs::set_permissions(&terminal_path, fs::Permissions::from_mode(0o600)).unwrap();
        let desired_path = &owner.transaction.desired_paths().file;
        let mut changed_desired = desired
            .as_ref()
            .map(|raw| serde_json::from_slice::<DesiredState>(raw).unwrap())
            .unwrap_or_default();
        changed_desired.generation += 1;
        fs::write(desired_path, serde_json::to_vec(&changed_desired).unwrap()).unwrap();
        fs::set_permissions(desired_path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(matches!(
            inspect_journal(&owner),
            Err(JournalError::Invalid)
        ));
        if let Some(raw) = &desired {
            fs::write(desired_path, raw).unwrap();
        } else {
            fs::remove_file(desired_path).unwrap();
        }
        let classify_bound = |owner: &OfflineNativeCoordinator<FakeHost>| {
            let lock = owner.transaction.acquire_lock().unwrap();
            classify_live_pair_bound(
                store.parent().unwrap(),
                owner.transaction.cutover_paths(),
                owner.transaction.uid(),
                2,
                &lock,
            )
            .unwrap()
        };
        let observed = classify_bound(&owner);
        assert_eq!(observed.stage().digest(), stage_identity.digest());
        assert_eq!(
            inspect_journal(&owner)
                .unwrap()
                .review(2, desired.as_deref(), &observed),
            RecoveryReview::ManualRecovery
        );
        assert_eq!(
            decision.review(2, desired.as_deref(), &observed),
            RecoveryReview::OldRollbackCandidate
        );
        assert_eq!(
            committed.review(2, desired.as_deref(), &observed),
            RecoveryReview::ManualRecovery
        );
        fs::write(&template, portable_template).unwrap();
        assert_eq!(classify(&owner), Ok(LivePairClass::Mixed));
        assert_eq!(
            committed.review(2, desired.as_deref(), &classify_bound(&owner)),
            RecoveryReview::ManualRecovery
        );
        fs::write(&store, portable_store).unwrap();
        assert_eq!(classify(&owner), Ok(LivePairClass::New));
        assert_eq!(
            committed.review(2, desired.as_deref(), &classify_bound(&owner)),
            RecoveryReview::VerifyCommittedCandidate
        );
        assert_eq!(
            inspect_journal(&owner)
                .unwrap()
                .review(2, desired.as_deref(), &classify_bound(&owner)),
            RecoveryReview::VerifyCommittedCandidate
        );
        fs::write(&store, b"synthetic divergent store").unwrap();
        assert_eq!(classify(&owner), Ok(LivePairClass::Diverged));
        let lock = owner.transaction.acquire_lock().unwrap();
        assert_eq!(
            classify_live_pair(
                store.parent().unwrap(),
                owner.transaction.cutover_paths(),
                owner.transaction.uid(),
                3,
                &lock,
            ),
            Err(ClassifyError::Admission)
        );
        drop(lock);
        fs::remove_file(&template).unwrap();
        std::os::unix::fs::symlink(&store, &template).unwrap();
        assert_eq!(classify(&owner), Err(ClassifyError::UnsafeLive));
        fs::remove_file(&template).unwrap();
        fs::write(&template, portable_template).unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(staged.join("ready.bin"), b"synthetic torn stage").unwrap();
        assert_eq!(
            classify(&owner),
            Err(ClassifyError::Stage(InspectError::MissingOrIncomplete))
        );
        assert!(matches!(
            inspect_journal(&owner),
            Err(JournalError::Stage(InspectError::MissingOrIncomplete))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inactive_restore_stages_imported_startup_off_before_decision_binding() {
        let (root, store, mut owner) = private_support_fixture("restore-startup-off");
        owner.host_mut().support_observation = Some(empty_local_observation());
        let template_path = store.parent().unwrap().join("route-template.yaml");
        fs::write(&template_path, b"synthetic old custom template\n").unwrap();
        fs::set_permissions(&template_path, fs::Permissions::from_mode(0o600)).unwrap();
        let mut imported: serde_json::Value =
            serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
        imported["routingPreset"] = "roscomvpn-default".into();
        imported["startup"] = serde_json::json!({
            "enabled": true, "target": "last", "profileId": "", "mode": "rule"
        });
        let imported = imported.to_string();
        let backup = root.join("synthetic.ovb");
        let passphrase = b"synthetic passphrase only";
        fs::write(
            &backup,
            omavless_domain::private_backup::seal(
                imported.as_bytes(),
                include_bytes!("../../../templates/default.yaml"),
                passphrase,
            )
            .unwrap(),
        )
        .unwrap();
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).unwrap();
        owner.stage_restore_candidate(&backup, passphrase).unwrap();
        let stage = owner
            .transaction
            .desired_paths()
            .directory
            .join("restore-pair.pending");
        let staged = fs::read(stage.join("new-profiles.json")).unwrap();
        let staged_json: serde_json::Value = serde_json::from_slice(&staged).unwrap();
        assert_eq!(staged_json["startup"]["enabled"], false);
        assert_eq!(staged_json["startup"]["target"], "last");
        let restored = omavless_domain::private_store::parse_private_store(
            std::str::from_utf8(&staged).unwrap(),
        )
        .unwrap();
        assert_eq!(
            crate::login_intent::plan_login_intent(
                crate::login_intent::LoginTrigger::FirstLogin,
                &crate::desired::DesiredState::default(),
                &restored,
            ),
            Ok(None),
        );
        assert_eq!(
            staged_json["profiles"],
            imported.parse::<serde_json::Value>().unwrap()["profiles"]
        );
        assert_eq!(
            fs::read(&store).unwrap(),
            fs::read(stage.join("old-profiles.json")).unwrap()
        );
        assert_eq!(owner.host_mut().calls, 0);
        fs::remove_dir_all(root).unwrap();
    }

    fn terminal_retirement_fixture(
        label: &str,
        aborted: bool,
    ) -> (
        PathBuf,
        PathBuf,
        OfflineNativeCoordinator<FakeHost>,
        Vec<u8>,
    ) {
        use crate::restore_executor_candidate::{
            EffectStep, ExecutionError, PendingOutcome, execute_staged_pair, execute_with_hook,
            recover_staged_pair,
        };
        use crate::restore_retirement_candidate::publish_retirement_receipt;

        let (root, store, mut owner) = private_support_fixture(label);
        owner.host_mut().support_observation = Some(empty_local_observation());
        let original_store = fs::read(&store).unwrap();
        let template = store.parent().unwrap().join("route-template.yaml");
        fs::write(&template, b"synthetic original template\n").unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let backup = root.join("synthetic.ovb");
        let passphrase = b"synthetic test passphrase";
        let portable_store = br#"{"version":3,"profiles":[],"subscriptions":[],"activeId":"","lastId":"","routingPreset":"roscomvpn-default","customRules":[],"rulesUpdatedAt":0,"startup":{"enabled":false,"target":"last","profileId":"","mode":"rule"},"startupConfigured":true,"onboardingComplete":false}"#;
        fs::write(
            &backup,
            omavless_domain::private_backup::seal(
                portable_store,
                include_bytes!("../../../templates/default.yaml"),
                passphrase,
            )
            .unwrap(),
        )
        .unwrap();
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).unwrap();
        owner.stage_restore_candidate(&backup, passphrase).unwrap();
        let paths = owner.transaction.cutover_paths();
        let uid = owner.uid();
        let lock = owner.transaction.acquire_lock().unwrap();
        if aborted {
            assert_eq!(
                execute_with_hook(
                    store.parent().unwrap(),
                    paths,
                    uid,
                    2,
                    &lock,
                    [91; 16],
                    || true,
                    |step| step != EffectStep::Linked(0),
                ),
                Err(ExecutionError::Ambiguous)
            );
            assert_eq!(
                recover_staged_pair(store.parent().unwrap(), paths, uid, 2, &lock, || true),
                Ok(PendingOutcome::Aborted)
            );
        } else {
            assert_eq!(
                execute_staged_pair(
                    store.parent().unwrap(),
                    paths,
                    uid,
                    2,
                    &lock,
                    [92; 16],
                    || true
                ),
                Ok(PendingOutcome::Committed)
            );
        }
        assert_eq!(
            publish_retirement_receipt(store.parent().unwrap(), paths, uid, 2, &lock, || true),
            Ok(if aborted {
                PendingOutcome::Aborted
            } else {
                PendingOutcome::Committed
            })
        );
        drop(lock);
        (root, store, owner, original_store)
    }

    #[test]
    fn inactive_owner_retirement_retains_completion_fence_after_terminal_cleanup() {
        use crate::restore_cleanup_candidate::CleanupResult;
        use crate::restore_executor_candidate::{NEW_SLOT, OLD_SLOT};
        use crate::restore_retirement_candidate::RECEIPT_MEMBER;

        for aborted in [false, true] {
            let (root, store, mut owner, original_store) =
                terminal_retirement_fixture("retirement-composed", aborted);
            let config = store.parent().unwrap();
            let stage = owner
                .transaction
                .cutover_paths()
                .state_directory
                .join("restore-pair.pending");
            let state = owner.transaction.cutover_paths().state_directory.clone();
            let receipt_path = state.join(RECEIPT_MEMBER);
            let receipt_before = fs::read(&receipt_path).unwrap();
            let desired_before = fs::read(&owner.transaction.desired_paths().file).unwrap();
            if !aborted {
                for (slot, member) in [
                    (NEW_SLOT[0], "new-profiles.json"),
                    (NEW_SLOT[1], "new-route-template.yaml"),
                    (OLD_SLOT[0], "old-profiles.json"),
                    (OLD_SLOT[1], "old-route-template.yaml"),
                ] {
                    fs::write(config.join(slot), fs::read(stage.join(member)).unwrap()).unwrap();
                    fs::set_permissions(config.join(slot), fs::Permissions::from_mode(0o600))
                        .unwrap();
                }
            } else {
                assert!(config.join(NEW_SLOT[0]).exists());
            }
            let live_before = fs::read(&store).unwrap();
            // A foreign visible VPN must not be stopped or treated as ours.
            owner.host_mut().support_observation = Some(crate::lifecycle::NativeLocalObservation {
                visible_mihomo_count: 1,
                visible_tun_count: 1,
                ..empty_local_observation()
            });
            assert_eq!(
                owner.retire_terminal_restore_candidate(),
                Ok(CleanupResult::RetiredStillFenced)
            );
            assert_eq!(
                owner.retire_terminal_restore_candidate(),
                Ok(CleanupResult::RetiredStillFenced)
            );
            assert!(!stage.exists());
            assert!(
                NEW_SLOT
                    .into_iter()
                    .chain(OLD_SLOT)
                    .all(|name| !config.join(name).exists())
            );
            assert_eq!(fs::read(&store).unwrap(), live_before);
            assert_eq!(
                fs::read(&owner.transaction.desired_paths().file).unwrap(),
                desired_before
            );
            assert_eq!(fs::read(&receipt_path).unwrap(), receipt_before);
            assert!(!state.join("restore-decision.intent").exists());
            assert!(!state.join("restore-decision.terminal").exists());
            assert!(crate::pending_private_transaction::pending_at(&state));
            assert!(owner.transaction.blocked());
            assert_eq!(owner.host_mut().calls, 0);
            if aborted {
                assert_eq!(fs::read(&store).unwrap(), original_store);
            } else {
                assert_ne!(fs::read(&store).unwrap(), original_store);
            }
            assert_eq!(
                owner.publish_restore_completion_candidate(),
                Ok(
                    crate::restore_cleanup_candidate::ClosurePublicationResult::PublishedStillFenced
                )
            );
            assert_eq!(
                owner.finalize_terminal_restore_candidate(),
                Ok(crate::restore_cleanup_candidate::FinalizeResult::ReceiptRetiredStillFenced)
            );
            assert!(!receipt_path.exists());
            assert!(crate::pending_private_transaction::pending_at(&state));
            assert!(owner.transaction.blocked());
            assert_eq!(fs::read(&store).unwrap(), live_before);
            assert_eq!(owner.host_mut().calls, 0);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn inactive_owner_retirement_resumes_a_partial_stage_cleanup_prefix() {
        use crate::restore_cleanup_candidate::CleanupResult;

        let (root, store, mut owner, _) = terminal_retirement_fixture("retirement-prefix", false);
        let state = owner.transaction.cutover_paths().state_directory.clone();
        let stage = state.join("restore-pair.pending");
        fs::remove_file(stage.join("old-profiles.json")).unwrap();
        fs::File::open(&stage).unwrap().sync_all().unwrap();
        assert_eq!(
            owner.retire_terminal_restore_candidate(),
            Ok(CleanupResult::RetiredStillFenced)
        );
        assert!(!stage.exists());
        assert!(state.join("restore-finalization.pending").exists());
        assert!(store.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inactive_owner_final_closure_refuses_owner_host_and_queue_drift() {
        use crate::restore_cleanup_candidate::CleanupResult;

        for change in 0..6 {
            let (root, store, mut owner, _) =
                terminal_retirement_fixture("final-closure-refusal", false);
            assert_eq!(
                owner.retire_terminal_restore_candidate(),
                Ok(CleanupResult::RetiredStillFenced)
            );
            let paths = owner.transaction.cutover_paths().clone();
            let receipt = paths.state_directory.join("restore-finalization.pending");
            let receipt_before = fs::read(&receipt).unwrap();
            let live_before = fs::read(&store).unwrap();
            let mut auxiliary_lease = None;
            match change {
                0 => fs::write(
                    &paths.ownership_marker,
                    br#"{"schemaVersion":1,"generation":3,"phase":"rust"}"#,
                )
                .unwrap(),
                1 => {
                    let mut desired = owner.desired().unwrap();
                    desired.generation += 1;
                    write_desired(owner.transaction.desired_paths(), owner.uid(), &desired)
                        .unwrap();
                }
                2 => {
                    owner.host_mut().support_observation =
                        Some(crate::lifecycle::NativeLocalObservation {
                            owned_core_running: true,
                            ..empty_local_observation()
                        })
                }
                3 => {
                    let request = MutationRequest::new(
                        MutationKind::Other,
                        Some("synthetic-final-closure-queue"),
                        Some(0),
                        MutationDigest::from_semantic_bytes(b"synthetic-final-closure-queue"),
                    )
                    .unwrap();
                    owner.coordinator.submit(request).unwrap();
                }
                4 => auxiliary_lease = Some(owner.host_mut().auxiliary.reserve().unwrap()),
                _ => owner.transaction.block(),
            }
            assert!(
                owner.finalize_terminal_restore_candidate().is_err(),
                "{change}"
            );
            assert_eq!(fs::read(&receipt).unwrap(), receipt_before);
            assert_eq!(fs::read(&store).unwrap(), live_before);
            assert!(crate::pending_private_transaction::pending_at(
                &paths.state_directory
            ));
            drop(auxiliary_lease);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn inactive_owner_retirement_refuses_unrelated_owner_host_and_queue_drift() {
        use crate::restore_executor_candidate::NEW_SLOT;

        for change in 0..8 {
            let (root, store, mut owner, _) =
                terminal_retirement_fixture("retirement-refusal", false);
            let config = store.parent().unwrap();
            let paths = owner.transaction.cutover_paths().clone();
            let stage = paths.state_directory.join("restore-pair.pending");
            let receipt = paths.state_directory.join("restore-finalization.pending");
            let live_before = fs::read(&store).unwrap();
            let receipt_before = fs::read(&receipt).unwrap();
            let slot = config.join(NEW_SLOT[0]);
            fs::write(&slot, fs::read(stage.join("new-profiles.json")).unwrap()).unwrap();
            fs::set_permissions(&slot, fs::Permissions::from_mode(0o600)).unwrap();
            let mut auxiliary_lease = None;
            match change {
                0 => {
                    fs::write(
                        &paths.ownership_marker,
                        br#"{"schemaVersion":1,"generation":3,"phase":"rust"}"#,
                    )
                    .unwrap();
                }
                1 => {
                    let mut desired = owner.desired().unwrap();
                    desired.generation += 1;
                    write_desired(owner.transaction.desired_paths(), owner.uid(), &desired)
                        .unwrap();
                }
                2 => {
                    owner.host_mut().support_observation =
                        Some(crate::lifecycle::NativeLocalObservation {
                            owned_core_running: true,
                            ..empty_local_observation()
                        });
                }
                3 => {
                    let request = MutationRequest::new(
                        MutationKind::Other,
                        Some("synthetic-retirement-queue"),
                        Some(0),
                        MutationDigest::from_semantic_bytes(b"synthetic-retirement-queue"),
                    )
                    .unwrap();
                    owner.coordinator.submit(request).unwrap();
                }
                4 => {
                    fs::write(
                        owner
                            .transaction
                            .desired_paths()
                            .directory
                            .join("routing-preset.pending.json"),
                        b"unrelated pending",
                    )
                    .unwrap();
                }
                5 => {
                    auxiliary_lease = Some(owner.host_mut().auxiliary.reserve().unwrap());
                }
                6 => owner.transaction.block(),
                _ => {
                    fs::write(&slot, b"foreign slot\n").unwrap();
                }
            }
            assert!(owner.retire_terminal_restore_candidate().is_err());
            assert!(slot.exists());
            assert!(stage.exists());
            assert_eq!(fs::read(&receipt).unwrap(), receipt_before);
            assert_eq!(fs::read(&store).unwrap(), live_before);
            drop(auxiliary_lease);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn inactive_owner_retirement_never_discards_stage_while_a_slot_survives() {
        use crate::restore_executor_candidate::NEW_SLOT;

        let (root, store, mut owner, _) =
            terminal_retirement_fixture("retirement-slot-stage-order", false);
        let stage = owner
            .transaction
            .cutover_paths()
            .state_directory
            .join("restore-pair.pending");
        let slot = store.parent().unwrap().join(NEW_SLOT[0]);
        fs::write(&slot, fs::read(stage.join("new-profiles.json")).unwrap()).unwrap();
        fs::set_permissions(&slot, fs::Permissions::from_mode(0o600)).unwrap();
        fs::remove_file(stage.join("old-profiles.json")).unwrap();
        fs::File::open(&stage).unwrap().sync_all().unwrap();
        assert!(owner.retire_terminal_restore_candidate().is_err());
        assert!(slot.exists());
        assert!(stage.exists());
        assert!(stage.join("ready.bin").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inactive_owner_retirement_rechecks_owner_during_slot_work() {
        use crate::restore_executor_candidate::NEW_SLOT;

        let (root, store, mut owner, _) =
            terminal_retirement_fixture("retirement-late-drift", false);
        let stage = owner
            .transaction
            .cutover_paths()
            .state_directory
            .join("restore-pair.pending");
        let state = owner.transaction.cutover_paths().state_directory.clone();
        for (slot, member) in [
            (NEW_SLOT[0], "new-profiles.json"),
            (NEW_SLOT[1], "new-route-template.yaml"),
        ] {
            let path = store.parent().unwrap().join(slot);
            fs::write(&path, fs::read(stage.join(member)).unwrap()).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let live_before = fs::read(&store).unwrap();
        let receipt_before = fs::read(state.join("restore-finalization.pending")).unwrap();
        let mut changed = owner.desired().unwrap();
        changed.generation += 1;
        let next_observation = owner.host_mut().support_observation_calls + 8;
        let desired_path = owner.transaction.desired_paths().file.clone();
        owner.host_mut().support_late_read_change = Some((
            next_observation,
            desired_path.clone(),
            serde_json::to_vec(&changed).unwrap(),
        ));
        assert!(owner.retire_terminal_restore_candidate().is_err());
        assert!(owner.host_mut().support_late_read_change.is_none());
        assert!(stage.exists());
        assert!(state.join("restore-decision.intent").exists());
        assert_eq!(fs::read(&store).unwrap(), live_before);
        assert_eq!(
            fs::read(state.join("restore-finalization.pending")).unwrap(),
            receipt_before
        );
        assert_eq!(
            fs::read(desired_path).unwrap(),
            serde_json::to_vec(&changed).unwrap()
        );
        assert!(crate::pending_private_transaction::pending_at(&state));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inactive_native_backup_composes_sealed_snapshot_and_exclusive_publication() {
        use super::backup_candidate::BackupCreateError;
        use crate::backup_destination_candidate::{BackupPreview, PublishError, preview_existing};
        use crate::backup_source_candidate::SnapshotError;

        let (root, store, mut owner) = private_support_fixture("backup-owner-composition");
        let portable_store = br#"{"version":3,"profiles":[],"subscriptions":[],"activeId":"","lastId":"","routingPreset":"roscomvpn-default","customRules":[],"rulesUpdatedAt":0,"startup":{"enabled":false,"target":"last","profileId":"","mode":"rule"},"startupConfigured":true,"onboardingComplete":false}"#;
        fs::write(&store, portable_store).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
        let template = store.parent().unwrap().join("route-template.yaml");
        fs::write(&template, include_bytes!("../../../templates/default.yaml")).unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let original_store = fs::read(&store).unwrap();
        let original_template = fs::read(&template).unwrap();
        let destination = root.join("synthetic-private.ovb");
        let passphrase = b"synthetic passphrase only";

        assert_eq!(
            owner.create_backup_candidate(&destination, b"short"),
            Err(BackupCreateError::Source(SnapshotError::InvalidBackupInput))
        );
        assert!(!destination.exists());
        owner
            .create_backup_candidate(&destination, passphrase)
            .unwrap();
        assert_eq!(
            preview_existing(&destination, owner.transaction.uid(), passphrase),
            Ok(BackupPreview {
                profiles: 0,
                subscriptions: 0
            })
        );
        assert_eq!(fs::read(&store).unwrap(), original_store);
        assert_eq!(fs::read(&template).unwrap(), original_template);
        assert_eq!(owner.host_mut().calls, 0);
        let published = fs::read(&destination).unwrap();
        assert!(
            !published
                .windows(portable_store.len())
                .any(|part| part == portable_store)
        );
        assert_eq!(
            owner.create_backup_candidate(&destination, passphrase),
            Err(BackupCreateError::Publish(PublishError::Exists))
        );
        assert_eq!(fs::read(&destination).unwrap(), published);

        fs::create_dir(
            owner
                .transaction
                .desired_paths()
                .directory
                .join("restore-pair.pending"),
        )
        .unwrap();
        assert_eq!(
            owner.create_backup_candidate(&root.join("blocked.ovb"), passphrase),
            Err(BackupCreateError::RecoveryRequired)
        );
        assert!(!root.join("blocked.ovb").exists());
        fs::remove_dir(
            owner
                .transaction
                .desired_paths()
                .directory
                .join("restore-pair.pending"),
        )
        .unwrap();
        owner.required_ownership = None;
        assert_eq!(
            owner.create_backup_candidate(&root.join("unowned.ovb"), passphrase),
            Err(BackupCreateError::OwnershipUnavailable)
        );
        assert!(!root.join("unowned.ovb").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn normal_pair_actual_input_denials_allow_a_later_distinct_backup() {
        use crate::private_pair_api::{Action, Request};
        const CREATE: &str = "backup.create";
        const RESTORE: &str = "backup.restore";
        let (root, store, mut owner) = private_support_fixture("pair-denial");
        let portable = br#"{"version":3,"profiles":[],"subscriptions":[],"activeId":"","lastId":"","routingPreset":"roscomvpn-default","customRules":[],"rulesUpdatedAt":0,"startup":{"enabled":false,"target":"last","profileId":"","mode":"rule"},"startupConfigured":true,"onboardingComplete":false}"#;
        fs::write(&store, portable).unwrap();
        let template = store.parent().unwrap().join("route-template.yaml");
        fs::write(&template, include_bytes!("../../../templates/default.yaml")).unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let original = fs::read(&store).unwrap();
        let original_template = fs::read(&template).unwrap();
        let metadata = |path: &Path| {
            let m = fs::symlink_metadata(path).unwrap();
            (
                m.dev(),
                m.ino(),
                m.uid(),
                m.gid(),
                m.mode(),
                m.nlink(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
            )
        };
        let original_metadata = (metadata(&store), metadata(&template));
        let make = |method, id, archive: &Path, passphrase| {
            Request::parse(method, &json!({"schema":1,"archive":archive,"passphrase":passphrase,
                "confirmation": if method==CREATE {"export-current-private-pair"} else {"replace-current-private-pair"},
                "instanceId":"local-file-control","operationId":id,"expectedRevision":0})).unwrap().0
        };
        let archive = root.join("first.ovb");
        let password = "synthetic passphrase only";
        let create = make(CREATE, "first", &archive, password);
        assert!(
            owner
                .execute_normal_pair(&create, Action::Create)
                .unwrap()
                .error
                .is_none()
        );
        let ciphertext = fs::read(&archive).unwrap();
        let exists = make(CREATE, "existing", &archive, password);
        let result = owner.execute_normal_pair(&exists, Action::Create).unwrap();
        assert_eq!(result.error, Some(StableErrorCode::Conflict));
        assert_eq!(
            owner.normal_pair_replay(&exists, Action::Create).unwrap(),
            Some(result)
        );
        assert_eq!(fs::read(&archive).unwrap(), ciphertext);
        let wrong = make(RESTORE, "wrong", &archive, "wrong synthetic passphrase");
        assert_eq!(
            owner
                .execute_normal_pair(&wrong, Action::Restore)
                .unwrap()
                .error,
            Some(StableErrorCode::InvalidArgument)
        );
        // Real archive permission guard, not a synthetic Result classifier.
        fs::set_permissions(&archive, fs::Permissions::from_mode(0o400)).unwrap();
        let unsafe_input = make(RESTORE, "readonly", &archive, password);
        assert_eq!(
            owner
                .execute_normal_pair(&unsafe_input, Action::Restore)
                .unwrap()
                .error,
            Some(StableErrorCode::InvalidArgument)
        );
        assert!(!owner.retained_restore_busy());
        assert!(!owner.held_restore_execution.unavailable());
        assert!(!owner.held_restore_execution.occupied());
        assert!(!owner.coordinator.pair_abandoned());
        assert_eq!(owner.coordinator.revision(), 0);
        assert!(
            !owner
                .transaction
                .cutover_paths()
                .state_directory
                .join("restore-pair.pending")
                .exists()
        );
        let later = make(CREATE, "later", &root.join("later.ovb"), password);
        assert!(
            owner
                .execute_normal_pair(&later, Action::Create)
                .unwrap()
                .error
                .is_none()
        );
        assert_eq!(fs::read(&store).unwrap(), original);
        assert_eq!(fs::read(&template).unwrap(), original_template);
        assert_eq!((metadata(&store), metadata(&template)), original_metadata);
        assert!(!crate::pending_private_transaction::pending_at(
            &owner.transaction.cutover_paths().state_directory
        ));
        assert_eq!(owner.host_mut().calls, 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn normal_pair_unknown_error_taxonomy_stays_sticky() {
        use crate::backup_destination_candidate::PublishError;
        use crate::backup_source_candidate::SnapshotError;
        use crate::pair_operation::Outcome;
        use backup_candidate::BackupCreateError;
        for error in [
            BackupCreateError::OwnershipUnavailable,
            BackupCreateError::Busy,
            BackupCreateError::RecoveryRequired,
            BackupCreateError::Source(SnapshotError::SourceChanged),
            BackupCreateError::Source(SnapshotError::UnsafeSource),
            BackupCreateError::Source(SnapshotError::Admission),
            BackupCreateError::Source(SnapshotError::SealingUnavailable),
            BackupCreateError::Publish(PublishError::Unavailable),
            BackupCreateError::Publish(PublishError::Ambiguous),
        ] {
            assert!(matches!(
                normal_backup_outcome(Err(error)),
                Outcome::Unknown
            ));
        }
        for error in [NativeFirstError::Admission, NativeFirstError::StillFenced] {
            assert!(matches!(
                normal_restore_outcome(Err(error)),
                Outcome::Unknown
            ));
        }
    }

    #[test]
    fn observation_captures_only_fixed_core_counts_without_mutating_state() {
        use std::io::Write;
        let (root, store, mut owner) = support_fixture("core-log-observation");
        let before = fs::read(&store).unwrap();
        let desired = fs::read(&owner.transaction.desired_paths().file).unwrap();
        let (capture, mut output) = crate::core_diagnostics::Capture::start().unwrap();
        owner.host_mut().diagnostic_reader = Some(capture.reader());
        output
            .write_all(b"level=warning msg=DNS resolve failed private-token\n")
            .unwrap();
        drop(capture);
        let report = owner
            .runtime_observation(&profile_request("runtime.observation", json!({})))
            .unwrap();
        assert_eq!(report["availability"], "unavailable");
        assert_eq!(report["coreDiagnostics"]["dnsErrors"], 1);
        assert_eq!(report["coreDiagnostics"]["finished"], true);
        assert!(
            report["verification"]
                .as_object()
                .unwrap()
                .values()
                .all(|v| v == false)
        );
        assert!(!report.to_string().contains("private-token"));
        assert_eq!(owner.host().calls, 0);
        assert_eq!(owner.revision(), 0);
        assert_eq!(fs::read(&store).unwrap(), before);
        assert_eq!(
            fs::read(&owner.transaction.desired_paths().file).unwrap(),
            desired
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn support_report_unavailable_is_null_and_does_not_write_or_change_revision() {
        let (root, store, mut owner) = support_fixture("support-unavailable");
        let before = fs::read(&store).unwrap();
        let report = owner
            .support_report(&profile_request("diagnostics.export", json!({})))
            .unwrap();
        assert_eq!(report["schemaVersion"], 3);
        assert_eq!(report["localObservation"]["availability"], "unavailable");
        assert!(report["localObservation"]["facts"].is_null());
        assert_eq!(report["coverage"]["liveHostObservation"], false);
        assert_eq!(owner.host().calls, 0);
        assert_eq!(owner.revision(), 0);
        assert!(fs::read(&store).unwrap() == before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn support_report_composes_fresh_disconnected_counts_without_health_promotion() {
        let (root, store, mut owner) = support_fixture("support-observed");
        let before = fs::read(&store).unwrap();
        owner.host_mut().support_observation = Some(crate::lifecycle::NativeLocalObservation {
            owned_core_running: false,
            visible_mihomo_count: 1,
            owned_auxiliary_mihomo_count: 0,
            visible_tun_count: 1,
            managed_tun_count: 1,
            owned_controller_config_verified: false,
            desired_profile_matches_owned: false,
        });
        let report = owner
            .support_report(&profile_request("diagnostics.export", json!({})))
            .unwrap();
        assert_eq!(report["localObservation"]["availability"], "observed");
        assert_eq!(report["localObservation"]["facts"]["visibleMihomoCount"], 1);
        assert_eq!(
            report["localObservation"]["facts"]["ownedCoreRunning"],
            false
        );
        assert_eq!(report["runtime"]["lastKnownState"], "disconnected");
        assert_eq!(report["coverage"]["controllerQuery"], false);
        assert_eq!(owner.revision(), 0);
        assert_eq!(owner.host().calls, 0);
        assert!(fs::read(&store).unwrap() == before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn support_report_refuses_changed_store_desired_and_ownership_after_observation() {
        for kind in ["store", "desired", "ownership"] {
            let (root, store, mut owner) = support_fixture(kind);
            let (path, bytes) = match kind {
                "store" => {
                    let mut value: Value =
                        serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
                    value["onboardingComplete"] = json!(false);
                    (store, serde_json::to_vec(&value).unwrap())
                }
                "desired" => {
                    let desired_paths = owner.transaction.desired_paths();
                    let mut desired = crate::desired::read_desired_snapshot(
                        desired_paths,
                        owner.transaction.uid(),
                    )
                    .unwrap();
                    desired.mode = RoutingMode::Direct;
                    (
                        desired_paths.file.clone(),
                        serde_json::to_vec(&desired).unwrap(),
                    )
                }
                _ => (
                    owner.transaction.cutover_paths().ownership_marker.clone(),
                    br#"{"schemaVersion":1,"generation":3,"phase":"rollbackPreparing"}"#.to_vec(),
                ),
            };
            owner.host_mut().support_read_change = Some((path, bytes));
            assert!(matches!(
                owner.support_report(&profile_request("diagnostics.export", json!({}))),
                Err(NativeOwnerError::OwnershipUnavailable)
            ));
            assert_eq!(owner.revision(), 0);
            assert_eq!(owner.host().calls, 0);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn custom_rule_mutations_share_revision_replay_and_active_restart() {
        let (root, store, mut owner) = fixture("custom-rule");
        let id = "00000000-0000-4000-8000-000000000099";
        let add = profile_request(
            "routing.custom_rules.add",
            json!({"kind":"suffix","action":"direct","value":"*.example.invalid","operationId":"rule-1","expectedRevision":0}),
        );
        let (cached, _) = applied(owner.execute_custom_rule(&add, || id.into()).unwrap());
        assert_eq!(cached.revision, 1);
        let original = fs::read(&store).unwrap();
        let calls = owner.host().calls;
        assert!(matches!(
            owner
                .execute_custom_rule(&add, || panic!("replay generated ID"))
                .unwrap(),
            NativeOwnerExecution::Replay(_)
        ));
        assert_eq!(owner.host().calls, calls);
        assert!(fs::read(&store).unwrap() == original);
        let mut duplicate = add.clone();
        duplicate["params"]
            .as_object_mut()
            .unwrap()
            .remove("operationId");
        duplicate["params"]
            .as_object_mut()
            .unwrap()
            .remove("expectedRevision");
        let NativeOwnerExecution::Applied { cached, .. } =
            owner.execute_custom_rule(&duplicate, || id.into()).unwrap()
        else {
            panic!("duplicate not classified")
        };
        assert_eq!(cached.error, Some(StableErrorCode::Conflict));
        applied(
            owner
                .execute_connection(connect("connect-before-delete", 1))
                .unwrap(),
        );
        let calls = owner.host().calls;
        let delete = profile_request(
            "routing.custom_rules.delete",
            json!({"ruleId":id,"operationId":"rule-2","expectedRevision":2}),
        );
        let (cached, _) = applied(
            owner
                .execute_custom_rule(&delete, || panic!("delete generated ID"))
                .unwrap(),
        );
        assert_eq!(cached.revision, 3);
        assert!(owner.host().calls > calls + 1);
        let payload: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
        assert!(payload["customRules"].as_array().unwrap().is_empty());
        assert!(owner.transaction.desired().unwrap().connected);
        let NativeOwnerExecution::Applied { cached, .. } = owner
            .execute_custom_rule(
                &profile_request("routing.custom_rules.delete", json!({"ruleId":id})),
                String::new,
            )
            .unwrap()
        else {
            panic!("missing not classified")
        };
        assert_eq!(cached.error, Some(StableErrorCode::NotFound));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn custom_rule_candidate_failure_restores_exact_store_or_blocks() {
        for (fail_starts, fail_stop, expected) in [
            (1, false, StableErrorCode::TransitionFailedRestored),
            (2, false, StableErrorCode::ManualRecoveryRequired),
            (0, true, StableErrorCode::ManualRecoveryRequired),
        ] {
            let (root, store, mut owner) = fixture("custom-rule-fault");
            applied(owner.execute_connection(connect("connect", 0)).unwrap());
            let original = fs::read(&store).unwrap();
            owner.host_mut().fail_starts = fail_starts;
            owner.host_mut().fail_stop = fail_stop;
            let request = profile_request(
                "routing.custom_rules.add",
                json!({"kind":"domain","action":"reject","value":"example.invalid","operationId":"fault","expectedRevision":1}),
            );
            let NativeOwnerExecution::Applied { cached, .. } = owner
                .execute_custom_rule(&request, || "00000000-0000-4000-8000-000000000099".into())
                .unwrap()
            else {
                panic!("fault not classified")
            };
            assert_eq!(cached.error, Some(expected));
            assert!(
                fs::read(&store).unwrap() == original,
                "original store was not restored"
            );
            let calls = owner.host().calls;
            assert!(matches!(
                owner
                    .execute_custom_rule(&request, || panic!("fault replay generated ID"))
                    .unwrap(),
                NativeOwnerExecution::Replay(_)
            ));
            assert_eq!(owner.host().calls, calls);
            if expected == StableErrorCode::ManualRecoveryRequired {
                assert!(owner.transaction.blocked());
            } else {
                assert!(owner.transaction.desired().unwrap().connected);
                assert_eq!(owner.actual(), crate::lifecycle::ActualState::Connected);
            }
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn custom_rule_preflight_lock_retry_and_unsafe_store_have_no_effects() {
        let (root, store, mut owner) = fixture("custom-rule-preflight");
        let request = profile_request(
            "routing.custom_rules.add",
            json!({"kind":"domain","action":"direct","value":"example.invalid","operationId":"retry","expectedRevision":0}),
        );
        let before = fs::read(&store).unwrap();
        let lock =
            MigrationLock::acquire(owner.transaction.cutover_paths(), owner.transaction.uid())
                .unwrap();
        assert!(matches!(
            owner
                .execute_custom_rule(&request, || panic!("busy generated ID"))
                .unwrap(),
            NativeOwnerExecution::UncachedPreflightFailure { .. }
        ));
        assert_eq!(owner.revision(), 0);
        assert_eq!(owner.host().calls, 0);
        assert!(fs::read(&store).unwrap() == before);
        drop(lock);
        fs::set_permissions(&store, fs::Permissions::from_mode(0o644)).unwrap();
        let mut uncached = request.clone();
        uncached["params"]
            .as_object_mut()
            .unwrap()
            .remove("operationId");
        let NativeOwnerExecution::Applied { cached, .. } = owner
            .execute_custom_rule(&uncached, || "00000000-0000-4000-8000-000000000099".into())
            .unwrap()
        else {
            panic!("unsafe store not rejected")
        };
        assert_eq!(cached.error, Some(StableErrorCode::InternalError));
        assert_eq!(owner.host().calls, 0);
        assert!(fs::read(&store).unwrap() == before);
        fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
        applied(
            owner
                .execute_custom_rule(&request, || "00000000-0000-4000-8000-000000000099".into())
                .unwrap(),
        );
        assert_eq!(owner.revision(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    fn connect(operation_id: &str, revision: u64) -> OwnerRequest {
        OwnerRequest::new(
            OwnerAction::Connect {
                profile_id: PROFILE.to_owned(),
                mode: Some(RoutingMode::Global),
            },
            Some(operation_id),
            Some(revision),
            MutationDigest::from_semantic_bytes(b"connect/example/global"),
        )
    }

    fn profile_request(method: &str, params: Value) -> Value {
        json!({
            "api": "omavless.control",
            "version": 1,
            "id": "request-1",
            "method": method,
            "params": params,
        })
    }

    fn subscription_add(operation_id: &str, revision: u64) -> Value {
        profile_request(
            "subscriptions.add",
            json!({
                "name": "Private source",
                "url": SUBSCRIPTION_URL,
                "operationId": operation_id,
                "expectedRevision": revision
            }),
        )
    }

    fn subscription_delete(operation_id: &str, revision: u64) -> Value {
        profile_request(
            "subscriptions.delete",
            json!({
                "subscriptionId": SUBSCRIPTION,
                "operationId": operation_id,
                "expectedRevision": revision
            }),
        )
    }

    fn subscription_refresh(operation_id: &str, revision: u64) -> Value {
        json!({
            "api": "omavless.control",
            "version": 1,
            "id": "subscription-refresh-request",
            "method": "subscriptions.refresh",
            "params": {
                "subscriptionId": SUBSCRIPTION,
                "operationId": operation_id,
                "expectedRevision": revision
            }
        })
    }

    fn applied(execution: NativeOwnerExecution) -> (CachedOutcome, NativeMutationOutcome) {
        match execution {
            NativeOwnerExecution::Applied {
                cached,
                outcome: Ok(outcome),
            } => (cached, outcome),
            _ => panic!("native mutation was not successfully applied"),
        }
    }

    #[test]
    fn onboarding_completion_never_touches_connected_intent_or_host() {
        let (root, store_path, mut owner) = fixture("onboarding-connected");
        applied(
            owner
                .execute_connection(connect("initial-connect", 0))
                .unwrap(),
        );
        let mut store: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        store["onboardingComplete"] = json!(false);
        fs::write(&store_path, serde_json::to_vec(&store).unwrap()).unwrap();
        let desired = fs::read(root.join("state/omavless/desired.json")).unwrap();
        let calls = owner.host().calls;
        let request = profile_request(
            "onboarding.complete",
            json!({"operationId":"completion","expectedRevision":1}),
        );
        let (cached, _) = applied(owner.execute_onboarding(&request).unwrap());
        assert_eq!(cached.revision, 2);
        assert_eq!(owner.host().calls, calls);
        assert_eq!(
            fs::read(root.join("state/omavless/desired.json")).unwrap(),
            desired
        );
        assert_eq!(owner.actual(), ActualState::Connected);
        assert_eq!(
            owner.execute_onboarding(&request).unwrap(),
            NativeOwnerExecution::Replay(cached)
        );
        let (no_change, _) = applied(
            owner
                .execute_onboarding(&profile_request("onboarding.complete", json!({})))
                .unwrap(),
        );
        assert_eq!(no_change.revision, 2);
        let written: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        store["onboardingComplete"] = json!(true);
        assert!(written == store);
        assert_eq!(owner.host().calls, calls);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dns_store_only_save_replays_and_requires_settled_off_and_exact_bundle() {
        let (root, store_path, mut owner) = fixture("dns-policy");
        let template = store_path.parent().unwrap().join("route-template.yaml");
        fs::write(&template, include_str!("../../../templates/default.yaml")).unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let before_desired = fs::read(root.join("state/omavless/desired.json")).unwrap();
        let before_template = fs::read(&template).unwrap();
        let before: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        let legacy_bytes = fs::read(&store_path).unwrap();
        let default = profile_request(
            "dns.configure",
            json!({"preset":"preset-default","operationId":"dns-default-noop","expectedRevision":0}),
        );
        let (noop, _) = applied(owner.execute_dns(&default).unwrap());
        assert_eq!(noop.revision, 0);
        assert!(fs::read(&store_path).unwrap() == legacy_bytes);
        let request = profile_request(
            "dns.configure",
            json!({"preset":"google","operationId":"dns-save","expectedRevision":0}),
        );
        let (cached, _) = applied(owner.execute_dns(&request).unwrap());
        assert_eq!(cached.revision, 1);
        // The only host operation is a read-only independent Off observation.
        assert_eq!(owner.host().calls, 2);
        assert_eq!(
            owner.execute_dns(&request).unwrap(),
            NativeOwnerExecution::Replay(cached)
        );
        assert_eq!(owner.host().calls, 2);
        assert_eq!(
            fs::read(root.join("state/omavless/desired.json")).unwrap(),
            before_desired
        );
        assert_eq!(fs::read(&template).unwrap(), before_template);
        let mut saved: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        assert_eq!(
            saved.as_object_mut().unwrap().remove("dnsPreset"),
            Some(json!("google"))
        );
        assert_eq!(saved, before);
        let unchanged = fs::read(&store_path).unwrap();
        let stale = profile_request(
            "dns.configure",
            json!({"preset":"cloudflare","operationId":"dns-stale","expectedRevision":0}),
        );
        assert!(matches!(
            owner.execute_dns(&stale),
            Err(NativeOwnerError::Coordinator(
                crate::mutation::CoordinatorError::RevisionConflict
            ))
        ));
        assert_eq!(fs::read(&store_path).unwrap(), unchanged);
        fs::write(&template, b"# custom configuration\n").unwrap();
        let custom = profile_request(
            "dns.configure",
            json!({"preset":"cloudflare","operationId":"dns-custom","expectedRevision":1}),
        );
        assert!(matches!(
            owner.execute_dns(&custom).unwrap(),
            NativeOwnerExecution::Applied {
                outcome: Err(_),
                ..
            }
        ));
        assert_eq!(fs::read(&store_path).unwrap(), unchanged);
        fs::write(&template, before_template).unwrap();
        applied(owner.execute_connection(connect("dns-connect", 1)).unwrap());
        let connected_store = fs::read(&store_path).unwrap();
        let active = profile_request(
            "dns.configure",
            json!({"preset":"cloudflare","operationId":"dns-active","expectedRevision":2}),
        );
        assert!(matches!(
            owner.execute_dns(&active).unwrap(),
            NativeOwnerExecution::Applied {
                outcome: Err(_),
                ..
            }
        ));
        assert!(fs::read(&store_path).unwrap() == connected_store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn startup_policy_preserves_active_intent_and_shares_replay_revision() {
        let (root, store_path, mut owner) = fixture("startup-policy");
        applied(
            owner
                .execute_connection(connect("startup-connect", 0))
                .unwrap(),
        );
        let before_desired = fs::read(root.join("state/omavless/desired.json")).unwrap();
        let calls = owner.host().calls;
        let request = profile_request(
            "startup.configure",
            json!({"enabled":true,"target":"last","profileId":"","mode":"rule","operationId":"startup-policy","expectedRevision":1}),
        );
        let (cached, _) = applied(owner.execute_startup(&request).unwrap());
        assert_eq!(cached.revision, 2);
        assert_eq!(owner.host().calls, calls);
        assert_eq!(
            fs::read(root.join("state/omavless/desired.json")).unwrap(),
            before_desired
        );
        let store: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        assert_eq!(store["startup"]["enabled"], true);
        assert_eq!(
            owner.execute_startup(&request).unwrap(),
            NativeOwnerExecution::Replay(cached)
        );
        let mut same = request.clone();
        same["params"]
            .as_object_mut()
            .unwrap()
            .remove("operationId");
        same["params"]
            .as_object_mut()
            .unwrap()
            .remove("expectedRevision");
        let (unchanged, outcome) = applied(owner.execute_startup(&same).unwrap());
        assert_eq!(unchanged.revision, 2);
        assert_eq!(
            outcome,
            NativeMutationOutcome::Profile(ProfileMutationOutcome { changed: false })
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn startup_invalid_preflight_preserves_store_and_desired() {
        let (root, store_path, mut owner) = fixture("startup-rejected");
        let before = fs::read(&store_path).unwrap();
        owner.host_mut().fail_stop = true;
        let request = profile_request(
            "startup.configure",
            json!({"enabled":true,"target":"last","profileId":"","mode":"rule"}),
        );
        assert!(matches!(
            owner.execute_startup(&request).unwrap(),
            NativeOwnerExecution::Applied {
                outcome: Err(_),
                ..
            }
        ));
        assert_eq!(fs::read(&store_path).unwrap(), before);
        assert_eq!(owner.revision(), 0);
        assert_eq!(owner.host().calls, 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn connection_and_profile_share_revision_lifecycle_and_replay_owner() {
        let (root, store_path, mut owner) = fixture("shared");
        let (connected, outcome) =
            applied(owner.execute_connection(connect("connect-1", 0)).unwrap());
        assert_eq!(connected.revision, 1);
        assert!(matches!(outcome, NativeMutationOutcome::Connection(_)));
        assert_eq!(owner.actual(), ActualState::Connected);

        let rename = profile_request(
            "profiles.rename",
            json!({
                "profileId": PROFILE,
                "name": "Renamed",
                "operationId": "rename-1",
                "expectedRevision": 1
            }),
        );
        let (renamed, outcome) = applied(owner.execute_profile(&rename).unwrap());
        assert_eq!(renamed.revision, 2);
        assert!(matches!(outcome, NativeMutationOutcome::Profile(_)));
        assert_eq!(owner.actual(), ActualState::Connected);
        let store: Value = serde_json::from_slice(&fs::read(store_path).unwrap()).unwrap();
        assert_eq!(store["profiles"][0]["name"], "Renamed");
        assert_eq!(store["activeId"], PROFILE);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn operation_ids_conflict_across_mutation_families() {
        let (root, store_path, mut owner) = fixture("operation-conflict");
        applied(owner.execute_connection(connect("shared-id", 0)).unwrap());
        let before = fs::read(&store_path).unwrap();
        let calls = owner.host().calls;
        let favorite = profile_request(
            "profiles.favorite",
            json!({
                "profileId": PROFILE,
                "enabled": true,
                "operationId": "shared-id",
                "expectedRevision": 1
            }),
        );
        assert_eq!(
            owner.execute_profile(&favorite),
            Err(NativeOwnerError::Coordinator(
                CoordinatorError::OperationConflict
            ))
        );
        assert_eq!(owner.revision(), 1);
        assert_eq!(owner.host().calls, calls);
        assert_eq!(fs::read(store_path).unwrap(), before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn connection_recovery_blocks_mutations_but_allows_verified_explicit_stop() {
        let (root, store_path, mut owner) = fixture("manual-block");
        applied(owner.execute_connection(connect("connect-1", 0)).unwrap());
        owner.host_mut().fail_stop = true;
        let disconnect = OwnerRequest::new(
            OwnerAction::Disconnect,
            Some("disconnect-1"),
            Some(1),
            MutationDigest::from_semantic_bytes(b"disconnect"),
        );
        let NativeOwnerExecution::Applied {
            cached,
            outcome: Err(NativeTransactionError::Connection(error)),
        } = owner.execute_connection(disconnect).unwrap()
        else {
            panic!("disconnect did not reach the expected blocker");
        };
        assert_eq!(error, ConnectionTransactionError::ManualRecoveryRequired);
        assert_eq!(cached.revision, 1);

        let before = fs::read(&store_path).unwrap();
        let favorite = profile_request(
            "profiles.favorite",
            json!({
                "profileId": PROFILE,
                "enabled": true,
                "operationId": "favorite-1",
                "expectedRevision": 1
            }),
        );
        let NativeOwnerExecution::Applied {
            cached,
            outcome: Err(error),
        } = owner.execute_profile(&favorite).unwrap()
        else {
            panic!("profile mutation bypassed the manual-recovery barrier");
        };
        assert_eq!(cached.revision, 1);
        assert_eq!(error.stable_code(), StableErrorCode::ManualRecoveryRequired);
        assert_eq!(fs::read(&store_path).unwrap(), before);
        // Refusing an unrelated mutation must not promote a connection-only
        // recovery latch to an unrecoverable metadata barrier.
        owner.host_mut().fail_stop = false;
        let disconnect = OwnerRequest::new(
            OwnerAction::Disconnect,
            Some("disconnect-2"),
            Some(1),
            MutationDigest::from_semantic_bytes(b"explicit-recovery-stop"),
        );
        let (cached, _) = applied(owner.execute_connection(disconnect).unwrap());
        assert_eq!(cached.revision, 2);
        assert_eq!(owner.actual(), ActualState::Disconnected);
        assert!(!owner.transaction.blocked());
        let written: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        assert_eq!(written["activeId"], "");
        assert_eq!(written["profiles"].as_array().unwrap().len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicit_stop_does_not_bypass_general_recovery_or_ownership_fences() {
        for general_barrier in [true, false] {
            let (root, _, mut owner) = support_fixture("stop-fences");
            owner.transaction.block_connection();
            if general_barrier {
                owner.transaction.block();
            } else {
                owner.required_ownership.as_mut().unwrap().generation += 1;
            }
            let calls = owner.host().calls;
            let request = OwnerRequest::new(
                OwnerAction::Disconnect,
                Some("safe-stop"),
                Some(0),
                MutationDigest::from_semantic_bytes(b"safe-stop"),
            );
            let result = owner.execute_connection(request);
            if general_barrier {
                assert!(matches!(
                    result,
                    Ok(NativeOwnerExecution::Applied {
                        outcome: Err(_),
                        ..
                    })
                ));
            } else {
                assert_eq!(result, Err(NativeOwnerError::OwnershipUnavailable));
            }
            assert_eq!(owner.host().calls, calls);
            assert!(owner.transaction.blocked());
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn stale_revision_is_shared_across_families_before_side_effects() {
        let (root, store_path, mut owner) = fixture("revision-conflict");
        applied(owner.execute_connection(connect("connect-1", 0)).unwrap());
        let before = fs::read(&store_path).unwrap();
        let calls = owner.host().calls;
        let favorite = profile_request(
            "profiles.favorite",
            json!({
                "profileId": PROFILE,
                "enabled": true,
                "operationId": "favorite-1",
                "expectedRevision": 0
            }),
        );
        assert_eq!(
            owner.execute_profile(&favorite),
            Err(NativeOwnerError::Coordinator(
                CoordinatorError::RevisionConflict
            ))
        );
        assert_eq!(owner.host().calls, calls);
        assert_eq!(fs::read(store_path).unwrap(), before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_python_lock_contention_is_uncached_and_retryable() {
        let (root, store_path, mut owner) = fixture("lock-retry");
        let external =
            MigrationLock::acquire(owner.transaction.cutover_paths(), owner.transaction.uid())
                .unwrap();
        let favorite = profile_request(
            "profiles.favorite",
            json!({
                "profileId": PROFILE,
                "enabled": true,
                "operationId": "favorite-retry",
                "expectedRevision": 0
            }),
        );
        assert_eq!(
            owner.execute_profile(&favorite).unwrap(),
            NativeOwnerExecution::UncachedPreflightFailure {
                revision: 0,
                error: NativeTransactionError::Profile(ProfileTransactionError::Busy)
            }
        );
        assert_eq!(owner.revision(), 0);
        drop(external);

        let (cached, outcome) = applied(owner.execute_profile(&favorite).unwrap());
        assert_eq!(cached.revision, 1);
        assert!(matches!(outcome, NativeMutationOutcome::Profile(_)));
        let store: Value = serde_json::from_slice(&fs::read(store_path).unwrap()).unwrap();
        assert_eq!(store["profiles"][0]["favorite"], true);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subscription_joins_shared_revision_and_fetches_without_store_lock() {
        let (root, store_path, mut owner) = fixture("subscription-shared");
        applied(owner.execute_connection(connect("connect-1", 0)).unwrap());
        let transport = FakeTransport::success(&owner);
        let ids = [SUBSCRIPTION.to_owned(), SUBSCRIPTION_PROFILE.to_owned()];
        let mut ids = ids.into_iter();
        let request = subscription_add("subscription-add-1", 1);
        let (cached, outcome) = applied(
            owner
                .execute_subscription(
                    &request,
                    &transport,
                    || ids.next().unwrap(),
                    || 1_800_000_000_000,
                )
                .unwrap(),
        );
        assert_eq!(cached.revision, 2);
        assert!(matches!(outcome, NativeMutationOutcome::Subscription(_)));
        assert_eq!(transport.calls.get(), 1);
        assert!(transport.lock_was_free.get());
        assert_eq!(owner.actual(), ActualState::Connected);

        let store: Value = serde_json::from_slice(&fs::read(store_path).unwrap()).unwrap();
        assert_eq!(store["subscriptions"].as_array().unwrap().len(), 1);
        assert_eq!(store["profiles"].as_array().unwrap().len(), 2);
        assert_eq!(store["profiles"][1]["subscriptionId"], SUBSCRIPTION);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subscription_fetch_preflight_is_private_reservation_free_and_rechecked() {
        let (root, store_path, mut owner) = fixture("subscription-preflight");
        let request = subscription_add("subscription-preflight-1", 0);
        let before = fs::read(&store_path).unwrap();
        let SubscriptionFetchPreflight::Ready(prepared) =
            owner.preflight_subscription_fetch(&request).unwrap()
        else {
            panic!("fresh remote mutation unexpectedly replayed");
        };
        assert_eq!(prepared.private_url(), SUBSCRIPTION_URL);
        assert_eq!(owner.revision(), 0);
        assert_eq!(fs::read(&store_path).unwrap(), before);

        applied(
            owner
                .execute_connection(connect("connect-after-preflight", 0))
                .unwrap(),
        );
        let transport = FakeTransport::success(&owner);
        assert_eq!(
            owner.execute_subscription(&request, &transport, || unreachable!(), || 0),
            Err(NativeOwnerError::Coordinator(
                CoordinatorError::RevisionConflict
            ))
        );
        assert_eq!(transport.calls.get(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subscription_fetch_preflight_replays_and_blocks_unsafe_external_work() {
        let (root, _store_path, mut owner) = fixture("subscription-preflight-replay");
        let request = subscription_add("subscription-preflight-replay-1", 0);
        let transport = FakeTransport::success(&owner);
        let ids = [SUBSCRIPTION.to_owned(), SUBSCRIPTION_PROFILE.to_owned()];
        let mut ids = ids.into_iter();
        let (cached, _) = applied(
            owner
                .execute_subscription(
                    &request,
                    &transport,
                    || ids.next().unwrap(),
                    || 1_800_000_000_000,
                )
                .unwrap(),
        );
        assert_eq!(cached.revision, 1);
        assert!(matches!(
            owner.preflight_subscription_fetch(&request).unwrap(),
            SubscriptionFetchPreflight::Replay(CachedOutcome {
                import_summary: Some(_),
                stop_outcome: None,
                revision: 1,
                error: None
            })
        ));

        assert!(matches!(
            owner.preflight_subscription_fetch(&subscription_delete("delete", 1)),
            Err(NativeOwnerError::Protocol(
                MutationProtocolError::InvalidArgument
            ))
        ));
        owner.transaction.block();
        assert!(matches!(
            owner.preflight_subscription_fetch(&subscription_add("blocked", 1)),
            Err(NativeOwnerError::ManualRecoveryRequired)
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subscription_refresh_carries_private_snapshot_and_exact_retry_skips_fetch() {
        let (root, store_path, mut owner) = fixture("subscription-refresh-dispatch");
        let transport = FakeTransport::success(&owner);
        let ids = [SUBSCRIPTION.to_owned(), SUBSCRIPTION_PROFILE.to_owned()];
        let mut ids = ids.into_iter();
        applied(
            owner
                .execute_subscription(
                    &subscription_add("add-before-refresh", 0),
                    &transport,
                    || ids.next().unwrap(),
                    || 1_800_000_000_000,
                )
                .unwrap(),
        );

        let request = subscription_refresh("refresh-once", 1);
        let SubscriptionRefreshPreflight::Ready(prepared) =
            owner.preflight_subscription_refresh(&request).unwrap()
        else {
            panic!("fresh refresh unexpectedly replayed");
        };
        assert_eq!(prepared.private_url(), SUBSCRIPTION_URL);
        let body =
            PrivateSubscriptionBody::from_bytes(SUBSCRIPTION_BODY.as_bytes().to_vec()).unwrap();
        let (cached, outcome) = applied(
            owner
                .execute_fetched_subscription_refresh(
                    &request,
                    1,
                    prepared,
                    Ok(body),
                    || "30000000-0000-4000-8000-000000000001".to_owned(),
                    || 1_800_000_000_001,
                )
                .unwrap(),
        );
        assert_eq!(cached.revision, 2);
        assert!(matches!(
            outcome,
            NativeMutationOutcome::SubscriptionRefresh(_)
        ));
        assert!(matches!(
            owner.preflight_subscription_refresh(&request).unwrap(),
            SubscriptionRefreshPreflight::Replay(CachedOutcome {
                import_summary: Some(_),
                stop_outcome: None,
                revision: 2,
                error: None
            })
        ));
        let written = fs::read(store_path).unwrap();
        let rendered = String::from_utf8(written).unwrap();
        assert!(rendered.contains("1800000000001"));
        fs::remove_dir_all(root).unwrap();
    }

    const BLOCKED_SUBSCRIPTION_PROFILE: &str = "30000000-0000-4000-8000-000000000001";
    const BLOCKED_SUBSCRIPTION_URI: &str =
        "vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?fm=private-sentinel#Hidden";

    fn assert_blocked_subscription_row(document: &Value) {
        assert_eq!(document["version"], 5);
        let blocked = document["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == BLOCKED_SUBSCRIPTION_PROFILE)
            .expect("blocked row should be retained");
        assert_eq!(blocked["subscriptionId"], SUBSCRIPTION);
        assert_eq!(blocked["blockedReason"], "unsupported_field");
        assert!(
            blocked["uri"] == BLOCKED_SUBSCRIPTION_URI,
            "original URI changed"
        );
    }

    #[test]
    fn subscription_import_reasons_replay_without_fetch_or_new_store_changes() {
        let (root, store_path, mut owner) = fixture("import-reason-replay");
        let mut transport = FakeTransport::success(&owner);
        transport.body = Some(concat!(
            "vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?security=none&type=tcp#Managed\n",
            "vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?security=none&type=tcp#Managed\n",
            "vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?fm=private-sentinel#Hidden\n",
            "vless://broken"
        ).as_bytes());
        let request = subscription_add("safe-reasons", 0);
        let calls = owner.host().calls;
        let observations = owner.host().observation_calls;
        let mut ids = [
            SUBSCRIPTION,
            SUBSCRIPTION_PROFILE,
            BLOCKED_SUBSCRIPTION_PROFILE,
        ]
        .into_iter();
        let (cached, _) = applied(
            owner
                .execute_subscription(
                    &request,
                    &transport,
                    || ids.next().unwrap().to_owned(),
                    || 100,
                )
                .unwrap(),
        );
        assert!(ids.next().is_none());
        assert_eq!(
            cached.import_summary.unwrap().value(),
            json!({"accepted":2,"duplicates":1,"skipped":1,
            "skipReasons":{"duplicate":1,"invalid_profile":1}})
        );
        assert_eq!(cached.revision, 1);
        assert_eq!(cached.error, None);
        let written = fs::read(&store_path).unwrap();
        let document: Value = serde_json::from_slice(&written).unwrap();
        assert_blocked_subscription_row(&document);
        assert!(document["profiles"].as_array().unwrap().iter().any(|row| {
            row["id"] == SUBSCRIPTION_PROFILE
                && row["subscriptionId"] == SUBSCRIPTION
                && row.get("blockedReason").is_none()
        }));
        assert!(!format!("{cached:?}").contains("private-sentinel"));
        assert_eq!(
            owner
                .execute_subscription(&request, &transport, || unreachable!(), || unreachable!())
                .unwrap(),
            NativeOwnerExecution::Replay(cached)
        );
        assert_eq!(transport.calls.get(), 1);
        assert_eq!(fs::read(&store_path).unwrap(), written);
        assert_eq!(owner.revision(), 1);
        let mut conflict = request;
        conflict["params"]["name"] = json!("Different");
        assert!(
            owner
                .execute_subscription(&conflict, &transport, || unreachable!(), || unreachable!())
                .is_err()
        );
        assert_eq!(transport.calls.get(), 1);
        assert_eq!(owner.host().observation_calls, observations + 1);
        assert_eq!(owner.host().calls, calls + 1);
        assert!(fs::read(&store_path).unwrap() == written);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subscription_all_blocked_is_retained_and_replayed_with_original_uri() {
        let (root, store_path, mut owner) = fixture("import-all-blocked");
        let before = fs::read(&store_path).unwrap();
        let calls = owner.host().calls;
        let observations = owner.host().observation_calls;
        let mut transport = FakeTransport::success(&owner);
        transport.body = Some(BLOCKED_SUBSCRIPTION_URI.as_bytes());
        let request = subscription_add("all-blocked", 0);
        let mut ids = [SUBSCRIPTION, BLOCKED_SUBSCRIPTION_PROFILE].into_iter();
        let (cached, outcome) = applied(
            owner
                .execute_subscription(
                    &request,
                    &transport,
                    || ids.next().unwrap().to_owned(),
                    || 100,
                )
                .unwrap(),
        );
        assert!(ids.next().is_none());
        assert!(matches!(outcome, NativeMutationOutcome::Subscription(_)));
        assert_eq!(cached.revision, 1);
        assert_eq!(cached.error, None);
        assert_eq!(
            cached.import_summary.unwrap().value(),
            json!({"accepted":1,"duplicates":0,"skipped":0,"skipReasons":{}})
        );
        let written = fs::read(&store_path).unwrap();
        assert!(written != before);
        let document: Value = serde_json::from_slice(&written).unwrap();
        assert_blocked_subscription_row(&document);
        assert!(!format!("{cached:?}").contains("private-sentinel"));
        assert_eq!(
            owner
                .execute_subscription(&request, &transport, || unreachable!(), || unreachable!())
                .unwrap(),
            NativeOwnerExecution::Replay(cached)
        );
        assert_eq!(transport.calls.get(), 1);
        assert_eq!(owner.revision(), 1);
        assert_eq!(owner.host().observation_calls, observations + 1);
        assert_eq!(owner.host().calls, calls + 1);
        assert!(fs::read(&store_path).unwrap() == written);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subscription_all_rejected_preserves_store_revision_and_original_reasons() {
        let (root, store_path, mut owner) = fixture("import-all-rejected");
        let before = fs::read(&store_path).unwrap();
        let mut transport = FakeTransport::success(&owner);
        transport.body = Some(b"vless://malformed-private-sentinel");
        let calls = owner.host().calls;
        let request = subscription_add("all-rejected", 0);
        let NativeOwnerExecution::Applied {
            cached,
            outcome: Err(NativeTransactionError::ImportRejected(summary)),
        } = owner
            .execute_subscription(&request, &transport, || unreachable!(), || unreachable!())
            .unwrap()
        else {
            panic!("expected closed rejection");
        };
        assert_eq!(
            summary.value(),
            json!({"accepted":0,"duplicates":0,"skipped":1,"skipReasons":{"invalid_profile":1}})
        );
        assert_eq!(cached.import_summary, Some(summary));
        assert_eq!(cached.error, Some(StableErrorCode::InvalidArgument));
        assert_eq!(owner.revision(), 0);
        assert_eq!(fs::read(&store_path).unwrap(), before);
        assert_eq!(
            owner
                .execute_subscription(&request, &transport, || unreachable!(), || unreachable!())
                .unwrap(),
            NativeOwnerExecution::Replay(cached)
        );
        assert_eq!(transport.calls.get(), 1);
        assert_eq!(owner.revision(), 0);
        assert_eq!(owner.host().calls, calls);
        assert!(fs::read(&store_path).unwrap() == before);
        assert!(!format!("{cached:?}").contains("private-sentinel"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subscription_transport_failure_is_private_cached_and_has_no_store_effect() {
        let (root, store_path, mut owner) = fixture("subscription-failure");
        let before = fs::read(&store_path).unwrap();
        let transport = FakeTransport::failure();
        let request = subscription_add("subscription-failure-1", 0);
        let first = owner
            .execute_subscription(&request, &transport, || unreachable!(), || 0)
            .unwrap();
        let NativeOwnerExecution::Applied {
            cached,
            outcome: Err(error),
        } = first
        else {
            panic!("transport failure was not returned as a bounded mutation error");
        };
        assert_eq!(cached.revision, 0);
        assert_eq!(
            error.stable_code(),
            StableErrorCode::SubscriptionUnavailable
        );
        let public = error.to_string();
        assert!(!public.contains("provider.invalid"));
        assert!(!public.contains("private-token"));
        assert_eq!(fs::read(&store_path).unwrap(), before);

        assert!(matches!(
            owner
                .execute_subscription(&request, &transport, || unreachable!(), || 0)
                .unwrap(),
            NativeOwnerExecution::Replay(_)
        ));
        assert_eq!(transport.calls.get(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn active_subscription_delete_uses_trusted_runtime_observation() {
        let (root, store_path, mut owner) = fixture("subscription-active-delete");
        let transport = FakeTransport::success(&owner);
        let ids = [SUBSCRIPTION.to_owned(), SUBSCRIPTION_PROFILE.to_owned()];
        let mut ids = ids.into_iter();
        applied(
            owner
                .execute_subscription(
                    &subscription_add("subscription-add-1", 0),
                    &transport,
                    || ids.next().unwrap(),
                    || 1_800_000_000_000,
                )
                .unwrap(),
        );
        applied(
            owner
                .execute_connection(OwnerRequest::new(
                    OwnerAction::Connect {
                        profile_id: SUBSCRIPTION_PROFILE.to_owned(),
                        mode: Some(RoutingMode::Global),
                    },
                    Some("connect-managed"),
                    Some(1),
                    MutationDigest::from_semantic_bytes(b"connect/managed/global"),
                ))
                .unwrap(),
        );
        let before = fs::read(&store_path).unwrap();
        let NativeOwnerExecution::Applied {
            cached,
            outcome: Err(error),
        } = owner
            .execute_subscription(
                &subscription_delete("subscription-delete-1", 2),
                &transport,
                || unreachable!(),
                || 0,
            )
            .unwrap()
        else {
            panic!("active subscription delete was not rejected");
        };
        assert_eq!(cached.revision, 2);
        assert_eq!(error.stable_code(), StableErrorCode::Conflict);
        assert_eq!(fs::read(store_path).unwrap(), before);
        fs::remove_dir_all(root).unwrap();
    }
    impl crate::subscription_batch_work::BudgetedSubscriptionTransport for FakeTransport {
        fn fetch_with_budget(
            &self,
            url: &str,
            _budget: std::time::Duration,
        ) -> Result<PrivateSubscriptionBody, SubscriptionTransportError> {
            SubscriptionTransport::fetch(self, url)
        }
    }

    fn batch_request(method: &str, operation: &str) -> Value {
        json!({"api": "omavless.control", "version": 1, "id": "batch-test", "method": method,
            "params": {"instanceId": "owner-instance", "operationId": operation}})
    }

    fn probe_owner_fixture(label: &str) -> (PathBuf, PathBuf, OfflineNativeCoordinator<FakeHost>) {
        let (root, path, owner) = batch_fixture(label);
        let template = path.parent().unwrap().join("route-template.yaml");
        fs::write(
            &template,
            b"dns:\n  nameserver: [https://dns.example/dns-query]\n",
        )
        .unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        (root, path, owner)
    }

    fn probe_request(operation: &str) -> Value {
        let mut request = batch_request("subscriptions.probe", operation);
        request["params"]["subscriptionId"] = json!(SUBSCRIPTION);
        request
    }

    fn probe_rows() -> Vec<omavless_mihomo::probe_plan::ProbeResult> {
        vec![omavless_mihomo::probe_plan::ProbeResult {
            resolved: true,
            reachable: true,
            latency_ms: 12,
        }]
    }

    #[test]
    fn profile_probe_owner_selects_exact_single_or_all_sources_without_store_effects() {
        for selected in [None, Some(PROFILE), Some(SUBSCRIPTION_PROFILE)] {
            let (root, path, mut owner) = probe_owner_fixture("profile-probe-owner");
            let before = fs::read(&path).unwrap();
            let revision = owner.revision();
            let mut request = batch_request("profiles.probe", "profiles");
            request["params"]["expectedRevision"] = json!(revision);
            if let Some(id) = selected {
                request["params"]["profileId"] = json!(id);
            }
            let job = owner.start_subscription_probe(&request).unwrap().unwrap();
            let ids: Vec<_> = job.profiles().iter().map(|p| p.0.as_str()).collect();
            if let Some(id) = selected {
                assert_eq!(ids, vec![id]);
            } else {
                assert_eq!(ids, vec![PROFILE, SUBSCRIPTION_PROFILE]);
            }
            let rows = vec![probe_rows()[0]; ids.len()];
            owner.complete_subscription_probe(job, Ok(rows)).unwrap();
            assert_eq!(owner.revision(), revision);
            assert_eq!(fs::read(&path).unwrap(), before);
            assert!(owner.start_subscription_probe(&request).unwrap().is_none());
            let result = owner
                .subscription_probe_results(&batch_request("profiles.probe_results", "profiles"))
                .unwrap();
            assert_eq!(result["profileId"], json!(selected));
            assert_eq!(
                result["results"].as_array().unwrap().len(),
                if selected.is_some() { 1 } else { 2 }
            );
            let mut changed = request;
            changed["params"]["profileId"] = json!(if selected == Some(PROFILE) {
                SUBSCRIPTION_PROFILE
            } else {
                PROFILE
            });
            assert!(owner.start_subscription_probe(&changed).is_err());
            assert!(
                owner
                    .subscription_probe_results(&batch_request(
                        "subscriptions.probe_results",
                        "profiles"
                    ))
                    .is_err()
            );
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn probe_owner_success_is_volatile_and_exact_retry_has_no_work() {
        let (root, path, mut owner) = probe_owner_fixture("probe-success");
        let bytes = fs::read(&path).unwrap();
        let revision = owner.revision();
        let job = owner
            .start_subscription_probe(&probe_request("probe"))
            .unwrap()
            .unwrap();
        assert_eq!(job.profiles().len(), 1);
        assert!(owner.mutation_operation_known(&probe_request("probe")));
        assert!(owner.mutation_operation_known(&probe_request("ordinary-add")));
        assert!(!owner.mutation_operation_known(&probe_request("unseen")));
        assert_eq!(job.profiles()[0].0, SUBSCRIPTION_PROFILE);
        assert!(
            owner
                .start_subscription_probe(&probe_request("probe"))
                .unwrap()
                .is_none()
        );
        owner.publish_subscription_probe_progress(&job, 1).unwrap();
        owner
            .complete_subscription_probe(job, Ok(probe_rows()))
            .unwrap();
        let result = owner
            .subscription_probe_results(&batch_request("subscriptions.probe_results", "probe"))
            .unwrap();
        assert_eq!(result["version"], 1);
        assert_eq!(result["results"][0]["latencyMs"], 12);
        assert!(!result.to_string().contains("192.0.2"));
        assert!(!result.to_string().contains("Managed"));
        assert!(!result.to_string().contains("private-token"));
        assert_eq!(owner.revision(), revision);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(
            owner
                .start_subscription_probe(&probe_request("probe"))
                .unwrap()
                .is_none()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn probe_owner_cancel_failure_and_bad_rows_never_publish() {
        for kind in ["cancel", "failure", "bad-rows"] {
            let (root, path, mut owner) = probe_owner_fixture(kind);
            let bytes = fs::read(&path).unwrap();
            let revision = owner.revision();
            let job = owner
                .start_subscription_probe(&probe_request("probe"))
                .unwrap()
                .unwrap();
            let flag = job.cancellation();
            if kind == "cancel" {
                owner
                    .cancel_subscription_batch(&batch_request("operations.cancel", "probe"))
                    .unwrap();
                assert!(flag.requested());
            }
            let result = if kind == "bad-rows" {
                Ok(Vec::new())
            } else {
                Err(StableErrorCode::CoreRejected)
            };
            assert!(owner.complete_subscription_probe(job, result).is_err());
            assert!(
                owner
                    .subscription_probe_results(&batch_request(
                        "subscriptions.probe_results",
                        "probe"
                    ))
                    .is_err()
            );
            assert_eq!(
                batch_status(&owner, "probe")["state"],
                if kind == "cancel" {
                    "cancelled"
                } else {
                    "failed"
                }
            );
            assert_eq!(owner.revision(), revision);
            assert_eq!(fs::read(&path).unwrap(), bytes);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn probe_owner_store_template_revision_and_shutdown_fence_results() {
        for kind in [
            "store",
            "template",
            "active-config",
            "revision",
            "desired",
            "shutdown",
        ] {
            let (root, path, mut owner) = probe_owner_fixture(kind);
            let job = owner
                .start_subscription_probe(&probe_request("probe"))
                .unwrap()
                .unwrap();
            match kind {
                "store" => {
                    let mut bytes = fs::read(&path).unwrap();
                    bytes.push(b' ');
                    fs::write(&path, bytes).unwrap();
                }
                "template" => {
                    fs::write(
                        path.parent().unwrap().join("route-template.yaml"),
                        b"dns: {}\n",
                    )
                    .unwrap();
                }
                "active-config" => {
                    let config = path.parent().unwrap().join("config.yaml");
                    fs::write(&config, b"mode: global\n").unwrap();
                    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
                }
                "revision" => {
                    owner.execute_profile(&json!({"api":"omavless.control","version":1,"id":"test","method":"profiles.favorite","params":{"operationId":"favorite","profileId":PROFILE,"enabled":true}})).unwrap();
                }
                "desired" => {
                    let mut desired = owner.transaction.desired().unwrap();
                    desired.generation += 1;
                    write_desired(
                        owner.transaction.desired_paths(),
                        owner.transaction.uid(),
                        &desired,
                    )
                    .unwrap();
                }
                _ => owner.stop_batch_operations().unwrap(),
            }
            assert!(
                owner
                    .complete_subscription_probe(job, Ok(probe_rows()))
                    .is_err()
            );
            assert!(
                owner
                    .subscription_probe_results(&batch_request(
                        "subscriptions.probe_results",
                        "probe"
                    ))
                    .is_err()
            );
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn probe_owner_namespace_stale_results_and_cleanup_failure_are_fenced() {
        let (root, path, mut owner) = probe_owner_fixture("probe-namespace");
        let job = owner
            .start_subscription_probe(&probe_request("probe"))
            .unwrap()
            .unwrap();
        assert!(
            owner
                .start_subscription_batch(&batch_request("subscriptions.refresh_all", "probe"))
                .is_err()
        );
        assert!(
            owner
                .start_subscription_batch(&batch_request("subscriptions.refresh_all", "different"))
                .is_err()
        );
        assert!(
            owner
                .start_subscription_probe(&probe_request("ordinary-add"))
                .is_err()
        );
        owner
            .complete_subscription_probe(job, Ok(probe_rows()))
            .unwrap();
        let mut changed = fs::read(&path).unwrap();
        changed.push(b' ');
        fs::write(&path, changed).unwrap();
        assert!(
            owner
                .subscription_probe_results(&batch_request("subscriptions.probe_results", "probe"))
                .is_err()
        );
        let job = owner
            .start_subscription_probe(&probe_request("cleanup-failure"))
            .unwrap()
            .unwrap();
        assert!(
            owner
                .complete_subscription_probe(job, Err(StableErrorCode::ManualRecoveryRequired))
                .is_err()
        );
        assert_eq!(owner.actual(), ActualState::ManualRecoveryRequired);
        assert_eq!(
            batch_status(&owner, "cleanup-failure")["error"]["code"],
            "manual_recovery_required"
        );
        assert!(
            owner
                .start_subscription_probe(&probe_request("blocked"))
                .is_err()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn probe_owner_cache_is_bounded_and_abort_allows_successor() {
        let (root, _, mut owner) = probe_owner_fixture("probe-cache");
        let job = owner
            .start_subscription_probe(&probe_request("aborted"))
            .unwrap()
            .unwrap();
        let ticket = job.supervisor_ticket();
        let cancel = job.cancellation();
        drop(job);
        owner.abort_subscription_batch(ticket).unwrap();
        assert!(cancel.requested());
        for index in 0..17 {
            let job = owner
                .start_subscription_probe(&probe_request(&format!("probe-{index}")))
                .unwrap()
                .unwrap();
            owner
                .complete_subscription_probe(job, Ok(probe_rows()))
                .unwrap();
        }
        assert_eq!(owner.probe_results.len(), 16);
        assert!(
            owner
                .subscription_probe_results(&batch_request(
                    "subscriptions.probe_results",
                    "probe-0"
                ))
                .is_err()
        );
        assert!(
            owner
                .subscription_probe_results(&batch_request(
                    "subscriptions.probe_results",
                    "probe-16"
                ))
                .is_ok()
        );
        fs::remove_dir_all(root).unwrap();
    }

    fn daily_configure(revision: u64) -> Value {
        omavless_control_protocol::make_request("daily-config", "subscriptions.schedule.configure", json!({"subscriptionId":SUBSCRIPTION,"enabled":true,"operationId":"daily-enable","expectedRevision":revision})).unwrap()
    }

    #[test]
    fn daily_schedule_owner_consumes_before_fetch_and_publishes_one_atomic_result() {
        let (root, path, mut owner) = batch_fixture("daily-admission");
        let desired = fs::read(&owner.transaction.desired_paths().file).unwrap();
        let calls = owner.host().calls;
        let request = daily_configure(1);
        applied(
            owner
                .execute_subscription_schedule(&request, || 1000)
                .unwrap(),
        );
        assert_eq!(owner.revision(), 2);
        assert!(matches!(
            owner
                .execute_subscription_schedule(&request, || panic!("replay read clock"))
                .unwrap(),
            NativeOwnerExecution::Replay(_)
        ));
        let mut job = owner
            .start_due_subscription_batch("owner-instance", "scheduled-one", 1000)
            .unwrap()
            .unwrap();
        assert_eq!(owner.revision(), 3);
        let admitted = fs::read(&path).unwrap();
        let value: Value = serde_json::from_slice(&admitted).unwrap();
        assert_eq!(value["subscriptions"][0]["updatedAt"], 10);
        assert_eq!(
            value["subscriptions"][0]["refreshSchedule"]["lastAttempt"]["disposition"],
            "admitted"
        );
        assert_eq!(
            value["subscriptions"][0]["refreshSchedule"]["nextDueAt"],
            86_401_000
        );
        assert!(
            owner
                .start_due_subscription_batch("owner-instance", "duplicate", 1000)
                .unwrap()
                .is_none()
        );
        assert!(
            owner
                .start_subscription_batch(&batch_request(
                    "subscriptions.refresh_all",
                    "manual-contender"
                ))
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), admitted);
        run_batch(&owner, &mut job);
        owner.complete_subscription_batch(job, || 1001).unwrap();
        assert_eq!(owner.revision(), 4);
        let value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["subscriptions"][0]["updatedAt"], 1001);
        assert_eq!(
            value["subscriptions"][0]["refreshSchedule"]["lastAttempt"]["disposition"],
            "committed"
        );
        assert_eq!(batch_status(&owner, "scheduled-one")["state"], "succeeded");
        assert!(
            owner
                .start_due_subscription_batch("owner-instance", "too-early", 1002)
                .unwrap()
                .is_none()
        );
        assert_eq!(owner.host().calls, calls);
        assert_eq!(
            fs::read(&owner.transaction.desired_paths().file).unwrap(),
            desired
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn daily_schedule_cancel_failure_and_manual_win_preserve_feed_and_consumed_slot() {
        for scenario in ["cancel", "fetch-failure", "url-changed"] {
            let (root, path, mut owner) = batch_fixture("daily-refusal");
            applied(
                owner
                    .execute_subscription_schedule(&daily_configure(1), || 1000)
                    .unwrap(),
            );
            let manual = owner
                .start_subscription_batch(&batch_request(
                    "subscriptions.refresh_all",
                    "manual-first",
                ))
                .unwrap()
                .unwrap();
            let before = fs::read(&path).unwrap();
            assert!(
                owner
                    .start_due_subscription_batch("owner-instance", "busy", 1000)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(fs::read(&path).unwrap(), before);
            owner
                .abort_subscription_batch(manual.supervisor_ticket())
                .unwrap();
            drop(manual);
            let mut job = owner
                .start_due_subscription_batch("owner-instance", "scheduled-one", 1000)
                .unwrap()
                .unwrap();
            if scenario == "fetch-failure" {
                assert!(
                    job.step(
                        &FakeTransport::failure(),
                        &crate::remote_fetch::RemoteFetchPool::default(),
                        &mut || SUBSCRIPTION_PROFILE.to_owned()
                    )
                    .is_err()
                );
            } else {
                run_batch(&owner, &mut job);
                if scenario == "cancel" {
                    owner
                        .cancel_subscription_batch(&batch_request(
                            "operations.cancel",
                            "scheduled-one",
                        ))
                        .unwrap();
                } else {
                    let mut value: Value =
                        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                    value["subscriptions"][0]["url"] = json!("https://changed.invalid/feed");
                    fs::write(&path, value.to_string()).unwrap();
                }
            }
            let _ = owner.complete_subscription_batch(job, || 2000);
            let value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(value["subscriptions"][0]["updatedAt"], 10);
            assert_eq!(
                value["subscriptions"][0]["refreshSchedule"]["lastAttempt"]["disposition"],
                if scenario == "cancel" {
                    "cancelled_before_commit"
                } else {
                    "failed_before_commit"
                }
            );
            assert!(
                owner
                    .start_due_subscription_batch("owner-instance", "no-retry", 2001)
                    .unwrap()
                    .is_none()
            );
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn daily_schedule_post_rename_ambiguity_fences_resend_and_reconstructs_unknown() {
        let (root, path, mut owner) = batch_fixture("daily-unknown");
        applied(
            owner
                .execute_subscription_schedule(&daily_configure(1), || 1000)
                .unwrap(),
        );
        let mut job = owner
            .start_due_subscription_batch("owner-instance", "scheduled-unknown", 1000)
            .unwrap()
            .unwrap();
        run_batch(&owner, &mut job);
        assert!(
            owner
                .complete_subscription_batch_with_store(
                    job,
                    || 2000,
                    |path, uid, snapshot, updates, now| {
                        // Existing effect seam: real store rename, then lost finalization.
                        crate::subscription_mutation::commit_subscription_refresh_batch(
                            path, uid, snapshot, updates, now,
                        )?;
                        Err(crate::subscription_mutation::SubscriptionMutationCommitError::StoreIo)
                    }
                )
                .is_err()
        );
        assert!(
            owner
                .start_due_subscription_batch("owner-instance", "must-not-resend", 2001)
                .is_err()
        );
        let bytes = fs::read(&path).unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["subscriptions"][0]["updatedAt"], 2000);
        let store = omavless_domain::private_store::parse_private_store(
            std::str::from_utf8(&bytes).unwrap(),
        )
        .unwrap();
        assert_eq!(
            store
                .subscription_schedule(SUBSCRIPTION, "new-instance")
                .unwrap()["lastAttempt"]["disposition"],
            "unknown"
        );
        assert!(store.due_subscription(2001).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    fn batch_fixture(label: &str) -> (PathBuf, PathBuf, OfflineNativeCoordinator<FakeHost>) {
        let (root, path, mut owner) = fixture(label);
        let transport = FakeTransport::success(&owner);
        let mut ids = [SUBSCRIPTION.to_owned(), SUBSCRIPTION_PROFILE.to_owned()].into_iter();
        applied(
            owner
                .execute_subscription(
                    &subscription_add("ordinary-add", 0),
                    &transport,
                    || ids.next().unwrap(),
                    || 10,
                )
                .unwrap(),
        );
        owner.initialize_batch_operations("owner-instance").unwrap();
        (root, path, owner)
    }

    fn run_batch(owner: &OfflineNativeCoordinator<FakeHost>, job: &mut NativeSubscriptionBatch) {
        let transport = FakeTransport::success(owner);
        assert_eq!(
            job.step(
                &transport,
                &crate::remote_fetch::RemoteFetchPool::default(),
                &mut || SUBSCRIPTION_PROFILE.to_owned()
            )
            .unwrap(),
            crate::subscription_batch_work::BatchWorkStep::Ready
        );
        assert!(transport.lock_was_free.get());
    }

    fn batch_status(owner: &OfflineNativeCoordinator<FakeHost>, id: &str) -> Value {
        owner
            .subscription_batch_status(&batch_request("operations.get", id))
            .unwrap()["operation"]
            .clone()
    }

    struct ProviderTransport {
        paths: CutoverPaths,
        uid: u32,
        fail: bool,
    }
    impl crate::provider_refresh::RuleProviderTransport for ProviderTransport {
        fn discover(
            &self,
            _: std::time::Duration,
        ) -> Result<
            Vec<omavless_mihomo::rule_provider::RuleProviderTarget>,
            crate::provider_refresh::ProviderRefreshError,
        > {
            assert!(MigrationLock::acquire(&self.paths, self.uid).is_ok());
            Ok(omavless_mihomo::rule_provider::refresh_targets(
                &json!({"providers":{"synthetic":{"vehicleType":"http"}}}),
            )
            .unwrap())
        }
        fn update(
            &self,
            _: &omavless_mihomo::rule_provider::RuleProviderTarget,
            _: std::time::Duration,
        ) -> Result<(), crate::provider_refresh::ProviderRefreshError> {
            assert!(MigrationLock::acquire(&self.paths, self.uid).is_ok());
            if self.fail {
                Err(crate::provider_refresh::ProviderRefreshError::Rejected)
            } else {
                Ok(())
            }
        }
    }
    fn provider_fixture() -> (
        PathBuf,
        PathBuf,
        OfflineNativeCoordinator<FakeHost>,
        ProviderTransport,
    ) {
        let (root, path, mut owner) = fixture("provider");
        let request = OwnerRequest::new(
            OwnerAction::Connect {
                profile_id: PROFILE.to_owned(),
                mode: Some(RoutingMode::Rule),
            },
            Some("connect"),
            Some(0),
            MutationDigest::from_semantic_bytes(b"provider-fixture-connect"),
        );
        applied(owner.execute_connection(request).unwrap());
        let config = path.parent().unwrap().join("config.yaml");
        fs::write(&config, b"mode: rule\n").unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        owner.initialize_batch_operations("owner-instance").unwrap();
        let transport = ProviderTransport {
            paths: owner.transaction.cutover_paths().clone(),
            uid: owner.uid(),
            fail: false,
        };
        (root, path, owner, transport)
    }
    fn provider_start(
        owner: &mut OfflineNativeCoordinator<FakeHost>,
        transport: &ProviderTransport,
        operation: &str,
    ) -> NativeProviderRefresh {
        use crate::provider_refresh::RuleProviderTransport;
        let request = batch_request("routing.refresh_providers", operation);
        let ProviderRefreshAdmission::Discover(snapshot) =
            owner.preflight_provider_refresh(&request).unwrap()
        else {
            panic!("unexpected replay");
        };
        let targets = transport
            .discover(std::time::Duration::from_secs(1))
            .unwrap();
        owner
            .start_provider_refresh(&request, snapshot, targets)
            .unwrap()
            .unwrap()
    }
    #[test]
    fn provider_owner_commits_once_and_shares_registry_replay_and_collision_namespace() {
        let (root, path, mut owner, transport) = provider_fixture();
        let mut job = provider_start(&mut owner, &transport, "refresh");
        owner.publish_provider_refresh_progress(&job).unwrap();
        assert_eq!(
            job.step(&transport, &crate::remote_fetch::RemoteFetchPool::default()),
            Ok(crate::provider_refresh::ProviderRefreshStep::Ready)
        );
        owner
            .complete_provider_refresh(job, || 9, || Ok(()))
            .unwrap();
        assert_eq!(owner.revision(), 2);
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap()["rulesUpdatedAt"],
            9
        );
        assert_eq!(batch_status(&owner, "refresh")["state"], "succeeded");
        assert_eq!(
            batch_status(&owner, "refresh")["method"],
            "routing.refresh_providers"
        );
        assert!(matches!(
            owner
                .preflight_provider_refresh(&batch_request("routing.refresh_providers", "refresh"))
                .unwrap(),
            ProviderRefreshAdmission::Replay(_)
        ));
        assert!(
            owner
                .start_subscription_batch(&batch_request("subscriptions.refresh_all", "refresh"))
                .is_err()
        );
        assert!(owner.execute_connection(connect("refresh", 2)).is_err());
        let mut next = provider_start(&mut owner, &transport, "refresh-two");
        next.step(&transport, &crate::remote_fetch::RemoteFetchPool::default())
            .unwrap();
        owner
            .complete_provider_refresh(next, || 1, || Ok(()))
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap()["rulesUpdatedAt"],
            10
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn provider_owner_failure_cancel_and_stale_snapshot_never_stamp() {
        for scenario in [
            "failure",
            "cancel",
            "cancel_identity",
            "cancel_failure",
            "store",
            "config",
            "disconnect",
            "identity",
        ] {
            let (root, path, mut owner, mut transport) = provider_fixture();
            let mut job = provider_start(&mut owner, &transport, "refresh");
            let before = fs::read(&path).unwrap();
            transport.fail = matches!(scenario, "failure" | "cancel_failure");
            let _ = job.step(&transport, &crate::remote_fetch::RemoteFetchPool::default());
            match scenario {
                "cancel" | "cancel_identity" | "cancel_failure" => {
                    owner
                        .cancel_subscription_batch(&batch_request("operations.cancel", "refresh"))
                        .unwrap();
                }
                "store" => {
                    let mut document: Value = serde_json::from_slice(&before).unwrap();
                    document["onboardingComplete"] = json!(false);
                    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
                }
                "config" => {
                    fs::write(
                        path.parent().unwrap().join("config.yaml"),
                        b"mode: direct\n",
                    )
                    .unwrap();
                }
                "disconnect" => {
                    applied(
                        owner
                            .execute_connection(OwnerRequest::new(
                                OwnerAction::Disconnect,
                                Some("disconnect"),
                                Some(1),
                                MutationDigest::from_semantic_bytes(b"provider-disconnect"),
                            ))
                            .unwrap(),
                    );
                }
                _ => {}
            }
            let expected = fs::read(&path).unwrap();
            let _ = owner.complete_provider_refresh(
                job,
                || panic!("failed provider job read timestamp"),
                || {
                    assert!(
                        scenario != "cancel_identity",
                        "cancelled job verified controller identity"
                    );
                    if scenario == "identity" {
                        Err(crate::provider_refresh::ProviderRefreshError::Unavailable)
                    } else {
                        Ok(())
                    }
                },
            );
            assert!(fs::read(&path).unwrap() == expected);
            assert_eq!(
                batch_status(&owner, "refresh")["state"],
                if matches!(scenario, "cancel" | "cancel_identity" | "cancel_failure") {
                    "cancelled"
                } else {
                    "failed"
                }
            );
            if scenario.starts_with("cancel") {
                assert_eq!(owner.revision(), 1);
            }
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn batch_owner_commits_once_and_replays_without_fetch_or_store_read() {
        let (root, path, mut owner) = batch_fixture("batch-success");
        let mut request = batch_request("subscriptions.refresh_all", "batch-1");
        request["params"]["expectedRevision"] = json!(1);
        let mut job = owner.start_subscription_batch(&request).unwrap().unwrap();
        run_batch(&owner, &mut job);
        owner.publish_subscription_batch_progress(&job).unwrap();
        assert_eq!(batch_status(&owner, "batch-1")["progress"]["completed"], 1);
        owner.complete_subscription_batch(job, || 20).unwrap();
        assert_eq!(owner.revision(), 2);
        assert_eq!(batch_status(&owner, "batch-1")["state"], "succeeded");
        assert_eq!(batch_status(&owner, "batch-1")["outcomeRevision"], 2);
        let bytes = fs::read(&path).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["subscriptions"][0]["updatedAt"],
            20
        );
        fs::remove_file(&path).unwrap();
        assert!(owner.start_subscription_batch(&request).unwrap().is_none());
        assert!(
            !owner
                .cancel_subscription_batch(&batch_request("operations.cancel", "batch-1"))
                .unwrap()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batch_owner_cancellation_before_fetch_and_after_preparation_never_writes() {
        for prepared in [false, true] {
            let (root, path, mut owner) = batch_fixture("batch-cancel");
            let before = fs::read(&path).unwrap();
            let mut job = owner
                .start_subscription_batch(&batch_request("subscriptions.refresh_all", "cancel"))
                .unwrap()
                .unwrap();
            if prepared {
                run_batch(&owner, &mut job);
            }
            assert!(
                owner
                    .cancel_subscription_batch(&batch_request("operations.cancel", "cancel"))
                    .unwrap()
            );
            if !prepared {
                let transport = FakeTransport::failure();
                assert_eq!(
                    job.step(
                        &transport,
                        &crate::remote_fetch::RemoteFetchPool::default(),
                        &mut || panic!("cancelled work generated an ID")
                    ),
                    Err(crate::subscription_batch_work::BatchWorkError::Cancelled)
                );
                assert_eq!(transport.calls.get(), 0);
            }
            assert!(
                owner
                    .complete_subscription_batch(job, || panic!("cancelled batch read clock"))
                    .is_err()
            );
            assert_eq!(batch_status(&owner, "cancel")["state"], "cancelled");
            assert_eq!(owner.revision(), 1);
            assert_eq!(fs::read(&path).unwrap(), before);
            assert!(
                owner
                    .start_subscription_batch(&batch_request("subscriptions.refresh_all", "next"))
                    .unwrap()
                    .is_some()
            );
            owner.stop_batch_operations().unwrap();
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn batch_owner_disconnect_revision_wins_over_ready_batch() {
        let (root, path, mut owner) = batch_fixture("batch-disconnect");
        applied(
            owner
                .execute_connection(connect("connect-before", 1))
                .unwrap(),
        );
        let mut job = owner
            .start_subscription_batch(&batch_request("subscriptions.refresh_all", "stale"))
            .unwrap()
            .unwrap();
        run_batch(&owner, &mut job);
        let request = OwnerRequest::new(
            OwnerAction::Disconnect,
            Some("disconnect"),
            Some(2),
            MutationDigest::new([42; 32]),
        );
        applied(owner.execute_connection(request).unwrap());
        let before = fs::read(&path).unwrap();
        assert_eq!(
            owner.complete_subscription_batch(job, || panic!("stale batch read clock")),
            Err(NativeOwnerError::Coordinator(
                CoordinatorError::RevisionConflict
            ))
        );
        assert_eq!(owner.revision(), 3);
        assert_eq!(batch_status(&owner, "stale")["state"], "failed");
        assert_eq!(fs::read(&path).unwrap(), before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batch_owner_namespace_blocks_both_directions_and_external_preflight() {
        let (root, _path, mut owner) = batch_fixture("batch-ids");
        assert!(matches!(
            owner.start_subscription_batch(&batch_request(
                "subscriptions.refresh_all",
                "ordinary-add"
            )),
            Err(NativeOwnerError::LongOperation(
                crate::long_operation::LongOperationError::OperationConflict
            ))
        ));
        let _job = owner
            .start_subscription_batch(&batch_request("subscriptions.refresh_all", "long-id"))
            .unwrap()
            .unwrap();
        assert!(matches!(
            owner.preflight_subscription_fetch(&subscription_add("long-id", 1)),
            Err(NativeOwnerError::Coordinator(
                CoordinatorError::OperationConflict
            ))
        ));
        assert!(matches!(
            owner.preflight_subscription_refresh(&subscription_refresh("long-id", 1)),
            Err(NativeOwnerError::Coordinator(
                CoordinatorError::OperationConflict
            ))
        ));
        assert!(matches!(
            owner.execute_connection(connect("long-id", 1)),
            Err(NativeOwnerError::Coordinator(
                CoordinatorError::OperationConflict
            ))
        ));
        assert!(matches!(
            owner.start_subscription_batch(&batch_request("subscriptions.refresh_all", "another")),
            Err(NativeOwnerError::LongOperation(
                crate::long_operation::LongOperationError::Busy
            ))
        ));
        owner.stop_batch_operations().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batch_owner_empty_success_does_not_write_or_read_clock_or_advance_revision() {
        let (root, path, mut owner) = fixture("batch-empty");
        owner.initialize_batch_operations("owner-instance").unwrap();
        let before = fs::read(&path).unwrap();
        let inode = fs::metadata(&path).unwrap().ino();
        let job = owner
            .start_subscription_batch(&batch_request("subscriptions.refresh_all", "empty"))
            .unwrap()
            .unwrap();
        owner
            .complete_subscription_batch(job, || panic!("empty batch read clock"))
            .unwrap();
        assert_eq!(owner.revision(), 0);
        assert_eq!(batch_status(&owner, "empty")["state"], "succeeded");
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batch_owner_rejects_changed_store_without_overwriting_external_change() {
        let (root, path, mut owner) = batch_fixture("batch-store-change");
        let mut job = owner
            .start_subscription_batch(&batch_request("subscriptions.refresh_all", "store-change"))
            .unwrap()
            .unwrap();
        run_batch(&owner, &mut job);
        let mut store: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        store["subscriptions"][0]["url"] = json!("https://changed.invalid/feed");
        let before = serde_json::to_vec(&store).unwrap();
        fs::write(&path, &before).unwrap();
        assert!(owner.complete_subscription_batch(job, || 20).is_err());
        assert_eq!(owner.revision(), 1);
        assert_eq!(batch_status(&owner, "store-change")["state"], "failed");
        assert_eq!(fs::read(&path).unwrap(), before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batch_owner_shutdown_revokes_ready_work_and_stops_admission() {
        let (root, path, mut owner) = batch_fixture("batch-shutdown");
        let before = fs::read(&path).unwrap();
        let mut job = owner
            .start_subscription_batch(&batch_request("subscriptions.refresh_all", "shutdown"))
            .unwrap()
            .unwrap();
        run_batch(&owner, &mut job);
        owner.stop_batch_operations().unwrap();
        owner.stop_batch_operations().unwrap();
        assert!(
            owner
                .complete_subscription_batch(job, || panic!("revoked job read clock"))
                .is_err()
        );
        assert!(
            owner
                .start_subscription_batch(&batch_request("subscriptions.refresh_all", "new"))
                .is_err()
        );
        assert_eq!(batch_status(&owner, "shutdown")["state"], "failed");
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(owner.revision(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batch_pending_preset_blocks_start_replay_and_prepared_commit() {
        for phase in ["start", "replay", "commit"] {
            let (root, path, mut owner) = batch_fixture("batch-preset-barrier");
            let request = batch_request("subscriptions.refresh_all", "guarded");
            let mut job = if phase == "start" {
                None
            } else {
                let mut job = owner.start_subscription_batch(&request).unwrap().unwrap();
                run_batch(&owner, &mut job);
                Some(job)
            };
            if phase == "replay" {
                owner
                    .complete_subscription_batch(job.take().unwrap(), || 20)
                    .unwrap();
            }
            let before = fs::read(&path).unwrap();
            let revision = owner.revision();
            let marker = owner
                .transaction
                .desired_paths()
                .directory
                .join("routing-preset.pending.json");
            fs::write(&marker, b"interrupted").unwrap();
            if phase == "commit" {
                assert!(matches!(
                    owner.complete_subscription_batch(job.take().unwrap(), || panic!(
                        "no clock read"
                    )),
                    Err(NativeOwnerError::ManualRecoveryRequired)
                ));
                assert_eq!(
                    batch_status(&owner, "guarded")["error"]["code"],
                    "manual_recovery_required"
                );
            } else {
                assert!(matches!(
                    owner.start_subscription_batch(&request),
                    Err(NativeOwnerError::ManualRecoveryRequired)
                ));
            }
            assert_eq!(fs::read(&path).unwrap(), before);
            assert_eq!(owner.revision(), revision);
            assert!(marker.exists());
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn batch_uncertain_store_write_blocks_owner_without_rewriting_or_replay() {
        for after_replace in [false, true] {
            let (root, path, mut owner) = batch_fixture("batch-uncertain-write");
            let request = batch_request("subscriptions.refresh_all", "uncertain");
            let mut job = owner.start_subscription_batch(&request).unwrap().unwrap();
            run_batch(&owner, &mut job);
            let before = fs::read(&path).unwrap();
            let revision = owner.revision();
            let result = owner.complete_subscription_batch_with_store(
                job,
                || 20,
                |path, uid, snapshot, entries, timestamp| {
                    if after_replace {
                        crate::subscription_mutation::commit_subscription_refresh_batch(
                            path, uid, snapshot, entries, timestamp,
                        )
                        .unwrap();
                    }
                    Err(SubscriptionMutationCommitError::StoreIo)
                },
            );
            assert!(matches!(
                result,
                Err(NativeOwnerError::ManualRecoveryRequired)
            ));
            let after = fs::read(&path).unwrap();
            assert_eq!(after != before, after_replace);
            assert_eq!(owner.revision(), revision);
            assert!(owner.transaction.blocked());
            assert_eq!(
                batch_status(&owner, "uncertain")["error"]["code"],
                "manual_recovery_required"
            );
            let favorite = profile_request(
                "profiles.favorite",
                json!({"profileId":PROFILE,"enabled":true}),
            );
            let NativeOwnerExecution::Applied {
                outcome: Err(error),
                ..
            } = owner.execute_profile(&favorite).unwrap()
            else {
                panic!("ordinary mutation bypassed uncertain batch write");
            };
            assert_eq!(error.stable_code(), StableErrorCode::ManualRecoveryRequired);
            assert!(matches!(
                owner.start_subscription_batch(&request),
                Err(NativeOwnerError::ManualRecoveryRequired)
            ));
            assert!(matches!(
                owner.start_subscription_batch(&batch_request("subscriptions.refresh_all", "next")),
                Err(NativeOwnerError::ManualRecoveryRequired)
            ));
            assert_eq!(fs::read(&path).unwrap(), after);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn batch_owner_ownership_withdrawal_prevents_commit() {
        let (root, path, mut owner) = batch_fixture("batch-ownership");
        let before = fs::read(&path).unwrap();
        let mut job = owner
            .start_subscription_batch(&batch_request("subscriptions.refresh_all", "ownership"))
            .unwrap()
            .unwrap();
        run_batch(&owner, &mut job);
        owner.required_ownership = Some(OwnershipFence {
            phase: OwnershipPhase::Rust,
            generation: 99,
        });
        assert_eq!(
            owner.complete_subscription_batch(job, || panic!("unowned job read clock")),
            Err(NativeOwnerError::OwnershipUnavailable)
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(owner.revision(), 1);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn batch_owner_remains_available_during_fetch_and_cancel_beats_fetch_failure() {
        use std::sync::mpsc;
        use std::time::Duration;
        struct PausedTransport {
            started: mpsc::Sender<()>,
            release: mpsc::Receiver<()>,
        }
        impl crate::subscription_batch_work::BudgetedSubscriptionTransport for PausedTransport {
            fn fetch_with_budget(
                &self,
                _url: &str,
                _budget: Duration,
            ) -> Result<PrivateSubscriptionBody, SubscriptionTransportError> {
                self.started.send(()).unwrap();
                self.release.recv_timeout(Duration::from_secs(5)).unwrap();
                Err(SubscriptionTransportError::Unavailable)
            }
        }
        let (root, path, mut owner) = batch_fixture("batch-concurrent");
        let before = fs::read(&path).unwrap();
        let mut job = owner
            .start_subscription_batch(&batch_request("subscriptions.refresh_all", "concurrent"))
            .unwrap()
            .unwrap();
        let (started, ready) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = job.step(
                &PausedTransport {
                    started,
                    release: wait,
                },
                &crate::remote_fetch::RemoteFetchPool::default(),
                &mut || panic!("failed fetch generated IDs"),
            );
            (job, result)
        });
        let began = ready.recv_timeout(Duration::from_secs(5));
        let status =
            owner.subscription_batch_status(&batch_request("operations.get", "concurrent"));
        let cancelled =
            owner.cancel_subscription_batch(&batch_request("operations.cancel", "concurrent"));
        // Release/join before assertions so failures cannot leave a blocked worker.
        let _ = release.send(());
        let (job, result) = worker.join().unwrap();
        assert!(began.is_ok());
        assert!(status.is_ok());
        assert_eq!(cancelled, Ok(true));
        assert_eq!(
            result,
            Err(crate::subscription_batch_work::BatchWorkError::Cancelled)
        );
        assert!(
            owner
                .complete_subscription_batch(job, || panic!("cancel read clock"))
                .is_err()
        );
        assert_eq!(batch_status(&owner, "concurrent")["state"], "cancelled");
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(owner.revision(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batch_owner_supervisor_reclaims_lost_worker_without_revoking_successor() {
        let (root, path, mut owner) = batch_fixture("batch-lost-worker");
        let before = fs::read(&path).unwrap();
        let job = owner
            .start_subscription_batch(&batch_request("subscriptions.refresh_all", "lost"))
            .unwrap()
            .unwrap();
        let ticket = job.supervisor_ticket();
        let stale = ticket.clone();
        drop(job); // models failed spawn/panicked worker before returning its payload
        owner.abort_subscription_batch(ticket).unwrap();
        assert_eq!(batch_status(&owner, "lost")["state"], "failed");
        let mut next = owner
            .start_subscription_batch(&batch_request("subscriptions.refresh_all", "successor"))
            .unwrap()
            .unwrap();
        assert!(owner.abort_subscription_batch(stale).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        run_batch(&owner, &mut next);
        owner.complete_subscription_batch(next, || 20).unwrap();
        assert_eq!(batch_status(&owner, "successor")["state"], "succeeded");
        assert_eq!(owner.revision(), 2);
        fs::remove_dir_all(root).unwrap();
    }
}
