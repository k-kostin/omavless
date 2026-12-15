// SPDX-License-Identifier: MIT

use super::*;
use crate::cutover::MigrationLock;
use crate::desired::DesiredState;
use crate::restore_staging_candidate::stage_private_pair;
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
        let home = std::env::var_os("HOME").expect("test needs home");
        let root = crate::test_temp::directory_under(Path::new(&home), "restore-executor").unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let config = root.join("config");
        let runtime = root.join("runtime");
        let state_base = root.join("state");
        for path in [&config, &runtime, &state_base] {
            fs::create_dir(path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let uid = fs::metadata(&root).unwrap().uid();
        let paths = CutoverPaths::below(&runtime, &state_base, uid);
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
        Self::member(&config.join(LIVE[0]), OLD_STORE);
        Self::member(&config.join(LIVE[1]), OLD_TEMPLATE);
        stage_private_pair(
            &paths.state_directory,
            uid,
            OLD_STORE,
            OLD_TEMPLATE,
            NEW_STORE,
            NEW_TEMPLATE,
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

    fn assert_pair(&self, old: bool) {
        assert_eq!(
            fs::read(self.config.join(LIVE[0])).unwrap(),
            if old { OLD_STORE } else { NEW_STORE }
        );
        assert_eq!(
            fs::read(self.config.join(LIVE[1])).unwrap(),
            if old { OLD_TEMPLATE } else { NEW_TEMPLATE }
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn candidate_intent(fixture: &Fixture) -> DecisionRecord {
    let lock = fixture.lock();
    let desired = read_desired_for_decision(&fixture.paths, fixture.uid, &lock).unwrap();
    let stage = inspect_stage_identity(&fixture.paths.state_directory, fixture.uid).unwrap();
    DecisionRecord::intent(2, desired.as_ref().map(|v| v.as_slice()), &stage, [31; 16]).unwrap()
}

#[test]
fn created_abort_retains_exclusive_inode_and_refuses_replay_or_other_phase() {
    let f = Fixture::new();
    let intent = candidate_intent(&f);
    for refused in [&intent, &intent.terminal(TerminalChoice::Commit).unwrap()] {
        assert!(matches!(
            write_abort_owned(&f.paths, f.uid, refused),
            Err(ExecutionError::Admission)
        ));
        assert!(!f.paths.state_directory.join(TERMINAL).exists());
    }
    let terminal = intent.terminal(TerminalChoice::Abort).unwrap();
    let created = write_abort_owned(&f.paths, f.uid, &terminal).unwrap();
    created.recheck(&f.paths, f.uid).unwrap();
    assert_eq!(
        fs::metadata(f.paths.state_directory.join(TERMINAL))
            .unwrap()
            .ino(),
        created.0.file.metadata().unwrap().ino()
    );
    assert!(write_abort_owned(&f.paths, f.uid, &terminal).is_err());
    created.recheck(&f.paths, f.uid).unwrap();
    f.assert_pair(true);
}

#[test]
fn created_abort_original_descriptor_refuses_same_byte_substitution() {
    for fault in 0..5 {
        let f = Fixture::new();
        let terminal = candidate_intent(&f)
            .terminal(TerminalChoice::Abort)
            .unwrap();
        let created = write_abort_owned(&f.paths, f.uid, &terminal).unwrap();
        let name = f.paths.state_directory.join(TERMINAL);
        match fault {
            0 => {
                let replacement = f.paths.state_directory.join("replacement");
                Fixture::member(&replacement, &terminal.encode());
                fs::rename(replacement, &name).unwrap();
            }
            1 => fs::set_permissions(&name, fs::Permissions::from_mode(0o644)).unwrap(),
            2 => fs::hard_link(&name, f.paths.state_directory.join("extra-link")).unwrap(),
            3 => Fixture::member(&name, &[0; RECORD_BYTES]),
            4 => {
                fs::rename(&f.paths.state_directory, f.root.join("detached-state")).unwrap();
                fs::create_dir(&f.paths.state_directory).unwrap();
                fs::set_permissions(&f.paths.state_directory, fs::Permissions::from_mode(0o700))
                    .unwrap();
                Fixture::member(&name, &terminal.encode());
            }
            _ => unreachable!(),
        }
        assert_eq!(
            created.recheck(&f.paths, f.uid),
            Err(ExecutionError::Ambiguous)
        );
        f.assert_pair(true);
    }
}

#[test]
fn explicit_abort_owned_restores_mixed_pair_and_refuses_both_terminals() {
    let f = Fixture::new();
    let lock = f.lock();
    assert!(
        execute_with_hook(
            &f.config,
            &f.paths,
            f.uid,
            2,
            &lock,
            [41; 16],
            || true,
            |step| step != EffectStep::Renamed(0)
        )
        .is_err()
    );
    assert_eq!(fs::read(f.config.join(LIVE[0])).unwrap(), NEW_STORE);
    assert_eq!(fs::read(f.config.join(LIVE[1])).unwrap(), OLD_TEMPLATE);
    let created = abort_staged_pair_owned(&f.config, &f.paths, f.uid, 2, &lock, || true).unwrap();
    created.recheck(&f.paths, f.uid).unwrap();
    f.assert_pair(true);
    assert!(abort_staged_pair_owned(&f.config, &f.paths, f.uid, 2, &lock, || true).is_err());
    created.recheck(&f.paths, f.uid).unwrap();
    drop(lock);
    let committed = Fixture::new();
    let lock = committed.lock();
    execute_staged_pair(
        &committed.config,
        &committed.paths,
        committed.uid,
        2,
        &lock,
        [42; 16],
        || true,
    )
    .unwrap();
    assert!(
        abort_staged_pair_owned(
            &committed.config,
            &committed.paths,
            committed.uid,
            2,
            &lock,
            || panic!("Commit must refuse before external gate")
        )
        .is_err()
    );
    committed.assert_pair(false);
}

#[test]
fn retained_abort_refuses_slot_and_live_swaps_at_owned_transition_hooks() {
    for step in [
        EffectStep::Linked(0),
        EffectStep::RenameApplied(0),
        EffectStep::Renamed(0),
        EffectStep::Terminal,
    ] {
        for swap_live in [false, true] {
            if !swap_live && step != EffectStep::Linked(0) {
                continue;
            }
            let f = Fixture::new();
            let lock = f.lock();
            assert!(
                execute_with_hook(
                    &f.config,
                    &f.paths,
                    f.uid,
                    2,
                    &lock,
                    [89; 16],
                    || true,
                    |s| s != EffectStep::Renamed(0)
                )
                .is_err()
            );
            let retained = RefCell::new(RetainedPair::capture(&f.config, f.uid).unwrap());
            let mut seen = false;
            assert!(
                abort_retained_with_hook(
                    &f.config,
                    &f.paths,
                    f.uid,
                    2,
                    &lock,
                    || true,
                    |s| {
                        if s == step {
                            let path = f.config.join(if swap_live { LIVE[0] } else { OLD_SLOT[0] });
                            let bytes = fs::read(&path).unwrap();
                            let replacement = f.config.join("synthetic-swap");
                            Fixture::member(&replacement, &bytes);
                            fs::rename(replacement, path).unwrap();
                            seen = true;
                        }
                        true
                    },
                    &retained
                )
                .is_err()
            );
            assert!(seen);
        }
    }
}

#[test]
fn explicit_abort_owned_never_adopts_terminal_replaced_in_post_write_gate() {
    for in_hook in [false, true] {
        let f = Fixture::new();
        let lock = f.lock();
        assert!(
            execute_with_hook(
                &f.config,
                &f.paths,
                f.uid,
                2,
                &lock,
                [43; 16],
                || true,
                |step| step != EffectStep::Renamed(0)
            )
            .is_err()
        );
        let terminal = f.paths.state_directory.join(TERMINAL);
        let swap = || {
            let raw = fs::read(&terminal).unwrap();
            let next = terminal.with_extension("swap");
            Fixture::member(&next, &raw);
            fs::rename(next, &terminal).unwrap();
        };
        let mut gate_swapped = false;
        let mut hook_seen = false;
        let result = abort_owned_with_hook(
            &f.config,
            &f.paths,
            f.uid,
            2,
            &lock,
            || {
                if !in_hook
                    && !gate_swapped
                    && fs::metadata(&terminal).is_ok_and(|m| m.len() == RECORD_BYTES as u64)
                {
                    swap();
                    gate_swapped = true;
                }
                true
            },
            |step| {
                if step == EffectStep::Terminal {
                    hook_seen = true;
                    if in_hook {
                        swap();
                    }
                }
                true
            },
        );
        assert!(!in_hook || hook_seen);
        assert!(in_hook || gate_swapped);
        assert!(result.is_err());
        f.assert_pair(true);
        assert!(
            f.paths
                .state_directory
                .join("restore-pair.pending")
                .exists()
        );
        assert!(terminal.exists());
    }
}

#[test]
fn abort_terminal_checked_writer_stops_at_first_failed_gate_and_keeps_prefix() {
    for fail_at in 1..=5 {
        let f = Fixture::new();
        let terminal = candidate_intent(&f)
            .terminal(TerminalChoice::Abort)
            .unwrap();
        let mut calls = 0;
        let result =
            write_record_owned_checked(&f.paths, f.uid, TERMINAL, &terminal.encode(), || {
                calls += 1;
                calls != fail_at
            });
        assert!(result.is_err());
        assert_eq!(calls, fail_at, "no later effect gate after refusal");
        let member = f.paths.state_directory.join(TERMINAL);
        if fail_at == 1 {
            assert!(!member.exists());
        } else {
            assert_eq!(
                fs::metadata(member).unwrap().len(),
                if fail_at == 2 { 0 } else { RECORD_BYTES as u64 }
            );
        }
        f.assert_pair(true);
    }
}

#[test]
fn abort_terminal_checked_writer_never_rebaselines_pre_post_write_sync_swaps() {
    for swap_at in 2..=5 {
        let f = Fixture::new();
        let terminal = candidate_intent(&f)
            .terminal(TerminalChoice::Abort)
            .unwrap();
        let member = f.paths.state_directory.join(TERMINAL);
        let mut calls = 0;
        let result =
            write_record_owned_checked(&f.paths, f.uid, TERMINAL, &terminal.encode(), || {
                calls += 1;
                if calls == swap_at {
                    let bytes = fs::read(&member).unwrap();
                    let replacement = member.with_extension("replacement");
                    Fixture::member(&replacement, &bytes);
                    fs::rename(replacement, &member).unwrap();
                }
                true
            });
        assert!(matches!(result, Err(ExecutionError::Ambiguous)));
        assert_eq!(calls, swap_at);
        assert_eq!(
            fs::metadata(member).unwrap().len(),
            if swap_at == 2 { 0 } else { RECORD_BYTES as u64 }
        );
        f.assert_pair(true);
    }
}

#[test]
fn exact_commit_keeps_stage_and_terminal_fenced() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    assert_eq!(
        execute_staged_pair(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            [1; 16],
            || true,
        ),
        Ok(PendingOutcome::Committed)
    );
    fixture.assert_pair(false);
    assert!(crate::pending_private_transaction::pending_at(
        &fixture.paths.state_directory
    ));
    assert_eq!(
        recover_staged_pair(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true
        ),
        Ok(PendingOutcome::Committed)
    );
    fixture.assert_pair(false);
}

#[test]
fn terminal_only_verification_refuses_undecided_intent_without_live_write() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    let stage = read_staged_pair(&fixture.paths.state_directory, fixture.uid).unwrap();
    let desired = fs::read(fixture.paths.state_directory.join("desired.json")).unwrap();
    let intent = DecisionRecord::intent(2, Some(&desired), stage.identity(), [19; 16]).unwrap();
    Fixture::member(
        &fixture
            .paths
            .state_directory
            .join("restore-decision.intent"),
        &intent.encode(),
    );
    assert_eq!(
        verify_terminal_staged_pair(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true,
        ),
        Err(ExecutionError::ManualRecovery)
    );
    fixture.assert_pair(true);
    assert!(
        !fixture
            .paths
            .state_directory
            .join("restore-decision.terminal")
            .exists()
    );
}

#[test]
fn each_forward_interruption_reopens_to_exact_old_or_durable_new() {
    for stop in [
        EffectStep::Intent,
        EffectStep::Linked(0),
        EffectStep::RenameApplied(0),
        EffectStep::Renamed(0),
        EffectStep::Linked(1),
        EffectStep::RenameApplied(1),
        EffectStep::Renamed(1),
        EffectStep::Terminal,
    ] {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        assert_eq!(
            execute_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [2; 16],
                || true,
                |step| step != stop,
            ),
            Err(ExecutionError::Ambiguous),
            "interrupted at {stop:?}"
        );
        drop(lock);
        let restarted_lock = fixture.lock();
        // A verification pass must leave even a mixed or fully replaced
        // pair untouched. Only explicit recovery may undo an open intent.
        let snapshot = || {
            LIVE.map(|name| {
                let path = fixture.config.join(name);
                (fs::metadata(&path).unwrap().ino(), fs::read(path).unwrap())
            })
        };
        let before = snapshot();
        let verified = verify_terminal_staged_pair(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &restarted_lock,
            || true,
        );
        if stop == EffectStep::Terminal {
            assert_eq!(verified, Ok(PendingOutcome::Committed));
        } else {
            assert_eq!(verified, Err(ExecutionError::ManualRecovery), "{stop:?}");
            assert!(
                !fixture
                    .paths
                    .state_directory
                    .join(TERMINAL)
                    .try_exists()
                    .unwrap()
            );
        }
        assert_eq!(snapshot(), before, "{stop:?}");
        let outcome = recover_staged_pair(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &restarted_lock,
            || true,
        );
        if stop == EffectStep::Terminal {
            assert_eq!(outcome, Ok(PendingOutcome::Committed));
            fixture.assert_pair(false);
        } else {
            assert_eq!(outcome, Ok(PendingOutcome::Aborted), "at {stop:?}");
            fixture.assert_pair(true);
        }
        assert!(fixture.paths.state_directory.join(INTENT).is_file());
        assert!(fixture.paths.state_directory.join(TERMINAL).is_file());
    }
}

#[test]
fn interrupted_rollback_is_idempotent_after_reopen() {
    for stop in [
        EffectStep::Linked(0),
        EffectStep::RenameApplied(0),
        EffectStep::Renamed(0),
        EffectStep::Linked(1),
        EffectStep::RenameApplied(1),
        EffectStep::Renamed(1),
        EffectStep::Terminal,
    ] {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        assert_eq!(
            execute_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [3; 16],
                || true,
                |step| step != EffectStep::Renamed(1),
            ),
            Err(ExecutionError::Ambiguous)
        );
        drop(lock);
        let lock = fixture.lock();
        assert_eq!(
            recover_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                (|| true, RecoveryMode::RollBackUndecided),
                |step| step != stop,
            ),
            Err(ExecutionError::Ambiguous),
            "rollback stopped at {stop:?}"
        );
        drop(lock);
        let lock = fixture.lock();
        assert_eq!(
            recover_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true
            ),
            Ok(PendingOutcome::Aborted)
        );
        fixture.assert_pair(true);
    }
}

