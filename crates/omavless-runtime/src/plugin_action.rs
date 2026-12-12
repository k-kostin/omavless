// SPDX-License-Identifier: MIT

//! Fixed frontend mutation bridge. Instance fencing is performed by dispatch
//! before passing the canonical request to the existing mutation coordinator.

use crate::mutation_protocol::{MutationProtocolError, exact_fields, parse_owner_request};
use serde_json::{Value, json};
use std::ffi::OsString;

#[cfg(all(test, feature = "tui"))]
#[path = "../../omavless-tui/tests/support/mod.rs"]
mod tui_test_support;

#[cfg(all(test, feature = "tui"))]
#[test]
fn tui_commands_conform_to_canonical_mutation_parser() {
    use omavless_tui::{
        actions::Kind,
        app::{Action, App},
        client::{Read, load},
        i18n::Locale,
        model::Mode,
    };
    use std::time::Instant;
    const PROFILE: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const SUBSCRIPTION: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    for (kind, method) in [
        (Kind::Connect, "connection.connect"),
        (Kind::Disconnect, "connection.disconnect"),
        (Kind::Mode, "routing.set_mode"),
        (Kind::RefreshSubscription, "subscriptions.refresh"),
    ] {
        let now = Instant::now();
        let mut app = App::new(Locale::En);
        app.actions_enabled = true;
        app.accept(
            load(&mut |r| {
                let mut v = tui_test_support::response(r);
                if r == Read::Capabilities {
                    v["result"]["methods"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!("plugin.action"));
                }
                if r == Read::Snapshot {
                    v["result"]["desired"]["profileId"] = json!(PROFILE);
                    v["result"]["profiles"][0]["id"] = json!(PROFILE);
                    v["result"]["profiles"][0]["subscriptionId"] = json!(SUBSCRIPTION);
                    v["result"]["profiles"][1]["subscriptionId"] = json!(SUBSCRIPTION);
                    v["result"]["subscriptions"][0]["id"] = json!(SUBSCRIPTION);
                }
                Ok(v)
            }),
            now,
        );
        app.selected = Some(PROFILE.into());
        app.prepare(kind, Some(Mode::Global), now);
        assert_eq!(
            app.confirm(now, "tui-synthetic-operation".into()),
            Action::Submit
        );
        let params = app.pending.as_ref().unwrap().params();
        let request = crate::make_request("tui-test", "plugin.action", params).unwrap();
        let parsed = parse(&request).unwrap_or_else(|_| panic!("TUI request rejected"));
        assert_eq!(parsed.canonical["method"], method);
        assert_eq!(parsed.instance, "fixture-runtime");
        assert_eq!(parsed.operation, "tui-synthetic-operation");
    }
}

pub(crate) struct Action {
    pub instance: String,
    pub operation: String,
    pub action: String,
    pub canonical: Value,
    pub target_operation: Option<String>,
}

#[cfg(all(test, feature = "tui"))]
#[test]
fn tui_private_import_uses_existing_canonical_classification_and_mutation_shapes() {
    use omavless_tui::private_import::Workspace;
    let now = std::time::Instant::now();
    for (preview, action, canonical) in [
        (
            json!({"version":1,"kind":"profile","profile":{"version":1,"protocol":"vless","suggestedName":"Synthetic","insecure":false,"experimental":false}}),
            "profile-import",
            "profiles.import",
        ),
        (
            json!({"version":1,"kind":"profile","profile":{"version":1,"protocol":"wireguard","transport":"udp","security":"wireguard","credentialHint":"••••","suggestedName":"Synthetic","insecure":false,"experimental":true}}),
            "profile-import",
            "profiles.import",
        ),
        (
            json!({"version":1,"kind":"profile","profile":{"version":1,"protocol":"amneziawg","transport":"udp","security":"wireguard","credentialHint":"••••","suggestedName":"Synthetic","insecure":false,"experimental":true}}),
            "profile-import",
            "profiles.import",
        ),
        (
            json!({"version":1,"kind":"subscription","suggestedName":"Synthetic","duplicate":false}),
            "subscription-add",
            "subscriptions.add",
        ),
        (
            json!({"version":1,"kind":"bundle","counts":{"accepted":1,"duplicates":0,"skipped":0},"previewFingerprint":"a".repeat(64)}),
            "profile-bundle-import",
            "profiles.importBundle",
        ),
    ] {
        let mut workspace = Workspace::new("fixture-runtime", 7, 1).unwrap();
        // Public .invalid fixtures only; parsing never contacts this host.
        let native = "[Interface]\nPrivateKey = BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=\nAddress = 10.8.0.2/32\n[Peer]\nPublicKey = CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 192.0.2.2:51820\n";
        let awg = native.replace("[Peer]", "Jc = 4\nJmin = 10\nJmax = 30\nS1 = 20\nS2 = 25\nH1 = 100\nH2 = 200\nH3 = 300\nH4 = 400\n[Peer]");
        let input = if preview["profile"]["protocol"] == "wireguard" {
            native
        } else if preview["profile"]["protocol"] == "amneziawg" {
            &awg
        } else if action == "subscription-add" {
            "https://fixture.invalid/feed"
        } else {
            "trojan://synthetic-not-a-real-key@fixture.invalid:443?security=tls#Synthetic"
        };
        assert!(workspace.append(input));
        let preview_request = workspace.classify(now).unwrap();
        let value =
            crate::make_request("preview", "imports.classify", preview_request.params()).unwrap();
        assert!(crate::import_read_protocol::parse_import_preview_request(&value).is_ok());
        workspace
            .accept(preview_request.settle(Ok(json!({"ok":true,"revision":7,"result":preview}))));
        let request = workspace.confirm("original-operation".into(), now).unwrap();
        let value = crate::make_request("save", "plugin.action", request.params()).unwrap();
        let parsed = parse(&value).expect("actual canonical parser must admit TUI shape");
        assert_eq!(parsed.action, action);
        assert_eq!(parsed.canonical["method"], canonical);
        assert_eq!(parsed.operation, "original-operation");
        assert_eq!(parsed.instance, "fixture-runtime");
    }
}

