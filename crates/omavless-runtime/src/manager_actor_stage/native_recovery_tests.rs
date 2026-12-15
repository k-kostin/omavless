// SPDX-License-Identifier: MIT

use super::*;

#[test]
fn native_recovery_mixed_intent_admission_is_exact_and_non_authoritative() {
    let members: [&[u8]; 4] = [b"old-store", b"old-template", b"new-store", b"new-template"];
    let desired =
        br#"{"schemaVersion":1,"generation":0,"connected":false,"profileId":"","mode":"rule"}"#;
    let plan = planned_stage_identity(members).unwrap();
    let intent = DecisionRecord::intent(2, Some(desired), &plan, [7; 16]).unwrap();
    assert!(
        mixed_intent_review(
            &intent.encode(),
            members,
            [members[2], members[1]],
            2,
            desired
        )
        .is_ok()
    );
    for current in [
        [members[0], members[1]],
        [members[2], members[3]],
        [members[0], members[3]],
        [b"corrupt".as_slice(), members[1]],
    ] {
        assert!(mixed_intent_review(&intent.encode(), members, current, 2, desired).is_err());
    }
    for (generation, bytes) in [
        (1, desired.as_slice()),
        (3, desired.as_slice()),
        (2, b"stale".as_slice()),
    ] {
        assert!(
            mixed_intent_review(
                &intent.encode(),
                members,
                [members[2], members[1]],
                generation,
                bytes
            )
            .is_err()
        );
    }
    for terminal in [TerminalChoice::Commit, TerminalChoice::Abort] {
        assert!(
            mixed_intent_review(
                &intent.terminal(terminal).unwrap().encode(),
                members,
                [members[2], members[1]],
                2,
                desired
            )
            .is_err()
        );
    }
    let wrong_members: [&[u8]; 4] = [
        members[0],
        members[1],
        b"different authenticated NEW",
        members[3],
    ];
    assert!(
        mixed_intent_review(
            &intent.encode(),
            wrong_members,
            [members[2], members[1]],
            2,
            desired
        )
        .is_err()
    );
    let encoded = intent.encode();
    for raw in [&encoded[..RECORD_BYTES - 1], &[0_u8; RECORD_BYTES][..]] {
        assert!(mixed_intent_review(raw, members, [members[2], members[1]], 2, desired).is_err());
    }
}

