// SPDX-License-Identifier: MIT

//! Pure typed validation, projection and byte preparation of private stores.
//!
//! Values in this module include reusable credentials. They deliberately do
//! not implement `Debug` or serialization. Shareable diagnostics may publish
//! only [`StoreProjection`], which contains counts and booleans.
//! [`StoreListProjection`] additionally releases bounded labels and opaque IDs
//! only to the private same-user UI control path; it is never shareable
//! diagnostic output.

use crate::config::{ConfigError, MAX_TEMPLATE_BYTES, assemble_runtime_config};
use crate::import::valid_subscription_url;
use crate::routing::{CustomRule, RoutingError, template_with_mode};
use crate::store::{
    MAX_PROFILES, MAX_SUBSCRIPTIONS, ProfileState, StartupState, StoreError, StoreStateInput,
    SubscriptionState, normalize_store_state, valid_record_id,
};
use crate::subscription::{
    IncomingProfile, ManagedProfile, SyncCounts, SyncError, plan_subscription_sync_with_retention,
};
use omavless_profile::Protocol;
use omavless_profile::canonical::{CanonicalError, CanonicalProfile, parse_canonical};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub(crate) mod backup_candidate;
pub(crate) mod blocked_uri;
mod candidate;
mod credential;
mod dns;
use crate::store::normalize_candidate_store_state;
use crate::store::normalize_subscription_store_state;
pub use credential::PrivateProfileCredential;
pub use dns::{DnsPreset, apply_dns_preset};
use omavless_profile::import::ImportFamily;
use omavless_profile::wireguard::parse_unique_private_json;
mod local_bundle;
pub use local_bundle::{LocalBundleCounts, LocalBundlePlan};
mod schedule;
mod startup;
pub use schedule::{
    DAILY_REFRESH_MILLIS, DueSubscription, ScheduleDisposition, ScheduledAttempt,
    admit_subscription_schedule, apply_subscription_schedule, finish_subscription_schedule,
};
mod support;
pub use candidate::{
    CandidateExportFormat, CandidatePrivateStore, CandidateProfileEditInput,
    CandidateProfileExport, CandidateProfileInput, CandidateRuntimeConfig,
    apply_candidate_compatibility_pointer_update, migrate_legacy_store_candidate,
    parse_candidate_private_store,
};
// Neutral names for the shared domain API; historical candidate callers retain
// their aliases without requiring a second credential or mutation model.
pub use candidate::{
    CandidateExportFormat as ProfileCredentialExportFormat,
    CandidateProfileExport as PrivateCredentialExport,
};
pub use startup::{StartupPreferences, apply_startup_preferences};

/// Complete onboarding without changing login policy, profile selection or
/// connection intent. The entire private document still validates; extension
/// fields survive the ordinary canonical store normalization.
pub fn complete_onboarding(input: &str) -> Result<(Vec<u8>, bool), PrivateStoreError> {
    let store = parse_private_store(input)?;
    let changed = !store.onboarding_complete;
    let mut document = store.document;
    document["onboardingComplete"] = Value::Bool(true);
    let validated = parse_private_store(&document.to_string())?;
    let mut payload =
        serde_json::to_vec(&validated.document).map_err(|_| PrivateStoreError::InvalidJson)?;
    payload.push(b'\n');
    Ok((payload, changed))
}

const MAX_NAME_CHARS: usize = 80;
const MAX_SUBSCRIPTION_ENTRIES: usize = 1024;
pub const MAX_PRIVATE_STORE_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivateStoreError {
    InvalidJson,
    TooLarge,
    InvalidShape,
    InvalidName,
    InvalidSubscriptionUrl,
    DuplicateSubscriptionUrl,
    InvalidTimestamp,
    ProtocolMismatch,
    Store(StoreError),
    Profile(CanonicalError),
    Routing(RoutingError),
    Config(ConfigError),
    ProfileNotFound,
    SubscribedProfile,
    DuplicateProfileName,
    SubscriptionNotFound,
    SubscriptionChanged,
    ActiveSubscription,
    SubscriptionSync(SyncError),
    CustomRuleNotFound,
    TypedCredentialRequired,
    IncompatibleSubscriptionProfile,
}

impl PrivateStoreError {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::InvalidJson => "invalid_json",
            Self::TooLarge => "too_large",
            Self::InvalidShape => "invalid_shape",
            Self::InvalidName => "invalid_name",
            Self::InvalidSubscriptionUrl => "invalid_subscription_url",
            Self::DuplicateSubscriptionUrl => "duplicate_subscription_url",
            Self::InvalidTimestamp => "invalid_timestamp",
            Self::ProtocolMismatch => "protocol_mismatch",
            Self::Store(error) => error.code(),
            Self::Profile(error) => error.code(),
            Self::Routing(error) => error.code(),
            Self::Config(_) => "invalid_runtime_config",
            Self::ProfileNotFound => "profile_not_found",
            Self::SubscribedProfile => "subscribed_profile",
            Self::DuplicateProfileName => "duplicate_profile_name",
            Self::SubscriptionNotFound => "subscription_not_found",
            Self::SubscriptionChanged => "subscription_changed",
            Self::ActiveSubscription => "active_subscription",
            Self::SubscriptionSync(error) => error.code(),
            Self::CustomRuleNotFound => "custom_rule_not_found",
            Self::TypedCredentialRequired => "typed_credential_required",
            Self::IncompatibleSubscriptionProfile => "incompatible_subscription_profile",
        }
    }
}

impl fmt::Display for PrivateStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidJson => "Private profile store is not valid JSON",
            Self::TooLarge => "Private profile store is too large",
            Self::InvalidShape => "Private profile store has an invalid format",
            Self::InvalidName => "Private profile store has an invalid record name",
            Self::InvalidSubscriptionUrl => "Private profile store has an invalid subscription URL",
            Self::DuplicateSubscriptionUrl => {
                "Private profile store has a duplicate subscription URL"
            }
            Self::InvalidTimestamp => "Private profile store has an invalid timestamp",
            Self::ProtocolMismatch => "Stored profile protocol does not match its link",
            Self::Store(error) => return error.fmt(formatter),
            Self::Profile(error) => return error.fmt(formatter),
            Self::Routing(error) => return error.fmt(formatter),
            Self::Config(error) => return error.fmt(formatter),
            Self::ProfileNotFound => "Requested profile record was not found",
            Self::SubscribedProfile => "Subscribed profile is managed by its provider",
            Self::DuplicateProfileName => "A profile with this name already exists",
            Self::SubscriptionNotFound => "Requested subscription record was not found",
            Self::SubscriptionChanged => {
                "Subscription changed while it was being updated; try again"
            }
            Self::ActiveSubscription => {
                "Disconnect the active subscribed profile before removing its subscription"
            }
            Self::SubscriptionSync(error) => return error.fmt(formatter),
            Self::CustomRuleNotFound => "Requested custom routing rule was not found",
            Self::TypedCredentialRequired => "Typed profile operation is required",
            Self::IncompatibleSubscriptionProfile => {
                "Subscription profile cannot be used with this runtime"
            }
        })
    }
}

impl std::error::Error for PrivateStoreError {}

struct PrivateProfile {
    id: String,
    name: String,
    credential: PrivateProfileCredential,
    subscription_id: String,
    subscription_key: String,
    missing: bool,
    favorite: bool,
}

struct PrivateSubscription {
    id: String,
    name: String,
    url: String,
    updated_at: u64,
}

/// Intentional credential release only. Never format this as diagnostics or
/// include it in ordinary list/status responses.
pub struct PrivateProfileExport {
    uri: String,
}

/// Explicit credential-bearing standalone editor fields; never diagnostic data.
pub struct ProfileEditInput {
    name: String,
    input: String,
}

/// Explicit same-user UI metadata. No Debug/serialization: endpoints and labels
/// remain private, even though reusable credentials are excluded.
pub struct PrivateProfileDetails {
    value: Value,
}
impl PrivateProfileDetails {
    pub fn into_private_ui_value(self) -> Value {
        self.value
    }
}

impl ProfileEditInput {
    #[must_use]
    pub fn private_name(&self) -> &str {
        &self.name
    }
    #[must_use]
    pub fn private_input(&self) -> &str {
        &self.input
    }
}

impl PrivateProfileExport {
    #[must_use]
    pub fn private_uri(&self) -> &str {
        &self.uri
    }
}

/// Explicit editor material for one subscription. Unlike list projections,
/// this value contains the bearer URL and may cross only the private same-user
/// control socket after an intentional edit-input request. It deliberately
/// has no `Debug`, cloning, or serialization implementation.
pub struct SubscriptionEditInput {
    name: String,
    url: String,
}

impl SubscriptionEditInput {
    #[must_use]
    pub fn private_name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn private_url(&self) -> &str {
        &self.url
    }
}

/// Credential-free facts which may safely cross the future control boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreProjection {
    pub version: u8,
    pub profile_count: usize,
    pub subscription_count: usize,
    pub vless_count: usize,
    pub trojan_count: usize,
    pub hysteria2_count: usize,
    pub tuic_count: usize,
    pub wireguard_count: usize,
    pub amneziawg_count: usize,
    pub active_present: bool,
    pub last_present: bool,
    pub routing_preset: String,
    pub custom_rule_count: usize,
    pub startup_configured: bool,
    pub onboarding_complete: bool,
}

/// Bounded local display metadata for one profile. The record label and IDs
/// are private user metadata, so this type deliberately has no `Debug` or
/// serialization implementation. It never contains the profile URI, endpoint
/// or protocol credentials.
pub struct ProfileListItem {
    id: String,
    name: String,
    protocol: ImportFamily,
    compatibility_issue: Option<omavless_profile::import_reason::ImportReason>,
    subscription_id: String,
    missing: bool,
    favorite: bool,
}

impl ProfileListItem {
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub const fn protocol(&self) -> ImportFamily {
        self.protocol
    }

    #[must_use]
    pub const fn compatibility_issue(
        &self,
    ) -> Option<omavless_profile::import_reason::ImportReason> {
        self.compatibility_issue
    }

    #[must_use]
    pub fn subscription_id(&self) -> &str {
        &self.subscription_id
    }

    #[must_use]
    pub const fn missing(&self) -> bool {
        self.missing
    }

    #[must_use]
    pub const fn favorite(&self) -> bool {
        self.favorite
    }
}

/// Bounded local display metadata for one subscription. Its bearer URL is
/// intentionally absent. Labels and opaque IDs remain private user metadata,
/// so this type also cannot be formatted or serialized generically.
pub struct SubscriptionListItem {
    id: String,
    name: String,
    updated_at: u64,
    profile_count: usize,
    stale_count: usize,
}

impl SubscriptionListItem {
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub const fn updated_at(&self) -> u64 {
        self.updated_at
    }

    #[must_use]
    pub const fn profile_count(&self) -> usize {
        self.profile_count
    }

    #[must_use]
    pub const fn stale_count(&self) -> usize {
        self.stale_count
    }
}

/// Exact private-socket list projection. Only fixed accessors can release its
/// local display metadata to the same-user frontend bridge.
pub struct StoreListProjection {
    profiles: Vec<ProfileListItem>,
    subscriptions: Vec<SubscriptionListItem>,
    last_profile_id: String,
}

impl StoreListProjection {
    #[must_use]
    pub fn profiles(&self) -> &[ProfileListItem] {
        &self.profiles
    }

    #[must_use]
    pub fn subscriptions(&self) -> &[SubscriptionListItem] {
        &self.subscriptions
    }

    #[must_use]
    pub fn last_profile_id(&self) -> &str {
        &self.last_profile_id
    }
}

/// One exact profile-store mutation. It deliberately has no formatting or
/// serialization implementation because rename input and record IDs are
/// private user data.
pub enum ProfileMutation {
    Replace {
        profile_id: String,
        new_name: String,
        new_input: String,
    },
    Rename {
        profile_id: String,
        new_name: String,
    },
    Favorite {
        profile_id: String,
        enabled: bool,
    },
    Delete {
        profile_id: String,
    },
}

/// One caller-prepared profile from an already fetched subscription. Network
/// retrieval stays outside this boundary. URI, provider label and generated
/// record ID are private and deliberately have no formatting implementation.
pub struct IncomingSubscriptionProfile {
    pub uri: String,
    pub new_id: String,
}

/// Private optimistic-concurrency snapshot captured before remote fetch.
/// Subscription URL and record ID are bearer-like/private and this type
/// deliberately has no formatting, cloning or serialization implementation.
pub struct SubscriptionRefreshSnapshot {
    subscription_id: String,
    url: String,
    updated_at: u64,
}

/// Ordered private snapshot for an all-or-nothing refresh of the complete set
/// or exactly one selected subscription. IDs and URLs remain private; this type has
/// no formatting, cloning or serialization implementation.
pub struct SubscriptionRefreshBatchSnapshot {
    subscriptions: Vec<SubscriptionRefreshSnapshot>,
    complete_set: bool,
}

impl SubscriptionRefreshBatchSnapshot {
    #[must_use]
    pub fn len(&self) -> usize {
        self.subscriptions.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.subscriptions.is_empty()
    }

    /// Private transport inputs in canonical store order. Callers must not
    /// log or publish these bearer URLs. Record IDs remain encapsulated.
    pub fn private_urls(&self) -> impl ExactSizeIterator<Item = &str> {
        self.subscriptions
            .iter()
            .map(|snapshot| snapshot.url.as_str())
    }
}

/// One already decoded private feed in the same order as the corresponding
/// batch snapshot. Entries deliberately cannot be formatted or serialized.
pub struct SubscriptionRefreshBatchEntries {
    pub entries: Vec<IncomingSubscriptionProfile>,
    pub skipped: usize,
}

impl SubscriptionRefreshSnapshot {
    /// Private transport input. Callers must not log or publish this value.
    #[must_use]
    pub fn private_url(&self) -> &str {
        &self.url
    }
}

/// One offline subscription-store mutation. Add/update include only data that
/// a future bounded fetch/parser stage has already validated enough to pass to
/// this canonical store boundary. No variant implements `Debug`, cloning or
/// serialization because URLs and profile links carry reusable credentials.
pub enum SubscriptionMutation {
    Add {
        subscription_id: String,
        name: String,
        url: String,
        entries: Vec<IncomingSubscriptionProfile>,
        updated_at: u64,
    },
    Update {
        subscription_id: String,
        name: String,
        url: String,
        entries: Vec<IncomingSubscriptionProfile>,
        updated_at: u64,
    },
    Delete {
        subscription_id: String,
    },
}

/// Trusted runtime observation supplied beside, never inside, a client
/// mutation request. IPC parsing must not let a caller assert service liveness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SubscriptionMutationContext {
    pub active_service: bool,
    pub incomplete_feed: bool,
}

/// Credential-free result facts for add/update/delete commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubscriptionMutationCounts {
    pub added: usize,
    pub removed: usize,
    pub stale: usize,
    pub total: usize,
}

/// Credential-free result facts for one subscription refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubscriptionRefreshCounts {
    pub added: usize,
    pub removed: usize,
    pub stale: usize,
    pub total: usize,
    pub skipped: usize,
}

/// Successfully validated private replacement payload plus one public fact.
/// The payload is released only to the fixed atomic store writer.
pub struct PrivateStoreMutation {
    payload: Vec<u8>,
    pub changed: bool,
}

impl PrivateStoreMutation {
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
}

/// Compatibility pointers written only after the native owner has established
/// the corresponding lifecycle fact. `desired.json`, never these pointers,
/// remains the durable connection authority.
pub enum CompatibilityPointerTarget {
    RequestedConnection { profile_id: String },
    Connected { profile_id: String },
    Disconnected { prune_missing: bool },
}

/// One fully validated compatibility-pointer replacement. The payload remains
/// private and is released only to the fixed private-store transaction layer.
pub struct PrivatePointerMutation {
    payload: Vec<u8>,
    pub changed: bool,
    pub pruned: usize,
}

impl PrivatePointerMutation {
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
}

/// Fully validated private replacement plus bounded public refresh counts.
pub struct PrivateSubscriptionMutation {
    payload: Vec<u8>,
    pub changed: bool,
    pub counts: SubscriptionMutationCounts,
}

impl PrivateSubscriptionMutation {
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
}

/// Capture the exact fields which make a remote refresh stale. Name changes
/// and unrelated store mutations are intentionally absent so they can be
/// preserved when the final commit re-reads the latest store.
pub fn prepare_subscription_refresh(
    input: &str,
    subscription_id: &str,
) -> Result<SubscriptionRefreshSnapshot, PrivateStoreError> {
    let store = parse_private_store(input)?;
    let subscription = store
        .subscriptions
        .iter()
        .find(|subscription| subscription.id == subscription_id)
        .ok_or(PrivateStoreError::SubscriptionNotFound)?;
    Ok(SubscriptionRefreshSnapshot {
        subscription_id: subscription.id.clone(),
        url: subscription.url.clone(),
        updated_at: subscription.updated_at,
    })
}

