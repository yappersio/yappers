//! Recovery-word restore is distinct from creating a new account.
//! Pending credentials establish no active local identity or governance authority.

use hub_core::ids::{AccountId, DeviceId, IrohEndpointId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountRestorePhase {
    Pending,
    FetchingHistory,
    AuthorizingDevice,
    Activating,
    Ready,
    Incomplete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountRestoreReason {
    MailboxUnavailable,
    HistoryNotFound,
    Unsupported,
    InvalidHistory,
    DiscoveryUnavailable,
    ActivationFailed,
}

/// Safe native projection of the durable restore journal and its owned retry attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRestoreStatus {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub endpoint_id: IrohEndpointId,
    pub attempt_generation: u64,
    pub phase: AccountRestorePhase,
    pub reason: Option<AccountRestoreReason>,
    pub retry_at_ms: Option<u64>,
    /// True only while a generation-bound restore driver owns the retry.
    pub retrying: bool,
}

#[derive(Debug)]
pub enum AccountRestoreOutcome {
    Pending(AccountRestoreStatus),
    Ready(crate::InitializedAccount),
    RecoveryRequired {
        account: crate::InitializedAccount,
        error: crate::LocalAccountActivationError,
    },
}

impl AccountRestoreOutcome {
    #[must_use]
    pub const fn account(&self) -> Option<&crate::InitializedAccount> {
        match self {
            Self::Pending(_) => None,
            Self::Ready(account) | Self::RecoveryRequired { account, .. } => Some(account),
        }
    }

    #[must_use]
    pub const fn pending(&self) -> Option<&AccountRestoreStatus> {
        match self {
            Self::Pending(status) => Some(status),
            _ => None,
        }
    }

    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }
}

impl From<hub_store::AccountRestoreJournalStatus> for AccountRestoreStatus {
    fn from(status: hub_store::AccountRestoreJournalStatus) -> Self {
        use hub_store::{
            AccountRestoreJournalPhase as Phase, AccountRestoreJournalReason as Reason,
        };
        Self {
            account_id: status.account_id,
            device_id: status.device_id,
            device_generation: status.device_generation,
            endpoint_id: status.endpoint_id,
            attempt_generation: status.attempt_generation,
            phase: match status.phase {
                Phase::Pending => AccountRestorePhase::Pending,
                Phase::FetchingHistory => AccountRestorePhase::FetchingHistory,
                Phase::AuthorizingDevice => AccountRestorePhase::AuthorizingDevice,
                Phase::Activating => AccountRestorePhase::Activating,
                Phase::Ready => AccountRestorePhase::Ready,
                Phase::Incomplete => AccountRestorePhase::Incomplete,
            },
            reason: status.reason.map(|reason| match reason {
                Reason::MailboxUnavailable => AccountRestoreReason::MailboxUnavailable,
                Reason::HistoryNotFound => AccountRestoreReason::HistoryNotFound,
                Reason::Unsupported => AccountRestoreReason::Unsupported,
                Reason::InvalidHistory => AccountRestoreReason::InvalidHistory,
                Reason::DiscoveryUnavailable => AccountRestoreReason::DiscoveryUnavailable,
                Reason::ActivationFailed => AccountRestoreReason::ActivationFailed,
            }),
            retry_at_ms: status.retry_at_ms,
            retrying: status.retrying,
        }
    }
}

impl crate::HubApp {
    pub fn account_restore_status(&self) -> hub_store::StoreResult<Option<AccountRestoreStatus>> {
        self.store()
            .pending_account_restore()
            .map(|status| status.map(Into::into))
    }
}
