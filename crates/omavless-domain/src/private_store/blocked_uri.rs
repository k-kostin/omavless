// SPDX-License-Identifier: MIT

//! Data-only admission of recognizable subscription links. This module cannot
//! render a config or turn an unsupported URI into an executable profile.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use omavless_profile::canonical::CanonicalError;
use omavless_profile::import::ImportFamily;
use omavless_profile::import_reason::ImportReason;
use omavless_profile::{Protocol, vless::MAX_VLESS_URI_BYTES};

pub(crate) struct BlockedUri {
    pub(crate) family: ImportFamily,
    pub(crate) reason: ImportReason,
}

pub(crate) fn recognized_scheme(scheme: &str) -> bool {
    Protocol::from_scheme(scheme).is_some()
        || ["ss", "ssr", "vmess"]
            .iter()
            .any(|candidate| scheme.eq_ignore_ascii_case(candidate))
}

fn decoded(value: &str) -> Option<String> {
    [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .iter()
        .find_map(|engine| engine.decode(value).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
}

fn endpoint(server: &str, port: &str) -> bool {
    if port.is_empty()
        || !port.bytes().all(|byte| byte.is_ascii_digit())
        || port.parse::<u16>().is_err()
        || port.parse::<u16>() == Ok(0)
    {
        return false;
    }
    let server = server
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(server);
    server.parse::<std::net::IpAddr>().is_ok()
        || idna::domain_to_ascii_strict(server).is_ok_and(|name| {
            !name.is_empty()
                && name.len() <= 253
                && name.trim_end_matches('.').split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && label
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                })
        })
}

fn recognizable_opaque(scheme: &str, payload: &str) -> bool {
    let main = payload.split(['?', '#']).next().unwrap_or_default();
    if scheme.eq_ignore_ascii_case("ss") {
        let valid = |main: &str| {
            let Some((userinfo, server_port)) = main.trim_end_matches('/').rsplit_once('@') else {
                return false;
            };
            server_port
                .rsplit_once(':')
                .is_some_and(|(server, port)| endpoint(server, port))
                && (userinfo
                    .split_once(':')
                    .is_some_and(|(method, password)| !method.is_empty() && !password.is_empty())
                    || decoded(userinfo).is_some_and(|value| {
                        value.split_once(':').is_some_and(|(method, password)| {
                            !method.is_empty() && !password.is_empty()
                        })
                    }))
        };
        valid(main) || decoded(main).is_some_and(|value| valid(&value))
    } else if scheme.eq_ignore_ascii_case("vmess") {
        decoded(main)
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .is_some_and(|record| {
                let port = record["port"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| record["port"].as_u64().map(|value| value.to_string()));
                record["add"]
                    .as_str()
                    .zip(port.as_deref())
                    .is_some_and(|(server, port)| endpoint(server, port))
                    && record["id"]
                        .as_str()
                        .is_some_and(crate::store::valid_record_id)
            })
    } else if scheme.eq_ignore_ascii_case("ssr") {
        decoded(main).is_some_and(|value| {
            let main = value.split('/').next().unwrap_or_default();
            let fields: Vec<_> = main.split(':').collect();
            fields.len() == 6
                && endpoint(fields[0], fields[1])
                && fields[2..5].iter().all(|field| !field.is_empty())
                && decoded(fields[5]).is_some_and(|password| !password.is_empty())
        })
    } else {
        false
    }
}

pub(crate) fn classify(input: &str, error: CanonicalError) -> Option<BlockedUri> {
    if input.len() > MAX_VLESS_URI_BYTES
        || input
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\\'))
    {
        return None;
    }
    let (scheme, payload) = input.split_once("://")?;
    let Some(protocol) = Protocol::from_scheme(scheme) else {
        return recognizable_opaque(scheme, payload).then_some(BlockedUri {
            family: ImportFamily::Unsupported,
            reason: ImportReason::UnsupportedProtocol,
        });
    };
    let reason = ImportReason::from_canonical(error);
    if !matches!(
        reason,
        ImportReason::UnsupportedField
            | ImportReason::UnsupportedTransport
            | ImportReason::UnsupportedOption
    ) || error.code() == "unsupported_path"
    {
        return None;
    }
    // The known protocol parsers validate authority/credential structure
    // before unsupported transport and options. VLESS also validates its
    // UUID and endpoint before inspecting the query.
    Some(BlockedUri {
        family: protocol.into(),
        reason,
    })
}
