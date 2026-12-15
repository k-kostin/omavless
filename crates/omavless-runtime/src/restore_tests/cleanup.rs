// SPDX-License-Identifier: MIT

use super::*;
use crate::desired::DesiredState;
use crate::restore_decision_candidate::TerminalChoice;
use crate::restore_executor_candidate::{PendingOutcome, execute_staged_pair};
use crate::restore_retirement_candidate::{
    RECEIPT_MEMBER, inspect_retirement_receipt, publish_retirement_receipt,
};
use crate::restore_staging_candidate::{read_staged_pair, stage_private_pair};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::Command;

const OLD_STORE: &[u8] = b"synthetic old store\n";
const OLD_TEMPLATE: &[u8] = b"synthetic old template\n";
const NEW_STORE: &[u8] = b"synthetic new store\n";
const NEW_TEMPLATE: &[u8] = b"synthetic new template\n";

struct Fixture {
    root: PathBuf,
    config: PathBuf,
    paths: CutoverPaths,
    uid: u32,
}

impl Fixture {
    fn new() -> Self {
        Self::new_pair(NEW_STORE, NEW_TEMPLATE)
    }

    fn new_pair(new_store: &[u8], new_template: &[u8]) -> Self {
        let home = std::env::var_os("HOME").expect("test needs home");
        let root = crate::test_temp::directory_under(Path::new(&home), "restore-cleanup").unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let config = root.join("config");
        let runtime = root.join("runtime");
        let state = root.join("state");
        for directory in [&config, &runtime, &state] {
            fs::create_dir(directory).unwrap();
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let uid = fs::metadata(&root).unwrap().uid();
        let paths = CutoverPaths::below(&runtime, &state, uid);
        fs::create_dir(&paths.state_directory).unwrap();
        fs::set_permissions(&paths.state_directory, fs::Permissions::from_mode(0o700)).unwrap();
        Self::member(
            &paths.ownership_marker,
            br#"{"schemaVersion":1,"generation":2,"phase":"rust"}"#,
        );
        Self::member(
            &paths.state_directory.join("desired.json"),
            &serde_json::to_vec(&DesiredState::default()).unwrap(),
        );
        Self::member(&config.join("profiles.json"), OLD_STORE);
        Self::member(&config.join("route-template.yaml"), OLD_TEMPLATE);
        stage_private_pair(
            &paths.state_directory,
            uid,
            OLD_STORE,
            OLD_TEMPLATE,
            new_store,
            new_template,
        )
        .unwrap();
        Self {
            root,
            config,
            paths,
            uid,
        }
    }

    fn member(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn reopen(root: PathBuf) -> Self {
        let uid = fs::metadata(&root).unwrap().uid();
        let paths = CutoverPaths::below(&root.join("runtime"), &root.join("state"), uid);
        Self {
            config: root.join("config"),
            root,
            paths,
            uid,
        }
    }

    fn lock(&self) -> MigrationLock {
        MigrationLock::acquire(&self.paths, self.uid).unwrap()
    }

    fn committed(&self, lock: &MigrationLock) {
        assert_eq!(
            execute_staged_pair(
                &self.config,
                &self.paths,
                self.uid,
                2,
                lock,
                [45; 16],
                || true,
            ),
            Ok(PendingOutcome::Committed)
        );
        assert_eq!(
            publish_retirement_receipt(&self.config, &self.paths, self.uid, 2, lock, || true,),
            Ok(PendingOutcome::Committed)
        );
    }

    fn completed(&self, lock: &MigrationLock) {
        assert_eq!(
            publish_completion_record(&self.config, &self.paths, self.uid, 2, lock, || true,),
            Ok(ClosurePublicationResult::PublishedStillFenced)
        );
    }

    fn assert_fenced_live(&self, lock: &MigrationLock) {
        assert_eq!(
            fs::read(self.config.join("profiles.json")).unwrap(),
            NEW_STORE
        );
        assert_eq!(
            fs::read(self.config.join("route-template.yaml")).unwrap(),
            NEW_TEMPLATE
        );
        assert!(self.paths.state_directory.join(RECEIPT_MEMBER).exists());
        assert!(crate::pending_private_transaction::pending_at(
            &self.paths.state_directory
        ));
        assert!(inspect_retirement_receipt(&self.config, &self.paths, self.uid, 2, lock).is_ok());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn exact_cleanup_leaves_only_independent_receipt_and_is_idempotent() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    fixture.committed(&lock);
    for _ in 0..2 {
        assert_eq!(
            retire_fixed_restore_artifacts(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true,
            ),
            Ok(CleanupResult::RetiredStillFenced)
        );
        fixture.assert_fenced_live(&lock);
    }
    assert!(
        !fixture
            .paths
            .state_directory
            .join(PENDING_DIRECTORY)
            .exists()
    );
    assert!(!fixture.paths.state_directory.join(TERMINAL).exists());
    assert!(!fixture.paths.state_directory.join(INTENT).exists());
}

#[test]
fn completion_publication_requires_retirement_and_leaves_both_fences() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    fixture.committed(&lock);
    assert_eq!(
        publish_completion_record(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
        ),
        Err(FinalizeError::ManualRecovery)
    );
    assert!(!fixture.paths.state_directory.join(CLOSURE_MEMBER).exists());
    retire_fixed_restore_artifacts(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
    )
    .unwrap();
    assert_eq!(
        publish_completion_record(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
        ),
        Ok(ClosurePublicationResult::PublishedStillFenced)
    );
    let state = open_private_directory(&fixture.paths.state_directory, fixture.uid).unwrap();
    let (closure, _) = read_completion_member(&state, fixture.uid).unwrap();
    let pending =
        inspect_retirement_receipt(&fixture.config, &fixture.paths, fixture.uid, 2, &lock).unwrap();
    assert!(closure.matches_pending(&pending));
    assert!(fixture.paths.state_directory.join(RECEIPT_MEMBER).exists());
    assert!(crate::pending_private_transaction::pending_at(
        &fixture.paths.state_directory
    ));
    assert_eq!(
        publish_completion_record(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
        ),
        Err(FinalizeError::ManualRecovery)
    );
}

#[test]
fn completion_publication_crashes_never_erase_pending_fence() {
    for phase in ["created", "written", "file", "directory", "reopened"] {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        fixture.committed(&lock);
        retire_fixed_restore_artifacts(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
        )
        .unwrap();
        drop(lock);
        let child = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("restore_cleanup_candidate::tests::completion_publication_crash_worker")
            .env("OMAVLESS_COMPLETION_TEST_ROOT", &fixture.root)
            .env("OMAVLESS_COMPLETION_TEST_PHASE", phase)
            .status()
            .unwrap();
        assert_eq!(child.signal(), Some(9), "{phase}");
        let lock = fixture.lock();
        fixture.assert_fenced_live(&lock);
        assert!(crate::pending_private_transaction::pending_at(
            &fixture.paths.state_directory
        ));
        let completed =
            inspect_completion_record(&fixture.config, &fixture.paths, fixture.uid, 2, &lock);
        if matches!(phase, "directory" | "reopened") {
            assert!(completed.is_ok(), "{phase}");
        }
        if let Ok(record) = completed {
            let pending =
                inspect_retirement_receipt(&fixture.config, &fixture.paths, fixture.uid, 2, &lock)
                    .unwrap();
            assert!(record.matches_pending(&pending));
        }
    }
}

#[test]
fn completion_change_after_reopen_cannot_report_durable_publication() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    fixture.committed(&lock);
    retire_fixed_restore_artifacts(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
    )
    .unwrap();
    let completion = fixture.paths.state_directory.join(CLOSURE_MEMBER);
    assert_eq!(
        publish_completion_with_hook(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
            |point| {
                if point == ClosurePublishCheckpoint::Reopened {
                    fs::write(&completion, b"torn synthetic completion").unwrap();
                }
                true
            },
        ),
        Err(FinalizeError::Ambiguous)
    );
    fixture.assert_fenced_live(&lock);
    assert!(crate::pending_private_transaction::pending_at(
        &fixture.paths.state_directory
    ));
}

#[test]
fn completion_publication_crash_worker() {
    let Some(root) = std::env::var_os("OMAVLESS_COMPLETION_TEST_ROOT") else {
        return;
    };
    let fixture = Fixture::reopen(PathBuf::from(root));
    let lock = fixture.lock();
    let phase = std::env::var("OMAVLESS_COMPLETION_TEST_PHASE").unwrap();
    let _ = publish_completion_with_hook(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
        |point| {
            let selected = match point {
                ClosurePublishCheckpoint::Created => phase == "created",
                ClosurePublishCheckpoint::Written => phase == "written",
                ClosurePublishCheckpoint::FileSynced => phase == "file",
                ClosurePublishCheckpoint::DirectorySynced => phase == "directory",
                ClosurePublishCheckpoint::Reopened => phase == "reopened",
            };
            if selected {
                nix::sys::signal::kill(nix::unistd::Pid::this(), nix::sys::signal::Signal::SIGKILL)
                    .unwrap();
            }
            true
        },
    );
    panic!("expected abrupt completion publication worker termination");
}

#[test]
fn final_closure_requires_complete_cleanup_and_preserves_live_pair() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    fixture.committed(&lock);
    let receipt_path = fixture.paths.state_directory.join(RECEIPT_MEMBER);
    let receipt_before = fs::read(&receipt_path).unwrap();
    assert_eq!(
        finalize_fenced_restore(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true
        ),
        Err(FinalizeError::ManualRecovery)
    );
    assert_eq!(fs::read(&receipt_path).unwrap(), receipt_before);
    retire_fixed_restore_artifacts(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
    )
    .unwrap();
    fixture.assert_fenced_live(&lock);
    fixture.completed(&lock);
    assert_eq!(
        finalize_fenced_restore(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || false
        ),
        Err(FinalizeError::Admission)
    );
    assert_eq!(fs::read(&receipt_path).unwrap(), receipt_before);
    assert_eq!(
        finalize_fenced_restore(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true
        ),
        Ok(FinalizeResult::ReceiptRetiredStillFenced)
    );
    assert!(!receipt_path.exists());
    assert!(crate::pending_private_transaction::pending_at(
        &fixture.paths.state_directory
    ));
    assert_eq!(
        fs::read(fixture.config.join("profiles.json")).unwrap(),
        NEW_STORE
    );
    assert_eq!(
        fs::read(fixture.config.join("route-template.yaml")).unwrap(),
        NEW_TEMPLATE
    );
    assert_eq!(
        finalize_fenced_restore(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true
        ),
        Err(FinalizeError::ManualRecovery)
    );
}

