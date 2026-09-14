use std::sync::{Arc, atomic::Ordering};

use hub_app::{
    ActivityQueryCursor, DeliveryCancelReport, DeliveryRetryRuntimeReport, FriendPacketDelivery,
    MailboxDeleteResult, NetworkActivityItem, NetworkActivityState,
    enqueue_friend_packet_for_retry,
};
use hub_core::{
    limits::INLINE_PLAINTEXT_PAYLOAD_BYTES,
    wire::{ActivityDirection, ContentType, PacketKind},
};
use serde::{Deserialize, Serialize};

use crate::network::DesktopPacketNetworkError;

#[cfg(test)]
use super::enter_network_operation_gate;
use super::{
    AppSnapshot, DesktopState, DesktopStateError, StartupAccount,
    content::ContentProviderActivitySnapshot, encode_id, friendship::FriendDeliveryPathSnapshot,
    now_ms, parse_account_id, parse_delivery_id,
};

const ACTIVITY_PAGE_ITEMS: usize = 100;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PacketDeliveryResponse {
    pub(super) revision: u64,
    pub(super) snapshot: Option<AppSnapshot>,
    pub(super) account_id: String,
    pub(super) peer_account_id: String,
    pub(super) delivery_id: String,
    pub(super) packet_id: String,
    pub(super) delivery_path: FriendDeliveryPathSnapshot,
    pub(super) receipt_verified: bool,
    pub(super) outbox_pending: bool,
    pub(super) delivery_state_degraded: bool,
    pub(super) snapshot_refresh_failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PacketAuthoringBinding {
    session_id: u64,
    account_id: hub_core::ids::AccountId,
    device_id: hub_core::ids::DeviceId,
    device_generation: u32,
    peer_account: hub_core::ids::AccountId,
}

impl PacketAuthoringBinding {
    fn matches(
        self,
        session_id: u64,
        account_id: hub_core::ids::AccountId,
        device_id: hub_core::ids::DeviceId,
        device_generation: u32,
    ) -> bool {
        self.session_id == session_id
            && self.account_id == account_id
            && self.device_id == device_id
            && self.device_generation == device_generation
    }
}

impl PacketDeliveryResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentActivityResponse {
    pub(super) revision: u64,
    pub(super) items: Vec<ActivityItemSnapshot>,
    pub(super) provider_items: Vec<ContentProviderActivitySnapshot>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityCursorSnapshot {
    created_at_ms: u64,
    delivery_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPageResponse {
    revision: u64,
    items: Vec<ActivityItemSnapshot>,
    next_cursor: Option<ActivityCursorSnapshot>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryActionResponse {
    revision: u64,
    attempted: u32,
    delivered: u32,
    deferred: u32,
    state: Option<DeliveryActionState>,
    mailbox_delete: Option<MailboxDeleteSnapshot>,
}

impl DeliveryActionResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum DeliveryActionState {
    Cancelled,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum MailboxDeleteSnapshot {
    NotQueued,
    Deleted,
    Failed,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ActivityItemSnapshot {
    delivery_id: String,
    packet_id: String,
    local_device_id: String,
    local_device_generation: u32,
    direction: ActivityDirectionSnapshot,
    peer_account_id: String,
    delivery_revision: u32,
    packet_kind: PacketKindSnapshot,
    content_type: String,
    byte_count: u64,
    created_at_ms: u64,
    state: ActivityStateSnapshot,
    local_delivery: Option<LocalDeliverySnapshot>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalDeliverySnapshot {
    attempt_count: u32,
    last_attempt_at_ms: Option<u64>,
    next_retry_at_ms: Option<u64>,
    terminal_at_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ActivityDirectionSnapshot {
    Incoming,
    Outgoing,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum PacketKindSnapshot {
    Generic,
    FriendRequest,
    FriendDecision,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ActivityStateSnapshot {
    Sent,
    Pending,
    Retrying,
    Received,
    Failed,
    Expired,
    Unavailable,
    Ignored,
    Blocked,
}

impl DesktopState {
    pub async fn send_packet(
        &self,
        peer_account_id: String,
        content_type: String,
        payload: Vec<u8>,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        if content_type.len() > ContentType::MAX_BYTES {
            return Err(DesktopStateError::ContentTypeTooLong);
        }
        let content_type =
            ContentType::new(content_type).map_err(|_| DesktopStateError::InvalidContentType)?;
        if payload.len() > INLINE_PLAINTEXT_PAYLOAD_BYTES {
            return Err(DesktopStateError::PacketPayloadTooLarge);
        }
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PacketNetworkUnavailable);
        }
        let authored_at_ms = now_ms()?;
        let binding = {
            let _operation = self.operations.lock().await;
            let StartupAccount::Ready(identity) = self.ready_account()? else {
                unreachable!("ready_account returned a non-ready account")
            };
            PacketAuthoringBinding {
                session_id: self.session_id,
                account_id: identity.account_id(),
                device_id: identity.device_id(),
                device_generation: identity.device_generation(),
                peer_account,
            }
        };
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(super::map_device_unlock_error)?;
        let _operation = self.operations.lock().await;
        if self.shutting_down.load(Ordering::Acquire)
            || !binding.matches(
                self.session_id,
                device.identity().account_id(),
                device.identity().device_id(),
                device.identity().device_generation(),
            )
        {
            device.lock();
            return Err(DesktopStateError::PacketNetworkUnavailable);
        }
        let account = self.ready_account()?;
        if !matches!(
            account,
            StartupAccount::Ready(identity)
                if binding.matches(
                    self.session_id,
                    identity.account_id(),
                    identity.device_id(),
                    identity.device_generation(),
                )
        ) {
            device.lock();
            return Err(DesktopStateError::PacketNetworkUnavailable);
        }
        let delivery = enqueue_friend_packet_for_retry(
            &self.app,
            device.signing_device(),
            binding.account_id,
            binding.peer_account,
            content_type,
            &payload,
            authored_at_ms,
        );
        device.lock();
        let delivery = delivery.map_err(|_| DesktopStateError::PacketDelivery)?;
        Ok(self.packet_delivery_response(binding.account_id, account, delivery))
    }

    pub async fn recent_activity(&self) -> Result<RecentActivityResponse, DesktopStateError> {
        let _operation = self.operations.lock().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let items = self
            .app
            .activity()
            .recent(identity.account_id(), 50)
            .map_err(|_| DesktopStateError::ActivityProjection)?;
        let provider_items = self.recent_content_provider_activity(identity.account_id())?;
        Ok(RecentActivityResponse {
            revision: self.revision.load(Ordering::Acquire),
            items: items.into_iter().map(ActivityItemSnapshot::from).collect(),
            provider_items,
        })
    }

    pub async fn activity_page(
        &self,
        after: Option<ActivityCursorSnapshot>,
    ) -> Result<ActivityPageResponse, DesktopStateError> {
        let _operation = self.operations.lock().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let after = after
            .map(|cursor| {
                Ok(ActivityQueryCursor::new(
                    identity.account_id(),
                    cursor.created_at_ms,
                    parse_delivery_id(&cursor.delivery_id)?,
                ))
            })
            .transpose()?;
        let page = self
            .app
            .activity()
            .history_page(identity.account_id(), after, ACTIVITY_PAGE_ITEMS)
            .map_err(|_| DesktopStateError::ActivityProjection)?;
        Ok(ActivityPageResponse {
            revision: self.revision.load(Ordering::Acquire),
            items: page
                .items
                .into_iter()
                .map(ActivityItemSnapshot::from)
                .collect(),
            next_cursor: page.next_cursor.map(ActivityCursorSnapshot::from),
        })
    }

    pub async fn retry_delivery(
        &self,
        peer_account_id: String,
        delivery_id: String,
    ) -> Result<DeliveryActionResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let delivery_id = parse_delivery_id(&delivery_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PacketNetworkUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::PacketNetworkUnavailable)
            .await?;
        let (result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::PacketNetworkUnavailable);
            }
            #[cfg(test)]
            enter_network_operation_gate(&self.delivery_action_gates, |gates| {
                gates.before_network.clone()
            })
            .await;
            let mut network = self.network.lock().await;
            if !self.network_operation_is_current(context)
                || network
                    .running_identity()
                    .is_some_and(|identity| identity != context.identity)
            {
                return Err(DesktopStateError::PacketNetworkUnavailable);
            }
            let result = network
                .retry_delivery(Arc::clone(&self.app), peer_account, delivery_id, now_ms()?)
                .await;
            let failure = packet_network_failure(result.as_ref().err());
            if result.is_ok() && network.running_identity() != Some(context.identity) {
                return Err(DesktopStateError::PacketNetworkUnavailable);
            }
            (
                result,
                network.is_configured(),
                network.is_running(),
                failure,
            )
        };
        #[cfg(test)]
        enter_network_operation_gate(&self.delivery_action_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        let _operation = self.operations.lock().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::PacketNetworkUnavailable);
        }
        self.set_runtime_network_status_for_generation(
            context.network_generation,
            configured,
            running,
            failure,
        );
        let report = result.map_err(|error| self.map_delivery_action_error(error))?;
        if report.unsupported > 0 {
            return Err(DesktopStateError::DeliveryNotRetryable);
        }
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(DeliveryActionResponse::from_retry((revision, report)))
    }

    pub async fn cancel_delivery(
        &self,
        peer_account_id: String,
        delivery_id: String,
    ) -> Result<DeliveryActionResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let delivery_id = parse_delivery_id(&delivery_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PacketNetworkUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::PacketNetworkUnavailable)
            .await?;
        // Captured once, before transport, and reused for the local fallback below.
        let now_ms = now_ms()?;
        let (network_cancel, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::PacketNetworkUnavailable);
            }
            #[cfg(test)]
            enter_network_operation_gate(&self.delivery_action_gates, |gates| {
                gates.before_network.clone()
            })
            .await;
            let mut network = self.network.lock().await;
            if !self.network_operation_is_current(context)
                || network
                    .running_identity()
                    .is_some_and(|identity| identity != context.identity)
            {
                return Err(DesktopStateError::PacketNetworkUnavailable);
            }
            let configured = network.is_configured();
            let network_cancel = network
                .cancel_delivery(Arc::clone(&self.app), peer_account, delivery_id, now_ms)
                .await;
            let failure = packet_network_failure(network_cancel.as_ref().err());
            if network_cancel.is_ok() && network.running_identity() != Some(context.identity) {
                return Err(DesktopStateError::PacketNetworkUnavailable);
            }
            (network_cancel, configured, network.is_running(), failure)
        };
        #[cfg(test)]
        enter_network_operation_gate(&self.delivery_action_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        let _operation = self.operations.lock().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::PacketNetworkUnavailable);
        }
        self.set_runtime_network_status_for_generation(
            context.network_generation,
            configured,
            running,
            failure,
        );
        // The local fallback is local-store-only (see
        // `hub_app::delivery_retry::DeliveryRetry::cancel_local`, which delegates to
        // `cancel_local_capture` and never touches the network), so running it here,
        // under the freshly reacquired and revalidated `operations` lock, is safe.
        let report = match network_cancel {
            Ok(report) => Ok(report),
            Err(_) => self
                .app
                .delivery_retry()
                .cancel_local(
                    context.identity.account_id(),
                    peer_account,
                    delivery_id,
                    now_ms,
                )
                .await
                .map_err(|_| DesktopStateError::DeliveryAction),
        };
        let report = report?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(DeliveryActionResponse::from_cancel((revision, report)))
    }

    fn packet_delivery_response(
        &self,
        account_id: hub_core::ids::AccountId,
        account: StartupAccount,
        delivery: FriendPacketDelivery,
    ) -> PacketDeliveryResponse {
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        packet_delivery_response_from(
            revision,
            account_id,
            delivery,
            self.build_snapshot(account, revision),
        )
    }

    fn map_delivery_action_error(&self, error: DesktopPacketNetworkError) -> DesktopStateError {
        self.revision.fetch_add(1, Ordering::AcqRel);
        if matches!(error, DesktopPacketNetworkError::Unconfigured) {
            DesktopStateError::PacketNetworkUnavailable
        } else {
            DesktopStateError::DeliveryAction
        }
    }
}

