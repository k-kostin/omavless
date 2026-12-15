// SPDX-License-Identifier: MIT

use omavless_runtime::semantic_cli::MAX_SUBSCRIPTION_STDIN_BYTES;
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[path = "../../../tests/support/temp.rs"]
mod test_temp;

struct ChildGuard(Child);

#[cfg(feature = "product-private-restore")]
#[test]
fn product_restore_cli_rejects_developer_even_after_option_like_prefixes() {
    let base = file_base();
    let expected_error = if omavless_runtime::product_scope::backup_only() {
        "Restore/development selectors are unavailable in this Backup-only build\n"
    } else {
        "OmaVLESS development selectors are unavailable in this build\n"
    };
    for prefix in [
        None,
        Some("--help"),
        Some("--version"),
        Some("--"),
        Some("--verbose"),
    ] {
        let mut arguments = Vec::new();
        if let Some(prefix) = prefix {
            arguments.push(prefix);
        }
        arguments.extend(["developer", "restore-current"]);
        let output = isolated_command(&base)
            .args(arguments)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        // Prefixes are invalid syntax and never select the developer command.
        let error = prefix.map_or(expected_error, |_| "OmaVLESS semantic command is invalid\n");
        assert_eq!(output.stderr, error.as_bytes(), "{prefix:?}");
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    }
    for args in [
        ["developer", "pause-current-intent"],
        ["developer", "backup-current"],
        ["tui", "--developer-private-restore"],
        ["tui", "--developer-private-backup"],
        ["daemon", "--product-image-witness"],
    ] {
        let output = isolated_command(&base)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, expected_error.as_bytes());
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    }
    fs::remove_dir(base).unwrap();
}

#[cfg(all(
    feature = "product-private-restore",
    feature = "t4-manager-actor-service"
))]
#[test]
fn product_restore_cli_standalone_actor_refuses_before_scenario_dispatch() {
    // Keep the subprocess under the actor's independent non-root refusal
    // even if the product guard regresses.
    assert!(!nix::unistd::Uid::current().is_root());
    assert!(!nix::unistd::Uid::effective().is_root());
    let base = file_base();
    for action in [
        "--actor",
        "--actor-canonical",
        "--actor-mixed-writer",
        "--actor-inspector",
        "--actor-fixed-rollback",
        "--observe-manager",
        "--commit-canonical-synthetic-backup",
    ] {
        let output = isolated_binary(
            &base,
            env!("CARGO_BIN_EXE_omavless-t4-manager-actor-development"),
        )
        .arg(action)
        .stdin(Stdio::null())
        .output()
        .unwrap();
        if omavless_runtime::product_scope::backup_only() {
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stderr.is_empty());
        } else {
            assert_eq!(output.status.code(), Some(2));
            assert_eq!(
                output.stderr,
                b"OmaVLESS developer actor is unavailable in this build\n"
            );
        }
        assert!(output.stdout.is_empty());
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    }
    fs::remove_dir(base).unwrap();
}