#[test]
fn final_closure_refuses_surviving_slot_and_changed_live_pair() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    fixture.committed(&lock);
    retire_fixed_restore_artifacts(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
    )
    .unwrap();
    fixture.completed(&lock);
    let receipt = fixture.paths.state_directory.join(RECEIPT_MEMBER);
    let original = fs::read(&receipt).unwrap();
    let slot = fixture.config.join(NEW_SLOT[0]);
    Fixture::member(&slot, NEW_STORE);
    assert!(
        finalize_fenced_restore(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true
        )
        .is_err()
    );
    assert_eq!(fs::read(&receipt).unwrap(), original);
    fs::remove_file(slot).unwrap();
    symlink("missing-synthetic-slot", fixture.config.join(NEW_SLOT[0])).unwrap();
    assert!(
        finalize_fenced_restore(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true
        )
        .is_err()
    );
    assert_eq!(fs::read(&receipt).unwrap(), original);
    fs::remove_file(fixture.config.join(NEW_SLOT[0])).unwrap();
    Fixture::member(
        &fixture.config.join("profiles.json"),
        b"different synthetic store\n",
    );
    assert!(
        finalize_fenced_restore(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true
        )
        .is_err()
    );
    assert_eq!(fs::read(&receipt).unwrap(), original);
    assert!(crate::pending_private_transaction::pending_at(
        &fixture.paths.state_directory
    ));
}

