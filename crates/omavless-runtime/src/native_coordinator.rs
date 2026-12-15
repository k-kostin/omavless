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
#[cfg(any(test, feature = "developer-conditional-close"))]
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
    #[cfg(any(test, feature = "developer-conditional-close"))]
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
            #[cfg(any(test, feature = "developer-conditional-close"))]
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

    // A normal client has no close workspace or pending previews to invalidate.
    #[cfg(not(any(test, feature = "developer-conditional-close")))]
    fn invalidate_connection_close(&mut self) {}

    #[cfg(not(any(test, feature = "developer-conditional-close")))]
    fn invalidate_close_for_new_operation(&mut self, _: Option<&str>) {}

    #[cfg(any(test, feature = "developer-conditional-close"))]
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
#[path = "native_coordinator/tests.rs"]
mod tests;