/// Capture every subscription refresh identity in canonical store order.
/// An empty store is a valid empty snapshot and requires no later write.
pub fn prepare_subscription_refresh_batch(
    input: &str,
) -> Result<SubscriptionRefreshBatchSnapshot, PrivateStoreError> {
    let store = parse_private_store(input)?;
    Ok(SubscriptionRefreshBatchSnapshot {
        complete_set: true,
        subscriptions: store
            .subscriptions
            .into_iter()
            .map(|subscription| SubscriptionRefreshSnapshot {
                subscription_id: subscription.id,
                url: subscription.url,
                updated_at: subscription.updated_at,
            })
            .collect(),
    })
}

/// Capture exactly one existing feed for the same supervised transaction.
/// The target stays private; an absent target is never an empty success.
pub fn prepare_selected_subscription_refresh_batch(
    input: &str,
    subscription_id: &str,
) -> Result<SubscriptionRefreshBatchSnapshot, PrivateStoreError> {
    Ok(SubscriptionRefreshBatchSnapshot {
        subscriptions: vec![prepare_subscription_refresh(input, subscription_id)?],
        complete_set: false,
    })
}

/// Apply one already-fetched feed to the latest complete store. The snapshot
/// rejects deletion, URL replacement and a competing refresh (`updatedAt`),
/// while a concurrent subscription rename and unrelated latest-store changes
/// are retained. No partial payload is returned on failure.
pub fn apply_subscription_refresh(
    input: &str,
    snapshot: SubscriptionRefreshSnapshot,
    entries: Vec<IncomingSubscriptionProfile>,
    updated_at: u64,
    skipped: usize,
) -> Result<(PrivateSubscriptionMutation, SubscriptionRefreshCounts), PrivateStoreError> {
    if entries
        .len()
        .checked_add(skipped)
        .is_none_or(|total| total > MAX_SUBSCRIPTION_ENTRIES)
    {
        return Err(PrivateStoreError::SubscriptionSync(
            SyncError::TooManyEntries,
        ));
    }
    let mut store = parse_private_store(input)?;
    let subscription = store
        .subscriptions
        .iter()
        .find(|subscription| subscription.id == snapshot.subscription_id)
        .ok_or(PrivateStoreError::SubscriptionChanged)?;
    if subscription.url != snapshot.url || subscription.updated_at != snapshot.updated_at {
        return Err(PrivateStoreError::SubscriptionChanged);
    }
    // `updatedAt` is also the optimistic refresh token. Wall clocks can have
    // millisecond collisions or move backwards, so every successful native
    // refresh must advance it monotonically or fail closed at exhaustion.
    let updated_at = snapshot
        .updated_at
        .checked_add(1)
        .ok_or(PrivateStoreError::InvalidTimestamp)?
        .max(updated_at);
    let counts =
        sync_private_subscription(&mut store, &snapshot.subscription_id, entries, skipped > 0)?;
    store
        .subscriptions
        .iter_mut()
        .find(|subscription| subscription.id == snapshot.subscription_id)
        .ok_or(PrivateStoreError::SubscriptionChanged)?
        .updated_at = updated_at;
    store.normalize_document()?;
    let candidate = store.private_payload()?;
    let candidate = std::str::from_utf8(&candidate).map_err(|_| PrivateStoreError::InvalidJson)?;
    let validated = parse_private_store(candidate)?;
    let mutation = PrivateSubscriptionMutation {
        payload: validated.private_payload()?,
        changed: true,
        counts: public_counts(counts),
    };
    Ok((
        mutation,
        SubscriptionRefreshCounts {
            added: counts.added,
            removed: counts.removed,
            stale: counts.stale,
            total: counts.total,
            skipped,
        },
    ))
}

/// Apply the captured feeds to one latest complete store. For refresh-all the
/// entire ordered set is revalidated; selected refresh validates its exact
/// captured identity. Captured feeds receive one monotonic timestamp, and no
/// partial payload is returned if any feed or aggregate count is invalid.
pub fn apply_subscription_refresh_batch(
    input: &str,
    snapshot: SubscriptionRefreshBatchSnapshot,
    updates: Vec<SubscriptionRefreshBatchEntries>,
    updated_at: u64,
) -> Result<(PrivateSubscriptionMutation, SubscriptionRefreshCounts), PrivateStoreError> {
    if snapshot.subscriptions.len() != updates.len() {
        return Err(PrivateStoreError::SubscriptionChanged);
    }
    let mut store = parse_private_store(input)?;
    let identity_matches = |current: &PrivateSubscription,
                            captured: &SubscriptionRefreshSnapshot| {
        current.id == captured.subscription_id
            && current.url == captured.url
            && current.updated_at == captured.updated_at
    };
    let matches = if snapshot.complete_set {
        store.subscriptions.len() == snapshot.subscriptions.len()
            && store
                .subscriptions
                .iter()
                .zip(&snapshot.subscriptions)
                .all(|(current, captured)| identity_matches(current, captured))
    } else {
        snapshot.subscriptions.iter().all(|captured| {
            store
                .subscriptions
                .iter()
                .any(|current| identity_matches(current, captured))
        })
    };
    if !matches {
        return Err(PrivateStoreError::SubscriptionChanged);
    }

    if snapshot.subscriptions.is_empty() {
        let payload = store.private_payload()?;
        return Ok((
            PrivateSubscriptionMutation {
                payload,
                changed: false,
                counts: SubscriptionMutationCounts {
                    added: 0,
                    removed: 0,
                    stale: 0,
                    total: 0,
                },
            },
            SubscriptionRefreshCounts {
                added: 0,
                removed: 0,
                stale: 0,
                total: 0,
                skipped: 0,
            },
        ));
    }

    let monotonic_floor = snapshot
        .subscriptions
        .iter()
        .try_fold(updated_at, |candidate, captured| {
            captured
                .updated_at
                .checked_add(1)
                .map(|next| candidate.max(next))
        })
        .ok_or(PrivateStoreError::InvalidTimestamp)?;
    let mut totals = SubscriptionRefreshCounts {
        added: 0,
        removed: 0,
        stale: 0,
        total: 0,
        skipped: 0,
    };

    for (captured, update) in snapshot.subscriptions.into_iter().zip(updates) {
        if update
            .entries
            .len()
            .checked_add(update.skipped)
            .is_none_or(|total| total > MAX_SUBSCRIPTION_ENTRIES)
        {
            return Err(PrivateStoreError::SubscriptionSync(
                SyncError::TooManyEntries,
            ));
        }
        let counts = sync_private_subscription(
            &mut store,
            &captured.subscription_id,
            update.entries,
            update.skipped > 0,
        )?;
        store
            .subscriptions
            .iter_mut()
            .find(|subscription| subscription.id == captured.subscription_id)
            .ok_or(PrivateStoreError::SubscriptionChanged)?
            .updated_at = monotonic_floor;
        totals.added = totals
            .added
            .checked_add(counts.added)
            .ok_or(PrivateStoreError::InvalidShape)?;
        totals.removed = totals
            .removed
            .checked_add(counts.removed)
            .ok_or(PrivateStoreError::InvalidShape)?;
        totals.stale = totals
            .stale
            .checked_add(counts.stale)
            .ok_or(PrivateStoreError::InvalidShape)?;
        totals.total = totals
            .total
            .checked_add(counts.total)
            .ok_or(PrivateStoreError::InvalidShape)?;
        totals.skipped = totals
            .skipped
            .checked_add(update.skipped)
            .ok_or(PrivateStoreError::InvalidShape)?;
    }

    store.normalize_document()?;
    let candidate = store.private_payload()?;
    let candidate = std::str::from_utf8(&candidate).map_err(|_| PrivateStoreError::InvalidJson)?;
    let validated = parse_private_store(candidate)?;
    Ok((
        PrivateSubscriptionMutation {
            payload: validated.private_payload()?,
            changed: true,
            counts: SubscriptionMutationCounts {
                added: totals.added,
                removed: totals.removed,
                stale: totals.stale,
                total: totals.total,
            },
        },
        totals,
    ))
}

/// Explicit local routing editor data; destinations must not enter diagnostics.
/// No Debug/Clone/serialization implementation for the private wrapper.
pub struct PrivateCustomRules {
    value: Value,
}

impl PrivateCustomRules {
    #[must_use]
    pub fn private_ui_value(self) -> Value {
        self.value
    }
}

/// Validated private store. Never derive `Debug`, `Clone`, or serialization.
pub struct PrivateStore {
    document: Value,
    version: u8,
    profiles: Vec<PrivateProfile>,
    subscriptions: Vec<PrivateSubscription>,
    active_id: String,
    last_id: String,
    routing_preset: String,
    custom_rules: Vec<CustomRule>,
    rules_updated_at: u64,
    startup: StartupState,
    startup_configured: bool,
    onboarding_complete: bool,
}

fn object(value: &Value) -> Result<&Map<String, Value>, PrivateStoreError> {
    value.as_object().ok_or(PrivateStoreError::InvalidShape)
}

fn array<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a [Value], PrivateStoreError> {
    object
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or(PrivateStoreError::InvalidShape)
}

fn required_string<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a str, PrivateStoreError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or(PrivateStoreError::InvalidShape)
}

fn optional_string<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    default: &'a str,
) -> Result<&'a str, PrivateStoreError> {
    object
        .get(key)
        .map(|value| value.as_str().ok_or(PrivateStoreError::InvalidShape))
        .unwrap_or(Ok(default))
}

fn optional_bool(
    object: &Map<String, Value>,
    key: &str,
    default: bool,
) -> Result<bool, PrivateStoreError> {
    object
        .get(key)
        .map(|value| value.as_bool().ok_or(PrivateStoreError::InvalidShape))
        .unwrap_or(Ok(default))
}

fn optional_u64(
    object: &Map<String, Value>,
    key: &str,
    default: u64,
) -> Result<u64, PrivateStoreError> {
    object
        .get(key)
        .map(|value| value.as_u64().ok_or(PrivateStoreError::InvalidTimestamp))
        .unwrap_or(Ok(default))
}

fn canonical_name(value: &str) -> bool {
    let cleaned = value
        .chars()
        .filter(|character| !matches!(*character as u32, 0..=31 | 127))
        .collect::<String>();
    let cleaned = cleaned.trim();
    !cleaned.is_empty() && cleaned.chars().count() <= MAX_NAME_CHARS && cleaned == value
}

fn clean_mutation_name(value: &str) -> Result<String, PrivateStoreError> {
    let cleaned = value
        .chars()
        .filter(|character| !matches!(*character as u32, 0..=31 | 127))
        .collect::<String>();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || cleaned.chars().count() > MAX_NAME_CHARS {
        return Err(PrivateStoreError::InvalidName);
    }
    Ok(cleaned.to_owned())
}

fn public_yaml_scalar<'a>(line: &'a str, key: &str, allowed: &[&str]) -> Option<&'a str> {
    let (candidate, value) = line.split_once(':')?;
    if candidate.trim() != key {
        return None;
    }
    let value = value.trim();
    let value = match value.as_bytes() {
        [b'\'', .., b'\''] | [b'"', .., b'"'] if value.len() >= 2 => &value[1..value.len() - 1],
        [b'\'', ..] | [b'"', ..] | [.., b'\''] | [.., b'"'] => return None,
        _ => value,
    };
    allowed.contains(&value).then_some(value)
}

fn equivalent_legacy_config(expected: &str, actual: &str) -> bool {
    if expected == actual {
        return true;
    }
    let expected = expected.lines().collect::<Vec<_>>();
    let actual = actual.lines().collect::<Vec<_>>();
    expected.len() == actual.len()
        && expected.iter().zip(actual).all(|(left, right)| {
            left == &right
                || [
                    ("type", &["vless", "trojan", "hysteria2", "tuic"] as &[&str]),
                    (
                        "network",
                        &["tcp", "ws", "grpc", "h2", "http", "xhttp"] as &[&str],
                    ),
                ]
                .into_iter()
                .any(|(key, allowed)| {
                    public_yaml_scalar(left, key, allowed)
                        .zip(public_yaml_scalar(right, key, allowed))
                        .is_some_and(|(left, right)| left == right)
                })
        })
}

fn protocol(value: &str) -> Option<Protocol> {
    match value {
        "vless" => Some(Protocol::Vless),
        "trojan" => Some(Protocol::Trojan),
        "hysteria2" => Some(Protocol::Hysteria2),
        "tuic" => Some(Protocol::Tuic),
        _ => None,
    }
}

/// Parse and normalize a legacy v1-v3 or typed v4/v5 store in memory.
/// URI-only legacy reads retain their historical v3 normalization. V4 is
/// sticky after explicit native insertion; no startup migration or I/O occurs.
pub fn parse_private_store(input: &str) -> Result<PrivateStore, PrivateStoreError> {
    if input.len() > MAX_PRIVATE_STORE_BYTES {
        return Err(PrivateStoreError::TooLarge);
    }
    let value: Value = serde_json::from_str(input).map_err(|_| PrivateStoreError::InvalidJson)?;
    let root = object(&value)?;
    let version = root
        .get("version")
        .map(|value| value.as_u64().ok_or(PrivateStoreError::InvalidShape))
        .unwrap_or(Ok(1))?;
    let version = u8::try_from(version).map_err(|_| PrivateStoreError::InvalidShape)?;
    if !(1..=5).contains(&version) {
        return Err(PrivateStoreError::Store(StoreError::UnsupportedVersion));
    }

    // Preserve historical v1-v3 semantics; validate v4 original bytes strictly.
    let value = if version >= 4 {
        parse_unique_private_json(input).map_err(|_| PrivateStoreError::InvalidJson)?
    } else {
        value
    };
    let root = object(&value)?;

    dns::validate(root.get("dnsPreset"))?;
    let subscription_values = root
        .get("subscriptions")
        .map(|value| {
            value
                .as_array()
                .map(Vec::as_slice)
                .ok_or(PrivateStoreError::InvalidShape)
        })
        .unwrap_or(Ok(&[]))?;
    if subscription_values.len() > MAX_SUBSCRIPTIONS {
        return Err(PrivateStoreError::Store(StoreError::TooManySubscriptions));
    }
    let mut subscription_states = Vec::with_capacity(subscription_values.len());
    let mut subscriptions = Vec::with_capacity(subscription_values.len());
    let mut subscription_urls = BTreeSet::new();
    for value in subscription_values {
        let record = object(value)?;
        let id = required_string(record, "id")?;
        let name = required_string(record, "name")?;
        let url = required_string(record, "url")?;
        if !canonical_name(name) {
            return Err(PrivateStoreError::InvalidName);
        }
        if !valid_subscription_url(url) {
            return Err(PrivateStoreError::InvalidSubscriptionUrl);
        }
        if !subscription_urls.insert(url) {
            return Err(PrivateStoreError::DuplicateSubscriptionUrl);
        }
        let updated_at = optional_u64(record, "updatedAt", 0)?;
        schedule::validate(record.get("refreshSchedule"))?;
        subscription_states.push(SubscriptionState { id: id.to_owned() });
        subscriptions.push(PrivateSubscription {
            id: id.to_owned(),
            name: name.to_owned(),
            url: url.to_owned(),
            updated_at,
        });
    }

    let profile_values = array(root, "profiles")?;
    if profile_values.len() > MAX_PROFILES {
        return Err(PrivateStoreError::Store(StoreError::TooManyProfiles));
    }
    let mut profile_states = Vec::with_capacity(profile_values.len());
    let mut profiles = Vec::with_capacity(profile_values.len());
    for value in profile_values {
        let record = object(value)?;
        let id = required_string(record, "id")?;
        let name = required_string(record, "name")?;
        if version >= 4
            && subscriptions
                .iter()
                .any(|subscription| subscription.id == id)
        {
            return Err(PrivateStoreError::InvalidShape);
        }
        if !canonical_name(name) {
            return Err(PrivateStoreError::InvalidName);
        }
        let credential = PrivateProfileCredential::parse_row(record, version)?;
        let subscription_id = optional_string(record, "subscriptionId", "")?;
        let subscription_key = optional_string(record, "subscriptionKey", "")?;
        let missing = optional_bool(record, "missing", false)?;
        let favorite = optional_bool(record, "favorite", false)?;
        profile_states.push(ProfileState {
            id: id.to_owned(),
            subscription_id: subscription_id.to_owned(),
            subscription_key: subscription_key.to_owned(),
            missing,
            favorite,
        });
        profiles.push(PrivateProfile {
            id: id.to_owned(),
            name: name.to_owned(),
            credential,
            subscription_id: subscription_id.to_owned(),
            subscription_key: subscription_key.to_owned(),
            missing,
            favorite,
        });
    }

    let mut custom_rules = Vec::new();
    let mut custom_rule_pairs = BTreeSet::new();
    if let Some(value) = root.get("customRules") {
        let values = value.as_array().ok_or(PrivateStoreError::InvalidShape)?;
        if values.len() > crate::routing::MAX_CUSTOM_RULES {
            return Err(PrivateStoreError::Routing(RoutingError::TooManyRules));
        }
        for value in values {
            let record = object(value)?;
            let id = required_string(record, "id")?;
            if !valid_record_id(id) {
                return Err(PrivateStoreError::InvalidShape);
            }
            let kind = required_string(record, "kind")?;
            let action = required_string(record, "action")?;
            let value = required_string(record, "value")?;
            let rule =
                CustomRule::parse(kind, action, value).map_err(PrivateStoreError::Routing)?;
            if rule.value != value {
                return Err(PrivateStoreError::InvalidShape);
            }
            if !custom_rule_pairs.insert((kind, value)) {
                return Err(PrivateStoreError::Routing(RoutingError::DuplicateRule));
            }
            custom_rules.push(rule);
        }
    }
    let rules_updated_at = optional_u64(root, "rulesUpdatedAt", 0)?;

    let startup = root
        .get("startup")
        .map(object)
        .transpose()?
        .map(|startup| {
            Ok(StartupState {
                enabled: startup
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or(PrivateStoreError::InvalidShape)?,
                target: required_string(startup, "target")?.to_owned(),
                profile_id: optional_string(startup, "profileId", "")?.to_owned(),
                mode: required_string(startup, "mode")?.to_owned(),
            })
        })
        .transpose()?;
    let startup_configured = root
        .get("startupConfigured")
        .map(|value| value.as_bool().ok_or(PrivateStoreError::InvalidShape))
        .transpose()?;
    let onboarding_complete = root
        .get("onboardingComplete")
        .map(|value| value.as_bool().ok_or(PrivateStoreError::InvalidShape))
        .transpose()?;
    let input = StoreStateInput {
        version,
        profiles: profile_states,
        subscriptions: subscription_states,
        active_id: optional_string(root, "activeId", "")?.to_owned(),
        last_id: optional_string(root, "lastId", "")?.to_owned(),
        routing_preset: root
            .get("routingPreset")
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or(PrivateStoreError::InvalidShape)
            })
            .transpose()?,
        startup,
        startup_configured,
        onboarding_complete,
    };
    let normalized = match version {
        5 => normalize_subscription_store_state(input),
        4 => normalize_candidate_store_state(input),
        _ => normalize_store_state(input),
    }
    .map_err(PrivateStoreError::Store)?;
    let mut store = PrivateStore {
        document: value,
        version: normalized.version,
        profiles,
        subscriptions,
        active_id: normalized.active_id,
        last_id: normalized.last_id,
        routing_preset: normalized.routing_preset,
        custom_rules,
        rules_updated_at,
        startup: normalized.startup,
        startup_configured: normalized.startup_configured,
        onboarding_complete: normalized.onboarding_complete,
    };
    if store.profiles.iter().any(|profile| {
        profile.id == store.active_id && profile.credential.compatibility_issue().is_some()
    }) {
        return Err(PrivateStoreError::InvalidShape);
    }
    if store.version == 5 {
        store.startup_preferences().validate()?;
    }
    store.normalize_document()?;
    Ok(store)
}

