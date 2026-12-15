// SPDX-License-Identifier: MIT
//! Input bounds and secret handling shared by the private CLI and IPC.
//! Disabled developer methods retain their input limits and wiping policy.
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::path::{Component, Path};
use zeroize::Zeroizing;

pub(crate) const METHOD: &str = "developer.restore_current";
pub(crate) const BACKUP_METHOD: &str = "developer.backup_current";
pub(crate) const PAUSE_METHOD: &str = "developer.pause_current_intent";
pub(crate) const ABORT_METHOD: &str = "developer.abort_current_intent";
pub(crate) const ABORT_RETIREMENT_CUT_METHOD: &str = "developer.abort_current_after_retirement_cut";
pub(crate) const FIRST_RENAME_CUT_METHOD: &str = "developer.cut_current_first_rename";
pub(crate) const TERMINAL_CUT_METHOD: &str = "developer.cut_current_terminal";
pub(crate) const COMMITTED_RETIREMENT_CUT_METHOD: &str =
    "developer.cut_current_committed_retirement";
pub(crate) const COMMITTED_TICKET_CUT_METHOD: &str = "developer.cut_current_committed_ticket";
pub(crate) const COMMITTED_COMPLETE_CUT_METHOD: &str = "developer.cut_current_committed_complete";
pub(crate) fn loss_cut_method(method: &str) -> bool {
    matches!(
        method,
        FIRST_RENAME_CUT_METHOD
            | TERMINAL_CUT_METHOD
            | ABORT_RETIREMENT_CUT_METHOD
            | COMMITTED_RETIREMENT_CUT_METHOD
            | COMMITTED_TICKET_CUT_METHOD
            | COMMITTED_COMPLETE_CUT_METHOD
    )
}
pub(crate) fn private_method(method: &str) -> bool {
    matches!(method, METHOD | BACKUP_METHOD | PAUSE_METHOD | ABORT_METHOD)
        || loss_cut_method(method)
}
pub(crate) const MAX_INPUT: usize = 32768;

pub(crate) struct PrivateText(pub(crate) Zeroizing<String>);
impl<'de> Deserialize<'de> for PrivateText {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        String::deserialize(input).map(|text| Self(Zeroizing::new(text)))
    }
}

pub(crate) fn valid_private(schema: u8, archive: &str, passphrase: &str) -> bool {
    schema == 1
        && !archive.is_empty()
        && archive.len() <= 4096
        && Path::new(archive).is_absolute()
        && !archive.ends_with('/')
        && !archive.contains("//")
        && !archive.contains("/./")
        && !archive.ends_with("/.")
        && !archive.chars().any(char::is_control)
        && !Path::new(archive)
            .components()
            .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
        && (12..=1024).contains(&passphrase.len())
}

pub(crate) fn wipe_request(request: &mut Value) {
    if request["method"]
        .as_str()
        .is_some_and(|method| private_method(method) || crate::private_pair_api::is_method(method))
        && let Some(params) = request["params"].as_object_mut()
        && let Some(Value::String(secret)) = params.remove("passphrase")
    {
        drop(Zeroizing::new(secret));
    }
}