#[cfg(all(
    feature = "product-private-restore",
    feature = "tui",
    not(any(
        feature = "product-private-backup",
        feature = "developer-conditional-close",
        feature = "developer-upgrade082"
    ))
))]
#[test]
fn product_restore_cli_ordinary_help_and_tui_are_available() {
    let base = file_base();
    let help = isolated_command(&base)
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(help.stderr.is_empty());
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(help.contains("restore abort --confirm-rollback"));
    for option in [
        "--developer-",
        "--acceptance-close-",
        "--discard-first-confirm-reply",
        "--product-image-witness",
    ] {
        assert!(!help.contains(option), "{option}");
    }
    let tui = isolated_command(&base)
        .args(["tui", "--available"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(tui.status.success());
    assert!(tui.stderr.is_empty());
    assert_eq!(tui.stdout, b"omavless.tui.v1\n");
    assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    fs::remove_dir(base).unwrap();
}

#[test]
fn reply_loss_cli_refuses_every_non_selected_entry_without_socket_or_diagnostic() {
    let base = file_base();
    for args in [
        vec!["--discard-first-confirm-reply"],
        vec![
            "tui",
            "--developer-conditional-close",
            "--discard-first-confirm-reply",
        ],
        vec!["daemon", "--discard-first-confirm-reply"],
        vec![
            "tui",
            "--developer-conditional-close",
            "--selected-set",
            "--discard-first-confirm-reply",
            "private-extra",
        ],
    ] {
        let output = isolated_command(&base)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(
            output.stderr,
            b"Reply-loss cut requires the explicit Product selected-set workspace\n"
        );
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    }
    fs::remove_dir(base).unwrap();
}

#[test]
fn reply_loss_exact_cli_is_product_only_and_does_not_attempt_without_terminal() {
    let base = file_base();
    let output = isolated_command(&base)
        .args([
            "tui",
            "--developer-conditional-close",
            "--selected-set",
            "--discard-first-confirm-reply",
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    if cfg!(all(feature = "tui", feature = "product-image-witness"))
        && !omavless_runtime::product_scope::backup_only()
    {
        assert_eq!(output.stderr,
            b"omavless.reply-loss.v1 stage=not_attempted full_request_written=false\nOmaVLESS TUI requires an interactive terminal\n");
    } else {
        assert_eq!(
            output.stderr,
            b"Reply-loss cut requires the explicit Product selected-set workspace\n"
        );
    }
    assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    fs::remove_dir(base).unwrap();
}

#[test]
fn reply_loss_help_is_product_only_and_backup_only_dominates_combined_features() {
    let base = file_base();
    let output = isolated_command(&base)
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let help = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        help.contains("--discard-first-confirm-reply"),
        cfg!(all(feature = "tui", feature = "product-image-witness"))
            && !omavless_runtime::product_scope::backup_only()
    );
    assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    fs::remove_dir(base).unwrap();
}

#[cfg(all(feature = "tui", feature = "product-image-witness"))]
#[test]
fn normal_selected_set_cli_does_not_arm_reply_loss_from_environment() {
    let base = file_base();
    let output = isolated_command(&base)
        .args(["tui", "--developer-conditional-close", "--selected-set"])
        .env("OMAVLESS_DISCARD_FIRST_CONFIRM_REPLY", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    if omavless_runtime::product_scope::developer_operations_enabled() {
        assert_eq!(
            output.stderr,
            b"OmaVLESS TUI requires an interactive terminal\n"
        );
    } else if omavless_runtime::product_scope::backup_only() {
        assert_eq!(
            output.stderr,
            b"Restore/development selectors are unavailable in this Backup-only build\n"
        );
    } else {
        assert_eq!(
            output.stderr,
            b"OmaVLESS development selectors are unavailable in this build\n"
        );
    }
    assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    fs::remove_dir(base).unwrap();
}

#[test]
fn daily_schedule_cli_fixed_settings_read_and_unknown_reply_do_not_resend() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let id = "10000000-0000-4000-8000-000000000001";
    let peer = thread::spawn(move || {
        for mode in ["read", "ok", "lost", "malformed"] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            assert_eq!(
                request["method"],
                if mode == "read" {
                    "subscriptions.schedule.get"
                } else {
                    "subscriptions.schedule.configure"
                }
            );
            assert_eq!(
                request["params"],
                if mode == "read" {
                    serde_json::json!({"subscriptionId":id})
                } else {
                    serde_json::json!({"subscriptionId":id,"enabled":true,"operationId":mode,"expectedRevision":7})
                }
            );
            if mode == "lost" {
                continue;
            }
            let result = match mode {
                "read" => serde_json::json!({"enabled":false}),
                "malformed" => serde_json::json!({"accepted":"true"}),
                _ => serde_json::json!({"accepted":true}),
            };
            let response = success_response(request["id"].as_str().unwrap(), 8, result).unwrap();
            stream
                .write_all(&encode_response(&response).unwrap())
                .unwrap();
        }
        listener
    });
    assert!(
        isolated_command(&base)
            .args(["subscription", "schedule", id])
            .output()
            .unwrap()
            .status
            .success()
    );
    for mode in ["ok", "lost", "malformed"] {
        let output = isolated_command(&base)
            .args(["subscription", "schedule", id, "daily", mode, "7"])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(if mode == "ok" { 0 } else { 73 })
        );
        if mode != "ok" {
            assert!(output.stdout.is_empty());
            assert!(String::from_utf8_lossy(&output.stderr).contains("outcome is unknown"));
        }
    }
    let listener = peer.join().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn selected_refresh_cli_uses_original_handles_and_never_resends_after_lost_reply() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
    };
    use omavless_runtime::long_operation_protocol::{
        LongOperationMethod, LongOperationProgress, LongOperationProjection, LongOperationState,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let id = "10000000-0000-4000-8000-000000000001";
    let worker = thread::spawn(move || {
        for method in [
            "subscriptions.refresh_selected",
            "operations.get",
            "operations.cancel",
            "subscriptions.refresh_selected",
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            assert_eq!(request["method"], method);
            let lost = request["params"]["operationId"] == "lost";
            let mut expected = serde_json::json!({"instanceId":"instance-1","operationId":if lost {"lost"} else {"original"}});
            if method == "subscriptions.refresh_selected" {
                expected["subscriptionId"] = serde_json::json!(id);
                expected["expectedRevision"] = serde_json::json!(7);
            }
            assert_eq!(request["params"], expected);
            if lost {
                continue;
            }
            let mut result = LongOperationProjection {
                method: LongOperationMethod::SubscriptionRefreshSelected,
                instance_id: "instance-1",
                operation_id: "original",
                state: LongOperationState::Running,
                base_revision: 7,
                outcome_revision: None,
                progress: LongOperationProgress {
                    completed: 0,
                    total: 1,
                },
                cancel_requested: method == "operations.cancel",
                cancellable: true,
                error: None,
                import_summary: None,
                import_reasons: None,
            }
            .result_value()
            .unwrap();
            if method == "operations.cancel" {
                result["accepted"] = serde_json::json!(true);
            }
            let response = success_response(request["id"].as_str().unwrap(), 7, result).unwrap();
            stream
                .write_all(&encode_response(&response).unwrap())
                .unwrap();
        }
        listener
    });
    for args in [
        vec![
            "subscription",
            "refresh-selected",
            "instance-1",
            "original",
            id,
            "7",
        ],
        vec!["operation", "get", "instance-1", "original"],
        vec!["operation", "cancel", "instance-1", "original"],
    ] {
        let output = isolated_command(&base).args(args).output().unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"]["operation"]["method"],
            "subscriptions.refresh_selected"
        );
    }
    let lost = isolated_command(&base)
        .args([
            "subscription",
            "refresh-selected",
            "instance-1",
            "lost",
            id,
            "7",
        ])
        .output()
        .unwrap();
    assert_eq!(lost.status.code(), Some(73));
    assert!(lost.stdout.is_empty());
    assert!(String::from_utf8_lossy(&lost.stderr).contains("outcome is unknown"));
    let listener = worker.join().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn selected_refresh_cli_refuses_malformed_or_unbound_success_without_resend() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
    };
    use omavless_runtime::long_operation_protocol::{
        LongOperationMethod, LongOperationProgress, LongOperationProjection, LongOperationState,
    };
    use std::os::unix::net::UnixListener;
    for fault in [
        "empty",
        "method",
        "instance",
        "operation",
        "base",
        "total",
        "bool",
        "extra",
        "missing",
        "state",
        "outcome",
        "error",
        "summary",
        "envelope-revision",
        "valid-reasons",
        "reason-bool",
        "reason-huge",
        "reason-unknown",
        "reason-zero",
    ] {
        let base = runtime_base();
        prepare_isolated_daemon_environment(&base);
        let paths = omavless_runtime::RuntimePaths::below(&base);
        fs::create_dir(&paths.directory).unwrap();
        fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
        let listener = UnixListener::bind(&paths.socket).unwrap();
        fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            let mut projection = LongOperationProjection {
                method: LongOperationMethod::SubscriptionRefreshSelected,
                instance_id: "instance-1",
                operation_id: "original",
                state: LongOperationState::Running,
                base_revision: 7,
                outcome_revision: None,
                progress: LongOperationProgress {
                    completed: 0,
                    total: 1,
                },
                cancel_requested: false,
                cancellable: true,
                error: None,
                import_summary: None,
                import_reasons: None,
            };
            if fault == "valid-reasons" || fault.starts_with("reason-") {
                projection.state = LongOperationState::Failed;
                projection.outcome_revision = Some(7);
                projection.cancellable = false;
                projection.error =
                    Some(omavless_control_protocol::StableErrorCode::InvalidArgument);
                projection.import_reasons = Some(
                    omavless_domain::subscription_feed::ImportSummary::rejected(
                        omavless_domain::subscription_feed::ImportReason::UnsupportedField,
                    )
                    .reasons,
                );
            }
            let mut result = projection.result_value().unwrap();
            match fault {
                "empty" => result = serde_json::json!({}),
                "method" => {
                    result["operation"]["method"] = serde_json::json!("subscriptions.refresh_all")
                }
                "instance" => result["operation"]["instanceId"] = serde_json::json!("other"),
                "operation" => result["operation"]["operationId"] = serde_json::json!("other"),
                "base" => result["operation"]["baseRevision"] = serde_json::json!(6),
                "total" => result["operation"]["progress"]["total"] = serde_json::json!(2),
                "bool" => result["operation"]["progress"]["total"] = serde_json::json!(true),
                "extra" => result["private"] = serde_json::json!("private.invalid/password"),
                "missing" => {
                    result["operation"].as_object_mut().unwrap().remove("error");
                }
                "state" => result["operation"]["state"] = serde_json::json!("succeeded"),
                "outcome" => result["operation"]["outcomeRevision"] = serde_json::json!(8),
                "error" => {
                    result["operation"]["error"] =
                        serde_json::json!({"code":"private.invalid/password"})
                }
                "summary" => result["operation"]["importSummary"] = serde_json::json!({}),
                "reason-bool" => {
                    result["operation"]["error"]["details"]["importReasons"]["unsupported_field"] =
                        serde_json::json!(true)
                }
                "reason-huge" => {
                    result["operation"]["error"]["details"]["importReasons"]["unsupported_field"] =
                        serde_json::json!(65537)
                }
                "reason-zero" => {
                    result["operation"]["error"]["details"]["importReasons"]["unsupported_field"] =
                        serde_json::json!(0)
                }
                "reason-unknown" => {
                    result["operation"]["error"]["details"]["importReasons"] =
                        serde_json::json!({"private.invalid/password":1})
                }
                _ => {}
            }
            let response = success_response(
                request["id"].as_str().unwrap(),
                if fault == "envelope-revision" { 6 } else { 7 },
                result,
            )
            .unwrap();
            stream
                .write_all(&encode_response(&response).unwrap())
                .unwrap();
            listener
        });
        let output = isolated_command(&base)
            .args([
                "subscription",
                "refresh-selected",
                "instance-1",
                "original",
                "10000000-0000-4000-8000-000000000001",
                "7",
            ])
            .output()
            .unwrap();
        if fault == "valid-reasons" {
            assert!(output.status.success());
            assert_eq!(
                serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"]["operation"]["error"]
                    ["details"]["importReasons"],
                serde_json::json!({"unsupported_field":1})
            );
        } else {
            assert_eq!(output.status.code(), Some(73), "fault {fault}");
            assert!(output.stdout.is_empty());
        }
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private.invalid"));
        let listener = worker.join().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        fs::remove_dir_all(base).unwrap();
    }
}