#[test]
fn final_closure_refuses_absent_torn_unsafe_or_foreign_completion() {
    for case in ["absent", "torn", "symlink", "hardlink", "foreign"] {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        fixture.committed(&lock);
        retire_fixed_restore_artifacts(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
        )
        .unwrap();
        let completion = fixture.paths.state_directory.join(CLOSURE_MEMBER);
        if case != "absent" {
            fixture.completed(&lock);
        }
        match case {
            "torn" => fs::write(&completion, b"torn synthetic completion").unwrap(),
            "symlink" => {
                fs::remove_file(&completion).unwrap();
                symlink("missing-synthetic-completion", &completion).unwrap();
            }
            "hardlink" => {
                fs::hard_link(&completion, fixture.root.join("synthetic-alias")).unwrap();
            }
            "foreign" => {
                let other = Fixture::new_pair(b"different synthetic store", NEW_TEMPLATE);
                let other_lock = other.lock();
                other.committed(&other_lock);
                retire_fixed_restore_artifacts(
                    &other.config,
                    &other.paths,
                    other.uid,
                    2,
                    &other_lock,
                    || true,
                )
                .unwrap();
                other.completed(&other_lock);
                fs::write(
                    &completion,
                    fs::read(other.paths.state_directory.join(CLOSURE_MEMBER)).unwrap(),
                )
                .unwrap();
            }
            _ => {}
        }
        let receipt = fixture.paths.state_directory.join(RECEIPT_MEMBER);
        let before = fs::read(&receipt).unwrap();
        assert!(
            finalize_fenced_restore(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true,
            )
            .is_err(),
            "{case}"
        );
        assert_eq!(fs::read(&receipt).unwrap(), before, "{case}");
        assert!(crate::pending_private_transaction::pending_at(
            &fixture.paths.state_directory
        ));
    }
}

