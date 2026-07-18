use hub_store::{
    ContentResourceConditionPolicy, ContentResourcePolicy, ContentResourcePolicyRecord,
    ContentResourcePolicyStoreError,
};

use crate::HubApp;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentResourceUsage {
    pub ciphertext_bytes: u64,
    pub content_count: u32,
    pub active_serves: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentResourceDecision {
    Allowed,
    Disabled,
    Paused,
    BandwidthLimit,
    NetworkConstrained,
    BatteryConstrained,
    DiskLimit,
    ContentCountLimit,
    ServeConcurrencyLimit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentResourceEvaluation {
    pub policy: ContentResourcePolicyRecord,
    pub usage: ContentResourceUsage,
    pub decision: ContentResourceDecision,
}

pub fn evaluate_content_resource_policy(
    app: &HubApp,
    signals: ContentResourceSignals,
    active_serves: u16,
    additional_ciphertext_bytes: u64,
    additional_content_count: u32,
) -> Result<ContentResourceEvaluation, ContentResourcePolicyError> {
    let policy = app.store().content_resource_policy().get()?;
    let mut ciphertext_bytes = 0_u64;
    let mut content_count = 0_u32;
    for record in app.store().content_pins().list()? {
        ciphertext_bytes = ciphertext_bytes
            .checked_add(record.ciphertext_bytes)
            .ok_or(ContentResourcePolicyError::UsageOverflow)?;
        content_count = content_count
            .checked_add(1)
            .ok_or(ContentResourcePolicyError::UsageOverflow)?;
    }
    ciphertext_bytes = ciphertext_bytes
        .checked_add(additional_ciphertext_bytes)
        .ok_or(ContentResourcePolicyError::UsageOverflow)?;
    content_count = content_count
        .checked_add(additional_content_count)
        .ok_or(ContentResourcePolicyError::UsageOverflow)?;
    let usage = ContentResourceUsage {
        ciphertext_bytes,
        content_count,
        active_serves,
    };
    let settings = &policy.policy;
    let decision = if !settings.enabled {
        ContentResourceDecision::Disabled
    } else if settings.paused {
        ContentResourceDecision::Paused
    } else if settings.max_upload_bytes_per_second == 0 {
        ContentResourceDecision::BandwidthLimit
    } else if !condition_permitted(settings.network_condition, signals.network) {
        ContentResourceDecision::NetworkConstrained
    } else if !condition_permitted(settings.battery_condition, signals.battery) {
        ContentResourceDecision::BatteryConstrained
    } else if active_serves >= settings.max_serve_concurrency {
        ContentResourceDecision::ServeConcurrencyLimit
    } else if ciphertext_bytes > settings.max_disk_bytes {
        ContentResourceDecision::DiskLimit
    } else if content_count > settings.max_content_count {
        ContentResourceDecision::ContentCountLimit
    } else {
        ContentResourceDecision::Allowed
    };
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
    Ok(app
        .store()
        .content_resource_policy()
        .replace(expected_revision, policy)?)
}

pub fn authorize_content_reseeding(
    app: &HubApp,
    signals: ContentResourceSignals,
    active_serves: u16,
) -> Result<ContentResourceEvaluation, ContentResourcePolicyError> {
    let evaluation = evaluate_content_resource_policy(app, signals, active_serves, 0, 0)?;
    if evaluation.decision != ContentResourceDecision::Allowed {
        return Err(ContentResourcePolicyError::Denied(evaluation.decision));
    }
    Ok(evaluation)
}

pub(crate) fn evaluate_content_resource_runtime(
    app: &HubApp,
    signals: ContentResourceSignals,
    active_serves: u16,
) -> Result<(ContentResourcePolicyRecord, ContentResourceDecision), ContentResourcePolicyError> {
    let policy = app.store().content_resource_policy().get()?;
    let settings = &policy.policy;
    let decision = if !settings.enabled {
        ContentResourceDecision::Disabled
    } else if settings.paused {
        ContentResourceDecision::Paused
    } else if settings.max_upload_bytes_per_second == 0 {
        ContentResourceDecision::BandwidthLimit
    } else if !condition_permitted(settings.network_condition, signals.network) {
        ContentResourceDecision::NetworkConstrained
    } else if !condition_permitted(settings.battery_condition, signals.battery) {
        ContentResourceDecision::BatteryConstrained
    } else if active_serves >= settings.max_serve_concurrency {
        ContentResourceDecision::ServeConcurrencyLimit
    } else {
        ContentResourceDecision::Allowed
    };
    Ok((policy, decision))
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
    #[error(transparent)]
    Policy(#[from] ContentResourcePolicyStoreError),
    #[error(transparent)]
    ContentPin(#[from] hub_store::ContentPinStoreError),
}