#[test]
fn first_abort_cli_refuses_unconfirmed_private_input_and_missing_runtime_without_effects() {
    let base = file_base();
    for args in [
        vec!["restore", "abort"],
        vec![
            "restore",
            "abort",
            "--confirm-rollback",
            "synthetic-private-value",
        ],
    ] {
        let output = isolated_command(&base).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("synthetic-private-value"));
    }
    for (input, expected) in [
        (b"synthetic-private-value".to_vec(), "Invalid private restore-abort input\n"),
        (vec![b'x'; 32769], "Invalid private restore-abort input\n"),
        (br#"{"schema":1,"archive":"/synthetic-private-archive","passphrase":"synthetic-private-value"}"#.to_vec(),
            "Restore abort requires an existing safe, stopped runtime\n"),
    ] {
        let mut child = isolated_command(&base).args(["restore", "abort", "--confirm-rollback"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let written = child.stdin.take().unwrap().write_all(&input);
        assert!(written.is_ok() || written.is_err_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe));
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, expected.as_bytes());
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    }
    fs::remove_dir(base).unwrap();
}

#[test]
fn removal_watcher_refuses_all_external_parameters_before_host_effects() {
    let base = file_base();
    for private in ["private-token", "--force", "$(private)"] {
        let output = isolated_command(&base)
            .args(["plugin", "watch-removal", private])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"Invalid OmaVLESS removal watcher command\n");
        assert!(!base.join("omavless").exists());
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn status_without_runtime_reports_unavailable_not_unsafe_and_never_creates_state() {
    let base = file_base();
    let paths = omavless_runtime::RuntimePaths::below(&base);
    for directory_present in [false, true] {
        if directory_present {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&paths.directory)
                .unwrap();
        }
        let output = isolated_command(&base).arg("status").output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"OmaVLESS runtime socket is unavailable\n");
        assert_eq!(paths.directory.exists(), directory_present);
        assert!(!paths.owner_lock.exists());
        assert!(!paths.socket.exists());
        assert!(!base.join("state").exists());
    }
    // A real unsafe directory must still be diagnosed distinctly.
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o750)).unwrap();
    let output = isolated_command(&base).arg("status").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, b"OmaVLESS runtime directory is unsafe\n");
    assert_eq!(
        fs::metadata(&paths.directory).unwrap().permissions().mode() & 0o7777,
        0o750
    );
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn login_commands_reject_terminal_invocation_without_skipping_or_writing() {
    let base = file_base();
    for args in [
        vec!["login-condition"],
        vec!["login-prepare"],
        vec!["login-condition", "private-epoch"],
    ] {
        let result = isolated_command(&base)
            .env("MANAGERPID", "1")
            .env("SYSTEMD_EXEC_PID", "1")
            .env("INVOCATION_ID", "1234567890abcdef1234567890abcdef")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(255));
        assert!(result.stdout.is_empty());
        let text = String::from_utf8(result.stderr).unwrap();
        assert!(text.len() < 160);
        assert!(!text.contains("private-epoch"));
        assert!(!text.contains("1234567890abcdef"));
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn plugin_snapshot_cli_uses_fixed_private_read_and_rejects_extra_arguments() {
    assert_fixed_observation_read("plugin", "snapshot", "ui.snapshot");
}

#[test]
fn runtime_observation_cli_uses_fixed_read_and_rejects_extra_arguments() {
    assert_fixed_observation_read("runtime", "observation", "runtime.observation");
}

#[test]
fn doctor_uses_one_fixed_read_and_discards_private_response_fields() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request =
            decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap()).unwrap();
        assert_eq!(request["method"], "runtime.observation");
        assert_eq!(request["params"], serde_json::json!({}));
        let response = success_response(
            request["id"].as_str().unwrap(),
            9,
            serde_json::json!({
                "schemaVersion":1,"scope":"local_runtime_observation",
                "desired":{"connected":true,"profileId":"private-profile"},
                "lastKnownActual":"connected","manualRecoveryRequired":false,
                "availability":"unavailable","facts":null,
                "transition":{"credential":"private-secret"}
            }),
        )
        .unwrap();
        write_unary_frame(
            &mut stream,
            &encode_response(&response).unwrap(),
            FrameKind::Response,
        )
        .unwrap();
    });
    let output = isolated_command(&base).arg("doctor").output().unwrap();
    worker.join().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scope"], "local_read_only_doctor");
    assert_eq!(report["localFacts"]["ownedCore"], "unknown");
    assert_eq!(report["localFacts"]["tunScopeInventory"], "unknown");
    assert_eq!(report["tunOwnership"], "not_proven");
    assert_eq!(report["networkHealth"], "not_tested");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("private-"));
    let invalid = isolated_command(&base)
        .args(["doctor", "private-token"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("private-token"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn doctor_without_runtime_is_read_only_and_unavailable() {
    let base = file_base();
    let output = isolated_command(&base).arg("doctor").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, b"OmaVLESS runtime socket is unavailable\n");
    assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
    fs::remove_dir_all(base).unwrap();
}

fn assert_fixed_observation_read(
    command: &'static str,
    action: &'static str,
    method: &'static str,
) {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request =
            decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap()).unwrap();
        assert_eq!(request["method"], method);
        assert_eq!(request["params"], serde_json::json!({}));
        let response=success_response(request["id"].as_str().unwrap(),9,serde_json::json!({"schemaVersion":1,"healthFresh":false,"instanceId":"synthetic-instance"})).unwrap();
        write_unary_frame(
            &mut stream,
            &encode_response(&response).unwrap(),
            FrameKind::Response,
        )
        .unwrap();
    });
    let output = isolated_command(&base)
        .args([command, action])
        .output()
        .unwrap();
    worker.join().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["revision"], 9);
    assert_eq!(response["result"]["healthFresh"], false);
    let invalid = isolated_command(&base)
        .args([command, action, "private-token"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("private-token"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn support_export_cli_sends_only_fixed_read_and_rejects_destination_arguments() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request =
            decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap()).unwrap();
        assert_eq!(request["method"], "diagnostics.export");
        assert_eq!(request["params"], serde_json::json!({}));
        let response = success_response(
            request["id"].as_str().unwrap(),
            7,
            serde_json::json!({"schemaVersion":1,"scope":"native_configuration"}),
        )
        .unwrap();
        write_unary_frame(
            &mut stream,
            &encode_response(&response).unwrap(),
            FrameKind::Response,
        )
        .unwrap();
    });
    let output = isolated_command(&base)
        .args(["diagnostics", "export"])
        .output()
        .unwrap();
    worker.join().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["result"]["scope"], "native_configuration");
    let invalid = isolated_command(&base)
        .args(["diagnostics", "export", "/private-token"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("private-token"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn onboarding_cli_sends_only_fixed_completion_and_rejects_extra_args() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request =
            decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap()).unwrap();
        assert_eq!(request["method"], "onboarding.complete");
        assert_eq!(request["params"], serde_json::json!({}));
        let response = success_response(
            request["id"].as_str().unwrap(),
            1,
            serde_json::json!({"accepted":true}),
        )
        .unwrap();
        write_unary_frame(
            &mut stream,
            &encode_response(&response).unwrap(),
            FrameKind::Response,
        )
        .unwrap();
    });
    let output = isolated_command(&base)
        .args(["onboarding", "complete"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"],
        serde_json::json!({"accepted":true})
    );
    worker.join().unwrap();
    for args in [
        vec!["onboarding", "reset"],
        vec!["onboarding", "complete", "private-token"],
    ] {
        let output = isolated_command(&base).args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-token"));
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn custom_rule_mutation_cli_keeps_value_in_stdin_and_maps_exact_methods() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let worker = thread::spawn(move || {
        for method in ["routing.custom_rules.add", "routing.custom_rules.delete"] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            assert_eq!(request["method"], method);
            if method.ends_with("add") {
                assert_eq!(
                    request["params"],
                    serde_json::json!({"kind":"domain","action":"direct","value":"example.invalid\n"})
                );
            } else {
                assert_eq!(
                    request["params"],
                    serde_json::json!({"ruleId":"00000000-0000-4000-8000-000000000001"})
                );
            }
            let response = success_response(
                request["id"].as_str().unwrap(),
                1,
                serde_json::json!({"accepted":true}),
            )
            .unwrap();
            write_unary_frame(
                &mut stream,
                &encode_response(&response).unwrap(),
                FrameKind::Response,
            )
            .unwrap();
        }
    });
    let mut child = isolated_command(&base)
        .args(["routing", "rule-add", "domain", "direct"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"example.invalid\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("example.invalid"));
    assert!(
        isolated_command(&base)
            .args([
                "routing",
                "rule-delete",
                "00000000-0000-4000-8000-000000000001"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    worker.join().unwrap();
    for arguments in [
        vec!["routing", "rule-add", "domain", "direct", "private-token"],
        vec!["routing", "rule-delete", "private-token"],
    ] {
        let output = isolated_command(&base).args(arguments).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-token"));
    }
    let mut child = isolated_command(&base)
        .args(["routing", "rule-add", "domain", "direct"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&vec![b'x'; 1025])
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn route_check_cli_uses_private_stdin_and_bounded_correlated_response() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request =
            decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap()).unwrap();
        assert_eq!(request["method"], "routing.check");
        assert!(request["params"] == serde_json::json!({"query":"synthetic-private.invalid\n"}));
        let response = success_response(request["id"].as_str().unwrap(), 0, serde_json::json!({"version":1,"query":"synthetic-private.invalid","outcome":"unknown","source":"disconnected"})).unwrap();
        write_unary_frame(
            &mut stream,
            &encode_response(&response).unwrap(),
            FrameKind::Response,
        )
        .unwrap();
    });
    let mut child = isolated_command(&base)
        .args(["routing", "check"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"synthetic-private.invalid\n")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    worker.join().unwrap();
    assert!(result.status.success());
    assert!(result.stderr.is_empty());
    let response: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(response["result"]["query"] == "synthetic-private.invalid");
    for arguments in [
        ["routing", "check", "private-token"],
        ["routing", "check", "--url"],
    ] {
        let result = isolated_command(&base).args(arguments).output().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("private-token"));
    }
    for input in [
        "https://private-token.invalid/key".to_owned(),
        "x".repeat(1025),
    ] {
        let mut child = isolated_command(&base)
            .args(["routing", "check"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("private-token"));
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn custom_rules_cli_maps_only_fixed_read_and_keeps_private_output_off_stderr() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request =
            decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap()).unwrap();
        assert_eq!(request["method"], "routing.custom_rules.list");
        assert_eq!(request["params"], serde_json::json!({}));
        let response = success_response(request["id"].as_str().unwrap(), 7, serde_json::json!({"version":1,"rules":[{"id":"00000000-0000-4000-8000-000000000001","kind":"domain","action":"direct","value":"example.invalid"}]})).unwrap();
        write_unary_frame(
            &mut stream,
            &encode_response(&response).unwrap(),
            FrameKind::Response,
        )
        .unwrap();
    });
    let output = isolated_command(&base)
        .args(["routing", "rules"])
        .output()
        .unwrap();
    worker.join().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["revision"], 7);
    assert!(response["result"]["rules"][0]["value"] == "example.invalid");
    for argv in [
        ["routing", "rules", "private-token"],
        ["routing", "add", "private-token"],
    ] {
        let invalid = isolated_command(&base).args(argv).output().unwrap();
        assert!(!invalid.status.success());
        assert!(invalid.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&invalid.stderr).contains("private-token"));
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn store_preserve_original_cli_saves_cold_mixed_bytes_without_admitting_profiles() {
    use std::os::unix::fs::MetadataExt;
    // This path policy deliberately rejects /tmp's writable ancestors.
    let base = test_temp::directory_under(&test_temp::home_parent().unwrap(), "preserve").unwrap();
    prepare_isolated_daemon_environment(&base);
    let config = base.join("home/.config/omavless");
    fs::create_dir_all(&config).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o700)).unwrap();
    let corpus: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/parity_cases/vless-canonical-v1.json"
    ))
    .unwrap();
    let profile = |case_id: &str, id: &str| {
        serde_json::json!({
            "id":id,"name":"synthetic-private-label","protocol":"vless",
            "uri":corpus.iter().find(|case| case["id"] == case_id).unwrap()["uri"]
        })
    };
    let original = serde_json::to_vec_pretty(&serde_json::json!({"version":3,
        "profiles":[profile("tcp-default","00000000-0000-4000-8000-000000000001"),
                    profile("xhttp-unknown","00000000-0000-4000-8000-000000000002")],
        "subscriptions":[]}))
    .unwrap();
    let source = config.join("profiles.json");
    fs::write(&source, &original).unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
    let destination = base.join("original-private.json");
    let mut child = isolated_command(&base)
        .arg("store-preserve-original")
        .env("PATH", base.join("no-external-tools"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            serde_json::json!({
                "destination":destination,"confirmUnencrypted":true
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "preservation refused: {:?}",
        output.stderr
    );
    assert!(output.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        serde_json::json!({"schemaVersion":1,"outcome":"preserved","unencrypted":true})
    );
    assert_eq!(fs::read(&destination).unwrap(), original);
    assert_eq!(fs::metadata(&destination).unwrap().mode() & 0o7777, 0o600);
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_eq!(fs::metadata(&source).unwrap().mode() & 0o7777, 0o600);
    assert!(!base.join("state/omavless").exists());
    assert!(!omavless_runtime::RuntimePaths::below(&base).socket.exists());
    let check = command(&base, "store-compatibility");
    assert!(check.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&check.stdout).unwrap()["code"],
        "store_requires_repair"
    );
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn store_preserve_original_cli_requires_consent_and_never_replaces_destination() {
    let base = test_temp::directory_under(&test_temp::home_parent().unwrap(), "preserve").unwrap();
    prepare_isolated_daemon_environment(&base);
    let config = base.join("home/.config/omavless");
    fs::create_dir_all(&config).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o700)).unwrap();
    let source = config.join("profiles.json");
    let original = b"{\n  \"version\":3, \"profiles\":[], \"subscriptions\":[]\n}\n";
    fs::write(&source, original).unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
    let destination = base.join("copy.json");
    let input = |consent| {
        serde_json::json!({"destination":destination,"confirmUnencrypted":consent}).to_string()
    };
    let denied = preservation_command(&base, input(false).as_bytes());
    assert_eq!(denied.status.code(), Some(2));
    assert!(denied.stdout.is_empty());
    assert!(!destination.exists());
    assert!(!base.join("state/omavless").exists());
    assert_eq!(
        fs::read_dir(&base).unwrap().count(),
        3,
        "no lock or copy before consent"
    );
    // Valid source is the positive control: rejection above is not a broken fixture.
    let success = preservation_command(&base, input(true).as_bytes());
    assert!(success.status.success());
    assert_eq!(fs::read(&destination).unwrap(), original);
    fs::write(&destination, b"sentinel: keep exactly").unwrap();
    let exists = preservation_command(&base, input(true).as_bytes());
    assert_eq!(exists.status.code(), Some(2));
    assert!(exists.stdout.is_empty());
    assert_eq!(
        exists.stderr,
        b"Original preservation refused: destination already exists; it was not replaced\n"
    );
    assert_eq!(fs::read(&destination).unwrap(), b"sentinel: keep exactly");
    assert_eq!(fs::read(&source).unwrap(), original);
    fs::remove_dir_all(base).unwrap();
}