#[test]
fn final_closure_rechecks_the_owner_gate_before_unlink() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    fixture.committed(&lock);
    retire_fixed_restore_artifacts(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
    )
    .unwrap();
    fixture.completed(&lock);
    let receipt = fixture.paths.state_directory.join(RECEIPT_MEMBER);
    let original = fs::read(&receipt).unwrap();
    let mut checks = 0;
    let result = finalize_fenced_restore(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || {
            checks += 1;
            checks < 3
        },
    );
    assert_eq!(result, Err(FinalizeError::Admission));
    assert!(checks >= 3);
    assert_eq!(fs::read(&receipt).unwrap(), original);
    fixture.assert_fenced_live(&lock);
}

#[test]
fn partial_completion_write_keeps_pending_and_refuses_final_unlink() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    fixture.committed(&lock);
    retire_fixed_restore_artifacts(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
    )
    .unwrap();
    let completion = fixture.paths.state_directory.join(CLOSURE_MEMBER);
    let receipt = fixture.paths.state_directory.join(RECEIPT_MEMBER);
    let pending = fs::read(&receipt).unwrap();
    assert_eq!(
        publish_completion_with_hook(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
            |point| {
                if point == ClosurePublishCheckpoint::Created {
                    fs::write(&completion, vec![0x41; CLOSURE_BYTES / 2]).unwrap();
                    return false;
                }
                true
            },
        ),
        Err(FinalizeError::Ambiguous)
    );
    assert_eq!(fs::read(&receipt).unwrap(), pending);
    assert!(
        inspect_completion_record(&fixture.config, &fixture.paths, fixture.uid, 2, &lock).is_err()
    );
    assert!(
        finalize_fenced_restore(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
        )
        .is_err()
    );
    fixture.assert_fenced_live(&lock);
}

#[test]
fn last_gate_desired_replacement_keeps_final_fence() {
    let baseline = Fixture::new();
    let lock = baseline.lock();
    baseline.committed(&lock);
    retire_fixed_restore_artifacts(
        &baseline.config,
        &baseline.paths,
        baseline.uid,
        2,
        &lock,
        || true,
    )
    .unwrap();
    baseline.completed(&lock);
    let mut total = 0;
    assert_eq!(
        finalize_fenced_restore(
            &baseline.config,
            &baseline.paths,
            baseline.uid,
            2,
            &lock,
            || {
                total += 1;
                true
            }
        ),
        Ok(FinalizeResult::ReceiptRetiredStillFenced)
    );
    assert!(total >= 4);

    let fixture = Fixture::new();
    let lock = fixture.lock();
    fixture.committed(&lock);
    retire_fixed_restore_artifacts(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
    )
    .unwrap();
    fixture.completed(&lock);
    let receipt = fixture.paths.state_directory.join(RECEIPT_MEMBER);
    let original = fs::read(&receipt).unwrap();
    let desired = fixture.paths.state_directory.join("desired.json");
    let mut count = 0;
    assert!(
        finalize_fenced_restore(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || {
                count += 1;
                if count == total {
                    fs::write(&desired, b"different synthetic desired\n").unwrap();
                }
                true
            }
        )
        .is_err()
    );
    assert_eq!(count, total);
    assert_eq!(fs::read(&receipt).unwrap(), original);
    assert!(crate::pending_private_transaction::pending_at(
        &fixture.paths.state_directory
    ));
}

