// SPDX-License-Identifier: MIT

//! Transaction ordering for the native runtime owner.
//!
//! The executor deliberately has no IPC entry point. It makes desired-state
//! persistence, core preparation, startup, verification, commit, cleanup, and
//! rollback ordering executable behind the production ownership gate.

use crate::desired::{
    DesiredError, DesiredPaths, DesiredState, MAX_GENERATION, OwnedObservation, ReconcileAction,
    RoutingMode, read_desired, reconcile, write_desired,
};
use crate::native_coordinator::connection_admission::ConnectionAdmission;
pub use crate::support_diagnostics::HostSupportFacts;
use omavless_control_protocol::StableErrorCode;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActualState {
    Disconnected,
    Starting,
    Connected,
    Reconnecting,
    Stopping,
    Failed,
    ManualRecoveryRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostStepError {
    Observation,
    Prepare,
    Start,
    RouteBaselineUnavailable,
    Commit,
    Stop,
    Cleanup,
}

#[cfg(feature = "product-image-witness")]
#[derive(Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum CloseEpochAdmission {
    Legacy,
    Ready,
    Busy,
    Refused,
}

#[cfg(feature = "developer-conditional-close")]
#[derive(Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum CloseRegistration {
    Disabled,
    Developer,
    Product,
}

impl fmt::Display for HostStepError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Observation => "Runtime ownership observation failed",
            Self::Prepare => "Connection preparation failed",
            Self::Start => "Mihomo startup failed",
            Self::RouteBaselineUnavailable => "The managed routing baseline is unavailable",
            Self::Commit => "Prepared connection commit failed",
            Self::Stop => "Mihomo cleanup failed",
            Self::Cleanup => "Prepared connection cleanup failed",
        })
    }
}

impl std::error::Error for HostStepError {}

/// Read-only target admission has distinct public classifications. A profile
/// unsupported by this product/core gate is never diagnosed as missing DNS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionPreflightError {
    DnsPairRequired,
    UnsupportedProfile,
}
impl ConnectionPreflightError {
    fn lifecycle_error(self) -> LifecycleError {
        match self {
            Self::DnsPairRequired => LifecycleError::DnsPairRequired,
            Self::UnsupportedProfile => LifecycleError::UnsupportedProfile,
        }
    }
}

/// Fresh facts from the trusted local process/sysfs/controller view. These
/// fields do not establish routing, DNS, internet reachability or TUN ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeLocalObservation {
    pub owned_core_running: bool,
    /// Exact-name inventory in the trusted procfs view, not service ownership.
    pub visible_mihomo_count: u8,
    /// Subset of the visible count proven to be our disposable no-TUN probe.
    pub owned_auxiliary_mihomo_count: u8,
    /// Visible TUN interfaces only; no interface is attributed to this core.
    pub visible_tun_count: u8,
    /// Configured/retained device names relevant to our collision and cleanup
    /// boundary. Falls back to the whole visible inventory for unknown config.
    /// This is not proof of ownership or of routes/DNS protection.
    pub managed_tun_count: u8,
    /// True only after PID-authenticated read-only configuration verification.
    /// False includes unavailable/unverified, not necessarily bad configuration.
    pub owned_controller_config_verified: bool,
    pub desired_profile_matches_owned: bool,
}

/// Fixed-purpose package host boundary. Inputs are semantic desired state;
/// there is no arbitrary argv, shell, service or privileged-command surface.
pub trait LifecycleHost {
    /// Read-only availability of the installed application-startup integration.
    /// Setup can enable it after this owner was constructed; no unit is changed.
    fn startup_configuration_available(&self) -> bool {
        false
    }
    #[cfg(feature = "developer-conditional-close")]
    #[doc(hidden)]
    fn close_registration(&self) -> CloseRegistration {
        #[cfg(feature = "product-image-witness")]
        return CloseRegistration::Disabled;
        #[cfg(not(feature = "product-image-witness"))]
        return CloseRegistration::Developer;
    }
    #[cfg(feature = "product-image-witness")]
    #[doc(hidden)]
    fn close_epoch_admission(&self) -> CloseEpochAdmission {
        CloseEpochAdmission::Legacy
    }
    #[cfg(feature = "product-image-witness")]
    #[doc(hidden)]
    fn complete_close_epoch(
        &mut self,
        _original: &crate::conditional_close_candidate::CloseEpochCompletion,
    ) {
    }
    #[cfg(feature = "product-image-witness")]
    #[doc(hidden)]
    fn complete_group_close_epoch(
        &mut self,
        _original: &crate::conditional_close_candidate::GroupCompletion,
    ) {
    }
    #[cfg(feature = "product-image-witness")]
    #[doc(hidden)]
    fn matches_close_retirement(&self, _original: &crate::native_host::CloseObservation) -> bool {
        false
    }
    #[cfg(feature = "product-image-witness")]
    #[doc(hidden)]
    fn complete_close_retirement(
        &mut self,
        _original: &crate::conditional_close_candidate::CloseEpochRetirement,
    ) {
    }
    #[cfg(feature = "product-image-witness")]
    #[doc(hidden)]
    fn refuse_close_epoch(&mut self) {}
    /// Unsupported hosts cannot manufacture an observation or a close permit.
    /// This seam does not expose any IPC action by itself.
    #[doc(hidden)]
    fn capture_connection_close(
        &mut self,
        _desired: &DesiredState,
    ) -> Result<crate::native_host::CloseObservation, HostStepError> {
        Err(HostStepError::Observation)
    }
    /// Counts from the most recently spawned owned core only. No health claim,
    /// log strings, network access or mutation; None means no captured child.
    fn core_diagnostics(&self) -> Option<crate::core_diagnostics::CoreDiagnostics> {
        None
    }
    /// Recent fixed category tokens only; raw owned-core lines never cross IPC.
    fn core_log_hints(&self) -> Option<crate::core_diagnostics::CoreLogHints> {
        None
    }
    /// Bounded, read-only setup/service/file facts; no core execution or probe.
    fn support_facts(&self, _connected: bool) -> Option<HostSupportFacts> {
        None
    }
    fn auxiliary_slot(&self) -> Option<std::sync::Arc<crate::auxiliary_core::AuxiliarySlot>> {
        None
    }
    fn probe_paths(&self) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        None
    }
    fn ping_binding(
        &mut self,
        _desired: &DesiredState,
        _deadline: std::time::Instant,
    ) -> Result<crate::tun_ping::Binding, HostStepError> {
        Err(HostStepError::Observation)
    }
    fn statistics_off_context(&self) -> Option<crate::native_host::StatsOffContext> {
        None
    }
    fn statistics_off_current(&self) -> bool {
        false
    }

    /// Internal detached-reader capture; implementations must perform no I/O.
    fn statistics_context(
        &self,
        _desired: &DesiredState,
    ) -> Option<crate::native_host::StatsReadContext> {
        None
    }
    fn statistics_context_current(
        &self,
        _desired: &DesiredState,
        _context: &crate::native_host::StatsReadContext,
    ) -> bool {
        false
    }

    fn traffic_counters(
        &mut self,
        _desired: &DesiredState,
    ) -> Result<crate::traffic::TrafficCounters, HostStepError> {
        Err(HostStepError::Observation)
    }
    fn active_connection_count(&mut self, _desired: &DesiredState) -> Result<u32, HostStepError> {
        Err(HostStepError::Observation)
    }
    fn active_connection_overview(
        &mut self,
        _desired: &DesiredState,
    ) -> Result<crate::connection_overview::ConnectionOverview, HostStepError> {
        Err(HostStepError::Observation)
    }
    fn active_connection_rows(
        &mut self,
        _desired: &DesiredState,
    ) -> Result<crate::connection_rows::ConnectionRows, HostStepError> {
        Err(HostStepError::Observation)
    }
    /// Explicit private process/chain projection; unsupported hosts stay closed.
    fn active_connection_details(
        &mut self,
        _desired: &DesiredState,
    ) -> Result<crate::connection_rows::ConnectionDetails, HostStepError> {
        Err(HostStepError::Observation)
    }
    /// Fresh local observation only: no DNS/routes/internet/VPN-health proof.
    /// Existing hosts remain unsupported until they explicitly implement it.
    fn fresh_observation(
        &mut self,
        _desired: &DesiredState,
    ) -> Result<NativeLocalObservation, HostStepError> {
        Err(HostStepError::Observation)
    }
    /// Fixed-purpose attribution only; never supplied by an IPC caller.
    fn route_core_identity(&mut self) -> Option<(u32, [u8; 32])> {
        None
    }
    /// Validate future login preparation without staging/replacing the active
    /// connection. Hosts must opt in; unsupported readiness fails closed.
    fn validate_startup(&mut self, _desired: &DesiredState) -> Result<(), HostStepError> {
        Err(HostStepError::Prepare)
    }
    /// Read-only admission before persisting a new connected intent or
    /// stopping an already connected owner. In particular, a missing DNS pair
    /// must never turn a server/mode switch into a failed rollback.
    fn connection_preflight(&mut self) -> Result<(), HostStepError> {
        Ok(())
    }
    /// Trusted host qualification for a candidate native WG credential.
    /// No client family label or configuration flag can provide this proof.
    fn native_profile_preflight(&mut self) -> Result<(), HostStepError> {
        Ok(())
    }
    /// Select from the trusted current store, not caller-provided protocol.
    /// Legacy synthetic hosts keep their existing DNS-only preflight behavior.
    fn connection_preflight_for(
        &mut self,
        _desired: &DesiredState,
    ) -> Result<(), ConnectionPreflightError> {
        self.connection_preflight()
            .map_err(|_| ConnectionPreflightError::DnsPairRequired)
    }
    fn observe(&mut self, desired: &DesiredState) -> Result<OwnedObservation, HostStepError>;
    fn prepare(&mut self, desired: &DesiredState) -> Result<(), HostStepError>;
    fn start_prepared(&mut self) -> Result<(), HostStepError>;
    fn start_prepared_interruptible(
        &mut self,
        stop_requested: &dyn Fn() -> bool,
    ) -> Result<(), HostStepError> {
        if stop_requested() {
            return Err(HostStepError::Start);
        }
        self.start_prepared()
    }
    fn commit_prepared(&mut self) -> Result<(), HostStepError>;
    fn stop_owned(&mut self) -> Result<(), HostStepError>;
    fn last_owned_stop(&self) -> Option<crate::core::StopOutcome> {
        None
    }
    fn verify_explicit_stop(&mut self, desired: &DesiredState) -> Result<bool, HostStepError> {
        self.observe(desired)
            .map(|facts| reconcile(desired, facts) == ReconcileAction::SettledDisconnected)
    }
    fn discard_prepared(&mut self) -> Result<(), HostStepError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleError {
    InvalidRequest,
    DnsPairRequired,
    UnsupportedProfile,
    State,
    TransitionFailedRestored,
    // A refused explicit transition has already verified the Off outcome.
    RouteBaselineUnavailable(LifecycleOutcome),
    RecoveryFailed,
    ManualRecoveryRequired,
    StopCleanupUnverified(crate::core::StopOutcome),
}