/// Existing schema-3/4/5 snapshot admission without duplicate collapse, extension
/// interpretation, default insertion or stale-pointer/startup repair. Reuses
/// the portable backup's strict shape and semantic equality validator.
pub fn validate_existing_store_without_repair(
    input: &str,
) -> Result<PrivateStore, PrivateStoreError> {
    backup_candidate::validate(input.as_bytes()).map_err(|_| PrivateStoreError::InvalidShape)?;
    parse_private_store(input)
}

impl PrivateStore {
    /// Canonical private profile probe snapshot. Missing records are never
    /// executed, and selecting a removed/missing ID cannot fall back to all.
    pub fn into_profile_probe_profiles(
        self,
        profile_id: Option<&str>,
    ) -> Result<Vec<(String, omavless_profile::canonical::CanonicalProfile)>, PrivateStoreError>
    {
        self.into_typed_profile_probe_profiles(profile_id)?
            .into_iter()
            .map(|(id, credential)| Ok((id, credential.into_uri()?)))
            .collect()
    }

    /// Complete typed worker snapshot. The legacy URI-only API refuses WG,
    /// rather than silently omitting it or manufacturing a canonical URI.
    pub fn into_typed_profile_probe_profiles(
        self,
        profile_id: Option<&str>,
    ) -> Result<Vec<(String, PrivateProfileCredential)>, PrivateStoreError> {
        if let Some(id) = profile_id {
            let profile = self
                .profiles
                .iter()
                .find(|item| item.id == id && !item.missing)
                .ok_or(PrivateStoreError::ProfileNotFound)?;
            if profile.credential.compatibility_issue().is_some() {
                return Err(PrivateStoreError::IncompatibleSubscriptionProfile);
            }
        }
        Ok(self
            .profiles
            .into_iter()
            .filter(|item| {
                !item.missing
                    && item.credential.compatibility_issue().is_none()
                    && profile_id.is_none_or(|id| item.id == id)
            })
            .map(|item| (item.id, item.credential))
            .collect())
    }
    /// Move only current members of an existing subscription into a private
    /// worker snapshot. No display names, URLs or missing records are released.
    pub fn into_subscription_probe_profiles(
        self,
        subscription_id: &str,
    ) -> Result<Vec<(String, omavless_profile::canonical::CanonicalProfile)>, PrivateStoreError>
    {
        if !self
            .subscriptions
            .iter()
            .any(|item| item.id == subscription_id)
        {
            return Err(PrivateStoreError::SubscriptionNotFound);
        }
        self.profiles
            .into_iter()
            .filter(|item| {
                item.subscription_id == subscription_id
                    && !item.missing
                    && item.credential.compatibility_issue().is_none()
            })
            .map(|item| Ok((item.id, item.credential.into_uri()?)))
            .collect::<Result<Vec<_>, PrivateStoreError>>()
    }
    /// Private redaction inputs only: never serialize, log or expose this list.
    pub fn diagnostic_private_fragments(&self) -> Vec<String> {
        fn sensitive(value: &Value, output: &mut Vec<String>) {
            match value {
                Value::Object(object) => {
                    for (key, value) in object {
                        if matches!(
                            key.as_str(),
                            "server"
                                | "servername"
                                | "sni"
                                | "uuid"
                                | "password"
                                | "public-key"
                                | "private-key"
                                | "short-id"
                                | "token"
                                | "encryption"
                                | "mldsa65-verify"
                                | "obfs-password"
                                | "privatekey"
                                | "publickey"
                                | "presharedkey"
                                | "endpoint"
                                | "address"
                                | "dns"
                                | "headerprotectionkey"
                        ) && let Some(text) = value.as_str().filter(|text| !text.is_empty())
                        {
                            output.push(text.to_owned());
                        }
                        sensitive(value, output);
                    }
                }
                Value::Array(items) => {
                    for item in items {
                        sensitive(item, output);
                    }
                }
                _ => (),
            }
        }
        let mut output = Vec::new();
        for profile in &self.profiles {
            output.extend([
                profile.id.clone(),
                profile.name.clone(),
                profile
                    .credential
                    .private_input()
                    .expect("validated credential"),
            ]);
            sensitive(&profile.credential.private_diagnostic_model(), &mut output);
            output.extend(profile.credential.native_private_fragments());
        }
        for subscription in &self.subscriptions {
            output.extend([
                subscription.id.clone(),
                subscription.name.clone(),
                subscription.url.clone(),
            ]);
        }
        output.retain(|text| !text.is_empty());
        output.sort_by_key(|text| std::cmp::Reverse(text.len()));
        output.dedup();
        output
    }

    pub fn check_route_fast_paths(
        &self,
        mode: &str,
        connected: bool,
        query: &str,
    ) -> Result<Option<crate::route_check::PrivateRouteCheck>, crate::routing::RoutingError> {
        crate::route_check::check_fast_paths(mode, connected, &self.custom_rules, query)
    }

    /// Project only the accepted editor fields, never the raw store or unknown
    /// extension fields. Original order and stable IDs are preserved.
    #[must_use]
    pub fn custom_rules_for_editor(&self) -> PrivateCustomRules {
        let rules = self.document["customRules"]
            .as_array()
            .expect("normalized custom rules");
        PrivateCustomRules {
            value: serde_json::json!({"version":1,"rules":rules.iter().map(|rule| {
                serde_json::json!({"id":rule["id"],"kind":rule["kind"],
                    "value":rule["value"],"action":rule["action"]})
            }).collect::<Vec<_>>() }),
        }
    }

    /// Confirm against this validated private snapshot; never accept duplicate
    /// status or subscription URLs supplied by the importing client.
    pub fn preview_import(
        &self,
        input: &str,
    ) -> Result<crate::import::ImportPreview, crate::import::ImportPreviewError> {
        let urls = self
            .subscriptions
            .iter()
            .map(|item| item.url.clone())
            .collect::<Vec<_>>();
        crate::import::preview_import(input, &urls)
    }

    fn normalize_document(&mut self) -> Result<(), PrivateStoreError> {
        let root = self
            .document
            .as_object_mut()
            .ok_or(PrivateStoreError::InvalidShape)?;
        root.insert("version".to_owned(), Value::from(self.version));
        root.insert("activeId".to_owned(), Value::from(self.active_id.clone()));
        root.insert("lastId".to_owned(), Value::from(self.last_id.clone()));
        root.insert(
            "routingPreset".to_owned(),
            Value::from(self.routing_preset.clone()),
        );
        if self.version < 4 || root.contains_key("rulesUpdatedAt") || self.rules_updated_at != 0 {
            root.insert(
                "rulesUpdatedAt".to_owned(),
                Value::from(self.rules_updated_at),
            );
        }
        if self.version < 4 || root.contains_key("startupConfigured") {
            root.insert(
                "startupConfigured".to_owned(),
                Value::from(self.startup_configured),
            );
        }
        if self.version < 4 || root.contains_key("onboardingComplete") {
            root.insert(
                "onboardingComplete".to_owned(),
                Value::from(self.onboarding_complete),
            );
        }
        root.entry("customRules".to_owned())
            .or_insert_with(|| Value::Array(Vec::new()));

        let subscription_values = root
            .entry("subscriptions".to_owned())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or(PrivateStoreError::InvalidShape)?;
        if subscription_values.len() != self.subscriptions.len() {
            return Err(PrivateStoreError::InvalidShape);
        }
        for (value, subscription) in subscription_values.iter_mut().zip(&self.subscriptions) {
            let record = value
                .as_object_mut()
                .ok_or(PrivateStoreError::InvalidShape)?;
            record.insert("name".to_owned(), Value::from(subscription.name.clone()));
            record.insert("url".to_owned(), Value::from(subscription.url.clone()));
            if self.version < 4 || subscription.updated_at != 0 || record.contains_key("updatedAt")
            {
                record.insert("updatedAt".to_owned(), Value::from(subscription.updated_at));
            }
        }

        let profile_values = root
            .get_mut("profiles")
            .and_then(Value::as_array_mut)
            .ok_or(PrivateStoreError::InvalidShape)?;
        if profile_values.len() != self.profiles.len() {
            return Err(PrivateStoreError::InvalidShape);
        }
        for (value, profile) in profile_values.iter_mut().zip(&self.profiles) {
            let record = value
                .as_object_mut()
                .ok_or(PrivateStoreError::InvalidShape)?;
            record.insert("name".to_owned(), Value::from(profile.name.clone()));
            profile.credential.write_fields(record)?;
            if self.version < 4 || profile.favorite || record.contains_key("favorite") {
                record.insert("favorite".to_owned(), Value::from(profile.favorite));
            }
            if profile.subscription_id.is_empty() {
                for key in ["subscriptionId", "subscriptionKey", "missing"] {
                    record.remove(key);
                }
            } else {
                record.insert(
                    "subscriptionId".to_owned(),
                    Value::from(profile.subscription_id.clone()),
                );
                record.insert(
                    "subscriptionKey".to_owned(),
                    Value::from(profile.subscription_key.clone()),
                );
                if self.version < 4 || profile.missing || record.contains_key("missing") {
                    record.insert("missing".to_owned(), Value::from(profile.missing));
                }
            }
        }

        // V4 retains validated extension fields, including startup extensions.
        // Legacy normalization remains unchanged for v1-v3 inputs.
        let mut startup = if self.version >= 4 {
            root.get("startup")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default()
        } else {
            Map::new()
        };
        startup.insert("enabled".into(), self.startup.enabled.into());
        startup.insert("target".into(), self.startup.target.clone().into());
        startup.insert("profileId".into(), self.startup.profile_id.clone().into());
        startup.insert("mode".into(), self.startup.mode.clone().into());
        root.insert("startup".into(), Value::Object(startup));
        Ok(())
    }

    fn private_payload(&self) -> Result<Vec<u8>, PrivateStoreError> {
        let mut payload = serde_json::to_vec_pretty(&self.document)
            .map_err(|_| PrivateStoreError::InvalidJson)?;
        payload.push(b'\n');
        if payload.len() > MAX_PRIVATE_STORE_BYTES {
            return Err(PrivateStoreError::TooLarge);
        }
        Ok(payload)
    }

    #[must_use]
    pub fn projection(&self) -> StoreProjection {
        let mut counts = [0_usize; 6];
        for profile in &self.profiles {
            let index = match profile.credential.family() {
                ImportFamily::Vless => 0,
                ImportFamily::Trojan => 1,
                ImportFamily::Hysteria2 => 2,
                ImportFamily::Tuic => 3,
                ImportFamily::WireGuard => 4,
                ImportFamily::AmneziaWg => 5,
                ImportFamily::Unsupported => continue,
            };
            counts[index] += 1;
        }
        StoreProjection {
            version: self.version,
            profile_count: self.profiles.len(),
            subscription_count: self.subscriptions.len(),
            vless_count: counts[0],
            trojan_count: counts[1],
            hysteria2_count: counts[2],
            tuic_count: counts[3],
            wireguard_count: counts[4],
            amneziawg_count: counts[5],
            active_present: !self.active_id.is_empty(),
            last_present: !self.last_id.is_empty(),
            routing_preset: self.routing_preset.clone(),
            custom_rule_count: self.custom_rules.len(),
            startup_configured: self.startup_configured,
            onboarding_complete: self.onboarding_complete,
        }
    }

    /// Project only metadata required by local profile/subscription list
    /// clients. Reusable connection and subscription credentials are never
    /// copied into the returned value.
    #[must_use]
    pub fn list_projection(&self) -> StoreListProjection {
        let profiles = self
            .profiles
            .iter()
            .map(|profile| ProfileListItem {
                id: profile.id.clone(),
                name: profile.name.clone(),
                protocol: profile.credential.family(),
                compatibility_issue: profile.credential.compatibility_issue(),
                subscription_id: profile.subscription_id.clone(),
                missing: profile.missing,
                favorite: profile.favorite,
            })
            .collect();
        let subscriptions = self
            .subscriptions
            .iter()
            .map(|subscription| {
                let managed = self
                    .profiles
                    .iter()
                    .filter(|profile| profile.subscription_id == subscription.id);
                let profile_count = managed.clone().count();
                let stale_count = managed.filter(|profile| profile.missing).count();
                SubscriptionListItem {
                    id: subscription.id.clone(),
                    name: subscription.name.clone(),
                    updated_at: subscription.updated_at,
                    profile_count,
                    stale_count,
                }
            })
            .collect();
        StoreListProjection {
            profiles,
            subscriptions,
            last_profile_id: self.last_id.clone(),
        }
    }

    /// Release one validated subscription's editor fields. Callers must keep
    /// the result off argv, logs, diagnostics, and ordinary list/status data.
    pub fn subscription_edit_input(
        &self,
        subscription_id: &str,
    ) -> Result<SubscriptionEditInput, PrivateStoreError> {
        let subscription = self
            .subscriptions
            .iter()
            .find(|subscription| subscription.id == subscription_id)
            .ok_or(PrivateStoreError::SubscriptionNotFound)?;
        Ok(SubscriptionEditInput {
            name: subscription.name.clone(),
            url: subscription.url.clone(),
        })
    }