#[test]
fn changed_owner_desired_or_live_file_never_becomes_a_restore_effect() {
    for change in 0..4 {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        assert_eq!(
            execute_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [4; 16],
                || true,
                |step| step != EffectStep::Intent,
            ),
            Err(ExecutionError::Ambiguous)
        );
        match change {
            0 => change_owner(&fixture),
            1 => Fixture::member(
                &fixture.paths.state_directory.join("desired.json"),
                &serde_json::to_vec(&DesiredState {
                    generation: 1,
                    ..DesiredState::default()
                })
                .unwrap(),
            ),
            2 => Fixture::member(&fixture.config.join(LIVE[0]), b"unrelated diverged data"),
            _ => {
                fs::remove_file(fixture.config.join(LIVE[0])).unwrap();
                symlink(fixture.config.join(LIVE[1]), fixture.config.join(LIVE[0])).unwrap();
            }
        }
        assert!(matches!(
            recover_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true
            ),
            Err(ExecutionError::Admission | ExecutionError::ManualRecovery)
        ));
        assert!(fixture.paths.state_directory.join(INTENT).exists());
        assert!(!fixture.paths.state_directory.join(TERMINAL).exists());
    }
}

#[test]
fn substituted_intent_identity_cannot_authorize_live_replacement() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    let stage = inspect_stage_identity(&fixture.paths.state_directory, fixture.uid).unwrap();
    let desired = fs::read(fixture.paths.state_directory.join("desired.json")).unwrap();
    let substitute = DecisionRecord::intent(2, Some(&desired), &stage, [9; 16]).unwrap();
    assert_eq!(
        execute_with_hook(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            [4; 16],
            || true,
            |step| {
                if step == EffectStep::Intent {
                    Fixture::member(
                        &fixture.paths.state_directory.join(INTENT),
                        &substitute.encode(),
                    );
                }
                true
            },
        ),
        Err(ExecutionError::ManualRecovery)
    );
    fixture.assert_pair(true);
    assert!(!fixture.paths.state_directory.join(TERMINAL).exists());
}