#[test]
fn last_gate_completion_replacement_keeps_pending_receipt() {
    let baseline = Fixture::new();
    let lock = baseline.lock();
    baseline.committed(&lock);
    retire_fixed_restore_artifacts(
        &baseline.config,
        &baseline.paths,
        baseline.uid,
        2,
        &lock,
        || true,
    )
    .unwrap();
    baseline.completed(&lock);
    let mut total = 0;
    assert_eq!(
        finalize_fenced_restore(
            &baseline.config,
            &baseline.paths,
            baseline.uid,
            2,
            &lock,
            || {
                total += 1;
                true
            }
        ),
        Ok(FinalizeResult::ReceiptRetiredStillFenced)
    );

    let fixture = Fixture::new();
    let lock = fixture.lock();
    fixture.committed(&lock);
    retire_fixed_restore_artifacts(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
    )
    .unwrap();
    fixture.completed(&lock);
    let receipt = fixture.paths.state_directory.join(RECEIPT_MEMBER);
    let original = fs::read(&receipt).unwrap();
    let completion = fixture.paths.state_directory.join(CLOSURE_MEMBER);
    let mut count = 0;
    assert!(
        finalize_fenced_restore(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || {
                count += 1;
                if count == total {
                    fs::write(&completion, b"torn synthetic completion").unwrap();
                }
                true
            }
        )
        .is_err()
    );
    assert_eq!(count, total);
    assert_eq!(fs::read(&receipt).unwrap(), original);
    assert!(crate::pending_private_transaction::pending_at(
        &fixture.paths.state_directory
    ));
}

#[test]
fn abrupt_worker_loss_during_last_fence_closure_never_leaves_incomplete_cleanup_unfenced() {
    for phase in ["unlinked", "synced"] {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        fixture.committed(&lock);
        retire_fixed_restore_artifacts(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
        )
        .unwrap();
        fixture.completed(&lock);
        let expected_receipt = RetirementReceipt::decode(
            &fs::read(fixture.paths.state_directory.join(RECEIPT_MEMBER)).unwrap(),
        )
        .unwrap();
        drop(lock);
        let child = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("restore_cleanup_candidate::tests::finalize_crash_worker")
            .env("OMAVLESS_FINALIZE_TEST_ROOT", &fixture.root)
            .env("OMAVLESS_FINALIZE_TEST_PHASE", phase)
            .status()
            .unwrap();
        assert_eq!(child.signal(), Some(9), "{phase}");
        let lock = fixture.lock();
        for name in [PENDING_DIRECTORY, TERMINAL, INTENT] {
            assert!(!fixture.paths.state_directory.join(name).exists());
        }
        assert!(
            NEW_SLOT
                .into_iter()
                .chain(OLD_SLOT)
                .all(|name| !fixture.config.join(name).exists())
        );
        assert_eq!(
            fs::read(fixture.config.join("profiles.json")).unwrap(),
            NEW_STORE
        );
        assert_eq!(
            fs::read(fixture.config.join("route-template.yaml")).unwrap(),
            NEW_TEMPLATE
        );
        let receipt = fixture.paths.state_directory.join(RECEIPT_MEMBER);
        let completed =
            inspect_completion_record(&fixture.config, &fixture.paths, fixture.uid, 2, &lock)
                .unwrap();
        assert!(completed.matches_pending(&expected_receipt), "{phase}");
        if receipt.exists() {
            fixture.assert_fenced_live(&lock);
        } else {
            assert!(crate::pending_private_transaction::pending_at(
                &fixture.paths.state_directory
            ));
        }
    }
}

#[test]
fn finalize_crash_worker() {
    let Some(root) = std::env::var_os("OMAVLESS_FINALIZE_TEST_ROOT") else {
        return;
    };
    let fixture = Fixture::reopen(PathBuf::from(root));
    let lock = fixture.lock();
    let phase = std::env::var("OMAVLESS_FINALIZE_TEST_PHASE").unwrap();
    let _ = finalize_with_hook(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
        |point| {
            let selected = matches!(point, FinalizeCheckpoint::Unlinked) && phase == "unlinked"
                || matches!(point, FinalizeCheckpoint::Synced) && phase == "synced";
            if selected {
                nix::sys::signal::kill(nix::unistd::Pid::this(), nix::sys::signal::Signal::SIGKILL)
                    .unwrap();
            }
            true
        },
    );
    panic!("expected abrupt finalization worker termination");
}