    /// Release the selected stored link verbatim, including managed profiles.
    /// Destination selection, QR encoding and private file writes belong to
    /// the explicit frontend action, never to a generic daemon file API.
    pub fn profile_export(
        &self,
        profile_id: &str,
    ) -> Result<PrivateProfileExport, PrivateStoreError> {
        let profile = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .ok_or(PrivateStoreError::ProfileNotFound)?;
        match &profile.credential {
            PrivateProfileCredential::Uri { original_uri, .. }
            | PrivateProfileCredential::BlockedUri { original_uri, .. } => {
                Ok(PrivateProfileExport {
                    uri: original_uri.clone(),
                })
            }
            PrivateProfileCredential::WireGuard(_) => {
                Err(PrivateStoreError::TypedCredentialRequired)
            }
        }
    }

    /// Explicit typed credential release for a separately admitted same-user
    /// export boundary. Native WG/AWG material is never labelled as a URI.
    pub fn profile_credential_export(
        &self,
        profile_id: &str,
    ) -> Result<PrivateCredentialExport, PrivateStoreError> {
        self.profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .ok_or(PrivateStoreError::ProfileNotFound)?
            .credential
            .private_export()
    }

    pub fn selected_wireguard_flavor(
        &self,
        profile_id: &str,
    ) -> Result<Option<omavless_profile::wireguard::WireGuardFlavor>, PrivateStoreError> {
        let profile = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .ok_or(PrivateStoreError::ProfileNotFound)?;
        Ok(match &profile.credential {
            PrivateProfileCredential::Uri { .. } | PrivateProfileCredential::BlockedUri { .. } => {
                None
            }
            PrivateProfileCredential::WireGuard(profile) => Some(profile.facts().flavor),
        })
    }

    /// Execution compatibility is derived from the actual selected credential,
    /// never from a client-supplied family label. Data access is not permission.
    pub fn managed_connection_compatibility(
        &self,
        profile_id: &str,
    ) -> Result<(), PrivateStoreError> {
        let profile = self
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .ok_or(PrivateStoreError::ProfileNotFound)?;
        match &profile.credential {
            PrivateProfileCredential::Uri { .. } => Ok(()),
            PrivateProfileCredential::BlockedUri { .. } => {
                Err(PrivateStoreError::IncompatibleSubscriptionProfile)
            }
            PrivateProfileCredential::WireGuard(profile) => profile
                .managed_compatibility()
                .map_err(|_| PrivateStoreError::TypedCredentialRequired),
        }
    }

    /// An unconfirmed v5 row can still identify an already owned connection.
    /// A newly requested connection needs a current server.
    fn requested_connection_available(&self, profile_id: &str) -> Result<(), PrivateStoreError> {
        let profile = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .ok_or(PrivateStoreError::ProfileNotFound)?;
        if profile.credential.compatibility_issue().is_some() {
            return Err(PrivateStoreError::IncompatibleSubscriptionProfile);
        }
        if self.version == 5 && profile.missing {
            return Err(PrivateStoreError::ProfileNotFound);
        }
        Ok(())
    }

    pub fn profile_details(
        &self,
        profile_id: &str,
    ) -> Result<PrivateProfileDetails, PrivateStoreError> {
        let profile = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .ok_or(PrivateStoreError::ProfileNotFound)?;
        // Reuse the already validated canonical model, not a second URI parser.
        // Reconstruct an allowlisted projection instead of removing known secrets.
        if profile.credential.compatibility_issue().is_some() {
            return Err(PrivateStoreError::IncompatibleSubscriptionProfile);
        }
        let preview = profile.credential.private_preview();
        let field = |key: &str, max: usize| -> Result<String, PrivateStoreError> {
            let value = preview[key]
                .as_str()
                .ok_or(PrivateStoreError::InvalidShape)?;
            if value.len() > max || value.chars().any(char::is_control) {
                return Err(PrivateStoreError::InvalidShape);
            }
            Ok(value.to_owned())
        };
        let host = field("server", 1012)?;
        let port = preview["port"]
            .as_u64()
            .filter(|port| (1..=65535).contains(port))
            .ok_or(PrivateStoreError::InvalidShape)?;
        Ok(PrivateProfileDetails {
            value: serde_json::json!({
                "version":1, "name":profile.name,
                "protocol":field("protocol", 16)?,
                "server":format!("{host}:{port}"),
                "transport":field("transport", 32)?,
                "security":field("security", 16)?,
                "sni":field("sni", 1012)?,
            }),
        })
    }

    /// Match standalone replacement admission; subscription credentials are
    /// managed through the subscription action instead.
    pub fn profile_edit_input(
        &self,
        profile_id: &str,
    ) -> Result<ProfileEditInput, PrivateStoreError> {
        let profile = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .ok_or(PrivateStoreError::ProfileNotFound)?;
        if !profile.subscription_id.is_empty() {
            return Err(PrivateStoreError::SubscribedProfile);
        }
        Ok(ProfileEditInput {
            name: profile.name.clone(),
            input: profile.credential.private_input()?,
        })
    }

    /// Return the opaque active record identifier for trusted runtime
    /// migration code. This is never a profile URI and does not expose the
    /// corresponding endpoint or credentials.
    #[must_use]
    pub fn active_profile_id(&self) -> Option<&str> {
        (!self.active_id.is_empty()).then_some(self.active_id.as_str())
    }

    /// Render one internal profile into a complete private Mihomo config.
    pub fn prepare_config(
        &self,
        profile_id: &str,
        template: &str,
        controller_socket: &str,
    ) -> Result<String, PrivateStoreError> {
        let profile = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .ok_or(PrivateStoreError::ProfileNotFound)?;
        let rendered = profile
            .credential
            .render_mihomo_proxy(&profile.name, None)?;
        assemble_runtime_config(template, &rendered, controller_socket, &self.custom_rules)
            .map_err(PrivateStoreError::Config)
    }

    /// Render one internal profile for an explicit connection mode without
    /// mutating the stored routing preference or private profile store.
    pub fn prepare_config_mode(
        &self,
        profile_id: &str,
        template: &str,
        controller_socket: &str,
        mode: &str,
    ) -> Result<String, PrivateStoreError> {
        let template = template_with_mode(template, mode).map_err(PrivateStoreError::Routing)?;
        self.prepare_config(profile_id, &template, controller_socket)
    }

    /// Prepare the last-selected profile without exposing its opaque ID.
    pub fn prepare_last_config(
        &self,
        template: &str,
        controller_socket: &str,
    ) -> Result<String, PrivateStoreError> {
        if self.last_id.is_empty() {
            return Err(PrivateStoreError::ProfileNotFound);
        }
        self.prepare_config(&self.last_id, template, controller_socket)
    }

    /// Compare the active legacy config to the exact canonical rendering
    /// without exposing the private record ID, endpoint, name, or credentials.
    ///
    /// This is intentionally a boolean ownership fact. A missing active
    /// profile, unknown/duplicated mode, or byte mismatch is not relaxed into
    /// adoption by the R5 cutover preflight.
    pub fn active_config_matches(
        &self,
        template: &str,
        controller_socket: &str,
        active_config: &str,
    ) -> Result<bool, PrivateStoreError> {
        Ok(self
            .matched_active_mode(template, controller_socket, active_config)?
            .is_some())
    }

    /// Return only the validated mode after exact active-config comparison.
    /// Runtime readiness must not infer mode from an unverified YAML fragment.
    pub fn matched_active_mode(
        &self,
        template: &str,
        controller_socket: &str,
        active_config: &str,
    ) -> Result<Option<String>, PrivateStoreError> {
        if self.active_id.is_empty() || active_config.len() > MAX_TEMPLATE_BYTES {
            return Ok(None);
        }
        let mut mode = None;
        for line in active_config.lines() {
            if line.starts_with([' ', '\t']) {
                continue;
            }
            let Some((key, raw_value)) = line.split_once(':') else {
                continue;
            };
            if key.trim() != "mode" {
                continue;
            }
            if mode.is_some() {
                return Ok(None);
            }
            let value = raw_value
                .split_once('#')
                .map_or(raw_value, |(value, _comment)| value)
                .trim()
                .trim_matches(['\'', '"'])
                .to_ascii_lowercase();
            if !matches!(value.as_str(), "rule" | "global" | "direct") {
                return Ok(None);
            }
            mode = Some(value);
        }
        let Some(mode) = mode else {
            return Ok(None);
        };
        let expected =
            self.prepare_config_mode(&self.active_id, template, controller_socket, &mode)?;
        Ok(equivalent_legacy_config(&expected, active_config).then_some(mode))
    }
}

/// Add one explicitly named, confirmed standalone profile. The record ID must
/// come from the owner, never from a client. No implicit subscription import,
/// replacement, selection or connection is performed.
pub fn apply_profile_import(
    input: &str,
    profile_id: &str,
    name: &str,
    profile_input: &str,
) -> Result<PrivateStoreMutation, PrivateStoreError> {
    let mut store = parse_private_store(input)?;
    if !valid_record_id(profile_id)
        || store
            .profiles
            .iter()
            .any(|profile| profile.id == profile_id)
        || store
            .subscriptions
            .iter()
            .any(|subscription| subscription.id == profile_id)
    {
        return Err(PrivateStoreError::InvalidShape);
    }
    let name = clean_mutation_name(name)?;
    if store.profiles.iter().any(|profile| profile.name == name) {
        return Err(PrivateStoreError::DuplicateProfileName);
    }
    let credential = PrivateProfileCredential::parse_input(profile_input)?;
    if matches!(credential, PrivateProfileCredential::WireGuard(_)) {
        // First insertion prepares one complete v4+WG payload, never an
        // intermediate migrated write. Existing publication/lease is the owner.
        parse_unique_private_json(input).map_err(|_| PrivateStoreError::InvalidJson)?;
        store.version = store.version.max(4);
        store.document["version"] = Value::from(store.version);
    }
    let profiles = store
        .document
        .get_mut("profiles")
        .and_then(Value::as_array_mut)
        .ok_or(PrivateStoreError::InvalidShape)?;
    let mut row = Map::new();
    row.insert("id".into(), profile_id.into());
    row.insert("name".into(), name.into());
    credential.write_fields(&mut row)?;
    profiles.push(Value::Object(row));
    let candidate =
        serde_json::to_string(&store.document).map_err(|_| PrivateStoreError::InvalidJson)?;
    let validated = parse_private_store(&candidate)?;
    Ok(PrivateStoreMutation {
        payload: validated.private_payload()?,
        changed: true,
    })
}

/// Set only the allowlisted bundled preset preference; template/lifecycle work
/// is a separate compensated owner transaction.
pub fn apply_routing_preset(
    input: &str,
    preset: &str,
) -> Result<PrivateStoreMutation, PrivateStoreError> {
    if !matches!(
        preset,
        "roscomvpn-default" | "china-cn-direct" | "iran-ir-direct"
    ) {
        return Err(PrivateStoreError::InvalidShape);
    }
    let mut store = parse_private_store(input)?;
    let changed = store.document["routingPreset"] != preset;
    store.document["routingPreset"] = serde_json::json!(preset);
    Ok(PrivateStoreMutation {
        payload: store.private_payload()?,
        changed,
    })
}

/// Only the owner may call this after a completely successful live provider
/// refresh. Monotonicity prevents equal/backward clocks losing refresh identity.
pub fn apply_rule_provider_refresh_timestamp(
    input: &str,
    now: u64,
) -> Result<PrivateStoreMutation, PrivateStoreError> {
    let mut store = parse_private_store(input)?;
    let old = store.document["rulesUpdatedAt"]
        .as_u64()
        .ok_or(PrivateStoreError::InvalidTimestamp)?;
    let next = old
        .checked_add(1)
        .ok_or(PrivateStoreError::InvalidTimestamp)?
        .max(now);
    store.document["rulesUpdatedAt"] = serde_json::json!(next);
    Ok(PrivateStoreMutation {
        payload: store.private_payload()?,
        changed: true,
    })
}

/// Private custom-rule intent; generated IDs belong to the serialized owner.
pub enum CustomRuleMutation {
    Add {
        kind: String,
        action: String,
        value: String,
    },
    Delete {
        rule_id: String,
    },
}

/// Preserve Python add/delete semantics without filesystem or lifecycle effects.
pub fn apply_custom_rule_mutation(
    input: &str,
    mutation: CustomRuleMutation,
    generated_id: &str,
) -> Result<PrivateStoreMutation, PrivateStoreError> {
    let mut store = parse_private_store(input)?;
    let rules = store.document["customRules"]
        .as_array_mut()
        .ok_or(PrivateStoreError::InvalidShape)?;
    match mutation {
        CustomRuleMutation::Add {
            kind,
            action,
            value,
        } => {
            let rule =
                CustomRule::parse(&kind, &action, &value).map_err(PrivateStoreError::Routing)?;
            if rules.len() >= crate::routing::MAX_CUSTOM_RULES {
                return Err(PrivateStoreError::Routing(RoutingError::TooManyRules));
            }
            if rules
                .iter()
                .any(|existing| existing["kind"] == kind && existing["value"] == rule.value)
            {
                return Err(PrivateStoreError::Routing(RoutingError::DuplicateRule));
            }
            if !valid_record_id(generated_id) || rules.iter().any(|rule| rule["id"] == generated_id)
            {
                return Err(PrivateStoreError::InvalidShape);
            }
            rules.push(serde_json::json!({"id":generated_id,"kind":kind,"value":rule.value,"action":action}));
        }
        CustomRuleMutation::Delete { rule_id } => {
            if !valid_record_id(&rule_id) {
                return Err(PrivateStoreError::InvalidShape);
            }
            let before = rules.len();
            rules.retain(|rule| rule["id"] != rule_id);
            if before == rules.len() {
                return Err(PrivateStoreError::CustomRuleNotFound);
            }
        }
    }
    let candidate =
        serde_json::to_string(&store.document).map_err(|_| PrivateStoreError::InvalidJson)?;
    Ok(PrivateStoreMutation {
        payload: parse_private_store(&candidate)?.private_payload()?,
        changed: true,
    })
}

/// Validate, normalize and apply one profile mutation entirely in memory.
/// No partial payload is returned when any validation or size gate fails.
pub fn apply_profile_mutation(
    input: &str,
    mutation: ProfileMutation,
) -> Result<PrivateStoreMutation, PrivateStoreError> {
    let mut store = parse_private_store(input)?;
    let changed = match mutation {
        ProfileMutation::Replace {
            profile_id,
            new_name,
            new_input,
        } => {
            let name = clean_mutation_name(&new_name)?;
            let index = store
                .profiles
                .iter()
                .position(|profile| profile.id == profile_id)
                .ok_or(PrivateStoreError::ProfileNotFound)?;
            if !store.profiles[index].subscription_id.is_empty() {
                return Err(PrivateStoreError::SubscribedProfile);
            }
            if store
                .profiles
                .iter()
                .enumerate()
                .any(|(other, profile)| other != index && profile.name == name)
            {
                return Err(PrivateStoreError::DuplicateProfileName);
            }
            let credential = PrivateProfileCredential::parse_input(&new_input)?;
            if matches!(credential, PrivateProfileCredential::WireGuard(_)) {
                let row = object(&store.document["profiles"][index])?;
                if matches!(
                    store.profiles[index].credential,
                    PrivateProfileCredential::Uri { .. }
                ) && row.contains_key("wireguard")
                {
                    return Err(PrivateStoreError::InvalidShape);
                }
                if row.keys().any(|key| {
                    !["id", "name", "protocol", "uri", "wireguard", "favorite"]
                        .contains(&key.as_str())
                }) {
                    return Err(PrivateStoreError::InvalidShape);
                }
                parse_unique_private_json(input).map_err(|_| PrivateStoreError::InvalidJson)?;
                store.version = store.version.max(4);
                store.document["version"] = Value::from(store.version);
            }
            let profile = &mut store.profiles[index];
            let changed = profile.name != name
                || profile.credential.private_input()? != credential.private_input()?;
            if matches!(profile.credential, PrivateProfileCredential::WireGuard(_)) {
                store.document["profiles"][index]
                    .as_object_mut()
                    .ok_or(PrivateStoreError::InvalidShape)?
                    .remove("wireguard");
            }
            profile.name = name;
            profile.credential = credential;
            changed
        }
        ProfileMutation::Rename {
            profile_id,
            new_name,
        } => {
            let new_name = clean_mutation_name(&new_name)?;
            let index = store
                .profiles
                .iter()
                .position(|profile| profile.id == profile_id)
                .ok_or(PrivateStoreError::ProfileNotFound)?;
            if !store.profiles[index].subscription_id.is_empty() {
                return Err(PrivateStoreError::SubscribedProfile);
            }
            if store
                .profiles
                .iter()
                .enumerate()
                .any(|(other, profile)| other != index && profile.name == new_name)
            {
                return Err(PrivateStoreError::DuplicateProfileName);
            }
            let changed = store.profiles[index].name != new_name;
            store.profiles[index].name = new_name;
            changed
        }
        ProfileMutation::Favorite {
            profile_id,
            enabled,
        } => {
            let profile = store
                .profiles
                .iter_mut()
                .find(|profile| profile.id == profile_id)
                .ok_or(PrivateStoreError::ProfileNotFound)?;
            let changed = profile.favorite != enabled;
            profile.favorite = enabled;
            changed
        }
        ProfileMutation::Delete { profile_id } => {
            let index = store
                .profiles
                .iter()
                .position(|profile| profile.id == profile_id)
                .ok_or(PrivateStoreError::ProfileNotFound)?;
            if !store.profiles[index].subscription_id.is_empty() {
                return Err(PrivateStoreError::SubscribedProfile);
            }
            store.profiles.remove(index);
            store
                .document
                .get_mut("profiles")
                .and_then(Value::as_array_mut)
                .ok_or(PrivateStoreError::InvalidShape)?
                .remove(index);
            if store.active_id == profile_id {
                store.active_id.clear();
            }
            if store.last_id == profile_id {
                store.replace_removed_last();
            }
            if store.startup.profile_id == profile_id {
                store.startup.enabled = false;
                store.startup.profile_id.clear();
            }
            if store.startup.target == "last" && store.profiles.is_empty() {
                store.startup.enabled = false;
            }
            true
        }
    };
    store.disable_unavailable_startup();
    store.normalize_document()?;
    // Replacement can promote legacy v3 to strict v4. Validate the complete
    // resulting graph, not only the selected row, before releasing any bytes.
    let candidate = store.private_payload()?;
    let validated = parse_private_store(
        std::str::from_utf8(&candidate).map_err(|_| PrivateStoreError::InvalidJson)?,
    )?;
    Ok(PrivateStoreMutation {
        payload: validated.private_payload()?,
        changed,
    })
}

