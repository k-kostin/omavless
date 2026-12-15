// SPDX-License-Identifier: MIT

//! Fixed-argv, parent-owned Mihomo child supervision for R5.

use crate::core_readiness::ConfigReadiness;
use nix::sys::signal::{Signal, kill};
use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
use nix::unistd::{Pid, getpgid};
use omavless_mihomo::{ErrorKind, ReadOnlyEndpoint, controller_get};
use std::fmt;
use std::fs;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const MAX_PATH_BYTES: usize = 4096;
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(20);

// Only tests with an explicit observation scope retain evidence. Release
// expansion is the same fixed error; never emit private OS/process details.
macro_rules! stop_failure {
    ($stage:ident, $errno:expr) => {{
        #[cfg(test)]
        crate::core_stop_observation::record(crate::core_stop_observation::Stage::$stage, $errno);
        CoreError::StopFailed
    }};
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreError {
    InvalidArgument,
    SpawnFailed,
    ExitedBeforeReady,
    ReadinessTimedOut,
    ReadinessCancelled,
    StopFailed,
}

impl fmt::Display for CoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidArgument => "Mihomo supervisor input is invalid",
            Self::SpawnFailed => "Mihomo child could not be started",
            Self::ExitedBeforeReady => "Mihomo child exited before becoming ready",
            Self::ReadinessTimedOut => "Mihomo child did not become ready in time",
            Self::ReadinessCancelled => "Mihomo readiness wait was cancelled",
            Self::StopFailed => "Mihomo child could not be stopped",
        })
    }
}

impl std::error::Error for CoreError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopOutcome {
    /// Managed core: a verified normal shutdown of the running child.
    /// A known abnormal exit also yields false, even without our SIGKILL.
    pub graceful: bool,
}

fn valid_path(path: &Path) -> bool {
    let bytes = path.as_os_str().as_encoded_bytes();
    path.is_absolute() && !bytes.is_empty() && bytes.len() <= MAX_PATH_BYTES && !bytes.contains(&0)
}