#[test]
fn altered_replacement_slot_never_reaches_a_live_member() {
    for mutation in 0..3 {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        assert_eq!(
            execute_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [5; 16],
                || true,
                |step| {
                    if step == EffectStep::Linked(0) {
                        let slot = fixture.config.join(NEW_SLOT[0]);
                        fs::remove_file(&slot).unwrap();
                        match mutation {
                            0 => Fixture::member(&slot, b"safe but wrong content"),
                            1 => symlink(fixture.config.join(LIVE[1]), slot).unwrap(),
                            _ => fs::hard_link(fixture.config.join(LIVE[1]), slot).unwrap(),
                        }
                    }
                    true
                },
            ),
            Err(ExecutionError::ManualRecovery)
        );
        fixture.assert_pair(true);
        assert!(!fixture.paths.state_directory.join(TERMINAL).exists());
    }
}

#[test]
fn absent_off_desired_and_identical_pair_have_durable_terminal_records() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.paths.state_directory.join("desired.json")).unwrap();
    fs::remove_dir_all(fixture.paths.state_directory.join("restore-pair.pending")).unwrap();
    stage_private_pair(
        &fixture.paths.state_directory,
        fixture.uid,
        OLD_STORE,
        OLD_TEMPLATE,
        OLD_STORE,
        OLD_TEMPLATE,
    )
    .unwrap();
    let lock = fixture.lock();
    assert_eq!(
        execute_staged_pair(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            [6; 16],
            || true,
        ),
        Ok(PendingOutcome::Committed)
    );
    fixture.assert_pair(true);
    drop(lock);
    let lock = fixture.lock();
    assert_eq!(
        recover_staged_pair(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true
        ),
        Ok(PendingOutcome::Committed)
    );
    assert!(!fixture.paths.state_directory.join("desired.json").exists());
}