/// Synchronize legacy profile pointers with an already verified native
/// lifecycle outcome. This function performs no lifecycle observation itself:
/// callers must derive `target` from desired state plus owned-host evidence.
pub fn apply_compatibility_pointer_update(
    input: &str,
    target: CompatibilityPointerTarget,
) -> Result<PrivatePointerMutation, PrivateStoreError> {
    let raw: Value = serde_json::from_str(input).map_err(|_| PrivateStoreError::InvalidJson)?;
    let raw_root = object(&raw)?;
    let original_active = optional_string(raw_root, "activeId", "")?.to_owned();
    let original_last = optional_string(raw_root, "lastId", "")?.to_owned();
    let original_startup_enabled = raw_root
        .get("startup")
        .and_then(Value::as_object)
        .and_then(|startup| startup.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let original_startup_profile = raw_root
        .get("startup")
        .and_then(Value::as_object)
        .and_then(|startup| startup.get("profileId"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let mut store = parse_private_store(input)?;
    let original_profile_count = store.profiles.len();

    if let CompatibilityPointerTarget::RequestedConnection { profile_id } = &target {
        store.requested_connection_available(profile_id)?;
    }
    match target {
        CompatibilityPointerTarget::RequestedConnection { profile_id }
        | CompatibilityPointerTarget::Connected { profile_id } => {
            let profile = store
                .profiles
                .iter()
                .find(|profile| profile.id == profile_id)
                .ok_or(PrivateStoreError::ProfileNotFound)?;
            if profile.credential.compatibility_issue().is_some() {
                return Err(PrivateStoreError::IncompatibleSubscriptionProfile);
            }
            if store.version == 5 && profile.missing && store.active_id != profile_id {
                return Err(PrivateStoreError::ProfileNotFound);
            }
            store.active_id = profile_id.clone();
            store.last_id = profile_id;
        }
        CompatibilityPointerTarget::Disconnected { prune_missing } => {
            store.active_id.clear();
            // V5 may retain unmatched rows from a partial response. An
            // authoritative refresh or explicit subscription deletion removes them.
            if prune_missing && store.version < 5 {
                let values = store
                    .document
                    .get_mut("profiles")
                    .and_then(Value::as_array_mut)
                    .ok_or(PrivateStoreError::InvalidShape)?;
                let old_values = std::mem::take(values);
                *values = store
                    .profiles
                    .iter()
                    .zip(old_values)
                    .filter_map(|(profile, value)| (!profile.missing).then_some(value))
                    .collect();
                store.profiles.retain(|profile| !profile.missing);

                // An empty Last is intentional for an imported profile that
                // has never connected; only repair an existing stale pointer.
                if !original_last.is_empty()
                    && !store
                        .profiles
                        .iter()
                        .any(|profile| profile.id == store.last_id)
                {
                    store.last_id = store
                        .profiles
                        .first()
                        .map_or_else(String::new, |profile| profile.id.clone());
                }
                if !store.startup.profile_id.is_empty()
                    && !store
                        .profiles
                        .iter()
                        .any(|profile| profile.id == store.startup.profile_id)
                {
                    store.startup.enabled = false;
                    store.startup.profile_id.clear();
                }
                if store.startup.target == "last" && store.profiles.is_empty() {
                    store.startup.enabled = false;
                }
            }
        }
    }

    store.disable_unavailable_startup();
    let pruned = original_profile_count.saturating_sub(store.profiles.len());
    let changed = original_active != store.active_id
        || original_last != store.last_id
        || pruned != 0
        || original_startup_enabled != store.startup.enabled
        || original_startup_profile != store.startup.profile_id;
    store.normalize_document()?;
    let candidate = store.private_payload()?;
    let candidate_text =
        std::str::from_utf8(&candidate).map_err(|_| PrivateStoreError::InvalidJson)?;
    let validated = parse_private_store(candidate_text)?;
    Ok(PrivatePointerMutation {
        payload: if !changed && validated.version >= 4 {
            input.as_bytes().to_vec()
        } else {
            validated.private_payload()?
        },
        changed,
        pruned,
    })
}

struct PreparedSubscriptionProfile {
    desired_name: String,
    new_id: String,
    key: String,
    canonical_key: String,
    credential: PrivateProfileCredential,
}

fn exact_subscription_key(uri: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"omavless subscription URI v5\0");
    hash.update(uri.as_bytes());
    format!("{:x}", hash.finalize())
}

fn mutation_subscription_url(value: &str) -> Result<String, PrivateStoreError> {
    let value = value.trim();
    if !valid_subscription_url(value) {
        return Err(PrivateStoreError::InvalidSubscriptionUrl);
    }
    Ok(value.to_owned())
}

fn valid_generated_record_id(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            14 => byte == b'4',
            19 => matches!(byte, b'8' | b'9' | b'a' | b'b'),
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
        })
}

fn sync_private_subscription(
    store: &mut PrivateStore,
    subscription_id: &str,
    entries: Vec<IncomingSubscriptionProfile>,
    retain_unmatched: bool,
) -> Result<SyncCounts, PrivateStoreError> {
    if entries.len() > MAX_SUBSCRIPTION_ENTRIES {
        return Err(PrivateStoreError::SubscriptionSync(
            SyncError::TooManyEntries,
        ));
    }
    let mut prepared = Vec::with_capacity(entries.len());
    let mut exact_keys = BTreeSet::new();
    let mut key_counts = BTreeMap::<String, usize>::new();
    let mut needs_v5 = retain_unmatched;
    for entry in entries {
        let key = exact_subscription_key(&entry.uri);
        if !exact_keys.insert(key.clone()) {
            return Err(PrivateStoreError::SubscriptionSync(
                SyncError::DuplicateEntry,
            ));
        }
        let credential = PrivateProfileCredential::subscription_uri(entry.uri)?;
        let canonical_key = credential.subscription_identity();
        *key_counts.entry(canonical_key.clone()).or_default() += 1;
        if credential.compatibility_issue().is_some() {
            needs_v5 = true;
        }
        prepared.push(PreparedSubscriptionProfile {
            desired_name: credential.subscription_name_candidate(),
            new_id: entry.new_id,
            key,
            canonical_key,
            credential,
        });
    }
    if store.version < 5 && (needs_v5 || key_counts.values().any(|&count| count > 1)) {
        // A legacy extension cannot silently become a typed v5 field.
        if store.document["profiles"]
            .as_array()
            .is_some_and(|profiles| {
                profiles
                    .iter()
                    .any(|profile| profile.get("blockedReason").is_some())
            })
        {
            return Err(PrivateStoreError::InvalidShape);
        }
        store.version = 5;
    }

    // Match exact bytes first. A canonical match is only a legacy ID hint
    // when neither side has another candidate and no exact match exists.
    let existing = store
        .profiles
        .iter()
        .filter(|profile| profile.subscription_id == subscription_id)
        .collect::<Vec<_>>();
    let existing_keys = existing
        .iter()
        .filter_map(|profile| profile.credential.original_uri())
        .map(exact_subscription_key)
        .collect::<BTreeSet<_>>();
    let mut aliases = BTreeMap::<String, usize>::new();
    for profile in &existing {
        let canonical = profile.credential.subscription_identity();
        if profile.subscription_key != canonical
            && key_counts.contains_key(&canonical)
            && key_counts.contains_key(&profile.subscription_key)
        {
            return Err(PrivateStoreError::SubscriptionSync(
                SyncError::AmbiguousExistingIdentity,
            ));
        }
        *aliases.entry(canonical).or_default() += 1;
    }
    let candidates_by_canonical = prepared
        .iter()
        .map(|entry| (entry.canonical_key.as_str(), entry))
        .collect::<BTreeMap<_, _>>();
    let connection_uri = |uri: &str| uri.find('#').unwrap_or(uri.len());

    let managed = store
        .profiles
        .iter()
        .map(|profile| {
            let mut subscription_key = profile.subscription_key.clone();
            let mut derived_key = String::new();
            if profile.subscription_id == subscription_id
                && let Some(uri) = profile.credential.original_uri()
            {
                subscription_key = exact_subscription_key(uri);
                let canonical = profile.credential.subscription_identity();
                if !retain_unmatched
                    && aliases.get(&canonical) == Some(&1)
                    && key_counts.get(&canonical) == Some(&1)
                    && let Some(entry) = candidates_by_canonical.get(canonical.as_str())
                    && !existing_keys.contains(&entry.key)
                    && !exact_keys.contains(&subscription_key)
                    && let Some(next_uri) = entry.credential.original_uri()
                    && (profile.id != store.active_id
                        || uri[..connection_uri(uri)] == next_uri[..connection_uri(next_uri)])
                {
                    derived_key = entry.key.clone();
                }
            }
            ManagedProfile {
                id: profile.id.clone(),
                name: profile.name.clone(),
                subscription_id: profile.subscription_id.clone(),
                subscription_key,
                derived_key,
                missing: profile.missing,
                favorite: profile.favorite,
            }
        })
        .collect::<Vec<_>>();
    let incoming = prepared
        .iter()
        .map(|profile| IncomingProfile {
            key: profile.key.clone(),
            desired_name: profile.desired_name.clone(),
            new_id: profile.new_id.clone(),
        })
        .collect::<Vec<_>>();
    let subscription_name = store
        .subscriptions
        .iter()
        .find(|subscription| subscription.id == subscription_id)
        .ok_or(PrivateStoreError::SubscriptionNotFound)?
        .name
        .clone();
    let plan = plan_subscription_sync_with_retention(
        &managed,
        subscription_id,
        &subscription_name,
        &incoming,
        &store.active_id,
        &store.last_id,
        retain_unmatched,
    )
    .map_err(PrivateStoreError::SubscriptionSync)?;

    let profile_values = store
        .document
        .get_mut("profiles")
        .and_then(Value::as_array_mut)
        .ok_or(PrivateStoreError::InvalidShape)?;
    let old_values = std::mem::take(profile_values);
    let mut values_by_id = BTreeMap::new();
    for value in old_values {
        let id = value
            .as_object()
            .and_then(|record| record.get("id"))
            .and_then(Value::as_str)
            .ok_or(PrivateStoreError::InvalidShape)?
            .to_owned();
        values_by_id.insert(id, value);
    }
    let mut profiles_by_id = std::mem::take(&mut store.profiles)
        .into_iter()
        .map(|profile| (profile.id.clone(), profile))
        .collect::<BTreeMap<_, _>>();
    let mut incoming_by_key = prepared
        .into_iter()
        .map(|profile| (profile.key.clone(), profile))
        .collect::<BTreeMap<_, _>>();
    let mut next_profiles = Vec::with_capacity(plan.profiles.len());
    let mut next_values = Vec::with_capacity(plan.profiles.len());
    for profile in plan.profiles {
        let (credential, subscription_key, mut value) =
            if profile.subscription_id == subscription_id && !profile.missing {
                let incoming = incoming_by_key
                    .remove(&profile.subscription_key)
                    .ok_or(PrivateStoreError::InvalidShape)?;
                let value = values_by_id
                    .remove(&profile.id)
                    .unwrap_or_else(|| serde_json::json!({"id": profile.id}));
                if !profiles_by_id.contains_key(&profile.id)
                    && !valid_generated_record_id(&profile.id)
                {
                    return Err(PrivateStoreError::Store(StoreError::InvalidProfileId));
                }
                let key = if store.version == 5 {
                    incoming.key
                } else {
                    incoming.canonical_key
                };
                (incoming.credential, key, value)
            } else {
                let current = profiles_by_id
                    .remove(&profile.id)
                    .ok_or(PrivateStoreError::InvalidShape)?;
                let value = values_by_id
                    .remove(&profile.id)
                    .ok_or(PrivateStoreError::InvalidShape)?;
                (current.credential, current.subscription_key, value)
            };
        let record = value
            .as_object_mut()
            .ok_or(PrivateStoreError::InvalidShape)?;
        record.insert("id".to_owned(), Value::from(profile.id.clone()));
        credential.write_fields(record)?;
        next_values.push(value);
        next_profiles.push(PrivateProfile {
            id: profile.id,
            name: profile.name,
            credential,
            subscription_id: profile.subscription_id,
            subscription_key,
            missing: profile.missing,
            favorite: profile.favorite,
        });
    }
    *profile_values = next_values;
    store.profiles = next_profiles;
    if store.version < 5 {
        store.last_id = plan.last_id;
    } else if !store
        .profiles
        .iter()
        .any(|profile| profile.id == store.last_id)
    {
        store.last_id.clear();
    }
    if !store.startup.profile_id.is_empty()
        && !store
            .profiles
            .iter()
            .any(|profile| profile.id == store.startup.profile_id)
    {
        store.startup.enabled = false;
        store.startup.profile_id.clear();
    }
    if store.startup.target == "last" && store.profiles.is_empty() {
        store.startup.enabled = false;
    }
    store.disable_unavailable_startup();
    Ok(plan.counts)
}

fn public_counts(counts: SyncCounts) -> SubscriptionMutationCounts {
    SubscriptionMutationCounts {
        added: counts.added,
        removed: counts.removed,
        stale: counts.stale,
        total: counts.total,
    }
}