pub(crate) fn parse(request: &Value) -> Result<Action, MutationProtocolError> {
    use MutationProtocolError::InvalidArgument;
    omavless_control_protocol::validate_request(request)
        .map_err(|_| MutationProtocolError::InvalidRequest)?;
    if request["method"] != "plugin.action" {
        return Err(MutationProtocolError::UnknownMethod);
    }
    let params = request["params"].as_object().ok_or(InvalidArgument)?;
    let action = params
        .get("action")
        .and_then(Value::as_str)
        .ok_or(InvalidArgument)?;
    let fields: &[&str] = match action {
        "dns-configure" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "preset",
        ],
        "startup-configure" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "enabled",
            "target",
            "profileId",
            "mode",
        ],
        "connect" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "profileId",
            "mode",
        ],
        "disconnect" | "onboarding-complete" => {
            &["instanceId", "expectedRevision", "operationId", "action"]
        }
        "mode" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "mode",
        ],
        "profile-rename" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "profileId",
            "name",
        ],
        "profile-favorite" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "profileId",
            "enabled",
        ],
        "profile-delete" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "profileId",
        ],
        "profile-replace" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "profileId",
            "name",
            "input",
        ],
        "profile-import" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "name",
            "input",
        ],
        "profile-bundle-import" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "input",
            "previewFingerprint",
        ],
        "subscription-add" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "name",
            "url",
        ],
        "subscription-update" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "subscriptionId",
            "name",
            "url",
        ],
        "subscription-delete" | "subscription-refresh" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "subscriptionId",
        ],
        "routing-preset" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "preset",
            "keepMode",
        ],
        "custom-rule-add" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "kind",
            "routeAction",
            "value",
        ],
        "custom-rule-delete" => &[
            "instanceId",
            "expectedRevision",
            "operationId",
            "action",
            "ruleId",
        ],
        _ => return Err(InvalidArgument),
    };
    let target_operation = params
        .get("targetOperationId")
        .map(|value| {
            value
                .as_str()
                .filter(|target| {
                    action == "disconnect"
                        && !target.is_empty()
                        && target.len() <= omavless_control_protocol::MAX_ID_LENGTH
                        && target.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
                        && params.get("operationId").and_then(Value::as_str) != Some(*target)
                })
                .ok_or(InvalidArgument)
                .map(str::to_owned)
        })
        .transpose()?;
    let allowed = [fields, &["targetOperationId"]].concat();
    if !exact_fields(params, &allowed, fields) {
        return Err(InvalidArgument);
    }
    let instance = params["instanceId"]
        .as_str()
        .filter(|value| {
            !value.is_empty()
                && value.len() <= crate::long_operation_protocol::MAX_INSTANCE_ID_BYTES
                && value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
        })
        .ok_or(InvalidArgument)?;
    let mut canonical = request.clone();
    canonical["method"] = json!(match action {
        "connect" => "connection.connect",
        "disconnect" => "connection.disconnect",
        "onboarding-complete" => "onboarding.complete",
        "startup-configure" => "startup.configure",
        "dns-configure" => "dns.configure",
        "mode" => "routing.set_mode",
        "profile-rename" => "profiles.rename",
        "profile-favorite" => "profiles.favorite",
        "profile-delete" => "profiles.delete",
        "profile-replace" => "profiles.replace",
        "profile-import" => "profiles.import",
        "profile-bundle-import" => "profiles.importBundle",
        "subscription-add" => "subscriptions.add",
        "subscription-update" => "subscriptions.update",
        "subscription-delete" => "subscriptions.delete",
        "subscription-refresh" => "subscriptions.refresh",
        "routing-preset" => "routing.set_preset",
        "custom-rule-add" => "routing.custom_rules.add",
        "custom-rule-delete" => "routing.custom_rules.delete",
        _ => return Err(InvalidArgument),
    });
    let mapped = canonical["params"].as_object_mut().ok_or(InvalidArgument)?;
    mapped.remove("instanceId");
    mapped.remove("action");
    mapped.remove("targetOperationId");
    if action == "custom-rule-add" {
        let policy = mapped.remove("routeAction").ok_or(InvalidArgument)?;
        mapped.insert("action".into(), policy);
    }
    if action == "dns-configure" {
        crate::dns_protocol::parse(&canonical)?;
    } else if action == "startup-configure" {
        crate::startup_protocol::parse_startup_request(&canonical)?;
    } else if action == "onboarding-complete" {
        crate::onboarding_protocol::parse(&canonical)?;
    } else if action == "routing-preset" {
        crate::routing_preset::parse(&canonical)?;
    } else if action.starts_with("custom-rule-") {
        crate::custom_rule_protocol::parse(&canonical)?;
    } else if action == "subscription-refresh" {
        crate::subscription_refresh_protocol::parse_subscription_refresh_request(&canonical)?;
    } else if action.starts_with("subscription-") {
        crate::subscription_mutation_protocol::parse_subscription_mutation_request(&canonical)?;
    } else if action == "profile-bundle-import" {
        crate::profile_bundle_protocol::parse(&canonical)?;
    } else if action == "profile-import" {
        crate::profile_import_protocol::parse_profile_import_request(&canonical)?;
    } else if action.starts_with("profile-") {
        crate::profile_mutation_protocol::parse_profile_mutation_request(&canonical)?;
    } else {
        parse_owner_request(&canonical)?;
    }
    Ok(Action {
        instance: instance.to_owned(),
        operation: params["operationId"]
            .as_str()
            .ok_or(InvalidArgument)?
            .to_owned(),
        action: action.to_owned(),
        canonical,
        target_operation,
    })
}