#[test]
fn changed_config_directory_or_host_gate_refuses_after_intent() {
    for change in 0..2 {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        let gate_open = std::cell::Cell::new(true);
        assert!(matches!(
            execute_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [7; 16],
                || gate_open.get(),
                |step| {
                    if step == EffectStep::Intent {
                        if change == 0 {
                            gate_open.set(false);
                        } else {
                            let moved = fixture.root.join("config-moved");
                            fs::rename(&fixture.config, &moved).unwrap();
                            fs::create_dir(&fixture.config).unwrap();
                            fs::set_permissions(&fixture.config, fs::Permissions::from_mode(0o700))
                                .unwrap();
                            for name in LIVE {
                                Fixture::member(
                                    &fixture.config.join(name),
                                    &fs::read(moved.join(name)).unwrap(),
                                );
                            }
                        }
                    }
                    true
                },
            ),
            Err(ExecutionError::Admission | ExecutionError::ManualRecovery)
        ));
        fixture.assert_pair(true);
        assert!(!fixture.paths.state_directory.join(TERMINAL).exists());
    }
}

fn change_owner(fixture: &Fixture) {
    Fixture::member(
        &fixture.paths.ownership_marker,
        br#"{"schemaVersion":1,"generation":3,"phase":"rust"}"#,
    );
}