#[test]
fn aborted_terminal_and_identical_pair_can_retire_without_touching_live() {
    let aborted = Fixture::new();
    let lock = aborted.lock();
    let stage = read_staged_pair(&aborted.paths.state_directory, aborted.uid).unwrap();
    let desired = fs::read(aborted.paths.state_directory.join("desired.json")).unwrap();
    let intent = DecisionRecord::intent(2, Some(&desired), stage.identity(), [46; 16]).unwrap();
    Fixture::member(
        &aborted.paths.state_directory.join(INTENT),
        &intent.encode(),
    );
    Fixture::member(
        &aborted.paths.state_directory.join(TERMINAL),
        &intent.terminal(TerminalChoice::Abort).unwrap().encode(),
    );
    assert_eq!(
        publish_retirement_receipt(
            &aborted.config,
            &aborted.paths,
            aborted.uid,
            2,
            &lock,
            || true,
        ),
        Ok(PendingOutcome::Aborted)
    );
    assert_eq!(
        retire_fixed_restore_artifacts(
            &aborted.config,
            &aborted.paths,
            aborted.uid,
            2,
            &lock,
            || true,
        ),
        Ok(CleanupResult::RetiredStillFenced)
    );
    assert_eq!(
        fs::read(aborted.config.join("profiles.json")).unwrap(),
        OLD_STORE
    );
    assert_eq!(
        fs::read(aborted.config.join("route-template.yaml")).unwrap(),
        OLD_TEMPLATE
    );
    assert!(
        inspect_retirement_receipt(&aborted.config, &aborted.paths, aborted.uid, 2, &lock).is_ok()
    );

    let identical = Fixture::new_pair(OLD_STORE, OLD_TEMPLATE);
    let lock = identical.lock();
    identical.committed(&lock);
    assert_eq!(
        retire_fixed_restore_artifacts(
            &identical.config,
            &identical.paths,
            identical.uid,
            2,
            &lock,
            || true,
        ),
        Ok(CleanupResult::RetiredStillFenced)
    );
    assert_eq!(
        fs::read(identical.config.join("profiles.json")).unwrap(),
        OLD_STORE
    );
    assert!(
        inspect_retirement_receipt(&identical.config, &identical.paths, identical.uid, 2, &lock,)
            .is_ok()
    );
}

#[test]
fn every_post_unlink_and_post_sync_interruption_resumes_from_one_prefix() {
    for index in 0..8 {
        for after_sync in [false, true] {
            let fixture = Fixture::new();
            let lock = fixture.lock();
            fixture.committed(&lock);
            let stopped = retire_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true,
                |point| {
                    !matches!(point, HookPoint::Unlinked(step) if !after_sync && step.index() == index)
                        && !matches!(point, HookPoint::Synced(step) if after_sync && step.index() == index)
                },
            );
            assert_eq!(
                stopped,
                Err(CleanupError::Ambiguous),
                "{index} {after_sync}"
            );
            fixture.assert_fenced_live(&lock);
            drop(lock);
            let lock = fixture.lock();
            assert_eq!(
                retire_fixed_restore_artifacts(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    || true,
                ),
                Ok(CleanupResult::RetiredStillFenced),
                "{index} {after_sync}"
            );
            fixture.assert_fenced_live(&lock);
        }
    }
}

#[test]
fn abrupt_process_loss_after_every_unlink_and_sync_reopens_to_fenced_retirement() {
    for index in 0..8 {
        for phase in ["unlinked", "synced"] {
            let fixture = Fixture::new();
            let lock = fixture.lock();
            fixture.committed(&lock);
            drop(lock);
            let child = Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg("restore_cleanup_candidate::tests::crash_worker")
                .env("OMAVLESS_CLEANUP_TEST_ROOT", &fixture.root)
                .env("OMAVLESS_CLEANUP_TEST_INDEX", index.to_string())
                .env("OMAVLESS_CLEANUP_TEST_PHASE", phase)
                .status()
                .unwrap();
            assert_eq!(child.signal(), Some(9), "{index} {phase}");
            let lock = fixture.lock();
            fixture.assert_fenced_live(&lock);
            assert_eq!(
                retire_fixed_restore_artifacts(
                    &fixture.config,
                    &fixture.paths,
                    fixture.uid,
                    2,
                    &lock,
                    || true,
                ),
                Ok(CleanupResult::RetiredStillFenced),
                "{index} {phase}"
            );
            fixture.assert_fenced_live(&lock);
        }
    }
}

