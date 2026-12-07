// SPDX-License-Identifier: MIT

//! R5 runtime foundation: private IPC, lifetime ownership, and ownership-gated
//! semantic dispatch. A legacy/missing/invalid ownership marker keeps the
//! daemon read-only; only a successfully reconciled committed Rust owner can
//! register mutation methods.

mod backup_destination_candidate;
mod backup_source_candidate;
#[cfg(feature = "acceptance-connection-close")]
pub mod close_acceptance;
#[cfg(feature = "t4-manager-actor-service")]
pub mod developer_current_restore;
mod managed_close_receipt;
mod pending_private_transaction;
#[allow(dead_code)]
mod private_recovery_request_candidate;
pub mod product_scope;
#[cfg(test)]
mod restore_abort_process_support_tests;
#[allow(dead_code)]
mod restore_cleanup_candidate;
#[allow(dead_code)]
mod restore_closure_model;
#[allow(dead_code)]
mod restore_decision_candidate;
#[allow(dead_code)]
mod restore_disposition_complete_model;
#[allow(dead_code)]
mod restore_disposition_model;
#[allow(dead_code)]
mod restore_disposition_ticket_model;
#[allow(dead_code)]
mod restore_executor_candidate;
#[allow(dead_code)]
mod restore_journal_candidate;
#[allow(dead_code)]
mod restore_retirement_candidate;
#[allow(dead_code)]
mod restore_slot_retirement_candidate;
mod restore_staging_candidate;
mod restore_successor_coexistence_candidate;
#[allow(dead_code)]
mod restore_successor_handoff_model;
mod restore_successor_publication_candidate;
#[cfg(feature = "product-image-witness")]
pub mod selected_set_reply_loss;
#[cfg(test)]
#[path = "../../../tests/support/temp.rs"]
mod test_temp;

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg, OFlag};
use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use nix::unistd::Uid;
use omavless_control_protocol::{
    API_VERSION, FrameKind, MAX_REQUEST_FRAME_BYTES, MAX_RESPONSE_FRAME_BYTES, StableErrorCode,
    decode_request, decode_response, encode_request, encode_response, error_response, make_request,
    negotiate_version, read_unary_frame, success_response, write_unary_frame,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::env;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub mod auxiliary_core;
mod batch_scheduler;
#[allow(dead_code)]
mod conditional_close_candidate;
mod connect_cancellation;
mod connection_overview;
mod connection_rows;
mod connection_test;
pub mod connection_transaction;
mod connections_summary;
mod controller_permissions;
pub mod core;
pub mod core_diagnostics;
mod core_group;
mod core_readiness;
mod core_selector;
#[cfg(test)]
mod core_stop_observation;
mod custom_rule_protocol;
pub mod cutover;
pub mod cutover_activation;
pub mod cutover_transaction;
pub mod desired;
pub mod desktop_helpers;
#[cfg(feature = "developer-conditional-close")]
mod developer_connection_close;
mod diagnostic_read;
mod dns_protocol;
pub mod doctor;
#[cfg(any(test, feature = "t4-manager-actor-service"))]
mod file_link_count;
pub mod fresh_setup;
pub mod frontend_bridge;
pub mod full_quit;
pub mod import_read_protocol;
pub mod isolated_validation;
pub mod lifecycle;
pub mod login_activation;
pub mod login_intent;
pub mod login_transaction;
pub mod long_operation;
pub mod long_operation_protocol;
mod managed_pair;
pub mod managed_selection;
mod managed_stop_fence;
mod managed_template;
mod managed_traffic_receipt;
#[cfg(feature = "t4-manager-actor-service")]
pub mod manager_actor_service;
pub mod mutation;
pub mod mutation_binding;
pub mod mutation_protocol;
pub mod native_coordinator;
pub mod native_dispatch;
pub mod native_host;
pub mod native_probe_resolver;
mod onboarding_protocol;
pub mod owner;
#[cfg(feature = "t4-manager-actor-service")]
mod pair_operation;
pub mod plugin_action;
#[cfg(feature = "t4-manager-actor-service")]
pub mod private_pair_api;
pub mod private_store_transaction;
pub mod probe_executor;
pub mod production_cutover;
pub mod production_observation;
pub mod production_owner;
mod profile_bundle_protocol;
pub mod profile_export_protocol;
pub mod profile_import_protocol;
pub mod profile_mutation;
pub mod profile_mutation_protocol;
pub mod profile_read_protocol;
pub mod profile_transaction;
pub mod provider_refresh;
pub mod remote_fetch;
pub mod restore_abort_cli;
#[cfg(feature = "t4-manager-actor-service")]
pub mod restore_old_cli;
#[cfg(feature = "t4-manager-actor-service")]
mod restore_old_stopped;
#[cfg(feature = "t4-manager-actor-service")]
pub mod restore_recovery_preview;
mod route_check_protocol;
mod route_policy_readback;
mod route_probe;
mod routing_preset;
pub mod routing_read_protocol;
mod runtime_observation;
mod runtime_quit;
pub mod runtime_relaunch;
pub mod semantic_cli;
#[cfg(any(test, feature = "developer-upgrade082", feature = "setup-upgrade082"))]
#[allow(dead_code)]
pub mod setup_upgrade082;
mod startup_admission;
pub mod startup_protocol;
mod startup_validation;
pub mod store_bootstrap;
pub mod store_preflight;
pub mod store_preservation;
pub mod subscription_batch_work;
pub mod subscription_mutation;
pub mod subscription_mutation_protocol;
mod subscription_probe_work;
pub mod subscription_read_protocol;
pub mod subscription_refresh;
pub mod subscription_refresh_protocol;
mod subscription_schedule;
pub mod subscription_transport;
mod subscription_usage;
mod support_diagnostics;
pub mod traffic;
mod traffic_statistics;
pub mod tun_ping;
mod tun_scope;
mod ui_snapshot;

pub const SOCKET_NAME: &str = "control.sock";
pub const OWNER_LOCK_NAME: &str = "owner.lock";
pub const IO_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENT_CLIENTS: usize = 16;
#[cfg(test)]
use remote_fetch::MAX_CONCURRENT_REMOTE_FETCHES;

struct ActiveClient<'a>(&'a AtomicUsize);

impl Drop for ActiveClient<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn claim_slot(active: &AtomicUsize, maximum: usize) -> Option<ActiveClient<'_>> {
    active
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
            (count < maximum).then_some(count + 1)
        })
        .ok()
        .map(|_| ActiveClient(active))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeError {
    UnsafeRuntimeDirectory,
    AlreadyRunning,
    SocketUnavailable,
    PermissionDenied,
    Protocol,
    NativeOwnerUnavailable,
    ManagedStopRecoveryRequired,
    Io,
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnsafeRuntimeDirectory => "OmaVLESS runtime directory is unsafe",
            Self::AlreadyRunning => "Another OmaVLESS runtime already owns this session",
            Self::SocketUnavailable => "OmaVLESS runtime socket is unavailable",
            Self::PermissionDenied => "OmaVLESS runtime peer is not permitted",
            Self::Protocol => "OmaVLESS control exchange is invalid",
            Self::NativeOwnerUnavailable => "OmaVLESS native owner is unavailable",
            Self::ManagedStopRecoveryRequired => {
                "OmaVLESS requires manual recovery after an unverified managed Stop"
            }
            Self::Io => "OmaVLESS runtime I/O failed",
        })
    }
}

impl std::error::Error for RuntimeError {}

impl RuntimeError {
    /// Exit status for an ordinary daemon that failed before serving.
    /// The installed user unit suppresses automatic retries for status 78.
    pub const fn daemon_start_exit_status(self) -> u8 {
        if matches!(self, Self::ManagedStopRecoveryRequired) {
            78
        } else {
            2
        }
    }
}

pub type Result<T> = std::result::Result<T, RuntimeError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePaths {
    pub directory: PathBuf,
    pub socket: PathBuf,
    pub owner_lock: PathBuf,
}

impl RuntimePaths {
    #[must_use]
    pub fn below(base: &Path) -> Self {
        let directory = base.join("omavless");
        Self {
            socket: directory.join(SOCKET_NAME),
            owner_lock: directory.join(OWNER_LOCK_NAME),
            directory,
        }
    }

    pub fn current() -> Result<Self> {
        let base = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", Uid::current().as_raw())));
        if !base.is_absolute() {
            return Err(RuntimeError::UnsafeRuntimeDirectory);
        }
        Ok(Self::below(&base))
    }
}

fn validate_directory(path: &Path, uid: u32) -> Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|_| RuntimeError::UnsafeRuntimeDirectory)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() || metadata.uid() != uid {
        return Err(RuntimeError::UnsafeRuntimeDirectory);
    }
    Ok(())
}

fn prepare_runtime_directory(path: &Path, uid: u32) -> Result<()> {
    let parent = path.parent().ok_or(RuntimeError::UnsafeRuntimeDirectory)?;
    validate_directory(parent, uid)?;
    if !path.exists() {
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        match builder.create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(RuntimeError::Io),
        }
    }
    validate_directory(path, uid)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|_| RuntimeError::Io)
}

struct OwnerLock {
    _file: Flock<File>,
}

impl OwnerLock {
    fn acquire(path: &Path, uid: u32) -> Result<Self> {
        if let Ok(metadata) = fs::symlink_metadata(path)
            && (metadata.file_type().is_symlink() || !metadata.is_file() || metadata.uid() != uid)
        {
            return Err(RuntimeError::UnsafeRuntimeDirectory);
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(OFlag::O_NOFOLLOW.bits())
            .open(path)
            .map_err(|_| RuntimeError::Io)?;
        let file =
            Flock::lock(file, FlockArg::LockExclusiveNonblock).map_err(|(_file, error)| {
                if matches!(error, Errno::EAGAIN) {
                    RuntimeError::AlreadyRunning
                } else {
                    RuntimeError::Io
                }
            })?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|_| RuntimeError::Io)?;
        Ok(Self { _file: file })
    }
}

pub struct RuntimeServer {
    listener: UnixListener,
    paths: RuntimePaths,
    uid: u32,
    instance_id: String,
    dispatcher: Arc<Mutex<RuntimeDispatcher>>,
    batch_scheduler: batch_scheduler::BatchScheduler,
    remote_fetches: remote_fetch::RemoteFetchPool,
    ping_read: Mutex<()>,
    statistics: std::sync::OnceLock<Option<traffic_statistics::worker::Worker>>,
    // Full Quit excludes every admitted unary handler, including detached
    // remote completion, before disconnecting and sealing new admission.
    quit_gate: Arc<RwLock<bool>>,
    quit_requested: AtomicBool,
    connect_cancellation: connect_cancellation::Slot,
    _owner: OwnerLock,
}

const READ_ONLY_METHODS: &[&str] = &["system.hello", "status.get", "capabilities.get"];
const NATIVE_READ_METHODS: &[&str] = &[
    "runtime.connection_test",
    "runtime.traffic",
    "stats.get",
    "runtime.connections",
    "runtime.connection_overview",
    "runtime.connection_rows",
    "runtime.connection_details",
    "runtime.ping",
    "runtime.observation",
    "ui.snapshot",
    "diagnostics.export",
    "diagnostics.setup",
    "diagnostics.summary",
    "diagnostics.rules",
    "diagnostics.providers",
    "routing.check",
    "routing.custom_rules.list",
    "profiles.edit_input",
    "profiles.details",
    "profiles.export",
    "imports.classify",
    "profiles.list",
    "subscriptions.list",
    "subscriptions.edit_input",
    "subscriptions.usage",
];
// Remote subscription fetch uses the bounded concurrent client layer and a
// reservation-free preflight. Its final decode/commit re-enters this one
// serialized owner and rechecks revision plus exact durable ownership.
const NATIVE_MUTATION_METHODS: &[&str] = &[
    "runtime.quit",
    "plugin.action",
    "onboarding.complete",
    "startup.configure",
    "dns.configure",
    "stats.configure",
    "stats.reset",
    "subscriptions.schedule.configure",
    "profiles.replace",
    "profiles.import",
    "profiles.importBundle",
    "routing.custom_rules.add",
    "routing.custom_rules.delete",
    "connection.connect",
    "connection.disconnect",
    "routing.set_mode",
    "routing.set_preset",
    "profiles.rename",
    "profiles.favorite",
    "profiles.delete",
    "subscriptions.add",
    "subscriptions.update",
    "subscriptions.delete",
    "subscriptions.refresh",
];

fn valid_mutation_shape(request: &Value, instance: &str) -> bool {
    match request["method"].as_str().unwrap_or("") {
        "plugin.action" => plugin_action::parse(request).is_ok_and(|a| a.instance == instance),
        "connection.connect" | "connection.disconnect" | "routing.set_mode" => {
            mutation_protocol::parse_owner_request(request).is_ok()
        }
        "profiles.rename" | "profiles.favorite" | "profiles.delete" | "profiles.replace" => {
            profile_mutation_protocol::parse_profile_mutation_request(request).is_ok()
        }
        "profiles.import" => profile_import_protocol::parse_profile_import_request(request).is_ok(),
        "profiles.importBundle" => profile_bundle_protocol::parse(request).is_ok(),
        "subscriptions.add" | "subscriptions.update" | "subscriptions.delete" => {
            subscription_mutation_protocol::parse_subscription_mutation_request(request).is_ok()
        }
        "subscriptions.refresh" => {
            subscription_refresh_protocol::parse_subscription_refresh_request(request).is_ok()
        }
        "routing.set_preset" => routing_preset::parse(request).is_ok(),
        "routing.custom_rules.add" | "routing.custom_rules.delete" => {
            custom_rule_protocol::parse(request).is_ok()
        }
        "startup.configure" => startup_protocol::parse_startup_request(request).is_ok(),
        "dns.configure" => dns_protocol::parse(request).is_ok(),
        "subscriptions.schedule.configure" => subscription_schedule::parse(request).is_ok(),
        "onboarding.complete" => onboarding_protocol::parse(request).is_ok(),
        _ => false,
    }
}

enum RuntimeDispatcher {
    ReadOnly,
    Native(Box<dyn NativeRuntimeOwner>),
}

#[cfg(feature = "t4-manager-actor-service")]
fn developer_current_error_code(error: production_owner::ProductionOwnerError) -> StableErrorCode {
    // Only the current-origin preflight returns this typed error before the
    // operation is entered. Authentication, engine and publication errors must
    // remain uncertain; never infer no effect from a generic backend refusal.
    match error {
        production_owner::ProductionOwnerError::OwnershipUnavailable => {
            StableErrorCode::CapabilityUnavailable
        }
        _ => StableErrorCode::ManualRecoveryRequired,
    }
}

trait NativeRuntimeOwner: Send {
    #[cfg(feature = "t4-manager-actor-service")]
    fn normal_private_preview(
        &mut self,
        request: &private_pair_api::PreviewRequest,
    ) -> std::result::Result<
        (usize, usize, [u8; 32]),
        omavless_control_protocol::PrivatePreviewRefusal,
    >;
    #[cfg(feature = "t4-manager-actor-service")]
    fn normal_previewed_restore(
        &mut self,
        request: &private_pair_api::PreviewedRestoreRequest,
    ) -> std::result::Result<(mutation::CachedOutcome, bool), StableErrorCode>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn normal_private_pair_available(&self) -> bool;
    #[cfg(feature = "t4-manager-actor-service")]
    fn normal_private_pair(
        &mut self,
        request: &private_pair_api::Request,
        action: private_pair_api::Action,
    ) -> std::result::Result<(mutation::CachedOutcome, bool), StableErrorCode>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn refuse_unpublished_intent_pause(&mut self, revision: u64) -> bool;
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_pause(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_first_rename_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_terminal_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_committed_retirement_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_committed_ticket_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_committed_complete_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_abort(
        &mut self,
        request: &developer_current_restore::AbortRequest,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_abort_retirement_cut(
        &mut self,
        request: &developer_current_restore::AbortRequest,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_restore(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_backup(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(feature = "product-image-witness")]
    fn developer_close_preview(
        &mut self,
        result: std::result::Result<
            native_coordinator::connection_close::ClosePreviewReady,
            native_coordinator::NativeOwnerError,
        >,
    ) -> std::result::Result<Value, native_coordinator::NativeOwnerError>;
    #[cfg(feature = "product-image-witness")]
    fn developer_close_confirmed(
        &mut self,
        result: native_coordinator::connection_close::CloseConfirmedDiscovery,
    ) -> std::result::Result<
        Option<mutation::ExternalCloseReceipt>,
        native_coordinator::NativeOwnerError,
    >;
    #[cfg(feature = "product-image-witness")]
    fn developer_set_confirmed(
        &mut self,
        result: native_coordinator::connection_close::SetDiscovered,
    ) -> std::result::Result<
        Option<mutation::ExternalSetReceipt>,
        native_coordinator::NativeOwnerError,
    >;
    #[cfg(feature = "developer-conditional-close")]
    fn close_registration(&mut self) -> lifecycle::CloseRegistration;
    #[cfg(feature = "product-image-witness")]
    fn developer_close_retired(
        &mut self,
        result: std::result::Result<
            native_coordinator::connection_close::CloseRetired,
            native_coordinator::NativeOwnerError,
        >,
    ) -> std::result::Result<
        native_coordinator::connection_close::CloseDiscovery,
        native_coordinator::NativeOwnerError,
    >;
    #[cfg(feature = "developer-conditional-close")]
    fn developer_close(
        &mut self,
        action: developer_connection_close::Action,
        instance: &str,
    ) -> std::result::Result<
        developer_connection_close::Admission,
        native_coordinator::NativeOwnerError,
    >;
    #[cfg(feature = "developer-conditional-close")]
    fn developer_close_retain(
        &mut self,
        discovered: native_coordinator::connection_close::CloseDiscovered,
    ) -> std::result::Result<Value, native_coordinator::NativeOwnerError>;
    fn auxiliary_slot(&mut self) -> Option<Arc<auxiliary_core::AuxiliarySlot>>;
    fn mutation_operation_known(&mut self, request: &Value) -> bool;
    fn auxiliary_failed(&mut self);
    fn probe_progress(
        &mut self,
        job: &native_coordinator::NativeSubscriptionProbe,
        completed: usize,
    ) -> bool;
    fn probe_finish(
        &mut self,
        job: native_coordinator::NativeSubscriptionProbe,
        result: std::result::Result<Vec<omavless_mihomo::probe_plan::ProbeResult>, StableErrorCode>,
    );
    fn ping_plan(
        &mut self,
        request: &Value,
        deadline: std::time::Instant,
    ) -> std::result::Result<tun_ping::Context, StableErrorCode>;
    fn stats_off_context(
        &self,
        capture: &traffic_statistics::collection::Capture,
    ) -> Option<native_host::StatsOffContext>;
    fn stats_off_current(&self, capture: &traffic_statistics::collection::Capture) -> bool;
    fn stats_capture(&self) -> Option<traffic_statistics::collection::Capture>;
    fn stats_context(
        &self,
        capture: &traffic_statistics::collection::Capture,
        desired: &desired::DesiredState,
    ) -> Option<native_host::StatsReadContext>;
    fn stats_current(
        &self,
        capture: &traffic_statistics::collection::Capture,
        desired: &desired::DesiredState,
        context: &native_host::StatsReadContext,
    ) -> bool;
    fn traffic(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn connections(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn connection_overview(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn connection_rows(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn connection_details(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn runtime_observation(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn ui_snapshot(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn route_plan(
        &mut self,
        request: &Value,
    ) -> std::result::Result<route_probe::Plan, StableErrorCode>;
    fn support_report(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn diagnostic_snapshot(&mut self) -> std::result::Result<Vec<String>, StableErrorCode>;
    fn check_route(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn custom_rules(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn profile_edit_input(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn profile_export(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn profile_details(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn import_preview(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn batch_control(
        &mut self,
        request: &Value,
        instance: &str,
    ) -> std::result::Result<
        (Value, Option<batch_scheduler::BatchWork>),
        native_coordinator::NativeOwnerError,
    >;
    fn batch_progress(&mut self, job: &native_coordinator::NativeSubscriptionBatch) -> bool;
    fn batch_finish(&mut self, job: native_coordinator::NativeSubscriptionBatch);
    fn batch_abort(&mut self, ticket: native_coordinator::NativeBatchTicket);
    fn batch_stop(&mut self);
    fn batch_due(
        &mut self,
        instance: &str,
        now: u64,
    ) -> std::result::Result<Option<batch_scheduler::BatchWork>, native_coordinator::NativeOwnerError>;
    fn provider_preflight(
        &mut self,
        request: &Value,
        instance: &str,
    ) -> std::result::Result<
        native_coordinator::ProviderRefreshAdmission,
        native_coordinator::NativeOwnerError,
    >;
    fn provider_start(
        &mut self,
        request: &Value,
        snapshot: native_coordinator::ProviderRefreshSnapshot,
        targets: Vec<omavless_mihomo::rule_provider::RuleProviderTarget>,
    ) -> std::result::Result<
        Option<native_coordinator::NativeProviderRefresh>,
        native_coordinator::NativeOwnerError,
    >;
    fn provider_progress(&mut self, job: &native_coordinator::NativeProviderRefresh) -> bool;
    fn provider_finish(
        &mut self,
        job: native_coordinator::NativeProviderRefresh,
        transport: &provider_refresh::UnixRuleProviderTransport,
    );
    fn revision(&self) -> u64;
    fn runtime_ownership(&mut self) -> bool;
    fn status(&mut self) -> Result<Value>;
    fn profiles(&self) -> Result<Value>;
    fn subscriptions(&self) -> Result<Value>;
    fn subscription_edit_input(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn usage_transport(&self) -> SharedSubscriptionTransport;
    fn bootstrap_generations(&self) -> Option<(u64, u64)>;
    fn startup_available(&self) -> bool;
    fn mutate(
        &mut self,
        request: &Value,
        cancellation: &connect_cancellation::Slot,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
    fn preflight_remote_subscription(
        &mut self,
        request: &Value,
    ) -> std::result::Result<NativeRemotePreflight, omavless_control_protocol::ProtocolError>;
    fn complete_remote_subscription(
        &mut self,
        request: &Value,
        preflight_revision: u64,
        completion: NativeRemoteCompletion,
        fetched: std::result::Result<
            omavless_domain::subscription_feed::PrivateSubscriptionBody,
            subscription_transport::SubscriptionTransportError,
        >,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError>;
}

trait NativeSubscriptionTransport:
    subscription_transport::SubscriptionTransport
    + subscription_batch_work::BudgetedSubscriptionTransport
    + Send
    + Sync
{
}
impl<T> NativeSubscriptionTransport for T where
    T: subscription_transport::SubscriptionTransport
        + subscription_batch_work::BudgetedSubscriptionTransport
        + Send
        + Sync
{
}

#[derive(Clone)]
struct SharedSubscriptionTransport(Arc<dyn NativeSubscriptionTransport>);

impl subscription_transport::SubscriptionTransport for SharedSubscriptionTransport {
    fn fetch(
        &self,
        url: &str,
    ) -> std::result::Result<
        omavless_domain::subscription_feed::PrivateSubscriptionBody,
        subscription_transport::SubscriptionTransportError,
    > {
        self.0.fetch(url)
    }
}

impl subscription_batch_work::BudgetedSubscriptionTransport for SharedSubscriptionTransport {
    fn fetch_with_budget(
        &self,
        url: &str,
        budget: Duration,
    ) -> std::result::Result<
        omavless_domain::subscription_feed::PrivateSubscriptionBody,
        subscription_transport::SubscriptionTransportError,
    > {
        self.0.fetch_with_budget(url, budget)
    }

    fn fetch_usage_with_budget(
        &self,
        url: &str,
        budget: Duration,
    ) -> std::result::Result<
        subscription_transport::FetchedSubscription,
        subscription_transport::SubscriptionTransportError,
    > {
        self.0.fetch_usage_with_budget(url, budget)
    }
}

enum NativeRemotePreflight {
    Fetch {
        url: String,
        transport: SharedSubscriptionTransport,
        revision: u64,
        completion: NativeRemoteCompletion,
    },
    Respond(Value),
}

enum NativeRemoteCompletion {
    Mutation,
    Refresh(native_coordinator::PreparedSubscriptionRefresh),
}

struct RecordIdGenerator {
    seed: Vec<u8>,
    counter: u128,
}

impl RecordIdGenerator {
    fn new(instance_id: &str) -> Self {
        Self {
            seed: instance_id.as_bytes().to_vec(),
            counter: 0,
        }
    }

    fn next(&mut self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"omavless/runtime-record-id/v1\0");
        hasher.update(&self.seed);
        hasher.update(self.counter.to_be_bytes());
        self.counter = self.counter.wrapping_add(1);
        let digest = hasher.finalize();
        let mut bytes = [0_u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            bytes[0],
            bytes[1],
            bytes[2],
            bytes[3],
            bytes[4],
            bytes[5],
            bytes[6],
            bytes[7],
            bytes[8],
            bytes[9],
            bytes[10],
            bytes[11],
            bytes[12],
            bytes[13],
            bytes[14],
            bytes[15]
        )
    }
}

struct RegisteredNativeOwner<H> {
    owner: production_owner::ProductionNativeOwner<H>,
    transport: SharedSubscriptionTransport,
    record_ids: RecordIdGenerator,
    batch_initialized: bool,
}

fn profile_list_json(projection: &omavless_domain::private_store::StoreListProjection) -> Value {
    let profiles = projection
        .profiles()
        .iter()
        .map(|profile| {
            let mut item = json!({
                "id": profile.id(),
                "name": profile.name(),
                "protocol": profile.protocol().as_str(),
                "subscriptionId": profile.subscription_id(),
                "missing": profile.missing(),
                "favorite": profile.favorite()
            });
            if let Some(reason) = profile.compatibility_issue() {
                item["compatibilityIssue"] = reason.code().into();
            }
            item
        })
        .collect::<Vec<_>>();
    json!({
        "profiles": profiles,
        "lastProfileId": projection.last_profile_id()
    })
}

fn subscription_list_json(
    projection: &omavless_domain::private_store::StoreListProjection,
) -> Value {
    let subscriptions = projection
        .subscriptions()
        .iter()
        .map(|subscription| {
            json!({
                "id": subscription.id(),
                "name": subscription.name(),
                "updatedAt": subscription.updated_at(),
                "profileCount": subscription.profile_count(),
                "staleCount": subscription.stale_count()
            })
        })
        .collect::<Vec<_>>();
    json!({"subscriptions": subscriptions})
}

impl<H> NativeRuntimeOwner for RegisteredNativeOwner<H>
where
    H: lifecycle::LifecycleHost + Send + 'static,
{
    #[cfg(feature = "t4-manager-actor-service")]
    fn normal_private_pair_available(&self) -> bool {
        self.owner.normal_private_pair_available()
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn normal_private_preview(
        &mut self,
        request: &private_pair_api::PreviewRequest,
    ) -> std::result::Result<
        (usize, usize, [u8; 32]),
        omavless_control_protocol::PrivatePreviewRefusal,
    > {
        self.owner.normal_private_preview(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn normal_previewed_restore(
        &mut self,
        request: &private_pair_api::PreviewedRestoreRequest,
    ) -> std::result::Result<(mutation::CachedOutcome, bool), StableErrorCode> {
        self.owner.normal_previewed_restore(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn normal_private_pair(
        &mut self,
        request: &private_pair_api::Request,
        action: private_pair_api::Action,
    ) -> std::result::Result<(mutation::CachedOutcome, bool), StableErrorCode> {
        self.owner.normal_private_pair(request, action)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn refuse_unpublished_intent_pause(&mut self, revision: u64) -> bool {
        self.owner.refuse_unpublished_intent_pause(revision)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_pause(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_pause(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_first_rename_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_first_rename_cut(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_terminal_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_terminal_cut(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_committed_retirement_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner
            .developer_current_committed_retirement_cut(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_committed_ticket_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_committed_ticket_cut(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_committed_complete_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_committed_complete_cut(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_abort(
        &mut self,
        request: &developer_current_restore::AbortRequest,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_abort(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_abort_retirement_cut(
        &mut self,
        request: &developer_current_restore::AbortRequest,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_abort_retirement_cut(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_backup(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_backup(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn developer_current_restore(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_restore(request)
    }
    #[cfg(feature = "product-image-witness")]
    fn developer_close_preview(
        &mut self,
        result: std::result::Result<
            native_coordinator::connection_close::ClosePreviewReady,
            native_coordinator::NativeOwnerError,
        >,
    ) -> std::result::Result<Value, native_coordinator::NativeOwnerError> {
        self.retain_product_close_preview(result)
    }
    #[cfg(feature = "product-image-witness")]
    fn developer_close_confirmed(
        &mut self,
        result: native_coordinator::connection_close::CloseConfirmedDiscovery,
    ) -> std::result::Result<
        Option<mutation::ExternalCloseReceipt>,
        native_coordinator::NativeOwnerError,
    > {
        self.owner
            .batch_coordinator()
            .complete_product_confirm(result)
    }
    #[cfg(feature = "product-image-witness")]
    fn developer_set_confirmed(
        &mut self,
        result: native_coordinator::connection_close::SetDiscovered,
    ) -> std::result::Result<
        Option<mutation::ExternalSetReceipt>,
        native_coordinator::NativeOwnerError,
    > {
        self.owner
            .batch_coordinator()
            .complete_connection_set(result)
    }
    #[cfg(feature = "developer-conditional-close")]
    fn close_registration(&mut self) -> lifecycle::CloseRegistration {
        self.owner.batch_coordinator().host().close_registration()
    }
    #[cfg(feature = "product-image-witness")]
    fn developer_close_retired(
        &mut self,
        result: std::result::Result<
            native_coordinator::connection_close::CloseRetired,
            native_coordinator::NativeOwnerError,
        >,
    ) -> std::result::Result<
        native_coordinator::connection_close::CloseDiscovery,
        native_coordinator::NativeOwnerError,
    > {
        self.retire_developer_close(result)
    }
    #[cfg(feature = "developer-conditional-close")]
    fn developer_close(
        &mut self,
        action: developer_connection_close::Action,
        instance: &str,
    ) -> std::result::Result<
        developer_connection_close::Admission,
        native_coordinator::NativeOwnerError,
    > {
        self.admit_developer_close(action, instance)
    }
    #[cfg(feature = "developer-conditional-close")]
    fn developer_close_retain(
        &mut self,
        discovered: native_coordinator::connection_close::CloseDiscovered,
    ) -> std::result::Result<Value, native_coordinator::NativeOwnerError> {
        self.retain_developer_close(discovered)
    }
    fn usage_transport(&self) -> SharedSubscriptionTransport {
        self.transport.clone()
    }
    fn auxiliary_slot(&mut self) -> Option<Arc<auxiliary_core::AuxiliarySlot>> {
        self.owner.batch_coordinator().host().auxiliary_slot()
    }
    fn mutation_operation_known(&mut self, request: &Value) -> bool {
        self.owner
            .batch_coordinator()
            .mutation_operation_known(request)
    }
    fn auxiliary_failed(&mut self) {
        self.owner
            .batch_coordinator()
            .mark_auxiliary_recovery_required();
    }
    fn probe_progress(
        &mut self,
        job: &native_coordinator::NativeSubscriptionProbe,
        completed: usize,
    ) -> bool {
        self.owner.rust_ownership_available()
            && self
                .owner
                .batch_coordinator()
                .publish_subscription_probe_progress(job, completed)
                .is_ok()
    }
    fn probe_finish(
        &mut self,
        job: native_coordinator::NativeSubscriptionProbe,
        result: std::result::Result<Vec<omavless_mihomo::probe_plan::ProbeResult>, StableErrorCode>,
    ) {
        let _ = self
            .owner
            .batch_coordinator()
            .complete_subscription_probe(job, result);
    }
    fn ping_plan(
        &mut self,
        request: &Value,
        deadline: std::time::Instant,
    ) -> std::result::Result<tun_ping::Context, StableErrorCode> {
        self.owner
            .ping_plan(request, deadline)
            .map_err(|e| e.stable_code())
    }
    fn stats_off_context(
        &self,
        capture: &traffic_statistics::collection::Capture,
    ) -> Option<native_host::StatsOffContext> {
        self.owner.stats_off_context(capture)
    }
    fn stats_off_current(&self, capture: &traffic_statistics::collection::Capture) -> bool {
        self.owner.stats_off_current(capture)
    }
    fn stats_capture(&self) -> Option<traffic_statistics::collection::Capture> {
        self.owner.stats_capture()
    }
    fn stats_context(
        &self,
        capture: &traffic_statistics::collection::Capture,
        desired: &desired::DesiredState,
    ) -> Option<native_host::StatsReadContext> {
        self.owner.stats_context(capture, desired)
    }
    fn stats_current(
        &self,
        capture: &traffic_statistics::collection::Capture,
        desired: &desired::DesiredState,
        context: &native_host::StatsReadContext,
    ) -> bool {
        self.owner.stats_current(capture, desired, context)
    }
    fn traffic(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.traffic(request)
    }
    fn connections(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.connections(request)
    }
    fn connection_overview(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.connection_overview(request)
    }
    fn connection_rows(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.connection_rows(request)
    }
    fn connection_details(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.connection_details(request)
    }
    fn runtime_observation(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.runtime_observation(request)
    }
    fn ui_snapshot(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.ui_snapshot(request)
    }
    fn route_plan(
        &mut self,
        request: &Value,
    ) -> std::result::Result<route_probe::Plan, StableErrorCode> {
        self.owner
            .route_plan(request)
            .map_err(|error| error.stable_code())
    }
    fn diagnostic_snapshot(&mut self) -> std::result::Result<Vec<String>, StableErrorCode> {
        self.owner
            .diagnostic_snapshot()
            .map_err(|error| error.stable_code())
    }

    fn check_route(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.check_route(request)
    }
    fn import_preview(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.import_preview(request)
    }

    fn batch_control(
        &mut self,
        request: &Value,
        instance: &str,
    ) -> std::result::Result<
        (Value, Option<batch_scheduler::BatchWork>),
        native_coordinator::NativeOwnerError,
    > {
        use native_coordinator::NativeOwnerError;
        if matches!(
            request["method"].as_str(),
            Some(
                "subscriptions.refresh_all"
                    | "subscriptions.refresh_selected"
                    | "subscriptions.probe"
                    | "subscriptions.probe_results"
                    | "profiles.probe"
                    | "profiles.probe_results"
            )
        ) && !self.owner.rust_ownership_available()
        {
            return Err(NativeOwnerError::OwnershipUnavailable);
        }
        let coordinator = self.owner.batch_coordinator();
        if !self.batch_initialized {
            coordinator.initialize_batch_operations(instance)?;
            self.batch_initialized = true;
        }
        if request["method"] == "subscriptions.schedule.get" {
            return Ok((coordinator.subscription_schedule(request, instance)?, None));
        }
        if matches!(
            request["method"].as_str(),
            Some("subscriptions.probe_results" | "profiles.probe_results")
        ) {
            return Ok((coordinator.subscription_probe_results(request)?, None));
        }
        if matches!(
            request["method"].as_str(),
            Some("subscriptions.probe" | "profiles.probe")
        ) {
            if request["method"] == "profiles.probe" {
                long_operation_protocol::parse_profile_probe_start(request)?;
            } else {
                long_operation_protocol::parse_subscription_probe_start(request)?;
            }
            let (core, scratch) = coordinator
                .host()
                .probe_paths()
                .ok_or(NativeOwnerError::OwnershipUnavailable)?;
            let slot = coordinator
                .host()
                .auxiliary_slot()
                .ok_or(NativeOwnerError::OwnershipUnavailable)?;
            let lease = if coordinator.mutation_operation_known(request) {
                None
            } else {
                Some(slot.reserve().map_err(|e| match e {
                    auxiliary_core::AuxiliaryError::Busy => {
                        NativeOwnerError::LongOperation(long_operation::LongOperationError::Busy)
                    }
                    _ => NativeOwnerError::ManualRecoveryRequired,
                })?)
            };
            let job = coordinator.start_subscription_probe(request)?;
            let lookup = make_request("probe-projection", "operations.get", json!({"instanceId":request["params"]["instanceId"],"operationId":request["params"]["operationId"]})).map_err(|_| NativeOwnerError::Invariant)?;
            let projection = coordinator.subscription_batch_status(&lookup)?;
            let work = match (job, lease) {
                (Some(job), Some(lease)) => Some(batch_scheduler::BatchWork::Probe {
                    job,
                    lease,
                    core,
                    scratch,
                }),
                (None, _) => None,
                (Some(job), None) => {
                    let _ = coordinator.abort_subscription_batch(job.supervisor_ticket());
                    return Err(NativeOwnerError::Invariant);
                }
            };
            return Ok((projection, work));
        }
        let (job, accepted) = match request["method"].as_str() {
            Some("subscriptions.refresh_all" | "subscriptions.refresh_selected") => {
                (coordinator.start_subscription_batch(request)?, None)
            }
            Some("operations.cancel") => {
                (None, Some(coordinator.cancel_subscription_batch(request)?))
            }
            Some("operations.get") => {
                return Ok((coordinator.subscription_batch_status(request)?, None));
            }
            _ => return Err(NativeOwnerError::Invariant),
        };
        let lookup = make_request(
            "batch-projection",
            "operations.get",
            json!({
                "instanceId": request["params"]["instanceId"],
                "operationId": request["params"]["operationId"]
            }),
        )
        .map_err(|_| NativeOwnerError::Invariant)?;
        let mut result = coordinator.subscription_batch_status(&lookup)?;
        if let Some(accepted) = accepted {
            result["accepted"] = json!(accepted);
        }
        let job = job.map(|job| batch_scheduler::BatchWork::Subscription {
            job,
            transport: self.transport.clone(),
            record_ids: RecordIdGenerator::new(&self.record_ids.next()),
        });
        Ok((result, job))
    }

    fn provider_preflight(
        &mut self,
        request: &Value,
        instance: &str,
    ) -> std::result::Result<
        native_coordinator::ProviderRefreshAdmission,
        native_coordinator::NativeOwnerError,
    > {
        if !self.owner.rust_ownership_available() {
            return Err(native_coordinator::NativeOwnerError::OwnershipUnavailable);
        }
        let coordinator = self.owner.batch_coordinator();
        if !self.batch_initialized {
            coordinator.initialize_batch_operations(instance)?;
            self.batch_initialized = true;
        }
        coordinator.preflight_provider_refresh(request)
    }
    fn provider_start(
        &mut self,
        request: &Value,
        snapshot: native_coordinator::ProviderRefreshSnapshot,
        targets: Vec<omavless_mihomo::rule_provider::RuleProviderTarget>,
    ) -> std::result::Result<
        Option<native_coordinator::NativeProviderRefresh>,
        native_coordinator::NativeOwnerError,
    > {
        if !self.owner.rust_ownership_available() {
            return Err(native_coordinator::NativeOwnerError::OwnershipUnavailable);
        }
        self.owner
            .batch_coordinator()
            .start_provider_refresh(request, snapshot, targets)
    }
    fn provider_progress(&mut self, job: &native_coordinator::NativeProviderRefresh) -> bool {
        self.owner.rust_ownership_available()
            && self
                .owner
                .batch_coordinator()
                .publish_provider_refresh_progress(job)
                .is_ok()
    }
    fn provider_finish(
        &mut self,
        job: native_coordinator::NativeProviderRefresh,
        transport: &provider_refresh::UnixRuleProviderTransport,
    ) {
        let _ = self.owner.batch_coordinator().complete_provider_refresh(
            job,
            || {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .min(u128::from(u64::MAX)) as u64
            },
            || transport.verify_identity(),
        );
    }

    fn batch_progress(&mut self, job: &native_coordinator::NativeSubscriptionBatch) -> bool {
        self.owner.rust_ownership_available()
            && self
                .owner
                .batch_coordinator()
                .publish_subscription_batch_progress(job)
                .is_ok()
    }

    fn batch_finish(&mut self, job: native_coordinator::NativeSubscriptionBatch) {
        let _ = self
            .owner
            .batch_coordinator()
            .complete_subscription_batch(job, || {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .min(u128::from(u64::MAX)) as u64
            });
    }

    fn batch_abort(&mut self, ticket: native_coordinator::NativeBatchTicket) {
        let _ = self
            .owner
            .batch_coordinator()
            .abort_subscription_batch(ticket);
    }

    fn batch_stop(&mut self) {
        let _ = self.owner.batch_coordinator().stop_batch_operations();
    }

    fn batch_due(
        &mut self,
        instance: &str,
        now: u64,
    ) -> std::result::Result<Option<batch_scheduler::BatchWork>, native_coordinator::NativeOwnerError>
    {
        if !self.owner.rust_ownership_available() {
            return Ok(None);
        }
        let coordinator = self.owner.batch_coordinator();
        if !self.batch_initialized {
            coordinator.initialize_batch_operations(instance)?;
            self.batch_initialized = true;
        }
        let operation = self.record_ids.next();
        let job = coordinator.start_due_subscription_batch(instance, &operation, now)?;
        Ok(job.map(|job| batch_scheduler::BatchWork::Subscription {
            job,
            transport: self.transport.clone(),
            record_ids: RecordIdGenerator::new(&self.record_ids.next()),
        }))
    }

    fn revision(&self) -> u64 {
        self.owner.revision()
    }

    fn runtime_ownership(&mut self) -> bool {
        self.owner.rust_ownership_available()
    }

    fn status(&mut self) -> Result<Value> {
        let desired = self
            .owner
            .desired_for_status()
            .map_err(|_| RuntimeError::NativeOwnerUnavailable)?;
        // Snapshot refusal must precede any ownership preparation. On success,
        // promotion/staleness is resolved before projecting actual/transition.
        let runtime_ownership = self.owner.rust_ownership_available();
        let actual = match self.owner.actual() {
            lifecycle::ActualState::Disconnected => "disconnected",
            lifecycle::ActualState::Starting => "starting",
            lifecycle::ActualState::Connected => "connected",
            lifecycle::ActualState::Reconnecting => "reconnecting",
            lifecycle::ActualState::Stopping => "stopping",
            lifecycle::ActualState::Failed => "failed",
            lifecycle::ActualState::ManualRecoveryRequired => "manualRecoveryRequired",
        };
        Ok(json!({
            "desired": if desired.connected { "connected" } else { "disconnected" },
            "actual": actual,
            "activeProfileId": if desired.connected { desired.profile_id.as_str() } else { "" },
            "mode": desired.mode.as_str(),
            "transition": self.owner.transition(),
            "runtimeOwnership": runtime_ownership
        }))
    }

    fn profiles(&self) -> Result<Value> {
        let projection = self
            .owner
            .list_projection()
            .map_err(|_| RuntimeError::NativeOwnerUnavailable)?;
        Ok(profile_list_json(&projection))
    }

    fn subscriptions(&self) -> Result<Value> {
        let projection = self
            .owner
            .list_projection()
            .map_err(|_| RuntimeError::NativeOwnerUnavailable)?;
        Ok(subscription_list_json(&projection))
    }

    fn subscription_edit_input(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.subscription_edit_input(request)
    }

    fn profile_edit_input(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.profile_edit_input(request)
    }

    fn custom_rules(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.custom_rules(request)
    }

    fn support_report(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.support_report(request)
    }

    fn profile_export(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.profile_export(request)
    }

    fn profile_details(
        &mut self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.owner.profile_details(request)
    }

    fn bootstrap_generations(&self) -> Option<(u64, u64)> {
        self.owner.bootstrap_generations()
    }

    fn startup_available(&self) -> bool {
        self.owner.login_ready()
    }

    fn mutate(
        &mut self,
        request: &Value,
        cancellation: &connect_cancellation::Slot,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        if request["method"] == "connection.connect" {
            return native_dispatch::respond_to_socket_connect(
                self.owner.batch_coordinator(),
                request,
                cancellation,
            );
        }
        if request["method"] == "startup.configure" && !self.owner.login_ready() {
            return error_response(
                request["id"].as_str().unwrap_or("invalid"),
                self.owner.revision(),
                StableErrorCode::CapabilityUnavailable,
                false,
                None,
            );
        }
        let owner = &mut self.owner;
        let transport = &self.transport;
        let record_ids = &mut self.record_ids;
        owner.respond(
            request,
            transport,
            || record_ids.next(),
            || {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .try_into()
                    .unwrap_or(u64::MAX)
            },
        )
    }

    fn preflight_remote_subscription(
        &mut self,
        request: &Value,
    ) -> std::result::Result<NativeRemotePreflight, omavless_control_protocol::ProtocolError> {
        if request["method"] == "subscriptions.refresh" {
            match self.owner.preflight_remote_subscription_refresh(request)? {
                native_dispatch::RemoteSubscriptionRefreshPreflight::Fetch(prepared) => {
                    Ok(NativeRemotePreflight::Fetch {
                        url: prepared.private_url().to_owned(),
                        transport: self.transport.clone(),
                        revision: self.owner.revision(),
                        completion: NativeRemoteCompletion::Refresh(prepared),
                    })
                }
                native_dispatch::RemoteSubscriptionRefreshPreflight::Respond(response) => {
                    Ok(NativeRemotePreflight::Respond(response))
                }
            }
        } else {
            match self.owner.preflight_remote_subscription(request)? {
                native_dispatch::RemoteSubscriptionPreflight::Fetch(prepared) => {
                    Ok(NativeRemotePreflight::Fetch {
                        url: prepared.private_url().to_owned(),
                        transport: self.transport.clone(),
                        revision: self.owner.revision(),
                        completion: NativeRemoteCompletion::Mutation,
                    })
                }
                native_dispatch::RemoteSubscriptionPreflight::Respond(response) => {
                    Ok(NativeRemotePreflight::Respond(response))
                }
            }
        }
    }

    fn complete_remote_subscription(
        &mut self,
        request: &Value,
        preflight_revision: u64,
        completion: NativeRemoteCompletion,
        fetched: std::result::Result<
            omavless_domain::subscription_feed::PrivateSubscriptionBody,
            subscription_transport::SubscriptionTransportError,
        >,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let record_ids = &mut self.record_ids;
        let now = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .try_into()
                .unwrap_or(u64::MAX)
        };
        match completion {
            NativeRemoteCompletion::Mutation => self.owner.respond_to_fetched_subscription(
                request,
                preflight_revision,
                fetched,
                || record_ids.next(),
                now,
            ),
            NativeRemoteCompletion::Refresh(prepared) => {
                self.owner.respond_to_fetched_subscription_refresh(
                    request,
                    preflight_revision,
                    prepared,
                    fetched,
                    || record_ids.next(),
                    now,
                )
            }
        }
    }
}

impl RuntimeServer {
    pub fn bind(paths: RuntimePaths) -> Result<Self> {
        let uid = Uid::current().as_raw();
        prepare_runtime_directory(&paths.directory, uid)?;
        let owner = OwnerLock::acquire(&paths.owner_lock, uid)?;
        if let Ok(metadata) = fs::symlink_metadata(&paths.socket) {
            if !metadata.file_type().is_socket() || metadata.uid() != uid {
                return Err(RuntimeError::UnsafeRuntimeDirectory);
            }
            fs::remove_file(&paths.socket).map_err(|_| RuntimeError::Io)?;
        }
        let listener =
            UnixListener::bind(&paths.socket).map_err(|_| RuntimeError::SocketUnavailable)?;
        fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600))
            .map_err(|_| RuntimeError::Io)?;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| RuntimeError::Io)?
            .as_nanos();
        Ok(Self {
            listener,
            paths,
            uid,
            instance_id: format!("{:x}-{nonce:x}", std::process::id()),
            dispatcher: Arc::new(Mutex::new(RuntimeDispatcher::ReadOnly)),
            batch_scheduler: batch_scheduler::BatchScheduler::default(),
            remote_fetches: remote_fetch::RemoteFetchPool::default(),
            ping_read: Mutex::new(()),
            statistics: std::sync::OnceLock::new(),
            quit_gate: Arc::new(RwLock::new(false)),
            quit_requested: AtomicBool::new(false),
            connect_cancellation: connect_cancellation::Slot::default(),
            _owner: owner,
        })
    }

    /// Bind the production socket and register native mutations only after a
    /// committed Rust owner has been constructed and startup-reconciled. A
    /// non-Rust/missing/invalid marker intentionally leaves the daemon
    /// read-only; other owner-construction failures abort startup.
    pub fn bind_current(paths: RuntimePaths) -> Result<Self> {
        Self::bind_with_owner_factory(paths, |runtime_paths| {
            production_owner::ProductionNativeOwner::current(runtime_paths)
        })
    }

    /// Default-off installed-development image provider through the SAME native
    /// owner. No helper/service/enrollment activation or fixture permit.
    #[cfg(feature = "developer-image-witness")]
    pub fn bind_current_development_image(paths: RuntimePaths) -> Result<Self> {
        Self::bind_with_owner_factory(
            paths,
            production_owner::ProductionNativeOwner::current_development_image,
        )
    }

    /// Optional SOURCE candidate through the SAME ordinary current owner. No
    /// default CLI flag, service activation, enrollment or repeated-operation
    /// acceptance is implied by construction; every snapshot still needs fresh
    /// original image/controller/package proof and terminal/drain admission.
    #[cfg(feature = "product-image-witness")]
    pub fn bind_current_product_image(paths: RuntimePaths) -> Result<Self> {
        Self::bind_with_owner_factory(
            paths,
            production_owner::ProductionNativeOwner::current_product_image,
        )
    }

    /// Separate instrumented image; normal ownership and helper checks remain.
    #[cfg(feature = "acceptance-connection-close")]
    pub fn bind_current_product_close_acceptance(
        paths: RuntimePaths,
        cut: close_acceptance::Scenario,
    ) -> Result<Self> {
        if product_scope::backup_only() || !close_acceptance::marker_capable() {
            return Err(RuntimeError::NativeOwnerUnavailable);
        }
        Self::bind_with_owner_factory(paths, |paths| {
            production_owner::ProductionNativeOwner::current_product_close_acceptance(paths, cut)
        })
    }

    fn bind_with_owner_factory<H, F>(paths: RuntimePaths, construct_owner: F) -> Result<Self>
    where
        H: lifecycle::LifecycleHost + Send + 'static,
        F: FnOnce(
            &RuntimePaths,
        ) -> std::result::Result<
            production_owner::ProductionNativeOwner<H>,
            production_owner::ProductionOwnerError,
        >,
    {
        let mut server = Self::bind(paths)?;
        match construct_owner(&server.paths) {
            Ok(owner) => server.register_native_owner(
                owner,
                subscription_transport::HttpsSubscriptionTransport::new(),
            ),
            Err(production_owner::ProductionOwnerError::OwnershipUnavailable) => {}
            Err(production_owner::ProductionOwnerError::ManagedStopRecoveryRequired) => {
                return Err(RuntimeError::ManagedStopRecoveryRequired);
            }
            Err(_) => return Err(RuntimeError::NativeOwnerUnavailable),
        }
        Ok(server)
    }

    fn register_native_owner<H, T>(
        &mut self,
        owner: production_owner::ProductionNativeOwner<H>,
        transport: T,
    ) where
        H: lifecycle::LifecycleHost + Send + 'static,
        T: NativeSubscriptionTransport + 'static,
    {
        let registered = RegisteredNativeOwner {
            owner,
            transport: SharedSubscriptionTransport(Arc::new(transport)),
            record_ids: RecordIdGenerator::new(&self.instance_id),
            batch_initialized: false,
        };
        self.dispatcher = Arc::new(Mutex::new(RuntimeDispatcher::Native(Box::new(registered))));
    }

    fn reconcile_statistics(&self) {
        if product_scope::backup_only() {
            return;
        }
        if self.statistics.get().is_none() {
            let capture =
                self.dispatcher
                    .try_lock()
                    .ok()
                    .and_then(|dispatcher| match &*dispatcher {
                        RuntimeDispatcher::Native(owner) => owner.stats_capture(),
                        RuntimeDispatcher::ReadOnly => None,
                    });
            if let Some(capture) = capture {
                let dispatcher = Arc::downgrade(&self.dispatcher);
                let worker = traffic_statistics::worker::Worker::spawn(
                    capture.desired.directory,
                    capture.uid,
                    move || traffic_statistics::collection::collect(&dispatcher),
                )
                .ok();
                let _ = self.statistics.set(worker);
            }
        }
        if let Some(Some(worker)) = self.statistics.get() {
            worker.reconcile_due();
        }
    }

    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.paths.socket
    }

    pub fn serve(self, maximum_connections: Option<usize>) -> Result<()> {
        let active = AtomicUsize::new(0);
        let server = &self;
        thread::scope(|scope| {
            for (handled, incoming) in self.listener.incoming().enumerate() {
                if let Ok(mut stream) = incoming
                    && let Some(slot) = claim_slot(&active, MAX_CONCURRENT_CLIENTS)
                {
                    // A malformed, slow, disconnected, or unauthorized client
                    // receives one bounded worker slot. Saturation closes the
                    // newly accepted stream instead of creating unbounded work.
                    scope.spawn(move || {
                        let _slot = slot;
                        let _ = server.handle(&mut stream);
                    });
                }
                if maximum_connections.is_some_and(|maximum| handled + 1 >= maximum) {
                    break;
                }
            }
            self.batch_scheduler.stop(&self.dispatcher);
        });
        Ok(())
    }

    pub fn serve_until(self, stop: &AtomicBool) -> Result<()> {
        self.listener
            .set_nonblocking(true)
            .map_err(|_| RuntimeError::Io)?;
        let active = AtomicUsize::new(0);
        let server = &self;
        thread::scope(|scope| {
            while !stop.load(Ordering::Relaxed) && !self.quit_requested.load(Ordering::Acquire) {
                self.reconcile_statistics();
                if let Ok(gate) = self.quit_gate.try_read()
                    && !*gate
                {
                    self.batch_scheduler.reconcile_due(
                        &self.instance_id,
                        &self.dispatcher,
                        &self.remote_fetches,
                    );
                }
                match self.listener.accept() {
                    Ok((mut stream, _address)) => {
                        if let Some(slot) = claim_slot(&active, MAX_CONCURRENT_CLIENTS) {
                            scope.spawn(move || {
                                let _slot = slot;
                                let _ = server.handle(&mut stream);
                            });
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => {
                        self.batch_scheduler.stop(&self.dispatcher);
                        return Err(RuntimeError::Io);
                    }
                }
            }
            self.batch_scheduler.stop(&self.dispatcher);
            Ok(())
        })
    }

    fn handle(&self, stream: &mut UnixStream) -> Result<()> {
        stream
            .set_read_timeout(Some(IO_TIMEOUT))
            .map_err(|_| RuntimeError::Io)?;
        stream
            .set_write_timeout(Some(IO_TIMEOUT))
            .map_err(|_| RuntimeError::Io)?;
        let credentials =
            getsockopt(&*stream, PeerCredentials).map_err(|_| RuntimeError::PermissionDenied)?;
        if credentials.uid() != self.uid {
            return Err(RuntimeError::PermissionDenied);
        }
        let response = match read_unary_frame(stream, FrameKind::Request).and_then(|frame| {
            #[cfg(feature = "t4-manager-actor-service")]
            let frame = zeroize::Zeroizing::new(frame);
            let request = decode_request(&frame)?;
            #[cfg(feature = "t4-manager-actor-service")]
            if request["method"].as_str().is_some_and(|method| {
                developer_current_restore::private_method(method)
                    || private_pair_api::is_method(method)
            }) && frame.len() > developer_current_restore::MAX_INPUT
            {
                return Err(omavless_control_protocol::ProtocolError::new(
                    StableErrorCode::InvalidArgument,
                ));
            }
            Ok(request)
        }) {
            Ok(request) => {
                #[cfg(feature = "t4-manager-actor-service")]
                if product_scope::developer_operations_enabled()
                    && (request["method"] == developer_current_restore::PAUSE_METHOD
                        || request["method"]
                            .as_str()
                            .is_some_and(developer_current_restore::loss_cut_method))
                {
                    let result = self.publish_current_intent_pause(&request, stream);
                    let mut request = request;
                    developer_current_restore::wipe_request(&mut request);
                    return result;
                }
                let result = self.dispatch(&request);
                #[cfg(feature = "t4-manager-actor-service")]
                {
                    let mut request = request;
                    developer_current_restore::wipe_request(&mut request);
                }
                result
            }
            Err(error) => error_response(
                "invalid",
                0,
                error.code(),
                false,
                (error.code() == StableErrorCode::UnsupportedVersion)
                    .then(|| json!({"supported": [API_VERSION]})),
            ),
        }
        .map_err(|_| RuntimeError::Protocol)?;
        let frame = encode_response(&response).map_err(|_| RuntimeError::Protocol)?;
        write_unary_frame(stream, &frame, FrameKind::Response).map_err(|_| RuntimeError::Io)
    }

    fn dispatch(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        if request["method"] == "runtime.quit" {
            return self.dispatch_quit(request);
        }
        // Statistics performs slow preflight on its existing detached worker.
        // It owns a separate short seal/admission fence, never this unary gate.
        if traffic_statistics::protocol::METHODS.contains(&request["method"].as_str().unwrap_or(""))
        {
            return self.dispatch_statistics(request);
        }
        let Ok(gate) = self.quit_gate.try_read() else {
            return error_response(
                request["id"].as_str().unwrap_or("invalid"),
                0,
                StableErrorCode::Busy,
                true,
                None,
            );
        };
        if *gate {
            return error_response(
                request["id"].as_str().unwrap_or("invalid"),
                0,
                StableErrorCode::DaemonRestarting,
                false,
                None,
            );
        }
        #[cfg(feature = "t4-manager-actor-service")]
        if request["method"]
            .as_str()
            .is_some_and(private_pair_api::is_method)
        {
            return self.dispatch_private_pair(request);
        }
        #[cfg(feature = "t4-manager-actor-service")]
        if request["method"]
            .as_str()
            .is_some_and(developer_current_restore::private_method)
        {
            return self.dispatch_developer_current_restore(request);
        }
        self.dispatch_admitted(request)
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn dispatch_private_pair(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        if product_scope::method_disabled(request["method"].as_str().unwrap_or("")) {
            return error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None);
        }
        if matches!(
            request["method"].as_str(),
            Some("backup.preview" | "backup.restore_previewed")
        ) {
            return self.dispatch_private_preview(request);
        }
        let (input, action) = match private_pair_api::Request::parse(
            request["method"].as_str().unwrap_or(""),
            &request["params"],
        ) {
            Ok(input) => input,
            Err(()) => return error_response(id, 0, StableErrorCode::InvalidArgument, false, None),
        };
        if input.instance() != self.instance_id {
            return error_response(id, 0, StableErrorCode::DaemonRestarting, false, None);
        }
        let mut dispatcher = match self.dispatcher.try_lock() {
            Ok(dispatcher) => dispatcher,
            Err(std::sync::TryLockError::WouldBlock) => {
                return error_response(id, 0, StableErrorCode::Busy, true, None);
            }
            Err(_) => {
                return error_response(id, 0, StableErrorCode::ManualRecoveryRequired, false, None);
            }
        };
        let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
            return error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None);
        };
        match owner.normal_private_pair(&input, action) {
            Ok((result, replayed)) => match result.error {
                None => success_response(
                    id,
                    result.revision,
                    json!({"completed":true,"replayed":replayed,"scope":"privatePair"}),
                ),
                Some(error) => error_response(id, result.revision, error, false, None),
            },
            Err(error) => error_response(id, owner.revision(), error, false, None),
        }
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn dispatch_private_preview(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        enum Input {
            Preview(private_pair_api::PreviewRequest),
            Restore(private_pair_api::PreviewedRestoreRequest),
        }
        let id = request["id"].as_str().unwrap_or("invalid");
        if product_scope::backup_only() {
            return error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None);
        }
        let input = if request["method"] == "backup.preview" {
            private_pair_api::PreviewRequest::parse(&request["params"]).map(Input::Preview)
        } else {
            private_pair_api::PreviewedRestoreRequest::parse(&request["params"]).map(Input::Restore)
        };
        let input = match input {
            Ok(i) => i,
            Err(()) => return error_response(id, 0, StableErrorCode::InvalidArgument, false, None),
        };
        let instance = match &input {
            Input::Preview(p) => p.instance(),
            Input::Restore(p) => p.pair.instance(),
        };
        if instance != self.instance_id {
            return error_response(id, 0, StableErrorCode::DaemonRestarting, false, None);
        }
        let mut dispatcher = match self.dispatcher.try_lock() {
            Ok(d) => d,
            Err(std::sync::TryLockError::WouldBlock) => {
                return error_response(id, 0, StableErrorCode::Busy, true, None);
            }
            Err(_) => {
                return error_response(id, 0, StableErrorCode::ManualRecoveryRequired, false, None);
            }
        };
        let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
            return error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None);
        };
        match input {
            Input::Preview(p) => match owner.normal_private_preview(&p) {
                Ok((profiles, subscriptions, digest)) => success_response(
                    id,
                    owner.revision(),
                    json!({"profiles":profiles,"subscriptions":subscriptions,"ciphertextDigest":private_pair_api::ciphertext_hex(&digest),"scope":"privatePair"}),
                ),
                Err(error) => error_response(
                    id,
                    owner.revision(),
                    error.code(),
                    false,
                    if p.detailed() { error.details() } else { None },
                ),
            },
            Input::Restore(p) => match owner.normal_previewed_restore(&p) {
                Ok((result, replayed)) => match result.error {
                    None => success_response(
                        id,
                        result.revision,
                        json!({"completed":true,"replayed":replayed,"scope":"privatePair"}),
                    ),
                    Some(error) => error_response(id, result.revision, error, false, None),
                },
                Err(error) => error_response(id, owner.revision(), error, false, None),
            },
        }
    }
    #[cfg(feature = "t4-manager-actor-service")]
    fn publish_current_intent_pause(&self, request: &Value, stream: &mut UnixStream) -> Result<()> {
        if !product_scope::developer_operations_enabled() {
            let response = error_response(
                request["id"].as_str().unwrap_or("invalid"),
                0,
                StableErrorCode::CapabilityUnavailable,
                false,
                None,
            )
            .map_err(|_| RuntimeError::Protocol)?;
            let frame = encode_response(&response).map_err(|_| RuntimeError::Protocol)?;
            return write_unary_frame(stream, &frame, FrameKind::Response)
                .map_err(|_| RuntimeError::Io);
        }
        if request["method"] == developer_current_restore::ABORT_RETIREMENT_CUT_METHOD {
            return self.publish_current_abort_retirement_cut(request, stream);
        }
        // SAME owner through producer and response. Loss cuts are already
        // irreversibly sealed; a lost reply grants no resume or cleanup.
        let id = request["id"].as_str().unwrap_or("invalid");
        let method = request["method"].as_str().unwrap_or("");
        let loss_cut = developer_current_restore::loss_cut_method(method);
        let input = developer_current_restore::Request::parse(&request["params"]);
        let gate = self.quit_gate.try_read();
        let dispatcher = self.dispatcher.try_lock();
        let mut dispatcher = dispatcher;
        let publish = |response: std::result::Result<
            Value,
            omavless_control_protocol::ProtocolError,
        >,
                       stream: &mut UnixStream| {
            response
                .map_err(|_| RuntimeError::Protocol)
                .and_then(|response| encode_response(&response).map_err(|_| RuntimeError::Protocol))
                .and_then(|frame| {
                    write_unary_frame(stream, &frame, FrameKind::Response)
                        .map_err(|_| RuntimeError::Io)
                })
        };
        let response = match (&input, &gate, &mut dispatcher) {
            (Ok(input), Ok(gate), Ok(dispatcher)) if !**gate => {
                if !input.matches_method(method)
                    || !(loss_cut || method == developer_current_restore::PAUSE_METHOD)
                {
                    error_response(id, 0, StableErrorCode::InvalidArgument, false, None)
                } else if input.instance() != self.instance_id {
                    error_response(id, 0, StableErrorCode::DaemonRestarting, false, None)
                } else if let RuntimeDispatcher::Native(owner) = &mut **dispatcher {
                    if input.revision() != owner.revision() {
                        error_response(id, owner.revision(), StableErrorCode::Conflict, false, None)
                    } else {
                        let result = if method == developer_current_restore::FIRST_RENAME_CUT_METHOD
                        {
                            owner.developer_current_first_rename_cut(input)
                        } else if method == developer_current_restore::TERMINAL_CUT_METHOD {
                            owner.developer_current_terminal_cut(input)
                        } else if method == developer_current_restore::COMMITTED_COMPLETE_CUT_METHOD
                        {
                            owner.developer_current_committed_complete_cut(input)
                        } else if method == developer_current_restore::COMMITTED_TICKET_CUT_METHOD {
                            owner.developer_current_committed_ticket_cut(input)
                        } else if method
                            == developer_current_restore::COMMITTED_RETIREMENT_CUT_METHOD
                        {
                            owner.developer_current_committed_retirement_cut(input)
                        } else {
                            owner.developer_current_pause(input)
                        };
                        let revision = owner.revision();
                        if let Err(error) = result {
                            error_response(
                                id,
                                revision,
                                developer_current_error_code(error),
                                false,
                                None,
                            )
                        } else if loss_cut {
                            // The SAME mutex still holds the sealed original.
                            // Publication failure never changes its disposition.
                            return developer_current_restore::publish_positive_cut_response(
                                success_response(
                                    id,
                                    revision,
                                    json!({"cutReachedStillFenced":true}),
                                ),
                                stream,
                            );
                        } else {
                            return developer_current_restore::publish_positive_pause_response(
                                success_response(id, revision, json!({"intentPaused":true})),
                                stream,
                                input.revision(),
                                |revision| {
                                    if owner.refuse_unpublished_intent_pause(revision) {
                                        // Fixed feature-only observation AFTER the original
                                        // seal/revoke/block. No input, resampling or authority.
                                        developer_current_restore::write_publication_sealed_diagnostic(
                                            &mut std::io::stderr().lock(),
                                        );
                                    }
                                },
                            );
                        }
                    }
                } else {
                    error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None)
                }
            }
            (Err(_), _, _) => error_response(id, 0, StableErrorCode::InvalidArgument, false, None),
            (_, Ok(gate), _) if **gate => {
                error_response(id, 0, StableErrorCode::DaemonRestarting, false, None)
            }
            (_, _, Err(std::sync::TryLockError::Poisoned(_))) => {
                error_response(id, 0, StableErrorCode::ManualRecoveryRequired, false, None)
            }
            _ => error_response(id, 0, StableErrorCode::Busy, true, None),
        };
        publish(response, stream)
    }

    #[cfg(feature = "t4-manager-actor-service")]
    fn publish_current_abort_retirement_cut(
        &self,
        request: &Value,
        stream: &mut UnixStream,
    ) -> Result<()> {
        let id = request["id"].as_str().unwrap_or("invalid");
        if !product_scope::developer_operations_enabled() {
            return developer_current_restore::publish_positive_cut_response(
                error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None),
                stream,
            );
        }
        let input = developer_current_restore::AbortRequest::parse_for_method(
            &request["params"],
            developer_current_restore::ABORT_RETIREMENT_CUT_METHOD,
        );
        let gate = self.quit_gate.try_read();
        let dispatcher = self.dispatcher.try_lock();
        let mut dispatcher = dispatcher;
        let response = match (&input, &gate, &mut dispatcher) {
            (Ok(input), Ok(gate), Ok(dispatcher)) if !**gate => {
                if input.instance() != self.instance_id {
                    error_response(id, 0, StableErrorCode::DaemonRestarting, false, None)
                } else if let RuntimeDispatcher::Native(owner) = &mut **dispatcher {
                    if input.revision() != owner.revision() {
                        error_response(id, owner.revision(), StableErrorCode::Conflict, false, None)
                    } else {
                        match owner.developer_current_abort_retirement_cut(input) {
                            Ok(()) => {
                                // SAME owner/quit guards span producer and reply. Already
                                // sealed retained graph; publication loss is UNKNOWN only.
                                return developer_current_restore::publish_positive_cut_response(
                                    success_response(
                                        id,
                                        owner.revision(),
                                        json!({"cutReachedStillFenced":true}),
                                    ),
                                    stream,
                                );
                            }
                            Err(error) => error_response(
                                id,
                                owner.revision(),
                                developer_current_error_code(error),
                                false,
                                None,
                            ),
                        }
                    }
                } else {
                    error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None)
                }
            }
            (Err(_), _, _) => error_response(id, 0, StableErrorCode::InvalidArgument, false, None),
            (_, Ok(gate), _) if **gate => {
                error_response(id, 0, StableErrorCode::DaemonRestarting, false, None)
            }
            (_, _, Err(std::sync::TryLockError::Poisoned(_))) => {
                error_response(id, 0, StableErrorCode::ManualRecoveryRequired, false, None)
            }
            _ => error_response(id, 0, StableErrorCode::Busy, true, None),
        };
        developer_current_restore::publish_positive_cut_response(response, stream)
    }

    #[cfg(feature = "t4-manager-actor-service")]
    fn dispatch_developer_current_restore(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        if !product_scope::developer_operations_enabled() {
            return error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None);
        }
        let method = request["method"].as_str().unwrap_or("");
        if matches!(
            method,
            developer_current_restore::ABORT_METHOD
                | developer_current_restore::ABORT_RETIREMENT_CUT_METHOD
        ) {
            return self.dispatch_developer_current_abort(request);
        }
        let input = match developer_current_restore::Request::parse(&request["params"]) {
            Ok(input) => input,
            Err(()) => return error_response(id, 0, StableErrorCode::InvalidArgument, false, None),
        };
        if !input.matches_method(method) {
            return error_response(id, 0, StableErrorCode::InvalidArgument, false, None);
        }
        if input.instance() != self.instance_id {
            return error_response(id, 0, StableErrorCode::DaemonRestarting, false, None);
        }
        // Never start a second owner or wait behind an uncertain operation.
        let mut dispatcher = match self.dispatcher.try_lock() {
            Ok(value) => value,
            Err(std::sync::TryLockError::WouldBlock) => {
                return error_response(id, 0, StableErrorCode::Busy, true, None);
            }
            Err(_) => {
                return error_response(id, 0, StableErrorCode::ManualRecoveryRequired, false, None);
            }
        };
        let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
            return error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None);
        };
        if input.revision() != owner.revision() {
            return error_response(id, owner.revision(), StableErrorCode::Conflict, false, None);
        }
        let result = if method == developer_current_restore::PAUSE_METHOD {
            owner.developer_current_pause(&input)
        } else if method == developer_current_restore::FIRST_RENAME_CUT_METHOD {
            owner.developer_current_first_rename_cut(&input)
        } else if method == developer_current_restore::TERMINAL_CUT_METHOD {
            owner.developer_current_terminal_cut(&input)
        } else if method == developer_current_restore::COMMITTED_COMPLETE_CUT_METHOD {
            owner.developer_current_committed_complete_cut(&input)
        } else if method == developer_current_restore::COMMITTED_TICKET_CUT_METHOD {
            owner.developer_current_committed_ticket_cut(&input)
        } else if method == developer_current_restore::COMMITTED_RETIREMENT_CUT_METHOD {
            owner.developer_current_committed_retirement_cut(&input)
        } else if method == developer_current_restore::BACKUP_METHOD {
            owner.developer_current_backup(&input)
        } else {
            owner.developer_current_restore(&input)
        };
        match result {
            Ok(()) => success_response(
                id,
                owner.revision(),
                if developer_current_restore::loss_cut_method(method) {
                    json!({"cutReachedStillFenced":true})
                } else if method == developer_current_restore::PAUSE_METHOD {
                    json!({"intentPaused":true})
                } else {
                    json!({"completed":true})
                },
            ),
            Err(error) => error_response(
                id,
                owner.revision(),
                developer_current_error_code(error),
                false,
                None,
            ),
        }
    }

    #[cfg(feature = "t4-manager-actor-service")]
    fn dispatch_developer_current_abort(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        if !product_scope::developer_operations_enabled() {
            return error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None);
        }
        let method = request["method"].as_str().unwrap_or("");
        let parsed = if method == developer_current_restore::ABORT_METHOD {
            developer_current_restore::AbortRequest::parse(&request["params"])
        } else {
            developer_current_restore::AbortRequest::parse_for_method(&request["params"], method)
        };
        let input = match parsed {
            Ok(input) => input,
            Err(()) => return error_response(id, 0, StableErrorCode::InvalidArgument, false, None),
        };
        if input.instance() != self.instance_id {
            return error_response(id, 0, StableErrorCode::DaemonRestarting, false, None);
        }
        let mut dispatcher = match self.dispatcher.try_lock() {
            Ok(value) => value,
            Err(std::sync::TryLockError::WouldBlock) => {
                return error_response(id, 0, StableErrorCode::Busy, true, None);
            }
            Err(_) => {
                return error_response(id, 0, StableErrorCode::ManualRecoveryRequired, false, None);
            }
        };
        let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
            return error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None);
        };
        if input.revision() != owner.revision() {
            return error_response(id, owner.revision(), StableErrorCode::Conflict, false, None);
        }
        let cut = method == developer_current_restore::ABORT_RETIREMENT_CUT_METHOD;
        let result = if cut {
            owner.developer_current_abort_retirement_cut(&input)
        } else {
            owner.developer_current_abort(&input)
        };
        match result {
            Ok(()) => success_response(
                id,
                owner.revision(),
                if cut {
                    json!({"cutReachedStillFenced":true})
                } else {
                    json!({"completed":true})
                },
            ),
            Err(error) => error_response(
                id,
                owner.revision(),
                developer_current_error_code(error),
                false,
                None,
            ),
        }
    }

    fn dispatch_admitted(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        if request["method"] == "plugin.action"
            && request["params"].get("targetOperationId").is_some()
        {
            return self.dispatch_addressed_stop(request);
        }
        #[cfg(feature = "developer-conditional-close")]
        if developer_connection_close::METHODS
            .contains(&request["method"].as_str().unwrap_or_default())
            || {
                #[cfg(feature = "product-image-witness")]
                {
                    developer_connection_close::SET_METHODS
                        .contains(&request["method"].as_str().unwrap_or_default())
                }
                #[cfg(not(feature = "product-image-witness"))]
                {
                    false
                }
            }
        {
            return self.dispatch_developer_close(request);
        }
        if request["method"] == "subscriptions.usage" {
            return self.dispatch_subscription_usage(request);
        }
        // Remote plugin actions must bypass the general owner-held mutation
        // path. Canonical preflight and completion retain replay/ownership;
        // HTTP runs only in the existing bounded detached fetch path.
        if request["method"] == "plugin.action"
            && let Ok(action) = plugin_action::parse(request)
            && matches!(
                action.canonical["method"].as_str(),
                Some("subscriptions.add" | "subscriptions.update" | "subscriptions.refresh")
            )
        {
            let mut response =
                self.dispatch_remote_subscription(&action.canonical, Some(&action.instance))?;
            if response["ok"] == true {
                let summary = response["result"].get("importSummary").cloned();
                response["result"] = json!({"schemaVersion":1,"instanceId":self.instance_id,"operationId":action.operation,"action":action.action,"applied":true});
                if let Some(summary) = summary {
                    response["result"]["importSummary"] = summary;
                }
            }
            omavless_control_protocol::validate_response(&response)?;
            return Ok(response);
        }
        if request["method"] == "runtime.ping" {
            return self.dispatch_ping(request);
        }
        if request["method"] == "routing.check" {
            return self.dispatch_route_check(request);
        }
        if request["method"] == "runtime.connection_test" {
            return self.dispatch_connection_test(request);
        }
        if diagnostic_read::METHODS.contains(&request["method"].as_str().unwrap_or("")) {
            return self.dispatch_diagnostics(request);
        }
        if batch_scheduler::METHODS.contains(&request["method"].as_str().unwrap_or_default()) {
            return self.batch_scheduler.dispatch(
                request,
                &self.instance_id,
                &self.dispatcher,
                &self.remote_fetches,
                &self.paths.directory,
            );
        }
        if matches!(
            request["method"].as_str(),
            Some("subscriptions.add" | "subscriptions.update" | "subscriptions.refresh")
        ) {
            return self.dispatch_remote_subscription(request, None);
        }
        let _auxiliary_guard = if valid_mutation_shape(request, &self.instance_id) {
            // Replay and stale rejection must happen under this same lock:
            // releasing it could evict a cached ID or advance the revision,
            // turning a non-effecting request into an undrained mutation.
            {
                let mut dispatcher = self.dispatcher.lock().map_err(|_| {
                    omavless_control_protocol::ProtocolError::new(StableErrorCode::InternalError)
                })?;
                if let RuntimeDispatcher::Native(owner) = &mut *dispatcher {
                    let action = plugin_action::parse(request).ok();
                    let canonical = action.as_ref().map_or(request, |value| &value.canonical);
                    if owner.mutation_operation_known(canonical)
                        || canonical["params"]["expectedRevision"]
                            .as_u64()
                            .is_some_and(|revision| revision != owner.revision())
                    {
                        return dispatch_native(
                            request,
                            &self.instance_id,
                            owner.as_mut(),
                            &self.connect_cancellation,
                        );
                    }
                }
            }
            match self.quiesce_auxiliary() {
                Ok(guard) => guard,
                Err(code) => {
                    return error_response(
                        request["id"].as_str().unwrap_or("invalid"),
                        0,
                        code,
                        code == StableErrorCode::Busy,
                        None,
                    );
                }
            }
        } else {
            None
        };
        let mut dispatcher = match self.dispatcher.lock() {
            Ok(dispatcher) => dispatcher,
            Err(_) => {
                return error_response(
                    request["id"].as_str().unwrap_or("invalid"),
                    0,
                    StableErrorCode::InternalError,
                    false,
                    None,
                );
            }
        };
        if request["method"] == "runtime.transitionBootstrap" {
            return self.dispatch_transition_bootstrap(request, &mut dispatcher);
        }
        match &mut *dispatcher {
            RuntimeDispatcher::ReadOnly => dispatch_read_only(request, &self.instance_id),
            RuntimeDispatcher::Native(owner) => dispatch_native(
                request,
                &self.instance_id,
                owner.as_mut(),
                &self.connect_cancellation,
            ),
        }
    }

    fn dispatch_addressed_stop(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        let action = match plugin_action::parse(request) {
            Ok(action) => action,
            Err(error) => return error_response(id, 0, error.stable_code(), false, None),
        };
        let revision = action.canonical["params"]["expectedRevision"]
            .as_u64()
            .unwrap_or(0);
        if action.instance != self.instance_id {
            return error_response(id, revision, StableErrorCode::DaemonRestarting, false, None);
        }
        let Some(target) = action.target_operation else {
            return error_response(id, revision, StableErrorCode::InvalidArgument, false, None);
        };
        if !self.connect_cancellation.request(&target, revision) {
            return error_response(id, revision, StableErrorCode::Conflict, false, None);
        }
        success_response(
            id,
            revision,
            json!({"schemaVersion":1,"instanceId":self.instance_id,
            "operationId":action.operation,"action":"disconnect","targetOperationId":target,"accepted":true}),
        )
    }

    fn dispatch_ping(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.dispatch_ping_with(request, tun_ping::collect)
    }

    fn dispatch_ping_with(
        &self,
        request: &Value,
        collect: impl FnOnce(&tun_ping::Binding, &str, std::time::Instant) -> Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        let deadline = std::time::Instant::now() + tun_ping::DEADLINE;
        let target = match tun_ping::host(request) {
            Ok(host) => host,
            Err(_) => return error_response(id, 0, StableErrorCode::InvalidArgument, false, None),
        };
        let Ok(_single) = self.ping_read.try_lock() else {
            return error_response(id, 0, StableErrorCode::Busy, true, None);
        };
        let Some(_permit) = self.remote_fetches.try_acquire() else {
            return error_response(id, 0, StableErrorCode::Busy, true, None);
        };
        let (revision, context) = {
            let Ok(mut dispatcher) = self.dispatcher.try_lock() else {
                return error_response(id, 0, StableErrorCode::Busy, true, None);
            };
            let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
                return dispatch_read_only(request, &self.instance_id);
            };
            let revision = owner.revision();
            match owner.ping_plan(request, deadline) {
                Ok(context) => (revision, context),
                Err(code) => {
                    return error_response(id, revision, code, code == StableErrorCode::Busy, None);
                }
            }
        };
        let mut result = collect(&context.binding, &target, deadline);
        let Ok(mut dispatcher) = self.dispatcher.try_lock() else {
            return error_response(id, revision, StableErrorCode::Busy, true, None);
        };
        let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
            return error_response(
                id,
                revision,
                StableErrorCode::CapabilityUnavailable,
                false,
                None,
            );
        };
        let current = owner.revision();
        if revision != current {
            return error_response(id, current, StableErrorCode::Conflict, true, None);
        }
        match owner.ping_plan(request, deadline) {
            Ok(now) if now == context => (),
            Err(code) => {
                return error_response(id, current, code, code == StableErrorCode::Busy, None);
            }
            _ => return error_response(id, current, StableErrorCode::Conflict, true, None),
        }
        if std::time::Instant::now() >= deadline {
            return error_response(id, current, StableErrorCode::CoreRejected, false, None);
        }
        result["instanceId"] = Value::String(self.instance_id.clone());
        success_response(id, current, result)
    }

    fn dispatch_route_check(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        let deadline = std::time::Instant::now() + route_probe::DEADLINE;
        let (revision, context) = {
            let mut dispatcher = match self.dispatcher.try_lock() {
                Ok(owner) => owner,
                Err(std::sync::TryLockError::WouldBlock) => {
                    return error_response(id, 0, StableErrorCode::Busy, true, None);
                }
                Err(_) => {
                    return error_response(id, 0, StableErrorCode::InternalError, false, None);
                }
            };
            let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
                return dispatch_read_only(request, &self.instance_id);
            };
            let revision = owner.revision();
            match owner.route_plan(request) {
                Ok(route_probe::Plan::Fast(value)) => return success_response(id, revision, value),
                Ok(route_probe::Plan::Live(context)) => (revision, context),
                Err(code) => {
                    return error_response(id, revision, code, code == StableErrorCode::Busy, None);
                }
            }
        };
        let Some(_permit) = self.remote_fetches.try_acquire() else {
            return error_response(id, revision, StableErrorCode::Busy, true, None);
        };
        let collected = route_probe::collect(&self.paths.directory, self.uid, &context, deadline);
        let mut dispatcher = match self.dispatcher.try_lock() {
            Ok(owner) => owner,
            Err(std::sync::TryLockError::WouldBlock) => {
                return error_response(id, revision, StableErrorCode::Busy, true, None);
            }
            Err(_) => {
                return error_response(id, revision, StableErrorCode::InternalError, false, None);
            }
        };
        let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
            return error_response(
                id,
                revision,
                StableErrorCode::CapabilityUnavailable,
                false,
                None,
            );
        };
        let current = owner.revision();
        if current != revision {
            return error_response(id, current, StableErrorCode::Conflict, true, None);
        }
        match owner.route_plan(request) {
            Ok(route_probe::Plan::Live(now)) if now == context => (),
            Err(code) => {
                return error_response(id, current, code, code == StableErrorCode::Busy, None);
            }
            _ => return error_response(id, current, StableErrorCode::Conflict, true, None),
        }
        if std::time::Instant::now() >= deadline {
            return error_response(id, current, StableErrorCode::CoreRejected, false, None);
        }
        match collected {
            Ok(value) => success_response(id, current, value),
            Err(code) => error_response(id, current, code, false, None),
        }
    }

    fn dispatch_connection_test(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        self.dispatch_connection_test_with(request, connection_test::collect)
    }

    fn dispatch_connection_test_with<F: FnOnce() -> Value>(
        &self,
        request: &Value,
        collect: F,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        if !empty_params(request) {
            return error_response(id, 0, StableErrorCode::InvalidArgument, false, None);
        }
        // A coherent private snapshot fences both sides of detached network I/O.
        // It is retained internally, never copied into the probe response.
        let mut read_request = request.clone();
        read_request["method"] = json!("ui.snapshot");
        let snapshot = {
            let Ok(mut dispatcher) = self.dispatcher.try_lock() else {
                return error_response(id, 0, StableErrorCode::Busy, true, None);
            };
            let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
                return dispatch_read_only(request, &self.instance_id);
            };
            let snapshot = owner.ui_snapshot(&read_request)?;
            if snapshot["ok"] != true {
                return Ok(snapshot);
            }
            if snapshot["result"]["desired"]["connected"] != true
                || snapshot["result"]["lastKnownActual"] != "connected"
            {
                return error_response(
                    id,
                    owner.revision(),
                    StableErrorCode::CapabilityUnavailable,
                    false,
                    None,
                );
            }
            snapshot
        };
        let revision = snapshot["revision"].as_u64().unwrap_or(0);
        let Some(_permit) = self.remote_fetches.try_acquire() else {
            return error_response(id, revision, StableErrorCode::Busy, true, None);
        };
        let result = collect();
        let Ok(mut dispatcher) = self.dispatcher.try_lock() else {
            return error_response(id, revision, StableErrorCode::Busy, true, None);
        };
        let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
            return error_response(
                id,
                revision,
                StableErrorCode::CapabilityUnavailable,
                false,
                None,
            );
        };
        let current = owner.ui_snapshot(&read_request)?;
        if current["ok"] != true {
            return Ok(current);
        }
        if current != snapshot {
            return error_response(id, owner.revision(), StableErrorCode::Conflict, true, None);
        }
        let mut result = result;
        result["instanceId"] = json!(self.instance_id);
        success_response(id, revision, result)
    }

    fn dispatch_diagnostics(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        if !empty_params(request) {
            return error_response(id, 0, StableErrorCode::InvalidArgument, false, None);
        }
        let (revision, private) = {
            let mut dispatcher = self.dispatcher.lock().map_err(|_| {
                omavless_control_protocol::ProtocolError::new(StableErrorCode::InternalError)
            })?;
            let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
                return dispatch_read_only(request, &self.instance_id);
            };
            let revision = owner.revision();
            match owner.diagnostic_snapshot() {
                Ok(private) => (revision, private),
                Err(code) => {
                    return error_response(id, revision, code, code == StableErrorCode::Busy, None);
                }
            }
        };
        // Share the existing four-work cap so reads + provider GETs cannot
        // consume all 16 client slots and starve status/urgent disconnect.
        let Some(_permit) = self.remote_fetches.try_acquire() else {
            return error_response(id, revision, StableErrorCode::Busy, true, None);
        };
        let started = std::time::Instant::now();
        let collected = diagnostic_read::collect(
            &self.paths.directory,
            self.uid,
            request["method"].as_str().unwrap_or(""),
            &private,
        );
        let mut dispatcher = self.dispatcher.lock().map_err(|_| {
            omavless_control_protocol::ProtocolError::new(StableErrorCode::InternalError)
        })?;
        let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
            return error_response(
                id,
                revision,
                StableErrorCode::CapabilityUnavailable,
                false,
                None,
            );
        };
        let current = owner.revision();
        if current != revision {
            return error_response(id, current, StableErrorCode::Conflict, true, None);
        }
        match owner.diagnostic_snapshot() {
            Err(code) => {
                return error_response(id, current, code, code == StableErrorCode::Busy, None);
            }
            Ok(current_private) if current_private != private => {
                return error_response(id, current, StableErrorCode::Conflict, true, None);
            }
            Ok(_) => (),
        }
        if started.elapsed() >= diagnostic_read::DEADLINE {
            return error_response(id, current, StableErrorCode::CoreRejected, false, None);
        }
        match collected {
            Ok(result) => success_response(id, current, result),
            Err(code) => error_response(id, current, code, false, None),
        }
    }

    fn dispatch_subscription_usage(
        &self,
        request: &Value,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        let deadline = std::time::Instant::now() + subscription_usage::DEADLINE;
        // Reuse the canonical exact subscription-ID parser and ownership/store
        // lease. This private URL-bearing response stays inside the dispatcher.
        let mut private_read = request.clone();
        private_read["method"] = json!("subscriptions.edit_input");
        let (snapshot, transport, revision) = {
            let Ok(mut dispatcher) = self.dispatcher.try_lock() else {
                return error_response(id, 0, StableErrorCode::Busy, true, None);
            };
            let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
                return dispatch_read_only(request, &self.instance_id);
            };
            let snapshot = owner.subscription_edit_input(&private_read)?;
            if snapshot["ok"] != true {
                return Ok(snapshot);
            }
            (snapshot, owner.usage_transport(), owner.revision())
        };
        let Some(url) = snapshot["result"]["url"].as_str() else {
            return error_response(id, revision, StableErrorCode::InternalError, false, None);
        };
        let Some(_permit) = self.remote_fetches.try_acquire() else {
            return error_response(id, revision, StableErrorCode::Busy, true, None);
        };
        let fetched =
            subscription_batch_work::BudgetedSubscriptionTransport::fetch_usage_with_budget(
                &transport,
                url,
                deadline.saturating_duration_since(std::time::Instant::now()),
            );
        // Never hold the owner/store lease during HTTP; both ownership and exact
        // selected URL are revalidated before any private claim reaches the UI.
        let Ok(mut dispatcher) = self.dispatcher.try_lock() else {
            return error_response(id, revision, StableErrorCode::Busy, true, None);
        };
        let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
            return error_response(
                id,
                revision,
                StableErrorCode::CapabilityUnavailable,
                false,
                None,
            );
        };
        let current = owner.revision();
        if current != revision {
            return error_response(id, current, StableErrorCode::Conflict, true, None);
        }
        let latest = owner.subscription_edit_input(&private_read)?;
        if latest["ok"] != true {
            return Ok(latest);
        }
        if latest != snapshot {
            return error_response(id, current, StableErrorCode::Conflict, true, None);
        }
        if std::time::Instant::now() >= deadline {
            return error_response(
                id,
                current,
                StableErrorCode::SubscriptionUnavailable,
                true,
                None,
            );
        }
        match fetched
            .map_err(|_| StableErrorCode::SubscriptionUnavailable)
            .and_then(|value| subscription_usage::projection(value, &self.instance_id))
        {
            Ok(result) => success_response(id, current, result),
            Err(code) => error_response(id, current, code, false, None),
        }
    }

    fn dispatch_remote_subscription(
        &self,
        request: &Value,
        expected_instance: Option<&str>,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        let preflight = {
            let mut dispatcher = match self.dispatcher.lock() {
                Ok(dispatcher) => dispatcher,
                Err(_) => {
                    return error_response(id, 0, StableErrorCode::InternalError, false, None);
                }
            };
            if expected_instance.is_some_and(|instance| instance != self.instance_id) {
                let revision = match &*dispatcher {
                    RuntimeDispatcher::ReadOnly => 0,
                    RuntimeDispatcher::Native(owner) => owner.revision(),
                };
                return error_response(
                    id,
                    revision,
                    StableErrorCode::DaemonRestarting,
                    false,
                    None,
                );
            }
            match &mut *dispatcher {
                RuntimeDispatcher::ReadOnly => {
                    return dispatch_read_only(request, &self.instance_id);
                }
                RuntimeDispatcher::Native(owner) => owner.preflight_remote_subscription(request)?,
            }
        };

        let (url, transport, revision, completion) = match preflight {
            NativeRemotePreflight::Fetch {
                url,
                transport,
                revision,
                completion,
            } => (url, transport, revision, completion),
            NativeRemotePreflight::Respond(response) => return Ok(response),
        };
        let Some(_remote_slot) = self.remote_fetches.try_acquire() else {
            return error_response(id, revision, StableErrorCode::Busy, true, None);
        };
        let fetched = subscription_transport::SubscriptionTransport::fetch(&transport, &url);

        {
            let mut dispatcher = self.dispatcher.lock().map_err(|_| {
                omavless_control_protocol::ProtocolError::new(StableErrorCode::InternalError)
            })?;
            if let RuntimeDispatcher::Native(owner) = &mut *dispatcher
                && (owner.mutation_operation_known(request)
                    || owner.revision() != revision
                    || fetched.is_err())
            {
                // Completing a replay, rejected snapshot, or failed fetch has
                // no host effects. Keep this decision and completion atomic.
                return owner.complete_remote_subscription(request, revision, completion, fetched);
            }
        }

        let _auxiliary_guard = match self.quiesce_auxiliary() {
            Ok(guard) => guard,
            Err(code) => {
                return error_response(id, revision, code, code == StableErrorCode::Busy, None);
            }
        };
        let mut dispatcher = match self.dispatcher.lock() {
            Ok(dispatcher) => dispatcher,
            Err(_) => {
                return error_response(id, 0, StableErrorCode::InternalError, false, None);
            }
        };
        match &mut *dispatcher {
            RuntimeDispatcher::ReadOnly => {
                error_response(id, 0, StableErrorCode::CapabilityUnavailable, false, None)
            }
            RuntimeDispatcher::Native(owner) => {
                owner.complete_remote_subscription(request, revision, completion, fetched)
            }
        }
    }

    // The slot is cloned under the owner mutex; cancellation and waiting are
    // strictly outside it. The returned guard spans the eventual mutation.
    fn quiesce_auxiliary(
        &self,
    ) -> std::result::Result<Option<auxiliary_core::QuiescentGuard>, StableErrorCode> {
        let slot = {
            let mut dispatcher = self
                .dispatcher
                .lock()
                .map_err(|_| StableErrorCode::InternalError)?;
            match &mut *dispatcher {
                RuntimeDispatcher::Native(owner) => owner.auxiliary_slot(),
                RuntimeDispatcher::ReadOnly => None,
            }
        };
        let result = slot
            .map(|slot| {
                slot.quiesce().map_err(|e| match e {
                    auxiliary_core::AuxiliaryError::Busy => StableErrorCode::Busy,
                    _ => StableErrorCode::ManualRecoveryRequired,
                })
            })
            .transpose();
        if matches!(result, Err(StableErrorCode::ManualRecoveryRequired))
            && let Ok(mut dispatcher) = self.dispatcher.lock()
            && let RuntimeDispatcher::Native(owner) = &mut *dispatcher
        {
            owner.auxiliary_failed();
        }
        result
    }

    fn dispatch_transition_bootstrap(
        &self,
        request: &Value,
        dispatcher: &mut RuntimeDispatcher,
    ) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
        let id = request["id"].as_str().unwrap_or("invalid");
        let Some(params) = request["params"].as_object() else {
            return error_response(id, 0, StableErrorCode::InvalidArgument, false, None);
        };
        if params.len() != 1 {
            return error_response(id, 0, StableErrorCode::InvalidArgument, false, None);
        }
        let Some(preparing_generation) = params.get("preparingGeneration").and_then(Value::as_u64)
        else {
            return error_response(id, 0, StableErrorCode::InvalidArgument, false, None);
        };

        if matches!(dispatcher, RuntimeDispatcher::ReadOnly) {
            let owner = match production_owner::ProductionNativeOwner::candidate_current(
                &self.paths,
                preparing_generation,
            ) {
                Ok(owner) => owner,
                Err(production_owner::ProductionOwnerError::Busy) => {
                    return error_response(id, 0, StableErrorCode::Busy, true, None);
                }
                Err(production_owner::ProductionOwnerError::OwnershipUnavailable) => {
                    return error_response(id, 0, StableErrorCode::Conflict, false, None);
                }
                Err(_) => {
                    return error_response(
                        id,
                        0,
                        StableErrorCode::ManualRecoveryRequired,
                        false,
                        None,
                    );
                }
            };
            let registered = RegisteredNativeOwner {
                owner,
                transport: SharedSubscriptionTransport(Arc::new(
                    subscription_transport::HttpsSubscriptionTransport::new(),
                )),
                record_ids: RecordIdGenerator::new(&self.instance_id),
                batch_initialized: false,
            };
            *dispatcher = RuntimeDispatcher::Native(Box::new(registered));
        }

        let RuntimeDispatcher::Native(owner) = dispatcher else {
            unreachable!("transition bootstrap installs a native candidate")
        };
        let Some((actual_preparing, rust_generation)) = owner.bootstrap_generations() else {
            return error_response(id, owner.revision(), StableErrorCode::Conflict, false, None);
        };
        if actual_preparing != preparing_generation {
            return error_response(id, owner.revision(), StableErrorCode::Conflict, false, None);
        }
        let runtime_ownership = owner.runtime_ownership();
        success_response(
            id,
            owner.revision(),
            json!({
                "instanceId": self.instance_id,
                "preparingGeneration": actual_preparing,
                "rustGeneration": rust_generation,
                "runtimeOwnership": runtime_ownership
            }),
        )
    }
}

impl Drop for RuntimeServer {
    fn drop(&mut self) {
        self.batch_scheduler.stop(&self.dispatcher);
        let _ = fs::remove_file(&self.paths.socket);
    }
}

fn empty_params(request: &Value) -> bool {
    request["params"]
        .as_object()
        .is_some_and(serde_json::Map::is_empty)
}

fn dispatch_read_only(
    request: &Value,
    instance_id: &str,
) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
    let revision = 0;
    let id = request["id"].as_str().unwrap_or("invalid");
    let method = request["method"].as_str().unwrap_or_default();
    let result = match method {
        "system.hello" => {
            let params = request["params"].as_object();
            let versions = params.and_then(|value| value.get("versions"));
            if params.is_none_or(|value| value.len() != 1) || versions.is_none() {
                return error_response(id, revision, StableErrorCode::InvalidArgument, false, None);
            }
            if let Err(error) = negotiate_version(versions.unwrap_or(&Value::Null)) {
                return error_response(
                    id,
                    revision,
                    error.code(),
                    false,
                    (error.code() == StableErrorCode::UnsupportedVersion)
                        .then(|| json!({"supported": [API_VERSION]})),
                );
            }
            json!({
                "instanceId": instance_id,
                "version": API_VERSION,
                "versions": [API_VERSION],
                "limits": {
                    "requestFrameBytes": MAX_REQUEST_FRAME_BYTES,
                    "responseFrameBytes": MAX_RESPONSE_FRAME_BYTES
                },
                "runtimeOwnership": false
            })
        }
        "status.get" if empty_params(request) => json!({
            "desired": "disconnected",
            "actual": "disconnected",
            "activeProfileId": "",
            "mode": "rule",
            "transition": null,
            "runtimeOwnership": false
        }),
        "capabilities.get" if empty_params(request) => json!({
            "runtimeOwnership": false,
            "mutations": false,
            "methods": READ_ONLY_METHODS
        }),
        "status.get" | "capabilities.get" => {
            return error_response(id, revision, StableErrorCode::InvalidArgument, false, None);
        }
        _ => return error_response(id, revision, StableErrorCode::UnknownMethod, false, None),
    };
    success_response(id, revision, result)
}

fn dispatch_native(
    request: &Value,
    instance_id: &str,
    owner: &mut dyn NativeRuntimeOwner,
    cancellation: &connect_cancellation::Slot,
) -> std::result::Result<Value, omavless_control_protocol::ProtocolError> {
    let id = request["id"].as_str().unwrap_or("invalid");
    let method = request["method"].as_str().unwrap_or_default();
    let revision = owner.revision();
    if method == "status.get" {
        if !empty_params(request) {
            return error_response(id, revision, StableErrorCode::InvalidArgument, false, None);
        }
        // Strict existing-state snapshot first: the ordinary ownership recheck
        // can bootstrap a missing marker directory. A read-only status must
        // refuse that invalid snapshot before any such preparation is reached.
        let status = match owner.status() {
            Ok(status) => status,
            Err(_) => {
                return error_response(id, revision, StableErrorCode::InternalError, false, None);
            }
        };
        return success_response(id, revision, status);
    }
    let runtime_ownership = owner.runtime_ownership();
    let result = match method {
        "system.hello" => {
            let params = request["params"].as_object();
            let versions = params.and_then(|value| value.get("versions"));
            if params.is_none_or(|value| value.len() != 1) || versions.is_none() {
                return error_response(id, revision, StableErrorCode::InvalidArgument, false, None);
            }
            if let Err(error) = negotiate_version(versions.unwrap_or(&Value::Null)) {
                return error_response(
                    id,
                    revision,
                    error.code(),
                    false,
                    (error.code() == StableErrorCode::UnsupportedVersion)
                        .then(|| json!({"supported": [API_VERSION]})),
                );
            }
            json!({
                "instanceId": instance_id,
                "version": API_VERSION,
                "versions": [API_VERSION],
                "limits": {
                    "requestFrameBytes": MAX_REQUEST_FRAME_BYTES,
                    "responseFrameBytes": MAX_RESPONSE_FRAME_BYTES
                },
                "runtimeOwnership": runtime_ownership
            })
        }
        "capabilities.get" if empty_params(request) => {
            #[cfg(feature = "developer-conditional-close")]
            let development_methods = match owner.close_registration() {
                lifecycle::CloseRegistration::Disabled => &[][..],
                lifecycle::CloseRegistration::Developer | lifecycle::CloseRegistration::Product => {
                    developer_connection_close::METHODS
                }
            };
            #[cfg(not(feature = "developer-conditional-close"))]
            let development_methods: &[&str] = &[];
            #[cfg(feature = "product-image-witness")]
            let set_methods = if owner.close_registration() == lifecycle::CloseRegistration::Product
            {
                developer_connection_close::SET_METHODS
            } else {
                &[]
            };
            #[cfg(not(feature = "product-image-witness"))]
            let set_methods: &[&str] = &[];
            #[cfg(feature = "t4-manager-actor-service")]
            let pair_methods = if runtime_ownership && owner.normal_private_pair_available() {
                private_pair_api::advertised_methods()
            } else {
                &[]
            };
            #[cfg(not(feature = "t4-manager-actor-service"))]
            let pair_methods: &[&str] = &[];
            let methods: Vec<_> = READ_ONLY_METHODS
                .iter()
                .chain(
                    runtime_ownership
                        .then_some(NATIVE_READ_METHODS)
                        .into_iter()
                        .flatten(),
                )
                .chain(
                    runtime_ownership
                        .then_some(NATIVE_MUTATION_METHODS)
                        .into_iter()
                        .flatten(),
                )
                .chain(
                    runtime_ownership
                        .then_some(batch_scheduler::METHODS)
                        .into_iter()
                        .flatten(),
                )
                .chain(
                    runtime_ownership
                        .then_some(development_methods)
                        .into_iter()
                        .flatten(),
                )
                .chain(
                    runtime_ownership
                        .then_some(set_methods)
                        .into_iter()
                        .flatten(),
                )
                .chain(pair_methods)
                .copied()
                .filter(|method| *method != "startup.configure" || owner.startup_available())
                .collect();
            let result = json!({
                "runtimeOwnership": runtime_ownership,
                "mutations": runtime_ownership,
                "methods": methods
            });
            #[cfg(feature = "product-image-witness")]
            let result = {
                let mut result = result;
                if owner.close_registration() == lifecycle::CloseRegistration::Product {
                    result["connectionCloseView"] = json!("inert-preview-v1");
                }
                result
            };
            result
        }
        "status.get" | "capabilities.get" => {
            return error_response(id, revision, StableErrorCode::InvalidArgument, false, None);
        }
        "profiles.list" if runtime_ownership && empty_params(request) => match owner.profiles() {
            Ok(profiles) => profiles,
            Err(_) => {
                return error_response(id, revision, StableErrorCode::InternalError, false, None);
            }
        },
        "subscriptions.list" if runtime_ownership && empty_params(request) => {
            match owner.subscriptions() {
                Ok(subscriptions) => subscriptions,
                Err(_) => {
                    return error_response(
                        id,
                        revision,
                        StableErrorCode::InternalError,
                        false,
                        None,
                    );
                }
            }
        }
        "subscriptions.edit_input" if runtime_ownership => {
            return owner.subscription_edit_input(request);
        }
        "imports.classify" if runtime_ownership => return owner.import_preview(request),
        "routing.custom_rules.list" if runtime_ownership => return owner.custom_rules(request),
        "diagnostics.export" if runtime_ownership => return owner.support_report(request),
        "ui.snapshot"
        | "runtime.observation"
        | "runtime.traffic"
        | "runtime.connections"
        | "runtime.connection_overview"
        | "runtime.connection_rows"
        | "runtime.connection_details"
        | "diagnostics.setup"
            if runtime_ownership =>
        {
            let mut response = if method == "ui.snapshot" {
                owner.ui_snapshot(request)?
            } else if method == "runtime.traffic" {
                owner.traffic(request)?
            } else if method == "runtime.connections" {
                owner.connections(request)?
            } else if method == "runtime.connection_overview" {
                owner.connection_overview(request)?
            } else if method == "runtime.connection_rows" {
                owner.connection_rows(request)?
            } else if method == "runtime.connection_details" {
                owner.connection_details(request)?
            } else {
                owner.runtime_observation(request)?
            };
            if response["ok"] == true {
                response["result"]["instanceId"] = json!(instance_id);
            }
            omavless_control_protocol::validate_response(&response)?;
            return Ok(response);
        }
        "routing.check" if runtime_ownership => return owner.check_route(request),
        "profiles.export" if runtime_ownership => return owner.profile_export(request),
        "profiles.edit_input" if runtime_ownership => return owner.profile_edit_input(request),
        "profiles.details" if runtime_ownership => return owner.profile_details(request),
        _ if NATIVE_READ_METHODS.contains(&method) && !runtime_ownership => {
            return error_response(
                id,
                revision,
                StableErrorCode::CapabilityUnavailable,
                false,
                None,
            );
        }
        _ if NATIVE_READ_METHODS.contains(&method) => {
            return error_response(id, revision, StableErrorCode::InvalidArgument, false, None);
        }
        "plugin.action" => {
            let action = match plugin_action::parse(request) {
                Ok(action) => action,
                Err(error) => {
                    return error_response(
                        id,
                        revision,
                        error.stable_code(),
                        false,
                        error.details(),
                    );
                }
            };
            if action.instance != instance_id {
                return error_response(
                    id,
                    revision,
                    StableErrorCode::DaemonRestarting,
                    false,
                    None,
                );
            }
            if !runtime_ownership {
                return error_response(
                    id,
                    revision,
                    StableErrorCode::CapabilityUnavailable,
                    false,
                    None,
                );
            }
            let mut response = owner.mutate(&action.canonical, cancellation)?;
            if response["ok"] == true {
                let summary = response["result"].get("importSummary").cloned();
                let stop_graceful = response["result"]
                    .get("stopGraceful")
                    .and_then(Value::as_bool);
                response["result"] = json!({"schemaVersion":1, "instanceId":instance_id,
                    "operationId":action.operation, "action":action.action, "applied":true});
                if let Some(summary) = summary {
                    response["result"]["importSummary"] = summary;
                }
                if let Some(graceful) = stop_graceful {
                    response["result"]["stopGraceful"] = Value::Bool(graceful);
                }
            }
            omavless_control_protocol::validate_response(&response)?;
            return Ok(response);
        }
        _ if NATIVE_MUTATION_METHODS.contains(&method) => {
            return owner.mutate(request, cancellation);
        }
        _ => return error_response(id, revision, StableErrorCode::UnknownMethod, false, None),
    };
    success_response(id, revision, result)
}

pub fn call(paths: &RuntimePaths, method: &str, params: Value) -> Result<Value> {
    call_with_timeout(paths, method, params, IO_TIMEOUT)
}

#[must_use]
pub fn is_semantic_lifecycle_method(method: &str) -> bool {
    matches!(
        method,
        "connection.connect" | "connection.disconnect" | "routing.set_mode"
    )
}

fn semantic_lifecycle_timeout(method: &str) -> Option<Duration> {
    is_semantic_lifecycle_method(method).then_some(Duration::from_secs(120))
}

/// Semantic CLI lifecycle commands can wait for the bounded host transition.
/// A lost reply is still an unknown outcome, never permission to retry blindly.
pub fn call_semantic_lifecycle(paths: &RuntimePaths, method: &str, params: Value) -> Result<Value> {
    let timeout = semantic_lifecycle_timeout(method).ok_or(RuntimeError::Protocol)?;
    call_with_timeout(paths, method, params, timeout)
}

/// Fixed frontend mutation client wait. Transport failure may occur after apply:
/// callers must retain the same instance, revision and operation, never retry
/// with a newly generated operation ID.
pub fn call_plugin_action(paths: &RuntimePaths, params: Value) -> Result<Value> {
    let request = make_request("plugin-client", "plugin.action", params.clone())
        .map_err(|_| RuntimeError::Protocol)?;
    let action = plugin_action::parse(&request).map_err(|_| RuntimeError::Protocol)?;
    let timeout = if action.target_operation.is_some() {
        IO_TIMEOUT
    } else {
        Duration::from_secs(120)
    };
    call_with_timeout(paths, "plugin.action", params, timeout)
}

enum ResponseDelivery {
    Read,
    #[cfg(feature = "product-image-witness")]
    Discard(Arc<selected_set_reply_loss::CutProgress>),
}

fn call_with_timeout(
    paths: &RuntimePaths,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value> {
    call_with_delivery(paths, method, params, timeout, ResponseDelivery::Read)
}

fn call_with_delivery(
    paths: &RuntimePaths,
    method: &str,
    params: Value,
    timeout: Duration,
    delivery: ResponseDelivery,
) -> Result<Value> {
    let uid = Uid::current().as_raw();
    validate_client_directory(&paths.directory, uid)?;
    let socket =
        fs::symlink_metadata(&paths.socket).map_err(|_| RuntimeError::SocketUnavailable)?;
    if !socket.file_type().is_socket() || socket.uid() != uid || socket.mode() & 0o7777 != 0o600 {
        return Err(RuntimeError::PermissionDenied);
    }
    let stream = UnixStream::connect(&paths.socket).map_err(|_| RuntimeError::SocketUnavailable)?;
    call_stream_with_delivery(stream, uid, method, params, timeout, delivery)
}

fn validate_client_directory(path: &Path, uid: u32) -> Result<()> {
    // A stopped runtime may have no RuntimeDirectory (notably after reboot).
    // Absence is availability, not proof of unsafe permissions. Do not create
    // the directory or relax any check for an entry that actually exists.
    let directory = fs::symlink_metadata(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            RuntimeError::SocketUnavailable
        } else {
            RuntimeError::UnsafeRuntimeDirectory
        }
    })?;
    if !directory.is_dir() || directory.uid() != uid || directory.mode() & 0o7777 != 0o700 {
        return Err(RuntimeError::UnsafeRuntimeDirectory);
    }
    Ok(())
}

#[cfg(test)]
fn call_stream(stream: UnixStream, uid: u32, method: &str, params: Value) -> Result<Value> {
    call_stream_with_timeout(stream, uid, method, params, IO_TIMEOUT)
}

fn call_stream_with_timeout(
    stream: UnixStream,
    uid: u32,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value> {
    call_stream_with_delivery(stream, uid, method, params, timeout, ResponseDelivery::Read)
}

fn call_stream_with_delivery(
    mut stream: UnixStream,
    uid: u32,
    method: &str,
    params: Value,
    timeout: Duration,
    delivery: ResponseDelivery,
) -> Result<Value> {
    let response_end = std::time::Instant::now() + timeout;
    // Authenticate the connected peer, not just the path checked before
    // connect. In particular, no private editor/subscription input is written
    // before this check. Metadata checks alone cannot close replacement races.
    let credentials =
        getsockopt(&stream, PeerCredentials).map_err(|_| RuntimeError::PermissionDenied)?;
    if credentials.uid() != uid {
        return Err(RuntimeError::PermissionDenied);
    }
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|_| RuntimeError::Io)?;
    stream
        .set_write_timeout(Some(timeout.min(IO_TIMEOUT)))
        .map_err(|_| RuntimeError::Io)?;
    let id = format!("cli-{}", std::process::id());
    let request = make_request(&id, method, params).map_err(|_| RuntimeError::Protocol)?;
    let frame = encode_request(&request).map_err(|_| RuntimeError::Protocol)?;
    #[cfg(feature = "t4-manager-actor-service")]
    let frame = zeroize::Zeroizing::new(frame);
    #[cfg(feature = "t4-manager-actor-service")]
    {
        let mut request = request;
        developer_current_restore::wipe_request(&mut request);
    }
    if write_client_request(&mut stream, &frame, &delivery, response_end, |stream| {
        stream.shutdown(std::net::Shutdown::Write)
    })? {
        // The exact opt-in client cut deliberately observes no response bytes.
        // Dropping this original stream is not a cancellation or resend.
        drop(stream);
        #[cfg(feature = "product-image-witness")]
        if let ResponseDelivery::Discard(progress) = &delivery {
            progress.discarded();
        }
        return Err(RuntimeError::Io);
    }
    // A total response deadline, not a fresh timeout for each incoming byte.
    struct DeadlineReader<'a> {
        stream: &'a mut UnixStream,
        end: std::time::Instant,
    }
    impl io::Read for DeadlineReader<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let remaining = self
                .end
                .checked_duration_since(std::time::Instant::now())
                .filter(|duration| !duration.is_zero())
                .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))?;
            self.stream.set_read_timeout(Some(remaining))?;
            io::Read::read(self.stream, buffer)
        }
    }
    let mut reader = DeadlineReader {
        stream: &mut stream,
        end: response_end,
    };
    let response = read_unary_frame(&mut reader, FrameKind::Response)
        .and_then(|frame| decode_response(&frame))
        .map_err(|_| RuntimeError::Protocol)?;
    if response["id"].as_str() != Some(id.as_str()) {
        return Err(RuntimeError::Protocol);
    }
    Ok(response)
}
/// Shared complete-frame/write-half boundary. Tests inject only the I/O leaf;
/// production always supplies its original authenticated UnixStream.
fn write_client_request<W: io::Write>(
    stream: &mut W,
    frame: &[u8],
    delivery: &ResponseDelivery,
    response_end: std::time::Instant,
    shutdown_write: impl FnOnce(&mut W) -> io::Result<()>,
) -> Result<bool> {
    #[cfg(not(feature = "product-image-witness"))]
    let _ = response_end;
    write_unary_frame(stream, frame, FrameKind::Request).map_err(|_| RuntimeError::Io)?;
    #[cfg(feature = "product-image-witness")]
    if let ResponseDelivery::Discard(progress) = delivery {
        progress.written();
    }
    shutdown_write(stream).map_err(|_| RuntimeError::Io)?;
    match delivery {
        ResponseDelivery::Read => Ok(false),
        #[cfg(feature = "product-image-witness")]
        ResponseDelivery::Discard(_) => {
            if std::time::Instant::now() >= response_end {
                return Err(RuntimeError::Io);
            }
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "product-image-witness")]
    #[test]
    fn selected_set_reply_loss_starts_without_an_attempt_or_private_diagnostics() {
        let (_cut, report) = selected_set_reply_loss::FirstConfirmReplyLoss::arm();
        assert_eq!(
            report.diagnostic(),
            "omavless.reply-loss.v1 stage=not_attempted full_request_written=false"
        );
    }

    use crate::cutover::{CutoverPaths, OwnershipPhase};
    use crate::desired::{
        DesiredPaths, DesiredState, OwnedObservation, RoutingMode, write_desired,
    };
    use crate::lifecycle::HostStepError;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::thread;

    const PROFILE_ID: &str = "00000000-0000-4000-8000-000000000001";
    const SUBSCRIPTION_ID: &str = "10000000-0000-4000-8000-000000000001";

    struct FakeHost {
        startup_ready: Arc<AtomicBool>,
        #[cfg(feature = "product-image-witness")]
        close_registration: lifecycle::CloseRegistration,
        auxiliary: Option<Arc<auxiliary_core::AuxiliarySlot>>,
        probe_paths: Option<(PathBuf, PathBuf)>,
        observation: OwnedObservation,
        calls: Arc<AtomicUsize>,
        lifecycle_effects: Arc<AtomicUsize>,
        route_config: Option<std::path::PathBuf>,
        fresh_calls: Arc<AtomicUsize>,
        fresh_result: std::result::Result<lifecycle::NativeLocalObservation, HostStepError>,
        on_fresh: Option<Box<dyn FnMut() + Send>>,
        on_start: Option<Box<dyn FnMut() -> std::result::Result<(), HostStepError> + Send>>,
        on_commit: Option<Box<dyn FnMut() -> std::result::Result<(), HostStepError> + Send>>,
        connection_details_payload: Option<Value>,
        statistics_off: Option<native_host::StatsOffContext>,
        stop_outcome: Option<core::StopOutcome>,
        stop_cleanup_unverified: Arc<AtomicBool>,
        stop_cleanup_pending: bool,
    }

    struct BlockingTransport {
        started: std::sync::mpsc::SyncSender<()>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl subscription_transport::SubscriptionTransport for BlockingTransport {
        fn fetch(
            &self,
            _url: &str,
        ) -> std::result::Result<
            omavless_domain::subscription_feed::PrivateSubscriptionBody,
            subscription_transport::SubscriptionTransportError,
        > {
            self.started
                .send(())
                .map_err(|_| subscription_transport::SubscriptionTransportError::Unavailable)?;
            self.release
                .lock()
                .map_err(|_| subscription_transport::SubscriptionTransportError::Unavailable)?
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| subscription_transport::SubscriptionTransportError::Timeout)?;
            omavless_domain::subscription_feed::PrivateSubscriptionBody::from_bytes(
                b"vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?security=none&type=tcp#Managed".to_vec(),
            )
            .map_err(|_| subscription_transport::SubscriptionTransportError::Unavailable)
        }
    }

    impl subscription_batch_work::BudgetedSubscriptionTransport for BlockingTransport {
        fn fetch_with_budget(
            &self,
            url: &str,
            _budget: Duration,
        ) -> std::result::Result<
            omavless_domain::subscription_feed::PrivateSubscriptionBody,
            subscription_transport::SubscriptionTransportError,
        > {
            subscription_transport::SubscriptionTransport::fetch(self, url)
        }
    }

    impl lifecycle::LifecycleHost for FakeHost {
        fn startup_configuration_available(&self) -> bool {
            self.startup_ready.load(Ordering::Acquire)
        }
        #[cfg(feature = "product-image-witness")]
        fn close_registration(&self) -> lifecycle::CloseRegistration {
            self.close_registration
        }
        fn probe_paths(&self) -> Option<(PathBuf, PathBuf)> {
            self.probe_paths.clone()
        }
        fn auxiliary_slot(&self) -> Option<Arc<auxiliary_core::AuxiliarySlot>> {
            self.auxiliary.clone()
        }
        fn ping_binding(
            &mut self,
            desired: &DesiredState,
            _deadline: std::time::Instant,
        ) -> std::result::Result<tun_ping::Binding, HostStepError> {
            static SLOT: std::sync::OnceLock<Arc<tun_ping::PingSlot>> = std::sync::OnceLock::new();
            let slot = Arc::clone(SLOT.get_or_init(Arc::default));
            Ok(tun_ping::Binding {
                device: "tun-test".into(),
                identity: desired.generation.to_string(),
                epoch: slot.epoch().unwrap(),
                slot,
            })
        }
        fn statistics_off_context(&self) -> Option<native_host::StatsOffContext> {
            self.statistics_off
                .clone()
                .filter(|_| self.statistics_off_current())
        }
        fn statistics_off_current(&self) -> bool {
            self.statistics_off.is_some()
                && !self.observation.service_active
                && self.observation.core_count == 0
                && self.observation.tun_count == 0
        }
        fn traffic_counters(
            &mut self,
            desired: &DesiredState,
        ) -> std::result::Result<traffic::TrafficCounters, HostStepError> {
            self.fresh_observation(desired)?;
            Ok(traffic::TrafficCounters {
                identity: "a".repeat(64),
                rx_bytes: 123,
                tx_bytes: 456,
                sampled_at_ms: 1000,
            })
        }
        fn active_connection_count(
            &mut self,
            desired: &DesiredState,
        ) -> std::result::Result<u32, HostStepError> {
            self.fresh_observation(desired)?;
            Ok(3)
        }
        fn active_connection_overview(
            &mut self,
            desired: &DesiredState,
        ) -> std::result::Result<connection_overview::ConnectionOverview, HostStepError> {
            self.fresh_observation(desired)?;
            Ok(connection_overview::ConnectionOverview {
                total: 3,
                tcp: 2,
                udp: 1,
                other_network: 0,
                direct: 1,
                blocked: 0,
                vpn: 2,
                unclassified: 0,
            })
        }
        fn active_connection_rows(
            &mut self,
            desired: &DesiredState,
        ) -> std::result::Result<connection_rows::ConnectionRows, HostStepError> {
            self.fresh_observation(desired)?;
            connection_rows::extract(&json!({"connections":[
                {"id":"private-id","metadata":{"host":"example.invalid","destinationIP":"203.0.113.8","destinationPort":443,"network":"tcp","process":"/private/app"},"chains":["private-node","PROXY"]}
            ]})).ok_or(HostStepError::Observation)
        }
        fn active_connection_details(
            &mut self,
            desired: &DesiredState,
        ) -> std::result::Result<connection_rows::ConnectionDetails, HostStepError> {
            self.fresh_observation(desired)?;
            connection_rows::extract_details(self.connection_details_payload.as_ref().unwrap_or(&json!({"connections":[
                {"id":"private-id","metadata":{"host":"example.invalid","destinationIP":"203.0.113.8","destinationPort":443,"network":"tcp","process":"fixture-browser","processPath":"/private/app","sourceIP":"192.0.2.1"},"chains":["private-node","PROXY"]}
            ]}))).ok_or(HostStepError::Observation)
        }
        fn fresh_observation(
            &mut self,
            _desired: &DesiredState,
        ) -> std::result::Result<lifecycle::NativeLocalObservation, HostStepError> {
            self.fresh_calls.fetch_add(1, Ordering::Relaxed);
            if let Some(hook) = self.on_fresh.as_mut() {
                hook();
            }
            self.fresh_result
        }
        fn route_core_identity(&mut self) -> Option<(u32, [u8; 32])> {
            use sha2::{Digest, Sha256};
            Some((
                std::process::id(),
                Sha256::digest(fs::read(self.route_config.as_ref()?).ok()?).into(),
            ))
        }
        fn observe(
            &mut self,
            _desired: &DesiredState,
        ) -> std::result::Result<OwnedObservation, HostStepError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if self.stop_cleanup_pending {
                return Err(HostStepError::Observation);
            }
            Ok(self.observation)
        }

        fn prepare(&mut self, _desired: &DesiredState) -> std::result::Result<(), HostStepError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.lifecycle_effects.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn start_prepared(&mut self) -> std::result::Result<(), HostStepError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.lifecycle_effects.fetch_add(1, Ordering::Relaxed);
            if let Some(hook) = self.on_start.as_mut() {
                hook()?;
            }
            self.observation = OwnedObservation {
                service_active: true,
                controller_ready: true,
                core_count: 1,
                tun_count: 1,
                active_profile_matches: true,
            };
            Ok(())
        }

        fn commit_prepared(&mut self) -> std::result::Result<(), HostStepError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.lifecycle_effects.fetch_add(1, Ordering::Relaxed);
            if let Some(hook) = self.on_commit.as_mut() {
                hook()?;
            }
            Ok(())
        }

        fn stop_owned(&mut self) -> std::result::Result<(), HostStepError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.lifecycle_effects.fetch_add(1, Ordering::Relaxed);
            self.observation = OwnedObservation {
                service_active: false,
                controller_ready: false,
                core_count: 0,
                tun_count: 0,
                active_profile_matches: false,
            };
            if self.stop_cleanup_unverified.load(Ordering::Acquire) {
                self.stop_cleanup_pending = true;
                return Err(HostStepError::Stop);
            }
            self.stop_cleanup_pending = false;
            Ok(())
        }

        fn last_owned_stop(&self) -> Option<core::StopOutcome> {
            self.stop_outcome
        }

        fn discard_prepared(&mut self) -> std::result::Result<(), HostStepError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.lifecycle_effects.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    fn temporary_base(_label: &str) -> PathBuf {
        // These fixtures bind actual runtime/controller sockets, including
        // nested runtime/omavless paths. A short basename cannot compensate
        // for a long TMPDIR; retain the existing private HOME parent policy.
        crate::test_temp::directory_under(
            &crate::test_temp::home_parent().unwrap(),
            "runtime-socket",
        )
        .unwrap()
    }

    #[test]
    fn native_client_correlates_success_and_error_replies() {
        for success in [true, false] {
            for matching in [true, false] {
                let (client, mut peer) = UnixStream::pair().unwrap();
                let worker = thread::spawn(move || {
                    let request = read_unary_frame(&mut peer, FrameKind::Request)
                        .and_then(|frame| decode_request(&frame))
                        .unwrap();
                    let id = if matching {
                        request["id"].as_str().unwrap()
                    } else {
                        "unrelated-private-value"
                    };
                    let response = if success {
                        success_response(id, 0, json!({"accepted": true})).unwrap()
                    } else {
                        error_response(id, 0, StableErrorCode::Busy, true, None).unwrap()
                    };
                    let frame = encode_response(&response).unwrap();
                    write_unary_frame(&mut peer, &frame, FrameKind::Response).unwrap();
                    peer.shutdown(std::net::Shutdown::Write).unwrap();
                });
                let result = call_stream(client, Uid::current().as_raw(), "status.get", json!({}));
                worker.join().unwrap();
                if matching {
                    assert_eq!(result.unwrap()["ok"], success);
                } else {
                    assert_eq!(result, Err(RuntimeError::Protocol));
                    assert!(!RuntimeError::Protocol.to_string().contains("private-value"));
                }
            }
        }
    }

    #[test]
    fn native_client_rejects_wrong_peer_before_sending_private_input() {
        use std::io::Read;
        let (client, mut peer) = UnixStream::pair().unwrap();
        let other_uid = Uid::current().as_raw().wrapping_add(1);
        assert_eq!(
            call_stream(
                client,
                other_uid,
                "subscriptions.add",
                json!({"name": "private-name", "url": "https://private.invalid/secret"})
            ),
            Err(RuntimeError::PermissionDenied)
        );
        // The client closes on rejection; the peer sees EOF without any bytes.
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).unwrap();
        assert!(bytes.is_empty());
    }

    #[test]
    fn native_client_absent_endpoint_is_unavailable_without_creating_state() {
        let base = temporary_base("client-absent");
        let paths = RuntimePaths::below(&base);
        let private = json!({"name":"private-name", "url":"https://private.invalid/secret"});
        assert_eq!(
            call(&paths, "subscriptions.add", private.clone()),
            Err(RuntimeError::SocketUnavailable)
        );
        assert!(!paths.directory.exists());
        prepare_runtime_directory(&paths.directory, Uid::current().as_raw()).unwrap();
        assert_eq!(
            call(&paths, "subscriptions.add", private.clone()),
            Err(RuntimeError::SocketUnavailable)
        );
        assert_eq!(fs::read_dir(&paths.directory).unwrap().count(), 0);
        // A safe socket inode without a listener is also unavailable, not unsafe.
        let listener = UnixListener::bind(&paths.socket).unwrap();
        fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
        drop(listener);
        assert_eq!(
            call(&paths, "subscriptions.add", private),
            Err(RuntimeError::SocketUnavailable)
        );
        assert!(!paths.owner_lock.exists());
        assert_eq!(fs::read_dir(&paths.directory).unwrap().count(), 1);
        for error in [
            RuntimeError::SocketUnavailable,
            RuntimeError::UnsafeRuntimeDirectory,
        ] {
            for sentinel in ["private-name", "private.invalid", "secret"] {
                assert!(!error.to_string().contains(sentinel));
            }
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn native_client_unsafe_directory_still_refuses_before_connecting() {
        use std::os::unix::fs::symlink;
        let base = temporary_base("client-unsafe-directory");
        let paths = RuntimePaths::below(&base);
        let uid = Uid::current().as_raw();
        prepare_runtime_directory(&paths.directory, uid).unwrap();
        let listener = UnixListener::bind(&paths.socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
        let private = json!({"url":"https://private.invalid/secret"});
        assert_eq!(
            validate_client_directory(&paths.directory, uid.wrapping_add(1)),
            Err(RuntimeError::UnsafeRuntimeDirectory)
        );
        for mode in [0o750, 0o777, 0o1700] {
            fs::set_permissions(&paths.directory, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(
                call(&paths, "subscriptions.add", private.clone()),
                Err(RuntimeError::UnsafeRuntimeDirectory)
            );
        }
        fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
        let actual = base.join("actual");
        fs::rename(&paths.directory, &actual).unwrap();
        symlink(&actual, &paths.directory).unwrap();
        assert_eq!(
            call(&paths, "subscriptions.add", private.clone()),
            Err(RuntimeError::UnsafeRuntimeDirectory)
        );
        fs::remove_file(&paths.directory).unwrap();
        symlink(base.join("absent"), &paths.directory).unwrap();
        assert_eq!(
            call(&paths, "subscriptions.add", private.clone()),
            Err(RuntimeError::UnsafeRuntimeDirectory)
        );
        fs::remove_file(&paths.directory).unwrap();
        fs::write(&paths.directory, b"not a directory").unwrap();
        assert_eq!(
            call(&paths, "subscriptions.add", private),
            Err(RuntimeError::UnsafeRuntimeDirectory)
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn native_client_rejects_unsafe_endpoint_without_connecting() {
        use std::os::unix::fs::symlink;
        let base = temporary_base("client-endpoint");
        let paths = RuntimePaths::below(&base);
        prepare_runtime_directory(&paths.directory, Uid::current().as_raw()).unwrap();
        let listener = UnixListener::bind(&paths.socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o660)).unwrap();
        assert_eq!(
            call(&paths, "status.get", json!({})),
            Err(RuntimeError::PermissionDenied)
        );
        fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o750)).unwrap();
        assert_eq!(
            call(&paths, "status.get", json!({})),
            Err(RuntimeError::UnsafeRuntimeDirectory)
        );
        fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
        let actual = paths.directory.join("actual.sock");
        fs::rename(&paths.socket, &actual).unwrap();
        symlink(&actual, &paths.socket).unwrap();
        assert_eq!(
            call(&paths, "status.get", json!({})),
            Err(RuntimeError::PermissionDenied)
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        fs::remove_file(&paths.socket).unwrap();
        fs::write(&paths.socket, b"not a socket").unwrap();
        assert_eq!(
            call(&paths, "status.get", json!({})),
            Err(RuntimeError::PermissionDenied)
        );
        fs::remove_dir_all(base).unwrap();
    }

    fn write_marker(paths: &CutoverPaths, phase: OwnershipPhase, generation: u64) {
        let marker = json!({
            "schemaVersion": 1,
            "generation": generation,
            "phase": phase.as_str(),
        });
        fs::write(
            &paths.ownership_marker,
            serde_json::to_vec(&marker).unwrap(),
        )
        .unwrap();
        fs::set_permissions(&paths.ownership_marker, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn owner_fixture(
        base: &Path,
        phase: OwnershipPhase,
    ) -> (
        production_owner::ProductionNativeOwner<FakeHost>,
        CutoverPaths,
        Arc<AtomicUsize>,
    ) {
        owner_fixture_with_route(base, phase, false)
    }

    fn owner_fixture_with_route(
        base: &Path,
        phase: OwnershipPhase,
        route: bool,
    ) -> (
        production_owner::ProductionNativeOwner<FakeHost>,
        CutoverPaths,
        Arc<AtomicUsize>,
    ) {
        let runtime = base.join("runtime");
        let state = base.join("state");
        let config = base.join("config");
        for path in [&runtime, &state, &config] {
            fs::create_dir(path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let uid = fs::metadata(base).unwrap().uid();
        let desired = DesiredPaths::below(&state);
        write_desired(&desired, uid, &DesiredState::default()).unwrap();
        let cutover = CutoverPaths::below(&runtime, &state, uid);
        write_marker(&cutover, phase, 1);
        let store_path = config.join("profiles.json");
        let store = json!({
            "version": 3,
            "activeId": "",
            "lastId": "",
            "profiles": [{
                "id": PROFILE_ID,
                "name": "Example",
                "uri": "vless://11111111-1111-4111-8111-111111111111@192.0.2.1:443?security=none&type=tcp#Example",
                "protocol": "vless",
                "favorite": false
            }],
            "subscriptions": [{
                "id": "10000000-0000-4000-8000-000000000001",
                "name": "Example source",
                "url": "https://private.example/subscription-token",
                "updatedAt": 7
            }],
            "routingPreset": "custom",
            "customRules": [],
            "rulesUpdatedAt": 0,
            "startupConfigured": true,
            "startup": {"enabled": false, "target": "last", "profileId": "", "mode": "rule"},
            "onboardingComplete": true
        });
        fs::write(&store_path, serde_json::to_vec(&store).unwrap()).unwrap();
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o600)).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let host = FakeHost {
            startup_ready: Arc::default(),
            #[cfg(feature = "product-image-witness")]
            close_registration: lifecycle::CloseRegistration::Disabled,
            auxiliary: None,
            probe_paths: None,
            lifecycle_effects: Arc::new(AtomicUsize::new(0)),
            fresh_calls: Arc::new(AtomicUsize::new(0)),
            fresh_result: Err(HostStepError::Observation),
            connection_details_payload: None,
            statistics_off: None,
            stop_outcome: None,
            stop_cleanup_unverified: Arc::default(),
            stop_cleanup_pending: false,
            on_fresh: None,
            on_start: None,
            on_commit: None,
            route_config: if route {
                let path = config.join("route.yaml");
                fs::write(&path, b"synthetic-config").unwrap();
                Some(path)
            } else {
                None
            },
            observation: OwnedObservation {
                service_active: false,
                controller_ready: false,
                core_count: 0,
                tun_count: 0,
                active_profile_matches: false,
            },
            calls: Arc::clone(&calls),
        };
        let owner = if phase == OwnershipPhase::Rust {
            production_owner::ProductionNativeOwner::initialize(
                host,
                desired,
                &store_path,
                cutover.clone(),
                uid,
            )
        } else {
            production_owner::ProductionNativeOwner::initialize_candidate(
                host,
                desired,
                &store_path,
                cutover.clone(),
                uid,
                1,
            )
        }
        .unwrap();
        (owner, cutover, calls)
    }

    fn native_owner_fixture(
        base: &Path,
    ) -> (
        production_owner::ProductionNativeOwner<FakeHost>,
        CutoverPaths,
        Arc<AtomicUsize>,
    ) {
        owner_fixture(base, OwnershipPhase::Rust)
    }

    #[test]
    fn traffic_statistics_real_ipc_controls_reconcile_two_clients_and_never_touch_lifecycle() {
        let base = temporary_base("stats-ipc");
        let (mut owner, _, calls) = native_owner_fixture(&base);
        let config = base.join("stats-scope-config");
        let sys = base.join("stats-sys");
        fs::create_dir(&config).unwrap();
        fs::create_dir(&sys).unwrap();
        let template = config.join("route-template.yaml");
        fs::write(&template, b"tun:\n  enable: true\n  device: Meta\n").unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let foreign = sys.join("foreign-tun");
        fs::create_dir(&foreign).unwrap();
        fs::write(foreign.join("tun_flags"), b"0x1001\n").unwrap();
        owner.batch_coordinator().host_mut().statistics_off = Some(
            native_host::StatsOffContext::fixture(config, sys, base.join("absent-controller")),
        );
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        server.reconcile_statistics();
        let finished = server
            .statistics
            .get()
            .unwrap()
            .as_ref()
            .unwrap()
            .completion();
        let before_store = fs::read(base.join("config/profiles.json")).unwrap();
        let before_desired = fs::read(base.join("state/omavless/desired.json")).unwrap();
        let before_calls = calls.load(Ordering::Relaxed);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let initial = loop {
            // Serve the actual socket handler serially until the lost-request
            // control has finished. A concurrent GET is allowed to win the
            // nonblocking dispatcher gate and refuse a mutation before write.
            let value = thread::scope(|scope| {
                let client = scope.spawn(|| call(&paths, "stats.get", json!({})).unwrap());
                let (mut peer, _) = server.listener.accept().unwrap();
                server.handle(&mut peer).unwrap();
                drop(peer); // Complete the unary EOF before joining its client.
                client.join().unwrap()
            });
            if value["result"]["availability"] == "recorded" {
                break value;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        };
        assert_eq!(initial["result"]["enabled"], false);
        assert!(!base.join("state/omavless/traffic-statistics.json").exists());
        let instance = initial["result"]["instanceId"].clone();
        let params = json!({"instanceId":instance,"operationId":"stats-enable","expectedRevision":0,"statisticsRevision":0,"enabled":true});
        // Sensitive negative control: a fully written request with a lost
        // response can be refused before admission. This does not diagnose
        // the historical CI interleaving or retry an uncertain operation.
        let mut refused_params = params.clone();
        refused_params["operationId"] = "stats-known-contention".into();
        let refused_request =
            make_request("stats-refused-reply", "stats.configure", refused_params).unwrap();
        let mut refused_peer = UnixStream::connect(&paths.socket).unwrap();
        write_unary_frame(
            &mut refused_peer,
            &encode_request(&refused_request).unwrap(),
            FrameKind::Request,
        )
        .unwrap();
        // Retain this peer just long enough to prove the original refusal.
        refused_peer.shutdown(std::net::Shutdown::Write).unwrap();
        let (mut incoming, _) = server.listener.accept().unwrap();
        let held = server.dispatcher.lock().unwrap();
        server.handle(&mut incoming).unwrap();
        drop(held);
        drop(incoming);
        let refusal =
            decode_response(&read_unary_frame(&mut refused_peer, FrameKind::Response).unwrap())
                .unwrap();
        assert_eq!(refusal["error"]["code"], "busy");
        assert!(!base.join("state/omavless/traffic-statistics.json").exists());
        // Write the complete original request, then close its real Unix peer
        // without reading any response. Reconcile by GET, not mutation retry.
        let original_request =
            make_request("stats-lost-reply", "stats.configure", params.clone()).unwrap();
        let mut lost = UnixStream::connect(&paths.socket).unwrap();
        write_unary_frame(
            &mut lost,
            &encode_request(&original_request).unwrap(),
            FrameKind::Request,
        )
        .unwrap();
        drop(lost);
        let (mut incoming, _) = server.listener.accept().unwrap();
        assert!(
            matches!(server.handle(&mut incoming), Err(RuntimeError::Io)),
            "the closed original peer cannot receive its reply"
        );
        let committed = traffic_statistics::State::decode(
            &fs::read(base.join("state/omavless/traffic-statistics.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            committed.projection()["controlRevision"],
            1,
            "prove this control reached durable admission before GET reconciliation"
        );
        let serving = RunningSocketFixture::start(server);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let observed = call(&paths, "stats.get", json!({})).unwrap();
            if observed["result"]["controlRevision"] == 1 {
                assert_eq!(observed["result"]["enabled"], true);
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        // Separate inert protocol control: the now-known committed operation
        // must return its retained receipt, with no second write.
        let enabled = call(&paths, "stats.configure", params.clone()).unwrap();
        assert_eq!(enabled["ok"], true);
        assert_eq!(enabled["revision"], 0);
        assert_eq!(enabled["result"]["controlRevision"], 1);
        // Lost-response reconciliation uses a distinct read, never mutation retry.
        let current = call(&paths, "stats.get", json!({})).unwrap();
        assert_eq!(current["result"]["controlRevision"], 1);
        assert_eq!(current["result"]["enabled"], true);
        let disk = fs::read(base.join("state/omavless/traffic-statistics.json")).unwrap();
        let replay = call(&paths, "stats.configure", params.clone()).unwrap();
        assert_eq!(replay["result"], enabled["result"]);
        assert_eq!(
            fs::read(base.join("state/omavless/traffic-statistics.json")).unwrap(),
            disk
        );
        let mut other = params.clone();
        other["operationId"] = "second-client".into();
        assert_eq!(
            call(&paths, "stats.configure", other).unwrap()["error"]["code"],
            "conflict"
        );
        let mut conflicting = params.clone();
        conflicting["enabled"] = false.into();
        assert_eq!(
            call(&paths, "stats.configure", conflicting).unwrap()["error"]["code"],
            "conflict"
        );
        let reset = call(&paths, "stats.reset", json!({"instanceId":instance,"operationId":"stats-reset","expectedRevision":0,"statisticsRevision":1})).unwrap();
        assert_eq!(reset["ok"], true);
        assert_eq!(reset["result"]["receivedBytes"], "0");
        assert_eq!(reset["result"]["controlRevision"], 2);
        let disabled = call(&paths, "stats.configure", json!({"instanceId":instance,"operationId":"stats-disable","expectedRevision":0,"statisticsRevision":2,"enabled":false})).unwrap();
        assert_eq!(disabled["ok"], true);
        assert_eq!(disabled["result"]["controlRevision"], 3);
        assert_eq!(call(&paths, "stats.reset", json!({"instanceId":"other-runtime","operationId":"wrong","expectedRevision":0,"statisticsRevision":3})).unwrap()["error"]["code"], "daemon_restarting");
        assert_eq!(
            fs::read(base.join("config/profiles.json")).unwrap(),
            before_store
        );
        assert_eq!(
            fs::read(base.join("state/omavless/desired.json")).unwrap(),
            before_desired
        );
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        let connected = call(&paths, "connection.connect", json!({"profileId":PROFILE_ID,"operationId":"stats-connected-refusal","expectedRevision":0})).unwrap();
        assert_eq!(connected["ok"], true);
        let before_replay = fs::read(base.join("state/omavless/traffic-statistics.json")).unwrap();
        let replay_after_connect = call(&paths, "stats.configure", params).unwrap();
        assert_eq!(replay_after_connect["result"], enabled["result"]);
        assert_eq!(
            fs::read(base.join("state/omavless/traffic-statistics.json")).unwrap(),
            before_replay
        );
        let refused = call(&paths, "stats.reset", json!({"instanceId":instance,"operationId":"active-reset","expectedRevision":connected["revision"],"statisticsRevision":3})).unwrap();
        assert_eq!(refused["error"]["code"], "busy");
        assert_eq!(
            call(
                &paths,
                "connection.disconnect",
                json!({"operationId":"stats-final-down","expectedRevision":connected["revision"]})
            )
            .unwrap()["ok"],
            true
        );
        serving.finish();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !finished.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn traffic_statistics_actual_owner_and_quit_fences_span_candidate_selection() {
        use traffic_statistics::{State, admission::Admission};
        let base = temporary_base("stats-admit-owner");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let config = base.join("stats-scope-config");
        let sys = base.join("stats-sys");
        fs::create_dir(&config).unwrap();
        fs::create_dir(&sys).unwrap();
        owner.batch_coordinator().host_mut().statistics_off = Some(
            native_host::StatsOffContext::fixture(config, sys, base.join("absent-controller")),
        );
        let server = RuntimeServer::bind_with_owner_factory(
            RuntimePaths::below(&base.join("runtime")),
            move |_| Ok(owner),
        )
        .unwrap();
        let capture = {
            let dispatcher = server.dispatcher.lock().unwrap();
            let RuntimeDispatcher::Native(owner) = &*dispatcher else {
                panic!()
            };
            owner.stats_capture().unwrap()
        };
        let mut candidate = State::default();
        Admission::current_owner(
            Arc::clone(&server.quit_gate),
            Arc::downgrade(&server.dispatcher),
            capture,
            false,
        )
        .run(|| {
            assert!(
                server.dispatcher.try_lock().is_err(),
                "Connect/revision owner cannot interleave before candidate selection"
            );
            assert!(
                server.quit_gate.try_write().is_err(),
                "Quit cannot interleave admission"
            );
            candidate.configure(true, 100).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(candidate.projection()["enabled"], true);
        assert!(
            server.dispatcher.try_lock().is_ok(),
            "no owner guard survives selection into storage"
        );
        assert!(server.quit_gate.try_write().is_ok());
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn traffic_statistics_blocked_preflight_does_not_retain_server_or_write_after_quit_seal() {
        use traffic_statistics::{
            admission::Admission,
            worker::{Error, Worker},
        };
        let base = temporary_base("stats-quit-preflight");
        let (mut owner, _, _) = native_owner_fixture(&base);
        owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let stats_path = base.join("state/omavless/traffic-statistics.json");
        let store =
            traffic_statistics::file::Store::new(&base.join("state/omavless"), server.uid).unwrap();
        let stats = Worker::start(store, || None).unwrap();
        let finished = stats.completion();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while stats.view()["availability"] == "unavailable" {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        let request = make_request("enable", "stats.configure", json!({
            "instanceId":server.instance_id,"operationId":"blocked-preflight", "expectedRevision":0,
            "statisticsRevision":0,"enabled":true
        })).unwrap();
        let parsed = traffic_statistics::protocol::parse(&request).unwrap();
        let gate = Arc::clone(&server.quit_gate);
        let (entered, blocked) = std::sync::mpsc::sync_channel(1);
        let (release, waiting) = std::sync::mpsc::sync_channel(1);
        let result = stats
            .submit(
                &parsed,
                100,
                Box::new(move || {
                    entered.send(()).unwrap();
                    waiting.recv_timeout(Duration::from_secs(8)).unwrap();
                    Ok(Admission {
                        gate,
                        verify: Box::new(|select| select()),
                    })
                }),
            )
            .unwrap();
        blocked.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(server.statistics.set(Some(stats)).is_ok());
        let instance = server.instance_id.clone();
        let serving = RunningSocketFixture::start(server);
        // The ordinary unary response remains bounded while the same statistics
        // worker is blocked before admission; no second observer/worker is made.
        let unavailable =
            call_with_timeout(&paths, "stats.get", json!({}), Duration::from_secs(4)).unwrap();
        assert_eq!(unavailable["error"]["code"], "capability_unavailable");
        let quit = call(
            &paths,
            "runtime.quit",
            json!({"instanceId":instance,"expectedRevision":0,"operationId":"quit-preflight"}),
        )
        .unwrap();
        assert_eq!(quit["ok"], true, "{quit}");
        serving.finish();
        assert!(
            !finished.load(Ordering::Acquire),
            "original preflight is still blocked after server return"
        );
        assert!(!stats_path.exists());
        release.send(()).unwrap();
        assert_eq!(
            result.recv_timeout(Duration::from_secs(2)).unwrap(),
            Err(Error::Restarting)
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !finished.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        assert!(
            !stats_path.exists(),
            "pre-seal queued operation was never admitted"
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn traffic_statistics_blocked_writer_does_not_delay_real_socket_disconnect() {
        use traffic_statistics::worker::{Control, Worker};
        let base = temporary_base("stats-disconnect");
        let (owner, _, _) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let store =
            traffic_statistics::file::Store::new(&base.join("state/omavless"), server.uid).unwrap();
        let weak = Arc::downgrade(&server.dispatcher);
        let (entered, blocked) = std::sync::mpsc::sync_channel(1);
        let (release, waiting) = std::sync::mpsc::sync_channel(1);
        let stats = Worker::start_with(
            store,
            move || traffic_statistics::collection::collect(&weak),
            move || {
                entered.send(()).unwrap();
                waiting.recv_timeout(Duration::from_secs(5)).unwrap();
            },
        )
        .unwrap();
        let finished = stats.completion();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while stats.view()["availability"] == "unavailable" {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        let enabled = stats.control(0, Control::Configure(true), 100).unwrap();
        blocked.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(server.statistics.set(Some(stats)).is_ok());
        let original = thread::spawn(move || server.serve(Some(2)).unwrap());
        let connect = call(&paths, "connection.connect", json!({"profileId":PROFILE_ID,"mode":"global","operationId":"stats-connect","expectedRevision":0})).unwrap();
        assert_eq!(connect["ok"], true);
        let down = call(
            &paths,
            "connection.disconnect",
            json!({"operationId":"stats-down","expectedRevision":connect["revision"]}),
        )
        .unwrap();
        assert_eq!(down["ok"], true);
        assert!(
            !finished.load(Ordering::Acquire),
            "checkpoint must still be blocked until AFTER Disconnect reply"
        );
        assert!(
            !crate::desired::read_desired_snapshot(
                &crate::desired::DesiredPaths::below(&base.join("state")),
                nix::unistd::getuid().as_raw()
            )
            .unwrap()
            .connected
        );
        release.send(()).unwrap();
        assert!(
            enabled
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .is_ok()
        );
        original.join().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !finished.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn normal_pair_promoted_candidate_has_selected_product_capabilities_without_restart() {
        let home = std::env::var_os("HOME").unwrap();
        let base = crate::test_temp::directory_under(Path::new(&home), "first-backup").unwrap();
        let (mut owner, cutover, calls) = owner_fixture(&base, OwnershipPhase::CutoverPreparing);
        owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
        owner.batch_coordinator().host_mut().auxiliary = Some(Arc::default());
        let login_ready = Arc::clone(&owner.batch_coordinator().host_mut().startup_ready);
        let store_path = base.join("config/profiles.json");
        let mut store: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        store["routingPreset"] = "roscomvpn-default".into();
        fs::write(&store_path, serde_json::to_vec(&store).unwrap()).unwrap();
        let template_path = base.join("config/route-template.yaml");
        fs::write(
            &template_path,
            include_bytes!("../../../templates/default.yaml"),
        )
        .unwrap();
        fs::set_permissions(&template_path, fs::Permissions::from_mode(0o600)).unwrap();
        let before_store = fs::read(&store_path).unwrap();
        let before_template = fs::read(&template_path).unwrap();
        let desired_path = base.join("state/omavless/desired.json");
        let before_desired = fs::read(&desired_path).unwrap();
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let wire = |request: &Value| {
            let (mut client, mut incoming) = UnixStream::pair().unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let result = server.handle(&mut incoming);
                    drop(incoming);
                    result
                });
                std::io::Write::write_all(&mut client, &encode_request(request).unwrap()).unwrap();
                client.shutdown(std::net::Shutdown::Write).unwrap();
                let reply =
                    decode_response(&read_unary_frame(&mut client, FrameKind::Response).unwrap())
                        .unwrap();
                assert!(worker.join().unwrap().is_ok());
                reply
            })
        };
        let caps = make_request("caps", "capabilities.get", json!({})).unwrap();
        let preparing = wire(&caps);
        assert_eq!(preparing["result"]["runtimeOwnership"], false);
        assert!(
            !preparing["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "backup.create")
        );
        write_marker(&cutover, OwnershipPhase::Rust, 2);
        let uid = fs::metadata(&base).unwrap().uid();
        let lock = crate::cutover::MigrationLock::acquire(&cutover, uid).unwrap();
        let busy = wire(&caps);
        assert_eq!(busy["result"]["runtimeOwnership"], false);
        assert!(
            !busy["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "backup.create")
        );
        drop(lock);
        let before_calls = calls.load(Ordering::Relaxed);
        let promoted = wire(&caps);
        assert_eq!(promoted["result"]["runtimeOwnership"], true);
        let methods = promoted["result"]["methods"].as_array().unwrap();
        assert_eq!(
            methods.iter().any(|m| m == "backup.create"),
            cfg!(any(
                feature = "product-private-backup",
                feature = "product-private-restore"
            ))
        );
        for method in [
            "backup.restore",
            "backup.preview",
            "backup.restore_previewed",
        ] {
            assert_eq!(
                methods.iter().any(|m| m == method),
                cfg!(feature = "product-private-restore") && !product_scope::backup_only()
            );
        }
        assert_eq!(wire(&caps), promoted);
        assert!(!methods.iter().any(|m| m == "startup.configure"));
        login_ready.store(true, Ordering::Release);
        let ready = wire(&caps);
        assert!(
            ready["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "startup.configure")
        );
        // Keep the frontend's positive capability fixture equal to the full
        // selected product response, not a simplified hand-written method list.
        #[cfg(all(
            feature = "product-private-restore",
            not(feature = "product-private-backup"),
            not(feature = "developer-conditional-close"),
            not(feature = "product-image-witness")
        ))]
        assert_eq!(
            ready["result"],
            serde_json::from_str::<Value>(include_str!(
                "../../../tests/fixtures/native_product_capabilities.json"
            ))
            .unwrap()
        );
        let hello = wire(&make_request("hello", "system.hello", json!({"versions":[1]})).unwrap());
        assert_eq!(hello["result"]["instanceId"], server.instance_id);
        assert_eq!(hello["revision"], 0);
        let destination = base.join("private.ovb");
        let create = make_request(
            "create",
            "backup.create",
            json!({
                "schema":1,"archive":destination,"passphrase":"synthetic private passphrase",
                "confirmation":"export-current-private-pair","instanceId":server.instance_id,
                "operationId":"first-backup","expectedRevision":0
            }),
        )
        .unwrap();
        let exported = wire(&create);
        if cfg!(any(
            feature = "product-private-backup",
            feature = "product-private-restore"
        )) {
            assert_eq!(exported["ok"], true);
            assert_eq!(
                exported["result"],
                json!({"completed":true,"replayed":false,"scope":"privatePair"})
            );
            assert_eq!(
                crate::backup_destination_candidate::preview_existing(
                    &destination,
                    uid,
                    b"synthetic private passphrase"
                ),
                Ok(crate::backup_destination_candidate::BackupPreview {
                    profiles: 1,
                    subscriptions: 1
                })
            );
            let ciphertext = fs::read(&destination).unwrap();
            assert!(
                !ciphertext
                    .windows(before_store.len())
                    .any(|part| part == before_store)
            );
        } else {
            assert_eq!(exported["error"]["code"], "capability_unavailable");
            assert!(!destination.exists());
        }
        let mut restore = create.clone();
        restore["method"] = "backup.restore".into();
        restore["params"]["confirmation"] = "replace-current-private-pair".into();
        restore["params"]["operationId"] = "restore-refused".into();
        let refused = if cfg!(feature = "product-private-restore") && !product_scope::backup_only()
        {
            let response =
                wire(&make_request("restore-admitted", "backup.restore", json!({})).unwrap());
            assert_eq!(response["error"]["code"], "invalid_argument");
            let preview = wire(&make_request("preview", "backup.preview", json!({
                "schema":1,"archive":destination,"passphrase":"synthetic private passphrase",
                "instanceId":server.instance_id,"expectedRevision":0
            })).unwrap());
            assert_eq!(preview["ok"], true, "{preview}");
            preview
        } else {
            let response = wire(&restore);
            assert_eq!(response["error"]["code"], "capability_unavailable");
            response
        };
        if product_scope::backup_only() {
            for method in [
                "backup.preview",
                "backup.restore_previewed",
                "developer.restore_current",
                "developer.backup_current",
                "developer.pause_current_intent",
                "developer.abort_current_intent",
            ] {
                let reply = wire(&make_request("disabled", method, json!({})).unwrap());
                assert_eq!(reply["error"]["code"], "capability_unavailable");
            }
            let pending = cutover
                .state_directory
                .join(crate::restore_staging_candidate::PENDING_DIRECTORY);
            fs::create_dir(&pending).unwrap();
            let sentinel = pending.join("sentinel");
            fs::write(&sentinel, b"preserved pending evidence").unwrap();
            let blocked_destination = base.join("blocked.ovb");
            let mut blocked = create.clone();
            blocked["params"]["archive"] = serde_json::to_value(&blocked_destination).unwrap();
            blocked["params"]["operationId"] = "pending-backup".into();
            assert_eq!(wire(&blocked)["error"]["code"], "manual_recovery_required");
            assert!(!blocked_destination.exists());
            assert_eq!(fs::read(sentinel).unwrap(), b"preserved pending evidence");
        }
        let public = serde_json::to_string(&(promoted, hello, exported, refused)).unwrap();
        for private in [
            "synthetic private passphrase",
            "vless://",
            "private.example",
            "subscription-token",
            destination.to_str().unwrap(),
        ] {
            assert!(!public.contains(private));
        }
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        assert_eq!(fs::read(store_path).unwrap(), before_store);
        assert_eq!(fs::read(template_path).unwrap(), before_template);
        assert_eq!(fs::read(desired_path).unwrap(), before_desired);
        assert_eq!(
            wire(&make_request("status", "status.get", json!({})).unwrap())["revision"],
            0
        );
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(feature = "product-private-backup")]
    #[test]
    fn normal_pair_promoted_candidate_rollback_revokes_capabilities_and_export() {
        let base = temporary_base("backup-rollback");
        let (owner, cutover, calls) = owner_fixture(&base, OwnershipPhase::CutoverPreparing);
        let before_store = fs::read(base.join("config/profiles.json")).unwrap();
        let before_desired = fs::read(base.join("state/omavless/desired.json")).unwrap();
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let caps = make_request("caps", "capabilities.get", json!({})).unwrap();
        write_marker(&cutover, OwnershipPhase::Rust, 2);
        let promoted = server.dispatch(&caps).unwrap();
        assert!(
            promoted["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "backup.create")
        );
        let before_calls = calls.load(Ordering::Relaxed);
        write_marker(&cutover, OwnershipPhase::RollbackPreparing, 3);
        let revoked = server.dispatch(&caps).unwrap();
        assert_eq!(revoked["result"]["runtimeOwnership"], false);
        assert!(
            !revoked["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "backup.create")
        );
        let destination = base.join("refused.ovb");
        let request = make_request(
            "create",
            "backup.create",
            json!({
                "schema":1,"archive":destination,"passphrase":"synthetic private passphrase",
                "confirmation":"export-current-private-pair","instanceId":server.instance_id,
                "operationId":"rollback-backup","expectedRevision":0
            }),
        )
        .unwrap();
        assert_eq!(
            server.dispatch(&request).unwrap()["error"]["code"],
            "capability_unavailable"
        );
        assert!(!destination.exists());
        assert_eq!(
            fs::read(base.join("config/profiles.json")).unwrap(),
            before_store
        );
        assert_eq!(
            fs::read(base.join("state/omavless/desired.json")).unwrap(),
            before_desired
        );
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(feature = "product-private-backup")]
    #[test]
    fn product_scope_real_wire_refuses_all_restore_and_special_pause_without_effects() {
        let base = temporary_base("backup-only");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let store_path = base.join("config/profiles.json");
        let desired_path = base.join("state/omavless/desired.json");
        let before_store = fs::read(&store_path).unwrap();
        let before_desired = fs::read(&desired_path).unwrap();
        // Recognized pending directory: detection must remain true. The
        // sentinel is data, not a fabricated completed/recoverable transaction.
        let pending_dir = cutover
            .state_directory
            .join(crate::restore_staging_candidate::PENDING_DIRECTORY);
        fs::create_dir(&pending_dir).unwrap();
        let pending = pending_dir.join("sentinel");
        fs::write(&pending, b"unchanged pending evidence").unwrap();
        assert!(crate::restore_staging_candidate::staging_pending_at(
            &cutover.state_directory
        ));
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let before_calls = calls.load(Ordering::Relaxed);
        for method in [
            "backup.restore",
            "backup.preview",
            "backup.restore_previewed",
            "developer.restore_current",
            "developer.backup_current",
            "developer.pause_current_intent",
            "developer.abort_current_intent",
            "developer.cut_current_first_rename",
            "developer.cut_current_terminal",
        ] {
            let request = make_request("product-refusal", method, json!({})).unwrap();
            assert_eq!(
                server.dispatch(&request).unwrap()["error"]["code"],
                "capability_unavailable"
            );
            let (mut client, mut incoming) = UnixStream::pair().unwrap();
            thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let result = server.handle(&mut incoming);
                    drop(incoming);
                    result
                });
                client
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                std::io::Write::write_all(&mut client, &encode_request(&request).unwrap()).unwrap();
                client.shutdown(std::net::Shutdown::Write).unwrap();
                let reply =
                    decode_response(&read_unary_frame(&mut client, FrameKind::Response).unwrap())
                        .unwrap();
                assert_eq!(reply["error"]["code"], "capability_unavailable");
                assert_eq!(reply["revision"], 0);
                assert!(worker.join().unwrap().is_ok());
            });
        }
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        assert_eq!(fs::read(store_path).unwrap(), before_store);
        assert_eq!(fs::read(desired_path).unwrap(), before_desired);
        assert_eq!(fs::read(pending).unwrap(), b"unchanged pending evidence");
        assert!(crate::restore_staging_candidate::staging_pending_at(
            &cutover.state_directory
        ));
        assert_eq!(private_pair_api::advertised_methods(), &["backup.create"]);
        assert_eq!(
            server
                .dispatch(&make_request("status", "status.get", json!({})).unwrap())
                .unwrap()["revision"],
            0
        );
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn normal_pair_real_handler_refuses_false_factory_foreign_busy_and_invalid_frames() {
        let base = temporary_base("normal-pair-rpc");
        let (owner, _, calls) = native_owner_fixture(&base);
        let before_store = fs::read(base.join("config/profiles.json")).unwrap();
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let before_calls = calls.load(Ordering::Relaxed);
        for method in ["backup.preview", "backup.restore_previewed"] {
            let mut params = json!({"schema":1,"archive":"/public/nonexistent.ovb","passphrase":"synthetic password","instanceId":server.instance_id,"expectedRevision":0});
            if method == "backup.restore_previewed" {
                params["operationId"] = "previewed-1".into();
                params["confirmation"] = "replace-previewed-current-private-pair".into();
                params["expectedCiphertextDigest"] = "a".repeat(64).into();
            }
            let original = make_request("new-private", method, params).unwrap();
            assert_eq!(
                server.dispatch(&original).unwrap()["error"]["code"],
                "capability_unavailable"
            );
            let mut foreign = original.clone();
            foreign["params"]["instanceId"] = "foreign".into();
            assert_eq!(
                server.dispatch(&foreign).unwrap()["error"]["code"],
                "daemon_restarting"
            );
            let held = server.dispatcher.lock().unwrap();
            assert_eq!(server.dispatch(&original).unwrap()["error"]["code"], "busy");
            drop(held);
            let frame = encode_request(&original).unwrap();
            let (mut client, mut incoming) = UnixStream::pair().unwrap();
            thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let result = server.handle(&mut incoming);
                    drop(incoming);
                    result
                });
                std::io::Write::write_all(&mut client, &frame).unwrap();
                client.shutdown(std::net::Shutdown::Write).unwrap();
                let reply =
                    decode_response(&read_unary_frame(&mut client, FrameKind::Response).unwrap())
                        .unwrap();
                assert_eq!(reply["error"]["code"], "capability_unavailable");
                assert!(worker.join().unwrap().is_ok());
            });
        }
        let request=make_request("pair","backup.create",json!({"schema":1,"archive":"/public/nonexistent.ovb","passphrase":"synthetic password","confirmation":"export-current-private-pair","instanceId":server.instance_id,"operationId":"pair-1","expectedRevision":0})).unwrap();
        assert_eq!(
            server.dispatch(&request).unwrap()["error"]["code"],
            "capability_unavailable"
        );
        let mut foreign = request.clone();
        foreign["params"]["instanceId"] = "foreign".into();
        assert_eq!(
            server.dispatch(&foreign).unwrap()["error"]["code"],
            "daemon_restarting"
        );
        let guard = server.dispatcher.lock().unwrap();
        assert_eq!(server.dispatch(&request).unwrap()["error"]["code"], "busy");
        drop(guard);
        let capabilities = server
            .dispatch(&make_request("caps", "capabilities.get", json!({})).unwrap())
            .unwrap();
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .all(|method| !matches!(method.as_str(), Some("backup.create" | "backup.restore")))
        );
        let frame = encode_request(&request).unwrap();
        let duplicate = String::from_utf8(frame.clone())
            .unwrap()
            .replace("\"schema\":1", "\"schema\":1,\"schema\":1");
        let mut oversized = frame[..frame.len() - 1].to_vec();
        oversized.resize(developer_current_restore::MAX_INPUT, b' ');
        oversized.push(b'\n');
        assert!(decode_request(&oversized).is_ok());
        for (raw, error) in [
            (frame.as_slice(), "capability_unavailable"),
            (duplicate.as_bytes(), "invalid_request"),
            (oversized.as_slice(), "invalid_argument"),
        ] {
            let (mut client, mut incoming) = UnixStream::pair().unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let result = server.handle(&mut incoming);
                    drop(incoming);
                    result
                });
                std::io::Write::write_all(&mut client, raw).unwrap();
                client.shutdown(std::net::Shutdown::Write).unwrap();
                let result =
                    decode_response(&read_unary_frame(&mut client, FrameKind::Response).unwrap())
                        .unwrap();
                assert_eq!(result["error"]["code"], error);
                assert!(worker.join().unwrap().is_ok());
            });
        }
        let mut private = request.clone();
        developer_current_restore::wipe_request(&mut private);
        assert!(private["params"].get("passphrase").is_none());
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        assert_eq!(
            fs::read(base.join("config/profiles.json")).unwrap(),
            before_store
        );
        assert!(!base.join("state/omavless/restore-pair.pending").exists());
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn developer_current_typed_preflight_is_the_only_no_effect_error() {
        use production_owner::ProductionOwnerError;
        assert_eq!(
            developer_current_error_code(ProductionOwnerError::OwnershipUnavailable),
            StableErrorCode::CapabilityUnavailable
        );
        for error in [
            ProductionOwnerError::Busy,
            ProductionOwnerError::HostUnavailable,
            ProductionOwnerError::RecoveryFailed,
            ProductionOwnerError::ManualRecoveryRequired,
        ] {
            assert_eq!(
                developer_current_error_code(error),
                StableErrorCode::ManualRecoveryRequired
            );
        }
    }

    #[cfg(feature = "t4-manager-actor-service")]
    #[test]
    fn developer_current_restore_rpc_false_factory_stale_busy_and_frame_controls_have_no_effect() {
        let base = temporary_base("current-restore-rpc");
        let (owner, _, calls) = native_owner_fixture(&base);
        let baseline = fs::read(base.join("config/profiles.json")).unwrap();
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let before = calls.load(Ordering::Relaxed);
        let request = make_request(
            "current",
            developer_current_restore::METHOD,
            json!({
                "schema":1,"archive":"/public/nonexistent.ovb","passphrase":"synthetic password",
                "confirmation":"replace-current-private-pair","instanceId":server.instance_id,
                "expectedRevision":0,
            }),
        )
        .unwrap();
        assert!(!NATIVE_MUTATION_METHODS.contains(&developer_current_restore::METHOD));
        let response = server.dispatch(&request).unwrap();
        assert_eq!(response["ok"], false); // initialize is NEVER a current issuer
        assert_eq!(response["error"]["code"], "capability_unavailable");
        let mut backup = request.clone();
        backup["method"] = developer_current_restore::BACKUP_METHOD.into();
        assert_eq!(
            server.dispatch(&backup).unwrap()["error"]["code"],
            "invalid_argument"
        );
        backup["params"]["confirmation"] = "export-current-private-pair".into();
        assert_eq!(
            server.dispatch(&backup).unwrap()["error"]["code"],
            "capability_unavailable"
        ); // same current issuer requirement
        assert!(!NATIVE_MUTATION_METHODS.contains(&developer_current_restore::BACKUP_METHOD));
        let mut pause = request.clone();
        pause["method"] = developer_current_restore::PAUSE_METHOD.into();
        pause["params"]["confirmation"] = "pause-current-private-intent".into();
        assert_eq!(
            server.dispatch(&pause).unwrap()["error"]["code"],
            "capability_unavailable"
        );
        for (method, confirmation) in [
            (
                developer_current_restore::FIRST_RENAME_CUT_METHOD,
                "cut-current-first-rename",
            ),
            (
                developer_current_restore::TERMINAL_CUT_METHOD,
                "cut-current-terminal",
            ),
        ] {
            let mut cut = request.clone();
            cut["method"] = method.into();
            assert_eq!(
                server.dispatch(&cut).unwrap()["error"]["code"],
                "invalid_argument"
            );
            cut["params"]["confirmation"] = confirmation.into();
            assert_eq!(
                server.dispatch(&cut).unwrap()["error"]["code"],
                "capability_unavailable"
            );
            assert!(!NATIVE_MUTATION_METHODS.contains(&method));
            cut["params"]["instanceId"] = "foreign".into();
            assert_eq!(
                server.dispatch(&cut).unwrap()["error"]["code"],
                "daemon_restarting"
            );
            cut["params"]["instanceId"] = server.instance_id.clone().into();
            cut["params"]["expectedRevision"] = 1.into();
            assert_eq!(server.dispatch(&cut).unwrap()["error"]["code"], "conflict");
            cut["params"]["expectedRevision"] = 0.into();
            let guard = server.dispatcher.lock().unwrap();
            assert_eq!(server.dispatch(&cut).unwrap()["error"]["code"], "busy");
            drop(guard);
            cut["params"]["step"] = 0.into();
            assert_eq!(
                server.dispatch(&cut).unwrap()["error"]["code"],
                "invalid_argument"
            );
        }
        let abort = make_request(
            "abort",
            developer_current_restore::ABORT_METHOD,
            json!({"schema":1,"confirmation":"abort-current-private-intent",
                "instanceId":server.instance_id,"expectedRevision":0}),
        )
        .unwrap();
        assert_eq!(
            server.dispatch(&abort).unwrap()["error"]["code"],
            "capability_unavailable"
        );
        for original in [&pause, &abort] {
            let mut changed = original.clone();
            changed["params"]["instanceId"] = "foreign".into();
            assert_eq!(
                server.dispatch(&changed).unwrap()["error"]["code"],
                "daemon_restarting"
            );
            changed = original.clone();
            changed["params"]["expectedRevision"] = 1.into();
            assert_eq!(
                server.dispatch(&changed).unwrap()["error"]["code"],
                "conflict"
            );
            let guard = server.dispatcher.lock().unwrap();
            assert_eq!(server.dispatch(original).unwrap()["error"]["code"], "busy");
            drop(guard);
        }
        let mut changed = request.clone();
        changed["params"]["instanceId"] = "other".into();
        assert_eq!(
            server.dispatch(&changed).unwrap()["error"]["code"],
            "daemon_restarting"
        );
        changed = request.clone();
        changed["params"]["expectedRevision"] = 1.into();
        assert_eq!(
            server.dispatch(&changed).unwrap()["error"]["code"],
            "conflict"
        );
        let guard = server.dispatcher.lock().unwrap();
        assert_eq!(server.dispatch(&request).unwrap()["error"]["code"], "busy");
        drop(guard);
        let capabilities = make_request("caps", "capabilities.get", json!({})).unwrap();
        let methods = server.dispatch(&capabilities).unwrap()["result"]["methods"].clone();
        assert!(
            !methods
                .as_array()
                .unwrap()
                .iter()
                .any(|method| method == developer_current_restore::METHOD)
        );
        // The unchanged shared decoder rejects duplicate fields recursively.
        let frame = encode_request(&request).unwrap();
        let mut oversized = frame[..frame.len() - 1].to_vec();
        oversized.resize(developer_current_restore::MAX_INPUT, b' ');
        oversized.push(b'\n');
        assert!(decode_request(&oversized).is_ok()); // within ordinary 64KiB
        let duplicate = String::from_utf8(frame)
            .unwrap()
            .replace("\"schema\":1", "\"schema\":1,\"schema\":1");
        assert!(decode_request(duplicate.as_bytes()).is_err());
        // Reach the actual credential/frame/handle path, not just the parser.
        let pause_frame = encode_request(&pause).unwrap();
        for (raw, expected) in [
            (duplicate.as_bytes(), "invalid_request"),
            (oversized.as_slice(), "invalid_argument"),
            (pause_frame.as_slice(), "capability_unavailable"),
        ] {
            let (mut client, mut incoming) = UnixStream::pair().unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let result = server.handle(&mut incoming);
                    drop(incoming); // only this terminal local stream
                    result
                });
                // Deliberately bypass the standard writer's already strict
                // duplicate-key decoder to exercise server-side refusal.
                std::io::Write::write_all(&mut client, raw).unwrap();
                client.shutdown(std::net::Shutdown::Write).unwrap();
                let response =
                    decode_response(&read_unary_frame(&mut client, FrameKind::Response).unwrap())
                        .unwrap();
                assert_eq!(response["error"]["code"], expected);
                assert!(worker.join().unwrap().is_ok());
            });
        }
        assert_eq!(calls.load(Ordering::Relaxed), before);
        assert_eq!(
            fs::read(base.join("config/profiles.json")).unwrap(),
            baseline
        );
        assert!(!base.join("state/omavless/restore-pair.pending").exists());
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(not(feature = "t4-manager-actor-service"))]
    #[test]
    fn developer_current_restore_is_absent_in_default_dispatch() {
        let base = temporary_base("no-current-restore");
        let server = RuntimeServer::bind(RuntimePaths::below(&base)).unwrap();
        let request = make_request("absent", "developer.restore_current", json!({})).unwrap();
        assert_eq!(
            server.dispatch(&request).unwrap()["error"]["code"],
            "unknown_method"
        );
        assert!(!NATIVE_MUTATION_METHODS.contains(&"developer.restore_current"));
        let backup = make_request("absent", "developer.backup_current", json!({})).unwrap();
        assert_eq!(
            server.dispatch(&backup).unwrap()["error"]["code"],
            "unknown_method"
        );
        assert!(!NATIVE_MUTATION_METHODS.contains(&"developer.backup_current"));
        for method in [
            "backup.create",
            "backup.restore",
            "backup.preview",
            "backup.restore_previewed",
        ] {
            let request = make_request("absent", method, json!({})).unwrap();
            assert_eq!(
                server.dispatch(&request).unwrap()["error"]["code"],
                "unknown_method"
            );
            assert!(!NATIVE_MUTATION_METHODS.contains(&method));
        }
        for method in [
            "developer.pause_current_intent",
            "developer.abort_current_intent",
            "developer.cut_current_first_rename",
            "developer.cut_current_terminal",
            "developer.abort_current_after_retirement_cut",
            "developer.cut_current_committed_retirement",
            "developer.cut_current_committed_ticket",
            "developer.cut_current_committed_complete",
        ] {
            let request = make_request("absent", method, json!({})).unwrap();
            assert_eq!(
                server.dispatch(&request).unwrap()["error"]["code"],
                "unknown_method"
            );
            assert!(!NATIVE_MUTATION_METHODS.contains(&method));
        }
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(feature = "product-private-backup")]
    #[test]
    fn product_loss_cut_dispatch_denies_before_private_parameter_parse() {
        let base = temporary_base("product-loss-denied");
        let server = RuntimeServer::bind(RuntimePaths::below(&base)).unwrap();
        for method in [
            developer_current_restore::FIRST_RENAME_CUT_METHOD,
            developer_current_restore::TERMINAL_CUT_METHOD,
            developer_current_restore::ABORT_RETIREMENT_CUT_METHOD,
            developer_current_restore::COMMITTED_RETIREMENT_CUT_METHOD,
            developer_current_restore::COMMITTED_TICKET_CUT_METHOD,
            developer_current_restore::COMMITTED_COMPLETE_CUT_METHOD,
        ] {
            let request =
                make_request("denied", method, json!({"private":"not a valid request"})).unwrap();
            assert_eq!(
                server.dispatch(&request).unwrap()["error"]["code"],
                "capability_unavailable"
            );
            assert!(!NATIVE_MUTATION_METHODS.contains(&method));
        }
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(feature = "developer-conditional-close")]
    #[test]
    fn developer_close_socket_is_semantic_and_unsupported_hosts_refuse() {
        let base = temporary_base("dev-close");
        let paths = RuntimePaths::below(&base.join("runtime"));
        #[allow(unused_mut)] // explicit selection is absent without product feature
        let (mut owner, _cutover, calls) = native_owner_fixture(&base);
        #[cfg(feature = "product-image-witness")]
        {
            owner.batch_coordinator().host_mut().close_registration =
                lifecycle::CloseRegistration::Developer;
        }
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let instance = server.instance_id.clone();
        let count_before = calls.load(Ordering::Relaxed);
        let worker = thread::spawn(move || server.serve(Some(8)).unwrap());
        let caps = call(&paths, "capabilities.get", json!({})).unwrap();
        let methods = caps["result"]["methods"].as_array().unwrap();
        for method in developer_connection_close::METHODS {
            assert!(methods.iter().any(|value| value == method));
        }
        for (method, params, expected) in [
            (
                "development.connections.snapshot",
                json!({"instanceId":instance}),
                "capability_unavailable",
            ),
            (
                "development.connections.snapshot",
                json!({"instanceId":"stale-instance"}),
                "conflict",
            ),
            (
                "development.connections.prepare",
                json!({"instanceId":instance,"handle":"1".repeat(64)}),
                "capability_unavailable",
            ),
            (
                "development.connections.confirm",
                json!({"instanceId":instance,"operationId":"once","expectedRevision":0,"handle":"1".repeat(64),"ticket":"2".repeat(64)}),
                "capability_unavailable",
            ),
            (
                "development.connections.receipt",
                json!({"instanceId":instance,"operationId":"missing"}),
                "not_found",
            ),
            (
                "development.connections.snapshot",
                json!({"instanceId":instance,"controllerPath":"/not-allowed"}),
                "invalid_argument",
            ),
        ] {
            let response = call(&paths, method, params).unwrap();
            assert_eq!(response["ok"], false);
            assert_eq!(response["error"]["code"], expected);
        }
        let status = call(&paths, "status.get", json!({})).unwrap();
        assert_eq!(status["ok"], true);
        assert_eq!(status["revision"], 0);
        worker.join().unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), count_before);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(feature = "product-image-witness")]
    #[test]
    fn selected_set_methods_are_unknown_and_unadvertised_without_product_registration() {
        for registration in [
            lifecycle::CloseRegistration::Disabled,
            lifecycle::CloseRegistration::Developer,
        ] {
            let base = temporary_base("set-no-registration");
            let paths = RuntimePaths::below(&base.join("runtime"));
            let (mut owner, _cutover, calls) = native_owner_fixture(&base);
            owner.batch_coordinator().host_mut().close_registration = registration;
            let mut server = RuntimeServer::bind(paths).unwrap();
            server.register_native_owner(
                owner,
                subscription_transport::HttpsSubscriptionTransport::new(),
            );
            let before = calls.load(Ordering::Relaxed);
            let caps = server
                .dispatch(&make_request("caps", "capabilities.get", json!({})).unwrap())
                .unwrap();
            for method in developer_connection_close::SET_METHODS {
                assert!(
                    !caps["result"]["methods"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|m| m == method)
                );
                let reply = server
                    .dispatch(
                        &make_request("set", method, json!({"instanceId":server.instance_id}))
                            .unwrap(),
                    )
                    .unwrap();
                assert_eq!(reply["error"]["code"], "unknown_method");
            }
            assert_eq!(calls.load(Ordering::Relaxed), before);
            drop(server);
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[cfg(feature = "product-image-witness")]
    #[test]
    fn product_preview_view_hint_comes_from_actual_registered_server_serialization() {
        let base = temporary_base("product-view-wire");
        let paths = RuntimePaths::below(&base.join("runtime"));
        let (mut owner, _cutover, calls) = native_owner_fixture(&base);
        owner.batch_coordinator().host_mut().close_registration =
            lifecycle::CloseRegistration::Product;
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let before = calls.load(Ordering::Relaxed);
        let worker = thread::spawn(move || server.serve(Some(1)).unwrap());
        let wire = call(&paths, "capabilities.get", json!({})).unwrap();
        assert_eq!(wire["ok"], true);
        assert_eq!(wire["result"]["connectionCloseView"], "inert-preview-v1");
        for method in developer_connection_close::METHODS {
            assert!(
                wire["result"]["methods"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v == method)
            );
        }
        for method in developer_connection_close::SET_METHODS {
            assert!(
                wire["result"]["methods"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v == method)
            );
        }
        worker.join().unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), before);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(feature = "product-image-witness")]
    #[test]
    fn product_compiled_ordinary_socket_does_not_advertise_or_route_close() {
        let base = temporary_base("ordinary-no-close");
        let paths = RuntimePaths::below(&base.join("runtime"));
        let (owner, _cutover, calls) = native_owner_fixture(&base);
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let instance = server.instance_id.clone();
        let before = calls.load(Ordering::Relaxed);
        let worker = thread::spawn(move || server.serve(Some(5)).unwrap());
        let caps = call(&paths, "capabilities.get", json!({})).unwrap();
        for method in developer_connection_close::METHODS {
            assert!(
                !caps["result"]["methods"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|value| value == method)
            );
            let reply = call(&paths, method, json!({"instanceId": instance})).unwrap();
            assert_eq!(reply["error"]["code"], "unknown_method");
        }
        worker.join().unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), before);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(not(feature = "developer-conditional-close"))]
    #[test]
    fn default_build_has_no_developer_close_socket_method_or_capability() {
        let base = temporary_base("no-dev-close");
        let paths = RuntimePaths::below(&base.join("runtime"));
        let (owner, _cutover, _calls) = native_owner_fixture(&base);
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let worker = thread::spawn(move || server.serve(Some(2)).unwrap());
        let caps = call(&paths, "capabilities.get", json!({})).unwrap();
        assert!(!caps.to_string().contains("development.connections."));
        let response = call(&paths, "development.connections.snapshot", json!({})).unwrap();
        assert_eq!(response["error"]["code"], "unknown_method");
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(all(
        feature = "product-image-witness",
        feature = "t4-manager-actor-service"
    ))]
    #[test]
    fn beta098_combined_features_do_not_create_restore_or_close_authority() {
        let base = temporary_base("beta098-authority");
        let (owner, _, calls) = native_owner_fixture(&base);
        let baseline = fs::read(base.join("config/profiles.json")).unwrap();
        let before = calls.load(Ordering::Relaxed);
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let capabilities = make_request("caps", "capabilities.get", json!({})).unwrap();
        let reply = server.dispatch(&capabilities).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["revision"], 0);
        let methods = reply["result"]["methods"].as_array().unwrap();
        for method in developer_connection_close::METHODS.iter().copied().chain([
            developer_current_restore::METHOD,
            developer_current_restore::BACKUP_METHOD,
            "backup.create",
            "backup.restore",
        ]) {
            assert!(!methods.iter().any(|value| value == method));
        }
        let restore = make_request(
            "restore",
            developer_current_restore::METHOD,
            json!({
                "schema":1,"archive":"/public/nonexistent.ovb","passphrase":"synthetic password",
                "confirmation":"replace-current-private-pair","instanceId":server.instance_id,
                "expectedRevision":0,
            }),
        )
        .unwrap();
        let refused_restore = server.dispatch(&restore).unwrap();
        assert_eq!(refused_restore["error"]["code"], "capability_unavailable");
        assert_eq!(refused_restore["revision"], 0);
        for (method, confirmation) in [
            ("backup.create", "export-current-private-pair"),
            ("backup.restore", "replace-current-private-pair"),
        ] {
            let request = make_request(
                "pair", method,
                json!({"schema":1,"archive":"/public/nonexistent.ovb","passphrase":"synthetic password",
                    "confirmation":confirmation,"instanceId":server.instance_id,
                    "operationId":"pair-no-authority","expectedRevision":0}),
            ).unwrap();
            let refused = server.dispatch(&request).unwrap();
            assert_eq!(refused["error"]["code"], "capability_unavailable");
            assert_eq!(refused["revision"], 0);
        }
        for method in developer_connection_close::METHODS {
            let request =
                make_request("close", method, json!({"instanceId":server.instance_id})).unwrap();
            assert_eq!(
                server.dispatch(&request).unwrap()["error"]["code"],
                "unknown_method"
            );
        }
        assert_eq!(calls.load(Ordering::Relaxed), before);
        assert_eq!(
            fs::read(base.join("config/profiles.json")).unwrap(),
            baseline
        );
        assert!(!base.join("state/omavless/restore-pair.pending").exists());
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(all(
        feature = "product-image-witness",
        feature = "t4-manager-actor-service"
    ))]
    #[test]
    fn beta098_unknown_pair_blocks_close_and_quit_without_host_effects() {
        let base = temporary_base("beta098-pair-block");
        let (mut owner, _, calls) = native_owner_fixture(&base);
        let baseline = fs::read(base.join("config/profiles.json")).unwrap();
        let before = calls.load(Ordering::Relaxed);
        assert!(owner.rust_ownership_available());
        owner.batch_coordinator().host_mut().close_registration =
            lifecycle::CloseRegistration::Product;
        owner.batch_coordinator().record_unknown_pair_for_test();
        assert!(!owner.rust_ownership_available());
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let close = make_request(
            "close",
            "development.connections.snapshot",
            json!({"instanceId":server.instance_id}),
        )
        .unwrap();
        let refused_close = server.dispatch(&close).unwrap();
        assert_eq!(refused_close["ok"], false);
        assert_eq!(refused_close["error"]["code"], "manual_recovery_required");
        assert!(refused_close.get("result").is_none());
        let quit = make_request("quit", "runtime.quit", json!({"instanceId":server.instance_id,"expectedRevision":0,"operationId":"quit-after-unknown"})).unwrap();
        let refused_quit = server.dispatch(&quit).unwrap();
        assert_eq!(refused_quit["ok"], false);
        assert_eq!(refused_quit["error"]["code"], "capability_unavailable");
        assert!(refused_quit.get("result").is_none());
        assert!(!server.quit_requested.load(Ordering::Acquire));
        assert!(!*server.quit_gate.read().unwrap());
        assert_eq!(calls.load(Ordering::Relaxed), before);
        assert_eq!(
            fs::read(base.join("config/profiles.json")).unwrap(),
            baseline
        );
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn socket_and_owner_are_private_and_singleton() {
        let base = temporary_base("owner");
        let paths = RuntimePaths::below(&base);
        let server = RuntimeServer::bind(paths.clone()).unwrap();
        assert_eq!(
            fs::metadata(&paths.directory).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&paths.socket).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(matches!(
            RuntimeServer::bind(paths.clone()),
            Err(RuntimeError::AlreadyRunning)
        ));
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    struct UsageTestTransport {
        started: std::sync::mpsc::SyncSender<()>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl subscription_transport::SubscriptionTransport for UsageTestTransport {
        fn fetch(
            &self,
            _: &str,
        ) -> std::result::Result<
            omavless_domain::subscription_feed::PrivateSubscriptionBody,
            subscription_transport::SubscriptionTransportError,
        > {
            Err(subscription_transport::SubscriptionTransportError::Unavailable)
        }
    }
    impl subscription_batch_work::BudgetedSubscriptionTransport for UsageTestTransport {
        fn fetch_with_budget(
            &self,
            url: &str,
            _: Duration,
        ) -> std::result::Result<
            omavless_domain::subscription_feed::PrivateSubscriptionBody,
            subscription_transport::SubscriptionTransportError,
        > {
            subscription_transport::SubscriptionTransport::fetch(self, url)
        }
        fn fetch_usage_with_budget(
            &self,
            _: &str,
            budget: Duration,
        ) -> std::result::Result<
            subscription_transport::FetchedSubscription,
            subscription_transport::SubscriptionTransportError,
        > {
            assert!(budget <= subscription_usage::DEADLINE);
            self.started.send(()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
            Ok(subscription_transport::FetchedSubscription {
                body: omavless_domain::subscription_feed::PrivateSubscriptionBody::from_bytes(b"vless://11111111-1111-4111-8111-111111111111@192.0.2.1:443?security=none&type=tcp#Example".to_vec()).unwrap(),
                usage: Some(omavless_domain::subscription_metadata::SubscriptionUsage {
                    upload_bytes: 1234567, download_bytes: 2345678, total_bytes: u64::MAX, expiry_unix_seconds: Some(1893456000),
                }),
            })
        }
    }

    #[test]
    fn private_usage_socket_read_does_not_mutate_or_leak_into_ordinary_reads() {
        let base = temporary_base("usage-read");
        let (owner, _, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let baseline = fs::read(base.join("config/profiles.json")).unwrap();
        let (start, started) = std::sync::mpsc::sync_channel(1);
        let (release, wait) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            UsageTestTransport {
                started: start,
                release: Mutex::new(wait),
            },
        );
        let host_baseline = calls.load(Ordering::Relaxed);
        let worker = thread::spawn(move || server.serve(Some(7)).unwrap());
        let usage_paths = paths.clone();
        let usage = thread::spawn(move || {
            call(
                &usage_paths,
                "subscriptions.usage",
                json!({"subscriptionId":SUBSCRIPTION_ID}),
            )
            .unwrap()
        });
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let status = call(&paths, "status.get", json!({})).unwrap();
        let subscriptions = call(&paths, "subscriptions.list", json!({})).unwrap();
        let caps = call(&paths, "capabilities.get", json!({})).unwrap();
        assert!(
            caps["result"]["methods"]
                .as_array()
                .unwrap()
                .contains(&json!("subscriptions.usage"))
        );
        for ordinary in [status, subscriptions, caps] {
            assert!(!ordinary.to_string().contains("1234567"));
            assert!(!ordinary.to_string().contains("expiryUnixSeconds"));
        }
        release.send(()).unwrap();
        let result = usage.join().unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["revision"], 0);
        assert_eq!(result["result"]["usage"]["uploadBytes"], "1234567");
        for private in [
            "private.example",
            "subscription-token",
            "vless://",
            "Example source",
            SUBSCRIPTION_ID,
        ] {
            assert!(!result.to_string().contains(private));
        }
        for params in [
            json!({}),
            json!({"subscriptionId":SUBSCRIPTION_ID,"url":"https://private.example/secret"}),
            json!({"subscriptionId":"invalid-private"}),
        ] {
            let result = call(&paths, "subscriptions.usage", params).unwrap();
            assert_eq!(result["ok"], false);
            assert!(!result.to_string().contains("private.example"));
        }
        worker.join().unwrap();
        assert_eq!(
            fs::read(base.join("config/profiles.json")).unwrap(),
            baseline
        );
        assert_eq!(calls.load(Ordering::Relaxed), host_baseline);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn private_usage_revalidates_revision_ownership_and_url_after_detached_fetch() {
        for change in ["revision", "ownership", "url"] {
            let base = temporary_base("usage-fence");
            let (owner, cutover, _) = native_owner_fixture(&base);
            let (start, started) = std::sync::mpsc::sync_channel(1);
            let (release, wait) = std::sync::mpsc::sync_channel(1);
            let mut server =
                RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
            server.register_native_owner(
                owner,
                UsageTestTransport {
                    started: start,
                    release: Mutex::new(wait),
                },
            );
            let request = make_request(
                "usage",
                "subscriptions.usage",
                json!({"subscriptionId":SUBSCRIPTION_ID}),
            )
            .unwrap();
            thread::scope(|scope| {
                let pending = scope.spawn(|| server.dispatch(&request).unwrap());
                started.recv_timeout(Duration::from_secs(2)).unwrap();
                assert_eq!(
                    server
                        .dispatch(&make_request("status", "status.get", json!({})).unwrap())
                        .unwrap()["ok"],
                    true
                );
                match change {
                    "revision" => {
                        assert_eq!(
                            server
                                .dispatch(
                                    &make_request(
                                        "favorite",
                                        "profiles.favorite",
                                        json!({"profileId":PROFILE_ID,"enabled":true})
                                    )
                                    .unwrap()
                                )
                                .unwrap()["ok"],
                            true
                        );
                    }
                    "ownership" => write_marker(&cutover, OwnershipPhase::Legacy, 2),
                    _ => {
                        let path = base.join("config/profiles.json");
                        let mut store: Value =
                            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                        store["subscriptions"][0]["url"] = json!("https://private.example/changed");
                        fs::write(path, serde_json::to_vec(&store).unwrap()).unwrap();
                    }
                }
                release.send(()).unwrap();
                let result = pending.join().unwrap();
                assert_eq!(result["ok"], false);
                assert!(!result.to_string().contains("1234567"));
            });
            drop(server);
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn private_usage_shares_remote_capacity_and_refuses_before_fetch() {
        let base = temporary_base("usage-capacity");
        let (owner, _, _) = native_owner_fixture(&base);
        let (start, started) = std::sync::mpsc::sync_channel(1);
        let (_, wait) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            UsageTestTransport {
                started: start,
                release: Mutex::new(wait),
            },
        );
        let permits: Vec<_> = (0..remote_fetch::MAX_CONCURRENT_REMOTE_FETCHES)
            .map(|_| server.remote_fetches.try_acquire().unwrap())
            .collect();
        let result = server
            .dispatch(
                &make_request(
                    "usage",
                    "subscriptions.usage",
                    json!({"subscriptionId":SUBSCRIPTION_ID}),
                )
                .unwrap(),
            )
            .unwrap();
        assert_eq!(result["error"]["code"], "busy");
        assert!(started.try_recv().is_err());
        drop(permits);
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    fn fresh_empty_facts() -> lifecycle::NativeLocalObservation {
        lifecycle::NativeLocalObservation {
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
    fn full_quit_seals_mutations_only_after_fenced_disconnect_and_fresh_cleanup() {
        let base = temporary_base("full-quit");
        let (mut owner, _, calls) = native_owner_fixture(&base);
        let mut facts = fresh_empty_facts();
        facts.visible_tun_count = 1; // A foreign TUN must survive Full Quit.
        owner.batch_coordinator().host_mut().fresh_result = Ok(facts);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server = RuntimeServer::bind_with_owner_factory(paths, move |_| Ok(owner)).unwrap();
        let request = make_request(
            "exit",
            "runtime.quit",
            json!({
                "instanceId":server.instance_id,"expectedRevision":0,"operationId":"quit-op"
            }),
        )
        .unwrap();
        let baseline = calls.load(Ordering::Relaxed);
        {
            let _admitted = server.quit_gate.read().unwrap();
            let response = server.dispatch(&request).unwrap();
            assert_eq!(response["error"]["code"], "busy");
            assert_eq!(
                response["error"]["details"],
                json!({"quitAdmission":"not_admitted"})
            );
            assert!(!server.quit_requested.load(Ordering::Acquire));
            assert_eq!(calls.load(Ordering::Relaxed), baseline);
        }
        for (field, value, code) in [
            ("instanceId", json!("previous"), "daemon_restarting"),
            ("expectedRevision", json!(99), "conflict"),
            ("command", json!("private"), "invalid_argument"),
        ] {
            let mut stale = request.clone();
            stale["params"][field] = value;
            assert_eq!(server.dispatch(&stale).unwrap()["error"]["code"], code);
            assert!(!server.quit_requested.load(Ordering::Acquire));
        }
        assert_eq!(calls.load(Ordering::Relaxed), baseline);
        let response = std::thread::scope(|scope| {
            let gate = server.quit_gate.read().unwrap();
            let (started, ready) = std::sync::mpsc::sync_channel(0);
            let server = &server;
            let request = &request;
            let request = scope.spawn(move || {
                started.send(()).unwrap();
                server.dispatch(request).unwrap()
            });
            ready.recv().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(25));
            assert_eq!(calls.load(Ordering::Relaxed), baseline);
            drop(gate);
            request.join().unwrap()
        });
        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(response["result"]["runtimeStopping"], true);
        assert!(server.quit_requested.load(Ordering::Acquire));
        let after = calls.load(Ordering::Relaxed);
        for method in [
            "connection.connect",
            "subscriptions.refresh",
            "subscriptions.probe",
            "status.get",
        ] {
            assert_eq!(
                server
                    .dispatch(&make_request("after", method, json!({})).unwrap())
                    .unwrap()["error"]["code"],
                "daemon_restarting"
            );
        }
        assert_eq!(calls.load(Ordering::Relaxed), after);
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    #[cfg(feature = "product-private-restore")]
    fn product_restore_socket_refuses_every_developer_restore_route_before_parsing() {
        let base = temporary_base("product-restore-dev-refusal");
        let (mut owner, cutover, calls) = native_owner_fixture(&base);
        let effects = Arc::clone(&owner.batch_coordinator().host_mut().lifecycle_effects);
        let before_effects = effects.load(Ordering::Relaxed);
        let before_calls = calls.load(Ordering::Relaxed);
        let store = base.join("config/profiles.json");
        let desired = base.join("state/omavless/desired.json");
        let before_store = fs::read(&store).unwrap();
        let before_desired = fs::read(&desired).unwrap();
        let server = RuntimeServer::bind_with_owner_factory(
            RuntimePaths::below(&base.join("runtime")),
            move |_| Ok(owner),
        )
        .unwrap();
        let capabilities = make_request("caps", "capabilities.get", json!({})).unwrap();
        let before = server.dispatch(&capabilities).unwrap();
        assert_eq!(before["revision"], 0);
        assert_eq!(before["result"]["runtimeOwnership"], true);
        assert!(
            before["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .all(|method| {
                    method
                        .as_str()
                        .is_some_and(|name| !name.starts_with("developer."))
                })
        );
        for method in [
            "developer.restore_current",
            "developer.backup_current",
            "developer.pause_current_intent",
            "developer.abort_current_intent",
            "developer.cut_current_first_rename",
            "developer.cut_current_terminal",
            "developer.abort_current_after_retirement_cut",
            "developer.cut_current_committed_retirement",
            "developer.cut_current_committed_ticket",
            "developer.cut_current_committed_complete",
        ] {
            let (mut caller, mut peer) = UnixStream::pair().unwrap();
            caller
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request = make_request("disabled", method, json!({})).unwrap();
            write_unary_frame(
                &mut caller,
                &encode_request(&request).unwrap(),
                FrameKind::Request,
            )
            .unwrap();
            caller.shutdown(std::net::Shutdown::Write).unwrap();
            server.handle(&mut peer).unwrap();
            peer.shutdown(std::net::Shutdown::Write).unwrap();
            let response =
                decode_response(&read_unary_frame(&mut caller, FrameKind::Response).unwrap())
                    .unwrap();
            assert_eq!(
                response["error"]["code"], "capability_unavailable",
                "{method}"
            );
            assert_eq!(response["error"]["retryable"], false);
            assert_eq!(response["revision"], before["revision"]);
        }
        assert_eq!(server.dispatch(&capabilities).unwrap(), before);
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        assert_eq!(effects.load(Ordering::Relaxed), before_effects);
        assert_eq!(fs::read(store).unwrap(), before_store);
        assert_eq!(fs::read(desired).unwrap(), before_desired);
        assert!(!crate::restore_staging_candidate::staging_pending_at(
            &cutover.state_directory
        ));
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn full_quit_with_damaged_catalog_still_requires_independent_clean_host_proof() {
        for foreign_core in [false, true] {
            let base = temporary_base("quit-damaged-catalog");
            let (mut owner, _, _) = native_owner_fixture(&base);
            let mut facts = fresh_empty_facts();
            facts.visible_mihomo_count = u8::from(foreign_core);
            owner.batch_coordinator().host_mut().fresh_result = Ok(facts);
            let server = RuntimeServer::bind_with_owner_factory(
                RuntimePaths::below(&base.join("runtime")),
                move |_| Ok(owner),
            )
            .unwrap();
            let connected = server.dispatch(&make_request("connect", "connection.connect", json!({
                "profileId":PROFILE_ID,"expectedRevision":0,"operationId":"before-damage"
            })).unwrap()).unwrap();
            assert_eq!(connected["ok"], true, "{connected}");
            let store = base.join("config/profiles.json");
            fs::write(&store, b"invalid catalog").unwrap();
            let request = make_request("quit", "runtime.quit", json!({
                "instanceId":server.instance_id,"expectedRevision":1,"operationId":"quit-damaged"
            })).unwrap();
            let response = server.dispatch(&request).unwrap();
            assert_eq!(response["ok"], !foreign_core, "{response}");
            assert_eq!(server.quit_requested.load(Ordering::Acquire), !foreign_core);
            assert_eq!(fs::read(store).unwrap(), b"invalid catalog");
            let desired: Value = serde_json::from_slice(
                &fs::read(base.join("state/omavless/desired.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(desired["connected"], false);
            drop(server);
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn full_quit_uncertain_cleanup_keeps_runtime_and_ui_recovery_path_alive() {
        let base = temporary_base("full-quit-uncertain");
        let (owner, _, _) = native_owner_fixture(&base);
        // Fixture defaults to unavailable fresh facts: never interpret as zero.
        let server = RuntimeServer::bind_with_owner_factory(
            RuntimePaths::below(&base.join("runtime")),
            move |_| Ok(owner),
        )
        .unwrap();
        let response = server
            .dispatch(
                &make_request(
                    "quit",
                    "runtime.quit",
                    json!({
                        "instanceId":server.instance_id,"expectedRevision":0,"operationId":"quit-op"
                    }),
                )
                .unwrap(),
            )
            .unwrap();
        assert_eq!(response["error"]["code"], "manual_recovery_required");
        assert!(!server.quit_requested.load(Ordering::Acquire));
        assert_eq!(
            server
                .dispatch(&make_request("status", "status.get", json!({})).unwrap())
                .unwrap()["ok"],
            true
        );
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn relaunch_readiness_uses_real_native_dispatch_schema_not_invented_status_identity() {
        let base = temporary_base("relaunch-real-schema");
        let (owner, _, _) = native_owner_fixture(&base);
        let server = RuntimeServer::bind_with_owner_factory(
            RuntimePaths::below(&base.join("runtime")),
            move |_| Ok(owner),
        )
        .unwrap();
        let hello = || {
            server
                .dispatch(&make_request("hello", "system.hello", json!({"versions":[1]})).unwrap())
                .unwrap()
        };
        let before = hello();
        let status = server
            .dispatch(&make_request("status", "status.get", json!({})).unwrap())
            .unwrap();
        let after = hello();
        assert!(status["result"]["instanceId"].is_null());
        let pid = i32::try_from(std::process::id()).unwrap();
        assert!(crate::runtime_relaunch::ready_triplet(
            &(before, pid),
            &(status, pid),
            &(after, pid)
        ));
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn full_quit_connected_socket_exits_successfully_and_releases_owner_without_external_signal() {
        let base = temporary_base("full-quit-socket");
        let (mut owner, _, _) = native_owner_fixture(&base);
        owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve_until(&AtomicBool::new(false)).unwrap());
        let connected = call(&paths,"connection.connect",json!({"profileId":PROFILE_ID,"mode":"rule","operationId":"connect-op","expectedRevision":0})).unwrap();
        assert_eq!(connected["ok"], true, "{connected}");
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let response = call(
            &paths,
            "runtime.quit",
            json!({"instanceId":hello["result"]["instanceId"],
            "expectedRevision":hello["revision"],"operationId":"quit-op"}),
        )
        .unwrap();
        assert_eq!(response["ok"], true, "{response}");
        worker.join().unwrap();
        assert!(!paths.socket.exists());
        let replacement = RuntimeServer::bind(paths).unwrap();
        drop(replacement);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn native_mutations_revoke_probe_lease_but_invalid_or_stale_input_does_not() {
        let base = temporary_base("auxiliary-admission");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let slot = Arc::<auxiliary_core::AuxiliarySlot>::default();
        owner.batch_coordinator().host_mut().auxiliary = Some(Arc::clone(&slot));
        let server = RuntimeServer::bind_with_owner_factory(
            RuntimePaths::below(&base.join("runtime")),
            move |_| Ok(owner),
        )
        .unwrap();
        let lease = slot.reserve().unwrap();
        let bad = make_request(
            "invalid",
            "connection.disconnect",
            json!({"private":"do not echo"}),
        )
        .unwrap();
        assert_eq!(server.dispatch(&bad).unwrap()["ok"], false);
        assert!(!lease.cancelled());
        let stale = make_request(
            "stale",
            "routing.set_mode",
            json!({"mode":"global", "operationId":"stale", "expectedRevision":99}),
        )
        .unwrap();
        assert_eq!(
            server.dispatch(&stale).unwrap()["error"]["code"],
            "conflict"
        );
        assert!(!lease.cancelled());
        let change = make_request(
            "mode",
            "routing.set_mode",
            json!({"mode":"global", "operationId":"change", "expectedRevision":0}),
        )
        .unwrap();
        assert_eq!(server.dispatch(&change).unwrap()["ok"], true);
        assert!(lease.cancelled());
        assert!(slot.mutation_safe());
        let next = slot.reserve().unwrap();
        drop(lease);
        assert!(!next.cancelled());
        assert_eq!(server.dispatch(&change).unwrap()["ok"], true);
        assert!(!next.cancelled()); // replay cannot cancel a later probe
        drop(server);
        assert!(next.cancelled());
        drop(next);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn auxiliary_reap_does_not_hold_dispatcher_or_hide_status() {
        let base = temporary_base("auxiliary-reap");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let slot = Arc::<auxiliary_core::AuxiliarySlot>::default();
        owner.batch_coordinator().host_mut().auxiliary = Some(Arc::clone(&slot));
        let server = Arc::new(
            RuntimeServer::bind_with_owner_factory(
                RuntimePaths::below(&base.join("runtime")),
                move |_| Ok(owner),
            )
            .unwrap(),
        );
        let scratch = crate::test_temp::directory("aux-reap").unwrap();
        let config = scratch.join("config.yaml");
        fs::write(&config, "mode: rule\n").unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        let tool = scratch.join("synthetic-core");
        fs::write(&tool, "#!/bin/sh\ntrap '' TERM\nexec /usr/bin/sleep 60\n").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
        thread::sleep(Duration::from_millis(20));
        let lease = slot.reserve().unwrap();
        lease
            .spawn(&tool, &scratch, &config, &scratch.join("controller.sock"))
            .unwrap();
        let pid = lease.pid().unwrap();
        // Let the synthetic child install its deliberate TERM refusal.
        thread::sleep(Duration::from_millis(40));
        let worker_server = Arc::clone(&server);
        let worker = thread::spawn(move || {
            worker_server
                .dispatch(
                    &make_request(
                        "mode",
                        "routing.set_mode",
                        json!({"mode":"global", "operationId":"drain-first", "expectedRevision":0}),
                    )
                    .unwrap(),
                )
                .unwrap()
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !lease.cancelled() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        assert!(lease.cancelled());
        assert!(slot.verified_pid().is_err()); // drain is still outside dispatcher
        let started = std::time::Instant::now();
        let status = server
            .dispatch(&make_request("status", "status.get", json!({})).unwrap())
            .unwrap();
        assert_eq!(status["ok"], true);
        assert!(started.elapsed() < Duration::from_millis(200));
        let mutation = worker.join().unwrap();
        // Distinguish dispatcher responsiveness from post-drain mutation
        // failure. Emit only the stable public code, never private payloads.
        assert_eq!(
            mutation["ok"], true,
            "post-drain mutation failed: {:?}",
            mutation["error"]["code"]
        );
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        assert!(slot.mutation_safe());
        drop(lease);
        drop(server);
        fs::remove_dir_all(scratch).unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn plugin_profile_import_is_fenced_replayed_once_and_never_replaces() {
        let base = temporary_base("plugin-profile-import");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let effects = Arc::clone(&owner.batch_coordinator().host_mut().lifecycle_effects);
        let desired_path = DesiredPaths::below(&base.join("state")).file;
        let desired_before = fs::read(&desired_path).unwrap();
        let store_path = base.join("config/profiles.json");
        let original = fs::read(&store_path).unwrap();
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(9)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let params = json!({"instanceId":hello["result"]["instanceId"], "expectedRevision":hello["revision"], "operationId":"new-profile", "action":"profile-import", "name":"Private imported label", "input":"trojan://synthetic-password@203.0.113.1:443"});
        let mut stale = params.clone();
        stale["instanceId"] = json!("old-instance");
        assert_eq!(
            call_plugin_action(&paths, stale).unwrap()["error"]["code"],
            "daemon_restarting"
        );
        let mut stale = params.clone();
        stale["expectedRevision"] = json!(999);
        assert_eq!(
            call_plugin_action(&paths, stale).unwrap()["error"]["code"],
            "conflict"
        );
        assert_eq!(fs::read(&store_path).unwrap(), original);
        let applied = call_plugin_action(&paths, params.clone()).unwrap();
        assert_eq!(applied["ok"], true);
        assert_eq!(
            applied["result"],
            json!({"schemaVersion":1,"instanceId":params["instanceId"],"operationId":"new-profile","action":"profile-import","applied":true})
        );
        let committed = fs::read(&store_path).unwrap();
        let store: Value = serde_json::from_slice(&committed).unwrap();
        assert_eq!(store["profiles"].as_array().unwrap().len(), 2);
        assert_eq!(
            store["profiles"][0],
            serde_json::from_slice::<Value>(&original).unwrap()["profiles"][0]
        );
        let replay = call_plugin_action(&paths, params.clone()).unwrap();
        assert_eq!(replay["result"], applied["result"]);
        assert_eq!(replay["revision"], applied["revision"]);
        let canonical = plugin_action::parse(
            &make_request("canonical", "plugin.action", params.clone()).unwrap(),
        )
        .unwrap()
        .canonical;
        let canonical_replay =
            call(&paths, "profiles.import", canonical["params"].clone()).unwrap();
        assert_eq!(canonical_replay["ok"], true);
        assert_eq!(canonical_replay["revision"], applied["revision"]);
        let mut collision = params.clone();
        collision["name"] = json!("Different label");
        assert_eq!(
            call_plugin_action(&paths, collision).unwrap()["error"]["code"],
            "conflict"
        );
        let mut duplicate = params.clone();
        duplicate["operationId"] = json!("duplicate-profile");
        duplicate["expectedRevision"] = applied["revision"].clone();
        let duplicate = call_plugin_action(&paths, duplicate).unwrap();
        assert_eq!(duplicate["ok"], false);
        assert_eq!(duplicate["revision"], applied["revision"]);
        let mut invalid = params;
        invalid["input"] = json!("https://private.example/subscription-token");
        let invalid = call(&paths, "plugin.action", invalid).unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        for response in [&applied, &replay, &duplicate, &invalid] {
            let text = response.to_string();
            for private in [
                "Private imported label",
                "synthetic-password",
                "203.0.113.1",
                "subscription-token",
            ] {
                assert!(!text.contains(private));
            }
        }
        worker.join().unwrap();
        assert_eq!(fs::read(&store_path).unwrap(), committed);
        assert_eq!(fs::read(&desired_path).unwrap(), desired_before);
        assert_eq!(effects.load(Ordering::Relaxed), 0);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn rejected_import_reasons_cross_the_real_owner_socket_without_store_or_host_effects() {
        let base = temporary_base("import-reason-wire");
        let (mut owner, _, calls) = native_owner_fixture(&base);
        let effects = Arc::clone(&owner.batch_coordinator().host_mut().lifecycle_effects);
        let baseline = calls.load(Ordering::Relaxed);
        let store = base.join("config/profiles.json");
        let before = fs::read(&store).unwrap();
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(5)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let input = "vless://11111111-1111-4111-8111-111111111111@fixture.invalid:443?security=none&type=tcp&fm=synthetic-private";
        for (method, params) in [
            ("imports.classify", json!({"input":input})),
            ("profiles.import", json!({"name":"Synthetic","input":input})),
            (
                "plugin.action",
                json!({"instanceId":hello["result"]["instanceId"],
                "operationId":"rejected-input","expectedRevision":0,"action":"profile-import","name":"Synthetic","input":input}),
            ),
        ] {
            let response = call(&paths, method, params).unwrap();
            assert_eq!(response["ok"], false);
            assert_eq!(response["revision"], 0);
            assert_eq!(response["error"]["code"], "invalid_argument");
            assert_eq!(
                response["error"]["details"],
                json!({"importReasons":{"unsupported_field":1}})
            );
            let text = response.to_string();
            for private in ["fixture.invalid", "synthetic-private", "11111111", "fm"] {
                assert!(!text.contains(private));
            }
        }
        // A malformed envelope/name is not blamed on the profile payload.
        let response = call(&paths, "profiles.import", json!({"name":"","input":input})).unwrap();
        assert!(response["error"].get("details").is_none());
        worker.join().unwrap();
        assert_eq!(fs::read(&store).unwrap(), before);
        assert_eq!(effects.load(Ordering::Relaxed), 0);
        assert_eq!(calls.load(Ordering::Relaxed), baseline);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn local_bundle_preview_and_plugin_confirm_are_bound_atomic_and_effect_free() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let base = temporary_base("bundle-owner");
        let (mut owner, _, calls) = native_owner_fixture(&base);
        let effects = Arc::clone(&owner.batch_coordinator().host_mut().lifecycle_effects);
        let baseline = calls.load(Ordering::Relaxed);
        let store_path = base.join("config/profiles.json");
        let original = fs::read(&store_path).unwrap();
        let desired_path = DesiredPaths::below(&base.join("state")).file;
        let desired_before = fs::read(&desired_path).unwrap();
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker = thread::spawn(move || server.serve_until(&worker_stop).unwrap());
        let first = "trojan://synthetic-password@203.0.113.1:443#First";
        let second = "trojan://second-password@203.0.113.2:443#Second";
        let raw = format!("{first}\n{second}\n{first}\nvless://bad");
        let preview = call(&paths, "imports.classify", json!({"input":raw})).unwrap();
        assert_eq!(preview["ok"], true);
        assert_eq!(preview["result"]["kind"], "bundle");
        assert_eq!(
            preview["result"]["counts"],
            json!({"accepted":2,"duplicates":1,"skipped":1})
        );
        let encoded = STANDARD.encode(&raw);
        let encoded_preview = call(&paths, "imports.classify", json!({"input":encoded})).unwrap();
        assert_eq!(
            encoded_preview["result"]["counts"],
            preview["result"]["counts"]
        );
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let params = json!({"action":"profile-bundle-import", "instanceId":hello["result"]["instanceId"],
            "expectedRevision":preview["revision"], "operationId":"bundle",
            "input":raw, "previewFingerprint":preview["result"]["previewFingerprint"]});
        assert_eq!(fs::read(&store_path).unwrap(), original);
        for (field, value, code) in [
            ("instanceId", json!("old-instance"), "daemon_restarting"),
            ("expectedRevision", json!(999), "conflict"),
            ("input", json!(encoded), "conflict"),
        ] {
            let mut stale = params.clone();
            stale[field] = value;
            stale["operationId"] = json!(format!("stale-{field}"));
            assert_eq!(
                call_plugin_action(&paths, stale).unwrap()["error"]["code"],
                code
            );
        }
        // A valid external byte edit does not advance the in-memory revision.
        // It must nevertheless invalidate the exact preview before any write.
        let mut external = original.clone();
        external.push(b'\n');
        fs::write(&store_path, &external).unwrap();
        let mut stale = params.clone();
        stale["operationId"] = json!("external-edit");
        assert_eq!(
            call_plugin_action(&paths, stale).unwrap()["error"]["code"],
            "conflict"
        );
        assert_eq!(fs::read(&store_path).unwrap(), external);
        fs::write(&store_path, &original).unwrap();
        let applied = call_plugin_action(&paths, params.clone()).unwrap();
        assert_eq!(applied["ok"], true);
        assert_eq!(applied["revision"], 1);
        let committed = fs::read(&store_path).unwrap();
        let result: Value = serde_json::from_slice(&committed).unwrap();
        let before: Value = serde_json::from_slice(&original).unwrap();
        assert_eq!(result["profiles"].as_array().unwrap().len(), 3);
        assert_eq!(result["profiles"][0], before["profiles"][0]);
        for key in [
            "activeId",
            "lastId",
            "subscriptions",
            "startup",
            "routingPreset",
            "customRules",
        ] {
            assert_eq!(result[key], before[key]);
        }
        assert_eq!(
            fs::metadata(&store_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let replay = call_plugin_action(&paths, params.clone()).unwrap();
        assert_eq!(replay["result"], applied["result"]);
        assert_eq!(replay["revision"], applied["revision"]);
        let canonical = plugin_action::parse(
            &make_request("canonical", "plugin.action", params.clone()).unwrap(),
        )
        .unwrap()
        .canonical;
        assert_eq!(
            call(&paths, "profiles.importBundle", canonical["params"].clone()).unwrap()["ok"],
            true
        );
        let mut collision = params.clone();
        collision["previewFingerprint"] = json!("b".repeat(64));
        assert_eq!(
            call_plugin_action(&paths, collision).unwrap()["error"]["code"],
            "conflict"
        );
        // All-existing profiles are a successful no-op, with no revision bump.
        let duplicate_input = STANDARD.encode(first);
        let duplicates =
            call(&paths, "imports.classify", json!({"input":duplicate_input})).unwrap();
        assert_eq!(
            duplicates["result"]["counts"],
            json!({"accepted":0,"duplicates":1,"skipped":0})
        );
        let noop = call_plugin_action(
            &paths,
            json!({"action":"profile-bundle-import", "instanceId":params["instanceId"],
            "expectedRevision":1,"operationId":"bundle-noop","input":duplicate_input,
            "previewFingerprint":duplicates["result"]["previewFingerprint"]}),
        )
        .unwrap();
        assert_eq!(noop["ok"], true);
        assert_eq!(noop["revision"], 1);
        for input in [
            "proxies:\nprivate-token",
            "trojan://synthetic-password@bad\nhttps://synthetic.invalid/feed",
        ] {
            let invalid = call(&paths, "imports.classify", json!({"input":input})).unwrap();
            assert_eq!(invalid["error"]["code"], "invalid_argument");
            let invalid = call(&paths, "profiles.importBundle", json!({"input":input,
                "operationId":format!("invalid-{}",input.len()), "expectedRevision":1,
                "previewFingerprint":profile_bundle_protocol::fingerprint(std::str::from_utf8(&committed).unwrap(), input)})).unwrap();
            assert_eq!(invalid["ok"], false);
            assert!(!invalid.to_string().contains("private-token"));
        }
        // The pre-existing ordinary single-link route still classifies as profile.
        assert_eq!(
            call(&paths, "imports.classify", json!({"input":first})).unwrap()["result"]["kind"],
            "profile"
        );
        assert_eq!(fs::read(&store_path).unwrap(), committed);
        assert_eq!(fs::read(&desired_path).unwrap(), desired_before);
        assert_eq!(calls.load(Ordering::Relaxed), baseline);
        assert_eq!(effects.load(Ordering::Relaxed), 0);
        for response in [preview, encoded_preview, applied, replay, duplicates, noop] {
            for secret in [
                "synthetic-password",
                "second-password",
                "203.0.113.1",
                "trojan://",
                "First",
            ] {
                assert!(!response.to_string().contains(secret));
            }
        }
        stop.store(true, Ordering::Release);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn plugin_custom_rules_are_instance_fenced_and_replay_safe() {
        let base = temporary_base("plugin-custom-rules");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let effects = Arc::clone(&owner.batch_coordinator().host_mut().lifecycle_effects);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let desired_path = DesiredPaths::below(&base.join("state")).file;
        let desired = fs::read(&desired_path).unwrap();
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(8)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let params = json!({"instanceId":hello["result"]["instanceId"],"expectedRevision":hello["revision"],"operationId":"add-rule","action":"custom-rule-add","kind":"suffix","routeAction":"direct","value":"private.example"});
        let mut stale = params.clone();
        stale["instanceId"] = json!("old-instance");
        assert_eq!(
            call_plugin_action(&paths, stale).unwrap()["error"]["code"],
            "daemon_restarting"
        );
        let mut stale = params.clone();
        stale["expectedRevision"] = json!(999);
        assert_eq!(
            call_plugin_action(&paths, stale).unwrap()["error"]["code"],
            "conflict"
        );
        let added = call_plugin_action(&paths, params.clone()).unwrap();
        assert_eq!(added["ok"], true);
        assert!(!added.to_string().contains("private.example"));
        let replay = call_plugin_action(&paths, params).unwrap();
        assert_eq!(replay["result"], added["result"]);
        assert_eq!(replay["revision"], added["revision"]);
        let rules = call(&paths, "routing.custom_rules.list", json!({})).unwrap();
        assert_eq!(rules["result"]["rules"].as_array().unwrap().len(), 1);
        let delete = json!({"instanceId":hello["result"]["instanceId"],"expectedRevision":added["revision"],"operationId":"delete-rule","action":"custom-rule-delete","ruleId":rules["result"]["rules"][0]["id"]});
        let deleted = call_plugin_action(&paths, delete.clone()).unwrap();
        assert_eq!(deleted["ok"], true);
        assert_eq!(
            call_plugin_action(&paths, delete).unwrap()["revision"],
            deleted["revision"]
        );
        worker.join().unwrap();
        assert_eq!(effects.load(Ordering::Relaxed), 0);
        assert_eq!(fs::read(&desired_path).unwrap(), desired);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn plugin_profile_actions_use_shared_fencing_replay_and_safe_results() {
        let base = temporary_base("plugin-profile-actions");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let effects = Arc::clone(&owner.batch_coordinator().host_mut().lifecycle_effects);
        assert_eq!(effects.load(Ordering::Relaxed), 0);
        // Periodic reconciliation may observe even when all actions are
        // store-only. Count prepare/start/commit/stop/discard, not observations.
        let desired_path = DesiredPaths::below(&base.join("state")).file;
        let desired_before = fs::read(&desired_path).unwrap();
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(25)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let store_path = base.join("config/profiles.json");
        let mut revision = hello["revision"].clone();
        for (index, action, extra) in [
            (0, "profile-rename", json!({"name":"Private renamed label"})),
            (1, "profile-favorite", json!({"enabled":true})),
            (
                2,
                "profile-replace",
                json!({"name":"Private replacement label","input":"trojan://synthetic-password@203.0.113.1:443"}),
            ),
            (3, "profile-delete", json!({})),
        ] {
            let mut params = json!({"instanceId":hello["result"]["instanceId"],"expectedRevision":revision,"operationId":format!("profile-action-{index}"),"action":action,"profileId":PROFILE_ID});
            params
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let before = fs::read(&store_path).unwrap();
            let mut stale = params.clone();
            stale["instanceId"] = json!("previous-instance");
            assert_eq!(
                call_plugin_action(&paths, stale).unwrap()["error"]["code"],
                "daemon_restarting"
            );
            let mut stale = params.clone();
            stale["expectedRevision"] = json!(999);
            assert_eq!(
                call_plugin_action(&paths, stale).unwrap()["error"]["code"],
                "conflict"
            );
            assert_eq!(fs::read(&store_path).unwrap(), before);
            let applied = call_plugin_action(&paths, params.clone()).unwrap();
            assert_eq!(applied["ok"], true);
            assert_eq!(
                applied["result"],
                json!({"schemaVersion":1,"instanceId":params["instanceId"],"operationId":params["operationId"],"action":action,"applied":true})
            );
            let after = fs::read(&store_path).unwrap();
            assert_ne!(after, before);
            if action == "profile-replace" {
                let store: Value = serde_json::from_slice(&after).unwrap();
                assert_eq!(store["profiles"].as_array().unwrap().len(), 1);
                assert_eq!(store["profiles"][0]["id"], PROFILE_ID);
                assert_eq!(store["profiles"][0]["name"], "Private replacement label");
                assert_eq!(
                    store["profiles"][0]["uri"],
                    "trojan://synthetic-password@203.0.113.1:443"
                );
                assert_eq!(store["profiles"][0]["favorite"], true);
            }
            let replay = call_plugin_action(&paths, params.clone()).unwrap();
            assert_eq!(replay["result"], applied["result"]);
            assert_eq!(replay["revision"], applied["revision"]);
            // Same ID through canonical API shares the same coordinator cache.
            let canonical = plugin_action::parse(
                &make_request("canonical", "plugin.action", params.clone()).unwrap(),
            )
            .unwrap()
            .canonical;
            assert_eq!(
                call(
                    &paths,
                    canonical["method"].as_str().unwrap(),
                    canonical["params"].clone()
                )
                .unwrap()["revision"],
                applied["revision"]
            );
            params["profileId"] = json!("00000000-0000-4000-8000-000000000002");
            assert_eq!(
                call_plugin_action(&paths, params).unwrap()["error"]["code"],
                "conflict"
            );
            assert_eq!(fs::read(&store_path).unwrap(), after);
            assert_eq!(effects.load(Ordering::Relaxed), 0);
            assert_eq!(fs::read(&desired_path).unwrap(), desired_before);
            revision = applied["revision"].clone();
        }
        worker.join().unwrap();
        assert_eq!(effects.load(Ordering::Relaxed), 0);
        assert_eq!(fs::read(&desired_path).unwrap(), desired_before);
        let store: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        assert!(store["profiles"].as_array().unwrap().is_empty());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn plugin_action_socket_fences_instance_revision_and_replays_exactly() {
        let base = temporary_base("plugin-actions");
        let (owner, _, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let baseline = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(7)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let mut params = json!({"instanceId":hello["result"]["instanceId"],"expectedRevision":hello["revision"],"operationId":"plugin-operation","action":"connect","profileId":PROFILE_ID,"mode":"rule"});
        let mut stale = params.clone();
        stale["instanceId"] = json!("previous-daemon");
        let response = call_plugin_action(&paths, stale).unwrap();
        assert_eq!(response["error"]["code"], "daemon_restarting");
        assert_eq!(calls.load(Ordering::Relaxed), baseline);
        let mut conflict = params.clone();
        conflict["expectedRevision"] = json!(999);
        assert_eq!(
            call_plugin_action(&paths, conflict).unwrap()["error"]["code"],
            "conflict"
        );
        assert_eq!(calls.load(Ordering::Relaxed), baseline);
        let applied = call_plugin_action(&paths, params.clone()).unwrap();
        assert_eq!(applied["ok"], true);
        assert_eq!(
            applied["result"],
            json!({"schemaVersion":1,"instanceId":hello["result"]["instanceId"],"operationId":"plugin-operation","action":"connect","applied":true})
        );
        let after = calls.load(Ordering::Relaxed);
        let replay = call_plugin_action(&paths, params.clone()).unwrap();
        assert_eq!(replay["result"], applied["result"]);
        assert_eq!(replay["revision"], applied["revision"]);
        assert_eq!(calls.load(Ordering::Relaxed), after);
        params["mode"] = json!("global");
        assert_eq!(
            call_plugin_action(&paths, params).unwrap()["error"]["code"],
            "conflict"
        );
        assert_eq!(calls.load(Ordering::Relaxed), after);
        assert_eq!(call_plugin_action(&paths, json!({"instanceId":hello["result"]["instanceId"],"operationId":"plugin-disconnect","expectedRevision":applied["revision"],"action":"disconnect"})).unwrap()["ok"], true);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn verified_forced_stop_replays_over_the_socket_without_repeating_cleanup() {
        check_stop_socket(false, false);
    }

    #[test]
    fn unverified_forced_stop_replays_as_recovery_required_at_committed_off_revision() {
        check_stop_socket(false, true);
    }

    #[test]
    fn unverified_orderly_stop_preserves_graceful_exit_and_replays_recovery() {
        check_stop_socket(true, true);
    }

    fn check_stop_socket(graceful: bool, unverified: bool) {
        let base = temporary_base("stop-replay");
        let (mut owner, _, calls) = native_owner_fixture(&base);
        let host = owner.batch_coordinator().host_mut();
        host.stop_outcome = Some(core::StopOutcome { graceful });
        host.stop_cleanup_unverified
            .store(unverified, Ordering::Release);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(5)).unwrap());

        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let instance = &hello["result"]["instanceId"];
        let started = call_plugin_action(
            &paths,
            json!({"instanceId":instance,
            "expectedRevision":hello["revision"],"operationId":"start-stop-replay",
            "action":"connect","profileId":PROFILE_ID,"mode":"rule"}),
        )
        .unwrap();
        assert_eq!(started["ok"], true);
        let stop = json!({"instanceId":instance,"expectedRevision":started["revision"],
            "operationId":"original-stop","action":"disconnect"});
        let applied = call_plugin_action(&paths, stop.clone()).unwrap();
        let after = calls.load(Ordering::Relaxed);
        let replay = call_plugin_action(&paths, stop.clone()).unwrap();
        let mut stale = stop;
        stale["operationId"] = json!("different-stop");
        let rejected = call_plugin_action(&paths, stale).unwrap();
        worker.join().unwrap();
        let desired = crate::desired::read_desired(
            &DesiredPaths::below(&base.join("state")),
            Uid::current().as_raw(),
        )
        .unwrap();
        fs::remove_dir_all(base).unwrap();

        assert!(!desired.connected);
        assert_eq!(
            applied["revision"],
            started["revision"].as_u64().unwrap() + 1
        );
        assert_eq!(applied["ok"], !unverified);
        if unverified {
            assert_eq!(applied["error"]["code"], "manual_recovery_required");
            assert_eq!(
                applied["error"]["details"],
                json!({"stopGraceful":graceful})
            );
            assert_eq!(replay["error"], applied["error"]);
        } else {
            assert_eq!(applied["result"]["stopGraceful"], graceful);
            assert_eq!(replay["result"], applied["result"]);
        }
        assert_eq!(replay["revision"], applied["revision"]);
        assert_eq!(rejected["error"]["code"], "conflict");
        assert_eq!(calls.load(Ordering::Relaxed), after);
    }

    #[test]
    fn semantic_lifecycle_wait_is_bounded_and_method_specific() {
        for method in [
            "connection.connect",
            "connection.disconnect",
            "routing.set_mode",
        ] {
            assert!(is_semantic_lifecycle_method(method));
            assert_eq!(
                semantic_lifecycle_timeout(method),
                Some(Duration::from_secs(120))
            );
        }
        for method in ["status.get", "profiles.import", "plugin.action", "unknown"] {
            assert!(!is_semantic_lifecycle_method(method));
            assert_eq!(semantic_lifecycle_timeout(method), None);
        }
        // No pathname socket is bound by this method-classification control.
        let root = crate::test_temp::directory("semantic-lif").unwrap();
        let missing = RuntimePaths::below(&root);
        assert_eq!(
            call_semantic_lifecycle(&missing, "status.get", json!({})),
            Err(RuntimeError::Protocol)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn revision_bound_socket_stop_cannot_interrupt_a_dispatcher_owned_connect() {
        use std::io::Read;
        use std::sync::mpsc::sync_channel;
        for reconnect in [false, true] {
            let base = temporary_base("serial-stop");
            let (mut owner, _, _) = native_owner_fixture(&base);
            let (entered_tx, entered_rx) = sync_channel(1);
            let (release_tx, release_rx) = sync_channel(1);
            let mut first_start = true;
            owner.batch_coordinator().host_mut().on_start = Some(Box::new(move || {
                if std::mem::take(&mut first_start) && reconnect {
                    return Ok(());
                }
                entered_tx.send(()).map_err(|_| HostStepError::Start)?;
                release_rx
                    .recv_timeout(Duration::from_secs(5))
                    .map_err(|_| HostStepError::Start)
            }));
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker =
                thread::spawn(move || server.serve(Some(4 + usize::from(reconnect))).unwrap());
            let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
            let instance = &hello["result"]["instanceId"];
            let revision = if reconnect {
                let first = call_plugin_action(
                    &paths,
                    json!({"instanceId":instance,
                    "expectedRevision":hello["revision"],"operationId":"first-connect",
                    "action":"connect","profileId":PROFILE_ID,"mode":"rule"}),
                )
                .unwrap();
                assert_eq!(first["ok"], true);
                first["revision"].as_u64().unwrap()
            } else {
                hello["revision"].as_u64().unwrap()
            };
            let connect = json!({"instanceId":instance,"expectedRevision":revision,
                "operationId":"held-connect","action":"connect","profileId":PROFILE_ID,
                "mode":"global"});
            let sender_paths = paths.clone();
            let original =
                thread::spawn(move || call_plugin_action(&sender_paths, connect).unwrap());
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

            let stop = make_request(
                "queued-stop",
                "plugin.action",
                json!({
                    "instanceId":instance,"expectedRevision":revision,"operationId":"queued-stop",
                    "action":"disconnect"
                }),
            )
            .unwrap();
            let mut peer = UnixStream::connect(&paths.socket).unwrap();
            let frame = encode_request(&stop).unwrap();
            write_unary_frame(&mut peer, &frame, FrameKind::Request).unwrap();
            peer.shutdown(std::net::Shutdown::Write).unwrap();
            peer.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            let before_release = peer.read(&mut [0u8]);
            release_tx.send(()).unwrap();
            assert!(before_release.is_err_and(|error| {
                matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                )
            }));
            let started = original.join().unwrap();
            assert_eq!(started["ok"], true);
            assert_eq!(started["revision"], revision + 1);
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let stale = decode_response(&read_unary_frame(&mut peer, FrameKind::Response).unwrap())
                .unwrap();
            assert_eq!(stale["error"]["code"], "conflict");
            assert_eq!(stale["revision"], started["revision"]);

            let stopped = call_plugin_action(
                &paths,
                json!({"instanceId":instance,
                "expectedRevision":started["revision"],"operationId":"fresh-stop",
                "action":"disconnect"}),
            )
            .unwrap();
            assert_eq!(stopped["ok"], true);
            assert_eq!(stopped["revision"], revision + 2);
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn addressed_stop_is_admitted_while_the_original_connect_owns_dispatch() {
        check_addressed_stop(false, false);
    }

    #[test]
    fn addressed_stop_of_reconnect_never_restores_the_old_tunnel_and_reconciles_a_lost_reply() {
        check_addressed_stop(true, false);
    }

    #[test]
    fn reconnect_with_unverified_forced_stop_replays_recovery_without_starting_again() {
        for action in ["connect", "mode"] {
            check_unverified_forced_reconnect(action);
        }
    }

    fn check_unverified_forced_reconnect(action: &str) {
        let base = temporary_base("forced-reconnect");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let host = owner.batch_coordinator().host_mut();
        let effects = Arc::clone(&host.lifecycle_effects);
        host.stop_outcome = Some(core::StopOutcome { graceful: false });
        let cleanup_unverified = Arc::clone(&host.stop_cleanup_unverified);
        cleanup_unverified.store(true, Ordering::Release);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(10)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let instance = hello["result"]["instanceId"].as_str().unwrap();
        let connected = call_plugin_action(&paths, json!({
            "instanceId":instance,"expectedRevision":hello["revision"],
            "operationId":"first-connect","action":"connect","profileId":PROFILE_ID,"mode":"rule"
        })).unwrap();
        assert_eq!(connected["ok"], true);
        let before = effects.load(Ordering::Relaxed);
        let mut request = json!({
            "instanceId":instance,"expectedRevision":connected["revision"],
            "operationId":"forced-reconnect","action":action,"mode":"global"
        });
        if action == "connect" {
            request["profileId"] = json!(PROFILE_ID);
        }
        let rejected = call_plugin_action(&paths, request.clone()).unwrap();
        assert_eq!(rejected["error"]["code"], "manual_recovery_required");
        assert_eq!(rejected["error"]["details"], json!({"stopGraceful":false}));
        assert_eq!(
            rejected["revision"],
            connected["revision"].as_u64().unwrap() + 1
        );
        assert_eq!(effects.load(Ordering::Relaxed), before + 1);
        assert_eq!(
            call_plugin_action(&paths, request.clone()).unwrap(),
            rejected
        );
        assert_eq!(effects.load(Ordering::Relaxed), before + 1);
        let status = call(&paths, "runtime.observation", json!({})).unwrap();
        assert_eq!(status["result"]["manualRecoveryRequired"], true);
        assert_eq!(status["result"]["desired"]["connected"], true);

        // A new Stop writes Off intent, but missing proof still leaves recovery.
        let residual = call_plugin_action(
            &paths,
            json!({
                "instanceId":instance,"expectedRevision":rejected["revision"],
                "operationId":"residual-off","action":"disconnect"
            }),
        )
        .unwrap();
        assert_eq!(residual["error"]["code"], "manual_recovery_required");
        assert_eq!(residual["error"]["details"], json!({"stopGraceful":false}));
        assert_eq!(
            residual["revision"],
            rejected["revision"].as_u64().unwrap() + 1
        );
        let status = call(&paths, "runtime.observation", json!({})).unwrap();
        assert_eq!(status["result"]["manualRecoveryRequired"], true);
        assert_eq!(status["result"]["desired"]["connected"], false);
        assert_eq!(effects.load(Ordering::Relaxed), before + 2);

        // Model a later clean readback without changing the owner or clearing
        // its pending state. Only the next explicit Stop can verify it.
        cleanup_unverified.store(false, Ordering::Release);
        let recovered = call_plugin_action(
            &paths,
            json!({
                "instanceId":instance,"expectedRevision":residual["revision"],
                "operationId":"verify-off","action":"disconnect"
            }),
        )
        .unwrap();
        assert_eq!(recovered["ok"], true);
        assert_eq!(
            recovered["revision"],
            residual["revision"].as_u64().unwrap() + 1
        );
        assert_eq!(recovered["result"]["stopGraceful"], false);
        // Count the clean Stop verification and discard fixture calls.
        let after = effects.load(Ordering::Relaxed);
        assert_eq!(after, before + 4);
        assert_eq!(call_plugin_action(&paths, request).unwrap(), rejected);
        let status = call(&paths, "runtime.observation", json!({})).unwrap();
        assert_eq!(status["result"]["manualRecoveryRequired"], false);
        assert_eq!(status["result"]["desired"]["connected"], false);
        assert_eq!(status["result"]["lastKnownActual"], "disconnected");
        assert_eq!(effects.load(Ordering::Relaxed), after);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn addressed_stop_with_unverified_cleanup_preserves_forced_outcome_and_recovery() {
        check_addressed_stop(false, true);
    }

    fn check_addressed_stop(reconnect: bool, unverified: bool) {
        use std::sync::mpsc::sync_channel;
        let base = temporary_base("addressed-stop");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let (entered_tx, entered_rx) = sync_channel(1);
        let (release_tx, release_rx) = sync_channel(1);
        let host = owner.batch_coordinator().host_mut();
        let effects = Arc::clone(&host.lifecycle_effects);
        let starts = Arc::new(AtomicUsize::new(0));
        let start_count = Arc::clone(&starts);
        host.stop_outcome = Some(core::StopOutcome {
            graceful: !unverified,
        });
        host.stop_cleanup_unverified
            .store(unverified, Ordering::Release);
        host.on_start = Some(Box::new(move || {
            if start_count.fetch_add(1, Ordering::Relaxed) == 0 && reconnect {
                return Ok(());
            }
            entered_tx.send(()).map_err(|_| HostStepError::Start)?;
            release_rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| HostStepError::Start)
        }));
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker =
            thread::spawn(move || server.serve(Some(10 + 2 * usize::from(reconnect))).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let instance = hello["result"]["instanceId"].as_str().unwrap();
        let mut revision = hello["revision"].as_u64().unwrap();
        if reconnect {
            let first = call_plugin_action(
                &paths,
                json!({"instanceId":instance,
                "expectedRevision":revision,"operationId":"first-connect","action":"connect",
                "profileId":PROFILE_ID,"mode":"rule"}),
            )
            .unwrap();
            assert_eq!(first["ok"], true);
            revision = first["revision"].as_u64().unwrap();
        }
        let connect = json!({"instanceId":instance,"expectedRevision":revision,
            "operationId":"held-connect","action":"connect","profileId":PROFILE_ID,"mode":"global"});
        let mut original = UnixStream::connect(&paths.socket).unwrap();
        let request = make_request("original", "plugin.action", connect.clone()).unwrap();
        let frame = encode_request(&request).unwrap();
        write_unary_frame(&mut original, &frame, FrameKind::Request).unwrap();
        original.shutdown(std::net::Shutdown::Write).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let before = effects.load(Ordering::Relaxed);
        let desired_paths = DesiredPaths::below(&base.join("state"));
        let uid = Uid::current().as_raw();
        let pending_bytes = crate::desired::read_desired(&desired_paths, uid).unwrap();
        assert!(pending_bytes.connected);
        let rev_arg = revision.to_string();
        let args = [
            "plugin",
            "disconnect",
            instance,
            &rev_arg,
            "addressed-stop",
            "held-connect",
        ]
        .map(std::ffi::OsString::from);
        let stop = plugin_action::cli_params(&args, None).unwrap().unwrap();
        for (field, value, code) in [
            ("instanceId", json!("old-daemon"), "daemon_restarting"),
            ("expectedRevision", json!(revision + 1), "conflict"),
            ("targetOperationId", json!("different-connect"), "conflict"),
            (
                "targetDigest",
                json!("forged-client-digest"),
                "invalid_argument",
            ),
        ] {
            let mut denied = stop.clone();
            denied[field] = value;
            let response =
                call_with_timeout(&paths, "plugin.action", denied, Duration::from_secs(1)).unwrap();
            assert_eq!(response["error"]["code"], code);
        }
        let accepted = call_plugin_action(&paths, stop.clone()).unwrap();
        let duplicate = call_plugin_action(&paths, stop.clone()).unwrap();
        assert_eq!(effects.load(Ordering::Relaxed), before);
        assert_eq!(
            crate::desired::read_desired(&desired_paths, uid).unwrap(),
            pending_bytes
        );
        assert_eq!(accepted["revision"], revision);
        assert_eq!(
            accepted["result"],
            json!({"schemaVersion":1,"instanceId":instance,
            "operationId":"addressed-stop","action":"disconnect","targetOperationId":"held-connect","accepted":true})
        );
        assert_eq!(duplicate["error"]["code"], "conflict");

        let original = if reconnect {
            drop(original);
            None
        } else {
            Some(original)
        };
        release_tx.send(()).unwrap();
        let terminal = if let Some(mut peer) = original {
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            decode_response(&read_unary_frame(&mut peer, FrameKind::Response).unwrap()).unwrap()
        } else {
            call_plugin_action(&paths, connect.clone()).unwrap()
        };
        let effects_after_cleanup = effects.load(Ordering::Relaxed);
        let replay = call_plugin_action(&paths, connect).unwrap();
        let late = call_plugin_action(&paths, stop).unwrap();
        let desired_after = crate::desired::read_desired(&desired_paths, uid).unwrap();
        let store: Value =
            serde_json::from_slice(&fs::read(base.join("config/profiles.json")).unwrap()).unwrap();
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
        assert!(!desired_after.connected);
        assert!(desired_after.profile_id.is_empty());
        if reconnect {
            assert_eq!(store["activeId"], "");
            assert_eq!(store["lastId"], PROFILE_ID);
        }
        assert_eq!(starts.load(Ordering::Relaxed), 1 + usize::from(reconnect));
        assert_eq!(terminal["revision"], revision + 1);
        assert_eq!(
            terminal["error"]["code"],
            if unverified {
                "manual_recovery_required"
            } else {
                "cancelled"
            }
        );
        assert_eq!(
            terminal["error"]["details"],
            json!({"stopGraceful":!unverified})
        );
        assert_eq!(replay["revision"], terminal["revision"]);
        assert_eq!(replay["error"], terminal["error"]);
        assert_eq!(late["error"]["code"], "conflict");
        assert_eq!(effects.load(Ordering::Relaxed), effects_after_cleanup);
    }

    #[test]
    fn addressed_stop_after_commit_linearization_requires_fresh_ordinary_disconnect() {
        use std::sync::mpsc::sync_channel;
        let base = temporary_base("commit-wins");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let (entered_tx, entered_rx) = sync_channel(1);
        let (release_tx, release_rx) = sync_channel(1);
        owner.batch_coordinator().host_mut().on_commit = Some(Box::new(move || {
            entered_tx.send(()).map_err(|_| HostStepError::Commit)?;
            release_rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| HostStepError::Commit)
        }));
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(5)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let instance = &hello["result"]["instanceId"];
        let revision = &hello["revision"];
        let connect = json!({"instanceId":instance,"expectedRevision":revision,
            "operationId":"commit-wins","action":"connect","profileId":PROFILE_ID,"mode":"rule"});
        let sender = paths.clone();
        let original = thread::spawn(move || call_plugin_action(&sender, connect).unwrap());
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let stop = json!({"instanceId":instance,"expectedRevision":revision,
            "operationId":"late-stop","action":"disconnect","targetOperationId":"commit-wins"});
        let refused = call_plugin_action(&paths, stop.clone()).unwrap();
        release_tx.send(()).unwrap();
        let connected = original.join().unwrap();
        assert_eq!(refused["error"]["code"], "conflict");
        assert_eq!(connected["ok"], true);
        assert_eq!(
            call_plugin_action(&paths, stop).unwrap()["error"]["code"],
            "conflict"
        );
        let ordinary = call_plugin_action(
            &paths,
            json!({"instanceId":instance,"expectedRevision":connected["revision"],
            "operationId":"fresh-stop","action":"disconnect"}),
        )
        .unwrap();
        assert_eq!(ordinary["ok"], true);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn plugin_action_response_deadline_is_bounded_without_retransmission() {
        use std::io::Read;
        let (client, mut server) = UnixStream::pair().unwrap();
        let worker = thread::spawn(move || {
            let mut request = Vec::new();
            server.read_to_end(&mut request).unwrap();
            let decoded = decode_request(&request).unwrap();
            assert_eq!(decoded["params"]["operationId"], "one-operation");
            thread::sleep(Duration::from_millis(100));
        });
        let start = std::time::Instant::now();
        let result = call_stream_with_timeout(
            client,
            Uid::current().as_raw(),
            "plugin.action",
            json!({"action":"disconnect","instanceId":"instance","expectedRevision":0,"operationId":"one-operation"}),
            Duration::from_millis(20),
        );
        assert!(result.is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
        worker.join().unwrap();
    }

    #[test]
    fn plugin_action_lost_applied_reply_reconciles_without_second_effect() {
        let base = temporary_base("plugin-lost-ack");
        let (owner, _, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let params = json!({"instanceId":server.instance_id,"expectedRevision":0,"operationId":"lost-ack-operation","action":"connect","profileId":PROFILE_ID,"mode":"rule"});
        let request = make_request("lost-client", "plugin.action", params.clone()).unwrap();
        let (mut client, mut accepted) = UnixStream::pair().unwrap();
        write_unary_frame(
            &mut client,
            &encode_request(&request).unwrap(),
            FrameKind::Request,
        )
        .unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        // Close the response direction before dispatch: application succeeds,
        // but handle cannot deliver an acknowledgement to this client.
        client.shutdown(std::net::Shutdown::Read).unwrap();
        assert!(server.handle(&mut accepted).is_err());
        let after_apply = calls.load(Ordering::Relaxed);
        let desired = desired::read_desired_snapshot(
            &DesiredPaths::below(&base.join("state")),
            Uid::current().as_raw(),
        )
        .unwrap();
        assert!(desired.connected);
        let worker = thread::spawn(move || server.serve(Some(2)).unwrap());
        let replay = call_plugin_action(&paths, params.clone()).unwrap();
        assert_eq!(replay["ok"], true);
        assert_eq!(replay["result"]["operationId"], "lost-ack-operation");
        assert_eq!(calls.load(Ordering::Relaxed), after_apply);
        assert_eq!(call_plugin_action(&paths, json!({"instanceId":params["instanceId"],"expectedRevision":replay["revision"],"operationId":"cleanup-operation","action":"disconnect"})).unwrap()["ok"], true);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn plugin_action_previous_daemon_instance_cannot_authorize_new_server() {
        let base = temporary_base("plugin-restart");
        let (owner, _, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let first = RuntimeServer::bind(paths.clone()).unwrap();
        let worker = thread::spawn(move || first.serve(Some(1)).unwrap());
        let old = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        worker.join().unwrap();
        let second =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let baseline = calls.load(Ordering::Relaxed);
        let before = fs::read(base.join("state/omavless/desired.json")).unwrap();
        let worker = thread::spawn(move || second.serve(Some(2)).unwrap());
        let new = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        assert_ne!(old["result"]["instanceId"], new["result"]["instanceId"]);
        let reply = call_plugin_action(&paths, json!({"instanceId":old["result"]["instanceId"],"expectedRevision":0,"operationId":"old-operation","action":"connect","profileId":PROFILE_ID,"mode":"rule"})).unwrap();
        assert_eq!(reply["error"]["code"], "daemon_restarting");
        assert_eq!(calls.load(Ordering::Relaxed), baseline);
        assert_eq!(
            fs::read(base.join("state/omavless/desired.json")).unwrap(),
            before
        );
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn connection_test_requires_connected_owner_and_no_arbitrary_target() {
        let base = temporary_base("connection-test-admission");
        let (owner, _, _) = native_owner_fixture(&base);
        let server = RuntimeServer::bind_with_owner_factory(
            RuntimePaths::below(&base.join("runtime")),
            move |_| Ok(owner),
        )
        .unwrap();
        let req = make_request("test", "runtime.connection_test", json!({})).unwrap();
        let reply = server
            .dispatch_connection_test_with(&req, || panic!("disconnected must not fetch"))
            .unwrap();
        assert_eq!(reply["error"]["code"], "capability_unavailable");
        let req = make_request(
            "test",
            "runtime.connection_test",
            json!({"url":"https://private.invalid/secret"}),
        )
        .unwrap();
        let reply = server
            .dispatch_connection_test_with(&req, || panic!("invalid must not fetch"))
            .unwrap();
        assert_eq!(reply["error"]["code"], "invalid_argument");
        assert!(!reply.to_string().contains("secret"));
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn connection_test_does_not_block_disconnect_and_rejects_stale_observation() {
        let base = temporary_base("connection-test-detached");
        let (owner, _, calls) = native_owner_fixture(&base);
        let server = RuntimeServer::bind_with_owner_factory(
            RuntimePaths::below(&base.join("runtime")),
            move |_| Ok(owner),
        )
        .unwrap();
        let connected = server
            .dispatch(
                &make_request(
                    "connect",
                    "connection.connect",
                    json!({"profileId":PROFILE_ID,"mode":"rule","operationId":"test-connect"}),
                )
                .unwrap(),
            )
            .unwrap();
        assert_eq!(connected["ok"], true);
        let req = make_request("test", "runtime.connection_test", json!({})).unwrap();
        let before = calls.load(Ordering::Relaxed);
        let result=server.dispatch_connection_test_with(&req,||json!({"schemaVersion":1,"scope":"current_route_https","https":true,"observedIp":"203.0.113.7","elapsedMs":1,"code":"ok"})).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["result"]["instanceId"], server.instance_id);
        assert_eq!(calls.load(Ordering::Relaxed), before);
        let result = server
            .dispatch_connection_test_with(&req, || {
                let down = make_request(
                    "down",
                    "connection.disconnect",
                    json!({"operationId":"test-disconnect"}),
                )
                .unwrap();
                assert_eq!(server.dispatch(&down).unwrap()["ok"], true);
                json!({"observedIp":"203.0.113.7"})
            })
            .unwrap();
        assert_eq!(result["error"]["code"], "conflict");
        assert!(!result.to_string().contains("203.0.113.7"));
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn setup_diagnostics_socket_is_private_read_only_and_owner_gated() {
        let base = temporary_base("setup-diagnostics");
        let (owner, _cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let store = base.join("config/profiles.json");
        let before = fs::read(&store).unwrap();
        let baseline = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(3)).unwrap());
        let response = call(&paths, "diagnostics.setup", json!({})).unwrap();
        assert_eq!(response["ok"], true);
        assert_eq!(response["revision"], 0);
        assert_eq!(
            response["result"]["scope"],
            "latest_owned_core_setup_log_hints"
        );
        assert_eq!(response["result"]["availability"], "unavailable");
        assert!(response["result"]["counts"].is_null());
        assert!(response["result"]["instanceId"].is_string());
        assert!(encode_response(&response).unwrap().len() < 2048);
        let invalid = call(
            &paths,
            "diagnostics.setup",
            json!({"repair":"private-secret"}),
        )
        .unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        assert!(!invalid.to_string().contains("private-secret"));
        // Revoke the exact native ownership before the next read.
        let marker = base.join("state/omavless/ownership.json");
        // Use the fixture's canonical marker path, not an unrelated missing file.
        assert!(marker.exists());
        fs::remove_file(marker).unwrap();
        let revoked = call(&paths, "diagnostics.setup", json!({})).unwrap();
        assert_eq!(revoked["error"]["code"], "capability_unavailable");
        worker.join().unwrap();
        assert_eq!(fs::read(store).unwrap(), before);
        assert_eq!(calls.load(Ordering::Relaxed), baseline);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn runtime_observation_socket_is_bounded_private_read_independent_of_store() {
        let base = temporary_base("runtime-observation");
        let (mut owner, _cutover, calls) = native_owner_fixture(&base);
        let fresh = Arc::clone(&owner.batch_coordinator().host_mut().fresh_calls);
        owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
        let paths = RuntimePaths::below(&base.join("runtime"));
        let store = base.join("config/profiles.json");
        let desired = base.join("state/omavless/desired.json");
        let store_before = fs::read(&store).unwrap();
        let desired_before = fs::read(&desired).unwrap();
        let baseline = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(5)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let capabilities = call(&paths, "capabilities.get", json!({})).unwrap();
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "runtime.observation")
        );
        let observed = call(&paths, "runtime.observation", json!({})).unwrap();
        assert_eq!(observed["ok"], true);
        assert_eq!(observed["revision"], 0);
        assert_eq!(
            observed["result"]["instanceId"],
            hello["result"]["instanceId"]
        );
        assert_eq!(observed["result"]["scope"], "local_runtime_observation");
        assert_eq!(observed["result"]["availability"], "observed");
        // No owned capture is distinct from a zero-warning live core.
        assert!(observed["result"]["coreDiagnostics"].is_null());
        assert_eq!(
            observed["result"]["facts"],
            json!({
                "ownedCoreRunning":false,"visibleMihomoCount":0,"ownedAuxiliaryMihomoCount":0,"visibleTunCount":0,"managedTunCount":0,
                "ownedControllerConfigVerified":false,"desiredProfileMatchesOwned":false
            })
        );
        assert!(
            observed["result"]["verification"]
                .as_object()
                .unwrap()
                .values()
                .all(|v| v == false)
        );
        assert!(encode_response(&observed).unwrap().len() < 4096);
        for secret in [
            PROFILE_ID,
            SUBSCRIPTION_ID,
            "Example",
            "192.0.2.1",
            "subscription-token",
            "vless://",
            "password",
            "controllerSocket",
        ] {
            assert!(!observed.to_string().contains(secret));
        }
        assert_eq!(fs::read(&store).unwrap(), store_before);
        // Broken profile content must not suppress a safe host observation.
        fs::write(&store, b"private-corrupt-store").unwrap();
        let independent = call(&paths, "runtime.observation", json!({})).unwrap();
        assert_eq!(independent["result"], observed["result"]);
        assert_eq!(independent["revision"], 0);
        let invalid = call(
            &paths,
            "runtime.observation",
            json!({"path":"private-token"}),
        )
        .unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        assert!(!invalid.to_string().contains("private-token"));
        assert_eq!(fresh.load(Ordering::Relaxed), 2);
        assert_eq!(calls.load(Ordering::Relaxed), baseline);
        assert_eq!(fs::read(&desired).unwrap(), desired_before);
        assert_eq!(fs::read(&store).unwrap(), b"private-corrupt-store");
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn traffic_socket_fences_revision_disconnect_ownership_and_private_output() {
        let base = temporary_base("traffic-socket");
        let (mut owner, cutover, _calls) = native_owner_fixture(&base);
        owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(7)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let empty = call(&paths, "runtime.traffic", json!({})).unwrap();
        assert_eq!(empty["result"]["availability"], "unavailable");
        assert!(empty["result"]["sample"].is_null());
        let connect=call(&paths,"connection.connect",json!({"profileId":PROFILE_ID,"mode":"global","operationId":"traffic-connect","expectedRevision":0})).unwrap();
        assert_eq!(connect["ok"], true);
        let sample = call(&paths, "runtime.traffic", json!({})).unwrap();
        assert_eq!(sample["ok"], true);
        assert_eq!(sample["revision"], connect["revision"]);
        assert_eq!(
            sample["result"]["instanceId"],
            hello["result"]["instanceId"]
        );
        assert_eq!(sample["result"]["sample"]["rxBytes"], 123);
        for secret in [
            PROFILE_ID,
            "Example",
            "192.0.2.1",
            "subscription-token",
            "vless://",
            "controllerSocket",
        ] {
            assert!(!sample.to_string().contains(secret));
        }
        assert!(encode_response(&sample).unwrap().len() < 1024);
        let invalid = call(&paths, "runtime.traffic", json!({"path":"private-token"})).unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        assert!(!invalid.to_string().contains("private-token"));
        let down = call(
            &paths,
            "connection.disconnect",
            json!({"operationId":"traffic-down","expectedRevision":connect["revision"]}),
        )
        .unwrap();
        assert_eq!(down["ok"], true);
        write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
        let stale = call(&paths, "runtime.traffic", json!({})).unwrap();
        assert_eq!(stale["error"]["code"], "capability_unavailable");
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn connection_rule_type_socket_reaches_the_production_tui_loader() {
        let base = temporary_base("rule-type-tui-socket");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let host = owner.batch_coordinator().host_mut();
        host.fresh_result = Ok(fresh_empty_facts());
        host.connection_details_payload = Some(json!({"connections":[{
            "metadata":{"host":"example.invalid","network":"tcp"},
            "chains":["PROXY"],"rule":"DomainSuffix","rulePayload":"never-display.invalid"
        }]}));
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(7)).unwrap());
        let connect = call(&paths, "connection.connect", json!({"profileId":PROFILE_ID,"mode":"global","operationId":"rule-type-connect","expectedRevision":0})).unwrap();
        let mut wire = None;
        let snapshot = omavless_tui::client::load_page(
            &mut |request| {
                let response = call(&paths, request.method(), request.params())
                    .map_err(|_| omavless_tui::model::ReadError::Unavailable)?;
                if request == omavless_tui::client::Read::ConnectionDetails {
                    wire = Some(response.clone());
                }
                Ok(response)
            },
            omavless_tui::inspection::Page::Connections,
        );
        let down = call(
            &paths,
            "connection.disconnect",
            json!({"operationId":"rule-type-down","expectedRevision":connect["revision"]}),
        )
        .unwrap();
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
        assert_eq!(down["ok"], true);
        let wire = wire.expect("same private details read");
        assert_eq!(wire["result"]["rows"][0]["ruleType"], "DomainSuffix");
        assert!(!wire.to_string().contains("never-display.invalid"));
        let snapshot = snapshot.unwrap();
        let rows = snapshot.connection_rows.as_ref().unwrap();
        assert!(rows.details);
        assert_eq!(rows.rows[0].rule_type, Some("DomainSuffix"));
        let mut app = omavless_tui::app::App::new(omavless_tui::i18n::Locale::En);
        app.page = omavless_tui::inspection::Page::Connections;
        app.accept(Ok(snapshot), std::time::Instant::now());
        assert!(app.pending.is_none() && app.confirmation.is_none());
    }

    #[test]
    fn connection_rule_type_socket_is_allowlisted_and_legacy_stays_unchanged() {
        let types = [
            "Domain",
            "DomainSuffix",
            "DomainKeyword",
            "DomainRegex",
            "DomainWildcard",
            "GeoSite",
            "GeoIP",
            "SrcGeoIP",
            "IPASN",
            "SrcIPASN",
            "IPCIDR",
            "SrcIPCIDR",
            "IPSuffix",
            "SrcIPSuffix",
            "SrcPort",
            "DstPort",
            "InPort",
            "DSCP",
            "InUser",
            "InName",
            "InType",
            "ProcessName",
            "ProcessPath",
            "ProcessNameRegex",
            "ProcessPathRegex",
            "ProcessNameWildcard",
            "ProcessPathWildcard",
            "RematchName",
            "RuleSet",
            "Network",
            "Uid",
            "SubRules",
            "Match",
            "AND",
            "OR",
            "NOT",
            "Unknown",
        ];
        let invalid = [
            json!(null),
            json!(false),
            json!(1),
            json!(""),
            json!("DOMAIN"),
            json!("DomainSuffix,private.invalid"),
            json!("/private/path"),
            json!("Domain\n"),
            json!("Domain\u{202e}"),
            json!({"type":"Domain"}),
            json!("x".repeat(4096)),
        ];
        let raw = types
            .iter()
            .map(|kind| json!(*kind))
            .chain(invalid)
            .map(|rule| {
                json!({"id":"never-row-id","metadata":{"network":"tcp"},
                "rule":rule,"rulePayload":"never-rule-payload"})
            })
            .collect::<Vec<_>>();
        let base = temporary_base("rule-type-bounds-socket");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let host = owner.batch_coordinator().host_mut();
        host.fresh_result = Ok(fresh_empty_facts());
        host.connection_details_payload = Some(json!({"connections":raw}));
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(4)).unwrap());
        let connect = call(&paths,"connection.connect",json!({"profileId":PROFILE_ID,"mode":"global","operationId":"rule-types-connect","expectedRevision":0})).unwrap();
        let details = call(&paths, "runtime.connection_details", json!({})).unwrap();
        let legacy = call(&paths, "runtime.connection_rows", json!({})).unwrap();
        let down = call(
            &paths,
            "connection.disconnect",
            json!({"operationId":"rule-types-down","expectedRevision":connect["revision"]}),
        )
        .unwrap();
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
        assert_eq!(down["ok"], true);
        let rows = details["result"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 48);
        for (row, kind) in rows.iter().zip(types) {
            assert_eq!(row["ruleType"], kind);
        }
        assert!(rows[37..].iter().all(|row| row["ruleType"].is_null()));
        assert!(
            legacy["result"]["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row.get("ruleType").is_none())
        );
        for secret in ["never-row-id", "never-rule-payload", "/private/path"] {
            assert!(!details.to_string().contains(secret));
        }
    }

    #[test]
    fn connection_volume_socket_preserves_exact_zero_and_max_through_the_tui_loader() {
        let base = temporary_base("volume-tui-socket");
        let (mut owner, _, _) = native_owner_fixture(&base);
        let host = owner.batch_coordinator().host_mut();
        host.fresh_result = Ok(fresh_empty_facts());
        host.connection_details_payload = Some(json!({"connections":[{
            "metadata":{"host":"example.invalid","network":"tcp","process":"fixture-browser"},
            "chains":["PROXY"],"upload":0,"download":9223372036854775807_i64
        }]}));
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(7)).unwrap());
        let connect = call(&paths, "connection.connect", json!({"profileId":PROFILE_ID,"mode":"global","operationId":"volume-connect","expectedRevision":0})).unwrap();
        let mut wire = None;
        let mut methods = Vec::new();
        let snapshot = omavless_tui::client::load_page(
            &mut |request| {
                methods.push(request.method());
                let response = call(&paths, request.method(), request.params())
                    .map_err(|_| omavless_tui::model::ReadError::Unavailable)?;
                if request == omavless_tui::client::Read::ConnectionDetails {
                    wire = Some(response.clone());
                }
                Ok(response)
            },
            omavless_tui::inspection::Page::Connections,
        );
        let down = call(
            &paths,
            "connection.disconnect",
            json!({"operationId":"volume-down","expectedRevision":connect["revision"]}),
        )
        .unwrap();
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
        assert_eq!(down["ok"], true);
        let wire = wire.expect("same single details read must carry byte totals");
        assert_eq!(
            wire["result"]["rows"][0]["uploadBytes"], "0",
            "observed zero is not unavailable"
        );
        assert_eq!(
            wire["result"]["rows"][0]["downloadBytes"], "9223372036854775807",
            "core signed64 total must not round through float"
        );
        let rows = snapshot.unwrap().connection_rows.unwrap();
        assert!(rows.details);
        assert_eq!(rows.rows[0].upload_bytes, Some(0));
        assert_eq!(rows.rows[0].download_bytes, Some(9_223_372_036_854_775_807));
        assert_eq!(
            methods
                .iter()
                .filter(|m| **m == "runtime.connection_details")
                .count(),
            1
        );
        assert!(!methods.contains(&"runtime.connection_rows"));
    }

    #[test]
    fn connection_volume_socket_rejects_unsafe_optional_counters_without_changing_legacy() {
        for (input, expected) in [
            (json!(null), Value::Null),
            (json!(false), Value::Null),
            (json!(-1), Value::Null),
            (json!(1.5), Value::Null),
            (json!("12"), Value::Null),
            (json!(9_223_372_036_854_775_808_u64), Value::Null),
            (json!(9_007_199_254_740_993_i64), json!("9007199254740993")),
        ] {
            let base = temporary_base("volume-bounds-socket");
            let (mut owner, _, _) = native_owner_fixture(&base);
            let host = owner.batch_coordinator().host_mut();
            host.fresh_result = Ok(fresh_empty_facts());
            host.connection_details_payload = Some(json!({"connections":[{
                "metadata":{"host":"example.invalid","network":"tcp"},
                "upload":input,"download":0
            }]}));
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker = thread::spawn(move || server.serve(Some(4)).unwrap());
            let connect = call(&paths,"connection.connect",json!({"profileId":PROFILE_ID,"mode":"global","operationId":"volume-bounds-connect","expectedRevision":0})).unwrap();
            let details = call(&paths, "runtime.connection_details", json!({})).unwrap();
            let legacy = call(&paths, "runtime.connection_rows", json!({})).unwrap();
            let down = call(
                &paths,
                "connection.disconnect",
                json!({"operationId":"volume-bounds-down","expectedRevision":connect["revision"]}),
            )
            .unwrap();
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
            assert_eq!(down["ok"], true);
            assert_eq!(details["result"]["rows"][0]["uploadBytes"], expected);
            assert_eq!(details["result"]["rows"][0]["downloadBytes"], "0");
            assert!(legacy["result"]["rows"][0].get("uploadBytes").is_none());
            assert!(legacy["result"]["rows"][0].get("downloadBytes").is_none());
        }
    }

    #[test]
    fn connection_details_socket_reaches_the_production_tui_loader() {
        let base = temporary_base("details-tui-socket");
        let (mut owner, _, _) = native_owner_fixture(&base);
        owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(7)).unwrap());
        let connect = call(&paths, "connection.connect", json!({"profileId":PROFILE_ID,"mode":"global","operationId":"details-tui-connect","expectedRevision":0})).unwrap();
        let mut methods = Vec::new();
        let snapshot = omavless_tui::client::load_page(
            &mut |request| {
                methods.push(request.method());
                call(&paths, request.method(), request.params())
                    .map_err(|_| omavless_tui::model::ReadError::Unavailable)
            },
            omavless_tui::inspection::Page::Connections,
        );
        let down = call(
            &paths,
            "connection.disconnect",
            json!({"operationId":"details-tui-down","expectedRevision":connect["revision"]}),
        )
        .unwrap();
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
        assert_eq!(down["ok"], true);
        let snapshot =
            snapshot.expect("production TUI loader must consume actual framed runtime replies");
        let rows = snapshot.connection_rows.unwrap();
        assert!(rows.details);
        assert_eq!(
            rows.rows[0].process_name.as_deref(),
            Some("fixture-browser")
        );
        assert_eq!(
            rows.rows[0].chain.as_deref(),
            Some(["private-node".to_owned(), "PROXY".to_owned()].as_slice())
        );
        assert!(methods.contains(&"runtime.connection_details"));
        assert!(!methods.contains(&"runtime.connection_rows"));
    }

    #[test]
    fn connection_details_socket_rejects_arguments_and_changed_ownership() {
        let base = temporary_base("details-refusal-socket");
        let (mut owner, cutover, _) = native_owner_fixture(&base);
        owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(5)).unwrap());
        let invalid = call(
            &paths,
            "runtime.connection_details",
            json!({"path":"never-echo-private","id":"target"}),
        )
        .unwrap();
        let before = call(&paths, "runtime.connection_details", json!({})).unwrap();
        let connect = call(&paths, "connection.connect", json!({"profileId":PROFILE_ID,"mode":"global","operationId":"details-fence-connect","expectedRevision":0})).unwrap();
        write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
        let stale = call(&paths, "runtime.connection_details", json!({})).unwrap();
        let old = call(&paths, "runtime.connection_rows", json!({})).unwrap();
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        assert_eq!(invalid["revision"], 0);
        assert!(!invalid.to_string().contains("never-echo-private"));
        assert_eq!(before["result"]["availability"], "unavailable");
        assert!(before["result"]["total"].is_null());
        assert_eq!(connect["ok"], true);
        assert_eq!(stale["error"]["code"], "capability_unavailable");
        assert_eq!(old["error"]["code"], "capability_unavailable");
    }

    #[test]
    fn connection_details_socket_optional_fields_are_bounded_and_never_paths() {
        let cases = [
            (
                json!("browser"),
                json!(["Домашний узел", "PROXY"]),
                true,
                true,
            ),
            (json!("/private/app"), json!(["node"]), false, true),
            (json!("C:\\private\\app.exe"), json!(["node"]), false, true),
            (json!("."), json!([]), false, false),
            (json!(".."), Value::Null, false, false),
            (
                json!("bad\nlabel"),
                json!(["node\u{202e}bad"]),
                false,
                false,
            ),
            (json!("\u{200b}browser"), json!([" node"]), false, false),
            (json!("x".repeat(65)), json!(["x".repeat(65)]), false, false),
            (
                Value::Null,
                json!([
                    "x".repeat(64),
                    "x".repeat(64),
                    "x".repeat(64),
                    "x".repeat(64),
                    "x"
                ]),
                false,
                false,
            ),
        ];
        for (process, chain, has_process, has_chain) in cases {
            let base = temporary_base("details-fields-socket");
            let (mut owner, _, _) = native_owner_fixture(&base);
            let host = owner.batch_coordinator().host_mut();
            host.fresh_result = Ok(fresh_empty_facts());
            host.connection_details_payload = Some(json!({"connections":[{
                "id":"private-id", "metadata":{"network":"tcp","process":process,"processPath":"/never/fallback/path","sourceIP":"192.0.2.9"}, "chains":chain
            }]}));
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker = thread::spawn(move || server.serve(Some(3)).unwrap());
            let connect = call(&paths, "connection.connect", json!({"profileId":PROFILE_ID,"mode":"global","operationId":"details-fields-connect","expectedRevision":0})).unwrap();
            let details = call(&paths, "runtime.connection_details", json!({})).unwrap();
            let down = call(
                &paths,
                "connection.disconnect",
                json!({"operationId":"details-fields-down","expectedRevision":connect["revision"]}),
            )
            .unwrap();
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
            assert_eq!(details["result"]["availability"], "observed");
            assert_eq!(
                details["result"]["rows"][0]["processName"].is_string(),
                has_process
            );
            assert_eq!(details["result"]["rows"][0]["chain"].is_array(), has_chain);
            assert!(!details.to_string().contains("/never/fallback/path"));
            assert!(!details.to_string().contains("private-id"));
            assert!(!details.to_string().contains("192.0.2.9"));
            assert_eq!(down["ok"], true);
        }
    }

    #[test]
    fn connection_details_socket_maximum_frame_and_later_row_refusal() {
        for invalid_tail in [false, true] {
            let base = temporary_base("details-frame-socket");
            let (mut owner, _, _) = native_owner_fixture(&base);
            let host = owner.batch_coordinator().host_mut();
            host.fresh_result = Ok(fresh_empty_facts());
            let mut rows = vec![
                json!({"metadata":{"host":"h".repeat(120),"destinationIP":"2001:db8:ffff:ffff:ffff:ffff:ffff:ffff","destinationPort":65535,"network":"tcp","process":"\"".repeat(64)},"chains":vec!["\\".repeat(64);4],"rule":"ProcessNameWildcard","upload":9_223_372_036_854_775_807_i64,"download":9_223_372_036_854_775_807_i64});
                128
            ];
            if invalid_tail {
                rows.push(json!({"metadata":{"network":false}}));
            }
            host.connection_details_payload = Some(json!({"connections":rows}));
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker = thread::spawn(move || server.serve(Some(3)).unwrap());
            let connect = call(&paths, "connection.connect", json!({"profileId":PROFILE_ID,"mode":"global","operationId":"details-frame-connect","expectedRevision":0})).unwrap();
            let details = call(&paths, "runtime.connection_details", json!({})).unwrap();
            let down = call(
                &paths,
                "connection.disconnect",
                json!({"operationId":"details-frame-down","expectedRevision":connect["revision"]}),
            )
            .unwrap();
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
            assert_eq!(
                details["result"]["availability"],
                if invalid_tail {
                    "unavailable"
                } else {
                    "observed"
                }
            );
            assert!(encode_response(&details).unwrap().len() <= MAX_RESPONSE_FRAME_BYTES);
            assert_eq!(
                details["result"]["shown"],
                if invalid_tail { 0 } else { 128 }
            );
            if !invalid_tail {
                assert_eq!(
                    details["result"]["rows"][127]["processName"],
                    "\"".repeat(64)
                );
                assert_eq!(
                    details["result"]["rows"][127]["chain"]
                        .as_array()
                        .unwrap()
                        .len(),
                    4
                );
            }
            assert_eq!(down["ok"], true);
        }
    }

    #[test]
    fn connection_details_socket_is_private_versioned_and_owned() {
        let base = temporary_base("connection-details-socket");
        let (mut owner, _, _) = native_owner_fixture(&base);
        owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(8)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let capabilities = call(&paths, "capabilities.get", json!({})).unwrap();
        let before = call(&paths, "runtime.connection_details", json!({})).unwrap();
        let connect = call(&paths, "connection.connect", json!({"profileId":PROFILE_ID,"mode":"global","operationId":"details-connect","expectedRevision":0})).unwrap();
        let details = call(&paths, "runtime.connection_details", json!({})).unwrap();
        let legacy = call(&paths, "runtime.connection_rows", json!({})).unwrap();
        let down = call(
            &paths,
            "connection.disconnect",
            json!({"operationId":"details-down","expectedRevision":connect["revision"]}),
        )
        .unwrap();
        let after = call(&paths, "runtime.connection_details", json!({})).unwrap();
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
        assert_eq!(connect["ok"], true);
        assert_eq!(down["ok"], true);
        assert_eq!(
            details["ok"], true,
            "explicit private detail read must be supported"
        );
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "runtime.connection_details")
        );
        assert_eq!(before["result"]["availability"], "unavailable");
        assert_eq!(after["result"]["availability"], "unavailable");
        assert_eq!(details["revision"], connect["revision"]);
        assert_eq!(
            details["result"]["instanceId"],
            hello["result"]["instanceId"]
        );
        assert_eq!(
            details["result"]["scope"],
            "owned_core_private_connection_details"
        );
        assert_eq!(
            details["result"]["rows"][0]["processName"],
            "fixture-browser"
        );
        assert_eq!(
            details["result"]["rows"][0]["chain"],
            json!(["private-node", "PROXY"])
        );
        assert!(legacy["result"]["rows"][0].get("processName").is_none());
        assert!(legacy["result"]["rows"][0].get("chain").is_none());
        for secret in ["private-id", "/private/app", "sourceIP", "processPath"] {
            assert!(!details.to_string().contains(secret));
        }
    }

    #[test]
    fn connections_socket_fences_revision_disconnect_ownership_and_private_output() {
        let base = temporary_base("connections-socket");
        let (mut owner, cutover, _calls) = native_owner_fixture(&base);
        owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(15)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let empty = call(&paths, "runtime.connections", json!({})).unwrap();
        assert_eq!(empty["result"]["availability"], "unavailable");
        assert!(empty["result"]["count"].is_null());
        let empty_overview = call(&paths, "runtime.connection_overview", json!({})).unwrap();
        assert_eq!(empty_overview["result"]["availability"], "unavailable");
        assert!(empty_overview["result"]["total"].is_null());
        let empty_rows = call(&paths, "runtime.connection_rows", json!({})).unwrap();
        assert_eq!(empty_rows["result"]["availability"], "unavailable");
        let connect=call(&paths,"connection.connect",json!({"profileId":PROFILE_ID,"mode":"global","operationId":"count-connect","expectedRevision":0})).unwrap();
        assert_eq!(connect["ok"], true);
        let sample = call(&paths, "runtime.connections", json!({})).unwrap();
        assert_eq!(sample["ok"], true);
        assert_eq!(sample["revision"], connect["revision"]);
        assert_eq!(
            sample["result"]["instanceId"],
            hello["result"]["instanceId"]
        );
        assert_eq!(sample["result"]["count"], 3);
        let overview = call(&paths, "runtime.connection_overview", json!({})).unwrap();
        assert_eq!(overview["ok"], true);
        assert_eq!(overview["revision"], connect["revision"]);
        assert_eq!(
            overview["result"]["instanceId"],
            hello["result"]["instanceId"]
        );
        assert_eq!(
            overview["result"]["network"],
            json!({"tcp":2,"udp":1,"other":0})
        );
        assert_eq!(
            overview["result"]["outcome"],
            json!({"direct":1,"blocked":0,"vpn":2,"unclassified":0})
        );
        let rows = call(&paths, "runtime.connection_rows", json!({})).unwrap();
        assert_eq!(rows["ok"], true);
        assert_eq!(rows["revision"], connect["revision"]);
        assert_eq!(rows["result"]["instanceId"], hello["result"]["instanceId"]);
        assert_eq!(rows["result"]["rows"][0]["host"], "example.invalid");
        for private in ["private-id", "private-node", "/private/app"] {
            assert!(!rows.to_string().contains(private));
        }
        assert!(encode_response(&sample).unwrap().len() < 512);
        for secret in [
            PROFILE_ID,
            "Example",
            "192.0.2.1",
            "subscription-token",
            "vless://",
            "controllerSocket",
        ] {
            assert!(!sample.to_string().contains(secret));
            assert!(!overview.to_string().contains(secret));
        }
        let invalid = call(
            &paths,
            "runtime.connections",
            json!({"path":"private-token"}),
        )
        .unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        assert!(!invalid.to_string().contains("private-token"));
        let invalid_overview = call(
            &paths,
            "runtime.connection_overview",
            json!({"path":"private-token"}),
        )
        .unwrap();
        assert_eq!(invalid_overview["error"]["code"], "invalid_argument");
        assert!(!invalid_overview.to_string().contains("private-token"));
        let invalid_rows = call(
            &paths,
            "runtime.connection_rows",
            json!({"path":"private-token"}),
        )
        .unwrap();
        assert_eq!(invalid_rows["error"]["code"], "invalid_argument");
        assert!(!invalid_rows.to_string().contains("private-token"));
        let down = call(
            &paths,
            "connection.disconnect",
            json!({"operationId":"count-down","expectedRevision":connect["revision"]}),
        )
        .unwrap();
        assert_eq!(down["ok"], true);
        write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
        let stale = call(&paths, "runtime.connections", json!({})).unwrap();
        assert_eq!(stale["error"]["code"], "capability_unavailable");
        let stale_overview = call(&paths, "runtime.connection_overview", json!({})).unwrap();
        assert_eq!(stale_overview["error"]["code"], "capability_unavailable");
        let stale_rows = call(&paths, "runtime.connection_rows", json!({})).unwrap();
        assert_eq!(stale_rows["error"]["code"], "capability_unavailable");
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn ping_dispatch_fences_inputs_and_cannot_run_disconnected() {
        let base = temporary_base("ping-admission");
        let (owner, _, _) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(3)).unwrap());
        let result = call(&paths, "runtime.ping", json!({"host":"1.1.1.1"})).unwrap();
        assert_eq!(result["error"]["code"], "capability_unavailable");
        for params in [
            json!({"host":"private.example","device":"eth0"}),
            json!({"host":"https://private.invalid/password=secret"}),
        ] {
            let result = call(&paths, "runtime.ping", params).unwrap();
            assert_eq!(result["error"]["code"], "invalid_argument");
            assert!(!result.to_string().contains("private"));
            assert!(!result.to_string().contains("secret"));
        }
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn ping_detached_read_fences_store_desired_config_owner_and_disconnect() {
        for change in ["none", "store", "desired", "config", "owner", "disconnect"] {
            let base = temporary_base("ping-fence");
            let (owner, cutover, _) = owner_fixture_with_route(&base, OwnershipPhase::Rust, true);
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server = RuntimeServer::bind_with_owner_factory(paths, move |_| Ok(owner)).unwrap();
            let req = |method, params| make_request("test", method, params).unwrap();
            assert_eq!(
                server
                    .dispatch(&req("connection.connect", json!({"profileId":PROFILE_ID})))
                    .unwrap()["ok"],
                true
            );
            let request = req("runtime.ping", json!({"host":"private.example"}));
            let result = server.dispatch_ping_with(&request, |_,_,_| {
                // Neither owner mutex nor migration lease is held during work.
                assert_eq!(server.dispatch(&req("status.get", json!({}))).unwrap()["ok"], true);
                assert_eq!(server.dispatch(&request).unwrap()["error"]["code"], "busy");
                match change {
                    "store" => {
                        let path = base.join("config/profiles.json");
                        let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                        value["onboardingComplete"] = json!(false);
                        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
                    }
                    "desired" => {
                        let paths = DesiredPaths::below(&base.join("state"));
                        let mut value = crate::desired::read_desired(&paths, Uid::current().as_raw()).unwrap();
                        value.generation += 1;
                        write_desired(&paths, Uid::current().as_raw(), &value).unwrap();
                    }
                    "config" => fs::write(base.join("config/route.yaml"), b"changed").unwrap(),
                    "owner" => write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2),
                    "disconnect" => assert_eq!(server.dispatch(&req("connection.disconnect", json!({}))).unwrap()["ok"], true),
                    _ => (),
                }
                json!({"schemaVersion":1,"scope":"controller_attributed_tun_icmp","availability":"observed","sample":{"outcome":"reply","latencyMs":12.5},"code":"ok"})
            }).unwrap();
            assert_eq!(result["ok"], change == "none");
            for private in ["private.example", PROFILE_ID, "tun-test", "192.0.2.1"] {
                assert!(!result.to_string().contains(private));
            }
            if change == "none" {
                assert_eq!(result["result"]["instanceId"], server.instance_id);
            }
            drop(server);
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn traffic_discards_counters_after_desired_or_owner_changes_during_read() {
        for desired_changes in [true, false] {
            let base = temporary_base("traffic-read-race");
            let (mut owner, cutover, _) = native_owner_fixture(&base);
            let desired = base.join("state/omavless/desired.json");
            let host = owner.batch_coordinator().host_mut();
            host.fresh_result = Ok(fresh_empty_facts());
            host.on_fresh = Some(Box::new(move || {
                if desired_changes {
                    fs::write(
                        &desired,
                        serde_json::to_vec(&DesiredState {
                            generation: 99,
                            ..DesiredState::default()
                        })
                        .unwrap(),
                    )
                    .unwrap();
                } else {
                    write_marker(&cutover, OwnershipPhase::Rust, 2);
                }
            }));
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker = thread::spawn(move || server.serve(Some(2)).unwrap());
            let connected=call(&paths,"connection.connect",json!({"profileId":PROFILE_ID,"mode":"global","operationId":"traffic-connect","expectedRevision":0})).unwrap();
            assert_eq!(connected["ok"], true);
            let sample = call(&paths, "runtime.traffic", json!({})).unwrap();
            assert_eq!(sample["error"]["code"], "capability_unavailable");
            assert!(sample.get("result").is_none());
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn connection_count_host_failure_is_unavailable_not_zero() {
        let base = temporary_base("connections-host-failure");
        let (mut owner, _, _) = native_owner_fixture(&base);
        owner.batch_coordinator().host_mut().fresh_result = Err(HostStepError::Observation);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(2)).unwrap());
        let connected=call(&paths,"connection.connect",json!({"profileId":PROFILE_ID,"mode":"global","operationId":"count-connect","expectedRevision":0})).unwrap();
        assert_eq!(connected["ok"], true);
        let sample = call(&paths, "runtime.connections", json!({})).unwrap();
        assert_eq!(sample["ok"], true);
        assert_eq!(sample["result"]["availability"], "unavailable");
        assert!(sample["result"]["count"].is_null());
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn connection_count_discards_desired_or_owner_change_during_read() {
        for desired_changes in [true, false] {
            let base = temporary_base("connections-read-race");
            let (mut owner, cutover, _) = native_owner_fixture(&base);
            let desired = base.join("state/omavless/desired.json");
            let host = owner.batch_coordinator().host_mut();
            host.fresh_result = Ok(fresh_empty_facts());
            host.on_fresh = Some(Box::new(move || {
                if desired_changes {
                    fs::write(
                        &desired,
                        serde_json::to_vec(&DesiredState {
                            generation: 99,
                            ..DesiredState::default()
                        })
                        .unwrap(),
                    )
                    .unwrap();
                } else {
                    write_marker(&cutover, OwnershipPhase::Rust, 2);
                }
            }));
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker = thread::spawn(move || server.serve(Some(2)).unwrap());
            let connected=call(&paths,"connection.connect",json!({"profileId":PROFILE_ID,"mode":"global","operationId":"count-connect","expectedRevision":0})).unwrap();
            assert_eq!(connected["ok"], true);
            let sample = call(&paths, "runtime.connections", json!({})).unwrap();
            assert_eq!(sample["error"]["code"], "capability_unavailable");
            assert!(sample.get("result").is_none());
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn runtime_observation_host_unavailable_is_null_not_empty_inventory() {
        let base = temporary_base("runtime-unavailable");
        let (mut owner, _, calls) = native_owner_fixture(&base);
        let fresh = Arc::clone(&owner.batch_coordinator().host_mut().fresh_calls);
        let baseline = calls.load(Ordering::Relaxed);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(1)).unwrap());
        let response = call(&paths, "runtime.observation", json!({})).unwrap();
        assert_eq!(response["ok"], true);
        assert_eq!(response["result"]["availability"], "unavailable");
        assert!(response["result"]["facts"].is_null());
        assert_eq!(response["revision"], 0);
        assert_eq!(fresh.load(Ordering::Relaxed), 1);
        assert_eq!(calls.load(Ordering::Relaxed), baseline);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn runtime_observation_refuses_revoked_or_candidate_ownership_before_host_read() {
        for candidate in [false, true] {
            let base = temporary_base("runtime-observation-owner");
            let (mut owner, cutover, calls) = owner_fixture(
                &base,
                if candidate {
                    OwnershipPhase::CutoverPreparing
                } else {
                    OwnershipPhase::Rust
                },
            );
            let fresh = Arc::clone(&owner.batch_coordinator().host_mut().fresh_calls);
            owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
            let baseline = calls.load(Ordering::Relaxed);
            let paths = RuntimePaths::below(&base.join("runtime"));
            let mut server = RuntimeServer::bind(paths.clone()).unwrap();
            server.register_native_owner(
                owner,
                subscription_transport::HttpsSubscriptionTransport::new(),
            );
            if !candidate {
                write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
            }
            let worker = thread::spawn(move || server.serve(Some(1)).unwrap());
            let response = call(&paths, "runtime.observation", json!({})).unwrap();
            assert_eq!(response["error"]["code"], "capability_unavailable");
            assert_eq!(fresh.load(Ordering::Relaxed), 0);
            assert_eq!(calls.load(Ordering::Relaxed), baseline);
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn runtime_observation_discards_host_facts_when_ownership_or_desired_changes() {
        for change_desired in [false, true] {
            let base = temporary_base("runtime-observation-race");
            let (mut owner, cutover, calls) = native_owner_fixture(&base);
            let desired = base.join("state/omavless/desired.json");
            let before = fs::read(&desired).unwrap();
            let changed = DesiredState {
                generation: 1,
                mode: RoutingMode::Global,
                ..DesiredState::default()
            };
            let changed_bytes = serde_json::to_vec(&changed).unwrap();
            let hook_desired = desired.clone();
            let hook_bytes = changed_bytes.clone();
            let host = owner.batch_coordinator().host_mut();
            let fresh = Arc::clone(&host.fresh_calls);
            host.fresh_result = Ok(fresh_empty_facts());
            host.on_fresh = Some(Box::new(move || {
                if change_desired {
                    fs::write(&hook_desired, &hook_bytes).unwrap();
                } else {
                    write_marker(&cutover, OwnershipPhase::Rust, 2);
                }
            }));
            let baseline = calls.load(Ordering::Relaxed);
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker = thread::spawn(move || server.serve(Some(1)).unwrap());
            let response = call(&paths, "runtime.observation", json!({})).unwrap();
            assert_eq!(response["error"]["code"], "capability_unavailable");
            assert!(response.get("result").is_none());
            assert_eq!(response["revision"], 0);
            assert_eq!(fresh.load(Ordering::Relaxed), 1);
            assert_eq!(calls.load(Ordering::Relaxed), baseline);
            assert_eq!(
                fs::read(&desired).unwrap(),
                if change_desired {
                    changed_bytes
                } else {
                    before
                }
            );
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn runtime_observation_invalid_desired_refuses_without_host_calls_or_repair() {
        let base = temporary_base("obs-invalid-desired");
        let (mut owner, _, calls) = native_owner_fixture(&base);
        let fresh = Arc::clone(&owner.batch_coordinator().host_mut().fresh_calls);
        let desired = base.join("state/omavless/desired.json");
        fs::write(&desired, b"private-invalid-desired").unwrap();
        let baseline = calls.load(Ordering::Relaxed);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(1)).unwrap());
        let response = call(&paths, "runtime.observation", json!({})).unwrap();
        assert_eq!(response["error"]["code"], "internal_error");
        assert!(!response.to_string().contains("private-invalid"));
        assert_eq!(fresh.load(Ordering::Relaxed), 0);
        assert_eq!(calls.load(Ordering::Relaxed), baseline);
        assert_eq!(fs::read(&desired).unwrap(), b"private-invalid-desired");
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn trusted_runtime_record_ids_are_unique_and_store_compatible() {
        use std::collections::HashSet;

        let mut generator = RecordIdGenerator::new("instance-a");
        let generated: HashSet<_> = (0..1_025).map(|_| generator.next()).collect();
        assert_eq!(generated.len(), 1_025);
        assert!(
            generated
                .iter()
                .all(|value| omavless_domain::store::valid_record_id(value))
        );
        assert_ne!(
            RecordIdGenerator::new("instance-a").next(),
            RecordIdGenerator::new("instance-b").next()
        );
    }

    #[test]
    fn maximum_store_list_projections_fit_the_response_frame() {
        let profiles = (1..=omavless_domain::store::MAX_PROFILES)
            .map(|index| {
                json!({
                    "id": format!("00000000-0000-4000-8000-{index:012x}"),
                    "name": format!("{index:03}-{}", "界".repeat(76)),
                    "uri": "vless://11111111-1111-4111-8111-111111111111@192.0.2.1:443?security=none&type=tcp",
                    "protocol": "vless",
                    "favorite": index % 2 == 0
                })
            })
            .collect::<Vec<_>>();
        let subscriptions = (1..=omavless_domain::store::MAX_SUBSCRIPTIONS)
            .map(|index| {
                json!({
                    "id": format!("10000000-0000-4000-8000-{index:012x}"),
                    "name": format!("{index:03}-{}", "Я".repeat(76)),
                    "url": format!("https://private{index}.example/subscription-token"),
                    "updatedAt": index
                })
            })
            .collect::<Vec<_>>();
        let private = json!({
            "version": 3,
            "activeId": "",
            "lastId": "00000000-0000-4000-8000-000000000001",
            "profiles": profiles,
            "subscriptions": subscriptions,
            "routingPreset": "custom",
            "customRules": [],
            "rulesUpdatedAt": 0,
            "startupConfigured": true,
            "startup": {"enabled": false, "target": "last", "profileId": "", "mode": "rule"},
            "onboardingComplete": true
        });
        let private = private.to_string();
        let store = omavless_domain::private_store::parse_private_store(&private).unwrap();
        let projection = store.list_projection();
        let profiles = success_response("max-profiles", 1, profile_list_json(&projection)).unwrap();
        let subscriptions =
            success_response("max-subscriptions", 1, subscription_list_json(&projection)).unwrap();
        let profiles = encode_response(&profiles).unwrap();
        let subscriptions = encode_response(&subscriptions).unwrap();
        let mut snapshot = ui_snapshot::project(
            &store,
            &DesiredState::default(),
            lifecycle::ActualState::Disconnected,
        );
        snapshot["instanceId"] = json!("instance-bounded");
        snapshot["transition"] = Value::Null;
        let snapshot = encode_response(&success_response("max-ui", 1, snapshot).unwrap()).unwrap();
        assert!(snapshot.len() <= MAX_RESPONSE_FRAME_BYTES);
        assert!(profiles.len() <= MAX_RESPONSE_FRAME_BYTES);
        assert!(subscriptions.len() <= MAX_RESPONSE_FRAME_BYTES);
        for output in [&profiles, &subscriptions, &snapshot] {
            let output = std::str::from_utf8(output).unwrap();
            for secret in ["vless://", "11111111", "192.0.2.1", "subscription-token"] {
                assert!(!output.contains(secret));
            }
        }
    }

    #[test]
    fn read_only_unary_api_round_trips() {
        let base = temporary_base("api");
        let paths = RuntimePaths::below(&base);
        let server = RuntimeServer::bind(paths.clone()).unwrap();
        let worker = thread::spawn(move || server.serve(Some(3)).unwrap());
        for (method, params) in [
            ("system.hello", json!({"versions": [1]})),
            ("status.get", json!({})),
            ("capabilities.get", json!({})),
        ] {
            let response = call(&paths, method, params).unwrap();
            assert_eq!(response["ok"], true);
            assert_eq!(response["result"]["runtimeOwnership"], false);
        }
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn concurrent_client_slots_are_bounded_and_reusable() {
        let active = AtomicUsize::new(0);
        let slots = (0..MAX_CONCURRENT_CLIENTS)
            .map(|_| claim_slot(&active, MAX_CONCURRENT_CLIENTS).unwrap())
            .collect::<Vec<_>>();
        assert!(claim_slot(&active, MAX_CONCURRENT_CLIENTS).is_none());
        assert_eq!(active.load(Ordering::Acquire), MAX_CONCURRENT_CLIENTS);
        drop(slots);
        assert_eq!(active.load(Ordering::Acquire), 0);
        assert!(claim_slot(&active, MAX_CONCURRENT_CLIENTS).is_some());

        let remote = AtomicUsize::new(0);
        let slots = (0..MAX_CONCURRENT_REMOTE_FETCHES)
            .map(|_| claim_slot(&remote, MAX_CONCURRENT_REMOTE_FETCHES).unwrap())
            .collect::<Vec<_>>();
        assert!(claim_slot(&remote, MAX_CONCURRENT_REMOTE_FETCHES).is_none());
        drop(slots);
        assert_eq!(remote.load(Ordering::Acquire), 0);
    }

    #[test]
    fn slow_client_does_not_monopolize_read_only_runtime() {
        use std::io::Write;
        use std::time::Instant;

        let base = temporary_base("slow-client");
        let paths = RuntimePaths::below(&base);
        let server = RuntimeServer::bind(paths.clone()).unwrap();
        let worker = thread::spawn(move || server.serve(Some(2)).unwrap());

        let mut slow = UnixStream::connect(&paths.socket).unwrap();
        slow.write_all(b"{").unwrap();
        thread::sleep(Duration::from_millis(50));

        let started = Instant::now();
        let response = call(&paths, "status.get", json!({})).unwrap();
        let elapsed = started.elapsed();
        assert_eq!(response["ok"], true);
        assert!(
            elapsed < Duration::from_secs(2),
            "a slow peer delayed an independent status request"
        );

        drop(slow);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    fn batch_call(server: &RuntimeServer, method: &str, operation: &str) -> Value {
        server
            .dispatch(
                &make_request(
                    "batch-test",
                    method,
                    json!({
                        "instanceId": server.instance_id, "operationId": operation
                    }),
                )
                .unwrap(),
            )
            .unwrap()
    }

    fn wait_batch(server: &RuntimeServer, operation: &str) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let response = batch_call(server, "operations.get", operation);
            let state = response["result"]["operation"]["state"].as_str().unwrap();
            if matches!(state, "succeeded" | "failed" | "cancelled") {
                return response;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "batch did not terminalize"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn probe_server(base: &Path) -> (RuntimeServer, Arc<auxiliary_core::AuxiliarySlot>) {
        let (mut owner, _, _) = native_owner_fixture(base);
        let slot = Arc::<auxiliary_core::AuxiliarySlot>::default();
        let host = owner.batch_coordinator().host_mut();
        host.auxiliary = Some(Arc::clone(&slot));
        // The documentation-only endpoint resolves to no routable pin. An
        // accidental spawn must fail: no synthetic external network required.
        host.probe_paths = Some((base.join("must-not-execute"), base.join("runtime")));
        let path = base.join("config/profiles.json");
        let mut store: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        store["profiles"][0]["subscriptionId"] = json!(SUBSCRIPTION_ID);
        store["profiles"][0]["subscriptionKey"] = json!("a".repeat(64));
        fs::write(&path, serde_json::to_vec(&store).unwrap()).unwrap();
        let template = base.join("config/route-template.yaml");
        fs::write(&template, b"mode: rule\n").unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let server = RuntimeServer::bind_with_owner_factory(
            RuntimePaths::below(&base.join("runtime")),
            move |_| Ok(owner),
        )
        .unwrap();
        (server, slot)
    }

    fn probe_start(server: &RuntimeServer, operation: &str) -> Value {
        server
            .dispatch(
                &make_request(
                    "probe",
                    "subscriptions.probe",
                    json!({
                        "instanceId":server.instance_id, "operationId":operation,
                        "subscriptionId":SUBSCRIPTION_ID, "expectedRevision":0
                    }),
                )
                .unwrap(),
            )
            .unwrap()
    }

    #[test]
    fn profile_probe_scheduler_single_all_and_cross_method_results_are_fenced() {
        for selected in [false, true] {
            let base = temporary_base("profile-probe-scheduler");
            let (server, slot) = probe_server(&base);
            // Exercise the previously unreachable standalone profile too.
            let path = base.join("config/profiles.json");
            let mut store: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            store["profiles"][0]["subscriptionId"] = json!("");
            store["profiles"][0]["subscriptionKey"] = json!("");
            fs::write(&path, serde_json::to_vec(&store).unwrap()).unwrap();
            let before = fs::read(&path).unwrap();
            let mut params = json!({"instanceId":server.instance_id,"operationId":"profiles","expectedRevision":0});
            if selected {
                params["profileId"] = json!(PROFILE_ID);
            }
            let request = make_request("profile-probe", "profiles.probe", params).unwrap();
            assert_eq!(server.dispatch(&request).unwrap()["ok"], true);
            let terminal = wait_batch(&server, "profiles");
            assert_eq!(terminal["result"]["operation"]["state"], "succeeded");
            assert_eq!(terminal["result"]["operation"]["method"], "profiles.probe");
            assert_eq!(terminal["revision"], 0);
            assert!(slot.mutation_safe());
            let result = batch_call(&server, "profiles.probe_results", "profiles");
            assert_eq!(result["ok"], true);
            assert_eq!(
                result["result"]["profileId"],
                if selected {
                    json!(PROFILE_ID)
                } else {
                    Value::Null
                }
            );
            assert_eq!(result["result"]["results"].as_array().unwrap().len(), 1);
            assert_eq!(
                batch_call(&server, "subscriptions.probe_results", "profiles")["ok"],
                false
            );
            assert_eq!(
                server.dispatch(&request).unwrap()["result"],
                terminal["result"]
            );
            assert_eq!(fs::read(&path).unwrap(), before);
            let capabilities = server
                .dispatch(&make_request("caps", "capabilities.get", json!({})).unwrap())
                .unwrap();
            assert!(
                capabilities["result"]["methods"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("profiles.probe"))
            );
            for forbidden in ["vless://", "192.0.2.1", "Example", "subscription-token"] {
                assert!(!result.to_string().contains(forbidden));
            }
            drop(server);
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn profile_probe_rejects_missing_target_stale_instance_and_stale_revision_before_work() {
        let base = temporary_base("profile-probe-refusal");
        let (server, slot) = probe_server(&base);
        for (field, value, expected) in [
            (
                "profileId",
                json!("00000000-0000-4000-8000-000000000099"),
                "not_found",
            ),
            ("instanceId", json!("old-instance"), "not_found"),
            ("expectedRevision", json!(99), "conflict"),
            ("profileId", Value::Null, "invalid_argument"),
        ] {
            let mut params = json!({"instanceId":server.instance_id,"operationId":"refused","expectedRevision":0});
            params[field] = value;
            let response = server
                .dispatch(&make_request("probe", "profiles.probe", params).unwrap())
                .unwrap();
            assert_eq!(response["error"]["code"], expected);
            assert!(slot.mutation_safe());
        }
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn profile_probe_cancel_releases_same_auxiliary_slot_without_spawn() {
        let base = temporary_base("profile-probe-cancel");
        let (server, slot) = probe_server(&base);
        let permits: Vec<_> = (0..remote_fetch::MAX_CONCURRENT_REMOTE_FETCHES)
            .map(|_| server.remote_fetches.try_acquire().unwrap())
            .collect();
        let request = make_request(
            "profiles",
            "profiles.probe",
            json!({
                "instanceId":server.instance_id,"operationId":"profile-cancel","expectedRevision":0
            }),
        )
        .unwrap();
        assert_eq!(server.dispatch(&request).unwrap()["ok"], true);
        assert!(!slot.mutation_safe());
        assert_eq!(
            batch_call(&server, "operations.cancel", "profile-cancel")["result"]["accepted"],
            true
        );
        assert_eq!(
            wait_batch(&server, "profile-cancel")["result"]["operation"]["state"],
            "cancelled"
        );
        assert!(slot.mutation_safe());
        assert_eq!(
            batch_call(&server, "profiles.probe_results", "profile-cancel")["ok"],
            false
        );
        drop(permits);
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn probe_scheduler_unresolved_results_are_volatile_replayed_and_fenced() {
        let base = temporary_base("probe-scheduler");
        let (server, slot) = probe_server(&base);
        let path = base.join("config/profiles.json");
        let before = fs::read(&path).unwrap();
        let started = probe_start(&server, "one");
        assert_eq!(started["ok"], true, "{}", started["error"]);
        let terminal = wait_batch(&server, "one");
        assert_eq!(terminal["result"]["operation"]["state"], "succeeded");
        assert_eq!(terminal["revision"], 0);
        assert!(slot.mutation_safe());
        let result = batch_call(&server, "subscriptions.probe_results", "one");
        assert_eq!(result["ok"], true);
        assert_eq!(
            result["result"]["results"],
            json!([{
                "id":PROFILE_ID,"resolved":false,"reachable":false,"latencyMs":-1
            }])
        );
        assert_eq!(probe_start(&server, "one")["result"], terminal["result"]);
        assert_eq!(fs::read(&path).unwrap(), before);
        // Results are private and bounded, never a dump of canonical inputs.
        for forbidden in ["vless://", "192.0.2.1", "Example", "subscription-token"] {
            assert!(!result.to_string().contains(forbidden));
        }
        fs::write(base.join("config/route-template.yaml"), b"mode: global\n").unwrap();
        assert_eq!(
            batch_call(&server, "subscriptions.probe_results", "one")["error"]["code"],
            "conflict"
        );
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn probe_scheduler_cancel_and_disconnect_while_waiting_do_not_spawn() {
        for disconnect in [false, true] {
            let base = temporary_base("probe-waiting");
            let (server, slot) = probe_server(&base);
            let permits: Vec<_> = (0..remote_fetch::MAX_CONCURRENT_REMOTE_FETCHES)
                .map(|_| server.remote_fetches.try_acquire().unwrap())
                .collect();
            let started = probe_start(&server, "waiting");
            assert_eq!(started["ok"], true, "{}", started["error"]);
            assert!(!slot.mutation_safe());
            assert_eq!(probe_start(&server, "other")["error"]["code"], "busy");
            assert_eq!(
                server
                    .dispatch(&make_request("status", "status.get", json!({})).unwrap())
                    .unwrap()["ok"],
                true
            );
            if disconnect {
                assert_eq!(
                    server
                        .dispatch(
                            &make_request(
                                "disconnect",
                                "connection.disconnect",
                                json!({"operationId":"disconnect","expectedRevision":0})
                            )
                            .unwrap()
                        )
                        .unwrap()["ok"],
                    true
                );
            } else {
                assert_eq!(
                    batch_call(&server, "operations.cancel", "waiting")["result"]["accepted"],
                    true
                );
            }
            let terminal = wait_batch(&server, "waiting");
            assert!(matches!(
                terminal["result"]["operation"]["state"].as_str(),
                Some("cancelled" | "failed")
            ));
            assert!(slot.mutation_safe());
            assert_eq!(
                batch_call(&server, "subscriptions.probe_results", "waiting")["ok"],
                false
            );
            drop(permits);
            drop(server);
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn batch_socket_ack_retry_and_cancel_do_not_wait_for_network() {
        let base = temporary_base("batch-socket");
        let (owner, _cutover, _calls) = native_owner_fixture(&base);
        let store = base.join("config/profiles.json");
        let before = fs::read(&store).unwrap();
        let paths = RuntimePaths::below(&base.join("runtime"));
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(2);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        let instance = server.instance_id.clone();
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: started_tx,
                release: Mutex::new(release_rx),
            },
        );
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker = thread::spawn(move || server.serve_until(&worker_stop).unwrap());
        let params = json!({"instanceId": instance, "operationId": "batch-1"});
        let started = std::time::Instant::now();
        assert_eq!(
            call(&paths, "subscriptions.refresh_all", params.clone()).unwrap()["ok"],
            true
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            call(&paths, "subscriptions.refresh_all", params.clone()).unwrap()["ok"],
            true
        );
        assert_eq!(call(&paths, "status.get", json!({})).unwrap()["ok"], true);
        let cancel = call(&paths, "operations.cancel", params.clone()).unwrap();
        assert_eq!(cancel["result"]["accepted"], true);
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let response = call(&paths, "operations.get", params.clone()).unwrap();
            if response["result"]["operation"]["state"] == "cancelled" {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
        }
        assert!(started_rx.try_recv().is_err(), "retry downloaded twice");
        assert_eq!(fs::read(store).unwrap(), before);
        stop.store(true, Ordering::Release);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn provider_refresh_socket_keeps_status_disconnect_and_cancel_responsive() {
        use std::io::{Read, Write};
        for scenario in ["success", "cancel", "disconnect"] {
            let base = temporary_base("provider-socket");
            let (owner, _, _) = native_owner_fixture(&base);
            let paths = RuntimePaths::below(&base.join("runtime"));
            let mut server = RuntimeServer::bind(paths.clone()).unwrap();
            server.register_native_owner(
                owner,
                subscription_transport::HttpsSubscriptionTransport::new(),
            );
            let connected = server
                .dispatch(
                    &make_request(
                        "connect",
                        "connection.connect",
                        json!({"profileId":PROFILE_ID,"mode":"rule"}),
                    )
                    .unwrap(),
                )
                .unwrap();
            assert_eq!(connected["ok"], true);
            let config = base.join("config/config.yaml");
            fs::write(&config, b"mode: rule\n").unwrap();
            fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
            let controller = paths.directory.join("mihomo.sock");
            let listener = UnixListener::bind(&controller).unwrap();
            fs::set_permissions(&controller, fs::Permissions::from_mode(0o600)).unwrap();
            listener.set_nonblocking(true).unwrap();
            let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
            let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
            let quit = Arc::new(AtomicBool::new(false));
            let controller_quit = quit.clone();
            let puts = Arc::new(AtomicUsize::new(0));
            let controller_puts = puts.clone();
            let core = thread::spawn(move || {
                let deadline = std::time::Instant::now() + Duration::from_secs(15);
                while !controller_quit.load(Ordering::Acquire)
                    && std::time::Instant::now() < deadline
                {
                    let (mut stream, _) = match listener.accept() {
                        Ok(pair) => pair,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(_) => break,
                    };
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut input = Vec::new();
                    while !input.ends_with(b"\r\n\r\n") {
                        let mut byte = [0];
                        match stream.read(&mut byte) {
                            Ok(1) => input.push(byte[0]),
                            _ => break,
                        }
                        assert!(input.len() < 4096);
                    }
                    if input.is_empty() {
                        continue;
                    } // final identity proof sends no request
                    if input.starts_with(b"GET /providers/rules HTTP/1.0\r\n") {
                        stream.write_all(b"HTTP/1.0 200 OK\r\n\r\n{\"providers\":{\"synthetic\":{\"vehicleType\":\"http\"}}}").unwrap();
                    } else {
                        assert!(input.starts_with(b"PUT /providers/rules/synthetic HTTP/1.0\r\n"));
                        controller_puts.fetch_add(1, Ordering::AcqRel);
                        started_tx.send(()).unwrap();
                        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                        stream
                            .write_all(b"HTTP/1.0 204 No Content\r\n\r\n")
                            .unwrap();
                    }
                }
            });
            let params = json!({"instanceId":server.instance_id,"operationId":"refresh"});
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = stop.clone();
            let runtime = thread::spawn(move || server.serve_until(&worker_stop).unwrap());
            let bad = call(&paths, "routing.refresh_providers", json!({"instanceId":params["instanceId"],"operationId":"bad","url":"https://invalid.example"})).unwrap();
            assert_eq!(bad["error"]["code"], "invalid_argument");
            let started = std::time::Instant::now();
            assert_eq!(
                call(&paths, "routing.refresh_providers", params.clone()).unwrap()["ok"],
                true
            );
            assert!(started.elapsed() < Duration::from_secs(2));
            started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let started = std::time::Instant::now();
            assert_eq!(call(&paths, "status.get", json!({})).unwrap()["ok"], true);
            assert_eq!(
                call(&paths, "routing.refresh_providers", params.clone()).unwrap()["ok"],
                true
            );
            if scenario == "cancel" {
                assert_eq!(
                    call(&paths, "operations.cancel", params.clone()).unwrap()["result"]["accepted"],
                    true
                );
            }
            if scenario == "disconnect" {
                assert_eq!(
                    call(&paths, "connection.disconnect", json!({})).unwrap()["ok"],
                    true
                );
            }
            assert!(started.elapsed() < Duration::from_secs(2));
            let before = fs::read(base.join("config/profiles.json")).unwrap();
            release_tx.send(()).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            loop {
                let response = call(&paths, "operations.get", params.clone()).unwrap();
                let state = response["result"]["operation"]["state"].as_str().unwrap();
                if matches!(state, "succeeded" | "failed" | "cancelled") {
                    assert_eq!(
                        state,
                        match scenario {
                            "success" => "succeeded",
                            "cancel" => "cancelled",
                            _ => "failed",
                        }
                    );
                    assert_eq!(
                        response["result"]["operation"]["method"],
                        "routing.refresh_providers"
                    );
                    let public = response.to_string();
                    for private in ["synthetic", "vless://", "private.example", "mihomo.sock"] {
                        assert!(!public.contains(private));
                    }
                    break;
                }
                assert!(std::time::Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(puts.load(Ordering::Acquire), 1);
            let after = fs::read(base.join("config/profiles.json")).unwrap();
            if scenario == "success" {
                assert!(
                    serde_json::from_slice::<Value>(&after).unwrap()["rulesUpdatedAt"]
                        .as_u64()
                        .unwrap()
                        > 0
                );
            } else {
                assert!(before == after);
            }
            stop.store(true, Ordering::Release);
            runtime.join().unwrap();
            quit.store(true, Ordering::Release);
            core.join().unwrap();
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn provider_slow_discovery_does_not_hold_admission_and_shutdown_prevents_start() {
        use std::io::{Read, Write};
        let base = temporary_base("provider-discovery");
        let (owner, _, _) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        assert_eq!(
            server
                .dispatch(
                    &make_request(
                        "connect",
                        "connection.connect",
                        json!({"profileId":PROFILE_ID,"mode":"rule"})
                    )
                    .unwrap()
                )
                .unwrap()["ok"],
            true
        );
        let config = base.join("config/config.yaml");
        fs::write(&config, b"mode: rule\n").unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        let before = fs::read(base.join("config/profiles.json")).unwrap();
        let path = paths.directory.join("mihomo.sock");
        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let core = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut input = Vec::new();
            while !input.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                input.push(byte[0]);
                assert!(input.len() < 4096);
            }
            assert!(input.starts_with(b"GET /providers/rules HTTP/1.0\r\n"));
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            stream.write_all(b"HTTP/1.0 200 OK\r\n\r\n{\"providers\":{\"synthetic\":{\"vehicleType\":\"http\"}}}").unwrap();
        });
        let server = Arc::new(server);
        let first = server.clone();
        let worker = thread::spawn(move || batch_call(&first, "routing.refresh_providers", "slow"));
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(
            batch_call(&server, "operations.get", "slow")["error"]["code"],
            "not_found"
        );
        assert_eq!(
            batch_call(&server, "operations.cancel", "slow")["error"]["code"],
            "not_found"
        );
        assert_eq!(
            server
                .dispatch(&make_request("status", "status.get", json!({})).unwrap())
                .unwrap()["ok"],
            true
        );
        server.batch_scheduler.stop(&server.dispatcher);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "discovery held scheduler admission"
        );
        release_tx.send(()).unwrap();
        assert_eq!(worker.join().unwrap()["error"]["code"], "daemon_restarting");
        core.join().unwrap();
        assert!(fs::read(base.join("config/profiles.json")).unwrap() == before);
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn daily_schedule_real_http_socket_cancel_restart_and_no_duplicate() {
        use std::io::{Read, Write};
        const SUB: &str = "10000000-0000-4000-8000-000000000001";
        for outcome in ["success", "cancel", "restart-active"] {
            let base = temporary_base("daily-real-ipc");
            let (owner, cutover, calls) = native_owner_fixture(&base);
            let initial_calls = calls.load(Ordering::Relaxed);
            let store_path = base.join("config/profiles.json");
            let desired_path = base.join("state/omavless/desired.json");
            let desired_before = fs::read(&desired_path).unwrap();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let mut document: Value =
                serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
            document["subscriptions"][0]["url"] =
                json!(format!("http://{}/daily", listener.local_addr().unwrap()));
            fs::write(&store_path, document.to_string()).unwrap();
            let feed_before = document["subscriptions"][0]["updatedAt"].clone();
            let (arrived_tx, arrived_rx) = std::sync::mpsc::sync_channel(4);
            let (release_tx, release_rx) = std::sync::mpsc::sync_channel(4);
            let fixture_stop = Arc::new(AtomicBool::new(false));
            let fixture_flag = Arc::clone(&fixture_stop);
            let http = thread::spawn(move || {
                let mut count = 0;
                while !fixture_flag.load(Ordering::Acquire) {
                    let mut stream = match listener.accept() {
                        Ok((stream, _)) => stream,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(_) => panic!("HTTP fixture accept failed"),
                    };
                    stream
                        .set_read_timeout(Some(Duration::from_secs(3)))
                        .unwrap();
                    let mut headers = Vec::new();
                    while !headers.ends_with(b"\r\n\r\n") {
                        let mut byte = [0];
                        stream.read_exact(&mut byte).unwrap();
                        headers.push(byte[0]);
                        assert!(headers.len() < 8192);
                    }
                    assert!(headers.starts_with(b"GET /daily "));
                    count += 1;
                    arrived_tx.send(count).unwrap();
                    release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                    let body = "vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?security=none&type=tcp#Daily";
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
                count
            });
            let paths = RuntimePaths::below(&base.join("runtime"));
            let mut server = RuntimeServer::bind(paths.clone()).unwrap();
            let old_instance = server.instance_id.clone();
            server.register_native_owner(
                owner,
                subscription_transport::HttpsSubscriptionTransport::new(),
            );
            let dispatcher = Arc::clone(&server.dispatcher);
            let stop = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stop);
            let runtime = thread::spawn(move || server.serve_until(&flag).unwrap());
            let read = call(
                &paths,
                "subscriptions.schedule.get",
                json!({"subscriptionId":SUB}),
            )
            .unwrap();
            assert_eq!(read["result"]["enabled"], false);
            assert!(arrived_rx.try_recv().is_err());
            let arguments: Vec<std::ffi::OsString> = [
                "subscription",
                "schedule",
                SUB,
                "daily",
                "enable-daily",
                "0",
            ]
            .into_iter()
            .map(Into::into)
            .collect();
            let (method, params) = semantic_cli::parse_semantic_mutation(&arguments, None)
                .unwrap()
                .into_parts();
            assert_eq!(call(&paths, method, params.clone()).unwrap()["ok"], true);
            assert_eq!(arrived_rx.recv_timeout(Duration::from_secs(3)).unwrap(), 1);
            // Exact configuration retry must not reset the consumed deadline.
            assert_eq!(call(&paths, method, params).unwrap()["ok"], true);
            let read = call(
                &paths,
                "subscriptions.schedule.get",
                json!({"subscriptionId":SUB}),
            )
            .unwrap();
            let handle = json!({"instanceId":old_instance,"operationId":read["result"]["lastAttempt"]["operationId"]});
            assert_eq!(read["result"]["lastAttempt"]["disposition"], "admitted");
            assert_eq!(
                read["result"]["operation"]["method"],
                "subscriptions.refresh_selected"
            );
            assert_eq!(
                call(
                    &paths,
                    "subscriptions.refresh_all",
                    json!({"instanceId":old_instance,"operationId":"manual-contender"})
                )
                .unwrap()["error"]["code"],
                "busy"
            );
            if outcome == "cancel" {
                assert_eq!(
                    call(&paths, "operations.cancel", handle.clone()).unwrap()["result"]["accepted"],
                    true
                );
            }
            if outcome == "restart-active" {
                stop.store(true, Ordering::Release);
                let lookup =
                    make_request("shutdown-observation", "operations.get", handle.clone()).unwrap();
                let deadline = std::time::Instant::now() + Duration::from_secs(1);
                loop {
                    let stopped = {
                        let mut guard = dispatcher.lock().unwrap();
                        let RuntimeDispatcher::Native(owner) = &mut *guard else {
                            panic!("missing original owner");
                        };
                        let (value, _) = owner.batch_control(&lookup, &old_instance).unwrap();
                        value["operation"]["state"] == "failed"
                            && value["operation"]["error"]["code"] == "daemon_restarting"
                    };
                    if stopped {
                        break;
                    }
                    assert!(std::time::Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(1));
                }
            }
            release_tx.send(()).unwrap();
            if outcome != "restart-active" {
                let deadline = std::time::Instant::now() + Duration::from_secs(3);
                loop {
                    let result = call(&paths, "operations.get", handle.clone()).unwrap();
                    if matches!(
                        result["result"]["operation"]["state"].as_str(),
                        Some("succeeded" | "cancelled")
                    ) {
                        assert_eq!(
                            result["result"]["operation"]["state"],
                            if outcome == "success" {
                                "succeeded"
                            } else {
                                "cancelled"
                            }
                        );
                        break;
                    }
                    assert!(std::time::Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(5));
                }
                stop.store(true, Ordering::Release);
            }
            runtime.join().unwrap();
            assert_eq!(calls.load(Ordering::Relaxed), initial_calls);
            drop(dispatcher);
            assert!(!paths.socket.exists());
            let after: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
            if outcome == "success" {
                assert_ne!(after["subscriptions"][0]["updatedAt"], feed_before);
            } else {
                assert_eq!(after["subscriptions"][0]["updatedAt"], feed_before);
            }
            let effects = Arc::new(AtomicUsize::new(0));
            let host = FakeHost {
                startup_ready: Arc::default(),
                #[cfg(feature = "product-image-witness")]
                close_registration: lifecycle::CloseRegistration::Disabled,
                auxiliary: None,
                probe_paths: None,
                lifecycle_effects: Arc::clone(&effects),
                fresh_calls: Arc::new(AtomicUsize::new(0)),
                fresh_result: Err(HostStepError::Observation),
                connection_details_payload: None,
                statistics_off: None,
                stop_outcome: None,
                stop_cleanup_unverified: Arc::default(),
                stop_cleanup_pending: false,
                on_fresh: None,
                on_start: None,
                on_commit: None,
                route_config: None,
                observation: OwnedObservation {
                    service_active: false,
                    controller_ready: false,
                    core_count: 0,
                    tun_count: 0,
                    active_profile_matches: false,
                },
                calls: Arc::clone(&calls),
            };
            let uid = fs::metadata(&base).unwrap().uid();
            // Reopen the SAME canonical store and owner namespace, without
            // editing a receipt or rebuilding a fixture around the restart.
            let owner = production_owner::ProductionNativeOwner::initialize(
                host,
                DesiredPaths::below(&base.join("state")),
                &store_path,
                cutover,
                uid,
            )
            .unwrap();
            let mut server = RuntimeServer::bind(paths.clone()).unwrap();
            assert_ne!(server.instance_id, old_instance);
            server.register_native_owner(
                owner,
                subscription_transport::HttpsSubscriptionTransport::new(),
            );
            let stop = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stop);
            let runtime = thread::spawn(move || server.serve_until(&flag).unwrap());
            assert_eq!(
                call(&paths, "operations.get", handle.clone()).unwrap()["error"]["code"],
                "not_found"
            );
            assert_eq!(
                call(&paths, "operations.cancel", handle).unwrap()["error"]["code"],
                "not_found"
            );
            let read = call(
                &paths,
                "subscriptions.schedule.get",
                json!({"subscriptionId":SUB}),
            )
            .unwrap();
            assert_eq!(
                read["result"]["lastAttempt"]["disposition"],
                match outcome {
                    "success" => "committed",
                    "cancel" => "cancelled_before_commit",
                    _ => "failed_before_commit",
                }
            );
            assert!(
                arrived_rx
                    .recv_timeout(Duration::from_millis(1100))
                    .is_err()
            );
            assert_eq!(fs::read(&desired_path).unwrap(), desired_before);
            assert_eq!(effects.load(Ordering::Relaxed), 0);
            let settings = json!({"subscriptionId":SUB,"enabled":false,"operationId":"daily-off","expectedRevision":read["revision"]});
            assert_eq!(
                call(&paths, "subscriptions.schedule.configure", settings).unwrap()["ok"],
                true
            );
            stop.store(true, Ordering::Release);
            runtime.join().unwrap();
            fixture_stop.store(true, Ordering::Release);
            assert_eq!(http.join().unwrap(), 1);
            assert!(!paths.socket.exists());
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn batch_scheduler_commits_once_and_rejects_unknown_poll_fields() {
        let base = temporary_base("batch-success");
        let (owner, _cutover, _calls) = native_owner_fixture(&base);
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(2);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: started_tx,
                release: Mutex::new(release_rx),
            },
        );
        assert_eq!(
            batch_call(&server, "subscriptions.refresh_all", "one")["ok"],
            true
        );
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        release_tx.send(()).unwrap();
        let completed = wait_batch(&server, "one");
        assert_eq!(completed["result"]["operation"]["state"], "succeeded");
        assert_eq!(completed["revision"], 1);
        assert_eq!(
            batch_call(&server, "subscriptions.refresh_all", "one")["result"],
            completed["result"]
        );
        assert!(started_rx.try_recv().is_err());
        let bad = server
            .dispatch(
                &make_request(
                    "bad",
                    "operations.get",
                    json!({
                        "instanceId": server.instance_id, "operationId": "one", "unexpected": true
                    }),
                )
                .unwrap(),
            )
            .unwrap();
        assert_eq!(bad["error"]["code"], "invalid_argument");
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn batch_real_http_and_private_socket_preserve_success_cancel_and_error_boundaries() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        const BLOCKED_URI: &str = "vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?security=none&type=tcp&fm=private-token#Managed";
        for (method, outcome) in [
            ("subscriptions.refresh_all", "success"),
            ("subscriptions.refresh_all", "cancel"),
            ("subscriptions.refresh_all", "error"),
            ("subscriptions.refresh_all", "revoked"),
            ("subscriptions.refresh_selected", "success"),
            ("subscriptions.refresh_selected", "cancel"),
            ("subscriptions.refresh_selected", "error"),
            ("subscriptions.refresh_selected", "revoked"),
            ("subscriptions.refresh_selected", "blocked"),
            ("subscriptions.refresh_selected", "rejected"),
        ] {
            let base = temporary_base("batch-http-socket");
            let (mut owner, cutover, calls) = native_owner_fixture(&base);
            let host_calls = calls.load(Ordering::Relaxed);
            let effects = Arc::clone(&owner.batch_coordinator().host_mut().lifecycle_effects);
            let baseline_effects = effects.load(Ordering::Relaxed);
            let store = base.join("config/profiles.json");
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let mut content: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
            content["subscriptions"][0]["url"] = json!(format!("http://{address}/synthetic-feed"));
            let selected = method == "subscriptions.refresh_selected";
            let target = content["subscriptions"][0]["id"]
                .as_str()
                .unwrap()
                .to_owned();
            let sibling = if selected {
                let mut sibling = content["subscriptions"][0].clone();
                sibling["id"] = json!("10000000-0000-4000-8000-000000000099");
                sibling["name"] = json!("Untouched sibling");
                sibling["url"] = json!("https://sibling.invalid/private-not-fetched");
                content["subscriptions"]
                    .as_array_mut()
                    .unwrap()
                    .push(sibling.clone());
                Some(sibling)
            } else {
                None
            };
            fs::write(&store, content.to_string()).unwrap();
            let before = fs::read(&store).unwrap();
            let (arrived_tx, arrived_rx) = std::sync::mpsc::sync_channel(1);
            let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
            let http = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    headers.push(byte[0]);
                    assert!(headers.len() < 8192);
                }
                arrived_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                let body = match outcome {
                    "blocked" => BLOCKED_URI,
                    "rejected" => "vless://malformed-private",
                    "error" => "synthetic-private-error",
                    _ => {
                        "vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?security=none&type=tcp#Managed"
                    }
                };
                let status = if outcome == "error" {
                    "503 Unavailable"
                } else {
                    "200 OK"
                };
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            });
            let paths = RuntimePaths::below(&base.join("runtime"));
            let mut server = RuntimeServer::bind(paths.clone()).unwrap();
            let instance = server.instance_id.clone();
            server.register_native_owner(
                owner,
                subscription_transport::HttpsSubscriptionTransport::new(),
            );
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = Arc::clone(&stop);
            let worker = thread::spawn(move || server.serve_until(&worker_stop).unwrap());
            let params = json!({"instanceId":instance,"operationId":"http-batch"});
            let mut start_params = params.clone();
            if selected {
                let (mapped_method, mapped_params) = semantic_cli::parse_semantic_mutation(
                    &[
                        "subscription".into(),
                        "refresh-selected".into(),
                        instance.clone().into(),
                        "http-batch".into(),
                        target.clone().into(),
                        "0".into(),
                    ],
                    None,
                )
                .unwrap()
                .into_parts();
                assert_eq!(mapped_method, method);
                start_params = mapped_params;
            }
            assert_eq!(
                call(&paths, method, start_params.clone()).unwrap()["ok"],
                true
            );
            arrived_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(
                call(&paths, method, start_params.clone()).unwrap()["ok"],
                true
            );
            assert_eq!(call(&paths, "status.get", json!({})).unwrap()["ok"], true);
            if outcome == "cancel" {
                assert_eq!(
                    call(&paths, "operations.cancel", params.clone()).unwrap()["result"]["accepted"],
                    true
                );
            } else if outcome == "revoked" {
                write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
            }
            release_tx.send(()).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            let terminal = loop {
                let response = call(&paths, "operations.get", params.clone()).unwrap();
                if matches!(
                    response["result"]["operation"]["state"].as_str(),
                    Some("succeeded" | "failed" | "cancelled")
                ) {
                    break response;
                }
                assert!(std::time::Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            };
            let saved = matches!(outcome, "success" | "blocked");
            let expected = match outcome {
                "success" | "blocked" => "succeeded",
                "cancel" => "cancelled",
                _ => "failed",
            };
            assert_eq!(
                terminal["result"]["operation"]["state"], expected,
                "{method}/{outcome}"
            );
            assert_eq!(terminal["result"]["operation"]["method"], method);
            assert_eq!(terminal["result"]["operation"]["progress"]["total"], 1);
            if selected {
                assert!(
                    long_operation_protocol::selected_refresh_start_response_matches(
                        &start_params,
                        &terminal
                    )
                );
            }
            if outcome == "rejected" {
                let error = &terminal["result"]["operation"]["error"];
                assert_eq!(error["code"], "invalid_argument");
                assert_eq!(
                    error["details"]["importReasons"],
                    json!({"invalid_profile":1})
                );
            }
            let published = fs::read(&store).unwrap();
            let replay = call(&paths, method, start_params).unwrap();
            if outcome == "revoked" {
                assert_eq!(replay["error"]["code"], "capability_unavailable");
            } else {
                assert_eq!(replay["result"], terminal["result"]);
            }
            if let Some(sibling) = sibling {
                let after: Value = serde_json::from_slice(&published).unwrap();
                assert_eq!(after["subscriptions"][1], sibling);
                assert!(!terminal.to_string().contains(&target));
            }
            assert_eq!(calls.load(Ordering::Relaxed), host_calls);
            let blocked_connect = if outcome == "blocked" {
                assert_eq!(
                    terminal["result"]["operation"]["importSummary"],
                    json!({"accepted":1,"duplicates":0,"skipped":0,"skipReasons":{}})
                );
                let document: Value = serde_json::from_slice(&published).unwrap();
                assert_eq!(document["version"], 5);
                let blocked = document["profiles"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| {
                        row["subscriptionId"] == target
                            && row["blockedReason"] == "unsupported_field"
                    })
                    .expect("batch should retain the blocked row");
                assert!(
                    blocked["uri"] == BLOCKED_URI,
                    "batch rewrote the original URI"
                );
                let reply = call(
                    &paths,
                    "connection.connect",
                    json!({
                        "profileId":blocked["id"], "mode":"global",
                        "operationId":"blocked-batch-link", "expectedRevision":1
                    }),
                )
                .unwrap();
                assert_eq!(reply["error"]["code"], "core_rejected");
                assert_eq!(reply["revision"], 1);
                Some(reply)
            } else {
                None
            };
            for private in [
                "synthetic-feed",
                "synthetic-private-error",
                "malformed-private",
                "private-token",
                "vless://",
                "192.0.2.",
                "Managed",
            ] {
                assert!(!terminal.to_string().contains(private));
                assert!(!replay.to_string().contains(private));
                if let Some(reply) = &blocked_connect {
                    assert!(!reply.to_string().contains(private));
                }
            }
            assert!(
                fs::read(&store).unwrap() == published,
                "replay or blocked connect changed the store"
            );
            assert_eq!(published == before, !saved, "{method}/{outcome}");
            assert_eq!(terminal["revision"], usize::from(saved));
            assert_eq!(effects.load(Ordering::Relaxed), baseline_effects);
            stop.store(true, Ordering::Release);
            worker.join().unwrap();
            http.join().unwrap();
            assert!(!paths.socket.exists());
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn selected_refresh_fences_target_replay_shared_admission_and_old_instance() {
        let base = temporary_base("selected-fences");
        let (owner, _, calls) = native_owner_fixture(&base);
        let store = base.join("config/profiles.json");
        let before = fs::read(&store).unwrap();
        let before_calls = calls.load(Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let (release, wait) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: tx,
                release: Mutex::new(wait),
            },
        );
        let params = json!({"instanceId":server.instance_id,"operationId":"selected-original",
            "subscriptionId":"10000000-0000-4000-8000-000000000001","expectedRevision":0});
        let start = |p| {
            server
                .dispatch(&make_request("selected", "subscriptions.refresh_selected", p).unwrap())
                .unwrap()
        };
        let capabilities = server
            .dispatch(&make_request("caps", "capabilities.get", json!({})).unwrap())
            .unwrap();
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "subscriptions.refresh_selected")
        );
        for (field, value, error) in [
            ("expectedRevision", json!(1), "conflict"),
            ("instanceId", json!("previous-instance"), "not_found"),
            (
                "subscriptionId",
                json!("10000000-0000-4000-8000-000000000099"),
                "not_found",
            ),
            (
                "url",
                json!("https://private.invalid/password"),
                "invalid_argument",
            ),
        ] {
            let mut bad = params.clone();
            bad[field] = value;
            assert_eq!(start(bad)["error"]["code"], error);
            assert!(rx.try_recv().is_err());
        }
        fs::set_permissions(&store, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(start(params.clone())["ok"], false);
        fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(fs::read(&store).unwrap(), before);
        assert!(rx.try_recv().is_err());
        let permits = (0..4)
            .map(|_| server.remote_fetches.try_acquire().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(start(params.clone())["ok"], true);
        assert!(rx.try_recv().is_err());
        assert_eq!(
            batch_call(&server, "subscriptions.refresh_all", "other")["error"]["code"],
            "busy"
        );
        let mut conflict = params.clone();
        conflict["subscriptionId"] = json!("10000000-0000-4000-8000-000000000099");
        assert_eq!(start(conflict)["error"]["code"], "conflict");
        drop(permits);
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            start(params.clone())["result"]["operation"]["method"],
            "subscriptions.refresh_selected"
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(
            batch_call(&server, "operations.cancel", "selected-original")["result"]["accepted"],
            true
        );
        release.send(()).unwrap();
        let terminal = wait_batch(&server, "selected-original");
        assert_eq!(terminal["result"]["operation"]["state"], "cancelled");
        assert_eq!(start(params.clone())["result"], terminal["result"]);
        assert_eq!(
            batch_call(&server, "operations.cancel", "selected-original")["result"]["accepted"],
            false
        );
        assert_eq!(fs::read(&store).unwrap(), before);
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        let old_instance = server.instance_id.clone();
        drop(server);
        let second = temporary_base("selected-restart");
        let (owner, _, _) = native_owner_fixture(&second);
        let mut server = RuntimeServer::bind(RuntimePaths::below(&second.join("runtime"))).unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let (_release, wait) = std::sync::mpsc::sync_channel(1);
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: tx,
                release: Mutex::new(wait),
            },
        );
        for method in ["operations.get", "operations.cancel"] {
            let response = server
                .dispatch(
                    &make_request(
                        "old",
                        method,
                        json!({"instanceId":old_instance,"operationId":"selected-original"}),
                    )
                    .unwrap(),
                )
                .unwrap();
            assert_eq!(response["error"]["code"], "not_found");
        }
        let response = server
            .dispatch(&make_request("old-start", "subscriptions.refresh_selected", params).unwrap())
            .unwrap();
        assert_eq!(response["error"]["code"], "not_found");
        assert!(rx.try_recv().is_err());
        drop(server);
        fs::remove_dir_all(base).unwrap();
        fs::remove_dir_all(second).unwrap();
    }

    #[test]
    fn batch_waits_for_shared_fetch_permit_and_shutdown_revokes_it() {
        let base = temporary_base("batch-pool-stop");
        let (owner, _cutover, _calls) = native_owner_fixture(&base);
        let store = base.join("config/profiles.json");
        let before = fs::read(&store).unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let (_release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: started_tx,
                release: Mutex::new(release_rx),
            },
        );
        let permits: Vec<_> = (0..4)
            .map(|_| server.remote_fetches.try_acquire().unwrap())
            .collect();
        assert_eq!(
            batch_call(&server, "subscriptions.refresh_all", "one")["ok"],
            true
        );
        assert!(started_rx.recv_timeout(Duration::from_millis(80)).is_err());
        assert_eq!(batch_call(&server, "operations.get", "one")["ok"], true);
        server.batch_scheduler.stop(&server.dispatcher);
        assert_eq!(
            batch_call(&server, "subscriptions.refresh_all", "two")["error"]["code"],
            "daemon_restarting"
        );
        drop(permits);
        assert_eq!(fs::read(store).unwrap(), before);
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn batch_disconnect_during_fetch_prevents_late_commit() {
        let base = temporary_base("batch-disconnect");
        let (owner, _cutover, _calls) = native_owner_fixture(&base);
        let store = base.join("config/profiles.json");
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: started_tx,
                release: Mutex::new(release_rx),
            },
        );
        let connected = server
            .dispatch(
                &make_request(
                    "connect",
                    "connection.connect",
                    json!({
                        "profileId": PROFILE_ID, "mode": "global"
                    }),
                )
                .unwrap(),
            )
            .unwrap();
        assert_eq!(connected["ok"], true);
        assert_eq!(connected["revision"], 1);
        assert_eq!(
            batch_call(&server, "subscriptions.refresh_all", "one")["ok"],
            true
        );
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let disconnect = server
            .dispatch(&make_request("disconnect", "connection.disconnect", json!({})).unwrap())
            .unwrap();
        assert_eq!(disconnect["ok"], true);
        assert_eq!(disconnect["revision"], 2);
        let after_disconnect = fs::read(&store).unwrap();
        release_tx.send(()).unwrap();
        let completed = wait_batch(&server, "one");
        assert_eq!(completed["result"]["operation"]["state"], "failed");
        assert_eq!(
            completed["result"]["operation"]["error"]["code"],
            "conflict"
        );
        assert_eq!(fs::read(store).unwrap(), after_disconnect);
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn batch_shutdown_revokes_inflight_work_before_joining() {
        let base = temporary_base("batch-shutdown-inflight");
        let (owner, _cutover, _calls) = native_owner_fixture(&base);
        let store = base.join("config/profiles.json");
        let before = fs::read(&store).unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: started_tx,
                release: Mutex::new(release_rx),
            },
        );
        let server = Arc::new(server);
        assert_eq!(
            batch_call(&server, "subscriptions.refresh_all", "one")["ok"],
            true
        );
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let stopping_server = Arc::clone(&server);
        let shutdown = thread::spawn(move || {
            stopping_server
                .batch_scheduler
                .stop(&stopping_server.dispatcher);
        });
        let lookup = make_request(
            "inspect-shutdown",
            "operations.get",
            json!({
                "instanceId": server.instance_id, "operationId": "one"
            }),
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let mut dispatcher = server.dispatcher.lock().unwrap();
            let RuntimeDispatcher::Native(owner) = &mut *dispatcher else {
                panic!("native fixture");
            };
            let (result, _) = owner.batch_control(&lookup, &server.instance_id).unwrap();
            if result["operation"]["state"] == "failed" {
                assert_eq!(result["operation"]["error"]["code"], "daemon_restarting");
                break;
            }
            drop(dispatcher);
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            !shutdown.is_finished(),
            "shutdown must join the in-flight fetch"
        );
        let started = std::time::Instant::now();
        assert_eq!(
            batch_call(&server, "operations.get", "one")["error"]["code"],
            "daemon_restarting"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "shutdown blocked a unary peer"
        );
        release_tx.send(()).unwrap();
        shutdown.join().unwrap();
        assert_eq!(fs::read(store).unwrap(), before);
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    struct PanickingBatchTransport;
    impl subscription_transport::SubscriptionTransport for PanickingBatchTransport {
        fn fetch(
            &self,
            _url: &str,
        ) -> std::result::Result<
            omavless_domain::subscription_feed::PrivateSubscriptionBody,
            subscription_transport::SubscriptionTransportError,
        > {
            panic!("synthetic worker failure");
        }
    }
    impl subscription_batch_work::BudgetedSubscriptionTransport for PanickingBatchTransport {
        fn fetch_with_budget(
            &self,
            url: &str,
            _budget: Duration,
        ) -> std::result::Result<
            omavless_domain::subscription_feed::PrivateSubscriptionBody,
            subscription_transport::SubscriptionTransportError,
        > {
            subscription_transport::SubscriptionTransport::fetch(self, url)
        }
    }

    #[test]
    fn batch_supervisor_reclaims_panicked_worker_and_allows_successor() {
        let base = temporary_base("batch-worker-panic");
        let (owner, _cutover, _calls) = native_owner_fixture(&base);
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(owner, PanickingBatchTransport);
        for operation in ["first", "successor"] {
            assert_eq!(
                batch_call(&server, "subscriptions.refresh_all", operation)["ok"],
                true
            );
            let failed = wait_batch(&server, operation);
            assert_eq!(failed["result"]["operation"]["state"], "failed");
            assert_eq!(
                failed["result"]["operation"]["error"]["code"],
                "internal_error"
            );
        }
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn batch_failed_spawn_terminalizes_without_fetch_and_retry_never_reschedules() {
        let base = temporary_base("batch-spawn-failure");
        let (owner, _cutover, _calls) = native_owner_fixture(&base);
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(2);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(RuntimePaths::below(&base.join("runtime"))).unwrap();
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: started_tx,
                release: Mutex::new(release_rx),
            },
        );
        server
            .batch_scheduler
            .fail_next_spawn
            .store(true, Ordering::Release);
        assert_eq!(
            batch_call(&server, "subscriptions.refresh_all", "failed")["error"]["code"],
            "internal_error"
        );
        let terminal = wait_batch(&server, "failed");
        assert_eq!(terminal["result"]["operation"]["state"], "failed");
        assert_eq!(
            batch_call(&server, "subscriptions.refresh_all", "failed")["result"],
            terminal["result"]
        );
        assert!(started_rx.try_recv().is_err());
        assert_eq!(
            batch_call(&server, "subscriptions.refresh_all", "next")["ok"],
            true
        );
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        release_tx.send(()).unwrap();
        assert_eq!(
            wait_batch(&server, "next")["result"]["operation"]["state"],
            "succeeded"
        );
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn c2_subscription_socket_saves_mixed_rows_and_only_connects_supported_entries() {
        use omavless_domain::subscription_feed::PrivateSubscriptionBody;
        use subscription_transport::SubscriptionTransportError;

        type FeedResult = std::result::Result<PrivateSubscriptionBody, SubscriptionTransportError>;
        const GOOD: &str = "vless://22222222-2222-4222-8222-222222222222@fixture.invalid:443?security=none&type=tcp#Supported";
        const VARIANT: &str = "vless://22222222-2222-4222-8222-222222222222@fixture.invalid:443?security=none&type=raw#Variant";
        fn blocked() -> [String; 2] {
            let base = GOOD.split_once('#').unwrap().0;
            [
                format!("{base}&mux=true&muxConcurrency=8#North%20Edge"),
                format!(
                    "{base}&x-durev-fixed=private-extension-value#%D0%9C%D0%BE%D1%81%D0%BA%D0%B2%D0%B0"
                ),
            ]
        }
        struct MixedFeed(AtomicUsize);
        impl subscription_transport::SubscriptionTransport for MixedFeed {
            fn fetch(&self, _: &str) -> FeedResult {
                let [mux, extension] = blocked();
                let tail = if self.0.fetch_add(1, Ordering::Relaxed) == 2 {
                    "vless://malformed-private"
                } else {
                    VARIANT
                };
                PrivateSubscriptionBody::from_bytes(
                    format!("{GOOD}\n{mux}\n{extension}\n{tail}\n{GOOD}").into_bytes(),
                )
                .map_err(|_| SubscriptionTransportError::Unavailable)
            }
        }
        impl subscription_batch_work::BudgetedSubscriptionTransport for MixedFeed {
            fn fetch_with_budget(&self, url: &str, _: Duration) -> FeedResult {
                subscription_transport::SubscriptionTransport::fetch(self, url)
            }
        }

        let base = tempfile::tempdir().unwrap();
        let (mut owner, _, _) = native_owner_fixture(base.path());
        let effects = Arc::clone(&owner.batch_coordinator().host_mut().lifecycle_effects);
        let store = base.path().join("config/profiles.json");
        let paths = RuntimePaths::below(&base.path().join("runtime"));
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(owner, MixedFeed(AtomicUsize::new(0)));
        let worker = thread::spawn(move || server.serve(Some(10)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let instance = &hello["result"]["instanceId"];
        let mut revision = hello["revision"].as_u64().unwrap();
        let assert_public = |stage, response: &Value| {
            let public = response.to_string();
            for (index, private) in [
                "fixture.invalid",
                "22222222",
                "private-feed-token",
                "private-extension-value",
                "x-durev-fixed",
                "muxConcurrency",
                "malformed-private",
            ]
            .into_iter()
            .enumerate()
            {
                assert!(
                    !public.contains(private),
                    "private subscription data in {stage} response (marker {index})"
                );
            }
        };
        for (action, extra) in [
            (
                "subscription-add",
                json!({"name":"New","url":"https://feed.invalid/private-feed-token"}),
            ),
            (
                "subscription-update",
                json!({"subscriptionId":SUBSCRIPTION_ID,"name":"Changed","url":"https://feed.invalid/private-feed-token/update"}),
            ),
            (
                "subscription-refresh",
                json!({"subscriptionId":SUBSCRIPTION_ID}),
            ),
        ] {
            let mut params = json!({"instanceId":instance,
                "operationId":action,"expectedRevision":revision,"action":action});
            params
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let response = call_plugin_action(&paths, params).unwrap();
            revision += 1;
            assert_eq!(response["ok"], true);
            assert_eq!(response["revision"], revision);
            let partial = action == "subscription-refresh";
            let summary = &response["result"]["importSummary"];
            assert_eq!(summary["accepted"], if partial { 3 } else { 4 });
            assert_eq!(summary["duplicates"], 1);
            assert_eq!(summary["skipped"], usize::from(partial));
            assert_public(action, &response);
            let document: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
            assert_eq!(document["version"], 5);
            let [mux, extension] = blocked();
            for uri in [GOOD, VARIANT, mux.as_str(), extension.as_str()] {
                assert!(
                    document["profiles"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|row| row["uri"] == uri
                            && (action == "subscription-add"
                                || row["subscriptionId"] == SUBSCRIPTION_ID)),
                    "subscription URI was lost or rewritten"
                );
            }
        }
        let listed = call(&paths, "profiles.list", json!({})).unwrap();
        assert_eq!(listed["ok"], true);
        assert_public("profiles.list", &listed);
        let members = listed["result"]["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["subscriptionId"] == SUBSCRIPTION_ID)
            .collect::<Vec<_>>();
        assert_eq!(members.len(), 4);
        let mux = members
            .iter()
            .find(|row| row["compatibilityIssue"] == "unsupported_option")
            .unwrap();
        assert_eq!(mux["name"], "North Edge · Changed");
        assert!(
            members
                .iter()
                .any(|row| row["compatibilityIssue"] == "unsupported_field"
                    && row["name"] == "Москва · Changed")
        );
        let good = members
            .iter()
            .find(|row| row.get("compatibilityIssue").is_none() && row["missing"] == false)
            .unwrap();
        assert!(
            members
                .iter()
                .any(|row| row.get("compatibilityIssue").is_none() && row["missing"] == true)
        );
        let exported = call(
            &paths,
            "profiles.export",
            json!({"profileId":mux["id"],"purpose":"file"}),
        )
        .unwrap();
        assert_eq!(exported["ok"], true);
        assert!(
            exported["result"]["content"] == blocked()[0],
            "explicit export lost original URI"
        );

        let before = fs::read(&store).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o644)).unwrap();
        let failed = call_plugin_action(&paths, json!({"instanceId":instance,
            "operationId":"unsafe-write","expectedRevision":revision,"action":"subscription-refresh",
            "subscriptionId":SUBSCRIPTION_ID})).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["revision"], revision);
        assert_public("unsafe refresh", &failed);
        assert!(fs::read(&store).unwrap() == before, "refusal mutated store");
        let effects_before = effects.load(Ordering::Relaxed);
        let refused = call(
            &paths,
            "connection.connect",
            json!({"profileId":mux["id"],
            "mode":"global","operationId":"blocked-link","expectedRevision":revision}),
        )
        .unwrap();
        assert_eq!(refused["error"]["code"], "core_rejected");
        assert_eq!(refused["revision"], revision);
        assert_public("blocked connect", &refused);
        assert_eq!(effects.load(Ordering::Relaxed), effects_before);
        assert!(
            fs::read(&store).unwrap() == before,
            "blocked connect mutated store"
        );
        let connected = call(
            &paths,
            "connection.connect",
            json!({"profileId":good["id"],
            "mode":"global","operationId":"supported-link","expectedRevision":revision}),
        )
        .unwrap();
        assert_eq!(connected["ok"], true);
        assert_eq!(connected["revision"], revision + 1);
        assert_public("supported connect", &connected);
        assert!(effects.load(Ordering::Relaxed) > effects_before);
        let disconnected = call(
            &paths,
            "connection.disconnect",
            json!({
            "operationId":"stop-supported-link","expectedRevision":revision+1}),
        )
        .unwrap();
        assert_eq!(disconnected["ok"], true);
        worker.join().unwrap();
    }

    #[test]
    fn c2_v5_startup_socket_reports_saved_preference_until_explicit_write() {
        use omavless_domain::private_store::{
            IncomingSubscriptionProfile, SubscriptionMutation, SubscriptionMutationContext,
            apply_subscription_mutation, parse_private_store,
        };
        const BLOCKED: &str = "50000000-0000-4000-8000-000000000001";
        const URI: &str = "vless://11111111-1111-4111-8111-111111111111@192.0.2.1:443?security=none&type=tcp&mux=true#Saved";
        let base = tempfile::tempdir().unwrap();
        let (mut owner, _, _) = native_owner_fixture(base.path());
        owner.set_test_login_ready(true);
        let store = base.path().join("config/profiles.json");
        let subscribed = apply_subscription_mutation(
            &fs::read_to_string(&store).unwrap(),
            SubscriptionMutation::Update {
                subscription_id: SUBSCRIPTION_ID.into(),
                name: "Synthetic feed".into(),
                url: "https://example.invalid/synthetic-source".into(),
                entries: vec![IncomingSubscriptionProfile {
                    uri: URI.into(),
                    new_id: BLOCKED.into(),
                }],
                updated_at: 20,
            },
            SubscriptionMutationContext::default(),
        )
        .unwrap();
        let mut saved: Value = serde_json::from_slice(subscribed.payload()).unwrap();
        saved["startup"] =
            json!({"enabled":true,"target":"profile","profileId":BLOCKED,"mode":"global"});
        let saved_bytes = serde_json::to_vec(&saved).unwrap();
        fs::write(&store, &saved_bytes).unwrap();
        let parsed = parse_private_store(std::str::from_utf8(&saved_bytes).unwrap()).unwrap();
        assert!(
            crate::login_intent::plan_login_intent(
                crate::login_intent::LoginTrigger::FirstLogin,
                &DesiredState::default(),
                &parsed,
            )
            .is_err()
        );

        let paths = RuntimePaths::below(&base.path().join("runtime"));
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(owner, PanickingBatchTransport);
        let worker = thread::spawn(move || server.serve(Some(4)).unwrap());
        let before = call(&paths, "ui.snapshot", json!({})).unwrap();
        assert_eq!(before["revision"], 0);
        assert_eq!(before["result"]["startup"]["enabled"], true);
        assert_eq!(before["result"]["startup"]["profileId"], BLOCKED);
        assert!(
            fs::read(&store).unwrap() == saved_bytes,
            "cold read changed saved file"
        );
        let disable = call(
            &paths,
            "startup.configure",
            json!({
                "enabled":false,"target":"profile","profileId":BLOCKED,"mode":"global",
                "operationId":"disable-v5-login","expectedRevision":0,
            }),
        )
        .unwrap();
        assert_eq!(disable["ok"], true);
        assert_eq!(disable["revision"], 1);
        let disabled_bytes = fs::read(&store).unwrap();
        let disabled: Value = serde_json::from_slice(&disabled_bytes).unwrap();
        saved["startup"]["enabled"] = json!(false);
        assert!(disabled == saved, "unexpected profile or settings write");
        let noop = call(
            &paths,
            "startup.configure",
            json!({
                "enabled":false,"target":"profile","profileId":BLOCKED,"mode":"global",
                "operationId":"disable-v5-login-again","expectedRevision":1,
            }),
        )
        .unwrap();
        assert_eq!(noop["ok"], true);
        assert_eq!(noop["revision"], 1);
        let after = call(&paths, "ui.snapshot", json!({})).unwrap();
        assert_eq!(after["result"]["startup"]["enabled"], false);
        assert!(
            fs::read(&store).unwrap() == disabled_bytes,
            "no-op changed saved file"
        );
        worker.join().unwrap();
    }

    #[test]
    fn plugin_remote_subscriptions_fence_before_fetch_and_release_owner_during_http() {
        let base = temporary_base("plugin-remote-subscriptions");
        let (owner, _, _) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: started_tx,
                release: Mutex::new(release_rx),
            },
        );
        let worker = thread::spawn(move || server.serve(Some(17)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let mut revision = hello["revision"].clone();
        for (index, action, extra) in [
            (
                0,
                "subscription-add",
                json!({"name":"Private new source","url":"https://private.example/token"}),
            ),
            (
                1,
                "subscription-update",
                json!({"subscriptionId":SUBSCRIPTION_ID,"name":"Private changed source","url":"https://private.example/changed"}),
            ),
            (
                2,
                "subscription-refresh",
                json!({"subscriptionId":SUBSCRIPTION_ID}),
            ),
        ] {
            let mut params = json!({"instanceId":hello["result"]["instanceId"],"expectedRevision":revision,"operationId":format!("remote-{index}"),"action":action});
            params
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let mut stale = params.clone();
            stale["instanceId"] = json!("previous-instance");
            assert_eq!(
                call_plugin_action(&paths, stale).unwrap()["error"]["code"],
                "daemon_restarting"
            );
            assert!(matches!(
                started_rx.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            ));
            let fetch_paths = paths.clone();
            let fetch_params = params.clone();
            let fetch =
                thread::spawn(move || call_plugin_action(&fetch_paths, fetch_params).unwrap());
            started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            // Neither request can complete if the plugin route holds the owner
            // mutex across the blocked transport. Disconnect is a safe no-op.
            assert_eq!(call(&paths, "status.get", json!({})).unwrap()["ok"], true);
            assert_eq!(
                call(&paths, "connection.disconnect", json!({})).unwrap()["ok"],
                true
            );
            release_tx.send(()).unwrap();
            let applied = fetch.join().unwrap();
            assert_eq!(applied["ok"], true);
            assert_eq!(
                applied["result"],
                json!({"schemaVersion":1,"instanceId":params["instanceId"],"operationId":params["operationId"],"action":action,"applied":true,
                    "importSummary":{"accepted":1,"duplicates":0,"skipped":0,"skipReasons":{}}})
            );
            let replay = call_plugin_action(&paths, params).unwrap();
            assert_eq!(replay["result"], applied["result"]);
            assert_eq!(replay["revision"], applied["revision"]);
            assert!(matches!(
                started_rx.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            ));
            revision = applied["revision"].clone();
        }
        let deleted = call_plugin_action(&paths, json!({"instanceId":hello["result"]["instanceId"],"expectedRevision":revision,"operationId":"delete-source","action":"subscription-delete","subscriptionId":SUBSCRIPTION_ID})).unwrap();
        assert_eq!(deleted["ok"], true);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn maximum_subscription_body_refusal_preserves_owner_availability() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Instant;

        // Real loopback HTTP and private unary sockets, but a fake lifecycle
        // host: never send an adversarial feed to the installed daemon/TUN.
        for (method, over_limit) in [
            "subscriptions.add",
            "subscriptions.update",
            "subscriptions.refresh",
            "subscriptions.usage",
            "subscriptions.refresh_all",
        ]
        .into_iter()
        .flat_map(|method| [(method, false), (method, true)])
        {
            let body_len = omavless_domain::subscription_feed::MAX_SUBSCRIPTION_FEED_BYTES
                + usize::from(over_limit);
            // Usage deliberately maps an unusable feed to the same neutral
            // unavailable result as a transport failure.
            let parser_rejection = !over_limit && method != "subscriptions.usage";
            let code = if parser_rejection {
                "invalid_argument"
            } else {
                "subscription_unavailable"
            };
            let base = temporary_base("max-feed");
            let (owner, _, host_calls) = native_owner_fixture(&base);
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let url = format!("http://{}/synthetic-feed", listener.local_addr().unwrap());
            let store = base.join("config/profiles.json");
            let mut content: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
            content["subscriptions"][0]["url"] = json!(url);
            fs::write(&store, content.to_string()).unwrap();
            let before = fs::read(&store).unwrap();
            let (arrived_tx, arrived_rx) = std::sync::mpsc::sync_channel(1);
            let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
            let http = thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(10);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline);
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("synthetic HTTP accept failed: {error}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    headers.push(byte[0]);
                    assert!(headers.len() < 8192);
                }
                arrived_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                let body = vec![b'a'; body_len];
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                if let Err(error) = stream.write_all(&body) {
                    // The declared over-limit reply can be refused before the
                    // server finishes writing the body.
                    assert!(
                        over_limit
                            && matches!(
                                error.kind(),
                                io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
                            )
                    );
                }
                listener
            });
            let paths = RuntimePaths::below(&base.join("runtime"));
            let mut server = RuntimeServer::bind(paths.clone()).unwrap();
            let instance = server.instance_id.clone();
            server.register_native_owner(
                owner,
                subscription_transport::HttpsSubscriptionTransport::new(),
            );
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = stop.clone();
            let worker = thread::spawn(move || server.serve_until(&worker_stop).unwrap());
            let baseline_calls = host_calls.load(Ordering::Relaxed);
            let params = match method {
                "subscriptions.add" => {
                    json!({"name":"Synthetic new source","url":url,"operationId":"max-feed"})
                }
                "subscriptions.update" => {
                    json!({"subscriptionId":SUBSCRIPTION_ID,"name":"Synthetic changed source","url":url,"operationId":"max-feed"})
                }
                "subscriptions.usage" => json!({"subscriptionId":SUBSCRIPTION_ID}),
                "subscriptions.refresh_all" => {
                    json!({"instanceId":instance,"operationId":"max-feed"})
                }
                _ => json!({"subscriptionId":SUBSCRIPTION_ID,"operationId":"max-feed"}),
            };
            let request_paths = paths.clone();
            let first_params = params.clone();
            let request =
                thread::spawn(move || call(&request_paths, method, first_params).unwrap());
            arrived_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(call(&paths, "status.get", json!({})).unwrap()["ok"], true);
            let started = Instant::now();
            release_tx.send(()).unwrap();
            let result = request.join().unwrap();
            let terminal = if method == "subscriptions.refresh_all" {
                assert_eq!(result["ok"], true);
                let poll = json!({"instanceId":instance,"operationId":"max-feed"});
                loop {
                    let response = call(&paths, "operations.get", poll.clone()).unwrap();
                    let operation = &response["result"]["operation"];
                    if matches!(
                        operation["state"].as_str(),
                        Some("succeeded" | "failed" | "cancelled")
                    ) {
                        assert_eq!(
                            operation["state"], "failed",
                            "{method}, over_limit={over_limit}"
                        );
                        assert_eq!(operation["outcomeRevision"], 0);
                        break response;
                    }
                    assert!(started.elapsed() < Duration::from_secs(3));
                    thread::sleep(Duration::from_millis(5));
                }
            } else {
                assert_eq!(result["ok"], false);
                result
            };
            let error = if method == "subscriptions.refresh_all" {
                &terminal["result"]["operation"]["error"]
            } else {
                &terminal["error"]
            };
            assert_eq!(error["code"], code, "{method}, over_limit={over_limit}");
            if parser_rejection {
                assert_eq!(
                    error["details"]["importReasons"],
                    json!({"invalid_profile":1})
                );
            } else {
                assert!(error.get("details").is_none());
            }
            assert_eq!(terminal["revision"], 0);
            assert!(started.elapsed() < Duration::from_secs(3));

            let listener = http.join().unwrap();
            if method != "subscriptions.usage" {
                let replay = call(&paths, method, params).unwrap();
                for key in ["ok", "revision", "result", "error"] {
                    assert_eq!(replay[key], terminal[key], "{method}, replay {key}");
                }
                assert_eq!(
                    listener.accept().unwrap_err().kind(),
                    io::ErrorKind::WouldBlock
                );
            }
            assert_eq!(fs::read(&store).unwrap(), before);
            assert_eq!(
                call(&paths, "status.get", json!({})).unwrap()["revision"],
                0
            );
            assert_eq!(host_calls.load(Ordering::Relaxed), baseline_calls);
            assert_eq!(
                call(
                    &paths,
                    "connection.disconnect",
                    json!({"operationId":"after-max-feed","expectedRevision":0})
                )
                .unwrap()["ok"],
                true
            );
            for private in ["synthetic-feed", "vless://", &url] {
                assert!(!terminal.to_string().contains(private));
            }
            stop.store(true, Ordering::Release);
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn remote_subscription_fetch_does_not_block_status_or_disconnect() {
        use std::time::Instant;

        let base = temporary_base("remote-fetch");
        let (owner, _cutover, _calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: started_tx,
                release: Mutex::new(release_rx),
            },
        );
        let worker = thread::spawn(move || server.serve(Some(11)).unwrap());

        let connected = call(
            &paths,
            "connection.connect",
            json!({
                "profileId": PROFILE_ID,
                "mode": "global",
                "operationId": "connect-before-fetch",
                "expectedRevision": 0
            }),
        )
        .unwrap();
        assert_eq!(connected["ok"], true);
        assert_eq!(connected["revision"], 1);

        let refresh_paths = paths.clone();
        let refresh = thread::spawn(move || {
            call(
                &refresh_paths,
                "subscriptions.refresh",
                json!({
                    "subscriptionId": SUBSCRIPTION_ID,
                    "operationId": "subscription-refresh-conflict"
                }),
            )
            .unwrap()
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let started = Instant::now();
        let status = call(&paths, "status.get", json!({})).unwrap();
        assert_eq!(status["result"]["actual"], "connected");
        assert!(started.elapsed() < Duration::from_secs(2));

        let started = Instant::now();
        let disconnected = call(
            &paths,
            "connection.disconnect",
            json!({
                "operationId": "disconnect-during-fetch",
                "expectedRevision": 1
            }),
        )
        .unwrap();
        assert_eq!(disconnected["ok"], true);
        assert_eq!(disconnected["revision"], 2);
        assert!(started.elapsed() < Duration::from_secs(2));

        release_tx.send(()).unwrap();
        let rejected_refresh = refresh.join().unwrap();
        assert_eq!(rejected_refresh["ok"], false);
        assert_eq!(rejected_refresh["error"]["code"], "conflict");
        let rendered = rejected_refresh.to_string();
        for private in [
            "private.example",
            "subscription-token",
            "vless://",
            "192.0.2.2",
        ] {
            assert!(!rendered.contains(private));
        }

        let subscriptions = call(&paths, "subscriptions.list", json!({})).unwrap();
        assert_eq!(
            subscriptions["result"]["subscriptions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let add_paths = paths.clone();
        let add = thread::spawn(move || {
            call(
                &add_paths,
                "subscriptions.add",
                json!({
                    "name": "Second source",
                    "url": "https://second.invalid/subscription-token",
                    "operationId": "subscription-fetch-2"
                }),
            )
            .unwrap()
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        release_tx.send(()).unwrap();
        let accepted_add = add.join().unwrap();
        assert_eq!(accepted_add["ok"], true);
        assert_eq!(accepted_add["revision"], 3);
        let subscriptions = call(&paths, "subscriptions.list", json!({})).unwrap();
        assert_eq!(
            subscriptions["result"]["subscriptions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );

        let update_paths = paths.clone();
        let update = thread::spawn(move || {
            call(
                &update_paths,
                "subscriptions.update",
                json!({
                    "subscriptionId": SUBSCRIPTION_ID,
                    "name": "Updated source",
                    "url": "https://updated.invalid/subscription-token",
                    "operationId": "subscription-fetch-3"
                }),
            )
            .unwrap()
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        release_tx.send(()).unwrap();
        let accepted_update = update.join().unwrap();
        assert_eq!(accepted_update["ok"], true);
        assert_eq!(accepted_update["revision"], 4);
        let subscriptions = call(&paths, "subscriptions.list", json!({})).unwrap();
        assert_eq!(
            subscriptions["result"]["subscriptions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(
            subscriptions["result"]["subscriptions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|subscription| subscription["name"] == "Updated source")
        );

        let refresh_paths = paths.clone();
        let refresh = thread::spawn(move || {
            call(
                &refresh_paths,
                "subscriptions.refresh",
                json!({
                    "subscriptionId": SUBSCRIPTION_ID,
                    "operationId": "subscription-refresh-success"
                }),
            )
            .unwrap()
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        release_tx.send(()).unwrap();
        let accepted_refresh = refresh.join().unwrap();
        assert_eq!(accepted_refresh["ok"], true);
        assert_eq!(accepted_refresh["revision"], 5);
        let subscriptions = call(&paths, "subscriptions.list", json!({})).unwrap();
        assert_eq!(
            subscriptions["result"]["subscriptions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn remote_fetch_saturation_preserves_an_urgent_disconnect_path() {
        use std::time::Instant;

        let base = temporary_base("fetch-cap");
        let (owner, _cutover, _calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(MAX_CONCURRENT_REMOTE_FETCHES);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(MAX_CONCURRENT_REMOTE_FETCHES);
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            BlockingTransport {
                started: started_tx,
                release: Mutex::new(release_rx),
            },
        );
        let worker = thread::spawn(move || server.serve(Some(6)).unwrap());

        let mut fetches = Vec::new();
        for index in 0..MAX_CONCURRENT_REMOTE_FETCHES {
            let fetch_paths = paths.clone();
            fetches.push(thread::spawn(move || {
                call(
                    &fetch_paths,
                    "subscriptions.add",
                    json!({
                        "name": format!("Source {index}"),
                        "url": format!("https://provider{index}.invalid/private"),
                        "operationId": format!("parallel-fetch-{index}")
                    }),
                )
                .unwrap()
            }));
        }
        for _ in 0..MAX_CONCURRENT_REMOTE_FETCHES {
            started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        }

        let saturated = call(
            &paths,
            "subscriptions.add",
            json!({
                "name": "Saturated source",
                "url": "https://saturated.invalid/private",
                "operationId": "parallel-fetch-saturated"
            }),
        )
        .unwrap();
        assert_eq!(saturated["ok"], false);
        assert_eq!(saturated["error"]["code"], "busy");
        assert_eq!(saturated["error"]["retryable"], true);

        let started = Instant::now();
        let disconnected = call(
            &paths,
            "connection.disconnect",
            json!({
                "operationId": "disconnect-at-fetch-cap",
                "expectedRevision": 0
            }),
        )
        .unwrap();
        assert_eq!(disconnected["ok"], true);
        assert!(started.elapsed() < Duration::from_secs(2));

        for _ in 0..MAX_CONCURRENT_REMOTE_FETCHES {
            release_tx.send(()).unwrap();
        }
        let responses = fetches
            .into_iter()
            .map(|fetch| fetch.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            responses
                .iter()
                .filter(|response| response["ok"] == true)
                .count(),
            1
        );
        assert_eq!(
            responses
                .iter()
                .filter(|response| response["error"]["code"] == "conflict")
                .count(),
            MAX_CONCURRENT_REMOTE_FETCHES - 1
        );
        let rendered = format!("{saturated}{responses:?}");
        for private in ["provider", "saturated.invalid", "private", "vless://"] {
            assert!(!rendered.contains(private));
        }
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn bind_current_factory_registers_mutations_and_revocation_fails_closed() {
        let base = temporary_base("native-registration");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let expected_paths = paths.clone();
        let constructor_calls = Arc::new(AtomicUsize::new(0));
        let observed_calls = Arc::clone(&constructor_calls);
        let server = RuntimeServer::bind_with_owner_factory(paths.clone(), move |runtime_paths| {
            assert_eq!(runtime_paths, &expected_paths);
            observed_calls.fetch_add(1, Ordering::Relaxed);
            Ok(owner)
        })
        .unwrap();
        assert_eq!(constructor_calls.load(Ordering::Relaxed), 1);
        let worker = thread::spawn(move || server.serve(Some(20)).unwrap());

        let hello = call(&paths, "system.hello", json!({"versions": [1]})).unwrap();
        assert_eq!(hello["result"]["runtimeOwnership"], true);
        let capabilities = call(&paths, "capabilities.get", json!({})).unwrap();
        assert_eq!(capabilities["result"]["mutations"], true);
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|method| method == "connection.connect")
        );
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|method| method == "routing.set_mode")
        );
        for method in [
            "profiles.list",
            "subscriptions.list",
            "subscriptions.edit_input",
        ] {
            assert!(
                capabilities["result"]["methods"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|candidate| candidate == method)
            );
        }
        for method in [
            "subscriptions.add",
            "subscriptions.update",
            "subscriptions.delete",
            "subscriptions.refresh",
        ] {
            assert!(
                capabilities["result"]["methods"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|candidate| candidate == method)
            );
        }
        let status = call(&paths, "status.get", json!({})).unwrap();
        assert_eq!(status["result"]["actual"], "disconnected");
        let profiles = call(&paths, "profiles.list", json!({})).unwrap();
        assert_eq!(profiles["result"]["profiles"][0]["id"], PROFILE_ID);
        assert_eq!(profiles["result"]["profiles"][0]["protocol"], "vless");
        assert_eq!(profiles["result"]["profiles"][0]["favorite"], false);
        let subscriptions = call(&paths, "subscriptions.list", json!({})).unwrap();
        assert_eq!(
            subscriptions["result"]["subscriptions"][0]["profileCount"],
            0
        );
        assert_eq!(subscriptions["result"]["subscriptions"][0]["staleCount"], 0);
        let edit_input = call(
            &paths,
            "subscriptions.edit_input",
            json!({"subscriptionId": SUBSCRIPTION_ID}),
        )
        .unwrap();
        assert_eq!(edit_input["ok"], true);
        assert_eq!(edit_input["result"]["name"], "Example source");
        assert_eq!(
            edit_input["result"]["url"],
            "https://private.example/subscription-token"
        );
        let bad_edit = call(
            &paths,
            "subscriptions.edit_input",
            json!({"subscriptionId": SUBSCRIPTION_ID, "extra": true}),
        )
        .unwrap();
        assert_eq!(bad_edit["error"]["code"], "invalid_argument");
        assert!(!bad_edit.to_string().contains("private.example"));
        let rendered = format!("{profiles}{subscriptions}");
        for private in [
            "vless://",
            "11111111",
            "192.0.2.1",
            "private.example",
            "subscription-token",
        ] {
            assert!(!rendered.contains(private));
        }
        let bad_list = call(&paths, "profiles.list", json!({"extra": true})).unwrap();
        assert_eq!(bad_list["error"]["code"], "invalid_argument");

        let connected = call(
            &paths,
            "connection.connect",
            json!({
                "profileId": PROFILE_ID,
                "mode": RoutingMode::Global.as_str(),
                "operationId": "connect-1",
                "expectedRevision": 0
            }),
        )
        .unwrap();
        assert_eq!(connected["ok"], true);
        assert_eq!(connected["revision"], 1);
        let status = call(&paths, "status.get", json!({})).unwrap();
        assert_eq!(status["result"]["actual"], "connected");
        assert_eq!(status["result"]["mode"], "global");
        let mode = call(
            &paths,
            "routing.set_mode",
            json!({
                "mode": "direct",
                "operationId": "mode-1",
                "expectedRevision": 1
            }),
        )
        .unwrap();
        assert_eq!(mode["ok"], true);
        assert_eq!(mode["revision"], 2);
        let status = call(&paths, "status.get", json!({})).unwrap();
        assert_eq!(status["result"]["actual"], "connected");
        assert_eq!(status["result"]["mode"], "direct");
        let deleted = call(
            &paths,
            "subscriptions.delete",
            json!({
                "subscriptionId": SUBSCRIPTION_ID,
                "operationId": "subscription-delete-1",
                "expectedRevision": 2
            }),
        )
        .unwrap();
        assert_eq!(deleted["ok"], true);
        assert_eq!(deleted["revision"], 3);
        let subscriptions = call(&paths, "subscriptions.list", json!({})).unwrap();
        assert_eq!(
            subscriptions["result"]["subscriptions"]
                .as_array()
                .unwrap()
                .len(),
            0
        );

        write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
        let calls_before_rejection = calls.load(Ordering::Relaxed);
        let capabilities = call(&paths, "capabilities.get", json!({})).unwrap();
        assert_eq!(capabilities["result"]["runtimeOwnership"], false);
        assert_eq!(capabilities["result"]["mutations"], false);
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .all(|method| method != "connection.connect")
        );
        let rejected_list = call(&paths, "profiles.list", json!({})).unwrap();
        assert_eq!(rejected_list["error"]["code"], "capability_unavailable");
        let rejected_edit = call(
            &paths,
            "subscriptions.edit_input",
            json!({"subscriptionId": SUBSCRIPTION_ID}),
        )
        .unwrap();
        assert_eq!(rejected_edit["error"]["code"], "capability_unavailable");
        assert!(!rejected_edit.to_string().contains("private.example"));
        let rejected = call(
            &paths,
            "connection.disconnect",
            json!({"operationId": "disconnect-1", "expectedRevision": 3}),
        )
        .unwrap();
        assert_eq!(rejected["error"]["code"], "capability_unavailable");
        assert_eq!(calls.load(Ordering::Relaxed), calls_before_rejection);

        write_marker(&cutover, OwnershipPhase::Rust, 3);
        let capabilities = call(&paths, "capabilities.get", json!({})).unwrap();
        assert_eq!(capabilities["result"]["runtimeOwnership"], false);
        assert_eq!(capabilities["result"]["mutations"], false);
        let stale_owner = call(
            &paths,
            "connection.disconnect",
            json!({"operationId": "disconnect-2", "expectedRevision": 1}),
        )
        .unwrap();
        assert_eq!(stale_owner["error"]["code"], "capability_unavailable");
        assert_eq!(calls.load(Ordering::Relaxed), calls_before_rejection);

        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    #[cfg(feature = "tui")]
    fn managed_import_reason_socket_reaches_production_tui_without_effects() {
        use base64::Engine as _;
        use omavless_tui::{
            app::App,
            client,
            i18n::Locale,
            private_import::{State, Workspace},
        };
        let base = temporary_base("managed-reason-tui-socket");
        let (mut owner, _, calls) = native_owner_fixture(&base);
        owner.batch_coordinator().host_mut().fresh_result = Ok(fresh_empty_facts());
        let paths = RuntimePaths::below(&base.join("runtime"));
        let store_path = base.join("config/profiles.json");
        let original = fs::read(&store_path).unwrap();
        let calls_before = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(6)).unwrap());
        let snapshot = client::load(&mut |request| {
            call(&paths, request.method(), request.params())
                .map_err(|_| omavless_tui::model::ReadError::Unavailable)
        })
        .unwrap();
        let instance = snapshot.metadata.instance_id.clone();
        let revision = snapshot.revision;
        let now = std::time::Instant::now();
        let mut app = App::new(Locale::En);
        app.actions_enabled = true;
        app.import_enabled = true;
        app.accept(Ok(snapshot), now);
        assert!(app.import_available(now));
        for (serial, awg) in [
            (1, ""),
            (
                2,
                "Jc = 4\nJmin = 10\nJmax = 30\nS1 = 20\nS2 = 25\nH1 = 100\nH2 = 200\nH3 = 300\nH4 = 400\n",
            ),
        ] {
            let input = format!(
                "[Interface]\nPrivateKey = {}\nAddress = 2001:db8::2/128\n{awg}[Peer]\nPublicKey = {}\nAllowedIPs = 0.0.0.0/0\nEndpoint = 192.0.2.2:51820\n",
                base64::engine::general_purpose::STANDARD.encode([7_u8; 32]),
                base64::engine::general_purpose::STANDARD.encode([9_u8; 32])
            );
            let mut workspace = Workspace::new(&instance, revision, serial).unwrap();
            assert!(workspace.append(&input));
            let request = workspace.classify(now).unwrap();
            let response = call(&paths, request.method(), request.params()).unwrap();
            assert_eq!(
                response["result"]["profile"]["compatibilityNote"],
                "managed_ipv4_only"
            );
            assert!(response.to_string().len() < 256 * 1024);
            assert!(
                !response
                    .to_string()
                    .contains(&base64::engine::general_purpose::STANDARD.encode([7_u8; 32]))
            );
            app.import = Some(workspace);
            app.import_open = true;
            app.finish_import(request.settle(Ok(response)));
            let workspace = app.import.as_mut().unwrap();
            assert_eq!(workspace.state(), State::Preview);
            assert_eq!(
                workspace.preview().unwrap().managed_note_key,
                "import.managed_ipv4_only"
            );
            workspace.cancel();
            assert_eq!(workspace.input_bytes(), 0);
        }
        worker.join().unwrap();
        assert_eq!(fs::read(&store_path).unwrap(), original);
        assert_eq!(calls.load(Ordering::Relaxed), calls_before);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn import_preview_uses_current_private_store_without_effects_and_fails_closed() {
        let base = temporary_base("import-preview");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let store_path = base.join("config/profiles.json");
        let original = fs::read(&store_path).unwrap();
        let calls_before = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(10)).unwrap());
        let capabilities = call(&paths, "capabilities.get", json!({})).unwrap();
        assert!(
            capabilities["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|method| method == "imports.classify")
        );
        let duplicate = call(
            &paths,
            "imports.classify",
            json!({"input": " \nhttps://private.example/subscription-token\n"}),
        )
        .unwrap();
        assert_eq!(duplicate["revision"], 0);
        assert_eq!(
            duplicate["result"],
            json!({
                "version": 1, "kind": "subscription", "duplicate": true,
                "suggestedName": "Subscription",
            })
        );
        let profile = call(
            &paths,
            "imports.classify",
            json!({
                "input": "trojan://synthetic-password@203.0.113.1:443#SyntheticLabel",
            }),
        )
        .unwrap();
        assert_eq!(profile["revision"], 0);
        assert_eq!(profile["result"]["kind"], "profile");
        assert_eq!(profile["result"]["profile"]["protocol"], "trojan");
        assert!(!profile.to_string().contains("synthetic-password"));
        for params in [
            json!({"input": "trojan://synthetic-password@bad"}),
            json!({"input": "https://private.example/subscription-token", "duplicate": false}),
        ] {
            let response = call(&paths, "imports.classify", params).unwrap();
            assert_eq!(response["error"]["code"], "invalid_argument");
            for marker in [
                "synthetic-password",
                "private.example",
                "subscription-token",
            ] {
                assert!(!response.to_string().contains(marker));
            }
        }
        let new = call(
            &paths,
            "imports.classify",
            json!({"input": "https://example.invalid/new-token"}),
        )
        .unwrap();
        assert_eq!(new["result"]["duplicate"], false);
        assert_eq!(fs::read(&store_path).unwrap(), original);
        assert_eq!(calls.load(Ordering::Relaxed), calls_before);

        fs::write(&store_path, b"invalid-private-store").unwrap();
        let corrupt = call(
            &paths,
            "imports.classify",
            json!({"input": "https://example.invalid/new-token"}),
        )
        .unwrap();
        assert_eq!(corrupt["error"]["code"], "internal_error");
        assert!(!corrupt.to_string().contains("invalid-private-store"));
        fs::write(&store_path, &original).unwrap();
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o644)).unwrap();
        let unsafe_store = call(
            &paths,
            "imports.classify",
            json!({"input": "https://example.invalid/new-token"}),
        )
        .unwrap();
        assert_eq!(unsafe_store["error"]["code"], "internal_error");
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o600)).unwrap();
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            let response = call(
                &paths,
                "imports.classify",
                json!({"input": "https://private.example/subscription-token"}),
            )
            .unwrap();
            assert_eq!(response["error"]["code"], "capability_unavailable");
            assert!(!response.to_string().contains("subscription-token"));
        }
        assert_eq!(calls.load(Ordering::Relaxed), calls_before);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn explicit_profile_export_is_private_bounded_and_exact_owner_fenced() {
        let base = temporary_base("profile-export");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let store_path = base.join("config/profiles.json");
        let original = fs::read(&store_path).unwrap();
        let document: Value = serde_json::from_slice(&original).unwrap();
        let expected = document["profiles"][0]["uri"].as_str().unwrap().to_owned();
        let calls_before = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(11)).unwrap());
        let params = json!({"profileId":PROFILE_ID,"purpose":"file"});
        for purpose in ["file", "qr"] {
            let response = call(
                &paths,
                "profiles.export",
                json!({"profileId":PROFILE_ID,"purpose":purpose}),
            )
            .unwrap();
            assert_eq!(response["ok"], true);
            assert_eq!(response["revision"], 0);
            assert_eq!(response["result"].as_object().unwrap().len(), 2);
            assert_eq!(response["result"]["format"], "uri");
            assert!(
                response["result"]["content"] == expected,
                "export content mismatch"
            );
        }
        let list = call(&paths, "profiles.list", json!({})).unwrap();
        assert!(!list.to_string().contains(&expected));
        let missing = call(
            &paths,
            "profiles.export",
            json!({"profileId":"00000000-0000-4000-8000-000000000099","purpose":"file"}),
        )
        .unwrap();
        assert_eq!(missing["error"]["code"], "not_found");
        let invalid = call(
            &paths,
            "profiles.export",
            json!({"profileId":PROFILE_ID,"purpose":"file","path":"private-token"}),
        )
        .unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        assert!(!invalid.to_string().contains("private-token"));
        assert!(fs::read(&store_path).unwrap() == original);
        assert_eq!(calls.load(Ordering::Relaxed), calls_before);
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o644)).unwrap();
        let unsafe_store = call(&paths, "profiles.export", params.clone()).unwrap();
        assert_eq!(unsafe_store["error"]["code"], "internal_error");
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&store_path, b"private-token-corrupt").unwrap();
        let corrupt = call(&paths, "profiles.export", params.clone()).unwrap();
        assert_eq!(corrupt["error"]["code"], "internal_error");
        assert!(!corrupt.to_string().contains("private-token"));
        fs::write(&store_path, &original).unwrap();
        let target = base.join("config/saved-store.json");
        fs::rename(&store_path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &store_path).unwrap();
        let symlink = call(&paths, "profiles.export", params.clone()).unwrap();
        assert_eq!(symlink["error"]["code"], "internal_error");
        fs::remove_file(&store_path).unwrap();
        fs::rename(&target, &store_path).unwrap();
        let mut large = document.clone();
        large["profiles"][0]["uri"] = json!(format!("{expected}{}", "x".repeat(32 * 1024)));
        fs::write(&store_path, serde_json::to_vec(&large).unwrap()).unwrap();
        let oversized = call(&paths, "profiles.export", params.clone()).unwrap();
        assert_eq!(oversized["error"]["code"], "internal_error");
        assert!(!oversized.to_string().contains(&expected));
        fs::write(&store_path, &original).unwrap();
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            let revoked = call(&paths, "profiles.export", params.clone()).unwrap();
            assert_eq!(revoked["error"]["code"], "capability_unavailable");
            assert!(!revoked.to_string().contains(&expected));
        }
        assert_eq!(calls.load(Ordering::Relaxed), calls_before);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn explicit_profile_details_are_private_read_only_and_owner_fenced() {
        let base = temporary_base("profile-details");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let store_path = base.join("config/profiles.json");
        let original = fs::read(&store_path).unwrap();
        let calls_before = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(9)).unwrap());
        let params = json!({"profileId":PROFILE_ID});
        let result = call(&paths, "profiles.details", params.clone()).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["revision"], 0);
        assert_eq!(result["result"].as_object().unwrap().len(), 7);
        for key in [
            "uri",
            "uuid",
            "id",
            "password",
            "key",
            "address",
            "credentialHint",
        ] {
            assert!(result["result"].get(key).is_none());
        }
        let list = call(&paths, "profiles.list", json!({})).unwrap();
        assert!(
            !list
                .to_string()
                .contains(result["result"]["server"].as_str().unwrap())
        );
        let invalid = call(
            &paths,
            "profiles.details",
            json!({"profileId":PROFILE_ID,"private":"private-token"}),
        )
        .unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        assert!(!invalid.to_string().contains("private-token"));
        let missing = call(
            &paths,
            "profiles.details",
            json!({"profileId":"00000000-0000-4000-8000-000000000099"}),
        )
        .unwrap();
        assert_eq!(missing["error"]["code"], "not_found");
        assert!(fs::read(&store_path).unwrap() == original);
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            call(&paths, "profiles.details", params.clone()).unwrap()["error"]["code"],
            "internal_error"
        );
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&store_path, b"private-token-corrupt").unwrap();
        let corrupt = call(&paths, "profiles.details", params.clone()).unwrap();
        assert_eq!(corrupt["error"]["code"], "internal_error");
        assert!(!corrupt.to_string().contains("private-token"));
        fs::write(&store_path, &original).unwrap();
        let target = base.join("config/saved-store.json");
        fs::rename(&store_path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &store_path).unwrap();
        assert_eq!(
            call(&paths, "profiles.details", params.clone()).unwrap()["error"]["code"],
            "internal_error"
        );
        fs::remove_file(&store_path).unwrap();
        fs::rename(&target, &store_path).unwrap();
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            assert_eq!(
                call(&paths, "profiles.details", params.clone()).unwrap()["error"]["code"],
                "capability_unavailable"
            );
        }
        assert_eq!(calls.load(Ordering::Relaxed), calls_before);
        assert!(fs::read(&store_path).unwrap() == original);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn custom_rules_read_is_bounded_fenced_private_and_never_mutates() {
        let base = temporary_base("custom-rules");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let store_path = base.join("config/profiles.json");
        let mut document: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        let profile_uri = document["profiles"][0]["uri"].as_str().unwrap().to_owned();
        document["customRules"] = json!((0..omavless_domain::routing::MAX_CUSTOM_RULES).map(|i| {
            json!({"id":format!("00000000-0000-4000-8000-{i:012}"),"kind":"domain","action":"proxy","value":format!("r{i}.example.invalid"),"privateExtra":"private-token"})
        }).collect::<Vec<_>>());
        let original = serde_json::to_vec(&document).unwrap();
        fs::write(&store_path, &original).unwrap();
        let before_calls = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(10)).unwrap());
        let method = "routing.custom_rules.list";
        let caps = call(&paths, "capabilities.get", json!({})).unwrap();
        assert!(
            caps["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value == method)
        );
        let listed = call(&paths, method, json!({})).unwrap();
        assert_eq!(listed["revision"], 0);
        assert_eq!(listed["result"]["version"], 1);
        let rules = listed["result"]["rules"].as_array().unwrap();
        assert_eq!(rules.len(), omavless_domain::routing::MAX_CUSTOM_RULES);
        for (actual, expected) in rules
            .iter()
            .zip(document["customRules"].as_array().unwrap())
        {
            assert_eq!(actual.as_object().unwrap().len(), 4);
            for key in ["id", "kind", "action", "value"] {
                assert!(actual[key] == expected[key]);
            }
        }
        assert!(!listed.to_string().contains("private-token"));
        assert!(!listed.to_string().contains(&profile_uri));
        assert!(omavless_control_protocol::encode_response(&listed).is_ok());
        let status = call(&paths, "status.get", json!({})).unwrap();
        assert!(!status.to_string().contains("example.invalid"));
        let bad = call(&paths, method, json!({"path":"private-token"})).unwrap();
        assert_eq!(bad["error"]["code"], "invalid_argument");
        assert!(!bad.to_string().contains("private-token"));
        assert!(fs::read(&store_path).unwrap() == original);
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o644)).unwrap();
        let unsafe_store = call(&paths, method, json!({})).unwrap();
        assert_eq!(unsafe_store["error"]["code"], "internal_error");
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&store_path, b"private-token-corrupt").unwrap();
        let corrupt = call(&paths, method, json!({})).unwrap();
        assert_eq!(corrupt["error"]["code"], "internal_error");
        assert!(!corrupt.to_string().contains("private-token"));
        fs::write(&store_path, &original).unwrap();
        let target = base.join("config/temporary-store.json");
        fs::rename(&store_path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &store_path).unwrap();
        assert_eq!(
            call(&paths, method, json!({})).unwrap()["error"]["code"],
            "internal_error"
        );
        fs::remove_file(&store_path).unwrap();
        fs::rename(&target, &store_path).unwrap();
        document["customRules"] = json!([]);
        fs::write(&store_path, serde_json::to_vec(&document).unwrap()).unwrap();
        assert_eq!(
            call(&paths, method, json!({})).unwrap()["result"]["rules"],
            json!([])
        );
        fs::write(&store_path, &original).unwrap();
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            let revoked = call(&paths, method, json!({})).unwrap();
            assert_eq!(revoked["error"]["code"], "capability_unavailable");
            assert!(!revoked.to_string().contains("example.invalid"));
        }
        assert!(fs::read(&store_path).unwrap() == original);
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn ui_snapshot_socket_is_private_consistent_read_only_and_owner_fenced() {
        let base = temporary_base("ui-snapshot");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let store_path = base.join("config/profiles.json");
        let original = fs::read(&store_path).unwrap();
        let desired_path = base.join("state/omavless/desired.json");
        let desired_before = fs::read(&desired_path).unwrap();
        let before_calls = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(7)).unwrap());
        let caps = call(&paths, "capabilities.get", json!({})).unwrap();
        assert!(
            caps["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "ui.snapshot")
        );
        let snapshot = call(&paths, "ui.snapshot", json!({})).unwrap();
        assert_eq!(snapshot["ok"], true);
        assert_eq!(snapshot["revision"], 0);
        assert!(snapshot["result"]["instanceId"].is_string());
        assert_eq!(snapshot["result"]["schemaVersion"], 1);
        assert_eq!(snapshot["result"]["healthFresh"], false);
        assert_eq!(snapshot["result"]["liveHealth"], "unavailable");
        assert_eq!(snapshot["result"]["desired"]["connected"], false);
        assert_eq!(snapshot["result"]["profiles"][0]["id"], PROFILE_ID);
        assert_eq!(snapshot["result"]["profiles"].as_array().unwrap().len(), 1);
        assert_eq!(
            snapshot["result"]["subscriptions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(snapshot["result"]["subscriptions"][0]["profileCount"], 0);
        assert!(
            omavless_control_protocol::encode_response(&snapshot)
                .unwrap()
                .len()
                < 4096
        );
        for forbidden in [
            "://",
            "192.0.2",
            "11111111-1111-4111-8111-111111111111",
            "uri",
            "password",
            "subscriptionKey",
        ] {
            assert!(!snapshot.to_string().contains(forbidden));
        }
        assert_eq!(
            call(&paths, "ui.snapshot", json!({"path":"private-token"})).unwrap()["error"]["code"],
            "invalid_argument"
        );
        fs::write(&store_path, b"private-corrupt").unwrap();
        assert_eq!(
            call(&paths, "ui.snapshot", json!({})).unwrap()["error"]["code"],
            "internal_error"
        );
        fs::write(&store_path, &original).unwrap();
        assert_eq!(
            call(&paths, "ui.snapshot", json!({})).unwrap()["result"],
            snapshot["result"]
        );
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            assert_eq!(
                call(&paths, "ui.snapshot", json!({})).unwrap()["error"]["code"],
                "capability_unavailable"
            );
        }
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        assert_eq!(fs::read(&store_path).unwrap(), original);
        assert_eq!(fs::read(&desired_path).unwrap(), desired_before);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn preparing_candidate_cannot_read_ui_snapshot() {
        let base = temporary_base("ui-candidate");
        let (owner, _cutover, calls) = owner_fixture(&base, OwnershipPhase::CutoverPreparing);
        let before = calls.load(Ordering::Relaxed);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let worker = thread::spawn(move || server.serve(Some(1)).unwrap());
        assert_eq!(
            call(&paths, "ui.snapshot", json!({})).unwrap()["error"]["code"],
            "capability_unavailable"
        );
        assert_eq!(calls.load(Ordering::Relaxed), before);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn support_report_socket_is_shareable_read_only_and_generation_fenced() {
        let base = temporary_base("support-report");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let store_path = base.join("config/profiles.json");
        let original = fs::read(&store_path).unwrap();
        let before_calls = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(9)).unwrap());
        let method = "diagnostics.export";
        let caps = call(&paths, "capabilities.get", json!({})).unwrap();
        assert!(
            caps["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == method)
        );
        let report = call(&paths, method, json!({})).unwrap();
        assert_eq!(report["ok"], true);
        assert_eq!(report["revision"], 0);
        assert_eq!(report["result"]["schemaVersion"], 3);
        assert_eq!(report["result"]["scope"], "native_support");
        assert_eq!(
            report["result"]["runtime"]["lastKnownState"],
            "disconnected"
        );
        assert_eq!(report["result"]["coverage"]["liveHostObservation"], false);
        assert_eq!(
            report["result"]["configuration"]["inventory"]["profiles"],
            1
        );
        assert!(
            omavless_control_protocol::encode_response(&report)
                .unwrap()
                .len()
                < 4096
        );
        for forbidden in [
            PROFILE_ID,
            "://",
            "192.0.2",
            "Example",
            "profileId",
            "private-token",
        ] {
            assert!(!report.to_string().contains(forbidden));
        }
        let bad = call(&paths, method, json!({"path":"private-token"})).unwrap();
        assert_eq!(bad["error"]["code"], "invalid_argument");
        assert!(!bad.to_string().contains("private-token"));
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            call(&paths, method, json!({})).unwrap()["error"]["code"],
            "internal_error"
        );
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&store_path, b"private-token-corrupt").unwrap();
        let corrupt = call(&paths, method, json!({})).unwrap();
        assert_eq!(corrupt["error"]["code"], "internal_error");
        assert!(!corrupt.to_string().contains("private-token"));
        fs::write(&store_path, &original).unwrap();
        let target = base.join("config/temporary-store.json");
        fs::rename(&store_path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &store_path).unwrap();
        assert_eq!(
            call(&paths, method, json!({})).unwrap()["error"]["code"],
            "internal_error"
        );
        fs::remove_file(&store_path).unwrap();
        fs::rename(&target, &store_path).unwrap();
        assert_eq!(
            call(&paths, method, json!({})).unwrap()["result"],
            report["result"]
        );
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            assert_eq!(
                call(&paths, method, json!({})).unwrap()["error"]["code"],
                "capability_unavailable"
            );
        }
        worker.join().unwrap();
        assert!(fs::read(&store_path).unwrap() == original);
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn diagnostics_do_not_block_disconnect_and_reject_stale_results() {
        use std::io::{Read, Write};
        use std::sync::mpsc;
        use std::time::Instant;
        let base = temporary_base("diagnostic-detached");
        let (owner, cutover, _) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server = Arc::new(
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap(),
        );
        let request = |method, params| make_request("diagnostic-test", method, params).unwrap();
        let invalid = server
            .dispatch(&request(
                "diagnostics.rules",
                json!({"path":"private-token"}),
            ))
            .unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        assert!(!invalid.to_string().contains("private-token"));
        let disconnected = server
            .dispatch(&request("diagnostics.summary", json!({})))
            .unwrap();
        assert_eq!(disconnected["error"]["code"], "capability_unavailable");
        let connected = server
            .dispatch(&request(
                "connection.connect",
                json!({"profileId":PROFILE_ID}),
            ))
            .unwrap();
        assert_eq!(connected["ok"], true);
        let controller = paths.directory.join("mihomo.sock");
        let listener = UnixListener::bind(&controller).unwrap();
        fs::set_permissions(&controller, fs::Permissions::from_mode(0o600)).unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let core = thread::spawn(move || {
            for round in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0; 1024];
                let size = stream.read(&mut buffer).unwrap();
                assert!(buffer[..size].starts_with(b"GET /rules HTTP/1.0\r\n"));
                if round == 1 {
                    started_tx.send(()).unwrap();
                    release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                }
                let payload = json!({"rules":[{"type":"DOMAIN","payload":"11111111-1111-4111-8111-111111111111","proxy":"private-group"}]}).to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                    payload.len(),
                    payload
                )
                .unwrap();
            }
        });
        let before = fs::read(base.join("config/profiles.json")).unwrap();
        let success = server
            .dispatch(&request("diagnostics.rules", json!({})))
            .unwrap();
        assert_eq!(success["ok"], true);
        assert_eq!(
            success["result"]["rules"]["items"][0]["payload"],
            "[private]"
        );
        assert!(!success.to_string().contains("private-group"));
        assert!(fs::read(base.join("config/profiles.json")).unwrap() == before);
        let reader_server = Arc::clone(&server);
        let reader = thread::spawn(move || {
            reader_server
                .dispatch(&make_request("slow", "diagnostics.rules", json!({})).unwrap())
                .unwrap()
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let started = Instant::now();
        let status = server.dispatch(&request("status.get", json!({}))).unwrap();
        assert_eq!(status["ok"], true);
        let disconnected = server
            .dispatch(&request("connection.disconnect", json!({})))
            .unwrap();
        assert_eq!(disconnected["ok"], true);
        assert!(started.elapsed() < Duration::from_secs(1));
        release_tx.send(()).unwrap();
        let stale = reader.join().unwrap();
        assert_eq!(stale["error"]["code"], "conflict");
        assert!(stale.get("result").is_none());
        core.join().unwrap();
        write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
        let revoked = server
            .dispatch(&request("diagnostics.providers", json!({})))
            .unwrap();
        assert_eq!(revoked["error"]["code"], "capability_unavailable");
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn routing_preset_socket_is_fenced_replay_safe_and_noop_aware() {
        let base = temporary_base("routing-preset");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let template = base.join("config/route-template.yaml");
        fs::write(
            &template,
            b"mode: rule\nproxies:\n{{OMAVLESS_PROXY}}\nrules:\n  - MATCH,DIRECT\n",
        )
        .unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(12)).unwrap());
        let params = json!({"preset":"china-cn-direct","keepMode":true,"operationId":"preset","expectedRevision":0});
        let first = call(&paths, "routing.set_preset", params.clone()).unwrap();
        assert_eq!(first["ok"], true);
        assert_eq!(first["revision"], 1);
        let store = base.join("config/profiles.json");
        let bytes = fs::read(&store).unwrap();
        let selected = fs::read(&template).unwrap();
        let before_calls = calls.load(Ordering::Relaxed);
        assert_eq!(
            call(&paths, "routing.set_preset", params.clone()).unwrap()["revision"],
            1
        );
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        let noop = call(
            &paths,
            "routing.set_preset",
            json!({"preset":"china-cn-direct","keepMode":true}),
        )
        .unwrap();
        assert_eq!(noop["ok"], true);
        assert_eq!(noop["revision"], 1);
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        let mut metadata: Value = serde_json::from_slice(&bytes).unwrap();
        metadata["routingPreset"] = json!("custom");
        fs::write(&store, serde_json::to_vec(&metadata).unwrap()).unwrap();
        let metadata_only = call(
            &paths,
            "routing.set_preset",
            json!({"preset":"china-cn-direct","keepMode":true}),
        )
        .unwrap();
        assert_eq!(metadata_only["ok"], true);
        assert_eq!(metadata_only["revision"], 2);
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        assert_eq!(
            call(
                &paths,
                "routing.set_preset",
                json!({"preset":"iran-ir-direct","expectedRevision":0})
            )
            .unwrap()["error"]["code"],
            "conflict"
        );
        let invalid = call(
            &paths,
            "routing.set_preset",
            json!({"preset":"china-cn-direct","path":"private-token"}),
        )
        .unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        assert!(!invalid.to_string().contains("private-token"));
        fs::set_permissions(&template, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            call(
                &paths,
                "routing.set_preset",
                json!({"preset":"iran-ir-direct"})
            )
            .unwrap()["error"]["code"],
            "internal_error"
        );
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let pending = DesiredPaths::below(&base.join("state"))
            .directory
            .join("routing-preset.pending.json");
        fs::write(
            &pending,
            b"{\"schemaVersion\":1,\"kind\":\"routing-preset\"}\n",
        )
        .unwrap();
        fs::set_permissions(&pending, fs::Permissions::from_mode(0o600)).unwrap();
        let before_pending_calls = calls.load(Ordering::Relaxed);
        for (method, parameters) in [
            ("routing.set_preset", params.clone()),
            (
                "profiles.rename",
                json!({"profileId":PROFILE_ID,"name":"Synthetic"}),
            ),
            ("connection.disconnect", json!({})),
        ] {
            let response = call(&paths, method, parameters).unwrap();
            assert_eq!(response["error"]["code"], "manual_recovery_required");
            assert_eq!(response["revision"], 2);
        }
        assert_eq!(calls.load(Ordering::Relaxed), before_pending_calls);
        assert!(pending.exists());
        fs::remove_file(&pending).unwrap(); // Test fixture only, never runtime recovery.
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            assert_eq!(
                call(&paths, "routing.set_preset", params.clone()).unwrap()["error"]["code"],
                "capability_unavailable"
            );
        }
        assert!(fs::read(&store).unwrap() == bytes);
        assert!(fs::read(&template).unwrap() == selected);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn plugin_onboarding_completion_preserves_host_intent_and_all_fences() {
        let base = temporary_base("plugin-onboarding");
        let (mut owner, cutover, host_calls) = native_owner_fixture(&base);
        let effects = Arc::clone(&owner.batch_coordinator().host_mut().lifecycle_effects);
        let initial_effects = effects.load(Ordering::Relaxed);
        let desired_path = DesiredPaths::below(&base.join("state")).file;
        let desired_before = fs::read(&desired_path).unwrap();
        let store = base.join("config/profiles.json");
        let mut document: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
        document["onboardingComplete"] = json!(false);
        fs::write(&store, serde_json::to_vec(&document).unwrap()).unwrap();
        let initial_calls = host_calls.load(Ordering::Relaxed);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(9)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let params = json!({"instanceId":hello["result"]["instanceId"],"expectedRevision":0,"operationId":"completion","action":"onboarding-complete"});
        let original = fs::read(&store).unwrap();
        let mut stale_instance = params.clone();
        stale_instance["instanceId"] = json!("old-instance");
        assert_eq!(
            call_plugin_action(&paths, stale_instance).unwrap()["error"]["code"],
            "daemon_restarting"
        );
        assert_eq!(fs::read(&store).unwrap(), original);
        let first = call_plugin_action(&paths, params.clone()).unwrap();
        assert_eq!(first["ok"], true);
        assert_eq!(first["revision"], 1);
        assert_eq!(
            first["result"],
            json!({"schemaVersion":1,"instanceId":params["instanceId"],"operationId":"completion","action":"onboarding-complete","applied":true})
        );
        let saved: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
        assert_eq!(saved["onboardingComplete"], true);
        for field in [
            "startup",
            "startupConfigured",
            "activeId",
            "lastId",
            "routing",
        ] {
            assert_eq!(saved[field], document[field]);
        }
        let bytes = fs::read(&store).unwrap();
        assert_eq!(
            call_plugin_action(&paths, params.clone()).unwrap()["revision"],
            1
        );
        let mut stale = params.clone();
        stale["operationId"] = json!("new-completion");
        assert_eq!(
            call_plugin_action(&paths, stale).unwrap()["error"]["code"],
            "conflict"
        );
        let mut collision = params.clone();
        collision["action"] = json!("disconnect");
        assert_eq!(
            call_plugin_action(&paths, collision).unwrap()["error"]["code"],
            "conflict"
        );
        let pending = DesiredPaths::below(&base.join("state"))
            .directory
            .join("routing-preset.pending.json");
        fs::write(
            &pending,
            b"{\"schemaVersion\":1,\"kind\":\"routing-preset\"}\n",
        )
        .unwrap();
        fs::set_permissions(&pending, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            call_plugin_action(&paths, params.clone()).unwrap()["error"]["code"],
            "manual_recovery_required"
        );
        fs::remove_file(&pending).unwrap(); // Synthetic fixture only.
        write_marker(&cutover, OwnershipPhase::Rust, 3);
        assert_eq!(
            call_plugin_action(&paths, params).unwrap()["error"]["code"],
            "capability_unavailable"
        );
        assert_eq!(
            call(&paths, "startup.configure", json!({})).unwrap()["error"]["code"],
            "capability_unavailable"
        );
        assert_eq!(fs::read(&store).unwrap(), bytes);
        assert_eq!(host_calls.load(Ordering::Relaxed), initial_calls);
        assert_eq!(effects.load(Ordering::Relaxed), initial_effects);
        assert_eq!(fs::read(&desired_path).unwrap(), desired_before);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn dns_socket_save_is_store_only_replay_fenced_and_snapshot_visible() {
        let base = temporary_base("dns-socket");
        let (owner, cutover, host_calls) = native_owner_fixture(&base);
        let template = base.join("config/route-template.yaml");
        fs::write(&template, include_bytes!("../../../templates/default.yaml")).unwrap();
        fs::set_permissions(&template, fs::Permissions::from_mode(0o600)).unwrap();
        let before_template = fs::read(&template).unwrap();
        let store = base.join("config/profiles.json");
        let desired = DesiredPaths::below(&base.join("state")).file;
        let before_desired = fs::read(&desired).unwrap();
        let calls_before = host_calls.load(Ordering::Relaxed);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(7)).unwrap());
        let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
        let params = json!({"instanceId":hello["result"]["instanceId"], "expectedRevision":0,
            "operationId":"dns-plugin-save", "action":"dns-configure", "preset":"cloudflare"});
        let response = call_plugin_action(&paths, params.clone()).unwrap();
        assert_eq!(response["ok"], true);
        assert_eq!(response["revision"], 1);
        let saved = fs::read(&store).unwrap();
        assert_eq!(
            call_plugin_action(&paths, params.clone()).unwrap(),
            response
        );
        let mut stale = params.clone();
        stale["operationId"] = json!("dns-stale");
        assert_eq!(
            call_plugin_action(&paths, stale).unwrap()["error"]["code"],
            "conflict"
        );
        let mut invalid = params.clone();
        invalid["preset"] = json!("https://private.invalid/key");
        let error = call(&paths, "plugin.action", invalid).unwrap();
        assert_eq!(error["error"]["code"], "invalid_argument");
        assert!(!error.to_string().contains("private.invalid"));
        let snapshot = call(&paths, "ui.snapshot", json!({})).unwrap();
        assert_eq!(
            snapshot["result"]["dns"],
            json!({"preset":"cloudflare","source":"bundled"})
        );
        write_marker(&cutover, OwnershipPhase::Rust, 3);
        assert_eq!(
            call_plugin_action(&paths, params).unwrap()["error"]["code"],
            "capability_unavailable"
        );
        assert!(fs::read(&store).unwrap() == saved);
        assert!(fs::read(&template).unwrap() == before_template);
        assert!(fs::read(&desired).unwrap() == before_desired);
        assert_eq!(host_calls.load(Ordering::Relaxed), calls_before + 1);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn startup_plugin_action_shares_host_admission_and_exact_retry() {
        for admitted in [false, true] {
            let base = temporary_base("startup-plugin");
            let (mut owner, _, host_calls) = native_owner_fixture(&base);
            owner.set_test_login_ready(admitted);
            let calls_before = host_calls.load(Ordering::Relaxed);
            let store = base.join("config/profiles.json");
            let store_before = fs::read(&store).unwrap();
            let desired = DesiredPaths::below(&base.join("state")).file;
            let desired_before = fs::read(&desired).unwrap();
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker =
                thread::spawn(move || server.serve(Some(if admitted { 5 } else { 2 })).unwrap());
            let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
            let params = json!({"instanceId":hello["result"]["instanceId"],"expectedRevision":0,
                "operationId":"startup-plugin-save","action":"startup-configure",
                "enabled":false,"target":"last","profileId":"","mode":"global"});
            let response = call_plugin_action(&paths, params.clone()).unwrap();
            if admitted {
                assert_eq!(response["ok"], true);
                assert_eq!(response["revision"], 1);
                assert_eq!(
                    response["result"],
                    json!({"schemaVersion":1,"instanceId":params["instanceId"],
                    "operationId":"startup-plugin-save","action":"startup-configure","applied":true})
                );
                let saved = fs::read(&store).unwrap();
                assert_eq!(
                    call_plugin_action(&paths, params.clone()).unwrap(),
                    response
                );
                let mut stale = params.clone();
                stale["instanceId"] = json!("old-daemon");
                assert_eq!(
                    call_plugin_action(&paths, stale).unwrap()["error"]["code"],
                    "daemon_restarting"
                );
                let mut conflicting = params;
                conflicting["operationId"] = json!("new-operation");
                assert_eq!(
                    call_plugin_action(&paths, conflicting).unwrap()["error"]["code"],
                    "conflict"
                );
                assert_eq!(fs::read(&store).unwrap(), saved);
            } else {
                assert_eq!(response["error"]["code"], "capability_unavailable");
                assert_eq!(fs::read(&store).unwrap(), store_before);
            }
            assert_eq!(fs::read(&desired).unwrap(), desired_before);
            assert_eq!(host_calls.load(Ordering::Relaxed), calls_before);
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn startup_socket_requires_host_admission_and_preserves_current_intent() {
        for admitted in [false, true] {
            let base = temporary_base("startup-socket");
            let (mut owner, cutover, _) = native_owner_fixture(&base);
            owner.set_test_login_ready(admitted);
            let store = base.join("config/profiles.json");
            let desired = DesiredPaths::below(&base.join("state")).file;
            let desired_before = fs::read(&desired).unwrap();
            let original = fs::read(&store).unwrap();
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker =
                thread::spawn(move || server.serve(Some(if admitted { 5 } else { 2 })).unwrap());
            let caps = call(&paths, "capabilities.get", json!({})).unwrap();
            assert_eq!(
                caps["result"]["methods"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| m == "startup.configure"),
                admitted
            );
            let params = json!({"enabled":false,"target":"last","profileId":"","mode":"global","operationId":"startup-save","expectedRevision":0});
            let response = call(&paths, "startup.configure", params.clone()).unwrap();
            if admitted {
                assert_eq!(response["ok"], true);
                assert_eq!(response["revision"], 1);
                let saved = fs::read(&store).unwrap();
                assert_ne!(saved, original);
                assert_eq!(
                    call(&paths, "startup.configure", params.clone()).unwrap(),
                    response
                );
                let mut invalid = params.clone();
                invalid["unexpected"] = json!("https://private.invalid/secret");
                let error = call(&paths, "startup.configure", invalid).unwrap();
                assert_eq!(error["error"]["code"], "invalid_argument");
                assert!(!error.to_string().contains("private.invalid"));
                write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
                assert_eq!(
                    call(&paths, "startup.configure", params).unwrap()["error"]["code"],
                    "capability_unavailable"
                );
                assert_eq!(fs::read(&store).unwrap(), saved);
            } else {
                assert_eq!(response["error"]["code"], "capability_unavailable");
                assert_eq!(fs::read(&store).unwrap(), original);
            }
            assert_eq!(fs::read(&desired).unwrap(), desired_before);
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn onboarding_socket_is_store_only_idempotent_and_fenced() {
        let base = temporary_base("onboarding-completion");
        let (owner, cutover, host_calls) = native_owner_fixture(&base);
        let store = base.join("config/profiles.json");
        let mut document: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
        document["onboardingComplete"] = json!(false);
        fs::write(&store, serde_json::to_vec(&document).unwrap()).unwrap();
        let initial_calls = host_calls.load(Ordering::Relaxed);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(11)).unwrap());
        let capabilities = call(&paths, "capabilities.get", json!({})).unwrap();
        assert!(capabilities.to_string().contains("onboarding.complete"));
        let params = json!({"operationId":"completion","expectedRevision":0});
        let first = call(&paths, "onboarding.complete", params.clone()).unwrap();
        assert_eq!(first["result"], json!({"accepted":true}));
        assert_eq!(first["revision"], 1);
        let bytes = fs::read(&store).unwrap();
        let saved: Value = serde_json::from_slice(&bytes).unwrap();
        document["onboardingComplete"] = json!(true);
        // Fixture normalization may fill legacy optional fields; compare
        // normalized documents, not newly invented settings or host intent.
        for (key, value) in document.as_object().unwrap() {
            if key != "profiles" {
                assert!(saved.get(key) == Some(value));
            }
        }
        assert_eq!(
            fs::metadata(&store).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            call(&paths, "onboarding.complete", params.clone()).unwrap()["revision"],
            1
        );
        let no_change = call(
            &paths,
            "onboarding.complete",
            json!({"operationId":"new-completion","expectedRevision":1}),
        )
        .unwrap();
        assert_eq!(no_change["ok"], true);
        assert_eq!(no_change["revision"], 1);
        assert_eq!(
            call(
                &paths,
                "connection.disconnect",
                json!({"operationId":"completion"})
            )
            .unwrap()["error"]["code"],
            "conflict"
        );
        assert_eq!(
            call(&paths, "onboarding.complete", json!({"expectedRevision":0})).unwrap()["error"]["code"],
            "conflict"
        );
        let invalid = call(
            &paths,
            "onboarding.complete",
            json!({"path":"private-marker"}),
        )
        .unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        assert!(!invalid.to_string().contains("private-marker"));
        let pending = DesiredPaths::below(&base.join("state"))
            .directory
            .join("routing-preset.pending.json");
        fs::write(
            &pending,
            b"{\"schemaVersion\":1,\"kind\":\"routing-preset\"}\n",
        )
        .unwrap();
        fs::set_permissions(&pending, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            call(&paths, "onboarding.complete", params.clone()).unwrap()["error"]["code"],
            "manual_recovery_required"
        );
        fs::remove_file(&pending).unwrap(); // Synthetic fixture, not a recovery API.
        fs::set_permissions(&store, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            call(&paths, "onboarding.complete", json!({})).unwrap()["error"]["code"],
            "internal_error"
        );
        fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            assert_eq!(
                call(&paths, "onboarding.complete", params.clone()).unwrap()["error"]["code"],
                "capability_unavailable"
            );
        }
        assert_eq!(fs::read(&store).unwrap(), bytes);
        assert_eq!(host_calls.load(Ordering::Relaxed), initial_calls);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn custom_rule_mutation_socket_fences_private_values_and_replays_once() {
        let base = temporary_base("rule-mutations");
        let (owner, cutover, _calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(12)).unwrap());
        let params = json!({"kind":"domain","action":"direct","value":"example.invalid","operationId":"rule-add","expectedRevision":0});
        let first = call(&paths, "routing.custom_rules.add", params.clone()).unwrap();
        assert_eq!(first["ok"], true);
        assert_eq!(first["revision"], 1);
        assert_eq!(first["result"], json!({"accepted":true}));
        assert!(!first.to_string().contains("example.invalid"));
        let store_path = base.join("config/profiles.json");
        let bytes = fs::read(&store_path).unwrap();
        let payload: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(payload["customRules"].as_array().unwrap().len(), 1);
        let replay = call(&paths, "routing.custom_rules.add", params.clone()).unwrap();
        assert_eq!(replay["revision"], 1);
        assert!(fs::read(&store_path).unwrap() == bytes);
        let mut conflict = params.clone();
        conflict["action"] = json!("reject");
        assert_eq!(
            call(&paths, "routing.custom_rules.add", conflict).unwrap()["error"]["code"],
            "conflict"
        );
        let mut invalid = params.clone();
        invalid["path"] = json!("private-token");
        let error = call(&paths, "routing.custom_rules.add", invalid).unwrap();
        assert_eq!(error["error"]["code"], "invalid_argument");
        assert!(!error.to_string().contains("private-token"));
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            call(
                &paths,
                "routing.custom_rules.delete",
                json!({"ruleId":payload["customRules"][0]["id"]})
            )
            .unwrap()["error"]["code"],
            "internal_error"
        );
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o600)).unwrap();
        let delete = json!({"ruleId":payload["customRules"][0]["id"],"operationId":"rule-delete","expectedRevision":1});
        assert_eq!(
            call(&paths, "routing.custom_rules.delete", delete.clone()).unwrap()["revision"],
            2
        );
        assert_eq!(
            call(&paths, "routing.custom_rules.delete", delete.clone()).unwrap()["revision"],
            2
        );
        assert_eq!(
            call(
                &paths,
                "routing.custom_rules.delete",
                json!({"ruleId":payload["customRules"][0]["id"]})
            )
            .unwrap()["error"]["code"],
            "not_found"
        );
        let after = fs::read(&store_path).unwrap();
        // A interrupted preset must also fence cached custom-rule replies.
        let pending = DesiredPaths::below(&base.join("state"))
            .directory
            .join("routing-preset.pending.json");
        fs::write(
            &pending,
            b"{\"schemaVersion\":1,\"kind\":\"routing-preset\"}\n",
        )
        .unwrap();
        fs::set_permissions(&pending, fs::Permissions::from_mode(0o600)).unwrap();
        let before_pending_calls = _calls.load(Ordering::Relaxed);
        for (method, cached) in [
            ("routing.custom_rules.add", params.clone()),
            ("routing.custom_rules.delete", delete),
        ] {
            let blocked = call(&paths, method, cached).unwrap();
            assert_eq!(blocked["error"]["code"], "manual_recovery_required");
            assert_eq!(blocked["revision"], 2);
        }
        assert_eq!(_calls.load(Ordering::Relaxed), before_pending_calls);
        assert!(fs::read(&store_path).unwrap() == after);
        assert!(pending.exists());
        fs::remove_file(&pending).unwrap(); // Synthetic fixture, not runtime recovery.
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            assert_eq!(
                call(&paths, "routing.custom_rules.add", params.clone()).unwrap()["error"]["code"],
                "capability_unavailable"
            );
        }
        assert!(fs::read(&store_path).unwrap() == after);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    // Socket tests which assert an ordinary response must not stop the batch
    // scheduler merely because the last peer was accepted. Its stop acquires
    // the same dispatcher mutex that nonblocking reads intentionally refuse.
    struct RunningSocketFixture {
        stop: Arc<AtomicBool>,
        worker: Option<thread::JoinHandle<Result<()>>>,
    }

    impl RunningSocketFixture {
        fn start(server: RuntimeServer) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = Arc::clone(&stop);
            let worker = thread::spawn(move || server.serve_until(&worker_stop));
            Self {
                stop,
                worker: Some(worker),
            }
        }

        fn finish(mut self) {
            self.stop.store(true, Ordering::Release);
            self.worker.take().unwrap().join().unwrap().unwrap();
        }
    }

    impl Drop for RunningSocketFixture {
        fn drop(&mut self) {
            // Also release the fixture when an assertion unwinds. The normal
            // finish path above still checks the original worker result.
            self.stop.store(true, Ordering::Release);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    #[test]
    fn route_socket_fixture_cleanup_survives_assertion_unwind() {
        let base = temporary_base("route-fixture-unwind");
        let paths = RuntimePaths::below(&base);
        let server = RuntimeServer::bind(paths.clone()).unwrap();
        struct IntentionalRouteFixtureUnwind;
        let result = std::panic::catch_unwind(move || {
            let _serving = RunningSocketFixture::start(server);
            std::panic::panic_any(IntentionalRouteFixtureUnwind);
        });
        match result {
            Err(payload) if payload.is::<IntentionalRouteFixtureUnwind>() => (),
            Err(payload) => std::panic::resume_unwind(payload),
            Ok(()) => panic!("the intentional route-fixture unwind was not reached"),
        }
        assert!(!paths.socket.exists());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn route_check_contention_precedes_revoked_ownership_without_live_results() {
        let base = temporary_base("route-busy-revoked");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server = RuntimeServer::bind_with_owner_factory(paths, move |_| Ok(owner)).unwrap();
        write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
        let store = base.join("config/profiles.json");
        let before = fs::read(&store).unwrap();
        let host_before = calls.load(Ordering::Relaxed);
        let request = make_request(
            "route-contention",
            "routing.check",
            json!({"query":"private.example"}),
        )
        .unwrap();
        // Deliberate fixture contention proves error precedence. It is not a
        // trace of the original CI scheduler-stop interleaving.
        let held = server.dispatcher.lock().unwrap();
        let busy = server.dispatch_route_check(&request).unwrap();
        assert_eq!(busy["error"]["code"], "busy");
        assert!(busy.get("result").is_none());
        drop(held);
        let revoked = server.dispatch_route_check(&request).unwrap();
        assert_eq!(revoked["error"]["code"], "capability_unavailable");
        assert!(revoked.get("result").is_none());
        for response in [&busy, &revoked] {
            assert!(!response.to_string().contains("private.example"));
        }
        assert_eq!(fs::read(store).unwrap(), before);
        assert_eq!(calls.load(Ordering::Relaxed), host_before);
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn route_check_fastpaths_are_private_fenced_and_do_not_invent_live_results() {
        let base = temporary_base("route-fast");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let serving = RunningSocketFixture::start(server);
        let caps = call(&paths, "capabilities.get", json!({})).unwrap();
        assert!(
            caps["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|method| method == "routing.check")
        );
        let before = fs::read(base.join("config/profiles.json")).unwrap();
        let host_before = calls.load(Ordering::Relaxed);
        let unknown = call(&paths, "routing.check", json!({"query":"PRIVATE.EXAMPLE."})).unwrap();
        assert_eq!(unknown["ok"], true);
        assert_eq!(unknown["result"]["query"], "private.example");
        assert_eq!(unknown["result"]["source"], "disconnected");
        assert_eq!(unknown["revision"], 0);
        for params in [
            json!({"query":"private.example","mode":"global"}),
            json!({"query":"https://private.example/private-token"}),
        ] {
            let rejected = call(&paths, "routing.check", params).unwrap();
            assert_eq!(rejected["error"]["code"], "invalid_argument");
            assert!(!rejected.to_string().contains("private.example"));
            assert!(!rejected.to_string().contains("private-token"));
        }
        assert!(fs::read(base.join("config/profiles.json")).unwrap() == before);
        assert_eq!(calls.load(Ordering::Relaxed), host_before);
        assert_eq!(
            call(&paths, "routing.set_mode", json!({"mode":"global"})).unwrap()["ok"],
            true
        );
        let mode = call(&paths, "routing.check", json!({"query":"private.example"})).unwrap();
        assert_eq!(mode["result"]["source"], "mode");
        assert_eq!(mode["result"]["outcome"], "vpn");
        assert_eq!(
            call(&paths, "routing.set_mode", json!({"mode":"rule"})).unwrap()["ok"],
            true
        );
        assert_eq!(
            call(
                &paths,
                "connection.connect",
                json!({"profileId":PROFILE_ID})
            )
            .unwrap()["ok"],
            true
        );
        let unavailable =
            call(&paths, "routing.check", json!({"query":"private.example"})).unwrap();
        assert_eq!(unavailable["error"]["code"], "capability_unavailable");
        assert!(unavailable.get("result").is_none());
        assert_eq!(
            call(&paths, "connection.disconnect", json!({})).unwrap()["ok"],
            true
        );
        write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
        let revoked = call(&paths, "routing.check", json!({"query":"private.example"})).unwrap();
        assert_eq!(revoked["error"]["code"], "capability_unavailable");
        serving.finish();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn detached_route_observation_rechecks_store_desired_config_and_owner() {
        use std::io::{Read, Write};
        for change in ["store", "desired", "config", "owner", "disconnect"] {
            let base = temporary_base("route-fence");
            let (owner, cutover, _calls) =
                owner_fixture_with_route(&base, OwnershipPhase::Rust, true);
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let serving = RunningSocketFixture::start(server);
            assert_eq!(
                call(
                    &paths,
                    "connection.connect",
                    json!({"profileId":PROFILE_ID})
                )
                .unwrap()["ok"],
                true
            );
            let socket = paths.directory.join("mihomo.sock");
            let controller = UnixListener::bind(&socket).unwrap();
            fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
            let (started, waiting) = std::sync::mpsc::channel();
            let (release, released) = std::sync::mpsc::channel();
            let http = thread::spawn(move || {
                let (mut stream, _) = controller.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = [0; 512];
                assert!(stream.read(&mut bytes).unwrap() > 0);
                started.send(()).unwrap();
                released.recv_timeout(Duration::from_secs(3)).unwrap();
                let body = b"{\"mixed-port\":0,\"mode\":\"rule\"}";
                write!(
                    stream,
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(body).unwrap();
            });
            let query_paths = paths.clone();
            let query = thread::spawn(move || {
                call(
                    &query_paths,
                    "routing.check",
                    json!({"query":"never-sent.example"}),
                )
                .unwrap()
            });
            waiting.recv_timeout(Duration::from_secs(2)).unwrap();
            // Status remains admitted while the controller is deliberately blocked.
            assert_eq!(call(&paths, "status.get", json!({})).unwrap()["ok"], true);
            match change {
                "store" => {
                    let path = base.join("config/profiles.json");
                    let mut store: Value =
                        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                    store["onboardingComplete"] = json!(false);
                    fs::write(path, serde_json::to_vec(&store).unwrap()).unwrap();
                }
                "desired" => {
                    let desired_paths = DesiredPaths::below(&base.join("state"));
                    let mut desired =
                        crate::desired::read_desired(&desired_paths, Uid::current().as_raw())
                            .unwrap();
                    desired.connected = false;
                    desired.profile_id.clear();
                    write_desired(&desired_paths, Uid::current().as_raw(), &desired).unwrap();
                }
                "config" => fs::write(base.join("config/route.yaml"), b"changed").unwrap(),
                "owner" => write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2),
                "disconnect" => {
                    assert_eq!(
                        call(&paths, "connection.disconnect", json!({})).unwrap()["ok"],
                        true
                    );
                }
                _ => unreachable!(),
            }
            release.send(()).unwrap();
            let response = query.join().unwrap();
            let expected = if matches!(change, "owner" | "desired") {
                "capability_unavailable"
            } else {
                "conflict"
            };
            assert_eq!(response["error"]["code"], expected, "{change}");
            assert!(!response.to_string().contains("never-sent.example"));
            if change != "disconnect" {
                let _ = call(&paths, "connection.disconnect", json!({})).unwrap();
            }
            http.join().unwrap();
            serving.finish();
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn profile_editor_read_is_fenced_private_and_never_mutates() {
        let base = temporary_base("profile-editor");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let store_path = base.join("config/profiles.json");
        let original = fs::read(&store_path).unwrap();
        let document: Value = serde_json::from_slice(&original).unwrap();
        let expected = document["profiles"][0]["uri"].as_str().unwrap();
        let before_calls = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(11)).unwrap());
        let params = json!({"profileId":PROFILE_ID});
        let caps = call(&paths, "capabilities.get", json!({})).unwrap();
        assert!(
            caps["result"]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value == "profiles.edit_input")
        );
        let input = call(&paths, "profiles.edit_input", params.clone()).unwrap();
        assert_eq!(input["revision"], 0);
        assert!(
            input["result"] == json!({"name":document["profiles"][0]["name"],"input":expected}),
            "editor response mismatch"
        );
        let list = call(&paths, "profiles.list", json!({})).unwrap();
        assert!(!list.to_string().contains(expected));
        let missing = call(
            &paths,
            "profiles.edit_input",
            json!({"profileId":"00000000-0000-4000-8000-000000000099"}),
        )
        .unwrap();
        assert_eq!(missing["error"]["code"], "not_found");
        let bad = call(
            &paths,
            "profiles.edit_input",
            json!({"profileId":PROFILE_ID,"path":"private-token"}),
        )
        .unwrap();
        assert_eq!(bad["error"]["code"], "invalid_argument");
        assert!(!bad.to_string().contains("private-token"));
        assert!(fs::read(&store_path).unwrap() == original);
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        let mut managed = document.clone();
        managed["profiles"][0]["subscriptionId"] = managed["subscriptions"][0]["id"].clone();
        managed["profiles"][0]["subscriptionKey"] = json!("a".repeat(64));
        fs::write(&store_path, serde_json::to_vec(&managed).unwrap()).unwrap();
        let rejected = call(&paths, "profiles.edit_input", params.clone()).unwrap();
        assert_eq!(rejected["error"]["code"], "invalid_argument");
        assert!(!rejected.to_string().contains(expected));
        fs::write(&store_path, &original).unwrap();
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o644)).unwrap();
        let unsafe_store = call(&paths, "profiles.edit_input", params.clone()).unwrap();
        assert_eq!(unsafe_store["error"]["code"], "internal_error");
        fs::set_permissions(&store_path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&store_path, b"private-token-corrupt").unwrap();
        let corrupt = call(&paths, "profiles.edit_input", params.clone()).unwrap();
        assert_eq!(corrupt["error"]["code"], "internal_error");
        assert!(!corrupt.to_string().contains("private-token"));
        fs::write(&store_path, &original).unwrap();
        let target = base.join("config/temporary-store.json");
        fs::rename(&store_path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &store_path).unwrap();
        let symlink = call(&paths, "profiles.edit_input", params.clone()).unwrap();
        assert_eq!(symlink["error"]["code"], "internal_error");
        fs::remove_file(&store_path).unwrap();
        fs::rename(&target, &store_path).unwrap();
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            let revoked = call(&paths, "profiles.edit_input", params.clone()).unwrap();
            assert_eq!(revoked["error"]["code"], "capability_unavailable");
            assert!(!revoked.to_string().contains(expected));
        }
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn profile_import_commits_once_without_host_work_and_rejects_replay_conflicts() {
        let base = temporary_base("profile-import");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let store_path = base.join("config/profiles.json");
        let before_store: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        // This fixture has never connected. Off initialization and metadata-only
        // import must not manufacture a Last pointer to its first saved row.
        assert_eq!(before_store["activeId"], "");
        assert_eq!(before_store["lastId"], "");
        let paths = RuntimePaths::below(&base.join("runtime"));
        let before_calls = calls.load(Ordering::Relaxed);
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(8)).unwrap());
        let params = json!({
            "name": "Imported",
            "input": "trojan://synthetic-password@203.0.113.1:443#Synthetic",
            "operationId": "import-1", "expectedRevision": 0,
        });
        let first = call(&paths, "profiles.import", params.clone()).unwrap();
        assert_eq!(first["ok"], true);
        assert_eq!(first["revision"], 1);
        assert_eq!(first["result"], json!({"accepted": true}));
        let original = fs::read(&store_path).unwrap();
        let store: Value = serde_json::from_slice(&original).unwrap();
        assert_eq!(store["profiles"].as_array().unwrap().len(), 2);
        assert_eq!(store["profiles"][1]["protocol"], "trojan");
        assert_eq!(store["activeId"], before_store["activeId"]);
        assert_eq!(store["lastId"], before_store["lastId"]);
        assert!(omavless_domain::store::valid_record_id(
            store["profiles"][1]["id"].as_str().unwrap()
        ));
        assert_eq!(
            fs::metadata(&store_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let replay = call(&paths, "profiles.import", params.clone()).unwrap();
        assert_eq!(replay["revision"], 1);
        assert_eq!(replay["result"], first["result"]);
        let mut conflict = params.clone();
        conflict["name"] = json!("Different");
        let conflict = call(&paths, "profiles.import", conflict).unwrap();
        assert_eq!(conflict["error"]["code"], "conflict");
        let mut duplicate = params.clone();
        duplicate["operationId"] = json!("import-2");
        duplicate["expectedRevision"] = json!(1);
        let duplicate = call(&paths, "profiles.import", duplicate).unwrap();
        assert_eq!(duplicate["ok"], false);
        let invalid = call(
            &paths,
            "profiles.import",
            json!({
                "name": "Invalid", "input": "https://example.invalid/private-token",
            }),
        )
        .unwrap();
        assert_eq!(invalid["ok"], false);
        let extra = call(
            &paths,
            "profiles.import",
            json!({
                "name": "Invalid", "input": "private-token", "profileId": PROFILE_ID,
            }),
        )
        .unwrap();
        assert_eq!(extra["error"]["code"], "invalid_argument");
        write_marker(&cutover, OwnershipPhase::RollbackPreparing, 2);
        let revoked = call(&paths, "profiles.import", params.clone()).unwrap();
        assert_eq!(revoked["error"]["code"], "capability_unavailable");
        write_marker(&cutover, OwnershipPhase::Rust, 3);
        let stale = call(&paths, "profiles.import", params).unwrap();
        assert_eq!(stale["error"]["code"], "capability_unavailable");
        assert_eq!(fs::read(&store_path).unwrap(), original);
        assert_eq!(calls.load(Ordering::Relaxed), before_calls);
        for response in [
            first, replay, conflict, duplicate, invalid, extra, revoked, stale,
        ] {
            for private in [
                "synthetic-password",
                "203.0.113.1",
                "private-token",
                "Imported",
            ] {
                assert!(!response.to_string().contains(private));
            }
        }
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn profile_replacement_dispatch_replays_without_second_transition_and_revokes() {
        let base = temporary_base("profile-replace");
        let (owner, cutover, calls) = native_owner_fixture(&base);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let server =
            RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
        let worker = thread::spawn(move || server.serve(Some(7)).unwrap());
        let connected = call(
            &paths,
            "connection.connect",
            json!({"profileId": PROFILE_ID, "mode": "global"}),
        )
        .unwrap();
        assert_eq!(connected["ok"], true);
        let params = json!({"profileId": PROFILE_ID, "name": "Replaced",
            "input": "trojan://synthetic-password@203.0.113.1:443",
            "operationId": "replace-1", "expectedRevision": 1});
        let changed = call(&paths, "profiles.replace", params.clone()).unwrap();
        assert_eq!(changed["ok"], true);
        assert_eq!(changed["revision"], 2);
        let count = calls.load(Ordering::Relaxed);
        let replay = call(&paths, "profiles.replace", params.clone()).unwrap();
        assert_eq!(replay["revision"], 2);
        let mut noop = params.clone();
        noop["operationId"] = json!("replace-noop");
        noop["expectedRevision"] = json!(2);
        let noop = call(&paths, "profiles.replace", noop).unwrap();
        assert_eq!(noop["ok"], true);
        assert_eq!(noop["revision"], 2);
        assert_eq!(calls.load(Ordering::Relaxed), count);
        let store_path = base.join("config/profiles.json");
        let before = fs::read(&store_path).unwrap();
        let store: Value = serde_json::from_slice(&before).unwrap();
        assert_eq!(store["activeId"], PROFILE_ID);
        assert_eq!(store["profiles"][0]["protocol"], "trojan");
        let invalid = call(
            &paths,
            "profiles.replace",
            json!({
                "profileId": PROFILE_ID, "name": "New", "input": "https://example.invalid/token",
            }),
        )
        .unwrap();
        assert_eq!(invalid["error"]["code"], "invalid_argument");
        for (phase, generation) in [
            (OwnershipPhase::RollbackPreparing, 2),
            (OwnershipPhase::Rust, 3),
        ] {
            write_marker(&cutover, phase, generation);
            let rejected = call(&paths, "profiles.replace", params.clone()).unwrap();
            assert_eq!(rejected["error"]["code"], "capability_unavailable");
            assert!(!rejected.to_string().contains("synthetic-password"));
        }
        assert!(fs::read(&store_path).unwrap() == before);
        assert_eq!(calls.load(Ordering::Relaxed), count);
        for response in [changed, replay, noop, invalid] {
            assert!(!response.to_string().contains("synthetic-password"));
            assert!(!response.to_string().contains("203.0.113.1"));
        }
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn transition_candidate_is_read_only_then_promotes_in_the_same_runtime() {
        let base = temporary_base("candidate");
        let (owner, cutover, calls) = owner_fixture(&base, OwnershipPhase::CutoverPreparing);
        let paths = RuntimePaths::below(&base.join("runtime"));
        let mut server = RuntimeServer::bind(paths.clone()).unwrap();
        server.register_native_owner(
            owner,
            subscription_transport::HttpsSubscriptionTransport::new(),
        );
        let worker = thread::spawn(move || server.serve(Some(10)).unwrap());

        let hello_before = call(&paths, "system.hello", json!({"versions": [1]})).unwrap();
        let instance_id = hello_before["result"]["instanceId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(hello_before["result"]["runtimeOwnership"], false);
        let status_before = call(&paths, "status.get", json!({})).unwrap();
        assert_eq!(status_before["result"]["actual"], "disconnected");
        assert_eq!(status_before["result"]["transition"], "cutoverPreparing");
        let capabilities_before = call(&paths, "capabilities.get", json!({})).unwrap();
        assert_eq!(capabilities_before["result"]["mutations"], false);
        let calls_before_rejection = calls.load(Ordering::Relaxed);
        let rejected = call(
            &paths,
            "connection.connect",
            json!({
                "profileId": PROFILE_ID,
                "mode": RoutingMode::Global.as_str(),
                "operationId": "candidate-connect",
                "expectedRevision": 0
            }),
        )
        .unwrap();
        assert_eq!(rejected["error"]["code"], "capability_unavailable");
        assert_eq!(calls.load(Ordering::Relaxed), calls_before_rejection);

        let bootstrap = call(
            &paths,
            "runtime.transitionBootstrap",
            json!({"preparingGeneration": 1}),
        )
        .unwrap();
        assert_eq!(bootstrap["ok"], true);
        assert_eq!(bootstrap["result"]["instanceId"], instance_id);
        assert_eq!(bootstrap["result"]["rustGeneration"], 2);
        let wrong_bootstrap = call(
            &paths,
            "runtime.transitionBootstrap",
            json!({"preparingGeneration": 2}),
        )
        .unwrap();
        assert_eq!(wrong_bootstrap["error"]["code"], "conflict");

        write_marker(&cutover, OwnershipPhase::Rust, 2);
        let capabilities_after = call(&paths, "capabilities.get", json!({})).unwrap();
        assert_eq!(capabilities_after["result"]["mutations"], true);
        let hello_after = call(&paths, "system.hello", json!({"versions": [1]})).unwrap();
        assert_eq!(hello_after["result"]["instanceId"], instance_id);
        assert_eq!(hello_after["result"]["runtimeOwnership"], true);
        let status_after = call(&paths, "status.get", json!({})).unwrap();
        assert_eq!(status_after["result"]["transition"], Value::Null);
        let connected = call(
            &paths,
            "connection.connect",
            json!({
                "profileId": PROFILE_ID,
                "mode": RoutingMode::Global.as_str(),
                "operationId": "promoted-connect",
                "expectedRevision": 0
            }),
        )
        .unwrap();
        assert_eq!(connected["ok"], true);

        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn candidate_status_first_projects_promoted_and_sticky_stale_ownership() {
        for (phase, expected_owned, expected_transition) in [
            (OwnershipPhase::Rust, true, Value::Null),
            (OwnershipPhase::Legacy, false, json!("staleCandidate")),
        ] {
            let parent = std::env::var_os("OMAVLESS_T4_STATUS_FIXTURE_PARENT")
                .map_or_else(|| crate::test_temp::home_parent().unwrap(), PathBuf::from);
            let base = crate::test_temp::directory_under(&parent, "status-first").unwrap();
            let (owner, cutover, calls) = owner_fixture(&base, OwnershipPhase::CutoverPreparing);
            let baseline = calls.load(Ordering::Relaxed);
            let paths = RuntimePaths::below(&base.join("runtime"));
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker = thread::spawn(move || server.serve(Some(2)).unwrap());
            write_marker(&cutover, phase, 2);
            // No hello/capabilities call may promote or stale the candidate
            // before this FIRST status projection reaches the actual owner.
            let status = call(&paths, "status.get", json!({})).unwrap();
            assert_eq!(status["ok"], true);
            assert_eq!(status["result"]["runtimeOwnership"], expected_owned);
            assert_eq!(status["result"]["transition"], expected_transition);
            assert_eq!(status["result"]["actual"], "disconnected");
            assert_eq!(status["revision"], 0);
            if !expected_owned {
                write_marker(&cutover, OwnershipPhase::Rust, 2);
            }
            let repeated = call(&paths, "status.get", json!({})).unwrap();
            assert_eq!(repeated["result"]["runtimeOwnership"], expected_owned);
            assert_eq!(repeated["result"]["transition"], expected_transition);
            assert_eq!(calls.load(Ordering::Relaxed), baseline);
            worker.join().unwrap();
            fs::remove_dir_all(base).unwrap(); // completed known-created fixture only
        }
    }

    #[test]
    fn owner_constructor_failure_aborts_and_removes_socket() {
        let base = temporary_base("native-constructor-failure");
        let paths = RuntimePaths::below(&base);
        use production_owner::ProductionOwnerError as OwnerError;

        for (error, proven_fence) in [
            (OwnerError::HostUnavailable, true),
            (OwnerError::Busy, true),
            (OwnerError::RecoveryFailed, true),
            (OwnerError::ManualRecoveryRequired, false),
        ] {
            let result =
                RuntimeServer::bind_with_owner_factory::<FakeHost, _>(paths.clone(), |_| {
                    Err(error.with_proven_managed_stop_fence(proven_fence))
                });
            assert_eq!(result.err(), Some(RuntimeError::NativeOwnerUnavailable));
            assert!(!paths.socket.exists());
        }

        let server = RuntimeServer::bind(paths.clone()).unwrap();
        drop(server);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn managed_stop_startup_exit_status_uses_runtime_mapper() {
        const CHILD: &str = "OMAVLESS_MANAGED_STOP_EXIT_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let base = temporary_base("managed-stop-exit");
            let paths = RuntimePaths::below(&base);
            let result =
                RuntimeServer::bind_with_owner_factory::<FakeHost, _>(paths.clone(), |_| {
                    Err(
                        production_owner::ProductionOwnerError::ManualRecoveryRequired
                            .with_proven_managed_stop_fence(true),
                    )
                });
            let error = result.err().unwrap();
            assert_eq!(error, RuntimeError::ManagedStopRecoveryRequired);
            assert!(!paths.socket.exists());
            let server = RuntimeServer::bind(paths).unwrap();
            drop(server);
            fs::remove_dir_all(base).unwrap();
            use std::io::Write as _;
            writeln!(std::io::stderr().lock(), "{error}").unwrap();
            std::process::exit(i32::from(error.daemon_start_exit_status()));
        }

        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::managed_stop_startup_exit_status_uses_runtime_mapper",
                "--test-threads",
                "1",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(78));
        assert_eq!(
            output.stderr,
            b"OmaVLESS requires manual recovery after an unverified managed Stop\n"
        );
        assert_eq!(
            RuntimeError::NativeOwnerUnavailable.daemon_start_exit_status(),
            2
        );
        assert_eq!(RuntimeError::AlreadyRunning.daemon_start_exit_status(), 2);
    }

    #[test]
    fn errors_are_stable_and_do_not_echo_private_input() {
        let request = make_request("safe", "private.example/password", json!({})).unwrap();
        let response = dispatch_read_only(&request, "instance").unwrap();
        let rendered = serde_json::to_string(&response).unwrap();
        assert_eq!(response["error"]["code"], "unknown_method");
        assert!(!rendered.contains("private.example"));
        assert!(!rendered.contains("password"));
    }

    #[test]
    fn current_status_rpc_preserves_held_state_directory_and_refuses_repair() {
        const CHILD: &str = "OMAVLESS_T4_STATUS_DIRECTORY_TEST_CHILD";
        if let Some(base) = std::env::var_os(CHILD) {
            let base = PathBuf::from(base);
            assert!(base.is_absolute());
            assert!(
                base.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("ovt-status-ctime-"))
            );
            let original = fs::symlink_metadata(&base).unwrap();
            assert!(original.is_dir());
            assert_eq!(original.uid(), Uid::current().as_raw());
            assert_eq!(original.mode() & 0o7777, 0o700);
            assert!(fs::read_dir(&base).unwrap().next().is_none());
            let (owner, _, host_calls) = native_owner_fixture(&base);
            let paths = RuntimePaths::current().unwrap();
            assert_eq!(paths, RuntimePaths::below(&base.join("runtime")));
            let desired = DesiredPaths::below(&base.join("state"));
            let desired_bytes = fs::read(&desired.file).unwrap();
            let host_baseline = host_calls.load(Ordering::Relaxed);
            let server =
                RuntimeServer::bind_with_owner_factory(paths.clone(), move |_| Ok(owner)).unwrap();
            let worker = thread::spawn(move || server.serve(Some(5)).unwrap());
            let held = OpenOptions::new()
                .read(true)
                .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_DIRECTORY).bits())
                .open(&desired.directory)
                .unwrap();
            let stamp = |m: fs::Metadata| {
                [
                    m.dev(),
                    m.ino(),
                    u64::from(m.mode()),
                    u64::from(m.uid()),
                    u64::from(m.gid()),
                    m.nlink(),
                    m.len(),
                    (m.mtime() as u64)
                        .wrapping_mul(1_000_000_000)
                        .wrapping_add(m.mtime_nsec() as u64),
                    (m.ctime() as u64)
                        .wrapping_mul(1_000_000_000)
                        .wrapping_add(m.ctime_nsec() as u64),
                ]
            };
            let before = stamp(held.metadata().unwrap());
            // Ensure a filesystem-clock tick, not a service/network effect.
            thread::sleep(Duration::from_millis(20));
            let hello = call(&paths, "system.hello", json!({"versions":[1]})).unwrap();
            assert_eq!(hello["ok"], true);
            assert_eq!(hello["result"]["runtimeOwnership"], true);
            assert_eq!(stamp(held.metadata().unwrap()), before);
            let status = call(&paths, "status.get", json!({})).unwrap();
            assert_eq!(status["ok"], true);
            assert_eq!(status["result"]["desired"], "disconnected");
            assert_eq!(status["result"]["actual"], "disconnected");
            assert_eq!(
                status["result"],
                json!({"desired":"disconnected","actual":"disconnected","activeProfileId":"","mode":"rule","transition":null,"runtimeOwnership":true})
            );
            assert_eq!(status["revision"], hello["revision"]);
            let after = stamp(held.metadata().unwrap());
            assert_eq!(&after[..8], &before[..8]);
            assert_eq!(after[8], before[8]); // status must not chmod even to same mode
            assert_eq!(
                stamp(fs::symlink_metadata(&desired.directory).unwrap()),
                after
            );
            assert_eq!(fs::read(&desired.file).unwrap(), desired_bytes);
            assert_eq!(host_calls.load(Ordering::Relaxed), host_baseline);

            // A mode violation is refused, not repaired to an apparently valid
            // new directory snapshot by a read-only status request.
            fs::set_permissions(&desired.directory, fs::Permissions::from_mode(0o755)).unwrap();
            let invalid = stamp(held.metadata().unwrap());
            let refused = call(&paths, "status.get", json!({})).unwrap();
            assert_eq!(refused["ok"], false);
            assert_eq!(refused["error"]["code"], "internal_error");
            assert_eq!(stamp(held.metadata().unwrap()), invalid);
            assert_eq!(
                stamp(fs::symlink_metadata(&desired.directory).unwrap()),
                invalid
            );
            assert_eq!(fs::read(&desired.file).unwrap(), desired_bytes);

            // Move only our synthetic original directory aside. Missing and
            // symlink names must remain missing/symlink, without creation.
            let displaced = base.join("held-state");
            fs::rename(&desired.directory, &displaced).unwrap();
            let moved = stamp(held.metadata().unwrap());
            let refused = call(&paths, "status.get", json!({})).unwrap();
            assert_eq!(refused["ok"], false);
            assert_eq!(refused["error"]["code"], "internal_error");
            assert!(!desired.directory.exists());
            assert_eq!(stamp(held.metadata().unwrap()), moved);
            std::os::unix::fs::symlink(&displaced, &desired.directory).unwrap();
            let link = stamp(fs::symlink_metadata(&desired.directory).unwrap());
            let refused = call(&paths, "status.get", json!({})).unwrap();
            assert_eq!(refused["ok"], false);
            assert_eq!(refused["error"]["code"], "internal_error");
            assert_eq!(
                stamp(fs::symlink_metadata(&desired.directory).unwrap()),
                link
            );
            assert_eq!(fs::read_link(&desired.directory).unwrap(), displaced);
            assert_eq!(stamp(held.metadata().unwrap()), moved);
            assert_eq!(host_calls.load(Ordering::Relaxed), host_baseline);
            worker.join().unwrap();
            drop(held);
            fs::remove_dir_all(base).unwrap(); // owned, positively completed test fixture only
            return;
        }
        let parent = std::env::var_os("OMAVLESS_T4_STATUS_FIXTURE_PARENT")
            .map_or_else(|| crate::test_temp::home_parent().unwrap(), PathBuf::from);
        let base = crate::test_temp::directory_under(&parent, "status-ctime").unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::current_status_rpc_preserves_held_state_directory_and_refuses_repair",
                "--nocapture",
            ])
            .env(CHILD, &base)
            .env("XDG_RUNTIME_DIR", base.join("runtime"))
            .status()
            .unwrap();
        assert!(status.success());
        assert!(!base.exists());
    }

    #[test]
    fn malformed_client_does_not_terminate_runtime() {
        use std::io::{Read, Write};

        let base = temporary_base("malformed");
        let paths = RuntimePaths::below(&base);
        let server = RuntimeServer::bind(paths.clone()).unwrap();
        let worker = thread::spawn(move || server.serve(Some(2)).unwrap());

        let mut invalid = UnixStream::connect(&paths.socket).unwrap();
        invalid.write_all(b"private.example/password\n").unwrap();
        invalid.shutdown(std::net::Shutdown::Write).unwrap();
        let mut safe_error = String::new();
        invalid.read_to_string(&mut safe_error).unwrap();
        assert!(safe_error.contains("invalid_request"));
        assert!(!safe_error.contains("private.example"));
        assert!(!safe_error.contains("password"));

        let response = call(&paths, "status.get", json!({})).unwrap();
        assert_eq!(response["ok"], true);
        worker.join().unwrap();
        fs::remove_dir_all(base).unwrap();
    }
}