#[test]
fn abrupt_process_loss_at_durable_effect_boundaries_recovers() {
    for (code, committed) in [
        ("intent", false),
        ("linked0", false),
        ("applied0", false),
        ("renamed0", false),
        ("linked1", false),
        ("applied1", false),
        ("renamed1", false),
        ("terminal", true),
    ] {
        let fixture = Fixture::new();
        let child = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("restore_executor_candidate::tests::crash_worker")
            .env("OMAVLESS_RESTORE_TEST_ROOT", &fixture.root)
            .env("OMAVLESS_RESTORE_TEST_STEP", code)
            .status()
            .unwrap();
        assert_eq!(child.signal(), Some(9), "worker did not die at {code}");
        let lock = fixture.lock();
        assert_eq!(
            recover_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true
            ),
            Ok(if committed {
                PendingOutcome::Committed
            } else {
                PendingOutcome::Aborted
            }),
            "reopen after {code}"
        );
        fixture.assert_pair(!committed);
    }
}

#[test]
fn abrupt_process_loss_during_rollback_reopens_to_exact_old_pair() {
    for code in [
        "linked0", "applied0", "renamed0", "linked1", "applied1", "renamed1", "terminal",
    ] {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        assert_eq!(
            execute_with_hook(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [10; 16],
                || true,
                |step| step != EffectStep::Renamed(1),
            ),
            Err(ExecutionError::Ambiguous)
        );
        drop(lock);
        let child = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("restore_executor_candidate::tests::crash_worker")
            .env("OMAVLESS_RESTORE_TEST_ROOT", &fixture.root)
            .env("OMAVLESS_RESTORE_TEST_PHASE", "rollback")
            .env("OMAVLESS_RESTORE_TEST_STEP", code)
            .status()
            .unwrap();
        assert_eq!(child.signal(), Some(9), "worker did not die at {code}");
        let lock = fixture.lock();
        assert_eq!(
            recover_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                || true
            ),
            Ok(PendingOutcome::Aborted),
            "reopen rollback after {code}"
        );
        fixture.assert_pair(true);
    }
}

