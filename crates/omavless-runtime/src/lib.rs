// SPDX-License-Identifier: MIT

//! R5 runtime foundation: private IPC, lifetime ownership, and ownership-gated
//! semantic dispatch. A legacy/missing/invalid ownership marker keeps the
//! daemon read-only; only a successfully reconciled committed Rust owner can
//! register mutation methods.

mod backup_destination_candidate;
mod backup_source_candidate;
#[cfg(feature = "acceptance-connection-close")]
#[path = "experimental/close_acceptance.rs"]
pub mod close_acceptance;
#[cfg(all(
    feature = "private-pair",
    any(test, feature = "t4-manager-actor-service")
))]
pub mod developer_current_restore;
mod managed_close_receipt;
mod managed_receipt;
mod pending_private_transaction;
pub mod product_scope;
#[cfg(test)]
mod restore_abort_process_support_tests;
#[allow(dead_code)]
mod restore_cleanup_candidate;
#[allow(dead_code)]
mod restore_decision_candidate;
#[allow(dead_code)]
mod restore_executor_candidate;
#[allow(dead_code)]
mod restore_journal_candidate;
mod restore_records;
#[allow(dead_code)]
mod restore_retirement_candidate;
#[allow(dead_code)]
mod restore_slot_retirement_candidate;
mod restore_staging_candidate;
mod restore_successor_coexistence_candidate;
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
#[cfg(any(test, feature = "developer-conditional-close"))]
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
#[path = "experimental/developer_connection_close.rs"]
mod developer_connection_close;
mod diagnostic_read;
mod dns_protocol;
pub mod doctor;
#[cfg(any(test, feature = "private-pair"))]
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
#[cfg(feature = "private-pair")]
mod pair_operation;
pub mod plugin_action;
#[cfg(feature = "private-pair")]
pub mod private_pair_api;
#[cfg(feature = "private-pair")]
mod private_pair_input;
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
#[cfg(feature = "private-pair")]
mod restore_engine;
#[cfg(feature = "private-pair")]
pub mod restore_old_cli;
#[cfg(feature = "private-pair")]
mod restore_old_stopped;
#[cfg(feature = "private-pair")]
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