fn packet_network_failure(
    error: Option<&DesktopPacketNetworkError>,
) -> Option<hub_app::AccountNetworkFailureClass> {
    match error {
        Some(DesktopPacketNetworkError::Supervisor(error)) => Some(error.failure_class()),
        Some(DesktopPacketNetworkError::Packet(hub_app::AccountPacketError::Network(error))) => {
            Some(error.failure_class())
        }
        _ => None,
    }
}

impl From<ActivityQueryCursor> for ActivityCursorSnapshot {
    fn from(cursor: ActivityQueryCursor) -> Self {
        Self {
            created_at_ms: cursor.created_at_ms(),
            delivery_id: encode_id(cursor.delivery_id().as_bytes()),
        }
    }
}

impl DeliveryActionResponse {
    fn from_retry((revision, report): (u64, DeliveryRetryRuntimeReport)) -> Self {
        Self {
            revision,
            attempted: report.attempted,
            delivered: report.delivered,
            deferred: report.deferred,
            state: None,
            mailbox_delete: None,
        }
    }

    fn from_cancel((revision, report): (u64, DeliveryCancelReport)) -> Self {
        Self {
            revision,
            attempted: 0,
            delivered: 0,
            deferred: 0,
            state: Some(DeliveryActionState::Cancelled),
            mailbox_delete: Some(match report.mailbox_delete {
                MailboxDeleteResult::NotQueued => MailboxDeleteSnapshot::NotQueued,
                MailboxDeleteResult::Deleted => MailboxDeleteSnapshot::Deleted,
                MailboxDeleteResult::Failed => MailboxDeleteSnapshot::Failed,
            }),
        }
    }
}

