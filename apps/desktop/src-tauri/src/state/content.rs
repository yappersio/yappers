use std::sync::atomic::Ordering;

use hub_app::{
    ContentResourceCondition, ContentResourceDecision, ContentResourceSignals,
    LocalDiagnosticDirection, LocalDiagnosticOutcome, LocalDiagnosticProtocol,
    enforce_content_custody, evaluate_content_resource_policy, preview_content_custody,
    replace_content_resource_policy,
};
use hub_store::{ContentResourceConditionPolicy, ContentResourcePolicy};
use serde::{Deserialize, Serialize};

use super::{DesktopState, DesktopStateError, LocalDeviceBinding, NetworkOperationContext};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentConditionPolicySnapshot {
    RequireAllowed,
    AllowUnknown,
    AllowConstrained,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContentResourcePolicyInput {
    binding: LocalDeviceBinding,
    expected_revision: u64,
    enabled: bool,
    paused: bool,
    max_disk_bytes: u64,
    max_content_count: u32,
    max_serve_concurrency: u16,
    max_upload_bytes_per_second: u64,
    network_condition: ContentConditionPolicySnapshot,
    battery_condition: ContentConditionPolicySnapshot,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentResourceSettingsResponse {
    binding: LocalDeviceBinding,
    revision: u64,
    policy_revision: u64,
    enabled: bool,
    paused: bool,
    max_disk_bytes: u64,
    max_content_count: u32,
    max_serve_concurrency: u16,
    max_upload_bytes_per_second: u64,
    network_condition: ContentConditionPolicySnapshot,
    battery_condition: ContentConditionPolicySnapshot,
    network_signal: ContentConditionSnapshot,
    battery_signal: ContentConditionSnapshot,
    /// The copies of other people's files this device keeps, which the disk
    /// and content limits govern (test round 1, T38).
    ciphertext_bytes: u64,
    free_disk_bytes: u64,
    content_count: u32,
    /// Own uploads, protected from automatic cache eviction.
    own_ciphertext_bytes: u64,
    own_content_count: u32,
    /// Received chat files are protected too, and accounted for separately.
    received_ciphertext_bytes: u64,
    received_content_count: u32,
    decision: ContentDecisionSnapshot,
}

impl ContentResourceSettingsResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentCacheUsageResponse {
    removable_count: u64,
    removable_bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentCacheClearedResponse {
    removed_count: u64,
    removed_bytes: u64,
    kept_count: u64,
    kept_other_owner: u64,
    kept_mirrored: u64,
    kept_failed: u64,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ContentConditionSnapshot {
    Allowed,
    Constrained,
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ContentDecisionSnapshot {
    Allowed,
    Disabled,
    Paused,
    BandwidthLimit,
    NetworkConstrained,
    BatteryConstrained,
    ServeConcurrencyLimit,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ContentProviderActivitySnapshot {
    sequence: u64,
    occurred_at_ms: u64,
    direction: ContentProviderActivityDirection,
    outcome: ContentProviderActivityOutcome,
    byte_count: u64,
    content_id_prefix: Option<String>,
    ciphertext_hash_prefix: String,
    endpoint_id_prefix: Option<String>,
    authorized_peer_account_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ContentProviderActivityDirection {
    Inbound,
    Outbound,
    Internal,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ContentProviderActivityOutcome {
    Connected,
    Accepted,
    Rejected,
    Malformed,
    InvalidSignature,
    TimedOut,
    RateLimited,
    RetryScheduled,
    TransportError,
    Progress,
    Completed,
    Cancelled,
}

impl DesktopState {
    pub async fn remove_download(
        &self,
        binding: LocalDeviceBinding,
        target: hub_app::downloads::DownloadTarget,
        expected: super::attachment_safety::ReceivedAttachmentExpectedMetadata,
        allow_last_copy: bool,
    ) -> Result<(), &'static str> {
        let context = self
            .capture_network_operation_context(DesktopStateError::StateUnavailable)
            .await
            .map_err(|_| "download_changed")?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or("download_unavailable")?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, || {
                DesktopStateError::StateUnavailable
            })
            .await
            .map_err(|_| "download_changed")?;
        let current = || self.require_content_binding(context, &binding).is_ok();
        if !current() {
            return Err("download_changed");
        }
        let intent =
            expected.fetch_intent(super::attachment_safety::ReceivedAttachmentFetchPurpose::Manual);
        let result = hub_app::downloads::remove_download(
            &self.app,
            device.signing_device(),
            &blobs,
            target,
            &intent,
            allow_last_copy,
            current,
        )
        .await;
        // A failed exact unpin may follow a durable release; refresh availability either way.
        self.revision.fetch_add(1, Ordering::AcqRel);
        result
    }

    /// What clearing the content cache would remove now: this device's copies
    /// of other people's Space files (`hub_app::downloads::content_cache_usage`).
    pub async fn content_cache_usage(
        &self,
        binding: LocalDeviceBinding,
    ) -> Result<ContentCacheUsageResponse, &'static str> {
        let context = self
            .capture_network_operation_context(DesktopStateError::StateUnavailable)
            .await
            .map_err(|_| "download_changed")?;
        self.require_content_binding(context, &binding)
            .map_err(|_| "download_changed")?;
        let usage = hub_app::downloads::content_cache_usage(&self.app)?;
        Ok(ContentCacheUsageResponse {
            removable_count: usage.removable_count,
            removable_bytes: usage.removable_bytes,
        })
    }

    /// Removes this device's copies of other people's Space files, bound like
    /// [`Self::remove_download`]: DM files, own uploads and files another owner
    /// or a mirrored Space keeps stay (`hub_app::downloads::clear_content_cache`).
    pub async fn clear_content_cache(
        &self,
        binding: LocalDeviceBinding,
    ) -> Result<ContentCacheClearedResponse, &'static str> {
        let context = self
            .capture_network_operation_context(DesktopStateError::StateUnavailable)
            .await
            .map_err(|_| "download_changed")?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or("download_unavailable")?;
        let current = || self.require_content_binding(context, &binding).is_ok();
        if !current() {
            return Err("download_changed");
        }
        let result = hub_app::downloads::clear_content_cache(&self.app, &blobs, current).await;
        // A failed page may follow released ones; refresh availability either way.
        self.revision.fetch_add(1, Ordering::AcqRel);
        let cleared = result?;
        Ok(ContentCacheClearedResponse {
            removed_count: cleared.removed_count,
            removed_bytes: cleared.removed_bytes,
            kept_count: cleared.kept_count,
            kept_other_owner: cleared.kept_other_owner,
            kept_mirrored: cleared.kept_mirrored,
            kept_failed: cleared.kept_failed,
        })
    }

    pub async fn content_resource_settings(
        &self,
    ) -> Result<ContentResourceSettingsResponse, DesktopStateError> {
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        {
            let _operation = self.operations.write().await;
            self.require_content_binding(context, &LocalDeviceBinding::from_context(context))?;
        }
        // Counting what this device holds reads every blob: never under `operations`.
        self.build_content_resource_settings(self.revision.load(Ordering::Acquire), context)
    }

    fn require_content_binding(
        &self,
        context: NetworkOperationContext,
        expected: &LocalDeviceBinding,
    ) -> Result<(), DesktopStateError> {
        if !self.network_operation_is_current(context)
            || *expected != LocalDeviceBinding::from_context(context)
            || self
                .app
                .store()
                .local_identity()
                .map_err(|_| DesktopStateError::StateUnavailable)?
                != Some(context.identity)
        {
            // The draft's reader lifetime changed; reread settings/binding before retrying.
            return Err(DesktopStateError::ContentResourcePolicyStale);
        }
        Ok(())
    }

    pub async fn preview_content_resource_settings(
        &self,
        input: ContentResourcePolicyInput,
    ) -> Result<ContentResourcePreviewResponse, DesktopStateError> {
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        // review R4-A-01: the global lock covers the binding check alone; the
        // scan of every copy runs under the content barrier, off the async
        // worker, and the binding is checked again before the result goes out.
        {
            let _operation = self.operations.write().await;
            self.require_content_binding(context, &input.binding)?;
        }
        let captured_at_ms = super::now_ms();
        self.enter_content_custody_gate().await;
        let preview = preview_content_custody(&self.app, input.expected_revision, input.policy())
            .await
            .map_err(map_policy_error)?;
        self.require_content_binding(context, &input.binding)?;
        Ok(ContentResourcePreviewResponse {
            binding: LocalDeviceBinding::from_context(context),
            policy_revision: preview.policy_revision,
            captured_at_ms,
            release_count: preview.release_count,
            release_bytes: preview.release_bytes,
            remaining_count: preview.remaining_count,
            remaining_bytes: preview.remaining_bytes,
        })
    }

    pub async fn replace_content_resource_settings(
        &self,
        input: ContentResourcePolicyInput,
    ) -> Result<ContentResourceSettingsResponse, DesktopStateError> {
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let revision = {
            let _operation = self.operations.write().await;
            self.require_content_binding(context, &input.binding)?;
            self.commit_content_resource_policy(input.expected_revision, input.policy())?
        };
        self.enforce_content_resource_policy().await;
        self.require_content_binding(context, &input.binding)
            .map_err(|_| DesktopStateError::ContentResourcePolicyRefreshPending)?;
        self.build_content_resource_settings(revision, context)
            .map_err(|_| DesktopStateError::ContentResourcePolicyRefreshPending)
    }
    /// Replaces the policy at `expected_revision`; the caller holds `operations`.
    /// The new settings revision. [`Self::enforce_content_resource_policy`] follows,
    /// after the caller lets go of `operations`.
    fn commit_content_resource_policy(
        &self,
        expected_revision: u64,
        policy: ContentResourcePolicy,
    ) -> Result<u64, DesktopStateError> {
        replace_content_resource_policy(&self.app, expected_revision, policy)
            .map_err(map_policy_error)?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let signals = *self.content_resource_signals.borrow();
        self.content_resource_signals.send_replace(signals);
        Ok(revision)
    }

    /// Holds custody to the committed policy, best effort, without `operations`
    /// (review R4-A-01): the pass reads every copy and may release many, so
    /// other commands must not wait for it. It reads the durable policy itself,
    /// so a newer commit meanwhile is the one enforced. Actual custody is always
    /// re-read; the earlier preview was an estimate.
    async fn enforce_content_resource_policy(&self) {
        self.enter_content_custody_gate().await;
        let _ = enforce_content_custody(&self.app, super::now_ms()).await;
    }

    /// Parks a test on its custody gate, where the custody pass begins.
    async fn enter_content_custody_gate(&self) {
        #[cfg(test)]
        {
            let gate = self.content_custody_gate.lock().unwrap().clone();
            if let Some(gate) = gate {
                gate.enter().await;
            }
        }
    }

    /// Applies the content-contribution settings an imported backup carries, as the settings
    /// page applies them, over whatever policy this device holds now.
    pub(super) async fn restore_content_contribution(
        &self,
        document: ContentContributionDocument,
    ) -> Result<(), DesktopStateError> {
        {
            let _operation = self.operations.write().await;
            let current = self
                .app
                .store()
                .content_resource_policy()
                .get()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            self.commit_content_resource_policy(current.revision, document.policy())?;
        }
        self.enforce_content_resource_policy().await;
        Ok(())
    }

    /// Records this device's metered-network and battery conditions (test
    /// round 1, T38, `crate::content_signals`), which the content server
    /// reads for every copy it serves. `true` when they changed.
    pub(crate) fn set_content_resource_signals(&self, signals: ContentResourceSignals) -> bool {
        self.content_resource_signals.send_if_modified(|current| {
            let changed = *current != signals;
            *current = signals;
            changed
        })
    }

    pub(super) fn recent_content_provider_activity(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Result<Vec<ContentProviderActivitySnapshot>, DesktopStateError> {
        self.app
            .activity()
            .recent_local_diagnostics_for_protocol(
                account_id,
                LocalDiagnosticProtocol::ContentProvider,
                50,
            )
            .map_err(|error| {
                tracing::warn!(
                    operation = "recent_content_provider_activity",
                    cause = %error,
                    "activity query failed"
                );
                DesktopStateError::ActivityProjection
            })
            .map(|records| {
                records
                    .into_iter()
                    .filter_map(ContentProviderActivitySnapshot::from_record)
                    .collect()
            })
    }

    fn build_content_resource_settings(
        &self,
        revision: u64,
        context: NetworkOperationContext,
    ) -> Result<ContentResourceSettingsResponse, DesktopStateError> {
        // The decision is whether this device reshares now, under the
        // settings and conditions; the transfers running at this moment are
        // the content server's alone to count.
        let signals = *self.content_resource_signals.borrow();
        let evaluation = evaluate_content_resource_policy(&self.app, signals, 0)
            .map_err(|_| DesktopStateError::ContentResourcePolicy)?;
        let policy = evaluation.policy.policy;
        Ok(ContentResourceSettingsResponse {
            binding: LocalDeviceBinding::from_context(context),
            revision,
            policy_revision: evaluation.policy.revision,
            enabled: policy.enabled,
            paused: policy.paused,
            max_disk_bytes: policy.max_disk_bytes,
            max_content_count: policy.max_content_count,
            max_serve_concurrency: policy.max_serve_concurrency,
            max_upload_bytes_per_second: policy.max_upload_bytes_per_second,
            network_condition: policy.network_condition.into(),
            battery_condition: policy.battery_condition.into(),
            network_signal: signals.network.into(),
            battery_signal: signals.battery.into(),
            ciphertext_bytes: evaluation.usage.ciphertext_bytes,
            free_disk_bytes: hub_store::salvage::free_space(self.app.store().data_dir())
                .unwrap_or(0)
                .min((1_u64 << 53) - 1),
            content_count: evaluation.usage.content_count,
            own_ciphertext_bytes: evaluation.usage.own_ciphertext_bytes,
            own_content_count: evaluation.usage.own_content_count,
            received_ciphertext_bytes: evaluation.usage.received_ciphertext_bytes,
            received_content_count: evaluation.usage.received_content_count,
            decision: evaluation.decision.into(),
        })
    }
}

impl ContentProviderActivitySnapshot {
    fn from_record(record: hub_app::LocalDiagnosticRecord) -> Option<Self> {
        let detail = record.observation.provider_detail?;
        Some(Self {
            sequence: record.sequence,
            occurred_at_ms: record.occurred_at_ms,
            direction: record.observation.direction.into(),
            outcome: record.observation.outcome.into(),
            byte_count: record.observation.byte_count,
            content_id_prefix: detail.content_id_prefix.map(encode_prefix),
            ciphertext_hash_prefix: encode_prefix(detail.ciphertext_hash_prefix),
            endpoint_id_prefix: detail.endpoint_id_prefix.map(encode_prefix),
            authorized_peer_account_id: detail
                .authorized_peer_account_id
                .map(|account_id| super::encode_id(account_id.as_bytes())),
        })
    }
}

impl From<ContentConditionPolicySnapshot> for ContentResourceConditionPolicy {
    fn from(value: ContentConditionPolicySnapshot) -> Self {
        match value {
            ContentConditionPolicySnapshot::RequireAllowed => Self::RequireAllowed,
            ContentConditionPolicySnapshot::AllowUnknown => Self::AllowUnknown,
            ContentConditionPolicySnapshot::AllowConstrained => Self::AllowConstrained,
        }
    }
}

impl From<ContentResourceConditionPolicy> for ContentConditionPolicySnapshot {
    fn from(value: ContentResourceConditionPolicy) -> Self {
        match value {
            ContentResourceConditionPolicy::RequireAllowed => Self::RequireAllowed,
            ContentResourceConditionPolicy::AllowUnknown => Self::AllowUnknown,
            ContentResourceConditionPolicy::AllowConstrained => Self::AllowConstrained,
        }
    }
}

impl From<ContentResourceCondition> for ContentConditionSnapshot {
    fn from(value: ContentResourceCondition) -> Self {
        match value {
            ContentResourceCondition::Allowed => Self::Allowed,
            ContentResourceCondition::Constrained => Self::Constrained,
            ContentResourceCondition::Unknown => Self::Unknown,
        }
    }
}

impl From<ContentResourceDecision> for ContentDecisionSnapshot {
    fn from(value: ContentResourceDecision) -> Self {
        match value {
            ContentResourceDecision::Allowed => Self::Allowed,
            ContentResourceDecision::Disabled => Self::Disabled,
            ContentResourceDecision::Paused => Self::Paused,
            ContentResourceDecision::BandwidthLimit => Self::BandwidthLimit,
            ContentResourceDecision::NetworkConstrained => Self::NetworkConstrained,
            ContentResourceDecision::BatteryConstrained => Self::BatteryConstrained,
            ContentResourceDecision::ServeConcurrencyLimit => Self::ServeConcurrencyLimit,
        }
    }
}

impl From<LocalDiagnosticDirection> for ContentProviderActivityDirection {
    fn from(value: LocalDiagnosticDirection) -> Self {
        match value {
            LocalDiagnosticDirection::Inbound => Self::Inbound,
            LocalDiagnosticDirection::Outbound => Self::Outbound,
            LocalDiagnosticDirection::Internal => Self::Internal,
        }
    }
}

impl From<LocalDiagnosticOutcome> for ContentProviderActivityOutcome {
    fn from(value: LocalDiagnosticOutcome) -> Self {
        match value {
            LocalDiagnosticOutcome::Connected => Self::Connected,
            LocalDiagnosticOutcome::Accepted => Self::Accepted,
            LocalDiagnosticOutcome::Rejected => Self::Rejected,
            LocalDiagnosticOutcome::Malformed => Self::Malformed,
            LocalDiagnosticOutcome::InvalidSignature => Self::InvalidSignature,
            LocalDiagnosticOutcome::TimedOut => Self::TimedOut,
            LocalDiagnosticOutcome::RateLimited => Self::RateLimited,
            LocalDiagnosticOutcome::RetryScheduled => Self::RetryScheduled,
            LocalDiagnosticOutcome::TransportError => Self::TransportError,
            LocalDiagnosticOutcome::Progress => Self::Progress,
            LocalDiagnosticOutcome::Completed => Self::Completed,
            LocalDiagnosticOutcome::Cancelled => Self::Cancelled,
            LocalDiagnosticOutcome::AuthorityRecoveryRequired
            | LocalDiagnosticOutcome::AuthorityUnavailable
            | LocalDiagnosticOutcome::AuthorityConflict => Self::Rejected,
        }
    }
}

fn encode_prefix(prefix: [u8; 8]) -> String {
    data_encoding::HEXLOWER.encode(&prefix)
}

impl ContentResourcePolicyInput {
    fn policy(&self) -> ContentResourcePolicy {
        ContentResourcePolicy {
            enabled: self.enabled,
            paused: self.paused,
            max_disk_bytes: self.max_disk_bytes,
            max_content_count: self.max_content_count,
            max_serve_concurrency: self.max_serve_concurrency,
            max_upload_bytes_per_second: self.max_upload_bytes_per_second,
            network_condition: self.network_condition.into(),
            battery_condition: self.battery_condition.into(),
        }
    }
}
/// The `content-contribution` document of an account backup: what the export writes and the
/// import applies (see `account_state_export` and `account_state_import`).
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ContentContributionDocument {
    enabled: bool,
    paused: bool,
    max_disk_bytes: u64,
    max_content_count: u32,
    max_serve_concurrency: u16,
    max_upload_bytes_per_second: u64,
    network_condition: ContentConditionPolicySnapshot,
    battery_condition: ContentConditionPolicySnapshot,
}

impl From<ContentResourcePolicy> for ContentContributionDocument {
    fn from(policy: ContentResourcePolicy) -> Self {
        Self {
            enabled: policy.enabled,
            paused: policy.paused,
            max_disk_bytes: policy.max_disk_bytes,
            max_content_count: policy.max_content_count,
            max_serve_concurrency: policy.max_serve_concurrency,
            max_upload_bytes_per_second: policy.max_upload_bytes_per_second,
            network_condition: policy.network_condition.into(),
            battery_condition: policy.battery_condition.into(),
        }
    }
}

impl ContentContributionDocument {
    fn policy(&self) -> ContentResourcePolicy {
        ContentResourcePolicy {
            enabled: self.enabled,
            paused: self.paused,
            max_disk_bytes: self.max_disk_bytes,
            max_content_count: self.max_content_count,
            max_serve_concurrency: self.max_serve_concurrency,
            max_upload_bytes_per_second: self.max_upload_bytes_per_second,
            network_condition: self.network_condition.into(),
            battery_condition: self.battery_condition.into(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentResourcePreviewResponse {
    binding: LocalDeviceBinding,
    policy_revision: u64,
    captured_at_ms: u64,
    release_count: u32,
    release_bytes: u64,
    remaining_count: u32,
    remaining_bytes: u64,
}
fn map_policy_error(error: hub_app::ContentResourcePolicyError) -> DesktopStateError {
    match error {
        hub_app::ContentResourcePolicyError::Policy(
            hub_store::ContentResourcePolicyStoreError::Conflict { .. },
        ) => DesktopStateError::ContentResourcePolicyStale,
        _ => DesktopStateError::ContentResourcePolicy,
    }
}

#[cfg(test)]
mod tests;