/// Private profile input is bounded before socket connection. The extra byte
/// permits one terminal LF; record IDs have the canonical UUID length.
pub fn cli_input_limit(arguments: &[OsString]) -> Option<usize> {
    if arguments.len() != 5 || arguments[0] != "plugin" {
        return None;
    }
    match arguments[1].to_str()? {
        "startup-configure" => Some(64),
        "dns-configure" => Some(32),
        "profile-rename" => {
            Some(36 + 1 + crate::profile_mutation_protocol::MAX_PROFILE_NAME_INPUT_BYTES + 1)
        }
        "profile-favorite" => Some(36 + 1 + 3 + 1),
        "profile-delete" => Some(36 + 1),
        "profile-replace" => Some(36 + 1 + crate::semantic_cli::MAX_PROFILE_IMPORT_STDIN_BYTES),
        "profile-import" => Some(crate::semantic_cli::MAX_PROFILE_IMPORT_STDIN_BYTES),
        "profile-bundle-import" => Some(65 + crate::import_read_protocol::MAX_IMPORT_STDIN_BYTES),
        "subscription-add" => Some(crate::semantic_cli::MAX_SUBSCRIPTION_STDIN_BYTES),
        "subscription-update" => Some(37 + crate::semantic_cli::MAX_SUBSCRIPTION_STDIN_BYTES),
        "subscription-delete" | "subscription-refresh" => Some(37),
        "routing-preset" => Some(64 + 1 + 3 + 1),
        "custom-rule-add" => {
            Some(6 + 1 + 6 + 1 + omavless_domain::routing::MAX_CUSTOM_RULE_VALUE_BYTES)
        }
        "custom-rule-delete" => Some(37),
        _ => None,
    }
}