#[cfg(all(
    feature = "private-pair",
    any(test, feature = "t4-manager-actor-service")
))]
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
    #[cfg(feature = "private-pair")]
    fn normal_private_preview(
        &mut self,
        request: &private_pair_api::PreviewRequest,
    ) -> std::result::Result<
        (usize, usize, [u8; 32]),
        omavless_control_protocol::PrivatePreviewRefusal,
    >;
    #[cfg(feature = "private-pair")]
    fn normal_previewed_restore(
        &mut self,
        request: &private_pair_api::PreviewedRestoreRequest,
    ) -> std::result::Result<(mutation::CachedOutcome, bool), StableErrorCode>;
    #[cfg(feature = "private-pair")]
    fn normal_private_pair_available(&self) -> bool;
    #[cfg(feature = "private-pair")]
    fn normal_private_pair(
        &mut self,
        request: &private_pair_api::Request,
        action: private_pair_api::Action,
    ) -> std::result::Result<(mutation::CachedOutcome, bool), StableErrorCode>;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn refuse_unpublished_intent_pause(&mut self, revision: u64) -> bool;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_pause(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_first_rename_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_terminal_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_committed_retirement_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_committed_ticket_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_committed_complete_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_abort(
        &mut self,
        request: &developer_current_restore::AbortRequest,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_abort_retirement_cut(
        &mut self,
        request: &developer_current_restore::AbortRequest,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_restore(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError>;
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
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
    #[cfg(feature = "private-pair")]
    fn normal_private_pair_available(&self) -> bool {
        self.owner.normal_private_pair_available()
    }
    #[cfg(feature = "private-pair")]
    fn normal_private_preview(
        &mut self,
        request: &private_pair_api::PreviewRequest,
    ) -> std::result::Result<
        (usize, usize, [u8; 32]),
        omavless_control_protocol::PrivatePreviewRefusal,
    > {
        self.owner.normal_private_preview(request)
    }
    #[cfg(feature = "private-pair")]
    fn normal_previewed_restore(
        &mut self,
        request: &private_pair_api::PreviewedRestoreRequest,
    ) -> std::result::Result<(mutation::CachedOutcome, bool), StableErrorCode> {
        self.owner.normal_previewed_restore(request)
    }
    #[cfg(feature = "private-pair")]
    fn normal_private_pair(
        &mut self,
        request: &private_pair_api::Request,
        action: private_pair_api::Action,
    ) -> std::result::Result<(mutation::CachedOutcome, bool), StableErrorCode> {
        self.owner.normal_private_pair(request, action)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn refuse_unpublished_intent_pause(&mut self, revision: u64) -> bool {
        self.owner.refuse_unpublished_intent_pause(revision)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_pause(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_pause(request)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_first_rename_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_first_rename_cut(request)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_terminal_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_terminal_cut(request)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_committed_retirement_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner
            .developer_current_committed_retirement_cut(request)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_committed_ticket_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_committed_ticket_cut(request)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_committed_complete_cut(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_committed_complete_cut(request)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_abort(
        &mut self,
        request: &developer_current_restore::AbortRequest,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_abort(request)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_abort_retirement_cut(
        &mut self,
        request: &developer_current_restore::AbortRequest,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_abort_retirement_cut(request)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
    fn developer_current_backup(
        &mut self,
        request: &developer_current_restore::Request,
    ) -> std::result::Result<(), production_owner::ProductionOwnerError> {
        self.owner.developer_current_backup(request)
    }
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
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
            #[cfg(feature = "private-pair")]
            let frame = zeroize::Zeroizing::new(frame);
            let request = decode_request(&frame)?;
            #[cfg(feature = "private-pair")]
            if request["method"].as_str().is_some_and(|method| {
                private_pair_input::private_method(method) || private_pair_api::is_method(method)
            }) && frame.len() > private_pair_input::MAX_INPUT
            {
                return Err(omavless_control_protocol::ProtocolError::new(
                    StableErrorCode::InvalidArgument,
                ));
            }
            Ok(request)
        }) {
            Ok(request) => {
                #[cfg(all(
                    feature = "private-pair",
                    any(test, feature = "t4-manager-actor-service")
                ))]
                if product_scope::developer_operations_enabled()
                    && (request["method"] == developer_current_restore::PAUSE_METHOD
                        || request["method"]
                            .as_str()
                            .is_some_and(developer_current_restore::loss_cut_method))
                {
                    let result = self.publish_current_intent_pause(&request, stream);
                    let mut request = request;
                    private_pair_input::wipe_request(&mut request);
                    return result;
                }
                let result = self.dispatch(&request);
                #[cfg(feature = "private-pair")]
                {
                    let mut request = request;
                    private_pair_input::wipe_request(&mut request);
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
        #[cfg(feature = "private-pair")]
        if request["method"]
            .as_str()
            .is_some_and(private_pair_api::is_method)
        {
            return self.dispatch_private_pair(request);
        }
        #[cfg(feature = "private-pair")]
        if request["method"].as_str().is_some_and(|m| {
            private_pair_input::private_method(m) && product_scope::method_disabled(m)
        }) {
            return error_response(
                request["id"].as_str().unwrap_or("invalid"),
                0,
                StableErrorCode::CapabilityUnavailable,
                false,
                None,
            );
        }
        #[cfg(all(
            feature = "private-pair",
            any(test, feature = "t4-manager-actor-service")
        ))]
        if request["method"]
            .as_str()
            .is_some_and(private_pair_input::private_method)
        {
            return self.dispatch_developer_current_restore(request);
        }
        self.dispatch_admitted(request)
    }
    #[cfg(feature = "private-pair")]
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
    #[cfg(feature = "private-pair")]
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
    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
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

    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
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

    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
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

    #[cfg(all(
        feature = "private-pair",
        any(test, feature = "t4-manager-actor-service")
    ))]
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
            #[cfg(feature = "private-pair")]
            let pair_methods = if runtime_ownership && owner.normal_private_pair_available() {
                private_pair_api::advertised_methods()
            } else {
                &[]
            };
            #[cfg(not(feature = "private-pair"))]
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
    #[cfg(feature = "private-pair")]
    let frame = zeroize::Zeroizing::new(frame);
    #[cfg(feature = "private-pair")]
    {
        let mut request = request;
        private_pair_input::wipe_request(&mut request);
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
mod tests;