#[test]
fn crash_worker() {
    let Some(root) = std::env::var_os("OMAVLESS_CLEANUP_TEST_ROOT") else {
        return;
    };
    let fixture = Fixture::reopen(PathBuf::from(root));
    let lock = fixture.lock();
    let index: usize = std::env::var("OMAVLESS_CLEANUP_TEST_INDEX")
        .unwrap()
        .parse()
        .unwrap();
    let phase = std::env::var("OMAVLESS_CLEANUP_TEST_PHASE").unwrap();
    let _ = retire_with_hook(
        &fixture.config,
        &fixture.paths,
        fixture.uid,
        2,
        &lock,
        || true,
        |point| {
            let selected = match point {
                HookPoint::Unlinked(step) => phase == "unlinked" && step.index() == index,
                HookPoint::Synced(step) => phase == "synced" && step.index() == index,
            };
            if selected {
                nix::sys::signal::kill(nix::unistd::Pid::this(), nix::sys::signal::Signal::SIGKILL)
                    .unwrap();
            }
            true
        },
    );
    panic!("expected abrupt cleanup worker termination");
}

#[test]
fn holes_unexpected_entries_and_bad_journal_refuse_without_further_deletion() {
    for change in 0..4 {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        fixture.committed(&lock);
        let stage = fixture.paths.state_directory.join(PENDING_DIRECTORY);
        match change {
            0 => fs::remove_file(stage.join(MEMBERS[2])).unwrap(),
            1 => fs::remove_file(stage.join(READY_MEMBER)).unwrap(),
            2 => Fixture::member(&stage.join("unexpected"), b"other"),
            _ => Fixture::member(
                &fixture.paths.state_directory.join(TERMINAL),
                b"bad journal",
            ),
        }
        let old_first = fs::metadata(stage.join(MEMBERS[0])).unwrap().ino();
        assert_eq!(
            retire_fixed_restore_artifacts(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true,
            ),
            Err(CleanupError::ManualRecovery)
        );
        assert_eq!(
            fs::metadata(stage.join(MEMBERS[0])).unwrap().ino(),
            old_first
        );
        assert!(crate::pending_private_transaction::pending_at(
            &fixture.paths.state_directory
        ));
    }
}

#[test]
fn receipt_owner_host_and_unsafe_target_refuse_before_unlink() {
    for change in 0..7 {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        fixture.committed(&lock);
        let first = fixture
            .paths
            .state_directory
            .join(PENDING_DIRECTORY)
            .join(MEMBERS[0]);
        let inode = fs::metadata(&first).unwrap().ino();
        match change {
            0 => Fixture::member(&fixture.paths.state_directory.join(RECEIPT_MEMBER), b"torn"),
            1 => Fixture::member(
                &fixture.paths.ownership_marker,
                br#"{"schemaVersion":1,"generation":3,"phase":"rust"}"#,
            ),
            2 => {
                assert_eq!(
                    retire_fixed_restore_artifacts(
                        &fixture.config,
                        &fixture.paths,
                        fixture.uid,
                        2,
                        &lock,
                        || false,
                    ),
                    Err(CleanupError::Admission)
                );
                assert_eq!(fs::metadata(&first).unwrap().ino(), inode);
                continue;
            }
            _ => match change {
                3 => {
                    fs::remove_file(&first).unwrap();
                    symlink("new-profiles.json", &first).unwrap();
                }
                4 => fs::hard_link(&first, fixture.root.join("linked-copy")).unwrap(),
                5 => fs::set_permissions(&first, fs::Permissions::from_mode(0o644)).unwrap(),
                _ => Fixture::member(&first, b"changed staged bytes\n"),
            },
        }
        assert!(
            retire_fixed_restore_artifacts(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true,
            )
            .is_err()
        );
        if change != 3 {
            assert_eq!(fs::metadata(&first).unwrap().ino(), inode);
        }
    }
}

