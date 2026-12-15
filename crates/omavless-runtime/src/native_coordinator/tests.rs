// SPDX-License-Identifier: MIT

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
    applied(
        owner
            .execute_profile(&request(
                "profiles.replace",
                json!({"profileId":PROFILE,"name":"Replaced","input":native,"expectedRevision":1}),
            ))
            .unwrap(),
    );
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
    let plan = omavless_domain::private_store::apply_profile_import(&original, id, "Large", &input)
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

fn private_support_fixture(label: &str) -> (PathBuf, PathBuf, OfflineNativeCoordinator<FakeHost>) {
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
            include_bytes!("../../../../templates/default.yaml"),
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
            include_bytes!("../../../../templates/default.yaml"),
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
                write_desired(owner.transaction.desired_paths(), owner.uid(), &desired).unwrap();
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
        let result =
            owner.preview_current_pair(&root.join("ABSENT.ovb"), b"synthetic password", 0, false);
        assert!(matches!(
            result,
            Err(PrivatePreviewRefusal::Unavailable | PrivatePreviewRefusal::Busy)
        ));
        let detailed =
            owner.preview_current_pair(&root.join("ABSENT.ovb"), b"synthetic password", 0, true);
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
    let portable_template = include_bytes!("../../../../templates/default.yaml");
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
        ClassifyError, InspectError, LivePairClass, classify_live_pair, classify_live_pair_bound,
        inspect_stage_identity,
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
    let portable_template = include_bytes!("../../../../templates/default.yaml");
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
    let decision = DecisionRecord::intent(2, desired.as_deref(), &stage_identity, [7; 16]).unwrap();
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
            include_bytes!("../../../../templates/default.yaml"),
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
    let restored =
        omavless_domain::private_store::parse_private_store(std::str::from_utf8(&staged).unwrap())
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
            include_bytes!("../../../../templates/default.yaml"),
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
                fs::set_permissions(config.join(slot), fs::Permissions::from_mode(0o600)).unwrap();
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
            Ok(crate::restore_cleanup_candidate::ClosurePublicationResult::PublishedStillFenced)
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
                write_desired(owner.transaction.desired_paths(), owner.uid(), &desired).unwrap();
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
        let (root, store, mut owner, _) = terminal_retirement_fixture("retirement-refusal", false);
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
                write_desired(owner.transaction.desired_paths(), owner.uid(), &desired).unwrap();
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

    let (root, store, mut owner, _) = terminal_retirement_fixture("retirement-late-drift", false);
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
    fs::write(
        &template,
        include_bytes!("../../../../templates/default.yaml"),
    )
    .unwrap();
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
    fs::write(
        &template,
        include_bytes!("../../../../templates/default.yaml"),
    )
    .unwrap();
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
                let mut value: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
                value["onboardingComplete"] = json!(false);
                (store, serde_json::to_vec(&value).unwrap())
            }
            "desired" => {
                let desired_paths = owner.transaction.desired_paths();
                let mut desired =
                    crate::desired::read_desired_snapshot(desired_paths, owner.transaction.uid())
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
        MigrationLock::acquire(owner.transaction.cutover_paths(), owner.transaction.uid()).unwrap();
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
    fs::write(
        &template,
        include_str!("../../../../templates/default.yaml"),
    )
    .unwrap();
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
    let (connected, outcome) = applied(owner.execute_connection(connect("connect-1", 0)).unwrap());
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
        MigrationLock::acquire(owner.transaction.cutover_paths(), owner.transaction.uid()).unwrap();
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
    let body = PrivateSubscriptionBody::from_bytes(SUBSCRIPTION_BODY.as_bytes().to_vec()).unwrap();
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
                .subscription_probe_results(&batch_request("subscriptions.probe_results", "probe"))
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
                .subscription_probe_results(&batch_request("subscriptions.probe_results", "probe"))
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
            .subscription_probe_results(&batch_request("subscriptions.probe_results", "probe-0"))
            .is_err()
    );
    assert!(
        owner
            .subscription_probe_results(&batch_request("subscriptions.probe_results", "probe-16"))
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
            .start_subscription_batch(&batch_request("subscriptions.refresh_all", "manual-first"))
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
                    .cancel_subscription_batch(&batch_request("operations.cancel", "scheduled-one"))
                    .unwrap();
            } else {
                let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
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
    let store =
        omavless_domain::private_store::parse_private_store(std::str::from_utf8(&bytes).unwrap())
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
        owner.start_subscription_batch(&batch_request("subscriptions.refresh_all", "ordinary-add")),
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
                owner.complete_subscription_batch(job.take().unwrap(), || panic!("no clock read")),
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
    let status = owner.subscription_batch_status(&batch_request("operations.get", "concurrent"));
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