#[test]
fn native_recovery_existing_singleton_busy_and_named_drift_are_real_files() {
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    for case in [
        "positive",
        "busy",
        "directory-drift",
        "lock-drift",
        "socket-drift",
    ]
    .into_iter()
    {
        let root =
            crate::test_temp::directory_under(&crate::test_temp::home_parent().unwrap(), "rs")
                .unwrap();
        assert!(
            root.join("omavless")
                .join(crate::SOCKET_NAME)
                .as_os_str()
                .as_encoded_bytes()
                .len()
                < 108
        );
        let directory = root.join("omavless");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(directory.join(crate::OWNER_LOCK_NAME))
            .unwrap();
        let socket = UnixListener::bind(directory.join(crate::SOCKET_NAME)).unwrap();
        fs::set_permissions(
            directory.join(crate::SOCKET_NAME),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        if case == "busy" {
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
        }
        let mut engine = NativeEngine::reserve();
        engine.uid = Some(nix::unistd::getuid().as_raw());
        engine.gid = Some(nix::unistd::getgid().as_raw());
        engine.recovery = true;
        engine.lower.io.native_admit().unwrap();
        let until = Instant::now() + std::time::Duration::from_secs(10);
        engine
            .clone_file(Slot::Run, &File::open(&root).unwrap(), true, until)
            .unwrap();
        let result = engine.capture_recovery_singleton(until);
        if case == "busy" {
            assert!(result.is_err());
            assert!(!engine.singleton_locked);
            assert!(engine.lower.io.test_retains_original(Slot::Lock));
        } else {
            result.unwrap();
            assert!(engine.singleton_locked);
            assert!(
                rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
                    .is_err()
            );
            engine.check_recovery_singleton(until).unwrap(); // SAME call baseline PASS
            engine.check_recovery_singleton(until).unwrap(); // complete rescan, no cursor alias
            match case {
                "directory-drift" => {
                    fs::rename(&directory, root.join("original-directory")).unwrap();
                    fs::DirBuilder::new()
                        .mode(0o700)
                        .create(&directory)
                        .unwrap();
                }
                "lock-drift" => {
                    fs::rename(
                        directory.join(crate::OWNER_LOCK_NAME),
                        directory.join("original-lock"),
                    )
                    .unwrap();
                    fs::write(directory.join(crate::OWNER_LOCK_NAME), b"").unwrap();
                    fs::set_permissions(
                        directory.join(crate::OWNER_LOCK_NAME),
                        fs::Permissions::from_mode(0o600),
                    )
                    .unwrap();
                }
                "socket-drift" => {
                    fs::rename(
                        directory.join(crate::SOCKET_NAME),
                        directory.join("original-socket"),
                    )
                    .unwrap();
                }
                _ => {}
            }
            if case != "positive" {
                assert!(engine.check_recovery_singleton(until).is_err());
            }
        }
        // Only these known local synthetic objects; never an actor/VM/foreign
        // original or recovery effect. Production uses the retained Arc holder.
        drop((engine, socket, lock));
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn native_recovery_retains_existing_removal_watch_lock() {
    use std::fs;
    use std::os::unix::fs::OpenOptionsExt;
    let root =
        crate::test_temp::directory_under(&crate::test_temp::home_parent().unwrap(), "rw").unwrap();
    let paths = crate::RuntimePaths::below(&root);
    let server = crate::RuntimeServer::bind(paths.clone()).unwrap();
    let watch = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(paths.directory.join("plugin-removal.lock"))
        .unwrap();
    let before = watch.metadata().unwrap();
    drop(server); // actual normal Drop leaves both persistent lock names
    let mut engine = NativeEngine::reserve();
    engine.uid = Some(nix::unistd::getuid().as_raw());
    engine.gid = Some(nix::unistd::getgid().as_raw());
    engine.recovery = true;
    engine.lower.io.native_admit().unwrap();
    let until = Instant::now() + std::time::Duration::from_secs(10);
    engine
        .clone_file(Slot::Run, &File::open(&root).unwrap(), true, until)
        .unwrap();
    engine
        .capture_recovery_singleton(until)
        .expect("normal persistent watcher lock is qualified comparison data");
    engine.check_recovery_singleton(until).unwrap();
    engine.check_bindings(until).unwrap();
    engine.check_original_bytes(until).unwrap();
    let after = fs::symlink_metadata(paths.directory.join("plugin-removal.lock")).unwrap();
    assert!(same_member(&before, &after));
    assert_eq!(after.len(), 0);
    assert!(!paths.socket.exists());
    assert!(engine.lower.io.test_retains_original(Slot::ManagerImage));
    drop((engine, watch));
    fs::remove_dir_all(root).unwrap(); // wholly synthetic owned fixture only
}

#[test]
fn native_recovery_normal_server_drop_absence_is_exclusive_and_never_downgrades() {
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::os::unix::net::UnixListener;
    for case in [
        "positive",
        "busy",
        "missing-lock",
        "lock-drift",
        "parent-drift",
        "new-socket",
        "new-file",
        "new-symlink",
        "deadline",
        "child-error",
        "bind-excluded",
    ]
    .into_iter()
    {
        let root =
            crate::test_temp::directory_under(&crate::test_temp::home_parent().unwrap(), "ra")
                .unwrap();
        let paths = crate::RuntimePaths::below(&root);
        // Real ordinary bind and Drop, not a manually invented missing socket.
        let server = crate::RuntimeServer::bind(paths.clone()).unwrap();
        assert!(paths.socket.exists());
        drop(server);
        assert!(
            matches!(fs::symlink_metadata(&paths.socket), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        );
        assert!(paths.owner_lock.exists());
        let lock = File::open(&paths.owner_lock).unwrap();
        if case == "busy" {
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
        } else if case == "missing-lock" {
            fs::remove_file(&paths.owner_lock).unwrap();
        }
        let mut engine = NativeEngine::reserve();
        engine.uid = Some(nix::unistd::getuid().as_raw());
        engine.gid = Some(nix::unistd::getgid().as_raw());
        engine.recovery = true;
        engine.lower.io.native_admit().unwrap();
        let until = Instant::now() + std::time::Duration::from_secs(10);
        engine
            .clone_file(Slot::Run, &File::open(&root).unwrap(), true, until)
            .unwrap();
        // No pre-catalogue origin exists before the actual original capture.
        assert!(engine.check_bindings(until).is_err());
        let result = engine.capture_recovery_singleton(until);
        if matches!(case, "busy" | "missing-lock") {
            assert!(result.is_err());
            assert!(engine.recovery_endpoint == RecoveryEndpoint::Unselected);
            assert!(engine.lower.io.test_retains_original(Slot::Root));
            if case == "busy" {
                assert!(engine.lower.io.test_retains_original(Slot::Lock));
            }
        } else {
            result.unwrap();
            assert!(engine.recovery_endpoint == RecoveryEndpoint::SocketAbsent);
            assert!(!engine.lower.io.test_retains_original(Slot::Scratch6));
            // This reaches the initial pre-catalogue check used by real origin gates.
            assert!(!engine.catalogues_captured);
            engine.check_bindings(until).unwrap();
            engine.check_bindings(until).unwrap();
            let not_directory = fstatat(&lock, crate::SOCKET_NAME, AtFlags::AT_SYMLINK_NOFOLLOW);
            assert!(matches!(not_directory, Err(nix::errno::Errno::ENOTDIR)));
            assert!(!socket_absent(not_directory));
            let mut listener = None;
            match case {
                "lock-drift" => {
                    fs::rename(&paths.owner_lock, paths.directory.join("original-lock")).unwrap();
                    fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(0o600)
                        .open(&paths.owner_lock)
                        .unwrap();
                }
                "parent-drift" => {
                    fs::rename(&paths.directory, root.join("original-directory")).unwrap();
                    fs::DirBuilder::new()
                        .mode(0o700)
                        .create(&paths.directory)
                        .unwrap();
                }
                "new-socket" => listener = Some(UnixListener::bind(&paths.socket).unwrap()),
                "new-file" => {
                    fs::write(&paths.socket, b"not a socket").unwrap();
                }
                "new-symlink" => {
                    std::os::unix::fs::symlink(&paths.owner_lock, &paths.socket).unwrap();
                }
                "deadline" => {
                    assert!(
                        engine
                            .check_bindings(Instant::now() - std::time::Duration::from_secs(1))
                            .is_err()
                    );
                }
                "child-error" => {
                    // Reach the exact O_PATH acquisition helper with a missing name.
                    // Its error must revoke/retain; it cannot manufacture absence admission.
                    assert!(engine.capture_existing_recovery_socket(until).is_err());
                    assert!(engine.recovery_endpoint == RecoveryEndpoint::SocketAbsent);
                    assert!(engine.check_bindings(until).is_err());
                }
                "bind-excluded" => {
                    assert!(matches!(
                        crate::RuntimeServer::bind(paths.clone()),
                        Err(crate::RuntimeError::AlreadyRunning)
                    ));
                }
                _ => {}
            }
            if matches!(
                case,
                "lock-drift" | "parent-drift" | "new-socket" | "new-file" | "new-symlink"
            ) {
                assert!(engine.check_bindings(until).is_err());
            }
            assert!(engine.lower.io.test_retains_original(Slot::Root));
            assert!(engine.lower.io.test_retains_original(Slot::Lock));
            drop(listener);
        }
        drop((engine, lock));
        fs::remove_dir_all(root).unwrap(); // only these completed local fixtures
    }
    for error in [
        nix::errno::Errno::EACCES,
        nix::errno::Errno::ENOTDIR,
        nix::errno::Errno::EIO,
    ] {
        assert!(!socket_absent(Err(error)));
    }
}

#[test]
fn native_recovery_committed_requires_exact_new_and_bound_terminal() {
    let members: [&[u8]; 4] = [b"old-store", b"old-template", b"new-store", b"new-template"];
    let desired =
        br#"{"schemaVersion":1,"generation":0,"connected":false,"profileId":"","mode":"rule"}"#;
    let intent = DecisionRecord::intent(
        2,
        Some(desired),
        &planned_stage_identity(members).unwrap(),
        [31; 16],
    )
    .unwrap();
    let terminal = intent.terminal(TerminalChoice::Commit).unwrap().encode();
    let new = [members[2], members[3]];
    let (_, qualified) =
        committed_new_review(&intent.encode(), &terminal, members, new, 2, desired).unwrap();
    assert!(qualified.matches(&intent.encode(), &terminal));
    for current in [
        [members[0], members[1]],
        [members[0], members[3]],
        [members[2], members[1]],
        [b"foreign".as_slice(), members[3]],
    ] {
        assert!(
            committed_new_review(&intent.encode(), &terminal, members, current, 2, desired)
                .is_err()
        );
    }
    for wrong_terminal in [
        intent.encode(),
        intent.terminal(TerminalChoice::Abort).unwrap().encode(),
        DecisionRecord::intent(
            2,
            Some(desired),
            &planned_stage_identity(members).unwrap(),
            [32; 16],
        )
        .unwrap()
        .terminal(TerminalChoice::Commit)
        .unwrap()
        .encode(),
    ] {
        assert!(
            committed_new_review(&intent.encode(), &wrong_terminal, members, new, 2, desired)
                .is_err()
        );
        assert!(!qualified.matches(&intent.encode(), &wrong_terminal));
    }
    assert!(committed_new_review(&intent.encode(), &terminal, members, new, 3, desired).is_err());
    assert!(committed_new_review(&intent.encode(), &terminal, members, new, 2, b"other").is_err());
    let changed = [
        members[0],
        b"changed-old".as_slice(),
        members[2],
        members[3],
    ];
    assert!(committed_new_review(&intent.encode(), &terminal, changed, new, 2, desired).is_err());
    assert!(
        committed_new_review(
            &intent.encode(),
            &terminal[..RECORD_BYTES - 1],
            members,
            new,
            2,
            desired
        )
        .is_err()
    );
    let identical = [members[0], members[1], members[0], members[1]];
    let identical_intent = DecisionRecord::intent(
        2,
        Some(desired),
        &planned_stage_identity(identical).unwrap(),
        [33; 16],
    )
    .unwrap();
    assert!(
        committed_new_review(
            &identical_intent.encode(),
            &identical_intent
                .terminal(TerminalChoice::Commit)
                .unwrap()
                .encode(),
            identical,
            [members[0], members[1]],
            2,
            desired
        )
        .is_ok()
    );
    assert!(
        committed_new_review(
            &identical_intent.encode(),
            &identical_intent
                .terminal(TerminalChoice::Abort)
                .unwrap()
                .encode(),
            identical,
            [members[0], members[1]],
            2,
            desired
        )
        .is_err()
    );
}

#[test]
fn native_recovery_old_intent_requires_exact_old_and_bound_intent() {
    let members: [&[u8]; 4] = [b"old-store", b"old-template", b"new-store", b"new-template"];
    let desired =
        br#"{"schemaVersion":1,"generation":0,"connected":false,"profileId":"","mode":"rule"}"#;
    let intent = DecisionRecord::intent(
        2,
        Some(desired),
        &planned_stage_identity(members).unwrap(),
        [11; 16],
    )
    .unwrap();
    assert!(
        old_intent_review(
            &intent.encode(),
            members,
            [members[0], members[1]],
            2,
            desired
        )
        .is_ok()
    );
    for current in [
        [members[2], members[1]],
        [members[0], members[3]],
        [members[2], members[3]],
        [b"foreign".as_slice(), members[1]],
    ] {
        assert!(old_intent_review(&intent.encode(), members, current, 2, desired).is_err());
    }
    for choice in [TerminalChoice::Commit, TerminalChoice::Abort] {
        assert!(
            old_intent_review(
                &intent.terminal(choice).unwrap().encode(),
                members,
                [members[0], members[1]],
                2,
                desired
            )
            .is_err()
        );
    }
    assert!(
        old_intent_review(
            &intent.encode(),
            members,
            [members[0], members[1]],
            3,
            desired
        )
        .is_err()
    );
    assert!(
        old_intent_review(
            &intent.encode(),
            members,
            [members[0], members[1]],
            2,
            b"changed desired"
        )
        .is_err()
    );
    let mut changed = members;
    changed[2] = b"other authenticated archive";
    assert!(
        old_intent_review(
            &intent.encode(),
            changed,
            [members[0], members[1]],
            2,
            desired
        )
        .is_err()
    );
    let identical = [members[0], members[1], members[0], members[1]];
    let identical_intent = DecisionRecord::intent(
        2,
        Some(desired),
        &planned_stage_identity(identical).unwrap(),
        [12; 16],
    )
    .unwrap();
    assert!(
        old_intent_review(
            &identical_intent.encode(),
            identical,
            [members[0], members[1]],
            2,
            desired
        )
        .is_ok()
    );
}

#[test]
fn native_recovery_old_completion_retains_same_graph_and_endpoint_fault_prefixes() {
    use std::fs;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    struct LocalQuiescence {
        live_listener: bool,
        paths: crate::desired::DesiredPaths,
        uid: u32,
    }
    impl NativeGate for LocalQuiescence {
        fn check(&mut self, view: NativeStageView<'_>) -> Result<(), FirstError> {
            // Fixture control only. It deliberately cannot attest a real unit,
            // process inventory, kernel listener absence or manager epoch.
            if self.live_listener
                || !view.recovery_exclusive()
                || !view.pending_allowed(&self.paths, self.uid)
            {
                Err(FirstError::Admission)
            } else {
                Ok(())
            }
        }
    }
    for case in [
        "intent",
        "aborted",
        "absent",
        "full-history",
        "live-listener",
        "terminal-swap",
        "socket-swap",
        "socket-reappears",
        "committed",
        "committed-absent",
        "rolled-back",
    ] {
        native_old_completion_fixture(case, None);
    }
    for step in [
        NativeStep::RecoveryAbortVerified,
        NativeStep::EndpointRetiring,
        NativeStep::EndpointUnlinked,
        NativeStep::EndpointSynced,
        NativeStep::EndpointRetired,
        NativeStep::RetirementReceipt,
        NativeStep::StageRetired,
        NativeStep::Closure,
    ] {
        native_old_completion_fixture("intent", Some(step));
        native_old_completion_fixture("rolled-back", Some(step));
        native_old_completion_fixture("aborted", Some(step));
        if step != NativeStep::RecoveryAbortVerified {
            native_old_completion_fixture("committed", Some(step));
        }
    }
    native_old_completion_fixture("committed", Some(NativeStep::RecoveryCommittedVerified));

    fn native_old_completion_fixture(case: &str, stop: Option<NativeStep>) {
        let committed = case.starts_with("committed");
        let absent_socket = matches!(case, "absent" | "committed-absent");
        let offset = if committed { 2 } else { 0 };
        let root = crate::test_temp::directory("old-completion").unwrap();
        let config = root.join("c");
        let state = root.join("s");
        let run = root.join("r");
        for path in [&config, &state, &run] {
            fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let singleton = run.join("omavless");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&singleton)
            .unwrap();
        let write = |path: &std::path::Path, bytes: &[u8]| {
            let mut file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .unwrap();
            file.write_all(bytes).unwrap();
            file.sync_all().unwrap();
            file
        };
        let lock = write(&singleton.join(crate::OWNER_LOCK_NAME), b"");
        let run_original = File::open(&run).unwrap();
        let socket = UnixListener::bind(format!(
            "/proc/self/fd/{}/omavless/{}",
            run_original.as_raw_fd(),
            crate::SOCKET_NAME
        ))
        .unwrap();
        fs::set_permissions(
            singleton.join(crate::SOCKET_NAME),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        let socket = if case == "live-listener" {
            Some(socket)
        } else {
            drop(socket);
            None
        };
        if absent_socket {
            fs::remove_file(singleton.join(crate::SOCKET_NAME)).unwrap(); // this owned fixture only, before admission
        }
        let stage = state.join(PENDING_DIRECTORY);
        fs::DirBuilder::new().mode(0o700).create(&stage).unwrap();
        let members: [&[u8]; 4] = [b"OLD store", b"OLD template", b"NEW store", b"NEW template"];
        let desired =
            br#"{"schemaVersion":1,"generation":0,"connected":false,"profileId":"","mode":"rule"}"#;
        let intent = DecisionRecord::intent(
            2,
            Some(desired),
            &planned_stage_identity(members).unwrap(),
            [19; 16],
        )
        .unwrap()
        .encode();
        let chain =
            old_intent_review(&intent, members, [members[0], members[1]], 2, desired).unwrap();
        let terminal = chain
            .active()
            .terminal(if committed {
                TerminalChoice::Commit
            } else {
                TerminalChoice::Abort
            })
            .unwrap()
            .encode();
        for (name, bytes) in MEMBERS.into_iter().zip(members) {
            drop(write(&stage.join(name), bytes));
        }
        drop(write(&stage.join(READY_MEMBER), &ready_bytes(members)));
        let live = [
            write(&config.join(LIVE[0].1), members[offset]),
            write(&config.join(LIVE[1].1), members[offset + 1]),
        ];
        let before = live.each_ref().map(|file| file.metadata().unwrap());
        drop(write(&state.join(INTENT), &intent));
        let existing_abort = case == "aborted" || committed;
        if existing_abort {
            drop(write(&state.join(TERMINAL), &terminal));
        }
        if case == "full-history" {
            let receipt = crate::restore_retirement_candidate::RetirementReceipt::synthetic(
                &DecisionRecord::decode(&terminal).unwrap(),
                members[0],
                members[1],
            );
            let closure =
                crate::restore_records::closure::ClosureRecord::from_verified_receipt(&receipt)
                    .unwrap();
            let ticket = crate::restore_records::ticket::Ticket::from_bound_closure(
                &closure,
                nix::unistd::getuid().as_raw(),
                2,
                Some(desired),
            )
            .unwrap();
            let complete = crate::restore_records::complete::CompleteRecord::from_ticket(&ticket)
                .unwrap()
                .encode();
            for name in native_history::NAMES {
                drop(write(&state.join(name), &complete));
            }
        }
        let mut engine = NativeEngine::reserve();
        engine.uid = Some(nix::unistd::getuid().as_raw());
        engine.gid = Some(nix::unistd::getgid().as_raw());
        engine.recovery = true;
        engine.lower.io.native_admit().unwrap();
        let until = Instant::now() + std::time::Duration::from_secs(10);
        for (slot, path) in [
            (Slot::Config, &config),
            (Slot::State, &state),
            (Slot::Run, &run),
            (Slot::StageDirectory, &stage),
        ] {
            engine
                .clone_file(slot, &File::open(path).unwrap(), true, until)
                .unwrap();
        }
        engine.stage_name = engine.lower.original[Slot::StageDirectory as usize].clone();
        engine.capture_recovery_singleton(until).unwrap();
        for (index, (slot, _)) in LIVE.into_iter().enumerate() {
            engine.clone_file(slot, &live[index], false, until).unwrap();
            engine.read_original_live(index, until).unwrap();
        }
        for (index, name) in MEMBERS.into_iter().enumerate() {
            engine
                .recover_member(
                    Slot::StageDirectory,
                    STAGED[index],
                    name,
                    members[index].len(),
                    until,
                )
                .unwrap();
        }
        engine
            .recover_member(
                Slot::StageDirectory,
                Slot::StageReady,
                READY_MEMBER,
                crate::restore_staging_candidate::READY_BYTES,
                until,
            )
            .unwrap();
        engine
            .recover_member(Slot::State, Slot::Intent, INTENT, RECORD_BYTES, until)
            .unwrap();
        if existing_abort {
            engine
                .recover_member(Slot::State, Slot::Terminal, TERMINAL, RECORD_BYTES, until)
                .unwrap();
        }
        engine
            .scan_catalogue(Slot::Config, Some(0), &[], until)
            .unwrap();
        engine
            .scan_catalogue(Slot::State, Some(1), &[], until)
            .unwrap();
        engine.catalogues_captured = true;
        engine.recovery_completion = if committed {
            RecoveryCompletionSelection::CommittedNew
        } else {
            RecoveryCompletionSelection::Old
        }; // lower fixture selection
        if committed {
            let (_, qualified) = committed_new_review(
                &intent,
                &terminal,
                members,
                [members[2], members[3]],
                2,
                desired,
            )
            .unwrap();
            engine.fresh_committed_new = Some(qualified);
        }
        let mut origin = LocalQuiescence {
            live_listener: socket.is_some(),
            paths: crate::desired::DesiredPaths {
                directory: state.clone(),
                file: state.join("desired.json"),
            },
            uid: nix::unistd::getuid().as_raw(),
        };
        let mut reached = Vec::new();
        let result = (|| {
            engine.gate(&mut origin, until)?;
            engine.capture_history(until)?; // BEFORE Abort/endpoint publisher
            if case == "rolled-back" {
                // Lower fixture reproduces positively owned rollback renames;
                // it does not grant fresh archive/host admission.
                for index in 0..2 {
                    engine.write(
                        Slot::Config,
                        NATIVE_ROLLBACKS[index].0,
                        NATIVE_ROLLBACKS[index].1,
                        members[index],
                        &mut origin,
                        until,
                    )?;
                    fs::rename(
                        config.join(NATIVE_ROLLBACKS[index].1),
                        config.join(LIVE[index].1),
                    )
                    .unwrap();
                    engine.lower.live[index] = LiveRole::Renamed;
                    for slot in [LIVE[index].0, NATIVE_ROLLBACKS[index].0] {
                        engine.lower.original[slot as usize] =
                            Some(engine.lower.io.original(slot).unwrap().metadata().unwrap());
                    }
                }
            }
            let retained_terminal = if existing_abort {
                terminal
            } else {
                engine.publish_recovery_abort(&mut origin, members, &intent, &chain, until)?
            };
            engine.finish_recovery_to_completion(
                &mut origin,
                RetainedTerminal {
                    members,
                    intent: &intent,
                    terminal: &retained_terminal,
                    choice: if committed {
                        NativeTerminalChoice::NewCommitted
                    } else {
                        NativeTerminalChoice::OldAborted
                    },
                },
                &mut |step| {
                    reached.push(step);
                    if case == "terminal-swap" && step == NativeStep::RecoveryAbortVerified {
                        fs::rename(state.join(TERMINAL), state.join("displaced-terminal")).unwrap();
                        drop(write(&state.join(TERMINAL), &terminal));
                    }
                    if case == "socket-swap" && step == NativeStep::EndpointRetiring {
                        fs::rename(
                            singleton.join(crate::SOCKET_NAME),
                            singleton.join("displaced-socket"),
                        )
                        .unwrap();
                        drop(
                            UnixListener::bind(format!(
                                "/proc/self/fd/{}/omavless/{}",
                                run_original.as_raw_fd(),
                                crate::SOCKET_NAME
                            ))
                            .unwrap(),
                        );
                        fs::set_permissions(
                            singleton.join(crate::SOCKET_NAME),
                            fs::Permissions::from_mode(0o600),
                        )
                        .unwrap();
                    }
                    if case == "socket-reappears" && step == NativeStep::EndpointUnlinked {
                        drop(write(&singleton.join(crate::SOCKET_NAME), b"foreign"));
                    }
                    if stop == Some(step) {
                        Err(FirstError::StillFenced)
                    } else {
                        Ok(())
                    }
                },
                until,
            )
        })();
        let positive = matches!(
            case,
            "intent" | "aborted" | "absent" | "committed" | "committed-absent" | "rolled-back"
        ) && stop.is_none();
        assert_eq!(result.is_ok(), positive, "public fixture {case} {stop:?}");
        assert_eq!(engine.completed, positive);
        assert!(!engine.disposition_done);
        for (index, (slot, name)) in LIVE.into_iter().enumerate() {
            if case == "rolled-back" {
                assert_eq!(live[index].metadata().unwrap().nlink(), 0);
                assert_ne!(
                    fs::metadata(config.join(name)).unwrap().ino(),
                    before[index].ino()
                );
                assert!(engine.lower.live[index] == LiveRole::Renamed);
                assert!(
                    engine
                        .lower
                        .io
                        .test_retains_original(NATIVE_ROLLBACKS[index].0)
                );
            } else {
                assert!(same_member(
                    &before[index],
                    &live[index].metadata().unwrap()
                ));
                assert_eq!(
                    fs::metadata(config.join(name)).unwrap().ino(),
                    before[index].ino()
                );
            }
            assert_eq!(
                fs::read(config.join(name)).unwrap(),
                members[index + offset]
            );
            assert!(engine.lower.io.test_retains_original(slot));
            assert!(!config.join(NATIVE_ROLLBACKS[index].1).exists());
        }
        assert!(engine.lower.io.test_retains_original(Slot::Root));
        assert!(engine.lower.io.test_retains_original(Slot::Lock));
        assert!(
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_err()
        );
        if !absent_socket {
            assert!(engine.lower.io.test_retains_original(Slot::Scratch6));
        }
        if engine.unlinked[Slot::Scratch6 as usize] {
            assert_eq!(
                engine.lower.original[Slot::Scratch6 as usize]
                    .as_ref()
                    .unwrap()
                    .nlink(),
                0
            );
        }
        assert!(crate::pending_private_transaction::pending_at(&state));
        if positive {
            assert!(engine.recovery_endpoint == RecoveryEndpoint::SocketAbsent);
            assert!(
                engine
                    .completed_history_data_inner(&mut origin, until)
                    .is_err()
            );
            assert!(
                reached
                    .iter()
                    .position(|step| *step == NativeStep::EndpointRetired)
                    .unwrap()
                    < reached
                        .iter()
                        .position(|step| *step == NativeStep::RetirementReceipt)
                        .unwrap()
            );
            engine
                .dispose_completed_inner(
                    &mut origin,
                    nix::unistd::getuid().as_raw(),
                    2,
                    desired,
                    until,
                )
                .unwrap();
            assert!(engine.disposition_ready());
            assert!(!crate::pending_private_transaction::pending_at(&state));
            assert!(fs::symlink_metadata(singleton.join(crate::SOCKET_NAME)).is_err());
            assert!(fs::symlink_metadata(state.join(NATIVE_HISTORY)).is_ok());
            let (member, history) = engine
                .completed_history_data_inner(&mut origin, until)
                .unwrap();
            assert_eq!(member, NATIVE_HISTORY);
            assert_eq!(history.as_slice(), fs::read(state.join(member)).unwrap());
            fs::rename(state.join(member), state.join("displaced-history")).unwrap();
            drop(write(&state.join(member), &history));
            assert!(
                engine
                    .completed_history_data_inner(&mut origin, until)
                    .is_err()
            );
        } else {
            if matches!(case, "full-history" | "live-listener") {
                assert!(!state.join(TERMINAL).exists());
                assert!(!engine.unlinked.iter().any(|value| *value));
            }
            if !reached.contains(&NativeStep::RetirementReceipt) {
                assert!(stage.exists() && state.join(INTENT).exists());
                assert!(
                    !state
                        .join(crate::restore_retirement_candidate::RECEIPT_MEMBER)
                        .exists()
                );
            }
            engine.revoke_native();
            assert!(engine.sealed);
            assert!(
                engine
                    .retire_recovery_endpoint(&mut origin, &mut |_| Ok(()), until)
                    .is_err()
            );
            assert!(
                engine
                    .finish_old_to_completion(
                        &mut origin,
                        RetainedTerminal {
                            members,
                            intent: &intent,
                            terminal: &terminal,
                            choice: NativeTerminalChoice::OldAborted
                        },
                        &mut |_| Ok(()),
                        until
                    )
                    .is_err()
            );
        }
        drop((engine, socket, lock, live, run_original)); // completed synthetic control custody only
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn native_recovery_old_abort_real_files_keep_live_inodes_and_uncertain_prefix() {
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    struct LocalCut(&'static str);
    impl NativeGate for LocalCut {
        fn check(&mut self, view: NativeStageView<'_>) -> Result<(), FirstError> {
            if self.0 == "before"
                || (self.0 == "after"
                    && view.engine.lower.original[Slot::Terminal as usize].is_some())
            {
                return Err(FirstError::StillFenced);
            }
            Ok(())
        }
    }
    for case in [
        "positive",
        "before",
        "after",
        "drift",
        "collision",
        "expired",
    ]
    .into_iter()
    {
        let root =
            crate::test_temp::directory_under(&crate::test_temp::home_parent().unwrap(), "oi")
                .unwrap();
        let config = root.join("config");
        let state = root.join("state");
        let run = root.join("run");
        for path in [&config, &state, &run] {
            fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let server = crate::RuntimeServer::bind(crate::RuntimePaths::below(&run)).unwrap();
        drop(server);
        let write = |path: &std::path::Path, bytes: &[u8]| {
            let mut file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .unwrap();
            file.write_all(bytes).unwrap();
            file.sync_all().unwrap();
            file
        };
        let members: [&[u8]; 4] = [b"OLD store", b"OLD template", b"NEW store", b"NEW template"];
        let desired =
            br#"{"schemaVersion":1,"generation":0,"connected":false,"profileId":"","mode":"rule"}"#;
        let intent = DecisionRecord::intent(
            2,
            Some(desired),
            &planned_stage_identity(members).unwrap(),
            [13; 16],
        )
        .unwrap()
        .encode();
        let chain =
            old_intent_review(&intent, members, [members[0], members[1]], 2, desired).unwrap();
        let originals = [
            write(&config.join(LIVE[0].1), members[0]),
            write(&config.join(LIVE[1].1), members[1]),
        ];
        let intent_file = write(&state.join(INTENT), &intent);
        let history_file = write(&state.join(NATIVE_HISTORY), b"existing audit evidence");
        let history_before = history_file.metadata().unwrap();
        let mut engine = NativeEngine::reserve();
        engine.uid = Some(nix::unistd::getuid().as_raw());
        engine.gid = Some(nix::unistd::getgid().as_raw());
        engine.recovery = true;
        engine.lower.io.native_admit().unwrap();
        let until = Instant::now() + std::time::Duration::from_secs(10);
        engine
            .clone_file(Slot::Run, &File::open(&run).unwrap(), true, until)
            .unwrap();
        engine.capture_recovery_singleton(until).unwrap();
        for (slot, path) in [(Slot::Config, &config), (Slot::State, &state)] {
            engine
                .clone_file(slot, &File::open(path).unwrap(), true, until)
                .unwrap();
        }
        for (index, (slot, _)) in LIVE.into_iter().enumerate() {
            engine
                .clone_file(slot, &originals[index], false, until)
                .unwrap();
            engine.read_original_live(index, until).unwrap();
        }
        engine
            .clone_file(Slot::Intent, &intent_file, false, until)
            .unwrap();
        engine.expected[Slot::Intent as usize] =
            Some((intent.len(), Sha256::digest(intent).into()));
        let before = originals.each_ref().map(|file| file.metadata().unwrap());
        if case == "drift" {
            fs::rename(config.join(LIVE[0].1), config.join("displaced")).unwrap();
            drop(write(&config.join(LIVE[0].1), members[0]));
        }
        if case == "collision" {
            drop(write(&state.join(TERMINAL), b"foreign terminal"));
        }
        let deadline = if case == "expired" {
            Instant::now()
        } else {
            until
        };
        // Exact lower production write/readback/gate path. This local gate
        // controls effects only; it is NOT fresh host/manager/auth authority.
        let result =
            engine.publish_recovery_abort(&mut LocalCut(case), members, &intent, &chain, deadline);
        assert_eq!(result.is_ok(), case == "positive");
        if case == "after" {
            assert!(engine.lower.io.test_retains_original(Slot::Terminal));
            assert_eq!(
                fs::read(state.join(TERMINAL)).unwrap(),
                chain
                    .active()
                    .terminal(TerminalChoice::Abort)
                    .unwrap()
                    .encode()
            );
        } else if case == "positive" {
            let terminal = fs::read(state.join(TERMINAL)).unwrap();
            assert_eq!(
                DecisionChain::decode(&intent, Some(&terminal))
                    .unwrap()
                    .active()
                    .phase(),
                DecisionPhase::Aborted
            );
            assert!(engine.lower.io.test_retains_original(Slot::Terminal));
        } else if case == "collision" {
            assert_eq!(fs::read(state.join(TERMINAL)).unwrap(), b"foreign terminal");
        } else {
            assert!(!state.join(TERMINAL).exists());
        }
        for (index, (slot, name)) in LIVE.into_iter().enumerate() {
            let after = originals[index].metadata().unwrap();
            if case == "drift" && index == 0 {
                // The deliberate foreign rename changes ctime; refusal must
                // retain that displaced original, not forge its old metadata.
                assert_eq!(after.ino(), before[index].ino());
                assert_eq!(after.nlink(), 1);
                assert_eq!(
                    engine.lower.original[slot as usize]
                        .as_ref()
                        .unwrap()
                        .ctime(),
                    before[index].ctime()
                );
            } else {
                assert!(same_member(&before[index], &after));
            }
            assert!(engine.lower.io.test_retains_original(slot));
            if case != "drift" {
                assert_eq!(
                    fs::metadata(config.join(name)).unwrap().ino(),
                    before[index].ino()
                );
                assert_eq!(fs::read(config.join(name)).unwrap(), members[index]);
            }
            assert!(engine.lower.original[NATIVE_ROLLBACKS[index].0 as usize].is_none());
            assert!(!config.join(NATIVE_ROLLBACKS[index].1).exists());
        }
        assert!(!engine.completed && !engine.disposition_done && !engine.history);
        assert_eq!(
            fs::read(state.join(NATIVE_HISTORY)).unwrap(),
            b"existing audit evidence"
        );
        assert!(same_member(
            &history_before,
            &history_file.metadata().unwrap()
        ));
        assert!(crate::pending_private_transaction::pending_at(&state));
        // Completed owned local synthetic controls only, never VM cleanup.
        drop((engine, originals, intent_file, history_file));
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn native_retirement_real_files_keep_originals_and_closure_fence() {
    native_retirement_local_case(0, None);
}
#[test]
fn native_history_retirement_real_files_repeat_and_known_effect_cuts() {
    for prior in 1..native_history::CAPACITY {
        native_retirement_local_case(prior, None);
    }
    for cut in [
        NativeStep::DispositionComplete,
        NativeStep::HistoryRenamePrepared,
        NativeStep::HistoryRenamed,
        NativeStep::HistorySynced,
        NativeStep::History,
    ] {
        native_retirement_local_case(2, Some(cut));
    }
}
#[test]
fn native_history_admission_refuses_before_receipt_or_any_unlink() {
    for (prior, case) in [
        (1, "hole"),
        (1, "malformed"),
        (8, "full"),
        (1, "attributes"),
        (1, "collision"),
    ] {
        native_retirement_local_admission_case(prior, None, Some(case));
    }
}
fn native_retirement_local_case(prior: usize, cut: Option<NativeStep>) {
    native_retirement_local_admission_case(prior, cut, None);
}
fn native_retirement_local_admission_case(
    prior: usize,
    cut: Option<NativeStep>,
    admission: Option<&'static str>,
) {
    use std::fs;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    struct ReachedPendingView {
        paths: crate::desired::DesiredPaths,
        uid: u32,
        saw_owned_receipt_with_stage: bool,
        collision: bool,
    }
    impl NativeGate for ReachedPendingView {
        fn check(&mut self, view: NativeStageView<'_>) -> Result<(), FirstError> {
            if self.collision && view.engine.audit.attempted() {
                self.collision = false;
                // Actual post-capture origin cut: a foreign named target
                // appears before receipt publication; the subsequent SAME
                // audit/catalogue fence must refuse, never overwrite it.
                fs::write(
                    self.paths.directory.join(native_history::NAMES[1]),
                    b"foreign collision",
                )
                .unwrap();
                fs::set_permissions(
                    self.paths.directory.join(native_history::NAMES[1]),
                    fs::Permissions::from_mode(0o600),
                )
                .unwrap();
            }
            // Exercise the exact pending predicate called by the real recovery
            // origin, without claiming its real manager/host authority.
            if view.stage_present() {
                if !view.pending_allowed(&self.paths, self.uid) {
                    return Err(FirstError::Admission);
                }
                self.saw_owned_receipt_with_stage |=
                    view.own_completion_member(crate::restore_retirement_candidate::RECEIPT_MEMBER);
            }
            Ok(())
        }
    }
    let root = crate::test_temp::directory("native-retirement").unwrap();
    let config = root.join("config");
    let state = root.join("state");
    let run = root.join("run");
    for path in [&config, &state, &run] {
        fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    }
    let singleton = run.join("omavless");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&singleton)
        .unwrap();
    let singleton_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(singleton.join(crate::OWNER_LOCK_NAME))
        .unwrap();
    let run_original = File::open(&run).unwrap();
    // Address only this owned directory through its original descriptor to
    // avoid a long TMPDIR exceeding the kernel Unix-address length bound.
    let socket = UnixListener::bind(format!(
        "/proc/self/fd/{}/omavless/{}",
        run_original.as_raw_fd(),
        crate::SOCKET_NAME
    ))
    .unwrap();
    fs::set_permissions(
        singleton.join(crate::SOCKET_NAME),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let stage = state.join(PENDING_DIRECTORY);
    fs::DirBuilder::new().mode(0o700).create(&stage).unwrap();
    let members: [&[u8]; 4] = [b"OLD store", b"OLD template", b"NEW store", b"NEW template"];
    let desired =
        br#"{"schemaVersion":1,"generation":0,"connected":false,"profileId":"","mode":"rule"}"#;
    let plan = planned_stage_identity(members).unwrap();
    let intent = DecisionRecord::intent(2, Some(desired), &plan, [9; 16]).unwrap();
    let terminal = intent.terminal(TerminalChoice::Abort).unwrap();
    let write = |path: &std::path::Path, bytes: &[u8]| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        file.write_all(bytes).unwrap();
        file.sync_all().unwrap();
    };
    for (name, bytes) in MEMBERS.into_iter().zip(members) {
        write(&stage.join(name), bytes);
    }
    write(&stage.join(READY_MEMBER), &ready_bytes(members));
    write(&config.join(LIVE[0].1), members[0]);
    write(&config.join(LIVE[1].1), members[1]);
    write(&state.join(INTENT), &intent.encode());
    write(&state.join(TERMINAL), &terminal.encode());
    let previous_receipt = crate::restore_retirement_candidate::RetirementReceipt::synthetic(
        &terminal, members[0], members[1],
    );
    let previous_closure =
        crate::restore_records::closure::ClosureRecord::from_verified_receipt(&previous_receipt)
            .unwrap();
    let previous_ticket = crate::restore_records::ticket::Ticket::from_bound_closure(
        &previous_closure,
        nix::unistd::getuid().as_raw(),
        2,
        Some(desired),
    )
    .unwrap();
    let mut previous_bytes =
        crate::restore_records::complete::CompleteRecord::from_ticket(&previous_ticket)
            .unwrap()
            .encode();
    if admission == Some("malformed") {
        previous_bytes[0] ^= 1;
    }
    let prior_originals: Vec<_> = native_history::NAMES[..prior]
        .iter()
        .map(|name| {
            write(&state.join(name), &previous_bytes);
            if admission == Some("attributes") {
                rustix::fs::lsetxattr(
                    state.join(name),
                    "user.t4_history_test",
                    b"public",
                    rustix::fs::XattrFlags::empty(),
                )
                .unwrap();
            }
            (
                File::open(state.join(name)).unwrap(),
                fs::symlink_metadata(state.join(name)).unwrap(),
            )
        })
        .collect();
    if admission == Some("hole") {
        write(&state.join(native_history::NAMES[2]), &previous_bytes);
    }
    // Only actual owned synthetic files, never a NativeSession/recovery issuer.
    // This checks the SAME retained lower effect/checking code, not host authority.
    let mut engine = NativeEngine::reserve();
    engine.uid = Some(nix::unistd::getuid().as_raw());
    engine.gid = Some(nix::unistd::getgid().as_raw());
    engine.lower.io.native_admit().unwrap();
    let until = Instant::now() + std::time::Duration::from_secs(10);
    for (slot, path) in [
        (Slot::Config, &config),
        (Slot::State, &state),
        (Slot::Run, &run),
        (Slot::StageDirectory, &stage),
    ] {
        engine
            .clone_file(slot, &File::open(path).unwrap(), true, until)
            .unwrap();
    }
    engine.stage_name = engine.lower.original[Slot::StageDirectory as usize].clone();
    for (index, (slot, name)) in LIVE.into_iter().enumerate() {
        engine
            .clone_file(slot, &File::open(config.join(name)).unwrap(), false, until)
            .unwrap();
        engine.read_original_live(index, until).unwrap();
    }
    for (index, name) in MEMBERS.into_iter().enumerate() {
        engine
            .recover_member(
                Slot::StageDirectory,
                STAGED[index],
                name,
                members[index].len(),
                until,
            )
            .unwrap();
    }
    engine
        .recover_member(
            Slot::StageDirectory,
            Slot::StageReady,
            READY_MEMBER,
            crate::restore_staging_candidate::READY_BYTES,
            until,
        )
        .unwrap();
    engine
        .recover_member(Slot::State, Slot::Intent, INTENT, RECORD_BYTES, until)
        .unwrap();
    engine
        .recover_member(Slot::State, Slot::Terminal, TERMINAL, RECORD_BYTES, until)
        .unwrap();
    engine
        .scan_catalogue(Slot::Config, Some(0), &[], until)
        .unwrap();
    engine
        .scan_catalogue(Slot::State, Some(1), &[], until)
        .unwrap();
    engine.catalogues_captured = true;
    let paths = crate::desired::DesiredPaths {
        directory: state.clone(),
        file: state.join("desired.json"),
    };
    let uid = nix::unistd::getuid().as_raw();
    assert!(
        !engine
            .view()
            .own_completion_member(crate::restore_retirement_candidate::RECEIPT_MEMBER)
    );
    assert!(engine.view().pending_allowed(&paths, uid));
    // A mere named receipt is never admitted: it must be an actual retained
    // member of this engine. This remains true for every unrelated fence.
    for name in [
        crate::restore_retirement_candidate::RECEIPT_MEMBER,
        crate::restore_records::closure::CLOSURE_MEMBER,
        crate::restore_records::complete::COMPLETE_MEMBER,
    ] {
        let path = state.join(name);
        write(&path, b"unowned");
        assert!(!engine.view().pending_allowed(&paths, uid));
        fs::remove_file(path).unwrap();
    }
    // Test-only local origin; enable retained receipt digest roles, but no
    // singleton/manager assertion is inferred from these synthetic controls.
    engine.recovery = true;
    engine.capture_recovery_singleton(until).unwrap();
    let mut local_gate = ReachedPendingView {
        paths,
        uid,
        saw_owned_receipt_with_stage: false,
        collision: admission == Some("collision"),
    };
    let retirement = engine.retire_native_aborted(
        &mut local_gate,
        members,
        &intent.encode(),
        &terminal.encode(),
        until,
    );
    if admission.is_some() {
        assert!(retirement.is_err());
        assert!(!engine.completed && !engine.disposition_done);
        assert!(engine.lower.original[Slot::Scratch2 as usize].is_none());
        assert!(
            !state
                .join(crate::restore_retirement_candidate::RECEIPT_MEMBER)
                .exists()
        );
        assert!(
            !state
                .join(crate::restore_records::closure::CLOSURE_MEMBER)
                .exists()
        );
        assert!(
            !state
                .join(crate::restore_records::complete::COMPLETE_MEMBER)
                .exists()
        );
        assert!(!engine.unlinked.iter().any(|unlinked| *unlinked));
        for (name, raw) in MEMBERS.into_iter().zip(members) {
            assert_eq!(fs::read(stage.join(name)).unwrap(), raw);
        }
        assert_eq!(fs::read(state.join(INTENT)).unwrap(), intent.encode());
        assert_eq!(fs::read(state.join(TERMINAL)).unwrap(), terminal.encode());
        for (index, (file, original)) in prior_originals.iter().enumerate() {
            assert!(same_member(original, &file.metadata().unwrap()));
            assert_eq!(original.gid(), file.metadata().unwrap().gid());
            assert_eq!(
                fs::read(state.join(native_history::NAMES[index])).unwrap(),
                previous_bytes
            );
            assert_eq!(
                file.metadata().unwrap().ino(),
                fs::symlink_metadata(state.join(native_history::NAMES[index]))
                    .unwrap()
                    .ino()
            );
        }
        if admission == Some("collision") {
            assert_eq!(
                fs::read(state.join(native_history::NAMES[1])).unwrap(),
                b"foreign collision"
            );
        }
        engine.revoke_native(); // unchanged terminal refusal caller boundary
        assert!(engine.sealed && !engine.disposition_ready());
        assert!(crate::pending_private_transaction::pending_at(&state));
        drop((
            engine,
            socket,
            singleton_lock,
            run_original,
            prior_originals,
        ));
        fs::remove_dir_all(root).unwrap(); // wholly owned completed local controls only
        return;
    }
    retirement.unwrap();
    assert!(local_gate.saw_owned_receipt_with_stage);
    assert!(engine.completed);
    assert!(
        engine.unlinked[Slot::StageDirectory as usize]
            && engine.unlinked[Slot::Intent as usize]
            && engine.unlinked[Slot::Terminal as usize]
    );
    for slot in STAGED
        .into_iter()
        .chain([Slot::Intent, Slot::Terminal, Slot::Scratch2])
    {
        assert_eq!(
            engine
                .lower
                .io
                .original(slot)
                .unwrap()
                .metadata()
                .unwrap()
                .nlink(),
            0
        );
    }
    assert_eq!(fs::read(config.join(LIVE[0].1)).unwrap(), members[0]);
    assert_eq!(fs::read(config.join(LIVE[1].1)).unwrap(), members[1]);
    assert!(crate::pending_private_transaction::pending_at(&state)); // closure is NOT ordinary permission
    assert!(fs::symlink_metadata(state.join(PENDING_DIRECTORY)).is_err());
    // SAME retained lower graph, not a decoded closure authority grant.
    let result = engine.dispose_completed_inner_cut(
        &mut local_gate,
        uid,
        2,
        desired,
        &mut |step| {
            if cut == Some(step) {
                Err(FirstError::StillFenced)
            } else {
                Ok(())
            }
        },
        until,
    );
    for (index, (file, original)) in prior_originals.iter().enumerate() {
        assert!(same_member(original, &file.metadata().unwrap()));
        assert_eq!(original.gid(), file.metadata().unwrap().gid());
        assert_eq!(original.nlink(), file.metadata().unwrap().nlink());
        assert_eq!(original.ctime(), file.metadata().unwrap().ctime());
        assert_eq!(original.ctime_nsec(), file.metadata().unwrap().ctime_nsec());
        assert_eq!(
            fs::read(state.join(native_history::NAMES[index])).unwrap(),
            previous_bytes
        );
        assert_eq!(
            file.metadata().unwrap().ino(),
            fs::symlink_metadata(state.join(native_history::NAMES[index]))
                .unwrap()
                .ino()
        );
    }
    if let Some(step) = cut {
        assert!(result.is_err() && !engine.disposition_done);
        assert!(engine.lower.io.test_retains_original(Slot::Scratch1));
        engine.revoke_native(); // same private caller's terminal error boundary
        assert!(engine.sealed && !engine.disposition_ready());
        assert_eq!(
            crate::pending_private_transaction::pending_at(&state),
            matches!(
                step,
                NativeStep::DispositionComplete | NativeStep::HistoryRenamePrepared
            )
        );
        assert!(
            engine
                .dispose_completed_inner(&mut local_gate, uid, 2, desired, until)
                .is_err()
        );
        drop((
            engine,
            socket,
            singleton_lock,
            run_original,
            prior_originals,
        ));
        fs::remove_dir_all(root).unwrap();
        return;
    }
    result.unwrap();
    assert!(engine.disposition_ready());
    assert!(!crate::pending_private_transaction::pending_at(&state));
    assert_eq!(fs::read(config.join(LIVE[0].1)).unwrap(), members[0]);
    assert_eq!(fs::read(config.join(LIVE[1].1)).unwrap(), members[1]);
    assert_eq!(
        engine
            .lower
            .io
            .original(Slot::Scratch3)
            .unwrap()
            .metadata()
            .unwrap()
            .nlink(),
        0
    );
    assert_eq!(
        engine
            .lower
            .io
            .original(Slot::Scratch0)
            .unwrap()
            .metadata()
            .unwrap()
            .nlink(),
        0
    );
    assert_eq!(
        engine
            .lower
            .io
            .original(Slot::Scratch1)
            .unwrap()
            .metadata()
            .unwrap()
            .nlink(),
        1
    );
    let ticket = crate::restore_records::ticket::Ticket::decode(&{
        let mut bytes = [0; crate::restore_records::ticket::TICKET_BYTES];
        engine
            .lower
            .io
            .original(Slot::Scratch0)
            .unwrap()
            .read_exact_at(&mut bytes, 0)
            .unwrap();
        bytes
    })
    .unwrap();
    assert!(
        crate::restore_records::complete::CompleteRecord::decode(
            &fs::read(state.join(native_history::NAMES[prior])).unwrap()
        )
        .unwrap()
        .matches_ticket(&ticket)
    );
    assert!(
        engine
            .dispose_completed_inner(&mut local_gate, uid, 2, desired, until)
            .is_err()
    );
    engine.begin_store_inner(&mut local_gate, until).unwrap();
    let next = b"public onboarded OLD store";
    let replacement = config.join("local-native-store-replacement");
    write(&replacement, next);
    fs::rename(replacement, config.join(LIVE[0].1)).unwrap(); // known local positive writer
    engine
        .finish_store_inner(&mut local_gate, next, true, until)
        .unwrap();
    assert!(engine.current_store && engine.disposition_ready());
    assert_eq!(
        engine
            .lower
            .io
            .original(Slot::OldStore)
            .unwrap()
            .metadata()
            .unwrap()
            .nlink(),
        0
    );
    assert_eq!(
        engine
            .lower
            .io
            .original(NATIVE_CURRENT_STORE)
            .unwrap()
            .metadata()
            .unwrap()
            .nlink(),
        1
    );
    assert_eq!(fs::read(config.join(LIVE[0].1)).unwrap(), next);
    assert!(engine.begin_store_inner(&mut local_gate, until).is_err());
    engine.consume_into_ordinary_lease().unwrap();
    assert!(!engine.disposition_ready()); // old completion cannot revive
    engine.check_ordinary_lease_prefix().unwrap();
    let lock_path = singleton.join(crate::OWNER_LOCK_NAME);
    let displaced = singleton.join("displaced-original-lock");
    fs::rename(&lock_path, &displaced).unwrap();
    write(&lock_path, b"");
    assert!(engine.check_ordinary_lease_prefix().is_err());
    assert!(engine.sealed && !engine.ordinary_lease_held());
    fs::remove_file(&lock_path).unwrap();
    fs::rename(displaced, &lock_path).unwrap();
    assert!(engine.check_ordinary_lease_prefix().is_err()); // restoring names cannot revive
    assert!(
        rustix::fs::flock(
            &singleton_lock,
            rustix::fs::FlockOperation::NonBlockingLockExclusive
        )
        .is_err()
    );
    drop(engine);
    drop((socket, singleton_lock, run_original));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_catalogue_known_unlink_is_one_way_no_unknown_or_reintroduced_name() {
    let mut catalogue = NativeCatalogue::empty();
    catalogue.insert(b"original").unwrap();
    catalogue.insert(b"unrelated").unwrap();
    assert!(catalogue.own_unlinked(b"unknown").is_err());
    catalogue.own_unlinked(b"original").unwrap();
    assert!(catalogue.own_unlinked(b"original").is_err());
    assert!(catalogue.insert(b"original").is_err());
    assert_eq!(catalogue.count, 2);
    assert!(catalogue.removed[catalogue.index(b"original").unwrap()]);
    assert!(!catalogue.removed[catalogue.index(b"unrelated").unwrap()]);
}

#[test]
fn native_store_nochange_uses_named_rollback_original_not_displaced_mixed_file() {
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    struct LocalRoleOnly;
    impl NativeGate for LocalRoleOnly {
        fn check(&mut self, _: NativeStageView<'_>) -> Result<(), FirstError> {
            Ok(())
        }
    }
    let root =
        crate::test_temp::directory_under(&crate::test_temp::home_parent().unwrap(), "nc").unwrap();
    let write = |name, bytes: &[u8]| {
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join(name))
            .unwrap();
        file.write_all(bytes).unwrap();
        file.sync_all().unwrap();
        file
    };
    let mixed = write(LIVE[0].1, b"actual displaced MIXED");
    let rollback = write(NATIVE_ROLLBACKS[0].1, b"actual current OLD");
    let run = root.join("run");
    fs::DirBuilder::new().mode(0o700).create(&run).unwrap();
    let server = crate::RuntimeServer::bind(crate::RuntimePaths::below(&run)).unwrap();
    drop(server); // real private owner.lock remains, ordinary socket is absent
    let mut engine = NativeEngine::reserve();
    engine.uid = Some(nix::unistd::getuid().as_raw());
    engine.gid = Some(nix::unistd::getgid().as_raw());
    engine.lower.io.native_admit().unwrap();
    let until = Instant::now() + std::time::Duration::from_secs(5);
    engine.recovery = true;
    engine
        .clone_file(Slot::Run, &File::open(&run).unwrap(), true, until)
        .unwrap();
    engine.capture_recovery_singleton(until).unwrap();
    engine
        .clone_file(Slot::Config, &File::open(&root).unwrap(), true, until)
        .unwrap();
    engine
        .clone_file(Slot::OldStore, &mixed, false, until)
        .unwrap();
    engine
        .clone_file(NATIVE_ROLLBACKS[0].0, &rollback, false, until)
        .unwrap();
    fs::rename(root.join(NATIVE_ROLLBACKS[0].1), root.join(LIVE[0].1)).unwrap();
    // Only this reported own rename advances these original metadata roles.
    // No real manager/recovery authority is inferred from this cfg(test) test.
    engine.lower.original[Slot::OldStore as usize] = Some(mixed.metadata().unwrap());
    engine.lower.original[NATIVE_ROLLBACKS[0].0 as usize] = Some(rollback.metadata().unwrap());
    engine.lower.live[0] = LiveRole::Renamed;
    engine.completed = true;
    engine.disposition_done = true;
    engine.history = true;
    engine.store_attempted = true;
    engine
        .finish_store_inner(&mut LocalRoleOnly, b"actual current OLD", false, until)
        .unwrap();
    assert_eq!(mixed.metadata().unwrap().nlink(), 0);
    assert_eq!(rollback.metadata().unwrap().nlink(), 1);
    assert_eq!(
        fs::read(root.join(LIVE[0].1)).unwrap(),
        b"actual current OLD"
    );
    drop((engine, mixed, rollback));
    fs::remove_file(root.join(LIVE[0].1)).unwrap();
    fs::remove_dir_all(root).unwrap();
}