fn preservation_command(base: &Path, input: &[u8]) -> std::process::Output {
    let mut child = isolated_command(base)
        .arg("store-preserve-original")
        .env("PATH", base.join("no-external-tools"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn store_preserve_original_cli_is_raw_bounded_and_fenced_in_cold_rust_state() {
    use omavless_runtime::cutover::{CutoverPaths, MigrationLock};
    use std::os::unix::fs::{MetadataExt, symlink};
    let base = test_temp::directory_under(&test_temp::home_parent().unwrap(), "preserve").unwrap();
    prepare_isolated_daemon_environment(&base);
    let config = base.join("home/.config/omavless");
    let state = base.join("state/omavless");
    for path in [&config, &state] {
        fs::create_dir_all(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let source = config.join("profiles.json");
    let marker = state.join("ownership.json");
    let original_marker = br#"{"schemaVersion":1,"generation":7,"phase":"rust"}"#;
    fs::write(&marker, original_marker).unwrap();
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
    let desired = state.join("desired.json");
    fs::write(&desired, b"synthetic-control-sentinel").unwrap();
    fs::set_permissions(&desired, fs::Permissions::from_mode(0o600)).unwrap();
    let destination = base.join("original.json");
    let input =
        serde_json::json!({"destination":destination,"confirmUnencrypted":true}).to_string();
    let corpus: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/parity_cases/vless-canonical-v1.json"
    ))
    .unwrap();
    let mut originals = Vec::new();
    for id in [
        "xhttp-unknown",
        "xhttp-stream-one-download",
        "download-mode-mismatch",
        "recursive-extra",
    ] {
        let uri = &corpus.iter().find(|c| c["id"] == id).unwrap()["uri"];
        originals.push(serde_json::json!({"version":3,"profiles":[{
            "id":"00000000-0000-4000-8000-000000000001","name":"synthetic-private-label", "protocol":"vless", "uri":uri
        }],"subscriptions":[]}).to_string().into_bytes());
    }
    originals.extend([
        b"{broken JSON, spacing retained\n".to_vec(),
        b"{\"version\":3, \"version\":0, \"unknown\": [1,2]}\n".to_vec(),
        vec![0xff, 0, 0xfe],
        vec![b'x'; 5 * 1024 * 1024],
    ]);
    for original in originals {
        fs::write(&source, &original).unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
        let output = preservation_command(&base, input.as_bytes());
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(fs::read(&destination).unwrap(), original);
        assert_eq!(fs::read(&source).unwrap(), original);
        fs::remove_file(&destination).unwrap();
    }
    let original = b"synthetic-source-sentinel";
    fs::write(&source, original).unwrap();
    let refused = || {
        let output = preservation_command(&base, input.as_bytes());
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(output.stderr.len() < 256);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("synthetic-source"));
        assert!(
            !String::from_utf8_lossy(&output.stderr).contains(&base.to_string_lossy().to_string())
        );
        assert!(!destination.exists());
    };
    for pending in [
        "restore-decision.intent",
        "restore-finalization.pending",
        "restore-decision.terminal",
    ] {
        fs::write(state.join(pending), b"unresolved-sentinel").unwrap();
        refused();
        assert_eq!(
            fs::read(state.join(pending)).unwrap(),
            b"unresolved-sentinel"
        );
        fs::remove_file(state.join(pending)).unwrap();
    }
    for phase in ["cutoverPreparing", "rollbackPreparing", "unknown"] {
        fs::write(
            &marker,
            format!("{{\"schemaVersion\":1,\"generation\":7,\"phase\":\"{phase}\"}}"),
        )
        .unwrap();
        refused();
    }
    fs::write(&marker, original_marker).unwrap();
    let uid = fs::metadata(&base).unwrap().uid();
    let cutover = CutoverPaths::below(&base, &base.join("state"), uid);
    let lock = MigrationLock::acquire(&cutover, uid).unwrap();
    refused();
    drop(lock);
    fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
    refused();
    assert_eq!(fs::metadata(&source).unwrap().mode() & 0o7777, 0o644);
    fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
    let held = config.join("held.json");
    fs::rename(&source, &held).unwrap();
    symlink(&held, &source).unwrap();
    refused();
    fs::remove_file(&source).unwrap();
    fs::rename(&held, &source).unwrap();
    fs::hard_link(&source, &held).unwrap();
    refused();
    fs::remove_file(&held).unwrap();
    let moved = config.with_extension("held");
    fs::rename(&config, &moved).unwrap();
    symlink(&moved, &config).unwrap();
    refused();
    fs::remove_file(&config).unwrap();
    fs::rename(&moved, &config).unwrap();
    fs::write(&source, vec![b'x'; 5 * 1024 * 1024 + 1]).unwrap();
    refused();
    assert_eq!(fs::metadata(&source).unwrap().len(), 5 * 1024 * 1024 + 1);
    fs::write(&source, original).unwrap();
    assert!(
        preservation_command(&base, input.as_bytes())
            .status
            .success()
    );
    assert_eq!(fs::read(&destination).unwrap(), original);
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_eq!(fs::read(&marker).unwrap(), original_marker);
    assert_eq!(fs::read(&desired).unwrap(), b"synthetic-control-sentinel");
    assert!(!omavless_runtime::RuntimePaths::below(&base).socket.exists());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn store_preserve_original_cli_rejects_unconfirmed_shapes_before_file_effects() {
    let base = test_temp::directory_under(&test_temp::home_parent().unwrap(), "preserve").unwrap();
    prepare_isolated_daemon_environment(&base);
    for input in [
        b"[]".to_vec(), b"[\"/private-path\",true]".to_vec(),
        b"{\"destination\":\"/private-path\",\"confirmUnencrypted\":false}".to_vec(),
        b"{\"destination\":\"/private-path\",\"confirmUnencrypted\":true,\"source\":\"private-token\"}".to_vec(),
        b"{\"destination\":\"/private-path\",\"confirmUnencrypted\":true,\"confirmUnencrypted\":false}".to_vec(),
        b"{\"destination\":\"/first\",\"destination\":\"/second\",\"confirmUnencrypted\":true}".to_vec(),
        b"{\"destination\":\"relative\",\"confirmUnencrypted\":true}".to_vec(),
        b"{\"destination\":\"/private-path\",\"confirmUnencrypted\":\"true\"}".to_vec(),
        vec![b' '; omavless_runtime::store_preservation::MAX_INPUT_BYTES + 1],
        vec![0xff],
    ] {
        let output = preservation_command(&base, &input);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        for private in ["/private-path", "private-token", "/first", "/second"] { assert!(!error.contains(private)); }
        assert_eq!(fs::read_dir(&base).unwrap().count(), 3, "input rejected before lock/source/destination");
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn store_preserve_original_cli_broken_output_keeps_copy_and_reports_unknown() {
    let base = test_temp::directory_under(&test_temp::home_parent().unwrap(), "preserve").unwrap();
    prepare_isolated_daemon_environment(&base);
    let config = base.join("home/.config/omavless");
    fs::create_dir_all(&config).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o700)).unwrap();
    let source = config.join("profiles.json");
    fs::write(&source, b"synthetic exact bytes").unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
    let destination = base.join("original.json");
    let (read, write) = nix::unistd::pipe().unwrap();
    drop(read);
    let mut child = isolated_command(&base)
        .arg("store-preserve-original")
        .stdin(Stdio::piped())
        .stdout(Stdio::from(write))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            serde_json::json!({
                "destination":destination,"confirmUnencrypted":true
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(73));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("outcome is unknown")
    );
    assert_eq!(fs::read(&destination).unwrap(), b"synthetic exact bytes");
    assert_eq!(fs::read(&source).unwrap(), b"synthetic exact bytes");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn store_preserve_original_cli_refuses_terminal_before_reading_or_file_effects() {
    let base = file_base();
    prepare_isolated_daemon_environment(&base);
    let isolated = isolated_command(&base);
    let output = Command::new("python3")
        .args([
            "-I",
            "-B",
            "-c",
            r#"
import os, pty, subprocess, sys
master, slave = pty.openpty()
try:
    result = subprocess.run([sys.argv[1], 'store-preserve-original'],
                            stdin=slave, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=2)
    assert result.returncode == 2
    assert result.stdout == b''
    assert b'non-terminal stdin' in result.stderr
finally:
    os.close(master)
    os.close(slave)
"#,
        ])
        .arg(env!("CARGO_BIN_EXE_omavless"))
        .envs(isolated.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "PTY control failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read_dir(&base).unwrap().count(), 3);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn store_compatibility_cli_is_bounded_read_only_and_requires_no_external_tools() {
    use omavless_runtime::cutover::{CutoverPaths, MigrationLock};
    use std::os::unix::fs::{MetadataExt, symlink};
    let base = file_base();
    prepare_isolated_daemon_environment(&base);
    let directory = base.join("home/.config/omavless");
    fs::create_dir_all(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let path = directory.join("profiles.json");
    let uid = fs::metadata(&base).unwrap().uid();
    let cutover = CutoverPaths::below(&base, &base.join("state"), uid);
    let run = || {
        let output = isolated_command(&base)
            .arg("store-compatibility")
            .env("PATH", base.join("no-external-tools"))
            .output()
            .unwrap();
        assert!(output.status.success(), "compatibility CLI failed");
        assert!(output.stderr.is_empty());
        assert!(output.stdout.len() < 512);
        for private in [
            "private-token",
            "private-label",
            "vless://",
            "11111111",
            "example.invalid",
        ] {
            assert!(!String::from_utf8_lossy(&output.stdout).contains(private));
        }
        assert!(!cutover.ownership_marker.exists());
        assert!(!omavless_runtime::RuntimePaths::below(&base).socket.exists());
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(run()["code"], "store_unavailable");
    assert!(!path.exists());
    let valid = br#"{"version":3,"profiles":[],"subscriptions":[]}"#;
    fs::write(&path, valid).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let report = run();
    assert_eq!(report["schemaVersion"], 1);
    assert_eq!(report["compatible"], true);
    assert_eq!(report["code"], "compatible");
    assert!(fs::read(&path).unwrap() == valid);
    let corpus: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/parity_cases/vless-canonical-v1.json"
    ))
    .unwrap();
    for case_id in [
        "xhttp-unknown",
        "xhttp-stream-one-download",
        "download-mode-mismatch",
        "recursive-extra",
    ] {
        let case = corpus.iter().find(|case| case["id"] == case_id).unwrap();
        let store = serde_json::json!({"version":3,"profiles":[{
            "id":"00000000-0000-4000-8000-000000000001",
            "name":"private-label","protocol":"vless","uri":case["uri"]
        }],"subscriptions":[]})
        .to_string();
        fs::write(&path, store.as_bytes()).unwrap();
        assert_eq!(run()["code"], "store_requires_repair");
        assert!(fs::read(&path).unwrap() == store.as_bytes());
    }
    for invalid in [
        b"private-token".to_vec(),
        vec![0xff],
        vec![b'x'; 5 * 1024 * 1024 + 1],
    ] {
        fs::write(&path, &invalid).unwrap();
        let report = run();
        assert_eq!(report["compatible"], false);
        assert_eq!(report["code"], "store_requires_repair");
        assert_eq!(report["recovery"], "legacy_repair_or_export");
        assert!(fs::read(&path).unwrap() == invalid);
    }
    fs::write(&path, valid).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(run()["code"], "store_unavailable");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o644
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let saved = directory.join("saved-store.json");
    fs::rename(&path, &saved).unwrap();
    symlink(&saved, &path).unwrap();
    assert_eq!(run()["code"], "store_unavailable");
    fs::remove_file(&path).unwrap();
    fs::rename(&saved, &path).unwrap();
    let lock = MigrationLock::acquire(&cutover, uid).unwrap();
    let busy = command(&base, "store-compatibility");
    assert!(!busy.status.success());
    assert!(busy.stdout.is_empty());
    drop(lock);
    assert_eq!(run()["compatible"], true);
    let invalid = isolated_command(&base)
        .args(["store-compatibility", "private-token"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("private-token"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn explicit_profile_reads_cli_keep_sensitive_success_off_stderr() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    for editor in [false, true] {
        let base = runtime_base();
        prepare_isolated_daemon_environment(&base);
        let paths = omavless_runtime::RuntimePaths::below(&base);
        fs::create_dir(&paths.directory).unwrap();
        fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
        let listener = UnixListener::bind(&paths.socket).unwrap();
        fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            assert_eq!(
                request["method"],
                if editor {
                    "profiles.edit_input"
                } else {
                    "profiles.export"
                }
            );
            assert_eq!(
                request["params"].as_object().unwrap().len(),
                if editor { 1 } else { 2 }
            );
            if !editor {
                assert_eq!(request["params"]["purpose"], "file");
            }
            let response = success_response(request["id"].as_str().unwrap(), 7,
            if editor { serde_json::json!({"name":"Synthetic","input":"trojan://synthetic-token@203.0.113.1:443"}) }
            else { serde_json::json!({"format":"uri","content":"trojan://synthetic-token@203.0.113.1:443"}) }).unwrap();
            write_unary_frame(
                &mut stream,
                &encode_response(&response).unwrap(),
                FrameKind::Response,
            )
            .unwrap();
        });
        let argv = if editor {
            vec![
                "profile",
                "edit-input",
                "00000000-0000-4000-8000-000000000001",
            ]
        } else {
            vec![
                "profile",
                "export",
                "00000000-0000-4000-8000-000000000001",
                "file",
            ]
        };
        let output = isolated_command(&base).args(&argv).output().unwrap();
        worker.join().unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["revision"], 7);
        assert!(
            response["result"][if editor { "input" } else { "content" }]
                == "trojan://synthetic-token@203.0.113.1:443"
        );
        let mut invalid = argv;
        invalid[2] = "private-token";
        let rejected = isolated_command(&base).args(invalid).output().unwrap();
        assert!(!rejected.status.success());
        assert!(!String::from_utf8_lossy(&rejected.stderr).contains("private-token"));
        assert!(rejected.stdout.is_empty());
        fs::remove_dir_all(base).unwrap();
    }
}

#[test]
fn subscription_usage_cli_is_one_fixed_private_read_with_no_url_or_extra_arguments() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let id = "11111111-1111-4111-8111-111111111111";
    for args in [
        vec!["subscription", "usage"],
        vec!["subscription", "usage", id, "private-token"],
        vec![
            "subscription",
            "usage",
            "https://provider.invalid/private-token",
        ],
    ] {
        let output = isolated_command(&base).args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-token"));
        assert!(!paths.socket.exists());
    }
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let worker = thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline, "no fixed CLI request");
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => panic!("fixture listener unavailable"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request =
            decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap()).unwrap();
        assert_eq!(request["method"], "subscriptions.usage");
        assert_eq!(request["params"], serde_json::json!({"subscriptionId":id}));
        let result = serde_json::json!({"schemaVersion":1,"scope":"private_provider_reported_usage",
            "instanceId":"fixture-instance","availability":"reported",
            "usage":{"uploadBytes":"18446744073709551615","downloadBytes":"2","totalBytes":"0","expiryUnixSeconds":null}});
        let response = success_response(request["id"].as_str().unwrap(), 7, result).unwrap();
        write_unary_frame(
            &mut stream,
            &encode_response(&response).unwrap(),
            FrameKind::Response,
        )
        .unwrap();
    });
    let output = isolated_command(&base)
        .args(["subscription", "usage", id])
        .output()
        .unwrap();
    worker.join().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        response["result"]["usage"]["uploadBytes"],
        "18446744073709551615"
    );
    assert_eq!(response["revision"], 7);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("provider.invalid"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn import_preview_cli_sends_only_fixed_private_request_and_prints_response() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request =
            decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap()).unwrap();
        assert_eq!(request["method"], "imports.classify");
        assert_eq!(request["params"].as_object().unwrap().len(), 1);
        assert!(request["params"]["input"] == "https://example.invalid/synthetic-token\n");
        let response = success_response(
            request["id"].as_str().unwrap(),
            7,
            serde_json::json!({"version": 1, "kind": "subscription",
                "suggestedName": "Subscription", "duplicate": true}),
        )
        .unwrap();
        write_unary_frame(
            &mut stream,
            &encode_response(&response).unwrap(),
            FrameKind::Response,
        )
        .unwrap();
    });
    let mut child = isolated_command(&base)
        .args(["import", "preview"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"https://example.invalid/synthetic-token\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    worker.join().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["revision"], 7);
    assert_eq!(response["result"]["duplicate"], true);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-token"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn bundle_confirmation_cli_reads_bound_multiline_input_without_argv_payload() {
    use omavless_control_protocol::{
        FrameKind, decode_request, encode_response, read_unary_frame, success_response,
        write_unary_frame,
    };
    use std::os::unix::net::UnixListener;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let paths = omavless_runtime::RuntimePaths::below(&base);
    fs::create_dir(&paths.directory).unwrap();
    fs::set_permissions(&paths.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(&paths.socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).unwrap();
    let links =
        "trojan://synthetic-token@203.0.113.1:443#One\ntrojan://second-token@203.0.113.2:443#Two\n";
    let worker = thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("synthetic socket failed: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request =
            decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap()).unwrap();
        assert_eq!(request["method"], "plugin.action");
        assert_eq!(
            request["params"],
            serde_json::json!({"action":"profile-bundle-import",
            "instanceId":"instance", "expectedRevision":7, "operationId":"bundle",
            "previewFingerprint":"a".repeat(64), "input":links})
        );
        let response = success_response(
            request["id"].as_str().unwrap(),
            8,
            serde_json::json!({"schemaVersion":1,"instanceId":"instance","operationId":"bundle",
                "action":"profile-bundle-import","applied":true}),
        )
        .unwrap();
        write_unary_frame(
            &mut stream,
            &encode_response(&response).unwrap(),
            FrameKind::Response,
        )
        .unwrap();
    });
    let mut child = isolated_command(&base)
        .args(["plugin", "profile-bundle-import", "instance", "7", "bundle"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{}\n{links}", "a".repeat(64)).as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    worker.join().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["revision"],
        8
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-token"));
    let invalid = isolated_command(&base)
        .args([
            "plugin",
            "profile-bundle-import",
            "instance",
            "7",
            "bundle",
            "synthetic-payload",
        ])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("synthetic-payload"));
    fs::remove_dir_all(base).unwrap();
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl ChildGuard {
    fn terminate(mut self) {
        let status = Command::new("kill")
            .arg("-TERM")
            .arg(self.0.id().to_string())
            .status()
            .unwrap();
        assert!(status.success());
        assert!(self.0.wait().unwrap().success());
    }
}

fn runtime_base() -> PathBuf {
    // Actual CLI fixtures bind omavless/control.sock below this root. Do not
    // inherit an arbitrarily long TMPDIR for a kernel Unix address.
    test_temp::directory_under(&test_temp::home_parent().unwrap(), "cli").unwrap()
}

// Preserve the original TMP policy for refusal/private-file controls that do
// not bind a pathname socket. Only actual IPC fixtures use runtime_base above.
fn file_base() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    let path =
        std::env::temp_dir().join(format!("ovr-cli-{}-{nonce}-{sequence}", std::process::id()));
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700).create(&path).unwrap();
    path
}

