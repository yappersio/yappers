//! The app snapshot the webview reads at every revision: its types and how the state
//! builds it (code review C20, moved from `state.rs` unchanged).

use super::*;
use hub_core::sync::LockExt;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    pub(super) revision: u64,
    pub(super) backend: BackendSnapshot,
    pub(super) account: AccountSnapshot,
}

impl AppSnapshot {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

impl DesktopState {
    /// The identity cache the account registry keeps for this slot: its account
    /// id and profile display name, when the account is ready.
    pub(crate) fn registry_identity(
        &self,
    ) -> Result<(Option<String>, Option<String>), DesktopStateError> {
        let snapshot = self.snapshot()?;
        let AccountSnapshot::Ready(ready) = snapshot.account else {
            return Ok((None, None));
        };
        let display_name = ready.profile.map(|profile| profile.display_name);
        Ok((Some(ready.account_id), display_name))
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BackendSnapshot {
    pub(super) store_open: bool,
    pub(super) schema_version: u64,
    pub(super) supported_schema_version: u64,
    pub(super) content_storage_degraded: bool,
    pub(super) network: NetworkSnapshot,
}

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(super) enum NetworkSnapshot {
    Unconfigured,
    WaitingForAccount,
    Starting,
    Ready,
    Error,
    Stopped,
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
// One snapshot is built per IPC answer and serialized at once; boxing the ready
// variant would only add churn at its 37 use sites.
#[allow(clippy::large_enum_variant)]
pub(super) enum AccountSnapshot {
    Uninitialized {
        pairing: Option<JoinerPairingSnapshot>,
    },
    Ready(ReadyAccountSnapshot),
    RecoveryRequired {
        account_id: Option<String>,
        device_id: Option<String>,
        device_generation: Option<u32>,
        backup_pending: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        restore_status: Option<AccountRestoreStatusSnapshot>,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountRestoreStatusSnapshot {
    pub(super) phase: &'static str,
    pub(super) reason: Option<&'static str>,
    pub(super) retrying: bool,
    /// #179: the person chose "Start empty"; the app opens once the device is authorized.
    pub(super) start_empty: bool,
    pub(super) binding: AccountRestoreBindingSnapshot,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountRestoreBindingSnapshot {
    pub(super) account_id: String,
    pub(super) local_device_id: String,
    pub(super) local_device_generation: u32,
    pub(super) session_id: String,
    pub(super) network_generation: String,
    pub(super) attempt_generation: String,
}

impl From<NetworkStatus> for NetworkSnapshot {
    fn from(status: NetworkStatus) -> Self {
        match status {
            NetworkStatus::Unconfigured => Self::Unconfigured,
            NetworkStatus::WaitingForAccount => Self::WaitingForAccount,
            NetworkStatus::Starting => Self::Starting,
            NetworkStatus::Ready => Self::Ready,
            NetworkStatus::Error => Self::Error,
            NetworkStatus::Stopped => Self::Stopped,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn account_snapshot(
    app: &HubApp,
    account: StartupAccount,
    now_ms: u64,
    friend_invite: Option<String>,
    pairing: Option<JoinerPairingSnapshot>,
    device_book: &DeviceBook,
    pairing_approval: Option<crate::projection::ApproverComparisonSnapshot>,
    pairing_invitation: Option<crate::state::PairingInvitationSnapshot>,
) -> Result<AccountSnapshot, DesktopStateError> {
    Ok(match account {
        StartupAccount::Uninitialized => AccountSnapshot::Uninitialized { pairing },
        StartupAccount::Restoring(_) => return Err(DesktopStateError::StateUnavailable),
        StartupAccount::Ready(identity) => AccountSnapshot::Ready(ready_account_snapshot(
            app,
            identity,
            now_ms,
            friend_invite,
            device_book,
            pairing_approval,
            pairing_invitation,
        )?),
        StartupAccount::Recovering(identity) => recovery_required_snapshot(app, Some(identity))?,
        StartupAccount::RecoveryRequired(identity) => recovery_required_snapshot(app, identity)?,
    })
}

pub(super) fn recovery_required_snapshot(
    app: &HubApp,
    identity: Option<LocalIdentity>,
) -> Result<AccountSnapshot, DesktopStateError> {
    Ok(AccountSnapshot::RecoveryRequired {
        account_id: identity.map(|value| encode_id(value.account_id().as_bytes())),
        device_id: identity.map(|value| encode_id(value.device_id().as_bytes())),
        device_generation: identity.map(|value| value.device_generation()),
        backup_pending: identity
            .map(|value| app.account_backup_pending(value.account_id()))
            .transpose()
            .map_err(|_| DesktopStateError::BackupProjection)?
            .unwrap_or(false),
        restore_status: None,
    })
}

/// The restore-status DTO's name for an incomplete restore's reason; the ready account snapshot
/// reports the same name while the mailbox catches up.
pub(crate) fn account_restore_reason_code(reason: hub_app::AccountRestoreReason) -> &'static str {
    match reason {
        hub_app::AccountRestoreReason::MailboxUnavailable => "mailbox_unavailable",
        hub_app::AccountRestoreReason::HistoryNotFound => "history_not_found",
        hub_app::AccountRestoreReason::Unsupported => "unsupported",
        hub_app::AccountRestoreReason::InvalidHistory => "invalid_history",
        hub_app::AccountRestoreReason::DiscoveryUnavailable => "discovery_unavailable",
        hub_app::AccountRestoreReason::ActivationFailed => "activation_failed",
        hub_app::AccountRestoreReason::DeviceLimit => "device_limit",
    }
}

impl DesktopState {
    pub(super) fn restore_snapshot(
        &self,
        account_id: AccountId,
    ) -> Result<AccountSnapshot, DesktopStateError> {
        let status = self
            .app
            .account_restore_status()
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .filter(|status| status.account_id == account_id);
        let Some(status) = status else {
            // A root reconciliation uses a transient owner; it leaves no fake journal.
            // Once closed, the verified installed identity remains a truthful
            // blocked recovery fallback rather than a snapshot read failure.
            let identity = self
                .app
                .store()
                .local_identity()
                .map_err(|_| DesktopStateError::StateUnavailable)?
                .filter(|identity| identity.account_id() == account_id)
                .ok_or(DesktopStateError::StateUnavailable)?;
            return recovery_required_snapshot(&self.app, Some(identity));
        };
        Ok(AccountSnapshot::RecoveryRequired {
            account_id: Some(encode_id(status.account_id.as_bytes())),
            device_id: Some(encode_id(status.device_id.as_bytes())),
            device_generation: Some(status.device_generation),
            backup_pending: false,
            restore_status: Some(AccountRestoreStatusSnapshot {
                phase: match status.phase {
                    hub_app::AccountRestorePhase::Pending => "pending",
                    hub_app::AccountRestorePhase::FetchingHistory => "fetching_history",
                    hub_app::AccountRestorePhase::AuthorizingDevice => "authorizing_device",
                    hub_app::AccountRestorePhase::Activating
                    | hub_app::AccountRestorePhase::Ready => "activating",
                    hub_app::AccountRestorePhase::Incomplete => "incomplete",
                },
                reason: status.reason.map(account_restore_reason_code),
                // A persisted deadline cannot establish a live native retry owner.
                retrying: status.retrying && self.restore_status_is_owned(&status),
                start_empty: self.app.account_restore_start_empty_requested(),
                binding: AccountRestoreBindingSnapshot {
                    account_id: encode_id(status.account_id.as_bytes()),
                    local_device_id: encode_id(status.device_id.as_bytes()),
                    local_device_generation: status.device_generation,
                    session_id: self.session_id.to_string(),
                    network_generation: self
                        .network_generation_value
                        .load(Ordering::Acquire)
                        .to_string(),
                    attempt_generation: status.attempt_generation.to_string(),
                },
            }),
        })
    }

    pub(super) fn build_snapshot(
        &self,
        account: StartupAccount,
        revision: u64,
    ) -> Result<AppSnapshot, DesktopStateError> {
        Ok(AppSnapshot {
            revision,
            backend: BackendSnapshot {
                store_open: true,
                schema_version: self.schema_version,
                supported_schema_version: hub_store::Store::supported_schema_version(),
                content_storage_degraded: self.content_storage_degraded.load(Ordering::Acquire),
                network: self.network_condition().status.into(),
            },
            account: if let StartupAccount::Restoring(account_id) = account {
                self.restore_snapshot(account_id)?
            } else {
                account_snapshot(
                    &self.app,
                    account,
                    now_ms()?,
                    self.friend_invite.lock_unpoisoned().clone(),
                    self.joiner_pairing_snapshot()?,
                    &self.device_book,
                    self.approver_comparison_snapshot(),
                    self.pairing_invitation_snapshot(),
                )?
            },
        })
    }

    pub(super) fn approver_comparison_snapshot(
        &self,
    ) -> Option<crate::projection::ApproverComparisonSnapshot> {
        let comparison = self
            .approver_comparison
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        comparison
            .as_ref()
            .map(|comparison| crate::projection::ApproverComparisonSnapshot {
                session_id: encode_id(comparison.session_id.as_bytes()),
                words: comparison
                    .candidates
                    .is_none()
                    .then(|| comparison.prompt.words.map(str::to_owned)),
                candidates: comparison.candidates.clone(),
                account_id: encode_id(comparison.prompt.account_id.as_bytes()),
                display_name: comparison
                    .prompt
                    .display_name
                    .as_ref()
                    .map(|name| name.as_str().to_owned()),
                expires_at_ms: comparison.expires_at_ms,
                confirmed: comparison.confirmed,
            })
    }
}