impl LifecycleError {
    #[must_use]
    pub const fn stable_code(self) -> StableErrorCode {
        match self {
            Self::InvalidRequest => StableErrorCode::InvalidArgument,
            Self::DnsPairRequired => StableErrorCode::DnsPairRequired,
            Self::UnsupportedProfile => StableErrorCode::CoreRejected,
            Self::State => StableErrorCode::InternalError,
            Self::TransitionFailedRestored => StableErrorCode::TransitionFailedRestored,
            Self::RouteBaselineUnavailable(_) => StableErrorCode::CapabilityUnavailable,
            Self::RecoveryFailed => StableErrorCode::CoreRejected,
            Self::ManualRecoveryRequired | Self::StopCleanupUnverified(_) => {
                StableErrorCode::ManualRecoveryRequired
            }
        }
    }
}

impl fmt::Display for LifecycleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidRequest => "Connection request is invalid",
            Self::DnsPairRequired => "Set up the managed DNS pair before connecting",
            Self::UnsupportedProfile => "This profile is not available for connection",
            Self::State => "Connection state could not be updated",
            Self::TransitionFailedRestored => "Connection transition failed and was restored",
            Self::RouteBaselineUnavailable(_) => "The managed routing baseline is unavailable",
            Self::RecoveryFailed => "Connection recovery failed",
            Self::ManualRecoveryRequired | Self::StopCleanupUnverified(_) => {
                "Manual recovery is required"
            }
        })
    }
}

impl std::error::Error for LifecycleError {}

// Fixed failure-only journal evidence. Never format a desired state, profile,
// host error, path or OS error. Keep the original error and recovery barrier;
// a diagnostic must not authorize a retry, reset or weaker cleanup proof.
#[derive(Clone, Copy)]
enum DisconnectPhase {
    ReadIntent,
    WriteIntent,
    StopOwned,
    DiscardPrepared,
    VerifyEmpty,
}

impl DisconnectPhase {
    const fn code(self) -> &'static str {
        match self {
            Self::ReadIntent => "read_intent",
            Self::WriteIntent => "write_intent",
            Self::StopOwned => "stop_owned",
            Self::DiscardPrepared => "discard_prepared",
            Self::VerifyEmpty => "verify_empty",
        }
    }
}

fn disconnect_step<T>(
    result: Result<T, LifecycleError>,
    phase: DisconnectPhase,
) -> Result<T, LifecycleError> {
    result.inspect_err(|_| eprintln!("OmaVLESS disconnect failed: {}", phase.code()))
}

impl From<DesiredError> for LifecycleError {
    fn from(_value: DesiredError) -> Self {
        Self::State
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LifecycleOutcome {
    pub actual: ActualState,
    pub generation: u64,
    pub changed: bool,
    pub stop_outcome: Option<crate::core::StopOutcome>,
}

/// Trusted owner observation for one profile-store target. This contains no
/// store-derived `activeId`: active status is proven from durable desired
/// state plus the owned host observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProfileTargetObservation {
    pub active: bool,
    pub mode: RoutingMode,
}

pub struct LifecycleExecutor<H> {
    host: H,
    paths: DesiredPaths,
    uid: u32,
    actual: ActualState,
}

#[cfg(test)]
impl LifecycleExecutor<crate::native_host::NativeLifecycleHost> {
    /// Only the fixed private no-TUN fixture constructor can use this. Derive
    /// readiness from its actual retained child/controller, not injected facts.
    pub(crate) fn adopt_owned_close_fixture(&mut self) -> Result<(), HostStepError> {
        let desired = self.read().map_err(|_| HostStepError::Observation)?;
        self.host.verify_close_fixture(&desired)?;
        self.actual = ActualState::Connected;
        Ok(())
    }
}

impl<H: LifecycleHost> LifecycleExecutor<H> {
    #[must_use]
    pub const fn new(host: H, paths: DesiredPaths, uid: u32) -> Self {
        Self {
            host,
            paths,
            uid,
            actual: ActualState::Disconnected,
        }
    }

    #[must_use]
    pub const fn actual(&self) -> ActualState {
        self.actual
    }