fn command(base: &Path, action: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_omavless"))
        .arg(action)
        .env("XDG_RUNTIME_DIR", base)
        .env("XDG_STATE_HOME", base.join("state"))
        .env("XDG_CONFIG_HOME", base.join("xdg-config"))
        .env("HOME", base.join("home"))
        .env("OMAVLESS_HOME", base.join("home"))
        .output()
        .unwrap()
}

fn isolated_command(base: &Path) -> Command {
    isolated_binary(base, env!("CARGO_BIN_EXE_omavless"))
}

fn isolated_binary(base: &Path, binary: &str) -> Command {
    let mut command = Command::new(binary);
    command
        .env("XDG_RUNTIME_DIR", base)
        .env("XDG_STATE_HOME", base.join("state"))
        .env("XDG_CONFIG_HOME", base.join("xdg-config"))
        .env("HOME", base.join("home"))
        .env("OMAVLESS_HOME", base.join("home"));
    command
}

fn prepare_isolated_daemon_environment(base: &Path) {
    for path in [
        base.join("state"),
        base.join("xdg-config"),
        base.join("home"),
    ] {
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[test]
fn help_exposes_only_fixed_semantic_commands() {
    let output = Command::new(env!("CARGO_BIN_EXE_omavless"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let help = String::from_utf8(output.stdout).unwrap();
    for command in [
        "connect PROFILE_ID [rule|global|direct]",
        "disconnect",
        "mode rule|global|direct",
        "profile list",
        "profile rename PROFILE_ID",
        "profile favorite PROFILE_ID on|off",
        "profile delete PROFILE_ID",
        "profile import",
        "profile replace PROFILE_ID",
        "profile export PROFILE_ID qr|file",
        "profile edit-input PROFILE_ID",
        "store-compatibility",
        "store-preserve-original",
        "subscription list",
        "subscription edit-input SUBSCRIPTION_ID",
        "subscription usage SUBSCRIPTION_ID",
        "subscription add",
        "subscription update SUBSCRIPTION_ID",
        "subscription delete SUBSCRIPTION_ID",
        "subscription refresh SUBSCRIPTION_ID",
        "subscription refresh-selected INSTANCE_ID OPERATION_ID SUBSCRIPTION_ID REVISION",
        "import preview",
        "restore abort --confirm-rollback",
    ] {
        assert!(help.contains(command));
    }
    assert!(!help.contains("METHOD"));
    // One fixed local-file schema is not a generic method/JSON RPC entry.
    assert_eq!(
        help.lines()
            .filter(|line| line.contains("JSON"))
            .collect::<Vec<_>>(),
        [
            "    stdin JSON object: destination (absolute new private file), confirmUnencrypted: true"
        ]
    );
}

#[test]
fn raw_and_extra_commands_fail_before_socket_without_echoing_arguments() {
    let base = file_base();
    prepare_isolated_daemon_environment(&base);
    let private = "private.example/password";
    for arguments in [
        vec!["request", private],
        vec!["connect", private, "rule", "extra"],
        vec!["mode", private],
        vec!["import", "preview", private],
        vec!["profile", "import", private],
    ] {
        let output = isolated_command(&base).args(arguments).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains("semantic command"));
        assert!(!error.contains("private.example"));
        assert!(!error.contains("password"));
    }
    assert!(!base.join("omavless/control.sock").exists());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn rename_stdin_is_bounded_and_never_echoed() {
    let base = file_base();
    prepare_isolated_daemon_environment(&base);
    let profile = "00000000-0000-4000-8000-000000000001";
    let private = "private.example/password".repeat(20);
    let mut child = isolated_command(&base)
        .args(["profile", "rename", profile])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let write_result = child.stdin.take().unwrap().write_all(private.as_bytes());
    assert!(
        write_result.is_ok()
            || write_result
                .as_ref()
                .is_err_and(|error| error.kind() == std::io::ErrorKind::BrokenPipe)
    );
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("input is too large"));
    assert!(!error.contains("private.example"));
    assert!(!error.contains("password"));
    assert!(!base.join("omavless/control.sock").exists());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn import_preview_stdin_rejects_oversize_invalid_utf8_and_empty_without_echo() {
    let base = file_base();
    prepare_isolated_daemon_environment(&base);
    for input in [
        vec![b'x'; omavless_runtime::import_read_protocol::MAX_IMPORT_STDIN_BYTES + 1],
        b"synthetic-password\xff".to_vec(),
        b" \n".to_vec(),
    ] {
        let mut child = isolated_command(&base)
            .args(["import", "preview"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let written = child.stdin.take().unwrap().write_all(&input);
        assert!(
            written.is_ok() || written.is_err_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe)
        );
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("synthetic-password"));
    }
    assert!(!base.join("omavless/control.sock").exists());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn subscription_stdin_is_bounded_and_never_echoed() {
    let base = file_base();
    prepare_isolated_daemon_environment(&base);
    let private = format!(
        "Private source\nhttps://private.example/{}",
        "password".repeat(MAX_SUBSCRIPTION_STDIN_BYTES)
    );
    let mut child = isolated_command(&base)
        .args(["subscription", "add"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let write_result = child.stdin.take().unwrap().write_all(private.as_bytes());
    assert!(
        write_result.is_ok()
            || write_result
                .as_ref()
                .is_err_and(|error| error.kind() == std::io::ErrorKind::BrokenPipe)
    );
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("input is too large"));
    assert!(!error.contains("private.example"));
    assert!(!error.contains("password"));
    assert!(!base.join("omavless/control.sock").exists());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn preflight_reads_desired_state_without_disclosing_profile_id() {
    let base = file_base();
    let state_root = base.join("state");
    fs::create_dir(&state_root).unwrap();
    fs::set_permissions(&state_root, fs::Permissions::from_mode(0o700)).unwrap();
    let state_dir = state_root.join("omavless");
    fs::create_dir(&state_dir).unwrap();
    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).unwrap();
    let desired = state_dir.join("desired.json");
    fs::write(
        &desired,
        r#"{"schemaVersion":1,"generation":7,"connected":true,"profileId":"private-profile-id","mode":"global"}"#,
    )
    .unwrap();
    fs::set_permissions(&desired, fs::Permissions::from_mode(0o600)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_omavless"))
        .arg("preflight")
        .env("XDG_STATE_HOME", &state_root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let rendered = String::from_utf8(output.stdout).unwrap();
    let payload: Value = serde_json::from_str(&rendered).unwrap();
    assert_eq!(payload["generation"], 7);
    assert_eq!(payload["connected"], true);
    assert_eq!(payload["profilePresent"], true);
    assert_eq!(payload["mode"], "global");
    assert!(!rendered.contains("private-profile-id"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn store_preflight_validates_private_config_but_returns_only_safe_facts() {
    let base = file_base();
    let home = base.join("home");
    let config = home.join(".config/omavless");
    fs::create_dir_all(&config).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o700)).unwrap();
    let id = "00000000-0000-0000-0000-000000000001";
    let store = format!(
        r#"{{"version":3,"activeId":"","lastId":"{id}","profiles":[{{"id":"{id}","name":"Synthetic","uri":"vless://11111111-1111-4111-8111-111111111111@203.0.113.1:443?security=none&type=tcp","protocol":"vless"}}],"subscriptions":[],"routingPreset":"","customRules":[],"rulesUpdatedAt":0,"startupConfigured":true,"startup":{{"enabled":false,"target":"last","profileId":"","mode":"rule"}},"onboardingComplete":true}}"#
    );
    fs::write(config.join("profiles.json"), &store).unwrap();
    fs::write(
        config.join("route-template.yaml"),
        "proxies:\n{{OMAVLESS_PROXY}}\nrules:\n  - MATCH,DIRECT\n",
    )
    .unwrap();
    for path in [
        config.join("profiles.json"),
        config.join("route-template.yaml"),
    ] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_omavless"))
        .arg("store-preflight")
        .env("OMAVLESS_HOME", &home)
        .env("XDG_RUNTIME_DIR", &base)
        .output()
        .unwrap();
    assert!(output.status.success());
    let rendered = String::from_utf8(output.stdout).unwrap();
    let payload: Value = serde_json::from_str(&rendered).unwrap();
    assert_eq!(payload["profileCount"], 1);
    assert_eq!(payload["protocolCounts"]["vless"], 1);
    assert_eq!(payload["configReady"], true);
    for private in [id, "11111111", "203.0.113.1", "Synthetic"] {
        assert!(!rendered.contains(private));
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn daemon_and_semantic_cli_use_one_private_runtime() {
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let child = Command::new(env!("CARGO_BIN_EXE_omavless"))
        .arg("daemon")
        .env("XDG_RUNTIME_DIR", &base)
        .env("XDG_STATE_HOME", base.join("state"))
        .env("XDG_CONFIG_HOME", base.join("xdg-config"))
        .env("HOME", base.join("home"))
        .env("OMAVLESS_HOME", base.join("home"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let guard = ChildGuard(child);
    let socket = base.join("omavless/control.sock");
    for _ in 0..100 {
        if socket.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(socket.exists());
    assert_eq!(
        fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
        0o600
    );

    for action in ["hello", "status", "capabilities"] {
        let output = command(&base, action);
        assert!(output.status.success());
        let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(payload["ok"], true);
        assert_eq!(payload["result"]["runtimeOwnership"], false);
        assert!(output.stderr.is_empty());
    }

    for arguments in [["profile", "list"], ["subscription", "list"]] {
        let output = isolated_command(&base).args(arguments).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(payload["error"]["code"], "unknown_method");
        assert!(output.stderr.starts_with(b"OmaVLESS runtime rejected"));
    }

    let second = command(&base, "daemon");
    assert_eq!(second.status.code(), Some(2));
    let error = String::from_utf8(second.stderr).unwrap();
    assert!(error.contains("already owns this session"));
    assert!(!error.contains(base.to_string_lossy().as_ref()));

    guard.terminate();
    assert!(!socket.exists());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn daemon_refuses_pending_login_without_consuming_intent_or_leaving_socket() {
    use std::io::Read;
    let base = runtime_base();
    prepare_isolated_daemon_environment(&base);
    let state = base.join("state/omavless");
    fs::create_dir(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    let desired = br#"{"schemaVersion":1,"generation":2,"connected":true,"profileId":"synthetic","mode":"global"}"#;
    let receipt = serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 1, "epochHash": "a".repeat(64),
        "ownershipGeneration": 1, "phase": "pending"
    }))
    .unwrap();
    for (path, bytes) in [
        (
            state.join("ownership.json"),
            br#"{"schemaVersion":1,"generation":1,"phase":"rust"}"#.as_slice(),
        ),
        (state.join("desired.json"), desired.as_slice()),
        (base.join("omavless-login.receipt"), receipt.as_slice()),
    ] {
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mut child = ChildGuard(
        isolated_command(&base)
            .arg("daemon")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "daemon must refuse boundedly"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(2));
    let mut error = String::new();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    assert!(error.contains("native owner is unavailable"));
    assert!(!error.contains(base.to_string_lossy().as_ref()));
    assert!(!error.contains("synthetic"));
    assert_eq!(fs::read(state.join("desired.json")).unwrap(), desired);
    assert_eq!(
        fs::read(base.join("omavless-login.receipt")).unwrap(),
        receipt
    );
    assert!(!base.join("omavless/control.sock").exists());
    drop(child);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn developer_terminal_pty_restores_original_mode_and_screen() {
    // Exercise the actual compiled CLI entry, not a synthetic terminal wrapper.
    // No Snapshot key is sent; the isolated runtime paths remain untouched.
    let mode = if !omavless_runtime::product_scope::developer_operations_enabled() {
        "none"
    } else if cfg!(all(feature = "tui", feature = "product-image-witness")) {
        "product"
    } else if cfg!(all(
        feature = "tui",
        feature = "developer-conditional-close"
    )) {
        "single"
    } else {
        "none"
    };
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/test-tui-developer-terminal.py");
    let mut child = ChildGuard(
        Command::new("python3")
            .arg("-B")
            .arg(script)
            .arg(env!("CARGO_BIN_EXE_omavless"))
            .arg(mode)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start owned public PTY controls"),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(150);
    loop {
        if let Some(status) = child.0.try_wait().expect("observe PTY controls") {
            assert!(
                status.success(),
                "production CLI terminal-return controls failed"
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "PTY controls deadline"
        );
        thread::sleep(Duration::from_millis(10));
    }
}
