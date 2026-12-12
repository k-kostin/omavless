// SPDX-License-Identifier: MIT
//! Login preferences are separate from durable current connection intent.
use super::*;

/// Private configuration intent; never include opaque selection in logs.
pub struct StartupPreferences {
    pub enabled: bool,
    pub target: String,
    pub profile_id: String,
    pub mode: String,
}

impl StartupPreferences {
    pub fn validate(&self) -> Result<(), PrivateStoreError> {
        if !matches!(self.target.as_str(), "last" | "profile")
            || !matches!(self.mode.as_str(), "rule" | "global")
            || (!self.profile_id.is_empty() && !valid_record_id(&self.profile_id))
            || (self.target == "last" && !self.profile_id.is_empty())
        {
            return Err(PrivateStoreError::InvalidShape);
        }
        Ok(())
    }
}

impl PrivateStore {
    /// Explicit private settings response; never infer old unit enablement.
    #[must_use]
    pub fn startup_preferences(&self) -> StartupPreferences {
        StartupPreferences {
            enabled: self.startup.enabled,
            target: self.startup.target.clone(),
            profile_id: self.startup.profile_id.clone(),
            mode: self.startup.mode.clone(),
        }
    }

    #[must_use]
    pub fn startup_is_configured(&self) -> bool {
        self.startup_configured
    }

    pub fn resolve_startup_selection(
        &self,
        preferences: &StartupPreferences,
    ) -> Result<String, PrivateStoreError> {
        preferences.validate()?;
        if preferences.mode == "rule" && self.routing_preset.is_empty() {
            return Err(PrivateStoreError::InvalidShape);
        }
        let selected = if preferences.target == "last" {
            if self.last_id.is_empty() && self.version < 5 {
                self.profiles
                    .first()
                    .map(|profile| profile.id.as_str())
                    .unwrap_or("")
            } else {
                &self.last_id
            }
        } else {
            &preferences.profile_id
        };
        let profile = self
            .profiles
            .iter()
            .find(|profile| profile.id == selected && (self.version < 5 || !profile.missing))
            .ok_or(PrivateStoreError::ProfileNotFound)?;
        if profile.credential.compatibility_issue().is_some() {
            return Err(PrivateStoreError::IncompatibleSubscriptionProfile);
        }
        Ok(profile.id.clone())
    }

    pub(super) fn disable_unavailable_startup(&mut self) {
        if self.version == 5
            && self.startup.enabled
            && self
                .resolve_startup_selection(&self.startup_preferences())
                .is_err()
        {
            self.startup.enabled = false;
        }
    }

    pub(super) fn replace_removed_last(&mut self) {
        self.last_id.clear();
        if self.version < 5
            && let Some(profile) = self.profiles.first()
        {
            self.last_id.clone_from(&profile.id);
        }
    }
}

pub fn apply_startup_preferences(
    input: &str,
    preferences: &StartupPreferences,
) -> Result<(Vec<u8>, bool), PrivateStoreError> {
    preferences.validate()?;
    let mut store = parse_private_store(input)?;
    if preferences.enabled {
        store.resolve_startup_selection(preferences)?;
    }
    let previous = store.document.clone();
    store.document["startupConfigured"] = Value::Bool(true);
    let mut startup = if store.version >= 4 {
        store.document["startup"]
            .as_object()
            .cloned()
            .unwrap_or_default()
    } else {
        Map::new()
    };
    startup.insert("enabled".into(), preferences.enabled.into());
    startup.insert("target".into(), preferences.target.clone().into());
    startup.insert("profileId".into(), preferences.profile_id.clone().into());
    startup.insert("mode".into(), preferences.mode.clone().into());
    store.document["startup"] = Value::Object(startup);
    // Revalidate the complete candidate with its version-specific login intent.
    let result = parse_private_store(&store.document.to_string())?;
    let changed = result.document != previous;
    let mut payload =
        serde_json::to_vec(&result.document).map_err(|_| PrivateStoreError::InvalidJson)?;
    payload.push(b'\n');
    Ok((payload, changed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn enabling_requires_real_selection_and_routing_configuration() {
        let empty = json!({"version":3,"profiles":[],"subscriptions":[]}).to_string();
        for target in ["last", "profile"] {
            let preferences = StartupPreferences {
                enabled: true,
                target: target.into(),
                profile_id: String::new(),
                mode: "global".into(),
            };
            assert!(apply_startup_preferences(&empty, &preferences).is_err());
        }
        let preferences = StartupPreferences {
            enabled: false,
            target: "last".into(),
            profile_id: String::new(),
            mode: "rule".into(),
        };
        assert!(apply_startup_preferences(&empty, &preferences).is_ok());
        assert!(!parse_private_store(&empty).unwrap().startup_is_configured());
    }

    #[test]
    fn preference_update_preserves_unknown_extensions() {
        let source = json!({"version":3,"profiles":[],"subscriptions":[],"futureExtension":{"nested":[1,true,"synthetic"]}});
        let preferences = StartupPreferences {
            enabled: false,
            target: "last".into(),
            profile_id: String::new(),
            mode: "global".into(),
        };
        let (result, _) = apply_startup_preferences(&source.to_string(), &preferences).unwrap();
        let result: Value = serde_json::from_slice(&result).unwrap();
        assert_eq!(result["futureExtension"], source["futureExtension"]);
    }
}
