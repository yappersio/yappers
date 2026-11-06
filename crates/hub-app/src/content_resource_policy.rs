//! The contribution settings (test round 1, T38): whether and how this device
//! serves the copies it keeps of other people's files, and how much of them
//! it keeps.
//!
//! # What they govern
//!
//! - **Serving.** `crate::content_serve` serves a copy of another account's
//!   Space attachment (`hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy`)
//!   only while [`resharing_decision`] allows it, at most
//!   `max_serve_concurrency` at once and at `max_upload_bytes_per_second`.
//!   The user's own uploads -- Space attachments and avatars the local account
//!   authored, DM files it sent -- are always served while online, whatever
//!   the settings say. So is every DM file this device holds, received ones
//!   included, but only to that DM's own two accounts' devices
//!   (`crate::dm_attachments`): that is the conversation, never resharing.
//! - **Keeping.** [`enforce_content_custody`] releases copies of others'
//!   Space attachments and avatars, the least recently used first, until
//!   they fit `max_disk_bytes` and `max_content_count`: a cache with no age
//!   limit (owner, 2026-10-24). The user's own uploads, every file of a
//!   mirrored Space and every DM file, received ones included (their sender
//!   may be gone, so they could not be fetched again), are never released
//!   and do not count against the limits. A pass runs at startup, on a
//!   settings save, and soon after new files arrive (`arrivals`).
//!
//! A value of 0 means never: no copy kept, no upload, no concurrent
//! transfer.

use hub_store::{
    ContentResourceConditionPolicy, ContentResourcePolicy, ContentResourcePolicyRecord,
    ContentResourcePolicyStoreError,
};

use crate::HubApp;

mod arrivals;
mod custody;

pub(crate) use arrivals::{CustodyArrivals, note_copy_arrived};

pub use custody::{
    ContentCustodyPreview, ContentCustodyReport, enforce_content_custody, preview_content_custody,
};
pub(crate) use custody::{
    ShownCopies, note_content_use, note_copy_shown, refresh_released_cards, release_copies,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentResourceCondition {
    Allowed,
    Constrained,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentResourceSignals {
    pub network: ContentResourceCondition,
    pub battery: ContentResourceCondition,
}

impl ContentResourceSignals {
    #[must_use]
    pub const fn unknown() -> Self {
        Self {
            network: ContentResourceCondition::Unknown,
            battery: ContentResourceCondition::Unknown,
        }
    }
}

/// What this device holds, split by whose it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentResourceUsage {
    /// The copies of other people's files this device keeps: what the disk
    /// and content limits govern.
    pub ciphertext_bytes: u64,
    pub content_count: u32,
    /// The user's own uploads, always kept and served.
    pub own_ciphertext_bytes: u64,
    pub own_content_count: u32,
    /// Received chat files, protected from automatic cache eviction.
    pub received_ciphertext_bytes: u64,
    pub received_content_count: u32,
    pub active_serves: u16,
}

/// Whether this device serves copies of other people's files right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentResourceDecision {
    Allowed,
    Disabled,
    Paused,
    BandwidthLimit,
    NetworkConstrained,
    BatteryConstrained,
    ServeConcurrencyLimit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentResourceEvaluation {
    pub policy: ContentResourcePolicyRecord,
    pub usage: ContentResourceUsage,
    pub decision: ContentResourceDecision,
}

/// The settings, what this device holds, and whether it reshares now, with
/// `active_serves` copies being served.
pub fn evaluate_content_resource_policy(
    app: &HubApp,
    signals: ContentResourceSignals,
    active_serves: u16,
) -> Result<ContentResourceEvaluation, ContentResourcePolicyError> {
    let policy = app.store().content_resource_policy().get()?;
    let usage = custody::usage(app, active_serves)?;
    let decision = resharing_decision(&policy.policy, signals, active_serves);
    Ok(ContentResourceEvaluation {
        policy,
        usage,
        decision,
    })
}

pub fn replace_content_resource_policy(
    app: &HubApp,
    expected_revision: u64,
    policy: ContentResourcePolicy,
) -> Result<ContentResourcePolicyRecord, ContentResourcePolicyError> {
    let record = app
        .store()
        .content_resource_policy()
        .replace(expected_revision, policy)?;
    app.content_custody_arrivals.forget();
    Ok(record)
}

pub fn authorize_content_reseeding(
    app: &HubApp,
    signals: ContentResourceSignals,
    active_serves: u16,
) -> Result<ContentResourceEvaluation, ContentResourcePolicyError> {
    let evaluation = evaluate_content_resource_policy(app, signals, active_serves)?;
    if evaluation.decision != ContentResourceDecision::Allowed {
        return Err(ContentResourcePolicyError::Denied(evaluation.decision));
    }
    Ok(evaluation)
}

/// [`resharing_decision`] against the stored settings, without counting what
/// this device holds: what the serving hot path reads.
pub(crate) fn evaluate_content_resource_runtime(
    app: &HubApp,
    signals: ContentResourceSignals,
    active_serves: u16,
) -> Result<(ContentResourcePolicyRecord, ContentResourceDecision), ContentResourcePolicyError> {
    let policy = app.store().content_resource_policy().get()?;
    let decision = resharing_decision(&policy.policy, signals, active_serves);
    Ok((policy, decision))
}

/// Whether one more copy may be served with `active_serves` already being
/// served, under `policy` and the device's current `signals`.
pub(crate) fn resharing_decision(
    policy: &ContentResourcePolicy,
    signals: ContentResourceSignals,
    active_serves: u16,
) -> ContentResourceDecision {
    if !policy.enabled {
        ContentResourceDecision::Disabled
    } else if policy.paused {
        ContentResourceDecision::Paused
    } else if policy.max_upload_bytes_per_second == 0 {
        ContentResourceDecision::BandwidthLimit
    } else if !condition_permitted(policy.network_condition, signals.network) {
        ContentResourceDecision::NetworkConstrained
    } else if !condition_permitted(policy.battery_condition, signals.battery) {
        ContentResourceDecision::BatteryConstrained
    } else if active_serves >= policy.max_serve_concurrency {
        ContentResourceDecision::ServeConcurrencyLimit
    } else {
        ContentResourceDecision::Allowed
    }
}

fn condition_permitted(
    policy: ContentResourceConditionPolicy,
    condition: ContentResourceCondition,
) -> bool {
    match policy {
        ContentResourceConditionPolicy::RequireAllowed => {
            condition == ContentResourceCondition::Allowed
        }
        ContentResourceConditionPolicy::AllowUnknown => {
            condition != ContentResourceCondition::Constrained
        }
        ContentResourceConditionPolicy::AllowConstrained => true,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentResourcePolicyError {
    #[error("content re-seeding resource policy denied the operation: {0:?}")]
    Denied(ContentResourceDecision),
    #[error("content resource usage arithmetic overflowed")]
    UsageOverflow,
    #[error("managed content operations are closed")]
    ContentClosed,
    #[error(transparent)]
    Policy(#[from] ContentResourcePolicyStoreError),
    #[error(transparent)]
    ContentPin(#[from] hub_store::ContentPinStoreError),
    #[error(transparent)]
    PhysicalBlob(#[from] hub_store::PhysicalBlobStoreError),
}