fn packet_delivery_response_from(
    revision: u64,
    account_id: hub_core::ids::AccountId,
    delivery: FriendPacketDelivery,
    snapshot: Result<AppSnapshot, DesktopStateError>,
) -> PacketDeliveryResponse {
    let snapshot_refresh_failed = snapshot.is_err();
    PacketDeliveryResponse {
        revision,
        snapshot: snapshot.ok(),
        account_id: encode_id(account_id.as_bytes()),
        peer_account_id: encode_id(delivery.peer_account.as_bytes()),
        delivery_id: encode_id(delivery.delivery_id.as_bytes()),
        packet_id: encode_id(delivery.packet_id.as_bytes()),
        delivery_path: delivery.path.into(),
        receipt_verified: matches!(delivery.path, hub_app::FriendDeliveryPath::DirectReceipt),
        outbox_pending: !matches!(delivery.path, hub_app::FriendDeliveryPath::DirectReceipt),
        delivery_state_degraded: delivery.delivery_state_degraded,
        snapshot_refresh_failed,
    }
}

impl From<NetworkActivityItem> for ActivityItemSnapshot {
    fn from(item: NetworkActivityItem) -> Self {
        Self {
            delivery_id: encode_id(item.delivery_id.as_bytes()),
            packet_id: encode_id(item.packet_id.as_bytes()),
            local_device_id: encode_id(item.author_device_id.as_bytes()),
            local_device_generation: item.author_device_generation,
            direction: if item.direction == ActivityDirection::SENT {
                ActivityDirectionSnapshot::Outgoing
            } else {
                ActivityDirectionSnapshot::Incoming
            },
            peer_account_id: encode_id(item.peer_account.as_bytes()),
            delivery_revision: item.delivery_revision,
            packet_kind: if item.packet_kind == PacketKind::GENERIC {
                PacketKindSnapshot::Generic
            } else if item.packet_kind == PacketKind::FRIEND_REQUEST {
                PacketKindSnapshot::FriendRequest
            } else {
                PacketKindSnapshot::FriendDecision
            },
            content_type: item.content_type.as_str().to_owned(),
            byte_count: item.byte_count,
            created_at_ms: item.created_at_ms,
            state: item.state.into(),
            local_delivery: item.local_delivery.map(|details| LocalDeliverySnapshot {
                attempt_count: details.attempt_count,
                last_attempt_at_ms: details.last_attempt_at_ms,
                next_retry_at_ms: details.next_retry_at_ms,
                terminal_at_ms: details.terminal_at_ms,
            }),
        }
    }
}