#[test]
fn torn_terminal_refuses_instead_of_guessing_rollback_or_commit() {
    let fixture = Fixture::new();
    let lock = fixture.lock();
    assert_eq!(
        execute_with_hook(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            [11; 16],
            || true,
            |step| step != EffectStep::Renamed(1),
        ),
        Err(ExecutionError::Ambiguous)
    );
    Fixture::member(&fixture.paths.state_directory.join(TERMINAL), b"torn");
    assert_eq!(
        recover_staged_pair(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            || true
        ),
        Err(ExecutionError::ManualRecovery)
    );
    assert!(crate::pending_private_transaction::pending_at(
        &fixture.paths.state_directory
    ));
}

#[test]
fn byte_identical_journal_replacement_after_sync_is_not_durable_success() {
    for (after_sync, swapped_member) in [(INTENT, INTENT), (TERMINAL, TERMINAL), (TERMINAL, INTENT)]
    {
        let fixture = Fixture::new();
        let lock = fixture.lock();
        assert_eq!(
            execute_staged_pair(
                &fixture.config,
                &fixture.paths,
                fixture.uid,
                2,
                &lock,
                [12; 16],
                || true,
            ),
            Ok(PendingOutcome::Committed)
        );
        let stage = read_staged_pair(&fixture.paths.state_directory, fixture.uid).unwrap();
        let desired = read_desired_for_decision(&fixture.paths, fixture.uid, &lock).unwrap();
        let chain = inspect_decision_journal(&fixture.paths, fixture.uid, &lock).unwrap();
        let mut bound = Bound {
            config: &fixture.config,
            paths: &fixture.paths,
            uid: fixture.uid,
            generation: 2,
            lock: &lock,
            desired,
            stage: *stage.identity(),
            intent: chain.intent(),
            config_before: fs::metadata(&fixture.config).unwrap(),
            gate: || true,
        };
        assert_eq!(
            sync_decision_journal_with_hook(&mut bound, DecisionPhase::Committed, |member| {
                if member == after_sync {
                    let path = fixture.paths.state_directory.join(swapped_member);
                    let bytes = fs::read(&path).unwrap();
                    fs::remove_file(&path).unwrap();
                    Fixture::member(&path, &bytes);
                }
            }),
            Err(ExecutionError::ManualRecovery)
        );
        fixture.assert_pair(false);
    }
}

#[test]
fn crash_worker() {
    let Some(root) = std::env::var_os("OMAVLESS_RESTORE_TEST_ROOT") else {
        return;
    };
    let fixture = Fixture::reopen(PathBuf::from(root));
    let lock = fixture.lock();
    let target = std::env::var("OMAVLESS_RESTORE_TEST_STEP").unwrap();
    let step_name = |step| match step {
        EffectStep::Intent => "intent",
        EffectStep::Linked(0) => "linked0",
        EffectStep::RenameApplied(0) => "applied0",
        EffectStep::Renamed(0) => "renamed0",
        EffectStep::Linked(1) => "linked1",
        EffectStep::RenameApplied(1) => "applied1",
        EffectStep::Renamed(1) => "renamed1",
        EffectStep::Terminal => "terminal",
        _ => "invalid",
    };
    let mut crash_at_step = |step| {
        if step_name(step) == target {
            nix::sys::signal::kill(nix::unistd::Pid::this(), nix::sys::signal::Signal::SIGKILL)
                .unwrap();
        }
        true
    };
    if std::env::var("OMAVLESS_RESTORE_TEST_PHASE").as_deref() == Ok("rollback") {
        let _ = recover_with_hook(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            (|| true, RecoveryMode::RollBackUndecided),
            &mut crash_at_step,
        );
    } else {
        let _ = execute_with_hook(
            &fixture.config,
            &fixture.paths,
            fixture.uid,
            2,
            &lock,
            [8; 16],
            || true,
            &mut crash_at_step,
        );
    }
    panic!("expected an abrupt worker termination");
}
