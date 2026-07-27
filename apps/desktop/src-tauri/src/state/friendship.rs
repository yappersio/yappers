use std::sync::{Arc, atomic::Ordering};

use hub_app::{
    AccountFriendControlError, FriendControlDelivery, FriendDeliveryPath, LocalHubCardError,
};
use hub_core::{friend::FriendDisplayName, friend_code::FriendCode};
use hub_net::MailboxClientError;
use serde::Serialize;
use zeroize::Zeroizing;

use crate::network::DesktopFriendNetworkError;

use super::{
    AppSnapshot, DesktopState, DesktopStateError, NetworkStatus, StartupAccount, encode_id, now_ms,
    parse_request_id,
};

pub(super) const MAX_FRIEND_CODE_INPUT_BYTES: usize =
    hub_core::limits::FRIEND_CODE_VISIBLE_CHARS * 4;
pub(super) const MAX_DISPLAY_NAME_INPUT_BYTES: usize = hub_core::limits::DISPLAY_NAME_BYTES;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FriendControlResponse {
    pub(super) snapshot: AppSnapshot,
    pub(super) request_id: String,
    pub(super) delivery_id: String,
    pub(super) packet_id: String,
    pub(super) delivery_path: FriendDeliveryPathSnapshot,
    pub(super) receipt_verified: bool,
    pub(super) outbox_pending: bool,
    pub(super) local_friend_code_published: bool,
    pub(super) delivery_state_degraded: bool,
    pub(super) network_refresh_failed: bool,
}

impl FriendControlResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.snapshot.revision()
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum FriendDeliveryPathSnapshot {
    DirectReceipt,
    MailboxSubmitted,
    Deferred,
}

impl DesktopState {
    pub async fn publish_friend_code(&self) -> Result<AppSnapshot, DesktopStateError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let _operation = self.operations.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let account = self.ready_account()?;
        let (result, network_running, network_configured) = {
            let mut network = self.network.lock().await;
            let result = network
                .publish_friend_code(Arc::clone(&self.app), now_ms()?)
                .await;
            (result, network.is_running(), network.is_configured())
        };
        self.set_runtime_network_status(network_configured, network_running);
        result.map_err(|error| {
            self.friend_code_published.store(false, Ordering::Release);
            self.revision.fetch_add(1, Ordering::AcqRel);
            friend_code_publication_error(&error)
        })?;
        self.friend_code_published.store(true, Ordering::Release);
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.build_snapshot(account, revision)
    }

    pub async fn request_friend(
        &self,
        friend_code: String,
        display_name: String,
    ) -> Result<FriendControlResponse, DesktopStateError> {
        let friend_code = Zeroizing::new(friend_code);
        if friend_code.len() > MAX_FRIEND_CODE_INPUT_BYTES {
            return Err(DesktopStateError::FriendCodeTooLong);
        }
        let friend_code = FriendCode::parse(friend_code.trim())
            .map_err(|_| DesktopStateError::InvalidFriendCode)?;
        if display_name.len() > MAX_DISPLAY_NAME_INPUT_BYTES {
            return Err(DesktopStateError::DisplayNameTooLong);
        }
        let display_name = FriendDisplayName::new(display_name)
            .map_err(|_| DesktopStateError::InvalidDisplayName)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let _operation = self.operations.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let account = self.ready_account()?;
        let (result, network_running, network_configured) = {
            let mut network = self.network.lock().await;
            let result = network
                .request_friend(Arc::clone(&self.app), friend_code, display_name, now_ms()?)
                .await;
            (result, network.is_running(), network.is_configured())
        };
        self.set_runtime_network_status(network_configured, network_running);
        let report = result.map_err(|error| self.map_friend_network_error(error))?;
        self.friend_code_published
            .store(report.local_friend_code_published, Ordering::Release);
        self.friend_control_response(
            account,
            report.delivery,
            report.local_friend_code_published,
            report.network_refresh.is_none(),
        )
    }

    pub async fn accept_contact(
        &self,
        request_id: String,
    ) -> Result<FriendControlResponse, DesktopStateError> {
        let request_id = parse_request_id(&request_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let _operation = self.operations.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let account = self.ready_account()?;
        let (result, network_running, network_configured) = {
            let mut network = self.network.lock().await;
            let result = network
                .accept_friend(Arc::clone(&self.app), request_id, now_ms()?)
                .await;
            (result, network.is_running(), network.is_configured())
        };
        self.set_runtime_network_status(network_configured, network_running);
        let report = result.map_err(|error| self.map_friend_network_error(error))?;
        self.friend_code_published
            .store(report.local_friend_code_published, Ordering::Release);
        self.friend_control_response(
            account,
            report.delivery,
            report.local_friend_code_published,
            report.network_refresh.is_none(),
        )
    }

    pub(super) fn ready_account(&self) -> Result<StartupAccount, DesktopStateError> {
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        if matches!(account, StartupAccount::Ready(_)) {
            Ok(account)
        } else {
            Err(DesktopStateError::FriendNetworkUnavailable)
        }
    }

    fn map_friend_network_error(&self, error: DesktopFriendNetworkError) -> DesktopStateError {
        self.revision.fetch_add(1, Ordering::AcqRel);
        if matches!(error, DesktopFriendNetworkError::Unconfigured) {
            DesktopStateError::FriendNetworkUnavailable
        } else {
            DesktopStateError::FriendControl
        }
    }

    fn friend_control_response(
        &self,
        account: StartupAccount,
        delivery: FriendControlDelivery,
        local_friend_code_published: bool,
        network_refresh_failed: bool,
    ) -> Result<FriendControlResponse, DesktopStateError> {
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(FriendControlResponse {
            snapshot: self.build_snapshot(account, revision)?,
            request_id: encode_id(delivery.request_id.as_bytes()),
            delivery_id: encode_id(delivery.delivery_id.as_bytes()),
            packet_id: encode_id(delivery.packet_id.as_bytes()),
            delivery_path: delivery.path.into(),
            receipt_verified: delivery.path == FriendDeliveryPath::DirectReceipt,
            outbox_pending: delivery.path != FriendDeliveryPath::DirectReceipt,
            local_friend_code_published,
            delivery_state_degraded: delivery.delivery_state_degraded,
            network_refresh_failed,
        })
    }

    pub(super) fn set_runtime_network_status(&self, configured: bool, running: bool) {
        self.set_network_status(if !configured {
            NetworkStatus::Unconfigured
        } else if running {
            NetworkStatus::Ready
        } else {
            NetworkStatus::Error
        });
    }
}