impl From<NetworkActivityState> for ActivityStateSnapshot {
    fn from(state: NetworkActivityState) -> Self {
        match state {
            NetworkActivityState::Sent => Self::Sent,
            NetworkActivityState::Pending => Self::Pending,
            NetworkActivityState::Retrying => Self::Retrying,
            NetworkActivityState::Received => Self::Received,
            NetworkActivityState::Failed => Self::Failed,
            NetworkActivityState::Expired => Self::Expired,
            NetworkActivityState::Unavailable => Self::Unavailable,
            NetworkActivityState::Ignored => Self::Ignored,
            NetworkActivityState::Blocked => Self::Blocked,
        }
    }
}

#[cfg(test)]
mod tests {
    use hub_app::{AccountNetworkFailureClass, FriendDeliveryPath, FriendPacketDelivery};
    use hub_core::ids::{AccountId, DeliveryId, PacketId};

    use super::*;

    #[test]
    fn packet_network_failure_preserves_nested_supervisor_cause() {
        let error = DesktopPacketNetworkError::Packet(hub_app::AccountPacketError::Network(
            hub_app::AccountNetworkSupervisorError::Stopped,
        ));

        assert_eq!(
            packet_network_failure(Some(&error)),
            Some(AccountNetworkFailureClass::SupervisorStopped)
        );
    }