fn executable(path: &Path) -> bool {
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

/// Read-only revocation, separate from conditional Close authority. The gate
/// covers ONLY a nonblocking socket write; never connect, read, filesystem I/O
/// or waiting. The child cannot be reaped until revoke has crossed this gate.
#[derive(Default)]
pub(crate) struct ReadLifetime(std::sync::Mutex<bool>);
impl ReadLifetime {
    pub(crate) fn revoke(&self) {
        if let Ok(mut revoked) = self.0.lock() {
            *revoked = true;
        }
    }
    pub(crate) fn live(&self) -> bool {
        self.0.lock().is_ok_and(|revoked| !*revoked)
    }
    pub(crate) fn write(
        &self,
        stream: &mut std::os::unix::net::UnixStream,
        bytes: &[u8],
    ) -> Option<usize> {
        use std::io::Write;
        stream.set_nonblocking(true).ok()?;
        let revoked = self.0.lock().ok()?;
        if *revoked {
            return None;
        }
        // Caller must keep this stream nonblocking for the lifetime of this call.
        stream.write(bytes).ok()
    }
}

pub struct OwnedCore {
    child: Option<Child>,
    controller_socket: PathBuf,
    diagnostics: crate::core_diagnostics::Capture,
    #[cfg(any(test, feature = "developer-conditional-close"))]
    conditional_lifetime: Option<Arc<crate::conditional_close_candidate::Lifetime>>,
    read_lifetime: Arc<ReadLifetime>,
    stop_forced: bool,
    managed_stop: Option<ManagedStop>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ManagedStop {
    Pending,
    Attempted,
}

pub(crate) struct CoreLogs {
    stdout: OwnedFd,
    stderr: OwnedFd,
    capture: crate::core_diagnostics::Capture,
}

impl CoreLogs {
    pub(crate) fn prepare() -> Result<Self, CoreError> {
        let (diagnostics, output) =
            crate::core_diagnostics::Capture::start().map_err(|_| CoreError::SpawnFailed)?;
        let errors = output.try_clone().map_err(|_| CoreError::SpawnFailed)?;
        Ok(Self {
            stdout: output.into(),
            stderr: errors.into(),
            capture: diagnostics,
        })
    }
}

impl OwnedCore {
    pub fn spawn(
        core: &Path,
        data_directory: &Path,
        config: &Path,
        controller_socket: &Path,
    ) -> Result<Self, CoreError> {
        Self::spawn_with_logs(
            core,
            data_directory,
            config,
            controller_socket,
            CoreLogs::prepare()?,
        )
    }

    pub(crate) fn spawn_with_logs(
        core: &Path,
        data_directory: &Path,
        config: &Path,
        controller_socket: &Path,
        logs: CoreLogs,
    ) -> Result<Self, CoreError> {
        if !valid_path(core)
            || !executable(core)
            || !valid_path(data_directory)
            || !fs::metadata(data_directory).is_ok_and(|metadata| metadata.is_dir())
            || !valid_path(config)
            || !fs::metadata(config).is_ok_and(|metadata| metadata.is_file())
            || !valid_path(controller_socket)
        {
            return Err(CoreError::InvalidArgument);
        }
        let child = Command::new(core)
            .arg("-d")
            .arg(data_directory)
            .arg("-f")
            .arg(config)
            .stdin(Stdio::null())
            .stdout(Stdio::from(logs.stdout))
            .stderr(Stdio::from(logs.stderr))
            .process_group(0)
            .spawn()
            .map_err(|_| CoreError::SpawnFailed)?;
        Ok(Self {
            child: Some(child),
            controller_socket: controller_socket.to_owned(),
            diagnostics: logs.capture,
            #[cfg(any(test, feature = "developer-conditional-close"))]
            conditional_lifetime: None,
            read_lifetime: Arc::new(ReadLifetime::default()),
            stop_forced: false,
            managed_stop: None,
        })
    }

    pub(crate) fn require_managed_stop(&mut self) {
        self.managed_stop = Some(ManagedStop::Pending);
    }

    pub(crate) fn diagnostic_reader(&self) -> crate::core_diagnostics::DiagnosticReader {
        self.diagnostics.reader()
    }

    #[must_use]
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    pub(crate) fn read_lifetime(&self) -> Arc<ReadLifetime> {
        Arc::clone(&self.read_lifetime)
    }

    #[cfg(any(test, feature = "developer-conditional-close"))]
    pub(crate) fn controller_path(&self) -> &Path {
        &self.controller_socket
    }

    // Child stays exclusively here. Revocation precedes all signal/reap work;
    // a detached old Arc can never probe a reused numeric PID.
    #[cfg(any(test, feature = "developer-conditional-close"))]
    pub(crate) fn conditional_lifetime(
        &mut self,
    ) -> Result<Arc<crate::conditional_close_candidate::Lifetime>, CoreError> {
        if !self.running()? {
            return Err(CoreError::ExitedBeforeReady);
        }
        let pid = self.pid().ok_or(CoreError::StopFailed)?;
        Ok(Arc::clone(self.conditional_lifetime.get_or_insert_with(
            || Arc::new(crate::conditional_close_candidate::Lifetime::new(pid)),
        )))
    }

    pub fn running(&mut self) -> Result<bool, CoreError> {
        let Some(pid) = self.pid() else {
            return Err(stop_failure!(ChildIdentity, None));
        };
        let pid = i32::try_from(pid).map_err(|_| stop_failure!(ChildIdentity, None))?;
        // Do not reap on observation. The waitable leader pins its process-group
        // ID until stop has drained its helpers, including post-exit helpers.
        let observation = match waitid(
            Id::Pid(Pid::from_raw(pid)),
            WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT,
        ) {
            Ok(WaitStatus::StillAlive) => Ok(true),
            Ok(WaitStatus::Exited(..) | WaitStatus::Signaled(..)) => Ok(false),
            Err(_error) => Err(stop_failure!(ChildObservation, Some(_error as i32))),
            _ => Err(stop_failure!(ChildObservation, None)),
        };
        #[cfg(any(test, feature = "developer-conditional-close"))]
        if !matches!(observation, Ok(true))
            && let Some(lifetime) = &self.conditional_lifetime
        {
            lifetime.revoke();
        }
        if !matches!(observation, Ok(true)) {
            self.read_lifetime.revoke();
        }
        observation
    }

    pub fn controller_ready(&self, timeout: Duration) -> Result<bool, CoreError> {
        if timeout.is_zero() || timeout > Duration::from_secs(5) {
            return Err(CoreError::InvalidArgument);
        }
        match controller_get(
            &self.controller_socket,
            ReadOnlyEndpoint::Version,
            timeout,
            16 * 1024,
        ) {
            Ok(response) => Ok(response.has_live_version()),
            Err(error) if error.kind() == ErrorKind::ControllerUnavailable => Ok(false),
            Err(_) => Err(CoreError::ReadinessTimedOut),
        }
    }

    pub fn wait_ready(&mut self, timeout: Duration) -> Result<(), CoreError> {
        self.wait_for(timeout, None, &|| false)
    }

    #[cfg(test)]
    pub(crate) fn wait_configured(
        &mut self,
        timeout: Duration,
        expected: &ConfigReadiness,
    ) -> Result<(), CoreError> {
        self.wait_configured_interruptible(timeout, expected, &|| false)
    }

    pub(crate) fn wait_configured_interruptible(
        &mut self,
        timeout: Duration,
        expected: &ConfigReadiness,
        stop_requested: &dyn Fn() -> bool,
    ) -> Result<(), CoreError> {
        self.wait_for(timeout, Some(expected), stop_requested)
    }

    pub(crate) fn configured_ready(&self, timeout: Duration, expected: &ConfigReadiness) -> bool {
        !timeout.is_zero()
            && timeout <= Duration::from_secs(5)
            && self.pid().is_some_and(|pid| {
                expected.ready_for_pid(&self.controller_socket, pid, Instant::now() + timeout)
            })
    }

    fn wait_for(
        &mut self,
        timeout: Duration,
        expected: Option<&ConfigReadiness>,
        stop_requested: &dyn Fn() -> bool,
    ) -> Result<(), CoreError> {
        if timeout.is_zero() || timeout > Duration::from_secs(120) {
            return Err(CoreError::InvalidArgument);
        }
        let deadline = Instant::now() + timeout;
        loop {
            if stop_requested() {
                return Err(CoreError::ReadinessCancelled);
            }
            if !self.running()? {
                return Err(CoreError::ExitedBeforeReady);
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .filter(|value| !value.is_zero())
                .ok_or(CoreError::ReadinessTimedOut)?;
            let budget = remaining.min(Duration::from_millis(250));
            let ready = match expected {
                Some(expected) => {
                    let attempt_deadline = Instant::now() + budget;
                    let pid = self.pid().ok_or(CoreError::ExitedBeforeReady)?;
                    if expected.ready_for_pid(&self.controller_socket, pid, attempt_deadline) {
                        true
                    } else {
                        // Startup-only correction; configured_ready remains a
                        // read-only observation and cannot change selectors.
                        !stop_requested()
                            && self.running()?
                            && self.pid().is_some_and(|pid| {
                                expected.restore_selection(
                                    &self.controller_socket,
                                    pid,
                                    attempt_deadline,
                                ) && expected.ready_for_pid(
                                    &self.controller_socket,
                                    pid,
                                    attempt_deadline,
                                )
                            })
                    }
                }
                None => self.controller_ready(budget).unwrap_or(false),
            };
            if stop_requested() {
                return Err(CoreError::ReadinessCancelled);
            }
            if ready && Instant::now() < deadline {
                return if self.running()? {
                    Ok(())
                } else {
                    Err(CoreError::ExitedBeforeReady)
                };
            }
            thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
        }
    }

    pub fn stop(&mut self, timeout: Duration) -> Result<StopOutcome, CoreError> {
        if timeout.is_zero() || timeout > Duration::from_secs(60) {
            return Err(CoreError::InvalidArgument);
        }
        self.stop_until(Instant::now() + timeout)
    }

    pub(crate) fn stop_until(&mut self, deadline: Instant) -> Result<StopOutcome, CoreError> {
        let start = Instant::now();
        let timeout = deadline.saturating_duration_since(start);
        if timeout.is_zero() || timeout > Duration::from_secs(60) {
            return Err(CoreError::InvalidArgument);
        }
        let managed = self.managed_stop.is_some();
        if self.managed_stop == Some(ManagedStop::Attempted) {
            return Err(CoreError::StopFailed);
        }
        if managed {
            self.managed_stop = Some(ManagedStop::Attempted);
        }
        self.read_lifetime.revoke();
        #[cfg(any(test, feature = "developer-conditional-close"))]
        if let Some(lifetime) = &self.conditional_lifetime {
            lifetime.revoke();
        }
        // Establish that this is still our unreaped child before signalling.
        // No path in OwnedCore reaps before group cleanup succeeds.
        let was_running = self.running()?;
        let Some(pid) = self.pid() else {
            return Err(stop_failure!(ChildIdentity, None));
        };
        let pid = i32::try_from(pid).map_err(|_| stop_failure!(ChildIdentity, None))?;
        if pid <= 1
            || getpgid(Some(Pid::from_raw(pid)))
                .map_err(|_error| stop_failure!(ProcessGroup, Some(_error as i32)))?
                != Pid::from_raw(pid)
        {
            return Err(stop_failure!(ProcessGroup, None));
        }
        if !managed
            || was_running
            || crate::core_group::group_has_live_members(Path::new("/proc"), pid)
                .map_err(|_| stop_failure!(InventoryRoot, None))?
        {
            kill(Pid::from_raw(-pid), Signal::SIGTERM)
                .map_err(|_error| stop_failure!(TermSignal, Some(_error as i32)))?;
        }
        let grace_deadline = start + timeout.mul_f32(0.8);
        let mut empty_observations = 0;
        while Instant::now() < deadline {
            if !self.running()?
                && !crate::core_group::group_has_live_members(Path::new("/proc"), pid)
                    .map_err(|_| stop_failure!(InventoryRoot, None))?
            {
                empty_observations += 1;
                if empty_observations >= 2 {
                    let Some(child) = self.child.as_mut() else {
                        return Err(stop_failure!(Reap, None));
                    };
                    let status = child
                        .wait()
                        .map_err(|_error| stop_failure!(Reap, _error.raw_os_error()))?;
                    self.child.take();
                    // The pinned managed core handles TERM in Go and exits
                    // successfully after shutdown. An earlier exit, a signal
                    // or nonzero status cannot stand in for that path.
                    return Ok(StopOutcome {
                        graceful: !self.stop_forced
                            && (!managed || (was_running && status.success())),
                    });
                }
            } else {
                empty_observations = 0;
            }
            if Instant::now() >= grace_deadline {
                // The leader remains unreaped, so even after its exit this
                // cannot address a recycled PGID. Repeat for late-forked helpers.
                kill(Pid::from_raw(-pid), Signal::SIGKILL)
                    .map_err(|_error| stop_failure!(KillSignal, Some(_error as i32)))?;
                self.stop_forced = true;
            }
            thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
        }
        // Keep the identity pinned for retry/manual recovery, never pretend
        // the tree is gone merely because the direct child exited.
        Err(stop_failure!(Deadline, None))
    }
}

impl Drop for OwnedCore {
    fn drop(&mut self) {
        // Managed children are stopped by the host that owns the durable
        // fence and can verify cleanup. Drop here cannot repeat that attempt.
        if self.child.is_some() && self.managed_stop.is_none() {
            let _ = self.stop(Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    fn root(_label: &str) -> PathBuf {
        // The scenario remains in the test name; putting its long description
        // and a nanosecond timestamp into the controller's Unix-socket pathname
        // exhausts SUN_LEN even with an ordinary HOME-based TMPDIR.
        crate::test_temp::directory("core").unwrap()
    }

    fn socket_root() -> PathBuf {
        crate::test_temp::directory_under(&crate::test_temp::home_parent().unwrap(), "core")
            .unwrap()
    }

    fn script(root: &Path, body: &str) -> PathBuf {
        let path = root.join("fake-core");
        let staged = root.join(".fake-core.staged");
        fs::write(&staged, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(staged, &path).unwrap();
        // Some overlay-backed test runners briefly report ETXTBSY when an
        // executable is spawned immediately after publication. Production
        // starts an already-installed Mihomo binary, so keep this bounded
        // settling delay confined to the ephemeral test fixture.
        thread::sleep(Duration::from_millis(20));
        path
    }

    fn config(root: &Path) -> PathBuf {
        let path = root.join("config.yaml");
        fs::write(&path, "mode: rule\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        path
    }

    #[test]
    fn child_output_is_counted_privately_without_changing_supervision() {
        let root = root("log-categories");
        let core_path = script(
            &root,
            "printf 'level=warning msg=DNS resolve failed private-token\\n'\nprintf 'level=error msg=TLS handshake error private-token\\n' >&2\nexec sleep 60",
        );
        let mut core =
            OwnedCore::spawn(&core_path, &root, &config(&root), &root.join("unused.sock")).unwrap();
        let counts = core.diagnostic_reader();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let value = serde_json::to_value(counts.snapshot()).unwrap();
            if value["dnsErrors"] == 1 && value["tlsErrors"] == 1 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "both output streams must be drained"
            );
            thread::sleep(POLL_INTERVAL);
        }
        assert!(core.running().unwrap());
        assert!(core.stop(Duration::from_secs(5)).is_ok());
        drop(core);
        let value = serde_json::to_value(counts.snapshot()).unwrap();
        assert_eq!(value["finished"], true);
        assert!(!value.to_string().contains("private-token"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn helper_resources_are_drained_even_after_leader_exit_or_term_spawn() {
        use nix::fcntl::{Flock, FlockArg};
        // Execute the checked-in fixture, not an executable freshly written
        // while parallel tests are spawning children. This avoids publication
        // races without retrying production spawn or relaxing cleanup checks.
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/owned_core_helper_fixture.py")
            .canonicalize()
            .expect("checked-in helper fixture must exist");
        struct Unrelated(Child);
        impl Drop for Unrelated {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut unrelated = Unrelated(Command::new("/usr/bin/sleep").arg("60").spawn().unwrap());
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_file(self.0.join("keep-running"));
            }
        }
        for (spawn, helper, early) in [
            ("startup", "exit-term", false),
            ("startup", "ignore-term", false),
            ("term", "ignore-term", false),
            ("startup", "ignore-term", true),
        ] {
            let root = root("inherited-resource");
            let cleanup = Cleanup(root.clone());
            let config = root.join("config.json");
            fs::write(&config, format!(r#"{{"spawn":"{spawn}","helper":"{helper}","detach":false,"exitAfterReady":{early}}}"#)).unwrap();
            let mut core =
                OwnedCore::spawn(&fixture, &root, &config, &root.join("unused.sock")).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while !root.join("core-ready").exists() {
                assert!(Instant::now() < deadline, "fixture readiness");
                thread::sleep(POLL_INTERVAL);
            }
            if early {
                while core.running().unwrap() {
                    assert!(Instant::now() < deadline, "early exit");
                    thread::sleep(POLL_INTERVAL);
                }
                // Repeated observations must leave the zombie/PGID pinned.
                assert!(!core.running().unwrap());
            }
            let resource = fs::File::open(root.join("resource")).unwrap();
            assert!(Flock::lock(resource, FlockArg::LockExclusiveNonblock).is_err());
            // This is a resource/exclusivity test, not a one-second latency
            // contract. Stop reserves 80% for TERM; the old one-second test
            // left only 200ms for KILL scheduling and two complete /proc scans
            // while the rest of the workspace tests were spawning processes.
            // Use the normal caller budget without changing production timing.
            let outcome = core.stop(Duration::from_secs(5)).unwrap_or_else(|error| {
                panic!("helper cleanup ({spawn}, {helper}, early={early}): {error:?}")
            });
            assert!(
                root.join("helper-ready").exists(),
                "helper must actually spawn ({spawn}, {helper}, early={early})"
            );
            if helper == "ignore-term" {
                // A fixture expiring by itself must not masquerade as proof
                // that the owned-group escalation path drained its resource.
                assert!(!outcome.graceful, "ignored TERM must require escalation");
            }
            let resource = fs::File::open(root.join("resource")).unwrap();
            let released = Flock::lock(resource, FlockArg::LockExclusiveNonblock);
            assert!(
                released.is_ok(),
                "stop returned with an inherited resource held"
            );
            assert!(core.pid().is_none());
            assert!(unrelated.0.try_wait().unwrap().is_none());
            drop(released);
            drop(core);
            drop(cleanup);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn lost_waitable_child_identity_refuses_group_signal() {
        use crate::core_stop_observation::{Failure, Scope, Stage};
        let observation = Scope::enter();
        let root = root("reaped-identity");
        let executable = script(&root, "exit 0");
        let config = config(&root);
        let mut core =
            OwnedCore::spawn(&executable, &root, &config, &root.join("unused.sock")).unwrap();
        core.child.as_mut().unwrap().wait().unwrap();
        assert_eq!(
            core.stop(Duration::from_secs(1)),
            Err(CoreError::StopFailed)
        );
        assert_eq!(
            observation.failure(),
            Some(Failure {
                stage: Stage::ChildObservation,
                errno: Some(nix::errno::Errno::ECHILD as i32),
                injected: false,
            })
        );
        core.child.take();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fixed_argv_child_is_owned_and_stops_gracefully() {
        let root = root("graceful");
        let core = script(
            &root,
            "trap 'exit 0' TERM INT\nwhile :; do sleep 0.05; done",
        );
        let config = config(&root);
        let mut owned = OwnedCore::spawn(&core, &root, &config, &root.join("controller.sock"))
            .expect("spawn fixed child");
        assert!(owned.pid().is_some());
        assert!(owned.running().unwrap());
        assert!(owned.stop(Duration::from_secs(2)).unwrap().graceful);
        assert!(owned.pid().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn early_exit_and_readiness_timeout_are_bounded() {
        let early_root = root("early");
        let early = script(&early_root, "exit 7");
        let early_config = config(&early_root);
        let mut owned = OwnedCore::spawn(
            &early,
            &early_root,
            &early_config,
            &early_root.join("controller.sock"),
        )
        .unwrap();
        assert_eq!(
            owned.wait_ready(Duration::from_secs(1)),
            Err(CoreError::ExitedBeforeReady)
        );
        assert_eq!(
            owned.wait_configured(
                Duration::from_secs(1),
                &ConfigReadiness::new(crate::desired::RoutingMode::Global, "Synthetic".into())
            ),
            Err(CoreError::ExitedBeforeReady)
        );
        drop(owned);
        fs::remove_dir_all(early_root).unwrap();

        let timeout_root = root("timeout");
        let hanging = script(
            &timeout_root,
            "trap 'exit 0' TERM INT\nwhile :; do sleep 0.05; done",
        );
        let timeout_config = config(&timeout_root);
        let mut owned = OwnedCore::spawn(
            &hanging,
            &timeout_root,
            &timeout_config,
            &timeout_root.join("controller.sock"),
        )
        .unwrap();
        assert_eq!(
            owned.wait_ready(Duration::from_millis(80)),
            Err(CoreError::ReadinessTimedOut)
        );
        assert!(owned.stop(Duration::from_secs(2)).unwrap().graceful);
        match fs::remove_dir_all(timeout_root) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => panic!("cleanup failed: {error}"),
        }
    }

    #[test]
    fn foreign_same_user_controller_cannot_promote_owned_core_readiness() {
        use crate::desired::RoutingMode;
        use serde_json::json;
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        use std::sync::{
            Arc,
            atomic::{AtomicU8, Ordering},
        };

        let root = socket_root();
        let socket = root.join("controller.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(AtomicU8::new(0));
        let serving = Arc::clone(&state);
        let worker = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && serving.load(Ordering::SeqCst) != 255 {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                };
                stream
                    .set_read_timeout(Some(Duration::from_millis(200)))
                    .unwrap();
                let mut request = [0_u8; 512];
                let Ok(count) = stream.read(&mut request) else {
                    continue;
                };
                if count == 0 {
                    continue;
                }
                let request = std::str::from_utf8(&request[..count]).unwrap();
                let stage = serving.load(Ordering::SeqCst);
                let payload = if request.starts_with("GET /version ") {
                    json!({"version":"synthetic"})
                } else if request.starts_with("GET /configs ") {
                    json!({"mode": if stage == 0 {"direct"} else {"global"}})
                } else if request.starts_with("GET /rules ") {
                    json!({"rules":[]})
                } else if request.starts_with("GET /providers/rules ") {
                    json!({"providers":{}})
                } else if request.starts_with("GET /proxies ") {
                    json!({"proxies": {
                        "Synthetic": {"type":"Vless"},
                        "PROXY": {"type":"Selector", "now":"Synthetic", "all":["Synthetic"]},
                        "GLOBAL": {"type":"Selector", "now":if stage == 2 {"DIRECT"} else {"PROXY"}, "all":["PROXY"]}
                    }})
                } else {
                    panic!("unexpected fixed endpoint");
                };
                let body = payload.to_string();
                let status = if stage == 3 {
                    "503 Unavailable"
                } else {
                    "200 OK"
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let core = script(
            &root,
            "trap 'exit 0' TERM INT\nwhile :; do sleep 0.05; done",
        );
        let mut owned = OwnedCore::spawn(&core, &root, &config(&root), &socket).unwrap();
        let expected = ConfigReadiness::new(RoutingMode::Global, "Synthetic".into());
        assert!(owned.controller_ready(Duration::from_millis(250)).unwrap());
        let started = Instant::now();
        assert_eq!(
            owned.wait_configured(Duration::from_millis(80), &expected),
            Err(CoreError::ReadinessTimedOut)
        );
        assert!(started.elapsed() < Duration::from_millis(700));
        let changing = Arc::clone(&state);
        let delayed = thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            changing.store(1, Ordering::SeqCst);
        });
        delayed.join().unwrap();
        // This fixture is a valid controller owned by the test process, NOT by
        // the spawned child. Correct-looking payloads cannot authenticate it.
        assert!(expected.ready_for_pid(
            &socket,
            std::process::id(),
            Instant::now() + Duration::from_secs(1)
        ));
        assert_eq!(
            owned.wait_configured(Duration::from_millis(80), &expected),
            Err(CoreError::ReadinessTimedOut)
        );
        assert!(!owned.configured_ready(Duration::from_millis(250), &expected));
        state.store(2, Ordering::SeqCst);
        assert!(!owned.configured_ready(Duration::from_millis(250), &expected));
        state.store(3, Ordering::SeqCst);
        assert!(!owned.configured_ready(Duration::from_millis(250), &expected));
        assert!(owned.stop(Duration::from_secs(2)).unwrap().graceful);
        assert!(owned.pid().is_none());
        state.store(255, Ordering::SeqCst);
        worker.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn term_resistant_owned_child_is_reaped_with_a_forced_stop_outcome() {
        let root = root("forced-stop");
        let executable = script(&root, "trap '' TERM\n: > \"$2/ready\"\nexec sleep 60");
        let mut core = OwnedCore::spawn(
            &executable,
            &root,
            &config(&root),
            &root.join("unused.sock"),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !root.join("ready").is_file() {
            assert!(
                Instant::now() < deadline,
                "test child did not install its TERM handler"
            );
            thread::sleep(POLL_INTERVAL);
        }
        assert_eq!(
            core.stop(Duration::from_secs(1)),
            Ok(StopOutcome { graceful: false }),
        );
        assert!(core.pid().is_none());
        drop(core);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn actual_child_pid_managed_ready_and_extended_stop_budget_are_enforced() {
        use crate::desired::RoutingMode;
        let root = socket_root();
        let controller = root.join("controller.py");
        fs::write(&controller, r#"
import json, os, pathlib, socket, sys
root=pathlib.Path(sys.argv[sys.argv.index('-d')+1])
listener=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)
listener.bind(str(root/'controller.sock'))
os.chmod(root/'controller.sock',0o600)
listener.listen(8)
while True:
    peer,_=listener.accept()
    with peer:
        request=peer.recv(4096)
        if not request: continue
        path=request.split(b' ')[1]
        if path==b'/configs':
            value={'mode':'rule','tun':{'enable':True,'disable-system-dns':True,
                'omavless-dns-broker':True,'omavless-dns-ready':(root/'ready').exists()}}
        elif path==b'/rules': value={'rules':[]}
        elif path==b'/providers/rules': value={'providers':{}}
        elif path==b'/proxies': value={'proxies':{'Synthetic':{'type':'Vless'}}}
        else: raise RuntimeError('unexpected fixture request')
        body=json.dumps(value).encode()
        try: peer.sendall(b'HTTP/1.0 200 OK\r\nContent-Length: '+str(len(body)).encode()+b'\r\n\r\n'+body)
        except BrokenPipeError: pass
"#).unwrap();
        let executable = script(
            &root,
            &format!("exec /usr/bin/python3 '{}' \"$@\"", controller.display()),
        );
        let mut owned = OwnedCore::spawn(
            &executable,
            &root,
            &config(&root),
            &root.join("controller.sock"),
        )
        .unwrap();
        let expected = ConfigReadiness::from_generated_config(
            RoutingMode::Rule,
            "Synthetic".into(),
            "tun:\n  enable: true\n  disable-system-dns: true\n  omavless-dns-broker: true\n",
        )
        .unwrap();
        assert_eq!(
            owned.wait_configured(Duration::from_millis(100), &expected),
            Err(CoreError::ReadinessTimedOut)
        );
        let polls = std::cell::Cell::new(0);
        let requested = || {
            polls.set(polls.get() + 1);
            polls.get() > 2
        };
        assert_eq!(
            owned.wait_configured_interruptible(Duration::from_secs(2), &expected, &requested),
            Err(CoreError::ReadinessCancelled),
        );
        assert!(owned.running().unwrap());
        fs::write(root.join("ready"), b"ready").unwrap();
        owned
            .wait_configured(Duration::from_secs(2), &expected)
            .unwrap();
        assert!(owned.configured_ready(Duration::from_secs(1), &expected));
        fs::remove_file(root.join("ready")).unwrap();
        assert!(!owned.configured_ready(Duration::from_secs(1), &expected));
        assert_eq!(
            owned.stop(Duration::from_secs(61)),
            Err(CoreError::InvalidArgument)
        );
        assert!(owned.running().unwrap());
        assert!(owned.stop(expected.stop_timeout()).unwrap().graceful);
        assert!(owned.pid().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn errors_never_include_private_paths() {
        let marker = Path::new("/private.example/password");
        let error = match OwnedCore::spawn(marker, marker, marker, marker) {
            Ok(_) => panic!("invalid private paths were accepted"),
            Err(error) => error,
        };
        let output = format!("{error:?} {error}");
        assert!(!output.contains("private.example"));
        assert!(!output.contains("password"));
    }
}