fn friend_code_publication_error(error: &DesktopFriendNetworkError) -> DesktopStateError {
    match error {
        DesktopFriendNetworkError::Unconfigured => DesktopStateError::FriendNetworkUnavailable,
        DesktopFriendNetworkError::Friend(error) => account_friend_publication_error(error),
        DesktopFriendNetworkError::Supervisor(_) => DesktopStateError::FriendCodePublication,
    }
}

fn account_friend_publication_error(error: &AccountFriendControlError) -> DesktopStateError {
    match error {
        AccountFriendControlError::OperationAndRefreshFailed { operation, .. } => {
            account_friend_publication_error(operation)
        }
        AccountFriendControlError::LocalHubCard(LocalHubCardError::ResolverRejected(_)) => {
            DesktopStateError::FriendCodePublicationRejected
        }
        AccountFriendControlError::LocalHubCard(LocalHubCardError::MailboxClient(
            MailboxClientError::Connect(_)
            | MailboxClientError::Stream(_)
            | MailboxClientError::Frame(_)
            | MailboxClientError::Timeout,
        )) => DesktopStateError::FriendCodeServiceUnreachable,
        _ => DesktopStateError::FriendCodePublication,
    }
}

#[cfg(test)]
mod publication_error_tests {
    use super::*;

    #[test]
    fn mailbox_timeout_maps_to_service_unreachable() {
        let error = DesktopFriendNetworkError::Friend(
            LocalHubCardError::MailboxClient(MailboxClientError::Timeout).into(),
        );
        assert!(matches!(
            friend_code_publication_error(&error),
            DesktopStateError::FriendCodeServiceUnreachable
        ));
    }

    #[test]
    fn resolver_rejection_maps_to_publication_rejected() {
        let error = DesktopFriendNetworkError::Friend(
            LocalHubCardError::ResolverRejected(hub_core::wire::MailboxOutcome::RETRY_LATER).into(),
        );
        assert!(matches!(
            friend_code_publication_error(&error),
            DesktopStateError::FriendCodePublicationRejected
        ));
    }

    #[test]
    fn local_route_failure_remains_generic_publication_failure() {
        let error =
            DesktopFriendNetworkError::Friend(LocalHubCardError::LocalRouteUnavailable.into());
        assert!(matches!(
            friend_code_publication_error(&error),
            DesktopStateError::FriendCodePublication
        ));
    }
}

impl From<FriendDeliveryPath> for FriendDeliveryPathSnapshot {
    fn from(path: FriendDeliveryPath) -> Self {
        match path {
            FriendDeliveryPath::DirectReceipt => Self::DirectReceipt,
            FriendDeliveryPath::MailboxSubmitted => Self::MailboxSubmitted,
            FriendDeliveryPath::Deferred => Self::Deferred,
        }
    }
}