    #[test]
    fn post_authoring_snapshot_failure_preserves_delivery_ids() {
        let delivery = FriendPacketDelivery {
            peer_account: AccountId::from_bytes([1; 32]),
            delivery_id: DeliveryId::from_bytes([2; 16]),
            packet_id: PacketId::from_bytes([3; 32]),
            path: FriendDeliveryPath::Deferred,
            delivery_state_degraded: false,
        };
        let response = packet_delivery_response_from(
            9,
            AccountId::from_bytes([4; 32]),
            delivery,
            Err(DesktopStateError::ActivityProjection),
        );

        assert_eq!(response.revision, 9);
        assert_eq!(response.delivery_id, encode_id(&[2; 16]));
        assert_eq!(response.packet_id, encode_id(&[3; 32]));
        assert_eq!(response.account_id, encode_id(&[4; 32]));
        assert_eq!(response.peer_account_id, encode_id(&[1; 32]));
        assert!(response.snapshot.is_none());
        assert!(response.snapshot_refresh_failed);
    }

    #[test]
    fn packet_authoring_binding_rejects_every_identity_retarget() {
        let binding = PacketAuthoringBinding {
            session_id: 7,
            account_id: AccountId::from_bytes([1; 32]),
            device_id: hub_core::ids::DeviceId::from_bytes([2; 32]),
            device_generation: 3,
            peer_account: AccountId::from_bytes([4; 32]),
        };
        assert!(binding.matches(
            7,
            AccountId::from_bytes([1; 32]),
            hub_core::ids::DeviceId::from_bytes([2; 32]),
            3,
        ));
        for candidate in [
            (8, [1; 32], [2; 32], 3),
            (7, [5; 32], [2; 32], 3),
            (7, [1; 32], [6; 32], 3),
            (7, [1; 32], [2; 32], 4),
        ] {
            assert!(!binding.matches(
                candidate.0,
                AccountId::from_bytes(candidate.1),
                hub_core::ids::DeviceId::from_bytes(candidate.2),
                candidate.3,
            ));
        }
    }
}
