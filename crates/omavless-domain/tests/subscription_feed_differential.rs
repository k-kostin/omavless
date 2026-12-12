// SPDX-License-Identifier: MIT

use omavless_domain::subscription_feed::{PrivateSubscriptionBody, decode_subscription_feed};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rust_report(corpus: &Value) -> Value {
    let cases = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| {
            let id = case["id"].as_str().unwrap();
            let body = case["body"].as_str().unwrap();
            let decoded = PrivateSubscriptionBody::from_bytes(body.as_bytes().to_vec())
                .and_then(decode_subscription_feed);
            match decoded {
                Ok(feed) => {
                    let counts = feed.counts();
                    json!({"id": id, "ok": true, "accepted": counts.accepted, "skipped": counts.skipped})
                }
                Err(error) => json!({"id": id, "ok": false, "code": error.code()}),
            }
        })
        .collect::<Vec<_>>();
    json!({"version": 1, "cases": cases})
}

fn python_report(corpus: &Value) -> Value {
    let mut child = Command::new("python3")
        .arg(root().join("tools/subscription_feed_parity.py"))
        .current_dir(root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(corpus).unwrap())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn assert_c2_retains_both_originals(case: &Value) {
    let body = case["body"].as_str().unwrap();
    let mut lines = body.lines();
    let first = lines.next().unwrap();
    let second = lines.next().unwrap();
    assert!(
        first != second,
        "fixture must have two distinct original URIs"
    );

    let with_duplicate = format!("{body}\n{first}");
    let feed = PrivateSubscriptionBody::from_bytes(with_duplicate.into_bytes())
        .and_then(decode_subscription_feed)
        .unwrap();
    let summary = feed.import_summary();
    assert_eq!(
        (summary.accepted, summary.duplicates, summary.skipped),
        (2, 1, 2)
    );
    let entries = feed.into_private_entries(String::new);
    assert_eq!(entries.len(), 2);
    assert!(
        entries[0].uri == first && entries[1].uri == second,
        "retained URIs must preserve query order and fragments"
    );
}

#[test]
fn feed_corpus_matches_legacy_except_for_approved_c2_original_retention() {
    const C2_CASE: &str = "raw-deduplicate-and-skip";

    let corpus: Value = serde_json::from_slice(
        &std::fs::read(root().join("tests/parity_cases/subscription-feed-v1.json")).unwrap(),
    )
    .unwrap();
    let inputs = corpus["cases"].as_array().unwrap();
    let mut expected_rust = python_report(&corpus);
    let expected_cases = expected_rust["cases"].as_array_mut().unwrap();

    assert_eq!(inputs.len(), 12);
    assert_eq!(expected_cases.len(), inputs.len());
    let mut ids = BTreeSet::new();
    for (input, expected) in inputs.iter().zip(expected_cases) {
        let id = input["id"].as_str().unwrap();
        assert!(ids.insert(id), "duplicate case id");
        assert_eq!(expected["id"], id);
        if id == C2_CASE {
            // Approved C2 keeps distinct original URIs for the same canonical profile.
            assert_eq!(
                *expected,
                json!({"id": C2_CASE, "ok": true, "accepted": 1, "skipped": 2})
            );
            *expected = json!({"id": C2_CASE, "ok": true, "accepted": 2, "skipped": 2});
            assert_c2_retains_both_originals(input);
        }
    }

    assert!(ids.contains(C2_CASE), "missing C2 case");
    assert_eq!(rust_report(&corpus), expected_rust);
}

#[test]
fn reports_never_contain_private_feed_material() {
    let corpus = json!({
        "version": 1,
        "cases": [{
            "id": "privacy",
            "body": "vless://private-secret@private-provider.invalid:443"
        }],
    });
    for report in [rust_report(&corpus), python_report(&corpus)] {
        let public = report.to_string();
        for marker in ["private-secret", "private-provider", "vless://"] {
            assert!(!public.contains(marker));
        }
    }
}