/// Validate, normalize and apply one already-fetched subscription mutation in
/// memory. This function performs no network, filesystem, lifecycle or IPC
/// work, and returns no partial payload when a gate fails.
pub fn apply_subscription_mutation(
    input: &str,
    mutation: SubscriptionMutation,
    context: SubscriptionMutationContext,
) -> Result<PrivateSubscriptionMutation, PrivateStoreError> {
    let mut store = parse_private_store(input)?;
    let (changed, counts) = match mutation {
        SubscriptionMutation::Add {
            subscription_id,
            name,
            url,
            entries,
            updated_at,
        } => {
            if !valid_generated_record_id(&subscription_id) {
                return Err(PrivateStoreError::Store(StoreError::InvalidSubscriptionId));
            }
            if store
                .subscriptions
                .iter()
                .any(|subscription| subscription.id == subscription_id)
            {
                return Err(PrivateStoreError::Store(
                    StoreError::DuplicateSubscriptionId,
                ));
            }
            if store.subscriptions.len() >= MAX_SUBSCRIPTIONS {
                return Err(PrivateStoreError::Store(StoreError::TooManySubscriptions));
            }
            let name = clean_mutation_name(&name)?;
            let url = mutation_subscription_url(&url)?;
            if store
                .subscriptions
                .iter()
                .any(|subscription| subscription.url == url)
            {
                return Err(PrivateStoreError::DuplicateSubscriptionUrl);
            }
            store.subscriptions.push(PrivateSubscription {
                id: subscription_id.clone(),
                name: name.clone(),
                url: url.clone(),
                updated_at,
            });
            store
                .document
                .get_mut("subscriptions")
                .and_then(Value::as_array_mut)
                .ok_or(PrivateStoreError::InvalidShape)?
                .push(serde_json::json!({
                    "id": subscription_id,
                    "name": name,
                    "url": url,
                    "updatedAt": updated_at,
                }));
            let counts = sync_private_subscription(&mut store, &subscription_id, entries, false)?;
            (true, public_counts(counts))
        }
        SubscriptionMutation::Update {
            subscription_id,
            name,
            url,
            entries,
            updated_at,
        } => {
            let name = clean_mutation_name(&name)?;
            let url = mutation_subscription_url(&url)?;
            if store
                .subscriptions
                .iter()
                .any(|subscription| subscription.id != subscription_id && subscription.url == url)
            {
                return Err(PrivateStoreError::DuplicateSubscriptionUrl);
            }
            let subscription = store
                .subscriptions
                .iter_mut()
                .find(|subscription| subscription.id == subscription_id)
                .ok_or(PrivateStoreError::SubscriptionNotFound)?;
            subscription.name = name;
            subscription.url = url;
            subscription.updated_at = updated_at;
            let counts = sync_private_subscription(
                &mut store,
                &subscription_id,
                entries,
                context.incomplete_feed,
            )?;
            (true, public_counts(counts))
        }
        SubscriptionMutation::Delete { subscription_id } => {
            let subscription_index = store
                .subscriptions
                .iter()
                .position(|subscription| subscription.id == subscription_id)
                .ok_or(PrivateStoreError::SubscriptionNotFound)?;
            let managed_ids = store
                .profiles
                .iter()
                .filter(|profile| profile.subscription_id == subscription_id)
                .map(|profile| profile.id.clone())
                .collect::<BTreeSet<_>>();
            if context.active_service && managed_ids.contains(store.active_id.as_str()) {
                return Err(PrivateStoreError::ActiveSubscription);
            }
            let removed = managed_ids.len();
            let profile_values = store
                .document
                .get_mut("profiles")
                .and_then(Value::as_array_mut)
                .ok_or(PrivateStoreError::InvalidShape)?;
            let mut retained_values = Vec::with_capacity(profile_values.len() - removed);
            let mut retained_profiles = Vec::with_capacity(store.profiles.len() - removed);
            for (profile, value) in std::mem::take(&mut store.profiles)
                .into_iter()
                .zip(std::mem::take(profile_values))
            {
                if profile.subscription_id != subscription_id {
                    retained_profiles.push(profile);
                    retained_values.push(value);
                }
            }
            *profile_values = retained_values;
            store.profiles = retained_profiles;
            store.subscriptions.remove(subscription_index);
            store
                .document
                .get_mut("subscriptions")
                .and_then(Value::as_array_mut)
                .ok_or(PrivateStoreError::InvalidShape)?
                .remove(subscription_index);
            if managed_ids.contains(store.active_id.as_str()) {
                store.active_id.clear();
            }
            if managed_ids.contains(store.last_id.as_str()) {
                store.replace_removed_last();
            }
            if managed_ids.contains(store.startup.profile_id.as_str()) {
                store.startup.enabled = false;
                store.startup.profile_id.clear();
            }
            if store.startup.target == "last" && store.profiles.is_empty() {
                store.startup.enabled = false;
            }
            (
                true,
                SubscriptionMutationCounts {
                    added: 0,
                    removed,
                    stale: 0,
                    total: 0,
                },
            )
        }
    };
    store.disable_unavailable_startup();
    store.normalize_document()?;
    let candidate = store.private_payload()?;
    let candidate = std::str::from_utf8(&candidate).map_err(|_| PrivateStoreError::InvalidJson)?;
    let validated = parse_private_store(candidate)?;
    Ok(PrivateSubscriptionMutation {
        payload: validated.private_payload()?,
        changed,
        counts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn probe_snapshot_moves_only_current_members_and_requires_existing_subscription() {
        let input = store(PRIVATE_URI, "vless");
        let selected = parse_private_store(&input)
            .unwrap()
            .into_subscription_probe_profiles(SUBSCRIPTION_ID)
            .unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].0, PROFILE_ID);
        assert_eq!(selected[0].1.protocol(), Protocol::Vless);
        assert!(
            parse_private_store(&input)
                .unwrap()
                .into_subscription_probe_profiles(SECOND_SUBSCRIPTION_ID)
                .is_err()
        );
        let mut missing: Value = serde_json::from_str(&input).unwrap();
        missing["profiles"][0]["missing"] = json!(true);
        assert!(
            parse_private_store(&missing.to_string())
                .unwrap()
                .into_subscription_probe_profiles(SUBSCRIPTION_ID)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn profile_probe_snapshot_selects_one_all_and_never_missing_fallback() {
        let input = store(PRIVATE_URI, "vless");
        for selected in [None, Some(PROFILE_ID)] {
            let profiles = parse_private_store(&input)
                .unwrap()
                .into_profile_probe_profiles(selected)
                .unwrap();
            assert_eq!(profiles.len(), 1);
            assert_eq!(profiles[0].0, PROFILE_ID);
        }
        assert!(
            parse_private_store(&input)
                .unwrap()
                .into_profile_probe_profiles(Some("00000000-0000-0000-0000-000000000002"))
                .is_err()
        );
        let mut missing: Value = serde_json::from_str(&input).unwrap();
        missing["profiles"][0]["missing"] = json!(true);
        let input = missing.to_string();
        assert!(
            parse_private_store(&input)
                .unwrap()
                .into_profile_probe_profiles(None)
                .unwrap()
                .is_empty()
        );
        assert!(
            parse_private_store(&input)
                .unwrap()
                .into_profile_probe_profiles(Some(PROFILE_ID))
                .is_err()
        );
    }

    #[test]
    fn provider_stamp_is_monotonic_preserves_store_and_rejects_exhaustion() {
        for (old, now, expected) in [(0, 5, 5), (5, 5, 6), (5, 1, 6), (u64::MAX - 1, 0, u64::MAX)] {
            let input =
                json!({"version":3,"profiles":[],"rulesUpdatedAt":old,"extension":{"kept":true}})
                    .to_string();
            let mut before = parse_private_store(&input).unwrap().document;
            let result = apply_rule_provider_refresh_timestamp(&input, now).unwrap();
            assert!(result.changed);
            let after: Value = serde_json::from_slice(result.payload()).unwrap();
            before["rulesUpdatedAt"] = json!(expected);
            assert_eq!(after, before);
        }
        let exhausted = json!({"version":3,"profiles":[],"rulesUpdatedAt":u64::MAX}).to_string();
        assert!(matches!(
            apply_rule_provider_refresh_timestamp(&exhausted, 0),
            Err(PrivateStoreError::InvalidTimestamp)
        ));
    }

    const PROFILE_ID: &str = "00000000-0000-0000-0000-000000000001";
    const SUBSCRIPTION_ID: &str = "10000000-0000-0000-0000-000000000001";
    const SECOND_SUBSCRIPTION_ID: &str = "10000000-0000-0000-0000-000000000002";
    const PRIVATE_URI: &str = "vless://11111111-1111-4111-8111-111111111111@203.0.113.1:443?security=none&type=tcp#Private";
    const SECOND_PRIVATE_URI: &str = "vless://22222222-2222-4222-8222-222222222222@198.51.100.2:443?security=none&type=tcp#Second";

    fn store(uri: &str, protocol: &str) -> String {
        format!(
            r#"{{
              "version": 3,
              "activeId": "{PROFILE_ID}",
              "lastId": "{PROFILE_ID}",
              "profiles": [{{
                "id": "{PROFILE_ID}", "name": "Synthetic",
                "uri": {uri:?}, "protocol": "{protocol}",
                "subscriptionId": "{SUBSCRIPTION_ID}",
                "subscriptionKey": "{}", "missing": false, "favorite": true
              }}],
              "subscriptions": [{{
                "id": "{SUBSCRIPTION_ID}", "name": "Synthetic source",
                "url": "https://example.invalid/sub", "updatedAt": 1
              }}],
              "routingPreset": "custom",
              "customRules": [{{
                "id": "20000000-0000-0000-0000-000000000001",
                "kind": "domain", "value": "example.invalid", "action": "proxy"
              }}],
              "rulesUpdatedAt": 1,
              "startupConfigured": true,
              "startup": {{"enabled": true, "target": "profile", "profileId": "{PROFILE_ID}", "mode": "global"}},
              "onboardingComplete": true
            }}"#,
            "a".repeat(64)
        )
    }

    fn local_document() -> Value {
        let mut value: Value = serde_json::from_str(&store(PRIVATE_URI, "vless")).unwrap();
        value["subscriptions"] = serde_json::json!([]);
        let profile = value["profiles"][0].as_object_mut().unwrap();
        for key in ["subscriptionId", "subscriptionKey", "missing"] {
            profile.remove(key);
        }
        value
    }

    fn subscription_records(uris: &[&str]) -> Vec<IncomingSubscriptionProfile> {
        uris.iter()
            .enumerate()
            .map(|(index, uri)| IncomingSubscriptionProfile {
                uri: (*uri).to_owned(),
                new_id: format!("70000000-0000-4000-8000-{:012x}", index + 1),
            })
            .collect()
    }

    #[test]
    fn c2_blocked_subscription_names_are_bounded_and_keep_their_ids_on_refresh() {
        const NAMED_SUB: &str = "10000000-0000-4000-8000-000000000001";
        let legacy = json!({"version":3,"profiles":[],"subscriptions":[]}).to_string();
        let base = PRIVATE_URI.split_once('#').unwrap().0;
        let names = [
            format!("{base}&mux=1#North%20Edge"),
            format!("{base}&mux=2#%D0%9C%D0%BE%D1%81%D0%BA%D0%B2%D0%B0"),
            format!("{base}&mux=3#%00%1B%3Cb%3EPlain%3C%2Fb%3E"),
            format!("{base}&mux=4#{}", "L".repeat(90)),
            format!("{base}&mux=5#%00%FF"),
            format!("{base}&mux=6"),
        ];
        let stored = apply_subscription_mutation(
            &legacy,
            SubscriptionMutation::Add {
                subscription_id: NAMED_SUB.into(),
                name: "Synthetic feed".into(),
                url: "https://provider.invalid/synthetic-token".into(),
                entries: subscription_records(
                    &names.iter().map(String::as_str).collect::<Vec<_>>(),
                ),
                updated_at: 1,
            },
            SubscriptionMutationContext::default(),
        )
        .unwrap();
        let input = std::str::from_utf8(stored.payload()).unwrap();
        let parsed = parse_private_store(input).unwrap();
        let list = parsed.list_projection();
        let profiles = list.profiles();
        let long = "L".repeat(80);
        assert_eq!(profiles.len(), 6);
        for (index, expected) in [
            "North Edge",
            "Москва",
            "<b>Plain</b>",
            long.as_str(),
            "vless",
            "vless · Synthetic feed",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(profiles[index].name(), expected);
            assert!(profiles[index].compatibility_issue().is_some());
            assert!(
                parsed
                    .profile_export(profiles[index].id())
                    .unwrap()
                    .private_uri()
                    == names[index]
            );
        }
        assert!(
            parse_private_store(input)
                .unwrap()
                .into_subscription_probe_profiles(NAMED_SUB)
                .unwrap()
                .is_empty()
        );

        let reordered = [1, 0, 3, 2, 4, 5].map(|index| names[index].as_str());
        let snapshot = prepare_subscription_refresh(input, NAMED_SUB).unwrap();
        let (updated, counts) =
            apply_subscription_refresh(input, snapshot, subscription_records(&reordered), 2, 0)
                .unwrap();
        assert_eq!((counts.added, counts.stale, counts.removed), (0, 0, 0));
        let refreshed =
            parse_private_store(std::str::from_utf8(updated.payload()).unwrap()).unwrap();
        let refreshed_list = refreshed.list_projection();
        for original in profiles {
            let current = refreshed_list
                .profiles()
                .iter()
                .find(|row| row.id() == original.id())
                .unwrap();
            assert_eq!(current.name(), original.name());
            assert_eq!(
                current.compatibility_issue(),
                original.compatibility_issue()
            );
        }
    }

    #[test]
    fn c2_mixed_rows_are_private_validated_and_selectively_executable_after_reopen() {
        let legacy = store(PRIVATE_URI, "vless");
        let bad = SECOND_PRIVATE_URI.replace("#Second", "&mux=true#Second");
        let variant = SECOND_PRIVATE_URI.replace("type=tcp", "type=raw");
        let foreign = "ss://aes-128-gcm:synthetic@192.0.2.5:443/?plugin=synthetic";
        let snapshot = prepare_subscription_refresh(&legacy, SUBSCRIPTION_ID).unwrap();
        let (mixed, counts) = apply_subscription_refresh(
            &legacy,
            snapshot,
            subscription_records(&[PRIVATE_URI, SECOND_PRIVATE_URI, &variant, &bad, foreign]),
            9,
            0,
        )
        .unwrap();
        assert_eq!(counts.total, 5);
        let input = std::str::from_utf8(mixed.payload()).unwrap();
        let parsed = parse_private_store(input).unwrap();
        assert_eq!(parsed.projection().version, 5);
        assert!(parsed.private_payload().unwrap() == mixed.payload());
        assert_eq!(parsed.active_profile_id(), Some(PROFILE_ID));
        assert!(parsed.profile_export(PROFILE_ID).unwrap().private_uri() == PRIVATE_URI);
        let blocked = parsed
            .list_projection()
            .profiles()
            .iter()
            .filter(|item| item.compatibility_issue().is_some())
            .map(|item| item.id().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(blocked.len(), 2);
        for (id, uri) in blocked.iter().zip([bad.as_str(), foreign]) {
            assert!(parsed.profile_export(id).unwrap().private_uri() == uri);
            assert!(matches!(
                parsed.managed_connection_compatibility(id),
                Err(PrivateStoreError::IncompatibleSubscriptionProfile)
            ));
            let preferences = StartupPreferences {
                enabled: true,
                target: "profile".into(),
                profile_id: id.clone(),
                mode: "global".into(),
            };
            assert!(matches!(
                apply_startup_preferences(input, &preferences),
                Err(PrivateStoreError::IncompatibleSubscriptionProfile)
            ));
            assert!(matches!(
                parse_private_store(input)
                    .unwrap()
                    .into_profile_probe_profiles(Some(id)),
                Err(PrivateStoreError::IncompatibleSubscriptionProfile)
            ));
        }
        assert_eq!(
            parsed
                .into_subscription_probe_profiles(SUBSCRIPTION_ID)
                .unwrap()
                .len(),
            3
        );

        assert!(backup_candidate::validate(mixed.payload()).is_ok());
        let original: Value = serde_json::from_slice(mixed.payload()).unwrap();
        let mut saved_unavailable = original.clone();
        saved_unavailable["startup"]["profileId"] = json!(blocked[0]);
        let saved_unavailable = saved_unavailable.to_string();
        let read = parse_private_store(&saved_unavailable).unwrap();
        assert!(read.startup_preferences().enabled);
        assert!(
            read.resolve_startup_selection(&read.startup_preferences())
                .is_err()
        );
        assert!(backup_candidate::validate(saved_unavailable.as_bytes()).is_err());
        for (key, value) in [
            ("blockedReason", json!("unsupported_field")),
            ("protocol", json!("trojan")),
            ("uri", json!(SECOND_PRIVATE_URI)),
            ("subscriptionKey", json!("b".repeat(64))),
        ] {
            let mut tampered = original.clone();
            tampered["profiles"][3][key] = value;
            assert!(parse_private_store(&tampered.to_string()).is_err());
            assert!(backup_candidate::validate(tampered.to_string().as_bytes()).is_err());
        }
        let mut downgrade = original;
        downgrade["version"] = json!(4);
        assert!(parse_private_store(&downgrade.to_string()).is_err());
    }

    #[test]
    fn c2_partial_refresh_keeps_originals_and_active_identity_until_complete_refresh() {
        let legacy = store(PRIVATE_URI, "vless");
        let blocked = PRIVATE_URI.replace("#Private", "&x-durev-fixed=0#Private");
        let snapshot = prepare_subscription_refresh(&legacy, SUBSCRIPTION_ID).unwrap();
        let (partial, counts) = apply_subscription_refresh(
            &legacy,
            snapshot,
            subscription_records(&[&blocked, SECOND_PRIVATE_URI]),
            9,
            1,
        )
        .unwrap();
        assert_eq!((counts.skipped, counts.stale, counts.removed), (1, 1, 0));
        let partial = std::str::from_utf8(partial.payload()).unwrap();
        let parsed = parse_private_store(partial).unwrap();
        assert!(parsed.profile_export(PROFILE_ID).unwrap().private_uri() == PRIVATE_URI);
        assert_eq!(parsed.active_profile_id(), Some(PROFILE_ID));
        assert!(!parsed.startup_preferences().enabled);
        assert!(
            apply_compatibility_pointer_update(
                partial,
                CompatibilityPointerTarget::RequestedConnection {
                    profile_id: PROFILE_ID.into()
                }
            )
            .is_err()
        );
        let disconnected = apply_compatibility_pointer_update(
            partial,
            CompatibilityPointerTarget::Disconnected {
                prune_missing: true,
            },
        )
        .unwrap();
        let disconnected = std::str::from_utf8(disconnected.payload()).unwrap();
        let parsed = parse_private_store(disconnected).unwrap();
        assert_eq!(parsed.active_profile_id(), None);
        assert!(parsed.profile_export(PROFILE_ID).unwrap().private_uri() == PRIVATE_URI);
        let snapshot = prepare_subscription_refresh(disconnected, SUBSCRIPTION_ID).unwrap();
        let (complete, counts) = apply_subscription_refresh(
            disconnected,
            snapshot,
            subscription_records(&[SECOND_PRIVATE_URI]),
            10,
            0,
        )
        .unwrap();
        assert_eq!((counts.stale, counts.removed), (0, 2));
        let complete = std::str::from_utf8(complete.payload()).unwrap();
        let parsed = parse_private_store(complete).unwrap();
        assert_eq!(parsed.projection().version, 5);
        assert_eq!(parsed.list_projection().last_profile_id(), "");
        assert!(
            parsed
                .resolve_startup_selection(&StartupPreferences {
                    enabled: true,
                    target: "last".into(),
                    profile_id: String::new(),
                    mode: "global".into(),
                })
                .is_err()
        );
    }

    fn batch_store() -> String {
        let mut value: Value = serde_json::from_str(&store(PRIVATE_URI, "vless")).unwrap();
        value["subscriptions"].as_array_mut().unwrap().push(json!({
            "id": SECOND_SUBSCRIPTION_ID,
            "name": "Second source",
            "url": "https://second.invalid/private",
            "updatedAt": 12,
        }));
        value.to_string()
    }

    fn mutation_error(
        result: Result<PrivateStoreMutation, PrivateStoreError>,
    ) -> PrivateStoreError {
        match result {
            Ok(_) => panic!("private mutation unexpectedly succeeded"),
            Err(error) => error,
        }
    }

    #[test]
    fn profile_favorite_and_legacy_normalization_preserve_private_values() {
        let mut value = local_document();
        value["version"] = Value::from(1);
        value["profiles"][0]
            .as_object_mut()
            .unwrap()
            .remove("protocol");
        value["profiles"][0]
            .as_object_mut()
            .unwrap()
            .remove("favorite");
        for key in [
            "routingPreset",
            "customRules",
            "rulesUpdatedAt",
            "startup",
            "startupConfigured",
            "onboardingComplete",
        ] {
            value.as_object_mut().unwrap().remove(key);
        }
        let input = serde_json::to_string(&value).unwrap();
        let result = apply_profile_mutation(
            &input,
            ProfileMutation::Favorite {
                profile_id: PROFILE_ID.to_owned(),
                enabled: true,
            },
        )
        .unwrap();
        assert!(result.changed);
        let written: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(written["version"], 3);
        assert_eq!(written["profiles"][0]["protocol"], "vless");
        assert_eq!(written["profiles"][0]["favorite"], true);
        assert_eq!(written["profiles"][0]["uri"], PRIVATE_URI);
        assert_eq!(written["routingPreset"], "roscomvpn-default");
        assert_eq!(written["startupConfigured"], false);
        assert_eq!(written["onboardingComplete"], true);
    }

    #[test]
    fn subscribed_profile_allows_favorite_but_rejects_rename_and_delete() {
        let input = store(PRIVATE_URI, "vless");
        let favorite = apply_profile_mutation(
            &input,
            ProfileMutation::Favorite {
                profile_id: PROFILE_ID.to_owned(),
                enabled: false,
            },
        )
        .unwrap();
        assert!(favorite.changed);
        for mutation in [
            ProfileMutation::Rename {
                profile_id: PROFILE_ID.to_owned(),
                new_name: "Renamed".to_owned(),
            },
            ProfileMutation::Delete {
                profile_id: PROFILE_ID.to_owned(),
            },
        ] {
            assert_eq!(
                mutation_error(apply_profile_mutation(&input, mutation)),
                PrivateStoreError::SubscribedProfile
            );
        }
    }

    #[test]
    fn refresh_snapshot_preserves_concurrent_name_and_unrelated_changes() {
        let input = store(PRIVATE_URI, "vless");
        let snapshot = prepare_subscription_refresh(&input, SUBSCRIPTION_ID).unwrap();
        let mut latest: Value = serde_json::from_str(&input).unwrap();
        latest["subscriptions"][0]["name"] = Value::from("Renamed while fetching");
        latest["onboardingComplete"] = Value::from(false);
        let (result, counts) = apply_subscription_refresh(
            &latest.to_string(),
            snapshot,
            vec![IncomingSubscriptionProfile {
                uri: PRIVATE_URI.to_owned(),
                new_id: "ignored-for-existing-row".to_owned(),
            }],
            9,
            2,
        )
        .unwrap();
        assert_eq!(
            counts,
            SubscriptionRefreshCounts {
                added: 0,
                removed: 0,
                stale: 0,
                total: 1,
                skipped: 2,
            }
        );
        let written: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(
            written["subscriptions"][0]["name"],
            "Renamed while fetching"
        );
        assert_eq!(written["subscriptions"][0]["updatedAt"], 9);
        assert_eq!(written["onboardingComplete"], false);
        assert_eq!(written["profiles"][0]["id"], PROFILE_ID);
        assert_eq!(written["profiles"][0]["favorite"], true);
    }

    #[test]
    fn refresh_snapshot_conflicts_on_delete_url_or_updated_at_only() {
        for change in ["delete", "url", "timestamp"] {
            let input = store(PRIVATE_URI, "vless");
            let snapshot = prepare_subscription_refresh(&input, SUBSCRIPTION_ID).unwrap();
            let mut latest: Value = serde_json::from_str(&input).unwrap();
            match change {
                "delete" => {
                    latest["subscriptions"] = Value::Array(Vec::new());
                    latest["profiles"] = Value::Array(Vec::new());
                    latest["activeId"] = Value::from("");
                    latest["lastId"] = Value::from("");
                    latest["startup"]["enabled"] = Value::from(false);
                    latest["startup"]["profileId"] = Value::from("");
                }
                "url" => {
                    latest["subscriptions"][0]["url"] =
                        Value::from("https://example.invalid/replaced")
                }
                "timestamp" => latest["subscriptions"][0]["updatedAt"] = Value::from(2),
                _ => unreachable!(),
            }
            assert_eq!(
                apply_subscription_refresh(&latest.to_string(), snapshot, Vec::new(), 9, 0,)
                    .err()
                    .unwrap(),
                PrivateStoreError::SubscriptionChanged
            );
        }
    }

    #[test]
    fn refresh_revalidates_combined_accepted_and_skipped_bound() {
        let input = store(PRIVATE_URI, "vless");
        let snapshot = prepare_subscription_refresh(&input, SUBSCRIPTION_ID).unwrap();
        assert_eq!(
            apply_subscription_refresh(
                &input,
                snapshot,
                vec![IncomingSubscriptionProfile {
                    uri: PRIVATE_URI.to_owned(),
                    new_id: "ignored".to_owned(),
                }],
                9,
                MAX_SUBSCRIPTION_ENTRIES,
            )
            .err()
            .unwrap(),
            PrivateStoreError::SubscriptionSync(SyncError::TooManyEntries)
        );
    }

    #[test]
    fn refresh_timestamp_is_monotonic_and_invalidates_parallel_snapshot() {
        let input = store(PRIVATE_URI, "vless");
        let first = prepare_subscription_refresh(&input, SUBSCRIPTION_ID).unwrap();
        let stale_parallel = prepare_subscription_refresh(&input, SUBSCRIPTION_ID).unwrap();
        let (result, _) = apply_subscription_refresh(&input, first, Vec::new(), 0, 0).unwrap();
        let written: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(written["subscriptions"][0]["updatedAt"], 2);
        assert_eq!(
            apply_subscription_refresh(
                std::str::from_utf8(result.payload()).unwrap(),
                stale_parallel,
                Vec::new(),
                3,
                0,
            )
            .err()
            .unwrap(),
            PrivateStoreError::SubscriptionChanged
        );
    }

    #[test]
    fn exhausted_refresh_timestamp_fails_closed() {
        let mut value: Value = serde_json::from_str(&store(PRIVATE_URI, "vless")).unwrap();
        value["subscriptions"][0]["updatedAt"] = Value::from(u64::MAX);
        let input = value.to_string();
        let snapshot = prepare_subscription_refresh(&input, SUBSCRIPTION_ID).unwrap();
        assert_eq!(
            apply_subscription_refresh(&input, snapshot, Vec::new(), u64::MAX, 0)
                .err()
                .unwrap(),
            PrivateStoreError::InvalidTimestamp
        );
    }

    #[test]
    fn selected_refresh_updates_only_target_and_preserves_sibling_profiles() {
        let mut value: Value = serde_json::from_str(&batch_store()).unwrap();
        let mut sibling = value["profiles"][0].clone();
        sibling["id"] = json!("00000000-0000-4000-8000-000000000002");
        sibling["subscriptionId"] = json!(SECOND_SUBSCRIPTION_ID);
        sibling["name"] = json!("Sibling profile");
        sibling["uri"] = json!(SECOND_PRIVATE_URI);
        value["profiles"].as_array_mut().unwrap().push(sibling);
        let input = value.to_string();
        let before = parse_private_store(&input).unwrap().document;
        let snapshot =
            prepare_selected_subscription_refresh_batch(&input, SECOND_SUBSCRIPTION_ID).unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(
            snapshot.private_urls().collect::<Vec<_>>(),
            ["https://second.invalid/private"]
        );
        let (result, _) = apply_subscription_refresh_batch(
            &input,
            snapshot,
            vec![SubscriptionRefreshBatchEntries {
                entries: vec![IncomingSubscriptionProfile {
                    uri: SECOND_PRIVATE_URI.to_owned(),
                    new_id: "00000000-0000-4000-8000-000000000003".to_owned(),
                }],
                skipped: 0,
            }],
            20,
        )
        .unwrap();
        let after: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(after["subscriptions"][0], before["subscriptions"][0]);
        assert_eq!(after["profiles"][0], before["profiles"][0]);
        assert_eq!(after["subscriptions"][1]["updatedAt"], 20);
        assert_eq!(after["profiles"].as_array().unwrap().len(), 2);
        assert_eq!(after["startup"], before["startup"]);
        assert_eq!(after["activeId"], before["activeId"]);
    }

    #[test]
    fn selected_refresh_refuses_missing_target_and_changed_identity_without_partial_payload() {
        let input = batch_store();
        assert!(
            prepare_selected_subscription_refresh_batch(
                &input,
                "10000000-0000-0000-0000-000000000003"
            )
            .is_err()
        );
        for change in ["remove", "url", "timestamp"] {
            let snapshot =
                prepare_selected_subscription_refresh_batch(&input, SECOND_SUBSCRIPTION_ID)
                    .unwrap();
            let mut changed: Value = serde_json::from_str(&input).unwrap();
            match change {
                "remove" => {
                    changed["subscriptions"].as_array_mut().unwrap().pop();
                }
                "url" => {
                    changed["subscriptions"][1]["url"] = json!("https://changed.invalid/private")
                }
                _ => changed["subscriptions"][1]["updatedAt"] = json!(99),
            }
            assert!(matches!(
                apply_subscription_refresh_batch(
                    &changed.to_string(),
                    snapshot,
                    vec![SubscriptionRefreshBatchEntries {
                        entries: Vec::new(),
                        skipped: 0
                    }],
                    20
                ),
                Err(PrivateStoreError::SubscriptionChanged)
            ));
        }
    }

    #[test]
    fn refresh_batch_updates_every_subscription_atomically_with_one_timestamp() {
        let input = batch_store();
        let snapshot = prepare_subscription_refresh_batch(&input).unwrap();
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot.private_urls().count(), 2);

        let mut latest: Value = serde_json::from_str(&input).unwrap();
        latest["subscriptions"][0]["name"] = Value::from("Concurrent rename");
        latest["onboardingComplete"] = Value::from(false);
        let (result, counts) = apply_subscription_refresh_batch(
            &latest.to_string(),
            snapshot,
            vec![
                SubscriptionRefreshBatchEntries {
                    entries: vec![IncomingSubscriptionProfile {
                        uri: PRIVATE_URI.to_owned(),
                        new_id: "ignored-for-existing-row".to_owned(),
                    }],
                    skipped: 1,
                },
                SubscriptionRefreshBatchEntries {
                    entries: vec![IncomingSubscriptionProfile {
                        uri: SECOND_PRIVATE_URI.to_owned(),
                        new_id: "00000000-0000-4000-8000-000000000002".to_owned(),
                    }],
                    skipped: 2,
                },
            ],
            9,
        )
        .unwrap();
        assert_eq!(
            counts,
            SubscriptionRefreshCounts {
                added: 1,
                removed: 0,
                stale: 0,
                total: 2,
                skipped: 3,
            }
        );
        let written: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(written["subscriptions"][0]["name"], "Concurrent rename");
        assert_eq!(written["subscriptions"][0]["updatedAt"], 13);
        assert_eq!(written["subscriptions"][1]["updatedAt"], 13);
        assert_eq!(written["onboardingComplete"], false);
        assert_eq!(written["profiles"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn refresh_batch_rejects_any_membership_or_identity_change_before_applying() {
        for change in ["add", "remove", "reorder", "url", "timestamp"] {
            let input = batch_store();
            let snapshot = prepare_subscription_refresh_batch(&input).unwrap();
            let mut latest: Value = serde_json::from_str(&input).unwrap();
            let subscriptions = latest["subscriptions"].as_array_mut().unwrap();
            match change {
                "add" => subscriptions.push(json!({
                    "id": "10000000-0000-0000-0000-000000000003",
                    "name": "Third", "url": "https://third.invalid/private", "updatedAt": 1,
                })),
                "remove" => {
                    subscriptions.pop();
                }
                "reorder" => subscriptions.swap(0, 1),
                "url" => subscriptions[1]["url"] = Value::from("https://second.invalid/replaced"),
                "timestamp" => subscriptions[1]["updatedAt"] = Value::from(13),
                _ => unreachable!(),
            }
            assert_eq!(
                apply_subscription_refresh_batch(
                    &latest.to_string(),
                    snapshot,
                    vec![
                        SubscriptionRefreshBatchEntries {
                            entries: Vec::new(),
                            skipped: 0,
                        },
                        SubscriptionRefreshBatchEntries {
                            entries: Vec::new(),
                            skipped: 0,
                        },
                    ],
                    20,
                )
                .err()
                .unwrap(),
                PrivateStoreError::SubscriptionChanged
            );
        }
    }

    #[test]
    fn empty_refresh_batch_is_a_true_noop() {
        let input = local_document().to_string();
        let snapshot = prepare_subscription_refresh_batch(&input).unwrap();
        assert!(snapshot.is_empty());
        let (result, counts) =
            apply_subscription_refresh_batch(&input, snapshot, Vec::new(), 9).unwrap();
        assert!(!result.changed);
        assert_eq!(counts.total, 0);
        assert_eq!(counts.skipped, 0);
    }

    #[test]
    fn refresh_batch_rejects_missing_results_and_timestamp_exhaustion() {
        let input = batch_store();
        let snapshot = prepare_subscription_refresh_batch(&input).unwrap();
        assert_eq!(
            apply_subscription_refresh_batch(&input, snapshot, Vec::new(), 9)
                .err()
                .unwrap(),
            PrivateStoreError::SubscriptionChanged
        );

        let mut value: Value = serde_json::from_str(&input).unwrap();
        value["subscriptions"][1]["updatedAt"] = Value::from(u64::MAX);
        let input = value.to_string();
        let snapshot = prepare_subscription_refresh_batch(&input).unwrap();
        assert_eq!(
            apply_subscription_refresh_batch(
                &input,
                snapshot,
                vec![
                    SubscriptionRefreshBatchEntries {
                        entries: Vec::new(),
                        skipped: 0,
                    },
                    SubscriptionRefreshBatchEntries {
                        entries: Vec::new(),
                        skipped: 0,
                    },
                ],
                u64::MAX,
            )
            .err()
            .unwrap(),
            PrivateStoreError::InvalidTimestamp
        );
    }

    #[test]
    fn rename_is_canonical_unique_and_errors_do_not_echo_private_input() {
        let mut value = local_document();
        let mut second = value["profiles"][0].clone();
        second["id"] = Value::from("00000000-0000-0000-0000-000000000002");
        second["name"] = Value::from("Second");
        value["profiles"].as_array_mut().unwrap().push(second);
        let input = serde_json::to_string(&value).unwrap();
        assert_eq!(
            mutation_error(apply_profile_mutation(
                &input,
                ProfileMutation::Rename {
                    profile_id: PROFILE_ID.to_owned(),
                    new_name: "Second".to_owned(),
                },
            )),
            PrivateStoreError::DuplicateProfileName
        );
        let private_name = "private.example/password".repeat(8);
        let error = mutation_error(apply_profile_mutation(
            &input,
            ProfileMutation::Rename {
                profile_id: PROFILE_ID.to_owned(),
                new_name: private_name.clone(),
            },
        ));
        let public = format!("{error:?} {error}");
        assert_eq!(error, PrivateStoreError::InvalidName);
        assert!(!public.contains("private.example"));
        assert!(!public.contains("password"));
    }

    #[test]
    fn delete_repairs_active_last_and_startup_without_touching_other_profile() {
        let mut value = local_document();
        let mut second = value["profiles"][0].clone();
        second["id"] = Value::from("00000000-0000-0000-0000-000000000002");
        second["name"] = Value::from("Second");
        second["uri"] = Value::from(
            "vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?security=none&type=tcp#Second",
        );
        value["profiles"].as_array_mut().unwrap().push(second);
        let input = serde_json::to_string(&value).unwrap();
        let result = apply_profile_mutation(
            &input,
            ProfileMutation::Delete {
                profile_id: PROFILE_ID.to_owned(),
            },
        )
        .unwrap();
        assert!(result.changed);
        let written: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(written["profiles"].as_array().unwrap().len(), 1);
        assert_eq!(written["activeId"], "");
        assert_eq!(written["lastId"], "00000000-0000-0000-0000-000000000002");
        assert_eq!(written["startup"]["enabled"], false);
        assert_eq!(written["startup"]["profileId"], "");
        assert_eq!(written["profiles"][0]["name"], "Second");
        assert!(
            written["profiles"][0]["uri"]
                .as_str()
                .unwrap()
                .contains("22222222")
        );
    }

    #[test]
    fn compatibility_connect_sets_active_and_last_for_retained_missing_profile() {
        let mut value: Value = serde_json::from_str(&store(PRIVATE_URI, "vless")).unwrap();
        value["activeId"] = Value::from("");
        value["lastId"] = Value::from("");
        value["profiles"][0]["missing"] = Value::from(true);
        let result = apply_compatibility_pointer_update(
            &value.to_string(),
            CompatibilityPointerTarget::Connected {
                profile_id: PROFILE_ID.to_owned(),
            },
        )
        .unwrap();
        assert!(result.changed);
        assert_eq!(result.pruned, 0);
        let written: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(written["activeId"], PROFILE_ID);
        assert_eq!(written["lastId"], PROFILE_ID);
        assert_eq!(written["profiles"][0]["missing"], true);

        assert_eq!(
            apply_compatibility_pointer_update(
                &value.to_string(),
                CompatibilityPointerTarget::Connected {
                    profile_id: "00000000-0000-0000-0000-000000000099".to_owned(),
                },
            )
            .err()
            .unwrap(),
            PrivateStoreError::ProfileNotFound
        );
    }

    #[test]
    fn compatibility_disconnect_preserves_never_connected_import_exactly() {
        let mut initial = local_document();
        initial["profiles"] = serde_json::json!([]);
        initial["subscriptions"] = serde_json::json!([]);
        initial["activeId"] = Value::from("");
        initial["lastId"] = Value::from("");
        initial["startup"]["enabled"] = Value::from(false);
        initial["startup"]["profileId"] = Value::from("");
        let imported = apply_profile_import(
            &initial.to_string(),
            PROFILE_ID,
            "Never connected",
            PRIVATE_URI,
        )
        .unwrap();
        let input = std::str::from_utf8(imported.payload()).unwrap();
        for prune_missing in [false, true] {
            let result = apply_compatibility_pointer_update(
                input,
                CompatibilityPointerTarget::Disconnected { prune_missing },
            )
            .unwrap();
            assert!(!result.changed);
            assert_eq!(result.pruned, 0);
            assert_eq!(result.payload(), imported.payload());
            let written: Value = serde_json::from_slice(result.payload()).unwrap();
            assert_eq!(written["activeId"], "");
            assert_eq!(written["lastId"], "");
        }
    }

    #[test]
    fn compatibility_disconnect_pruning_repairs_nonempty_stale_last() {
        let mut value = local_document();
        value["activeId"] = Value::from("");
        value["lastId"] = Value::from("00000000-0000-0000-0000-000000000098");
        let result = apply_compatibility_pointer_update(
            &value.to_string(),
            CompatibilityPointerTarget::Disconnected {
                prune_missing: true,
            },
        )
        .unwrap();
        assert!(result.changed);
        assert_eq!(result.pruned, 0);
        let written: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(written["activeId"], "");
        assert_eq!(written["lastId"], value["profiles"][0]["id"]);
    }

    #[test]
    fn compatibility_disconnect_prunes_missing_and_repairs_last_and_startup() {
        let mut value: Value = serde_json::from_str(&store(PRIVATE_URI, "vless")).unwrap();
        let mut retained = value["profiles"][0].clone();
        retained["id"] = Value::from("00000000-0000-0000-0000-000000000002");
        retained["name"] = Value::from("Retained");
        retained["uri"] = Value::from(
            "vless://22222222-2222-4222-8222-222222222222@192.0.2.2:443?security=none&type=tcp#Retained",
        );
        retained["missing"] = Value::from(false);
        value["profiles"].as_array_mut().unwrap().push(retained);
        value["profiles"][0]["missing"] = Value::from(true);
        let result = apply_compatibility_pointer_update(
            &value.to_string(),
            CompatibilityPointerTarget::Disconnected {
                prune_missing: true,
            },
        )
        .unwrap();
        assert!(result.changed);
        assert_eq!(result.pruned, 1);
        let written: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(written["activeId"], "");
        assert_eq!(written["lastId"], "00000000-0000-0000-0000-000000000002");
        assert_eq!(written["profiles"].as_array().unwrap().len(), 1);
        assert_eq!(written["startup"]["enabled"], false);
        assert_eq!(written["startup"]["profileId"], "");
    }

    #[test]
    fn compatibility_disconnect_without_pruning_preserves_missing_and_last() {
        let mut value: Value = serde_json::from_str(&store(PRIVATE_URI, "vless")).unwrap();
        value["profiles"][0]["missing"] = Value::from(true);
        let result = apply_compatibility_pointer_update(
            &value.to_string(),
            CompatibilityPointerTarget::Disconnected {
                prune_missing: false,
            },
        )
        .unwrap();
        assert!(result.changed);
        assert_eq!(result.pruned, 0);
        let written: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(written["activeId"], "");
        assert_eq!(written["lastId"], PROFILE_ID);
        assert_eq!(written["profiles"].as_array().unwrap().len(), 1);
        assert_eq!(written["profiles"][0]["missing"], true);
    }

    #[test]
    fn compatibility_disconnect_persists_repair_of_raw_stale_pointers() {
        let mut value = local_document();
        value["activeId"] = Value::from("00000000-0000-0000-0000-000000000099");
        value["lastId"] = Value::from("00000000-0000-0000-0000-000000000098");
        let result = apply_compatibility_pointer_update(
            &value.to_string(),
            CompatibilityPointerTarget::Disconnected {
                prune_missing: false,
            },
        )
        .unwrap();
        assert!(result.changed);
        let written: Value = serde_json::from_slice(result.payload()).unwrap();
        assert_eq!(written["activeId"], "");
        assert_eq!(written["lastId"], "");
    }

    #[test]
    fn current_store_projects_only_safe_counts_and_prepares_config() {
        let input = store(
            "vless://11111111-1111-4111-8111-111111111111@203.0.113.1:443?security=none&type=tcp#Private",
            "vless",
        );
        let store = parse_private_store(&input).unwrap();
        assert_eq!(
            store.projection(),
            StoreProjection {
                version: 3,
                profile_count: 1,
                subscription_count: 1,
                vless_count: 1,
                trojan_count: 0,
                hysteria2_count: 0,
                tuic_count: 0,
                wireguard_count: 0,
                amneziawg_count: 0,
                active_present: true,
                last_present: true,
                routing_preset: "custom".into(),
                custom_rule_count: 1,
                startup_configured: true,
                onboarding_complete: true,
            }
        );
        let config = store
            .prepare_config(
                PROFILE_ID,
                "proxies:\n{{OMAVLESS_PROXY}}\nrules:\n  - MATCH,DIRECT\n",
                "/run/user/1000/omavless/mihomo.sock",
            )
            .unwrap();
        assert!(config.contains("external-controller-unix"));
        assert!(config.contains("DOMAIN,example.invalid,PROXY"));
        assert!(!config.contains("external-controller:"));
        let direct = store
            .prepare_config_mode(
                PROFILE_ID,
                "mode: rule\nproxies:\n{{OMAVLESS_PROXY}}\nrules:\n  - MATCH,DIRECT\n",
                "/run/user/1000/omavless/mihomo.sock",
                "direct",
            )
            .unwrap();
        assert!(direct.contains("\nmode: direct\n"));
        assert!(!direct.contains("\nmode: rule\n"));
    }

    #[test]
    fn list_projection_contains_display_metadata_but_no_reusable_credentials() {
        let input = store(PRIVATE_URI, "vless");
        let projection = parse_private_store(&input).unwrap().list_projection();
        assert_eq!(projection.last_profile_id(), PROFILE_ID);
        assert_eq!(projection.profiles().len(), 1);
        let profile = &projection.profiles()[0];
        assert_eq!(profile.id(), PROFILE_ID);
        assert_eq!(profile.name(), "Synthetic");
        assert_eq!(profile.protocol(), ImportFamily::Vless);
        assert_eq!(profile.subscription_id(), SUBSCRIPTION_ID);
        assert!(profile.favorite());
        assert!(!profile.missing());

        assert_eq!(projection.subscriptions().len(), 1);
        let subscription = &projection.subscriptions()[0];
        assert_eq!(subscription.id(), SUBSCRIPTION_ID);
        assert_eq!(subscription.name(), "Synthetic source");
        assert_eq!(subscription.updated_at(), 1);
        assert_eq!(subscription.profile_count(), 1);
        assert_eq!(subscription.stale_count(), 0);

        let public = serde_json::json!({
            "profiles": projection.profiles().iter().map(|item| serde_json::json!({
                "id": item.id(),
                "name": item.name(),
                "protocol": item.protocol().as_str(),
                "subscriptionId": item.subscription_id(),
                "missing": item.missing(),
                "favorite": item.favorite()
            })).collect::<Vec<_>>(),
            "subscriptions": projection.subscriptions().iter().map(|item| serde_json::json!({
                "id": item.id(),
                "name": item.name(),
                "updatedAt": item.updated_at(),
                "profileCount": item.profile_count(),
                "staleCount": item.stale_count()
            })).collect::<Vec<_>>()
        })
        .to_string();
        for private in ["vless://", "11111111", "203.0.113.1", "https://"] {
            assert!(!public.contains(private));
        }
    }

    #[test]
    fn explicit_subscription_edit_input_releases_only_the_selected_private_fields() {
        let parsed = parse_private_store(&store(PRIVATE_URI, "vless")).unwrap();
        let input = parsed.subscription_edit_input(SUBSCRIPTION_ID).unwrap();
        assert_eq!(input.private_name(), "Synthetic source");
        assert_eq!(input.private_url(), "https://example.invalid/sub");
        assert!(matches!(
            parsed.subscription_edit_input(PROFILE_ID),
            Err(PrivateStoreError::SubscriptionNotFound)
        ));
    }

    #[test]
    fn active_config_match_is_exact_private_and_fail_closed() {
        let private_uri = "vless://11111111-1111-4111-8111-111111111111@203.0.113.1:443?security=none&type=tcp#Private";
        let store = parse_private_store(&store(private_uri, "vless")).unwrap();
        let template = "mode: rule\nproxies:\n{{OMAVLESS_PROXY}}\nrules:\n  - MATCH,DIRECT\n";
        let controller = "/run/user/1000/legacy-private.sock";
        let active = store
            .prepare_config_mode(PROFILE_ID, template, controller, "global")
            .unwrap();
        for mode in ["global", "rule", "direct"] {
            let candidate = store
                .prepare_config_mode(PROFILE_ID, template, controller, mode)
                .unwrap();
            assert_eq!(
                store
                    .matched_active_mode(template, controller, &candidate)
                    .unwrap()
                    .as_deref(),
                Some(mode)
            );
            assert!(
                store
                    .matched_active_mode(
                        template,
                        controller,
                        &format!("mode: {mode}\n{candidate}")
                    )
                    .unwrap()
                    .is_none()
            );
            assert!(
                store
                    .matched_active_mode(
                        template,
                        controller,
                        &candidate.replace("203.0.113.1", "203.0.113.9")
                    )
                    .unwrap()
                    .is_none()
            );
        }
        assert!(
            store
                .active_config_matches(template, controller, &active)
                .unwrap()
        );
        let legacy_format = active
            .replace("type: \"vless\"", "type: vless")
            .replace("network: \"tcp\"", "network: tcp");
        assert!(
            store
                .active_config_matches(template, controller, &legacy_format)
                .unwrap()
        );
        assert!(
            !store
                .active_config_matches(
                    template,
                    controller,
                    &legacy_format.replace("type: vless", "type: \'vless\"")
                )
                .unwrap()
        );
        assert!(
            !store
                .active_config_matches(
                    template,
                    controller,
                    &active.replace("203.0.113.1", "203.0.113.9"),
                )
                .unwrap()
        );
        assert!(
            !store
                .active_config_matches(template, controller, &format!("mode: global\n{active}"),)
                .unwrap()
        );
        let debug = format!(
            "{:?}",
            store.active_config_matches(template, controller, &active)
        );
        for private in ["11111111", "203.0.113.1", "Private"] {
            assert!(!debug.contains(private));
        }
    }

    #[test]
    fn legacy_defaults_and_all_existing_protocols_are_supported() {
        let cases = [
            (
                "trojan://password@203.0.113.2:443?security=tls&sni=cdn.example.invalid",
                "trojan",
            ),
            (
                "hy2://auth@203.0.113.3:443?sni=cdn.example.invalid",
                "hysteria2",
            ),
            (
                "tuic://22222222-2222-4222-8222-222222222222:password@203.0.113.4:443?sni=cdn.example.invalid",
                "tuic",
            ),
        ];
        for (uri, protocol) in cases {
            assert_eq!(
                parse_private_store(&store(uri, protocol))
                    .unwrap()
                    .projection()
                    .profile_count,
                1
            );
        }
        let legacy = format!(
            r#"{{"profiles":[{{"id":"{PROFILE_ID}","name":"Legacy","uri":"vless://11111111-1111-4111-8111-111111111111@203.0.113.1:443?security=none&type=tcp"}}]}}"#
        );
        let projection = parse_private_store(&legacy).unwrap().projection();
        assert_eq!(projection.version, 3);
        assert_eq!(projection.routing_preset, "roscomvpn-default");
        assert!(!projection.startup_configured);
    }

    #[test]
    fn errors_and_debug_never_echo_private_values() {
        let private = "trojan://secret@private.example:443";
        for input in [
            private.to_owned(),
            store(private, "vless"),
            store("trojan://secret@bad", "trojan"),
        ] {
            let error = match parse_private_store(&input) {
                Ok(_) => panic!("private invalid store was accepted"),
                Err(error) => error,
            };
            let output = format!("{error:?} {error}");
            assert!(!output.contains("secret"));
            assert!(!output.contains("private.example"));
        }
    }

    #[test]
    fn malformed_names_urls_relationships_rules_and_timestamps_fail_closed() {
        let base = store(
            "vless://11111111-1111-4111-8111-111111111111@203.0.113.1:443?security=none&type=tcp",
            "vless",
        );
        let replacements = [
            ("\"Synthetic\"", "\" Synthetic \""),
            ("https://example.invalid/sub", "http://example.invalid/sub"),
            (&"a".repeat(64), "not-a-key"),
            ("\"example.invalid\"", "\"EXAMPLE.INVALID\""),
            ("\"updatedAt\": 1", "\"updatedAt\": -1"),
        ];
        for (from, to) in replacements {
            assert!(parse_private_store(&base.replacen(from, to, 1)).is_err());
        }
    }
}