#[test]
fn final_gate_target_replacement_cannot_delete_foreign_or_replaced_member() {
    for same_bytes in [false, true] {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        fixture.committed(&lock);
        let first = fixture
            .paths
            .state_directory
            .join(PENDING_DIRECTORY)
            .join(MEMBERS[0]);
        // Keep the unlinked inode alive. Otherwise the filesystem may
        // legitimately reuse its number for the replacement immediately.
        let held_original = File::open(&first).unwrap();
        let old_inode = held_original.metadata().unwrap().ino();
        let mut calls = 0;
        assert_eq!(
            retire_fixed_restore_artifacts(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || {
                    calls += 1;
                    if calls == 2 {
                        fs::remove_file(&first).unwrap();
                        Fixture::member(
                            &first,
                            if same_bytes {
                                OLD_STORE
                            } else {
                                b"foreign synthetic bytes\n"
                            },
                        );
                    }
                    true
                },
            ),
            Err(CleanupError::ManualRecovery)
        );
        assert!(first.exists());
        assert_eq!(held_original.metadata().unwrap().ino(), old_inode);
        assert_ne!(fs::metadata(&first).unwrap().ino(), old_inode);
        assert_eq!(
            fs::read(&first).unwrap(),
            if same_bytes {
                OLD_STORE
            } else {
                b"foreign synthetic bytes\n"
            }
        );
        assert!(fixture.paths.state_directory.join(RECEIPT_MEMBER).exists());
    }
}

#[test]
fn final_gate_live_or_desired_drift_refuses_before_first_unlink() {
    for desired_drift in [false, true] {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        fixture.committed(&lock);
        let first = fixture
            .paths
            .state_directory
            .join(PENDING_DIRECTORY)
            .join(MEMBERS[0]);
        let before = fs::metadata(&first).unwrap().ino();
        let mut calls = 0;
        assert_eq!(
            retire_fixed_restore_artifacts(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || {
                    calls += 1;
                    if calls == 2 {
                        if desired_drift {
                            Fixture::member(
                                &fixture.paths.state_directory.join("desired.json"),
                                &serde_json::to_vec(&DesiredState {
                                    generation: 1,
                                    ..DesiredState::default()
                                })
                                .unwrap(),
                            );
                        } else {
                            Fixture::member(
                                &fixture.config.join("profiles.json"),
                                b"foreign live bytes\n",
                            );
                        }
                    }
                    true
                },
            ),
            Err(CleanupError::ManualRecovery)
        );
        assert_eq!(fs::metadata(&first).unwrap().ino(), before);
        assert!(fixture.paths.state_directory.join(RECEIPT_MEMBER).exists());
    }
}

#[test]
fn surviving_or_new_replacement_slot_preserves_complete_stage() {
    for introduced_at_gate in [false, true] {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        fixture.committed(&lock);
        let first = fixture
            .paths
            .state_directory
            .join(PENDING_DIRECTORY)
            .join(MEMBERS[0]);
        let before = fs::metadata(&first).unwrap().ino();
        let slot = fixture.config.join(NEW_SLOT[0]);
        if !introduced_at_gate {
            Fixture::member(&slot, NEW_STORE);
        }
        let mut calls = 0;
        assert_eq!(
            retire_fixed_restore_artifacts(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || {
                    calls += 1;
                    if introduced_at_gate && calls == 2 {
                        Fixture::member(&slot, NEW_STORE);
                    }
                    true
                },
            ),
            Err(CleanupError::ManualRecovery)
        );
        assert_eq!(fs::metadata(&first).unwrap().ino(), before);
        assert!(slot.exists());
        assert!(fixture.paths.state_directory.join(RECEIPT_MEMBER).exists());
    }
}

#[test]
fn final_gate_receipt_loss_cannot_remove_last_journal_fence() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    fixture.committed(&lock);
    assert_eq!(
        retire_with_hook(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
            |point| point != HookPoint::Synced(Step::Terminal),
        ),
        Err(CleanupError::Ambiguous)
    );
    assert!(fixture.paths.state_directory.join(INTENT).exists());
    assert!(!fixture.paths.state_directory.join(TERMINAL).exists());
    let mut calls = 0;
    assert_eq!(
        retire_fixed_restore_artifacts(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || {
                calls += 1;
                if calls == 2 {
                    fs::remove_file(fixture.paths.state_directory.join(RECEIPT_MEMBER)).unwrap();
                }
                true
            },
        ),
        Err(CleanupError::ManualRecovery)
    );
    assert!(fixture.paths.state_directory.join(INTENT).exists());
    assert!(crate::pending_private_transaction::pending_at(
        &fixture.paths.state_directory
    ));
}
