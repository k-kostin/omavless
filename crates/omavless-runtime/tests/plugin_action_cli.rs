// SPDX-License-Identifier: MIT
use omavless_control_protocol::{
    FrameKind, decode_request, encode_response, read_unary_frame, success_response,
};
use serde_json::json;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};
use std::thread;

#[path = "../../../tests/support/temp.rs"]
mod test_temp;

fn socket_base(label: &str) -> std::path::PathBuf {
    test_temp::directory_under(&test_temp::home_parent().unwrap(), label).unwrap()
}

fn private_invoke(
    base: &std::path::Path,
    action: &str,
    input: &[u8],
    extra: &[&str],
) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_omavless"))
        .env("XDG_RUNTIME_DIR", base)
        .args(["plugin", action, "instance-1", "3", "operation-1"])
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // An invalid argv may exit without reading its input.
    let _ = child.stdin.take().unwrap().write_all(input);
    child.wait_with_output().unwrap()
}

#[test]
fn onboarding_cli_has_fixed_envelope_admission_and_unknown_outcome() {
    let base = socket_base("onboarding-cli");
    let directory = base.join("omavless");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = directory.join("control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let rejected = private_invoke(&base, "onboarding-complete", b"", &["private-token"]);
    assert_eq!(rejected.status.code(), Some(74));
    assert!(rejected.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&rejected.stderr).contains("private-token"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    listener.set_nonblocking(false).unwrap();
    let worker = thread::spawn(move || {
        for reply in [true, false] {
            let (mut stream, _) = listener.accept().unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            assert_eq!(request["method"], "plugin.action");
            assert_eq!(
                request["params"],
                json!({"action":"onboarding-complete","instanceId":"instance-1","expectedRevision":3,"operationId":"operation-1"})
            );
            if reply {
                let response = success_response(request["id"].as_str().unwrap(),4,json!({"schemaVersion":1,"instanceId":"instance-1","operationId":"operation-1","action":"onboarding-complete","applied":true})).unwrap();
                stream
                    .write_all(&encode_response(&response).unwrap())
                    .unwrap();
            }
        }
    });
    assert!(
        private_invoke(&base, "onboarding-complete", b"", &[])
            .status
            .success()
    );
    let unknown = private_invoke(&base, "onboarding-complete", b"", &[]);
    assert_eq!(unknown.status.code(), Some(73));
    assert!(unknown.stdout.is_empty());
    worker.join().unwrap();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn addressed_stop_cli_preserves_acknowledgement_and_unknown_outcome() {
    let base = socket_base("addressed-stop-cli");
    let directory = base.join("omavless");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = directory.join("control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let rejected = private_invoke(&base, "disconnect", b"", &["operation-1"]);
    assert_eq!(rejected.status.code(), Some(74));
    assert!(rejected.stdout.is_empty());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    listener.set_nonblocking(false).unwrap();
    let worker = thread::spawn(move || {
        for reply in [true, false] {
            let (mut stream, _) = listener.accept().unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            assert_eq!(request["method"], "plugin.action");
            assert_eq!(
                request["params"],
                json!({"instanceId":"instance-1","expectedRevision":3,
                "operationId":"operation-1","action":"disconnect","targetOperationId":"original-connect"})
            );
            if reply {
                let response = success_response(request["id"].as_str().unwrap(), 3,
                    json!({"schemaVersion":1,"instanceId":"instance-1","operationId":"operation-1",
                        "action":"disconnect","targetOperationId":"original-connect","accepted":true})).unwrap();
                stream
                    .write_all(&encode_response(&response).unwrap())
                    .unwrap();
            }
        }
    });
    let accepted = private_invoke(&base, "disconnect", b"", &["original-connect"]);
    let unknown = private_invoke(&base, "disconnect", b"", &["original-connect"]);
    worker.join().unwrap();
    fs::remove_dir_all(base).unwrap();
    assert_eq!(accepted.status.code(), Some(0));
    let accepted: serde_json::Value = serde_json::from_slice(&accepted.stdout).unwrap();
    assert_eq!(accepted["result"]["accepted"], true);
    assert!(accepted["result"].get("applied").is_none());
    assert_eq!(unknown.status.code(), Some(73));
    assert!(unknown.stdout.is_empty());
}

#[test]
fn routing_cli_local_rejection_is_not_submitted_and_private() {
    let base = socket_base("routing-admission");
    let directory = base.join("omavless");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = directory.join("control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    for (action, input) in [
        ("routing-preset", "unknown\non".into()),
        (
            "custom-rule-add",
            "domain\ndirect\nhttps://private.invalid/token".into(),
        ),
        ("custom-rule-delete", "private-token".into()),
        ("custom-rule-add", "x".repeat(1100)),
    ] {
        let output = private_invoke(&base, action, input.as_bytes(), &[]);
        assert_eq!(output.status.code(), Some(74));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "OmaVLESS action was not submitted; review the input before retrying\n"
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn private_subscription_cli_maps_fixed_actions_without_echo() {
    let base = socket_base("private-subscription-cli");
    let directory = base.join("omavless");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = directory.join("control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    let id = "10000000-0000-4000-8000-000000000001";
    let admission_probe = listener.try_clone().unwrap();
    let worker = thread::spawn(move || {
        for (action, extra) in [
            (
                "subscription-add",
                json!({"name":"Private source","url":"https://private.example/token"}),
            ),
            (
                "subscription-update",
                json!({"subscriptionId":id,"name":"Private source","url":"https://private.example/token"}),
            ),
            ("subscription-delete", json!({"subscriptionId":id})),
            ("subscription-refresh", json!({"subscriptionId":id})),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            let mut expected = json!({"action":action,"instanceId":"instance-1","operationId":"operation-1","expectedRevision":3});
            expected
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert_eq!(request["params"], expected);
            assert_eq!(request["method"], "plugin.action");
            if action == "subscription-refresh" {
                continue;
            }
            let response = success_response(request["id"].as_str().unwrap(), 4, json!({"schemaVersion":1,"instanceId":"instance-1","operationId":"operation-1","action":action,"applied":true})).unwrap();
            stream
                .write_all(&encode_response(&response).unwrap())
                .unwrap();
        }
    });
    for (action, input) in [
        (
            "subscription-add",
            "Private source\nhttps://private.example/token".into(),
        ),
        (
            "subscription-update",
            format!("{id}\nPrivate source\nhttps://private.example/token"),
        ),
        ("subscription-delete", id.to_owned()),
        ("subscription-refresh", id.to_owned()),
    ] {
        let output = private_invoke(&base, action, input.as_bytes(), &[]);
        assert_eq!(
            output.status.code(),
            Some(if action == "subscription-refresh" {
                73
            } else {
                0
            })
        );
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            for private in [id, "Private source", "private.example", "token"] {
                assert!(!text.contains(private));
            }
        }
    }
    worker.join().unwrap();
    admission_probe.set_nonblocking(true).unwrap();
    for (action, input, extra) in [
        (
            "subscription-add",
            b"Private source\nnot-url".to_vec(),
            vec![],
        ),
        ("subscription-update", vec![0xff], vec![]),
        (
            "subscription-update",
            format!("{id}\nPrivate source\nnot-url").into_bytes(),
            vec![],
        ),
        ("subscription-refresh", b"private-token".to_vec(), vec![]),
        ("subscription-delete", Vec::new(), vec![]),
        ("subscription-add", vec![b'x'; 9000], vec![]),
        (
            "subscription-delete",
            id.as_bytes().to_vec(),
            vec!["private-token"],
        ),
    ] {
        let output = private_invoke(&base, action, &input, &extra);
        assert_eq!(output.status.code(), Some(74));
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-token"));
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "OmaVLESS action was not submitted; review the input before retrying\n"
        );
        assert_eq!(
            admission_probe.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn private_replace_cli_maps_exact_stdin_and_lost_reply_without_echo() {
    let base = socket_base("private-replace-cli");
    let directory = base.join("omavless");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = directory.join("control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    let id = "00000000-0000-4000-8000-000000000001";
    let link = "trojan://synthetic-password@203.0.113.1:443\n";
    let admission_probe = listener.try_clone().unwrap();
    let worker = thread::spawn(move || {
        for lost in [false, true] {
            let (mut stream, _) = listener.accept().unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            assert_eq!(request["method"], "plugin.action");
            assert_eq!(
                request["params"],
                json!({"action":"profile-replace","instanceId":"instance-1","expectedRevision":3,"operationId":"operation-1","profileId":id,"name":"Private replacement label","input":link})
            );
            if lost {
                continue;
            }
            let response = success_response(request["id"].as_str().unwrap(), 4, json!({"schemaVersion":1,"instanceId":"instance-1","operationId":"operation-1","action":"profile-replace","applied":true})).unwrap();
            stream
                .write_all(&encode_response(&response).unwrap())
                .unwrap();
        }
    });
    let input = format!("{id}\nPrivate replacement label\n{link}");
    for code in [0, 73] {
        let output = private_invoke(&base, "profile-replace", input.as_bytes(), &[]);
        assert_eq!(output.status.code(), Some(code));
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            for private in [
                id,
                "Private replacement label",
                "synthetic-password",
                "203.0.113.1",
            ] {
                assert!(!text.contains(private));
            }
        }
    }
    worker.join().unwrap();
    admission_probe.set_nonblocking(true).unwrap();
    for (input, extra) in [
        (Vec::new(), vec![]),
        (vec![0xff], vec![]),
        (format!("{id}\nName").into_bytes(), vec![]),
        (
            format!("{id}\nName\nprivate-invalid-source").into_bytes(),
            vec![],
        ),
        (
            format!("{id}\nName\nhttps://private.example/subscription-token").into_bytes(),
            vec![],
        ),
        (
            format!("{id}\nName\n{}", "x".repeat(32769)).into_bytes(),
            vec![],
        ),
        (input.into_bytes(), vec!["private-token"]),
    ] {
        let output = private_invoke(&base, "profile-replace", &input, &extra);
        assert_eq!(output.status.code(), Some(74));
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-token"));
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "OmaVLESS action was not submitted; review the input before retrying\n"
        );
        assert_eq!(
            admission_probe.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn private_import_cli_preserves_input_and_rejects_invalid_requests_locally() {
    let base = socket_base("private-import-cli");
    let directory = base.join("omavless");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = directory.join("control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    let link = "trojan://synthetic-password@203.0.113.1:443\n";
    let input = format!("Private imported label\n{link}");
    let worker = thread::spawn(move || {
        for lost in [false, true] {
            let (mut stream, _) = listener.accept().unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            assert_eq!(request["method"], "plugin.action");
            assert_eq!(
                request["params"],
                json!({"action":"profile-import","instanceId":"instance-1","expectedRevision":3,"operationId":"operation-1","name":"Private imported label","input":link})
            );
            if lost {
                continue;
            }
            let response = success_response(request["id"].as_str().unwrap(), 4, json!({"schemaVersion":1,"instanceId":"instance-1","operationId":"operation-1","action":"profile-import","applied":true})).unwrap();
            stream
                .write_all(&encode_response(&response).unwrap())
                .unwrap();
        }
    });
    for code in [0, 73] {
        let output = private_invoke(&base, "profile-import", input.as_bytes(), &[]);
        assert_eq!(output.status.code(), Some(code));
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            for private in [
                "Private imported label",
                "synthetic-password",
                "203.0.113.1",
            ] {
                assert!(!text.contains(private));
            }
        }
    }
    worker.join().unwrap();
    for (input, extra) in [
        (Vec::new(), vec![]),
        (b"Private imported label".to_vec(), vec![]),
        (
            b"Name\nhttps://private.example/subscription-token".to_vec(),
            vec![],
        ),
        (vec![0xff], vec![]),
        (format!("Name\n{}", "x".repeat(32769)).into_bytes(), vec![]),
        (input.into_bytes(), vec!["private-token"]),
    ] {
        let output = private_invoke(&base, "profile-import", &input, &extra);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let text = String::from_utf8_lossy(&output.stderr);
        for private in [
            "Private imported label",
            "subscription-token",
            "private-token",
        ] {
            assert!(!text.contains(private));
        }
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn private_profile_cli_only_sends_validated_stdin_and_never_echoes_it() {
    let base = socket_base("private-action-cli");
    let directory = base.join("omavless");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = directory.join("control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    let id = "00000000-0000-4000-8000-000000000001";
    let worker = thread::spawn(move || {
        for (action, extra) in [
            ("profile-rename", json!({"name":"Private label"})),
            ("profile-favorite", json!({"enabled":true})),
            ("profile-delete", json!({})),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            let mut expected = json!({"action":action,"instanceId":"instance-1","expectedRevision":3,"operationId":"operation-1","profileId":id});
            expected
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert_eq!(request["method"], "plugin.action");
            assert_eq!(request["params"], expected);
            // A lost delete reply is unknown, never reported as safe failure.
            if action == "profile-delete" {
                continue;
            }
            let response = success_response(request["id"].as_str().unwrap(), 4, json!({"schemaVersion":1,"instanceId":"instance-1","operationId":"operation-1","action":action,"applied":true})).unwrap();
            stream
                .write_all(&encode_response(&response).unwrap())
                .unwrap();
        }
    });
    for (action, input) in [
        ("profile-rename", format!("{id}\nPrivate label\n")),
        ("profile-favorite", format!("{id}\non")),
        ("profile-delete", id.to_owned()),
    ] {
        let output = private_invoke(&base, action, input.as_bytes(), &[]);
        assert_eq!(
            output.status.code(),
            Some(if action == "profile-delete" { 73 } else { 0 })
        );
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains("Private label"));
            assert!(!text.contains(id));
        }
    }
    worker.join().unwrap();
    // No listener remains: these must fail locally with exit 2, not a transport
    // outcome. Invalid UTF-8, framing, oversize and private argv are rejected.
    for (action, input, extra) in [
        ("profile-rename", Vec::new(), vec![]),
        (
            "profile-rename",
            format!("{id}\n{}", "x".repeat(321)).into_bytes(),
            vec![],
        ),
        ("profile-rename", vec![0xff], vec![]),
        (
            "profile-rename",
            format!("{id}\nPrivate label\nextra").into_bytes(),
            vec![],
        ),
        (
            "profile-favorite",
            format!("{id}\ntrue").into_bytes(),
            vec![],
        ),
        (
            "profile-delete",
            format!("{id}\nextra").into_bytes(),
            vec![],
        ),
        (
            "profile-delete",
            id.as_bytes().to_vec(),
            vec!["Private label"],
        ),
    ] {
        let output = private_invoke(&base, action, &input, &extra);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains(id));
        assert!(!stderr.contains("Private label"));
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn fixed_plugin_cli_maps_actions_and_reports_lost_reply_as_unknown() {
    let base = socket_base("action-cli");
    let directory = base.join("omavless");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = directory.join("control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    let invoke = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_omavless"))
            .env("XDG_RUNTIME_DIR", &base)
            .args(extra)
            .output()
            .unwrap()
    };
    listener.set_nonblocking(true).unwrap();
    for (args, code, error) in [
        (
            vec![
                "plugin",
                "disconnect",
                "instance-1",
                "private-revision",
                "operation-1",
            ],
            2,
            "OmaVLESS semantic command argument is invalid\n",
        ),
        (
            vec![
                "plugin",
                "disconnect",
                "instance-1",
                "3",
                "operation-1",
                "original-connect",
                "private-surplus",
            ],
            74,
            "OmaVLESS action was not submitted; review the input before retrying\n",
        ),
    ] {
        let invalid = invoke(&args);
        assert_eq!(invalid.status.code(), Some(code));
        assert!(invalid.stdout.is_empty());
        assert_eq!(invalid.stderr, error.as_bytes());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    listener.set_nonblocking(false).unwrap();
    let worker = thread::spawn(move || {
        for (index, action) in ["disconnect", "mode", "connect", "disconnect"]
            .into_iter()
            .enumerate()
        {
            let (mut stream, _) = listener.accept().unwrap();
            let request =
                decode_request(&read_unary_frame(&mut stream, FrameKind::Request).unwrap())
                    .unwrap();
            assert_eq!(request["method"], "plugin.action");
            assert_eq!(request["params"]["action"], action);
            assert_eq!(request["params"]["instanceId"], "instance-1");
            assert_eq!(request["params"]["operationId"], "operation-1");
            assert_eq!(request["params"]["expectedRevision"], 3);
            assert!(request["params"].get("targetOperationId").is_none());
            if action == "connect" {
                assert_eq!(request["params"]["mode"], "rule");
            }
            // The fourth call intentionally loses the acknowledgement.
            if index == 3 {
                continue;
            }
            let response = success_response(request["id"].as_str().unwrap(), 4, json!({"schemaVersion":1,"instanceId":"instance-1","operationId":"operation-1","action":action,"applied":true})).unwrap();
            stream
                .write_all(&encode_response(&response).unwrap())
                .unwrap();
        }
    });
    for args in [
        vec!["plugin", "disconnect", "instance-1", "3", "operation-1"],
        vec!["plugin", "mode", "instance-1", "3", "operation-1", "global"],
        vec![
            "plugin",
            "connect",
            "instance-1",
            "3",
            "operation-1",
            "00000000-0000-4000-8000-000000000001",
            "rule",
        ],
    ] {
        assert!(invoke(&args).status.success());
    }
    let unknown = invoke(&["plugin", "disconnect", "instance-1", "3", "operation-1"]);
    assert_eq!(unknown.status.code(), Some(73));
    assert!(unknown.stdout.is_empty());
    assert!(
        !String::from_utf8(unknown.stderr)
            .unwrap()
            .contains("operation-1")
    );
    worker.join().unwrap();
    fs::remove_dir_all(base).unwrap();
}