    #[must_use]
    pub const fn host(&self) -> &H {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    pub fn into_host(self) -> H {
        self.host
    }

    fn read(&self) -> Result<DesiredState, LifecycleError> {
        read_desired(&self.paths, self.uid).map_err(Into::into)
    }

    fn write(&self, state: &DesiredState) -> Result<(), LifecycleError> {
        write_desired(&self.paths, self.uid, state).map_err(Into::into)
    }

    fn next_generation(current: u64, steps: u64) -> Result<u64, LifecycleError> {
        current
            .checked_add(steps)
            .filter(|generation| *generation <= MAX_GENERATION)
            .ok_or(LifecycleError::State)
    }

    fn outcome(&self, state: &DesiredState, changed: bool) -> LifecycleOutcome {
        LifecycleOutcome {
            actual: self.actual,
            generation: state.generation,
            changed,
            stop_outcome: None,
        }
    }

    fn observe_or_manual(
        &mut self,
        desired: &DesiredState,
    ) -> Result<OwnedObservation, LifecycleError> {
        self.host.observe(desired).map_err(|_| {
            self.actual = ActualState::ManualRecoveryRequired;
            LifecycleError::ManualRecoveryRequired
        })
    }

    fn discard_or_manual(&mut self) -> Result<(), LifecycleError> {
        self.host.discard_prepared().map_err(|_| {
            self.actual = ActualState::ManualRecoveryRequired;
            LifecycleError::ManualRecoveryRequired
        })
    }

    fn verify_empty(&mut self, desired: &DesiredState) -> Result<(), LifecycleError> {
        let observed = self.observe_or_manual(desired)?;
        if reconcile(desired, observed) != ReconcileAction::SettledDisconnected {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        Ok(())
    }

    fn verify_connected(&mut self, desired: &DesiredState) -> Result<(), LifecycleError> {
        let observed = self.observe_or_manual(desired)?;
        if reconcile(desired, observed) != ReconcileAction::AdoptConnected {
            return Err(LifecycleError::RecoveryFailed);
        }
        Ok(())
    }

    fn cleanup_failed_connect(
        &mut self,
        armed: &DesiredState,
        rollback: &DesiredState,
        admission: &mut ConnectionAdmission<'_, '_>,
    ) -> Result<(), LifecycleError> {
        self.actual = ActualState::Stopping;
        if self
            .connection_host(admission, |host| host.stop_owned())?
            .is_err()
        {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(self.unverified_stop());
        }
        self.connection_discard(admission)?;
        // Keep desired connected until owned runtime cleanup is proven. This
        // prevents an ambiguous live core from being reported as disconnected.
        let empty_observation = self.connection_observe(armed, admission)?;
        let empty = !empty_observation.service_active
            && !empty_observation.controller_ready
            && empty_observation.core_count == 0
            && empty_observation.tun_count == 0;
        if !empty {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        if admission
            .write_desired(&self.paths, self.uid, rollback)
            .is_err()
        {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        self.actual = ActualState::Disconnected;
        Ok(())
    }

    fn restore_previous_connected(
        &mut self,
        attempted: &DesiredState,
        rollback: &DesiredState,
        admission: &mut ConnectionAdmission<'_, '_>,
        cancellation: Option<&crate::connect_cancellation::Running<'_>>,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        if cancellation.is_some_and(|attempt| attempt.requested()) {
            return self.cancel_connect(admission, None);
        }
        self.actual = ActualState::Stopping;
        let stopped = self.connection_host(admission, |host| host.stop_owned())?;
        if cancellation.is_some_and(|attempt| {
            attempt.requested() || (stopped.is_err() && attempt.cancellation_won())
        }) {
            return self.cancel_connect(admission, Some(stopped));
        }
        if stopped.is_err() {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(self.unverified_stop());
        }
        let discarded = self.connection_discard(admission);
        let empty = discarded
            .and_then(|()| self.connection_observe(attempted, admission))
            .is_ok_and(|facts| {
                !facts.service_active
                    && !facts.controller_ready
                    && facts.core_count == 0
                    && facts.tun_count == 0
            });
        if !empty {
            if cancellation.is_some_and(|attempt| attempt.cancellation_won()) {
                return self.cancel_connect(admission, Some(Err(HostStepError::Cleanup)));
            }
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        if cancellation.is_some_and(|attempt| attempt.requested()) {
            return self.cancel_connect(admission, Some(stopped));
        }
        let prepared = self.connection_host(admission, |host| host.prepare(rollback))?;
        if cancellation.is_some_and(|attempt| {
            attempt.requested() || (prepared.is_err() && attempt.cancellation_won())
        }) {
            return self.cancel_connect(admission, Some(stopped));
        }
        let armed = prepared.is_ok()
            && admission
                .write_desired(&self.paths, self.uid, rollback)
                .is_ok();
        if !armed {
            if cancellation.is_some_and(|attempt| attempt.cancellation_won()) {
                return self.cancel_connect(admission, Some(stopped));
            }
            let _ = self.connection_host(admission, |host| host.discard_prepared());
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        self.actual = ActualState::Reconnecting;
        if let Some(outcome) = self.start_and_commit(rollback, admission, cancellation)? {
            return if outcome.actual == ActualState::Disconnected {
                Ok(outcome)
            } else {
                Err(LifecycleError::TransitionFailedRestored)
            };
        }
        if cancellation.is_some_and(|attempt| attempt.cancellation_won()) {
            return self.cancel_connect(admission, None);
        }
        self.actual = ActualState::ManualRecoveryRequired;
        Err(LifecycleError::ManualRecoveryRequired)
    }

    fn replace_connected(
        &mut self,
        current: &DesiredState,
        target: DesiredState,
        admission: &mut ConnectionAdmission<'_, '_>,
        registration: Option<crate::connect_cancellation::Registration<'_>>,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        self.connection_host(admission, |host| host.connection_preflight_for(&target))?
            .map_err(ConnectionPreflightError::lifecycle_error)?;
        let attempted = DesiredState {
            generation: Self::next_generation(current.generation, 1)?,
            ..target
        };
        let rollback = DesiredState {
            generation: Self::next_generation(current.generation, 2)?,
            ..current.clone()
        };
        // A refused start during restoration can require one final Off intent
        // after both attempted and rollback generations have been used.
        Self::next_generation(current.generation, 3)?;
        let cancellation = registration
            .map(|entry| entry.enter().ok_or(LifecycleError::ManualRecoveryRequired))
            .transpose()?;
        let cancellation = cancellation.as_ref();

        // Persist the requested target before stopping the old owner. A crash
        // can therefore reconcile toward the user's latest intent instead of
        // silently resurrecting an obsolete profile or mode.
        if cancellation.is_some_and(|attempt| attempt.requested()) {
            return self.cancel_connect(admission, None);
        }
        if let Err(error) = admission.write_desired(&self.paths, self.uid, &attempted) {
            if cancellation.is_some_and(|attempt| attempt.cancellation_won()) {
                return self.cancel_connect(admission, None);
            }
            return Err(error);
        }
        self.actual = ActualState::Reconnecting;
        if cancellation.is_some_and(|attempt| attempt.requested()) {
            return self.cancel_connect(admission, None);
        }
        let stopped = self.connection_host(admission, |host| host.stop_owned())?;
        if cancellation.is_some_and(|attempt| {
            attempt.requested() || (stopped.is_err() && attempt.cancellation_won())
        }) {
            return self.cancel_connect(admission, Some(stopped));
        }
        if stopped.is_err() {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(self.unverified_stop());
        }
        if self
            .connection_host(admission, |host| host.prepare(&attempted))?
            .is_err()
        {
            if cancellation.is_some_and(|attempt| attempt.requested()) {
                return self.cancel_connect(admission, Some(stopped));
            }
            return self.restore_previous_connected(&attempted, &rollback, admission, cancellation);
        }
        if cancellation.is_some_and(|attempt| attempt.requested()) {
            return self.cancel_connect(admission, Some(stopped));
        }
        if let Some(outcome) = self.start_and_commit(&attempted, admission, cancellation)? {
            return Ok(outcome);
        }
        self.restore_previous_connected(&attempted, &rollback, admission, cancellation)
    }

    pub fn connect(
        &mut self,
        profile_id: &str,
        mode: RoutingMode,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        self.connect_requested(profile_id, Some(mode))
    }

    pub fn connect_requested(
        &mut self,
        profile_id: &str,
        mode: Option<RoutingMode>,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        self.connect_requested_admitted(profile_id, mode, &mut ConnectionAdmission::ordinary())
    }

    fn connection_host<T, E>(
        &mut self,
        admission: &mut ConnectionAdmission<'_, '_>,
        step: impl FnOnce(&mut H) -> Result<T, E>,
    ) -> Result<Result<T, E>, LifecycleError> {
        if admission.recheck().is_err() {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        let result = step(&mut self.host);
        if admission.recheck().is_err() {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        Ok(result)
    }
    fn connection_observe(
        &mut self,
        desired: &DesiredState,
        admission: &mut ConnectionAdmission<'_, '_>,
    ) -> Result<OwnedObservation, LifecycleError> {
        self.connection_host(admission, |host| host.observe(desired))?
            .map_err(|_| {
                self.actual = ActualState::ManualRecoveryRequired;
                LifecycleError::ManualRecoveryRequired
            })
    }
    fn connection_discard(
        &mut self,
        admission: &mut ConnectionAdmission<'_, '_>,
    ) -> Result<(), LifecycleError> {
        self.connection_host(admission, |host| host.discard_prepared())?
            .map_err(|_| {
                self.actual = ActualState::ManualRecoveryRequired;
                LifecycleError::ManualRecoveryRequired
            })
    }
    fn connection_verify(
        &mut self,
        desired: &DesiredState,
        admission: &mut ConnectionAdmission<'_, '_>,
    ) -> Result<(), LifecycleError> {
        if reconcile(desired, self.connection_observe(desired, admission)?)
            != ReconcileAction::AdoptConnected
        {
            return Err(LifecycleError::RecoveryFailed);
        }
        Ok(())
    }
    pub(crate) fn connect_requested_admitted(
        &mut self,
        profile_id: &str,
        mode: Option<RoutingMode>,
        admission: &mut ConnectionAdmission<'_, '_>,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        self.connect_with_cancellation(profile_id, mode, admission, None)
    }

    pub(crate) fn connect_with_cancellation(
        &mut self,
        profile_id: &str,
        mode: Option<RoutingMode>,
        admission: &mut ConnectionAdmission<'_, '_>,
        registration: Option<crate::connect_cancellation::Registration<'_>>,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        admission.recheck()?;
        let current = self.read()?;
        let mode = mode.unwrap_or(current.mode);
        let target = DesiredState {
            schema_version: current.schema_version,
            generation: current.generation,
            connected: true,
            profile_id: profile_id.to_owned(),
            mode,
        };
        target
            .validate()
            .map_err(|_| LifecycleError::InvalidRequest)?;
        let observed = self.connection_observe(&current, admission)?;
        match reconcile(&current, observed) {
            ReconcileAction::AdoptConnected
                if current.profile_id == profile_id && current.mode == mode =>
            {
                self.connection_host(admission, |host| host.connection_preflight_for(&target))?
                    .map_err(ConnectionPreflightError::lifecycle_error)?;
                self.actual = ActualState::Connected;
                return Ok(self.outcome(&current, false));
            }
            ReconcileAction::SettledDisconnected => {}
            ReconcileAction::AdoptConnected => {
                return self.replace_connected(&current, target, admission, registration);
            }
            _ => {
                self.actual = ActualState::ManualRecoveryRequired;
                return Err(LifecycleError::ManualRecoveryRequired);
            }
        }

        // Reserve both generations before side effects: one for arming the
        // connect and one for a credential-free disconnected rollback.
        let armed_generation = Self::next_generation(current.generation, 1)?;
        let rollback_generation = Self::next_generation(current.generation, 2)?;
        let armed = DesiredState {
            generation: armed_generation,
            ..target
        };
        let rollback = DesiredState {
            generation: rollback_generation,
            ..current
        };

        self.connection_host(admission, |host| host.connection_preflight_for(&armed))?
            .map_err(ConnectionPreflightError::lifecycle_error)?;
        let cancellation = registration
            .map(|entry| entry.enter().ok_or(LifecycleError::ManualRecoveryRequired))
            .transpose()?;
        let cancellation = cancellation.as_ref();
        self.actual = ActualState::Starting;
        if cancellation.is_some_and(|attempt| attempt.requested()) {
            return self.cancel_connect(admission, None);
        }
        if self
            .connection_host(admission, |host| host.prepare(&armed))?
            .is_err()
        {
            if cancellation.is_some_and(|attempt| attempt.cancellation_won()) {
                return self.cancel_connect(admission, None);
            }
            self.connection_discard(admission)?;
            self.actual = ActualState::Disconnected;
            return Err(LifecycleError::TransitionFailedRestored);
        }
        if cancellation.is_some_and(|attempt| attempt.requested()) {
            return self.cancel_connect(admission, None);
        }
        if let Err(error) = admission.write_desired(&self.paths, self.uid, &armed) {
            if cancellation.is_some_and(|attempt| attempt.cancellation_won()) {
                return self.cancel_connect(admission, None);
            }
            self.connection_discard(admission)?;
            self.actual = ActualState::Disconnected;
            return Err(error);
        }
        if let Some(outcome) = self.start_and_commit(&armed, admission, cancellation)? {
            return Ok(outcome);
        }
        if cancellation.is_some_and(|attempt| attempt.cancellation_won()) {
            return self.cancel_connect(admission, None);
        }
        self.cleanup_failed_connect(&armed, &rollback, admission)?;
        Err(LifecycleError::TransitionFailedRestored)
    }

    fn start_and_commit(
        &mut self,
        desired: &DesiredState,
        admission: &mut ConnectionAdmission<'_, '_>,
        cancellation: Option<&crate::connect_cancellation::Running<'_>>,
    ) -> Result<Option<LifecycleOutcome>, LifecycleError> {
        let requested = || cancellation.is_some_and(|attempt| attempt.requested());
        let started = self.connection_host(admission, |host| {
            host.start_prepared_interruptible(&requested)
        })?;
        if started == Err(HostStepError::RouteBaselineUnavailable) {
            let cancelled = cancellation.is_some_and(|attempt| attempt.cancellation_won());
            // The host refused before arming or spawning. Discard its staged
            // config and verify Off without trying to start a rollback child.
            let off = self.cancel_connect(admission, Some(Ok(())))?;
            return if cancelled {
                Ok(Some(off))
            } else {
                Err(LifecycleError::RouteBaselineUnavailable(off))
            };
        }
        if started.is_err()
            || requested()
            || self.connection_verify(desired, admission).is_err()
            || cancellation.is_some_and(|attempt| attempt.cancellation_won())
            || self
                .connection_host(admission, |host| host.commit_prepared())?
                .is_err()
        {
            return Ok(None);
        }
        self.actual = ActualState::Connected;
        Ok(Some(self.outcome(desired, true)))
    }

    fn cancel_connect(
        &mut self,
        admission: &mut ConnectionAdmission<'_, '_>,
        previous_stop: Option<Result<(), HostStepError>>,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        // A Stop or cleanup already attempted by this transition is evidence
        // for its Off outcome. An unverified attempt is not retried here.
        let outcome = self
            .read()
            .and_then(|current| self.disconnect_current(current, admission, previous_stop));
        outcome.map_err(|error| {
            self.actual = ActualState::ManualRecoveryRequired;
            match error {
                LifecycleError::StopCleanupUnverified(_) => error,
                _ => LifecycleError::ManualRecoveryRequired,
            }
        })
    }

    pub fn set_mode(&mut self, mode: RoutingMode) -> Result<LifecycleOutcome, LifecycleError> {
        let current = self.read()?;
        let observed = self.observe_or_manual(&current)?;
        match reconcile(&current, observed) {
            ReconcileAction::SettledDisconnected => {
                self.actual = ActualState::Disconnected;
                if current.mode == mode {
                    return Ok(self.outcome(&current, false));
                }
                let target = DesiredState {
                    generation: Self::next_generation(current.generation, 1)?,
                    mode,
                    ..current
                };
                self.write(&target)?;
                Ok(self.outcome(&target, true))
            }
            ReconcileAction::AdoptConnected => {
                if current.mode == mode {
                    self.host
                        .connection_preflight_for(&current)
                        .map_err(ConnectionPreflightError::lifecycle_error)?;
                    self.actual = ActualState::Connected;
                    return Ok(self.outcome(&current, false));
                }
                let target = DesiredState {
                    mode,
                    ..current.clone()
                };
                self.replace_connected(&current, target, &mut ConnectionAdmission::ordinary(), None)
            }
            ReconcileAction::RecoverConnected
            | ReconcileAction::StopOwned
            | ReconcileAction::ManualRecoveryRequired => {
                self.actual = ActualState::ManualRecoveryRequired;
                Err(LifecycleError::ManualRecoveryRequired)
            }
        }
    }

    pub fn disconnect(&mut self) -> Result<LifecycleOutcome, LifecycleError> {
        self.disconnect_admitted(&mut ConnectionAdmission::ordinary())
    }
    pub(crate) fn disconnect_admitted(
        &mut self,
        admission: &mut ConnectionAdmission<'_, '_>,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        admission.recheck()?;
        let current = disconnect_step(self.read(), DisconnectPhase::ReadIntent)?;
        // An unavailable controller or mismatched desired profile must not
        // prevent explicit shutdown of the process handle we already own.
        // This is not adoption/reconciliation: stop_owned may only act on
        // retained, identity-verified children, never inventory-selected PIDs.
        let action = self
            .connection_host(admission, |host| host.observe(&current))?
            .ok()
            .map(|facts| reconcile(&current, facts));
        if action == Some(ReconcileAction::SettledDisconnected) {
            self.actual = ActualState::Disconnected;
            return Ok(self.outcome(&current, false));
        }
        self.disconnect_current(current, admission, None)
    }

    fn disconnect_current(
        &mut self,
        current: DesiredState,
        admission: &mut ConnectionAdmission<'_, '_>,
        previous_stop: Option<Result<(), HostStepError>>,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        let disconnected = DesiredState {
            generation: Self::next_generation(current.generation, 1)?,
            connected: false,
            profile_id: String::new(),
            ..current
        };
        // Explicit disconnect changes durable intent before stopping. A stop
        // failure must not silently restore desired connected state.
        disconnect_step(
            admission.write_desired(&self.paths, self.uid, &disconnected),
            DisconnectPhase::WriteIntent,
        )?;
        self.actual = ActualState::Stopping;
        let stopped = match previous_stop {
            Some(result) => result,
            None => self.connection_host(admission, |host| host.stop_owned())?,
        };
        if stopped.is_err() {
            self.actual = ActualState::ManualRecoveryRequired;
            return disconnect_step(Err(self.unverified_stop()), DisconnectPhase::StopOwned);
        }
        if self.connection_discard(admission).is_err() {
            return disconnect_step(
                Err(self.unverified_stop()),
                DisconnectPhase::DiscardPrepared,
            );
        }
        disconnect_step(
            self.connection_host(admission, |host| host.verify_explicit_stop(&disconnected))
                .and_then(|verified| {
                    if verified == Ok(true) {
                        Ok(())
                    } else {
                        self.actual = ActualState::ManualRecoveryRequired;
                        Err(self.unverified_stop())
                    }
                }),
            DisconnectPhase::VerifyEmpty,
        )?;
        self.actual = ActualState::Disconnected;
        Ok(LifecycleOutcome {
            stop_outcome: self.host.last_owned_stop(),
            ..self.outcome(&disconnected, true)
        })
    }

    fn unverified_stop(&self) -> LifecycleError {
        self.host.last_owned_stop().map_or(
            LifecycleError::ManualRecoveryRequired,
            LifecycleError::StopCleanupUnverified,
        )
    }

    /// Classify a profile target from the canonical desired state and a fresh
    /// owned-runtime observation. Ambiguous/recovering state is not treated as
    /// inactive merely because the core is absent.
    pub(crate) fn observe_profile_target(
        &mut self,
        profile_id: &str,
    ) -> Result<ProfileTargetObservation, LifecycleError> {
        let desired = self.read()?;
        let observed = self.observe_or_manual(&desired)?;
        match reconcile(&desired, observed) {
            ReconcileAction::SettledDisconnected => {
                self.actual = ActualState::Disconnected;
                Ok(ProfileTargetObservation {
                    active: false,
                    mode: desired.mode,
                })
            }
            ReconcileAction::AdoptConnected => {
                self.actual = ActualState::Connected;
                Ok(ProfileTargetObservation {
                    active: desired.profile_id == profile_id,
                    mode: desired.mode,
                })
            }
            ReconcileAction::RecoverConnected
            | ReconcileAction::StopOwned
            | ReconcileAction::ManualRecoveryRequired => {
                self.actual = ActualState::ManualRecoveryRequired;
                Err(LifecycleError::ManualRecoveryRequired)
            }
        }
    }

    /// Prove whether the canonical owned runtime is active before a mutation
    /// whose safety depends on service liveness but not on one profile ID.
    /// Recovering or otherwise ambiguous state is never reported as inactive.
    pub(crate) fn observe_active_service(&mut self) -> Result<bool, LifecycleError> {
        let desired = self.read()?;
        let observed = self.observe_or_manual(&desired)?;
        match reconcile(&desired, observed) {
            ReconcileAction::SettledDisconnected => {
                self.actual = ActualState::Disconnected;
                Ok(false)
            }
            ReconcileAction::AdoptConnected => {
                self.actual = ActualState::Connected;
                Ok(true)
            }
            ReconcileAction::RecoverConnected
            | ReconcileAction::StopOwned
            | ReconcileAction::ManualRecoveryRequired => {
                self.actual = ActualState::ManualRecoveryRequired;
                Err(LifecycleError::ManualRecoveryRequired)
            }
        }
    }

    /// Stop the exact active target while deliberately retaining connected
    /// desired state. This is the active-rename quiesce phase; any uncertainty
    /// is a hard manual-recovery outcome.
    pub(crate) fn quiesce_profile_preserving_desired(
        &mut self,
        profile_id: &str,
    ) -> Result<(), LifecycleError> {
        let desired = self.read()?;
        if !desired.connected || desired.profile_id != profile_id {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        let observed = self.observe_or_manual(&desired)?;
        if reconcile(&desired, observed) != ReconcileAction::AdoptConnected {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        self.host
            .connection_preflight_for(&desired)
            .map_err(ConnectionPreflightError::lifecycle_error)?;
        self.actual = ActualState::Stopping;
        if self.host.stop_owned().is_err() || self.host.discard_prepared().is_err() {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        let empty = self.host.observe(&desired).is_ok_and(|value| {
            !value.service_active
                && !value.controller_ready
                && value.core_count == 0
                && value.tun_count == 0
        });
        if !empty {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        self.actual = ActualState::Reconnecting;
        Ok(())
    }

    /// Recover the exact still-desired profile after a store-side active rename
    /// phase. The ordinary startup reconciler supplies the same bounded
    /// prepare/start/verify/commit and cleanup semantics used after restart.
    pub(crate) fn recover_preserved_profile(
        &mut self,
        profile_id: &str,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        let desired = self.read()?;
        if !desired.connected || desired.profile_id != profile_id {
            self.actual = ActualState::ManualRecoveryRequired;
            return Err(LifecycleError::ManualRecoveryRequired);
        }
        self.reconcile_startup()
    }

    /// Execute exactly one accepted restart-reconciliation decision. Callers
    /// must not loop this method after `RecoveryFailed`; a fresh owner process
    /// may attempt one new bounded recovery after re-observation.
    pub fn reconcile_startup(&mut self) -> Result<LifecycleOutcome, LifecycleError> {
        self.reconcile_startup_admitted(&mut crate::startup_admission::StartupAdmission::ordinary())
    }

    pub(crate) fn reconcile_startup_admitted(
        &mut self,
        admission: &mut crate::startup_admission::StartupAdmission<'_, '_>,
    ) -> Result<LifecycleOutcome, LifecycleError> {
        admission
            .recheck()
            .map_err(|_| LifecycleError::ManualRecoveryRequired)?;
        let desired = admission.desired(&self.paths, self.uid)?;
        let observed = self.observe_or_manual(&desired)?;
        let action = reconcile(&desired, observed);
        admission
            .action(action)
            .map_err(|_| LifecycleError::ManualRecoveryRequired)?;
        if matches!(
            action,
            ReconcileAction::AdoptConnected | ReconcileAction::RecoverConnected
        ) {
            self.host
                .connection_preflight_for(&desired)
                .map_err(ConnectionPreflightError::lifecycle_error)?;
            admission
                .recheck()
                .map_err(|_| LifecycleError::ManualRecoveryRequired)?;
        }
        match action {
            ReconcileAction::SettledDisconnected => {
                self.actual = ActualState::Disconnected;
                Ok(self.outcome(&desired, false))
            }
            ReconcileAction::AdoptConnected => {
                self.actual = ActualState::Connected;
                Ok(self.outcome(&desired, false))
            }
            ReconcileAction::ManualRecoveryRequired => {
                self.actual = ActualState::ManualRecoveryRequired;
                Err(LifecycleError::ManualRecoveryRequired)
            }
            ReconcileAction::StopOwned => {
                self.actual = ActualState::Stopping;
                if self.host.stop_owned().is_err() {
                    self.actual = ActualState::ManualRecoveryRequired;
                    return Err(LifecycleError::ManualRecoveryRequired);
                }
                self.discard_or_manual()?;
                self.verify_empty(&desired)?;
                self.actual = ActualState::Disconnected;
                Ok(self.outcome(&desired, true))
            }
            ReconcileAction::RecoverConnected => {
                self.actual = ActualState::Reconnecting;
                let recovered = self.host.prepare(&desired).is_ok()
                    && self.host.start_prepared().is_ok()
                    && self.verify_connected(&desired).is_ok()
                    && self.host.commit_prepared().is_ok();
                if recovered {
                    self.actual = ActualState::Connected;
                    return Ok(self.outcome(&desired, true));
                }
                // Recovery preserves connected intent. Clean partial owned
                // state, but never rewrite desired disconnected on its own.
                if self.host.stop_owned().is_err() || self.host.discard_prepared().is_err() {
                    self.actual = ActualState::ManualRecoveryRequired;
                    return Err(LifecycleError::ManualRecoveryRequired);
                }
                let empty = self.host.observe(&desired).is_ok_and(|value| {
                    !value.service_active
                        && !value.controller_ready
                        && value.core_count == 0
                        && value.tun_count == 0
                });
                if !empty {
                    self.actual = ActualState::ManualRecoveryRequired;
                    return Err(LifecycleError::ManualRecoveryRequired);
                }
                self.actual = ActualState::Failed;
                Err(LifecycleError::RecoveryFailed)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn disconnect_phase_evidence_is_fixed_and_preserves_every_original_result() {
        let mut codes = std::collections::BTreeSet::new();
        for phase in [
            DisconnectPhase::ReadIntent,
            DisconnectPhase::WriteIntent,
            DisconnectPhase::StopOwned,
            DisconnectPhase::DiscardPrepared,
            DisconnectPhase::VerifyEmpty,
        ] {
            let code = phase.code();
            assert!(codes.insert(code));
            assert!(code.len() <= 32 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
            assert_eq!(disconnect_step(Ok(7), phase), Ok(7));
            for error in [
                LifecycleError::InvalidRequest,
                LifecycleError::State,
                LifecycleError::TransitionFailedRestored,
                LifecycleError::RecoveryFailed,
                LifecycleError::ManualRecoveryRequired,
            ] {
                assert_eq!(disconnect_step::<()>(Err(error), phase), Err(error));
            }
        }
    }

    struct FakeHost {
        calls: Vec<&'static str>,
        observation: OwnedObservation,
        fail_prepare: bool,
        fail_connection_preflight: bool,
        unsupported_profile: Option<String>,
        fail_observe_once: bool,
        fail_start: bool,
        remaining_start_failures: usize,
        refuse_route_baseline: bool,
        fail_commit: bool,
        fail_stop: bool,
        fail_discard: bool,
        leave_running_after_stop: bool,
        desired_probe: Option<(DesiredPaths, u32)>,
        connected_intent_seen_at_start: bool,
        disconnected_intent_seen_at_stop: bool,
    }

    impl Default for FakeHost {
        fn default() -> Self {
            Self {
                calls: Vec::new(),
                observation: empty(),
                fail_prepare: false,
                fail_connection_preflight: false,
                unsupported_profile: None,
                fail_observe_once: false,
                fail_start: false,
                remaining_start_failures: 0,
                refuse_route_baseline: false,
                fail_commit: false,
                fail_stop: false,
                fail_discard: false,
                leave_running_after_stop: false,
                desired_probe: None,
                connected_intent_seen_at_start: false,
                disconnected_intent_seen_at_stop: false,
            }
        }
    }

    #[test]
    fn unsupported_host_cannot_mint_conditional_close_observation() {
        let mut host = FakeHost::default();
        assert!(matches!(
            LifecycleHost::capture_connection_close(&mut host, &DesiredState::default()),
            Err(HostStepError::Observation)
        ));
        assert!(host.calls.is_empty());
    }

    impl LifecycleHost for FakeHost {
        fn connection_preflight_for(
            &mut self,
            desired: &DesiredState,
        ) -> Result<(), ConnectionPreflightError> {
            if self.unsupported_profile.as_deref() == Some(desired.profile_id.as_str()) {
                self.calls.push("unsupported-profile");
                return Err(ConnectionPreflightError::UnsupportedProfile);
            }
            self.connection_preflight()
                .map_err(|_| ConnectionPreflightError::DnsPairRequired)
        }
        fn connection_preflight(&mut self) -> Result<(), HostStepError> {
            if self.fail_connection_preflight {
                self.calls.push("preflight-denied");
                return Err(HostStepError::Prepare);
            }
            Ok(())
        }
        fn observe(&mut self, _desired: &DesiredState) -> Result<OwnedObservation, HostStepError> {
            self.calls.push("observe");
            if std::mem::take(&mut self.fail_observe_once) {
                return Err(HostStepError::Observation);
            }
            Ok(self.observation)
        }

        fn prepare(&mut self, _desired: &DesiredState) -> Result<(), HostStepError> {
            self.calls.push("prepare");
            (!self.fail_prepare)
                .then_some(())
                .ok_or(HostStepError::Prepare)
        }

        fn start_prepared(&mut self) -> Result<(), HostStepError> {
            self.calls.push("start");
            if let Some((paths, uid)) = &self.desired_probe {
                self.connected_intent_seen_at_start =
                    read_desired(paths, *uid).is_ok_and(|state| state.connected);
            }
            if self.fail_start || self.remaining_start_failures > 0 {
                self.remaining_start_failures = self.remaining_start_failures.saturating_sub(1);
                // Readiness can fail after a child was spawned.
                self.observation = healthy();
                return Err(HostStepError::Start);
            }
            if self.refuse_route_baseline {
                return Err(HostStepError::RouteBaselineUnavailable);
            }
            self.observation = healthy();
            Ok(())
        }

        fn commit_prepared(&mut self) -> Result<(), HostStepError> {
            self.calls.push("commit");
            (!self.fail_commit)
                .then_some(())
                .ok_or(HostStepError::Commit)
        }

        fn stop_owned(&mut self) -> Result<(), HostStepError> {
            self.calls.push("stop");
            if let Some((paths, uid)) = &self.desired_probe {
                self.disconnected_intent_seen_at_stop =
                    read_desired(paths, *uid).is_ok_and(|state| !state.connected);
            }
            if self.fail_stop {
                return Err(HostStepError::Stop);
            }
            if !self.leave_running_after_stop {
                self.observation = empty();
            }
            Ok(())
        }

        fn discard_prepared(&mut self) -> Result<(), HostStepError> {
            self.calls.push("discard");
            (!self.fail_discard)
                .then_some(())
                .ok_or(HostStepError::Cleanup)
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

    fn root(label: &str) -> (PathBuf, u32) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "omavless-lifecycle-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let uid = fs::metadata(&root).unwrap().uid();
        (root, uid)
    }

    fn executor(label: &str, host: FakeHost) -> (PathBuf, LifecycleExecutor<FakeHost>) {
        let (root, uid) = root(label);
        let paths = DesiredPaths::below(&root);
        (root, LifecycleExecutor::new(host, paths, uid))
    }

    fn desired(executor: &LifecycleExecutor<FakeHost>) -> DesiredState {
        read_desired(&executor.paths, executor.uid).unwrap()
    }

    #[test]
    fn connect_orders_prepare_start_verify_commit_and_persists_intent() {
        let (root, mut executor) = executor("connect", FakeHost::default());
        executor.host_mut().desired_probe = Some((executor.paths.clone(), executor.uid));
        let outcome = executor.connect("opaque-id", RoutingMode::Global).unwrap();
        assert_eq!(outcome.actual, ActualState::Connected);
        assert_eq!(outcome.generation, 1);
        assert!(outcome.changed);
        let state = desired(&executor);
        assert!(state.connected);
        assert_eq!(state.profile_id, "opaque-id");
        assert_eq!(state.mode, RoutingMode::Global);
        assert_eq!(
            executor.host().calls,
            ["observe", "prepare", "start", "observe", "commit"]
        );
        assert!(executor.host().connected_intent_seen_at_start);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn omitted_connect_mode_preserves_current_desired_mode() {
        let (root, mut executor) = executor("connect-default-mode", FakeHost::default());
        executor
            .write(&DesiredState {
                generation: 3,
                mode: RoutingMode::Direct,
                ..DesiredState::default()
            })
            .unwrap();
        let outcome = executor.connect_requested("opaque-id", None).unwrap();
        assert_eq!(outcome.generation, 4);
        assert_eq!(desired(&executor).mode, RoutingMode::Direct);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn connected_profile_switch_replaces_core_and_repeat_is_noop() {
        let (root, mut executor) = executor("switch", FakeHost::default());
        executor.connect("profile-a", RoutingMode::Rule).unwrap();
        executor.host_mut().calls.clear();
        let switched = executor.connect_requested("profile-b", None).unwrap();
        assert_eq!(switched.actual, ActualState::Connected);
        assert_eq!(desired(&executor).profile_id, "profile-b");
        assert_eq!(desired(&executor).mode, RoutingMode::Rule);
        assert_eq!(switched.generation, 2);
        assert_eq!(
            executor.host().calls,
            ["observe", "stop", "prepare", "start", "observe", "commit"]
        );
        executor.host_mut().calls.clear();
        assert!(
            !executor
                .connect_requested("profile-b", None)
                .unwrap()
                .changed
        );
        assert_eq!(executor.host().calls, ["observe"]);
        let changed = executor.connect("profile-b", RoutingMode::Global).unwrap();
        assert_eq!(changed.generation, 3);
        assert_eq!(desired(&executor).mode, RoutingMode::Global);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_pair_refuses_new_connect_without_intent_or_host_effects() {
        let (root, mut executor) = executor(
            "pair-connect-denied",
            FakeHost {
                fail_connection_preflight: true,
                ..FakeHost::default()
            },
        );
        let before = desired(&executor);
        assert_eq!(
            executor.connect("opaque-id", RoutingMode::Rule),
            Err(LifecycleError::DnsPairRequired)
        );
        assert_eq!(desired(&executor), before);
        assert_eq!(executor.actual(), ActualState::Disconnected);
        assert_eq!(executor.host().calls, ["observe", "preflight-denied"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_pair_refuses_switch_and_mode_change_without_stopping_owned_core() {
        let (root, mut executor) = executor("pair-switch-denied", FakeHost::default());
        executor.connect("profile-a", RoutingMode::Rule).unwrap();
        let before = desired(&executor);
        executor.host_mut().calls.clear();
        executor.host_mut().fail_connection_preflight = true;
        assert_eq!(
            executor.connect("profile-b", RoutingMode::Global),
            Err(LifecycleError::DnsPairRequired)
        );
        assert_eq!(desired(&executor), before);
        assert_eq!(executor.actual(), ActualState::Connected);
        assert_eq!(executor.host().calls, ["observe", "preflight-denied"]);
        executor.host_mut().calls.clear();
        assert_eq!(
            executor.set_mode(RoutingMode::Direct),
            Err(LifecycleError::DnsPairRequired)
        );
        assert_eq!(desired(&executor), before);
        assert_eq!(executor.actual(), ActualState::Connected);
        assert_eq!(executor.host().calls, ["observe", "preflight-denied"]);
        executor.host_mut().calls.clear();
        assert_eq!(
            executor.disconnect().unwrap().actual,
            ActualState::Disconnected
        );
        assert_eq!(
            executor.host().calls,
            ["observe", "stop", "discard", "observe"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_pair_refuses_active_profile_quiesce_before_stop() {
        let (root, mut executor) = executor("pair-rename-denied", FakeHost::default());
        executor.connect("profile-a", RoutingMode::Rule).unwrap();
        let before = desired(&executor);
        executor.host_mut().calls.clear();
        executor.host_mut().fail_connection_preflight = true;
        assert_eq!(
            executor.quiesce_profile_preserving_desired("profile-a"),
            Err(LifecycleError::DnsPairRequired)
        );
        assert_eq!(desired(&executor), before);
        assert_eq!(executor.actual(), ActualState::Connected);
        assert_eq!(executor.host().calls, ["observe", "preflight-denied"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unsupported_target_refuses_before_desired_writes_or_old_owner_quiesce() {
        let (root, mut executor) = executor("unsupported-target", FakeHost::default());
        let before = desired(&executor);
        executor.host_mut().unsupported_profile = Some("profile-wg".into());
        assert_eq!(
            executor.connect("profile-wg", RoutingMode::Rule),
            Err(LifecycleError::UnsupportedProfile)
        );
        assert_eq!(desired(&executor), before);
        assert!(
            executor
                .host()
                .calls
                .iter()
                .all(|call| matches!(*call, "observe" | "unsupported-profile"))
        );
        executor.connect("profile-uri", RoutingMode::Rule).unwrap();
        let before = desired(&executor);
        executor.host_mut().calls.clear();
        assert_eq!(
            executor.connect("profile-wg", RoutingMode::Global),
            Err(LifecycleError::UnsupportedProfile)
        );
        assert_eq!(desired(&executor), before);
        assert!(
            executor
                .host()
                .calls
                .iter()
                .all(|call| matches!(*call, "observe" | "unsupported-profile"))
        );
        executor.host_mut().unsupported_profile = Some("profile-uri".into());
        for mode in [RoutingMode::Rule, RoutingMode::Direct] {
            executor.host_mut().calls.clear();
            assert_eq!(
                executor.set_mode(mode),
                Err(LifecycleError::UnsupportedProfile)
            );
            assert_eq!(desired(&executor), before);
            assert!(
                executor
                    .host()
                    .calls
                    .iter()
                    .all(|call| matches!(*call, "observe" | "unsupported-profile"))
            );
        }
        executor.host_mut().calls.clear();
        assert_eq!(
            executor.quiesce_profile_preserving_desired("profile-uri"),
            Err(LifecycleError::UnsupportedProfile)
        );
        assert_eq!(desired(&executor), before);
        assert!(
            executor
                .host()
                .calls
                .iter()
                .all(|call| matches!(*call, "observe" | "unsupported-profile"))
        );
        executor.host_mut().calls.clear();
        assert_eq!(
            executor.reconcile_startup(),
            Err(LifecycleError::UnsupportedProfile)
        );
        assert_eq!(desired(&executor), before);
        assert!(
            executor
                .host()
                .calls
                .iter()
                .all(|call| matches!(*call, "observe" | "unsupported-profile"))
        );
        assert_eq!(
            LifecycleError::UnsupportedProfile.stable_code(),
            StableErrorCode::CoreRejected
        );
        assert_ne!(
            LifecycleError::UnsupportedProfile.stable_code(),
            StableErrorCode::DnsPairRequired
        );
        executor.host_mut().calls.clear();
        executor.disconnect().unwrap();
        assert!(!desired(&executor).connected);
        assert!(executor.host().calls.contains(&"stop"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unsupported_startup_recovery_preserves_intent_and_never_prepares_or_cleans() {
        let (root, mut executor) = executor("unsupported-recovery", FakeHost::default());
        executor.connect("profile-wg", RoutingMode::Rule).unwrap();
        let before = desired(&executor);
        executor.host_mut().observation = empty();
        executor.host_mut().unsupported_profile = Some("profile-wg".into());
        executor.host_mut().calls.clear();
        assert_eq!(
            executor.reconcile_startup(),
            Err(LifecycleError::UnsupportedProfile)
        );
        assert_eq!(desired(&executor), before);
        assert_eq!(executor.host().calls, ["observe", "unsupported-profile"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_switch_restores_old_profile_or_requires_explicit_cleanup() {
        for failures in [1, 2] {
            let (root, mut executor) = executor("switch-failure", FakeHost::default());
            executor.connect("profile-a", RoutingMode::Rule).unwrap();
            executor.host_mut().remaining_start_failures = failures;
            let result = executor.connect("profile-b", RoutingMode::Global);
            assert_eq!(desired(&executor).profile_id, "profile-a");
            assert_eq!(desired(&executor).mode, RoutingMode::Rule);
            assert_eq!(desired(&executor).generation, 3);
            if failures == 1 {
                assert_eq!(result, Err(LifecycleError::TransitionFailedRestored));
                assert_eq!(executor.actual(), ActualState::Connected);
            } else {
                assert_eq!(result, Err(LifecycleError::ManualRecoveryRequired));
                assert_eq!(executor.actual(), ActualState::ManualRecoveryRequired);
                assert_eq!(
                    executor.disconnect().unwrap().actual,
                    ActualState::Disconnected
                );
            }
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn explicit_stop_cleans_owned_handle_despite_unavailable_or_mismatched_observation() {
        for unavailable in [true, false] {
            let (root, mut executor) = executor("recovery-stop", FakeHost::default());
            executor.connect("profile-a", RoutingMode::Rule).unwrap();
            executor.host_mut().calls.clear();
            executor.host_mut().fail_observe_once = unavailable;
            executor.host_mut().observation.active_profile_matches = false;
            executor.host_mut().desired_probe = Some((executor.paths.clone(), executor.uid));
            assert_eq!(
                executor.disconnect().unwrap().actual,
                ActualState::Disconnected
            );
            assert!(executor.host().disconnected_intent_seen_at_stop);
            assert_eq!(
                executor.host().calls,
                ["observe", "stop", "discard", "observe"]
            );
            assert!(!desired(&executor).connected);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn explicit_stop_never_claims_cleanup_when_inventory_remains() {
        let (root, mut executor) = executor(
            "unclean-stop",
            FakeHost {
                observation: OwnedObservation {
                    tun_count: 1,
                    ..empty()
                },
                leave_running_after_stop: true,
                ..FakeHost::default()
            },
        );
        assert_eq!(
            executor.disconnect(),
            Err(LifecycleError::ManualRecoveryRequired)
        );
        assert_eq!(executor.actual(), ActualState::ManualRecoveryRequired);
        assert!(!desired(&executor).connected);
        assert!(!executor.host().calls.contains(&"start"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn disconnected_mode_change_is_durable_without_host_lifecycle_work() {
        let (root, mut executor) = executor("mode-disconnected", FakeHost::default());
        executor
            .write(&DesiredState {
                generation: 4,
                mode: RoutingMode::Rule,
                ..DesiredState::default()
            })
            .unwrap();
        let outcome = executor.set_mode(RoutingMode::Direct).unwrap();
        assert_eq!(outcome.actual, ActualState::Disconnected);
        assert_eq!(outcome.generation, 5);
        assert!(outcome.changed);
        let state = desired(&executor);
        assert!(!state.connected);
        assert_eq!(state.mode, RoutingMode::Direct);
        assert_eq!(executor.host().calls, ["observe"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn connected_mode_change_replaces_the_owned_core_transactionally() {
        let (root, mut executor) = executor(
            "mode-connected",
            FakeHost {
                observation: healthy(),
                ..FakeHost::default()
            },
        );
        executor
            .write(&DesiredState {
                generation: 7,
                connected: true,
                profile_id: "opaque-id".to_owned(),
                mode: RoutingMode::Rule,
                ..DesiredState::default()
            })
            .unwrap();
        let outcome = executor.set_mode(RoutingMode::Global).unwrap();
        assert_eq!(outcome.actual, ActualState::Connected);
        assert_eq!(outcome.generation, 8);
        let state = desired(&executor);
        assert!(state.connected);
        assert_eq!(state.profile_id, "opaque-id");
        assert_eq!(state.mode, RoutingMode::Global);
        assert_eq!(
            executor.host().calls,
            ["observe", "stop", "prepare", "start", "observe", "commit"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn startup_route_baseline_refusal_preserves_intent_without_manual_recovery() {
        let (root, mut executor) = executor(
            "startup-without-route-baseline",
            FakeHost {
                refuse_route_baseline: true,
                ..FakeHost::default()
            },
        );
        let intent = DesiredState {
            generation: 7,
            connected: true,
            profile_id: "opaque-id".to_owned(),
            ..DesiredState::default()
        };
        executor.write(&intent).unwrap();
        assert_eq!(
            executor.reconcile_startup(),
            Err(LifecycleError::RecoveryFailed)
        );
        assert_eq!(executor.actual(), ActualState::Failed);
        assert_eq!(desired(&executor), intent);
        assert_eq!(
            executor.host().calls,
            ["observe", "prepare", "start", "stop", "discard", "observe"],
        );
        assert_eq!(
            executor.disconnect().unwrap().actual,
            ActualState::Disconnected
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_route_baseline_during_mode_rollback_settles_off() {
        let (root, mut executor) = executor(
            "mode-restore-without-route-baseline",
            FakeHost {
                observation: healthy(),
                remaining_start_failures: 1,
                refuse_route_baseline: true,
                ..FakeHost::default()
            },
        );
        executor
            .write(&DesiredState {
                generation: 10,
                connected: true,
                profile_id: "opaque-id".to_owned(),
                mode: RoutingMode::Rule,
                ..DesiredState::default()
            })
            .unwrap();
        assert!(matches!(
            executor.set_mode(RoutingMode::Global),
            Err(LifecycleError::RouteBaselineUnavailable(LifecycleOutcome {
                actual: ActualState::Disconnected,
                generation: 13,
                ..
            }))
        ));
        assert_eq!(executor.actual(), ActualState::Disconnected);
        assert!(!desired(&executor).connected);
        assert_eq!(
            executor.host().calls,
            [
                "observe", "stop", "prepare", "start", "stop", "discard", "observe", "prepare",
                "start", "discard", "observe"
            ],
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_connected_mode_change_recovers_the_previous_connection() {
        let (root, mut executor) = executor(
            "mode-restore",
            FakeHost {
                observation: healthy(),
                remaining_start_failures: 1,
                ..FakeHost::default()
            },
        );
        executor
            .write(&DesiredState {
                generation: 10,
                connected: true,
                profile_id: "opaque-id".to_owned(),
                mode: RoutingMode::Rule,
                ..DesiredState::default()
            })
            .unwrap();
        assert_eq!(
            executor.set_mode(RoutingMode::Direct),
            Err(LifecycleError::TransitionFailedRestored)
        );
        assert_eq!(executor.actual(), ActualState::Connected);
        let state = desired(&executor);
        assert!(state.connected);
        assert_eq!(state.mode, RoutingMode::Rule);
        assert_eq!(state.generation, 12);
        assert_eq!(
            executor.host().calls,
            [
                "observe", "stop", "prepare", "start", "stop", "discard", "observe", "prepare",
                "start", "observe", "commit"
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn uncertain_connected_mode_stop_keeps_new_intent_and_blocks() {
        let (root, mut executor) = executor(
            "mode-stop-uncertain",
            FakeHost {
                observation: healthy(),
                fail_stop: true,
                ..FakeHost::default()
            },
        );
        executor
            .write(&DesiredState {
                generation: 2,
                connected: true,
                profile_id: "opaque-id".to_owned(),
                mode: RoutingMode::Rule,
                ..DesiredState::default()
            })
            .unwrap();
        assert_eq!(
            executor.set_mode(RoutingMode::Direct),
            Err(LifecycleError::ManualRecoveryRequired)
        );
        let state = desired(&executor);
        assert!(state.connected);
        assert_eq!(state.mode, RoutingMode::Direct);
        assert_eq!(state.generation, 3);
        assert_eq!(executor.host().calls, ["observe", "stop"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_connect_cleans_owned_state_then_writes_disconnected_rollback() {
        let host = FakeHost {
            fail_start: true,
            ..FakeHost::default()
        };
        let (root, mut executor) = executor("rollback", host);
        assert_eq!(
            executor.connect("opaque-id", RoutingMode::Rule),
            Err(LifecycleError::TransitionFailedRestored)
        );
        assert_eq!(executor.actual(), ActualState::Disconnected);
        let state = desired(&executor);
        assert!(!state.connected);
        assert!(state.profile_id.is_empty());
        assert_eq!(state.generation, 2);
        assert_eq!(
            executor.host().calls,
            ["observe", "prepare", "start", "stop", "discard", "observe"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn incomplete_connect_cleanup_is_a_hard_manual_recovery_blocker() {
        let host = FakeHost {
            fail_commit: true,
            leave_running_after_stop: true,
            ..FakeHost::default()
        };
        let (root, mut executor) = executor("manual", host);
        assert_eq!(
            executor.connect("opaque-id", RoutingMode::Rule),
            Err(LifecycleError::ManualRecoveryRequired)
        );
        assert_eq!(executor.actual(), ActualState::ManualRecoveryRequired);
        // Connected intent is retained because empty cleanup was not proven.
        assert!(desired(&executor).connected);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicit_disconnect_persists_intent_and_verifies_empty() {
        let (root, mut executor) = executor(
            "disconnect",
            FakeHost {
                observation: healthy(),
                ..FakeHost::default()
            },
        );
        let connected = DesiredState {
            generation: 7,
            connected: true,
            profile_id: "opaque-id".to_owned(),
            mode: RoutingMode::Direct,
            ..DesiredState::default()
        };
        executor.write(&connected).unwrap();
        executor.host_mut().desired_probe = Some((executor.paths.clone(), executor.uid));
        let outcome = executor.disconnect().unwrap();
        assert_eq!(outcome.actual, ActualState::Disconnected);
        assert_eq!(outcome.generation, 8);
        let state = desired(&executor);
        assert!(!state.connected);
        assert!(state.profile_id.is_empty());
        assert_eq!(state.mode, RoutingMode::Direct);
        assert_eq!(
            executor.host().calls,
            ["observe", "stop", "discard", "observe"]
        );
        assert!(executor.host().disconnected_intent_seen_at_stop);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn disconnect_stop_failure_keeps_disconnected_intent_and_blocks() {
        let (root, mut executor) = executor(
            "disconnect-fail",
            FakeHost {
                observation: healthy(),
                fail_stop: true,
                ..FakeHost::default()
            },
        );
        executor
            .write(&DesiredState {
                generation: 3,
                connected: true,
                profile_id: "opaque-id".to_owned(),
                ..DesiredState::default()
            })
            .unwrap();
        assert_eq!(
            executor.disconnect(),
            Err(LifecycleError::ManualRecoveryRequired)
        );
        assert!(!desired(&executor).connected);
        assert_eq!(desired(&executor).generation, 4);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn startup_adopts_healthy_or_recovers_absent_owned_core_once() {
        let (adopt_root, mut adopt) = executor(
            "adopt",
            FakeHost {
                observation: healthy(),
                ..FakeHost::default()
            },
        );
        adopt
            .write(&DesiredState {
                connected: true,
                profile_id: "opaque-id".to_owned(),
                ..DesiredState::default()
            })
            .unwrap();
        let adopted = adopt.reconcile_startup().unwrap();
        assert_eq!(adopted.actual, ActualState::Connected);
        assert!(!adopted.changed);
        assert_eq!(adopt.host().calls, ["observe"]);
        fs::remove_dir_all(adopt_root).unwrap();

        let (recover_root, mut recover) = executor("recover", FakeHost::default());
        recover
            .write(&DesiredState {
                generation: 9,
                connected: true,
                profile_id: "opaque-id".to_owned(),
                ..DesiredState::default()
            })
            .unwrap();
        let recovered = recover.reconcile_startup().unwrap();
        assert_eq!(recovered.actual, ActualState::Connected);
        assert_eq!(recovered.generation, 9);
        assert!(recovered.changed);
        assert_eq!(
            recover.host().calls,
            ["observe", "prepare", "start", "observe", "commit"]
        );
        fs::remove_dir_all(recover_root).unwrap();
    }

    #[test]
    fn failed_startup_recovery_preserves_connected_intent_without_retry_loop() {
        let (root, mut executor) = executor(
            "recover-fail",
            FakeHost {
                fail_start: true,
                ..FakeHost::default()
            },
        );
        executor
            .write(&DesiredState {
                generation: 5,
                connected: true,
                profile_id: "opaque-id".to_owned(),
                ..DesiredState::default()
            })
            .unwrap();
        assert_eq!(
            executor.reconcile_startup(),
            Err(LifecycleError::RecoveryFailed)
        );
        assert_eq!(executor.actual(), ActualState::Failed);
        assert!(desired(&executor).connected);
        assert_eq!(desired(&executor).generation, 5);
        assert_eq!(
            executor.host().calls,
            ["observe", "prepare", "start", "stop", "discard", "observe"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inconsistent_observation_and_generation_exhaustion_have_no_side_effects() {
        let (manual_root, mut manual) = executor(
            "inconsistent",
            FakeHost {
                observation: OwnedObservation {
                    core_count: 2,
                    ..empty()
                },
                ..FakeHost::default()
            },
        );
        assert_eq!(
            manual.connect("opaque-id", RoutingMode::Rule),
            Err(LifecycleError::ManualRecoveryRequired)
        );
        assert_eq!(manual.host().calls, ["observe"]);
        fs::remove_dir_all(manual_root).unwrap();

        let (generation_root, mut generation) = executor("generation", FakeHost::default());
        generation
            .write(&DesiredState {
                generation: MAX_GENERATION - 1,
                ..DesiredState::default()
            })
            .unwrap();
        assert_eq!(
            generation.connect("opaque-id", RoutingMode::Rule),
            Err(LifecycleError::State)
        );
        assert_eq!(generation.host().calls, ["observe"]);
        assert_eq!(desired(&generation).generation, MAX_GENERATION - 1);
        fs::remove_dir_all(generation_root).unwrap();
    }

    #[test]
    fn public_errors_never_echo_private_inputs() {
        let private = "vless://user:password@private.example";
        let (root, mut executor) = executor(
            "privacy",
            FakeHost {
                fail_prepare: true,
                ..FakeHost::default()
            },
        );
        let error = executor.connect(private, RoutingMode::Rule).unwrap_err();
        let output = format!("{error:?} {error}");
        assert!(!output.contains(private));
        assert!(!output.contains("password"));
        assert!(!output.contains("private.example"));
        fs::remove_dir_all(root).unwrap();
    }
}