/// Parse only fixed actions, never generic JSON/method names. Profile inputs
/// travel through bounded stdin, not argv. Server fencing remains mandatory.
pub fn cli_params(
    arguments: &[OsString],
    private_stdin: Option<&str>,
) -> Result<Option<Value>, crate::semantic_cli::SemanticCliError> {
    use crate::semantic_cli::SemanticCliError::InvalidArgument;
    if arguments.first().is_none_or(|arg| arg != "plugin")
        || arguments.get(1).is_none_or(|arg| {
            ![
                "connect",
                "disconnect",
                "onboarding-complete",
                "startup-configure",
                "dns-configure",
                "mode",
                "profile-rename",
                "profile-favorite",
                "profile-delete",
                "profile-replace",
                "profile-import",
                "profile-bundle-import",
                "subscription-add",
                "subscription-update",
                "subscription-delete",
                "subscription-refresh",
                "routing-preset",
                "custom-rule-add",
                "custom-rule-delete",
            ]
            .iter()
            .any(|v| arg == v)
        })
    {
        return Ok(None);
    }
    let args: Vec<&str> = arguments
        .iter()
        .map(|arg| arg.to_str().ok_or(InvalidArgument))
        .collect::<Result<_, _>>()?;
    let (args, target_operation) = match args.as_slice() {
        ["plugin", "disconnect", _, _, _, target] => (&args[..5], Some(*target)),
        args => (args, None),
    };
    let (action, instance, revision, operation, profile, mode) = match args {
        [
            "plugin",
            "connect",
            instance,
            revision,
            operation,
            profile,
            mode,
        ] => (
            "connect",
            *instance,
            *revision,
            *operation,
            Some(*profile),
            Some(*mode),
        ),
        [
            "plugin",
            action @ ("disconnect" | "onboarding-complete"),
            instance,
            revision,
            operation,
        ] => (*action, *instance, *revision, *operation, None, None),
        ["plugin", "mode", instance, revision, operation, mode] => {
            ("mode", *instance, *revision, *operation, None, Some(*mode))
        }
        [
            "plugin",
            action @ ("profile-rename"
            | "profile-favorite"
            | "profile-delete"
            | "profile-import"
            | "profile-bundle-import"
            | "profile-replace"
            | "subscription-add"
            | "subscription-update"
            | "subscription-delete"
            | "subscription-refresh"
            | "routing-preset"
            | "custom-rule-add"
            | "custom-rule-delete"
            | "startup-configure"
            | "dns-configure"),
            instance,
            revision,
            operation,
        ] => (*action, *instance, *revision, *operation, None, None),
        _ => return Err(InvalidArgument),
    };
    if revision.is_empty() || !revision.bytes().all(|b| b.is_ascii_digit()) {
        return Err(InvalidArgument);
    }
    let revision = revision.parse::<u64>().map_err(|_| InvalidArgument)?;
    let mut params = json!({"action":action,"instanceId":instance,"expectedRevision":revision,"operationId":operation});
    if let Some(target) = target_operation {
        params["targetOperationId"] = json!(target);
    }
    if let Some(profile) = profile {
        params["profileId"] = json!(profile);
    }
    if let Some(mode) = mode {
        params["mode"] = json!(mode);
    }
    if action == "dns-configure" {
        let input = private_stdin.ok_or(crate::semantic_cli::SemanticCliError::MissingInput)?;
        if input.len() > 32 {
            return Err(crate::semantic_cli::SemanticCliError::InputTooLarge);
        }
        params["preset"] = json!(input.strip_suffix('\n').unwrap_or(input));
    } else if action == "startup-configure" {
        let input = private_stdin.ok_or(crate::semantic_cli::SemanticCliError::MissingInput)?;
        if input.len() > 64 {
            return Err(crate::semantic_cli::SemanticCliError::InputTooLarge);
        }
        let lines: Vec<_> = input
            .strip_suffix('\n')
            .unwrap_or(input)
            .split('\n')
            .collect();
        let [enabled, target, profile, mode] = lines.as_slice() else {
            return Err(InvalidArgument);
        };
        params["enabled"] = json!(match *enabled {
            "on" => true,
            "off" => false,
            _ => return Err(InvalidArgument),
        });
        params["target"] = json!(target);
        params["profileId"] = json!(profile);
        params["mode"] = json!(mode);
    } else if matches!(
        action,
        "routing-preset" | "custom-rule-add" | "custom-rule-delete"
    ) {
        let input = private_stdin.ok_or(crate::semantic_cli::SemanticCliError::MissingInput)?;
        if input.len() > cli_input_limit(arguments).ok_or(InvalidArgument)? {
            return Err(crate::semantic_cli::SemanticCliError::InputTooLarge);
        }
        let (args, value) = match action {
            "routing-preset" => {
                let (preset, keep) = input
                    .strip_suffix('\n')
                    .unwrap_or(input)
                    .split_once('\n')
                    .ok_or(InvalidArgument)?;
                let mut args = vec!["routing".into(), "preset".into(), OsString::from(preset)];
                match keep {
                    "on" => args.push("keep-mode".into()),
                    "off" => (),
                    _ => return Err(InvalidArgument),
                }
                (args, None)
            }
            "custom-rule-add" => {
                let (kind, rest) = input.split_once('\n').ok_or(InvalidArgument)?;
                let (policy, value) = rest.split_once('\n').ok_or(InvalidArgument)?;
                (
                    vec![
                        "routing".into(),
                        "rule-add".into(),
                        kind.into(),
                        policy.into(),
                    ],
                    Some(value),
                )
            }
            _ => (
                vec![
                    "routing".into(),
                    "rule-delete".into(),
                    input.strip_suffix('\n').unwrap_or(input).into(),
                ],
                None,
            ),
        };
        let (_, mut mapped) =
            crate::semantic_cli::parse_semantic_mutation(&args, value)?.into_parts();
        if action == "custom-rule-add" {
            let policy = mapped
                .as_object_mut()
                .ok_or(InvalidArgument)?
                .remove("action")
                .ok_or(InvalidArgument)?;
            mapped["routeAction"] = policy;
        }
        params
            .as_object_mut()
            .ok_or(InvalidArgument)?
            .extend(mapped.as_object().ok_or(InvalidArgument)?.clone());
    } else if action.starts_with("subscription-") {
        let input = private_stdin.ok_or(crate::semantic_cli::SemanticCliError::MissingInput)?;
        if input.len() > cli_input_limit(arguments).ok_or(InvalidArgument)? {
            return Err(crate::semantic_cli::SemanticCliError::InputTooLarge);
        }
        let command = action
            .strip_prefix("subscription-")
            .ok_or(InvalidArgument)?;
        let (id, body) = match command {
            "add" => (None, Some(input)),
            "update" => {
                let (id, body) = input.split_once('\n').ok_or(InvalidArgument)?;
                (Some(id), Some(body))
            }
            _ => (Some(input.strip_suffix('\n').unwrap_or(input)), None),
        };
        let mut canonical_args = vec![OsString::from("subscription"), OsString::from(command)];
        if let Some(id) = id {
            canonical_args.push(id.into());
        }
        let (_, mapped) =
            crate::semantic_cli::parse_semantic_mutation(&canonical_args, body)?.into_parts();
        params
            .as_object_mut()
            .ok_or(InvalidArgument)?
            .extend(mapped.as_object().ok_or(InvalidArgument)?.clone());
    } else if action == "profile-replace" {
        let input = private_stdin.ok_or(crate::semantic_cli::SemanticCliError::MissingInput)?;
        if input.len() > cli_input_limit(arguments).ok_or(InvalidArgument)? {
            return Err(crate::semantic_cli::SemanticCliError::InputTooLarge);
        }
        let (id, replacement) = input.split_once('\n').ok_or(InvalidArgument)?;
        let (_, replaced) = crate::semantic_cli::parse_semantic_profile_replace(
            &["profile".into(), "replace".into(), id.into()],
            Some(replacement),
        )?
        .into_parts();
        params
            .as_object_mut()
            .ok_or(InvalidArgument)?
            .extend(replaced.as_object().ok_or(InvalidArgument)?.clone());
    } else if action == "profile-bundle-import" {
        let input = private_stdin.ok_or(crate::semantic_cli::SemanticCliError::MissingInput)?;
        if input.len() > cli_input_limit(arguments).ok_or(InvalidArgument)? {
            return Err(crate::semantic_cli::SemanticCliError::InputTooLarge);
        }
        let (fingerprint, input) = input.split_once('\n').ok_or(InvalidArgument)?;
        params["previewFingerprint"] = json!(fingerprint);
        params["input"] = json!(input);
    } else if action == "profile-import" {
        let (_, imported) = crate::semantic_cli::parse_semantic_profile_import(
            &["profile".into(), "import".into()],
            private_stdin,
        )?
        .into_parts();
        params
            .as_object_mut()
            .ok_or(InvalidArgument)?
            .extend(imported.as_object().ok_or(InvalidArgument)?.clone());
    } else if action.starts_with("profile-") {
        let input = private_stdin.ok_or(crate::semantic_cli::SemanticCliError::MissingInput)?;
        if input.len() > cli_input_limit(arguments).ok_or(InvalidArgument)? {
            return Err(crate::semantic_cli::SemanticCliError::InputTooLarge);
        }
        let input = input.strip_suffix('\n').unwrap_or(input);
        if input.contains('\r') || input.contains('\0') {
            return Err(InvalidArgument);
        }
        let (id, value) = if action == "profile-delete" {
            (input, None)
        } else {
            let (id, value) = input.split_once('\n').ok_or(InvalidArgument)?;
            (id, Some(value))
        };
        if id.contains('\n') || value.is_some_and(|value| value.contains('\n')) {
            return Err(InvalidArgument);
        }
        params["profileId"] = json!(id);
        if action == "profile-rename" {
            params["name"] = json!(value.ok_or(InvalidArgument)?);
        } else if action == "profile-favorite" {
            params["enabled"] = json!(match value {
                Some("on") => true,
                Some("off") => false,
                _ => return Err(InvalidArgument),
            });
        }
    } else if private_stdin.is_some() {
        return Err(InvalidArgument);
    }
    let request =
        omavless_control_protocol::make_request("plugin-cli", "plugin.action", params.clone())
            .map_err(|_| InvalidArgument)?;
    parse(&request).map_err(|_| InvalidArgument)?;
    Ok(Some(params))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_cli_keeps_exact_input_on_stdin_and_requires_preview_binding() {
        let args: Vec<_> = [
            "plugin",
            "profile-bundle-import",
            "instance",
            "7",
            "operation",
        ]
        .map(OsString::from)
        .into();
        let link = "trojan://synthetic-password@203.0.113.1:443#One\ntrojan://second-password@203.0.113.2:443#Two\n";
        let input = format!("{}\n{link}", "a".repeat(64));
        let params = cli_params(&args, Some(&input)).unwrap().unwrap();
        assert_eq!(params["input"], link);
        assert_eq!(params["previewFingerprint"], "a".repeat(64));
        let parsed = parse(&request(params.clone())).unwrap();
        assert_eq!(parsed.canonical["method"], "profiles.importBundle");
        assert_eq!(cli_input_limit(&args), Some(65 + 32768));
        assert!(cli_params(&args, None).is_err());
        for invalid in [
            link.to_owned(),
            format!("bad\n{link}"),
            format!("{}\n", "a".repeat(64)),
            format!("{}\n{}", "a".repeat(64), "x".repeat(32769)),
        ] {
            assert!(cli_params(&args, Some(&invalid)).is_err());
        }
        for field in [
            "instanceId",
            "expectedRevision",
            "operationId",
            "previewFingerprint",
        ] {
            let mut invalid = params.clone();
            invalid.as_object_mut().unwrap().remove(field);
            assert!(parse(&request(invalid)).is_err());
        }
        let mut argv_payload = args;
        argv_payload.push(link.into());
        assert_eq!(cli_input_limit(&argv_payload), None);
        assert!(cli_params(&argv_payload, Some(&input)).is_err());
    }

    #[test]
    fn startup_plugin_bridge_reuses_exact_policy_validation_and_private_stdin() {
        let args: Vec<OsString> = ["plugin", "startup-configure", "instance", "7", "operation"]
            .into_iter()
            .map(OsString::from)
            .collect();
        assert_eq!(cli_input_limit(&args), Some(64));
        let record = "00000000-0000-4000-8000-000000000001";
        for input in [
            "off\nlast\n\nrule".to_owned(),
            format!("on\nprofile\n{record}\nglobal\n"),
        ] {
            let params = cli_params(&args, Some(&input)).unwrap().unwrap();
            let request = json!({"api":"omavless.control","version":1,"id":"test","method":"plugin.action","params":params});
            let parsed = parse(&request).unwrap();
            assert_eq!(parsed.canonical["method"], "startup.configure");
            assert_eq!(parsed.canonical["params"]["expectedRevision"], 7);
            assert_eq!(parsed.canonical["params"]["operationId"], "operation");
            crate::startup_protocol::parse_startup_request(&parsed.canonical).unwrap();
            let mut bad = request.clone();
            bad["params"]["command"] = json!("private-input");
            assert!(parse(&bad).is_err());
        }
        for input in [
            "",
            "on\nlast\n\ndirect",
            "true\nlast\n\nrule",
            "off\nlast\n\nrule\n\n",
            "off\nprofile\nprivate-input\nrule",
            "off\nlast\n\nrule\r",
            "https://private-input.invalid/key",
        ] {
            let error = cli_params(&args, Some(input)).unwrap_err();
            assert!(!format!("{error:?} {error}").contains("private-input"));
        }
        assert!(cli_params(&args, Some(&"x".repeat(65))).is_err());
        assert!(cli_params(&args, None).is_err());
        let mut extra = args.clone();
        extra.push("unexpected".into());
        assert!(cli_params(&extra, Some("off\nlast\n\nrule")).is_err());
    }
    fn request(params: Value) -> Value {
        // Invalid cases must reach the parser rather than the checked builder.
        json!({"api":"omavless.control","version":1,"id":"test","method":"plugin.action","params":params})
    }
    #[test]
    fn onboarding_cli_is_exact_fenced_and_has_no_private_input_or_setup_flags() {
        let args: Vec<_> = [
            "plugin",
            "onboarding-complete",
            "instance",
            "7",
            "operation",
        ]
        .map(OsString::from)
        .into();
        let params = cli_params(&args, None).unwrap().unwrap();
        assert_eq!(cli_input_limit(&args), None);
        assert_eq!(
            params,
            json!({"action":"onboarding-complete","instanceId":"instance","expectedRevision":7,"operationId":"operation"})
        );
        let mapped = parse(&request(params.clone())).unwrap();
        assert_eq!(mapped.canonical["method"], "onboarding.complete");
        assert_eq!(
            mapped.canonical["params"],
            json!({"expectedRevision":7,"operationId":"operation"})
        );
        for key in params.as_object().unwrap().keys() {
            let mut missing = params.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(parse(&request(missing)).is_err());
        }
        for (key, value) in [
            ("enabled", json!(true)),
            ("path", json!("private-token")),
            ("instanceId", json!("")),
            ("expectedRevision", json!(null)),
            ("expectedRevision", json!(-1)),
            ("operationId", json!("")),
        ] {
            let mut invalid = params.clone();
            invalid[key] = value;
            assert!(parse(&request(invalid)).is_err());
        }
        assert!(cli_params(&args, Some("private-token")).is_err());
        let mut extra = args.clone();
        extra.push("private-token".into());
        assert!(cli_params(&extra, None).is_err());
        let mut invalid = args.clone();
        invalid[3] = "+7".into();
        assert!(cli_params(&invalid, None).is_err());
        // Startup configuration has its own bounded stdin, not onboarding's
        // no-input shape. Daemon capability admission is checked separately.
        let mut startup = args;
        startup[1] = "startup-configure".into();
        assert!(cli_params(&startup, None).is_err());
    }
    #[test]
    fn routing_actions_reuse_canonical_parsers_and_disambiguate_policy_action() {
        for (action, input, method, expected) in [
            (
                "routing-preset",
                "china-cn-direct\non",
                "routing.set_preset",
                json!({"preset":"china-cn-direct","keepMode":true}),
            ),
            (
                "routing-preset",
                "iran-ir-direct\noff\n",
                "routing.set_preset",
                json!({"preset":"iran-ir-direct","keepMode":false}),
            ),
            (
                "custom-rule-add",
                "suffix\nproxy\nexample.invalid",
                "routing.custom_rules.add",
                json!({"kind":"suffix","action":"proxy","value":"example.invalid"}),
            ),
            (
                "custom-rule-delete",
                "00000000-0000-4000-8000-000000000001\n",
                "routing.custom_rules.delete",
                json!({"ruleId":"00000000-0000-4000-8000-000000000001"}),
            ),
        ] {
            let args: Vec<_> = ["plugin", action, "instance", "7", "operation"]
                .map(OsString::from)
                .into();
            let params = cli_params(&args, Some(input)).unwrap().unwrap();
            assert_eq!(params["action"], action);
            let canonical = parse(&request(params.clone())).unwrap().canonical;
            assert_eq!(canonical["method"], method);
            for (key, value) in expected.as_object().unwrap() {
                assert_eq!(canonical["params"][key], *value);
            }
            for key in params.as_object().unwrap().keys() {
                let mut changed = params.clone();
                changed.as_object_mut().unwrap().remove(key);
                assert!(parse(&request(changed)).is_err());
            }
            assert!(cli_params(&args, None).is_err());
            for invalid in [String::new(), "private-token".into(), "x".repeat(1100)] {
                assert!(cli_params(&args, Some(&invalid)).is_err());
            }
            let mut extra = args.clone();
            extra.push("private-token".into());
            assert!(cli_params(&extra, Some(input)).is_err());
        }
        let args: Vec<_> = ["plugin", "custom-rule-add", "instance", "7", "operation"]
            .map(OsString::from)
            .into();
        for input in [
            "unknown\nproxy\nexample.invalid",
            "domain\nexecute\nexample.invalid",
            "domain\nproxy\nhttps://private.invalid/token",
            "domain\nproxy\nexample.invalid\nextra",
        ] {
            assert!(cli_params(&args, Some(input)).is_err());
        }
    }

    #[test]
    fn subscription_actions_have_exact_private_stdin_and_canonical_parsers() {
        let id = "10000000-0000-4000-8000-000000000001";
        for (action, input, method) in [
            (
                "subscription-add",
                "Private source\nhttps://private.example/token".to_owned(),
                "subscriptions.add",
            ),
            (
                "subscription-update",
                format!("{id}\nPrivate source\nhttps://private.example/token"),
                "subscriptions.update",
            ),
            ("subscription-delete", id.to_owned(), "subscriptions.delete"),
            (
                "subscription-refresh",
                id.to_owned(),
                "subscriptions.refresh",
            ),
        ] {
            let args: Vec<_> = ["plugin", action, "instance", "7", "operation"]
                .map(OsString::from)
                .into();
            let params = cli_params(&args, Some(&input)).unwrap().unwrap();
            assert_eq!(
                parse(&request(params.clone())).unwrap().canonical["method"],
                method
            );
            for key in params.as_object().unwrap().keys() {
                let mut changed = params.clone();
                changed.as_object_mut().unwrap().remove(key);
                assert!(parse(&request(changed)).is_err());
            }
            for invalid in [
                String::new(),
                "private-token".into(),
                format!("{input}\nextra"),
                "x".repeat(9000),
            ] {
                assert!(cli_params(&args, Some(&invalid)).is_err());
            }
            assert!(cli_params(&args, None).is_err());
            let mut extra = args.clone();
            extra.push("private-token".into());
            assert!(cli_params(&extra, Some(&input)).is_err());
            for key in ["path", "command", "fetchResult"] {
                let mut changed = params.clone();
                changed[key] = json!("private-token");
                assert!(parse(&request(changed)).is_err());
            }
        }
    }

    #[test]
    fn exact_actions_reuse_canonical_validation() {
        for (action, method, extra) in [
            (
                "connect",
                "connection.connect",
                json!({"profileId":"00000000-0000-4000-8000-000000000001","mode":"rule"}),
            ),
            ("disconnect", "connection.disconnect", json!({})),
            ("mode", "routing.set_mode", json!({"mode":"global"})),
            (
                "profile-replace",
                "profiles.replace",
                json!({"profileId":"00000000-0000-4000-8000-000000000001","name":"Replaced","input":"trojan://synthetic-password@203.0.113.1:443"}),
            ),
            (
                "profile-import",
                "profiles.import",
                json!({"name":"Imported", "input":"trojan://synthetic-password@203.0.113.1:443"}),
            ),
            (
                "profile-rename",
                "profiles.rename",
                json!({"profileId":"00000000-0000-4000-8000-000000000001","name":"Private label"}),
            ),
            (
                "profile-favorite",
                "profiles.favorite",
                json!({"profileId":"00000000-0000-4000-8000-000000000001","enabled":true}),
            ),
            (
                "profile-delete",
                "profiles.delete",
                json!({"profileId":"00000000-0000-4000-8000-000000000001"}),
            ),
        ] {
            let mut params = json!({"instanceId":"instance-1","expectedRevision":0,"operationId":"operation-1","action":action});
            params
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let parsed = parse(&request(params.clone())).unwrap();
            assert_eq!(parsed.canonical["method"], method);
            assert!(parsed.canonical["params"].get("instanceId").is_none());
            for required in params.as_object().unwrap().keys() {
                let mut missing = params.clone();
                missing.as_object_mut().unwrap().remove(required);
                assert!(parse(&request(missing)).is_err());
            }
            params["privateExtra"] = json!("not echoed");
            assert!(parse(&request(params)).is_err());
        }
    }
    #[test]
    fn invalid_metadata_and_cli_bounds_are_rejected() {
        let valid = json!({"action":"disconnect","instanceId":"instance-1","operationId":"op-1","expectedRevision":0});
        for (key, value) in [
            ("instanceId", json!("")),
            ("instanceId", json!("x".repeat(129))),
            ("instanceId", json!("bad\nvalue")),
            ("operationId", json!("")),
            ("operationId", json!("x".repeat(65))),
            ("expectedRevision", json!(-1)),
            ("expectedRevision", json!(u64::MAX)),
            ("expectedRevision", Value::Null),
        ] {
            let mut params = valid.clone();
            params[key] = value;
            assert!(parse(&request(params)).is_err());
        }
        let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            cli_params(
                &args(&["plugin", "disconnect", "instance-1", "0", "op-1"]),
                None
            )
            .unwrap(),
            Some(valid.clone())
        );
        let mut addressed = valid;
        addressed["targetOperationId"] = json!("connect-1");
        assert_eq!(
            cli_params(
                &args(&[
                    "plugin",
                    "disconnect",
                    "instance-1",
                    "0",
                    "op-1",
                    "connect-1"
                ]),
                None,
            )
            .unwrap(),
            Some(addressed)
        );
        let oversized_target = "x".repeat(omavless_control_protocol::MAX_ID_LENGTH + 1);
        for command in [
            vec!["plugin", "disconnect"],
            vec!["plugin", "disconnect", "i", "+1", "o"],
            vec!["plugin", "disconnect", "i", "0", "o", "target", "extra"],
            vec!["plugin", "disconnect", "i", "0", "o", ""],
            vec!["plugin", "disconnect", "i", "0", "o", "bad\ntarget"],
            vec!["plugin", "disconnect", "i", "0", "o", &oversized_target],
            vec!["plugin", "disconnect", "i", "0", "o", "o"],
            vec!["plugin", "mode", "i", "0", "o", "bad"],
        ] {
            assert!(cli_params(&args(&command), None).is_err());
        }
    }

    #[test]
    fn private_profile_cli_has_exact_line_and_argument_grammar() {
        let id = "00000000-0000-4000-8000-000000000001";
        for (action, input, extra) in [
            (
                "profile-rename",
                format!("{id}\nPrivate name"),
                json!({"name":"Private name"}),
            ),
            (
                "profile-favorite",
                format!("{id}\non"),
                json!({"enabled":true}),
            ),
            (
                "profile-favorite",
                format!("{id}\noff"),
                json!({"enabled":false}),
            ),
            ("profile-delete", id.to_owned(), json!({})),
        ] {
            let args: Vec<_> = ["plugin", action, "instance", "7", "operation"]
                .map(OsString::from)
                .into();
            for input in [input.clone(), format!("{input}\n")] {
                let parsed = cli_params(&args, Some(&input)).unwrap().unwrap();
                assert_eq!(parsed["profileId"], id);
                for (key, value) in extra.as_object().unwrap() {
                    assert_eq!(parsed[key], *value);
                }
            }
            assert!(cli_params(&args, None).is_err());
            for invalid in [
                String::new(),
                "private-token".into(),
                format!("{input}\nextra"),
                format!("{input}\n\n"),
                format!("{input}\r"),
                format!("{input}\0"),
            ] {
                assert!(cli_params(&args, Some(&invalid)).is_err());
            }
            let mut extra_arg = args.clone();
            extra_arg.push(OsString::from("private-token"));
            assert_eq!(cli_input_limit(&extra_arg), None);
            assert!(cli_params(&extra_arg, Some(&input)).is_err());
        }
        let args: Vec<_> = ["plugin", "profile-rename", "instance", "7", "operation"]
            .map(OsString::from)
            .into();
        assert!(cli_params(&args, Some(&format!("{id}\n{}", "x".repeat(320)))).is_ok());
        assert!(cli_params(&args, Some(&format!("{id}\n{}", "x".repeat(321)))).is_err());
        assert!(cli_params(&args, Some(&format!("{id}\n{}", "🛡".repeat(81)))).is_err());
        let args: Vec<_> = ["plugin", "profile-favorite", "instance", "7", "operation"]
            .map(OsString::from)
            .into();
        for value in ["true", "false", "1", "ON", "off "] {
            assert!(cli_params(&args, Some(&format!("{id}\n{value}"))).is_err());
        }
    }

    #[test]
    fn replacement_cli_reuses_canonical_framing_and_bounds() {
        let args: Vec<_> = ["plugin", "profile-replace", "instance", "7", "operation"]
            .map(OsString::from)
            .into();
        let id = "00000000-0000-4000-8000-000000000001";
        let link = "trojan://synthetic-password@203.0.113.1:443";
        let input = format!("{id}\nPrivate label\n{link}\n");
        let params = cli_params(&args, Some(&input)).unwrap().unwrap();
        assert_eq!(params["profileId"], id);
        assert_eq!(params["name"], "Private label");
        assert_eq!(params["input"], format!("{link}\n"));
        assert_eq!(cli_input_limit(&args), Some(33126));
        assert!(cli_params(&args, None).is_err());
        for invalid in [
            String::new(),
            id.into(),
            format!("{id}\nName"),
            format!("{id}\n\n{link}"),
            format!("bad-id\nName\n{link}"),
            format!("{id}\n{}\n{link}", "x".repeat(321)),
            format!("{id}\nName\n{}", "x".repeat(32769)),
        ] {
            assert!(cli_params(&args, Some(&invalid)).is_err());
        }
        let mut extra = args;
        extra.push("private-token".into());
        assert_eq!(cli_input_limit(&extra), None);
        assert!(cli_params(&extra, Some(&input)).is_err());
        for key in ["path", "oldId", "enabled", "command"] {
            let mut changed = params.clone();
            changed[key] = json!("private-token");
            assert!(parse(&request(changed)).is_err());
        }
    }

    #[test]
    fn import_action_reuses_private_parser_without_replacement_or_subscription() {
        let args: Vec<_> = ["plugin", "profile-import", "instance", "7", "operation"]
            .map(OsString::from)
            .into();
        let link = "trojan://synthetic-password@203.0.113.1:443";
        let input = format!("Private name\n{link}\n");
        let params = cli_params(&args, Some(&input)).unwrap().unwrap();
        assert_eq!(params["name"], "Private name");
        assert_eq!(params["input"], format!("{link}\n"));
        assert_eq!(
            cli_input_limit(&args),
            Some(crate::semantic_cli::MAX_PROFILE_IMPORT_STDIN_BYTES)
        );
        for invalid in [
            String::new(),
            "Name".into(),
            format!("\n{link}"),
            format!("{}\n{link}", "x".repeat(321)),
            "Name\nhttps://private.example/subscription-token".into(),
            "Name\nprivate-token".into(),
            format!("Name\n{link}\n{link}"),
            format!(
                "Name\n{}",
                "x".repeat(crate::import_read_protocol::MAX_IMPORT_STDIN_BYTES + 1)
            ),
        ] {
            let error = cli_params(&args, Some(&invalid)).unwrap_err();
            assert!(!error.to_string().contains("private-token"));
        }
        assert!(cli_params(&args, None).is_err());
        let mut extra = args.clone();
        extra.push("private-token".into());
        assert!(cli_params(&extra, Some(&input)).is_err());
        assert_eq!(cli_input_limit(&extra), None);
        for key in ["profileId", "oldId", "path", "enabled"] {
            let mut changed = params.clone();
            changed[key] = json!("private-token");
            assert!(parse(&request(changed)).is_err());
        }
    }

    #[test]
    fn profile_actions_reject_wrong_types_and_arbitrary_mutations() {
        let valid = json!({"action":"profile-favorite","instanceId":"instance","operationId":"op","expectedRevision":0,"profileId":"00000000-0000-4000-8000-000000000001","enabled":true});
        for (key, value) in [
            ("enabled", json!("on")),
            ("profileId", json!("private-token")),
            ("action", json!("profiles.favorite")),
            ("action", json!("profile-replace")),
            ("operationId", json!(null)),
            ("expectedRevision", json!("0")),
        ] {
            let mut params = valid.clone();
            params[key] = value;
            assert!(parse(&request(params)).is_err());
        }
    }
}
