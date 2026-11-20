use std::sync::{Arc, atomic::Ordering};

use hub_app::{
    ActivityQueryCursor, DeliveryCancelReport, DeliveryRetryRuntimeReport, FriendPacketDelivery,
    NetworkActivityItem, NetworkActivityReason, NetworkActivityState,
    enqueue_friend_packet_completing_send, enqueue_friend_packet_for_retry,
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

const ACTIVITY_PAGE_ITEMS: usize = 50;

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

    /// The peer's account id, lowercase hex.
    #[must_use]
    pub fn peer_account_id(&self) -> &str {
        &self.peer_account_id
    }

    /// The new delivery's id, lowercase hex.
    #[must_use]
    pub fn delivery_id(&self) -> &str {
        &self.delivery_id
    }

    /// The new packet's id, lowercase hex.
    #[must_use]
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn packet_id(&self) -> &str {
        &self.packet_id
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentActivityResponse {
    pub(super) revision: u64,
    pub(super) items: Vec<ActivityItemSnapshot>,
    pub(super) provider_items: Vec<ContentProviderActivitySnapshot>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageDeliverySnapshot {
    delivery_id: String,
    packet_id: String,
    peer_account_id: String,
    direction: ActivityDirectionSnapshot,
    packet_kind: PacketKindSnapshot,
    state: ActivityStateSnapshot,
    local_delivery: Option<LocalDeliverySnapshot>,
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
    retry: Option<DeliveryRetryOutcomeSnapshot>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeliveryRetryOutcomeSnapshot {
    outcome: &'static str,
    attempted_at_ms: Option<u64>,
    completed_at_ms: u64,
    reason: &'static str,
    failure_stage: Option<&'static str>,
    failure_code: Option<u16>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivityDeliveryIssueSnapshot {
    reason: &'static str,
    source: &'static str,
    retry_available: bool,
    cancel_available: bool,
    needs_user_action: bool,
    recovery: &'static str,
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
    issue: ActivityDeliveryIssueSnapshot,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalDeliverySnapshot {
    attempt_count: u32,
    last_attempt_at_ms: Option<u64>,
    next_retry_at_ms: Option<u64>,
    terminal_at_ms: Option<u64>,
    /// DM-7: a mailbox of the peer holds the pending delivery's newest revision.
    mailbox_stored: bool,
    progress: Option<&'static str>,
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
        self.send_packet_for_request(
            peer_account,
            hub_app::DirectMessageDraft {
                content_type,
                payload,
            },
            None,
        )
        .await
    }

    /// The typed send every DM send reaches, [`Self::send_packet`] after its
    /// IPC parse and each internal send alike: it holds the payload to its
    /// bound and a text DM to its characters. With the send request
    /// `request_id` of this device's user (FE-02), the enqueue drops the
    /// request's unsent row and keeps the delivery as its receipt in one
    /// write, and a request that committed already answers with its delivery
    /// and queues nothing.
    pub(super) async fn send_packet_for_request(
        &self,
        peer_account: hub_core::ids::AccountId,
        draft: hub_app::DirectMessageDraft,
        request_id: Option<hub_store::SendRequestId>,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        self.send_packet_owing_poll(peer_account, draft, request_id, None)
            .await
    }

    /// [`Self::send_packet_for_request`], with the definition a poll's
    /// fallback message owes kept in the message's own commit.
    pub(super) async fn send_packet_owing_poll(
        &self,
        peer_account: hub_core::ids::AccountId,
        draft: hub_app::DirectMessageDraft,
        request_id: Option<hub_store::SendRequestId>,
        owed_poll: Option<&hub_core::direct_message::DirectMessagePoll>,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let hub_app::DirectMessageDraft {
            content_type,
            payload,
        } = draft;
        if payload.len() > INLINE_PLAINTEXT_PAYLOAD_BYTES {
            return Err(DesktopStateError::PacketPayloadTooLarge);
        }
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PacketNetworkUnavailable);
        }
        let authored_at_ms = now_ms()?;
        let binding = {
            let _operation = self.operations.write().await;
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
        // MEDIUM-1: one deadline for the whole send. Every other command waits
        // for `operations`, keeping the composer's next unsent message among
        // them, so the account view the enqueue authorizes against is made
        // current before it is taken: joining another reader's rebuild, or
        // running one, may take seconds. Under it the enqueue reads the stored
        // view only and never waits; a view an evidence write dropped in
        // between fails it at once, committing nothing, and the send tries
        // again with `operations` released until the deadline.
        let deadline = std::time::Instant::now() + hub_app::ACCOUNT_VIEW_WAIT;
        let (operation, delivery) = loop {
            let view_current = hub_app::run_store_work(|| {
                self.app
                    .await_current_account_view(binding.account_id, deadline)
            });
            let operation = self.operations.write().await;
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
            // R-DESK-1: the enqueue writes the outbox and its index on the store.
            let delivery = hub_app::run_store_work(|| {
                hub_app::with_stored_account_view(|| match (request_id, owed_poll) {
                    (_, Some(owed)) => hub_app::enqueue_friend_packet_owing_poll(
                        &self.app,
                        device.signing_device(),
                        binding.account_id,
                        binding.peer_account,
                        content_type.clone(),
                        &payload,
                        authored_at_ms,
                        owed,
                    ),
                    (Some(request_id), None) => enqueue_friend_packet_completing_send(
                        &self.app,
                        device.signing_device(),
                        binding.account_id,
                        binding.peer_account,
                        content_type.clone(),
                        &payload,
                        authored_at_ms,
                        request_id,
                    ),
                    (None, None) => enqueue_friend_packet_for_retry(
                        &self.app,
                        device.signing_device(),
                        binding.account_id,
                        binding.peer_account,
                        content_type.clone(),
                        &payload,
                        authored_at_ms,
                    ),
                })
            });
            match delivery {
                Err(error)
                    if view_current
                        && error.is_account_view_unavailable()
                        && std::time::Instant::now() < deadline =>
                {
                    drop(operation);
                }
                delivery => break (operation, delivery),
            }
        };
        device.lock();
        // G7-02: the enqueue is what `operations` serializes; the response's account snapshot is
        // read after it, as `snapshot` reads one, so other commands do not wait for it.
        drop(operation);
        // The person sees `packet_delivery_failed`; the log keeps why (SW-16:
        // a full disk, SW-19: a send during a network restart).
        let delivery = delivery.map_err(|error| {
            tracing::warn!(
                peer = %encode_id(binding.peer_account.as_bytes()),
                error = %error,
                detail = ?error,
                "packet send: queueing the packet failed"
            );
            match error {
                hub_app::FriendPacketOutboundError::SendRequestMismatch => {
                    DesktopStateError::SendRequestMismatch
                }
                _ => DesktopStateError::PacketDelivery,
            }
        })?;
        // R-DESK-1: the account projection may rebuild the account view.
        Ok(hub_app::run_store_work(|| {
            self.packet_delivery_response(binding.account_id, delivery)
        }))
    }

    pub async fn recent_activity(&self) -> Result<RecentActivityResponse, DesktopStateError> {
        let _operation = self.operations.write().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let items = self
            .app
            .activity()
            .recent(identity.account_id(), 50)
            .map_err(|error| {
                tracing::warn!(
                    operation = "recent_activity",
                    cause = %error,
                    "activity query failed"
                );
                DesktopStateError::ActivityProjection
            })?;
        let provider_items = self.recent_content_provider_activity(identity.account_id())?;
        let blocked = self.chat_lock_blocked_targets();
        Ok(RecentActivityResponse {
            revision: self.revision.load(Ordering::Acquire),
            items: items
                .into_iter()
                .filter(|item| !blocked.contains(&hub_store::ChatLockTarget::dm(item.peer_account)))
                .map(ActivityItemSnapshot::from)
                .collect(),
            provider_items,
        })
    }

    pub async fn message_deliveries(
        &self,
        peer_account_id: String,
        delivery_ids: Vec<String>,
    ) -> Result<Vec<MessageDeliverySnapshot>, DesktopStateError> {
        if delivery_ids.len() > hub_app::MAX_MESSAGE_DELIVERY_QUERY {
            return Err(DesktopStateError::ActivityProjection);
        }
        let peer = parse_account_id(&peer_account_id)?;
        let ids = delivery_ids
            .iter()
            .map(|id| parse_delivery_id(id))
            .collect::<Result<Vec<_>, _>>()?;
        let _operation = self.operations.write().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let items = self
            .app
            .activity()
            .message_deliveries(identity.account_id(), peer, &ids)
            .map_err(|error| {
                tracing::warn!(%error, "message delivery evidence query failed");
                DesktopStateError::ActivityProjection
            })?;
        Ok(items
            .into_iter()
            .map(|item| MessageDeliverySnapshot {
                delivery_id: encode_id(item.delivery_id.as_bytes()),
                packet_id: encode_id(item.packet_id.as_bytes()),
                peer_account_id: peer_account_id.clone(),
                direction: ActivityDirectionSnapshot::Outgoing,
                packet_kind: PacketKindSnapshot::Generic,
                state: item.state.into(),
                local_delivery: item.local_delivery.map(Into::into),
            })
            .collect())
    }

    pub async fn activity_page(
        &self,
        after: Option<ActivityCursorSnapshot>,
    ) -> Result<ActivityPageResponse, DesktopStateError> {
        let _operation = self.operations.write().await;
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
            .map_err(|error| {
                tracing::warn!(
                    operation = "activity_page",
                    cause = %error,
                    "activity query failed"
                );
                DesktopStateError::ActivityProjection
            })?;
        let blocked = self.chat_lock_blocked_targets();
        Ok(ActivityPageResponse {
            revision: self.revision.load(Ordering::Acquire),
            items: page
                .items
                .into_iter()
                .filter(|item| !blocked.contains(&hub_store::ChatLockTarget::dm(item.peer_account)))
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
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let (result, configured, running, failure, attempted_at_ms) = {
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
            let attempted_at_ms = now_ms()?;
            let result = network
                .retry_delivery(
                    Arc::clone(&self.app),
                    peer_account,
                    delivery_id,
                    attempted_at_ms,
                )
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
                attempted_at_ms,
            )
        };
        #[cfg(test)]
        enter_network_operation_gate(&self.delivery_action_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        let _operation = self.operations.write().await;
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
        Ok(DeliveryActionResponse::from_retry(
            (revision, report),
            attempted_at_ms,
            now_ms()?,
        ))
    }

    /// Stops local send work under the captured account lifetime; no network is prepared.
    pub async fn cancel_delivery(
        &self,
        peer_account_id: String,
        delivery_id: String,
    ) -> Result<DeliveryActionResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let delivery_id = parse_delivery_id(&delivery_id)?;
        self.cancel_delivery_typed(peer_account, delivery_id).await
    }

    pub(super) async fn cancel_delivery_typed(
        &self,
        peer_account: hub_core::ids::AccountId,
        delivery_id: hub_core::ids::DeliveryId,
    ) -> Result<DeliveryActionResponse, DesktopStateError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PacketNetworkUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::PacketNetworkUnavailable)
            .await?;
        let now_ms = now_ms()?;
        // Shared action test gates still exercise capture/commit lifetime races.
        #[cfg(test)]
        enter_network_operation_gate(&self.delivery_action_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        #[cfg(test)]
        enter_network_operation_gate(&self.delivery_action_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::PacketNetworkUnavailable);
        }
        let report = self
            .app
            .delivery_retry()
            .cancel_local(
                context.identity.account_id(),
                peer_account,
                delivery_id,
                now_ms,
            )
            .await
            .map_err(|_| DesktopStateError::DeliveryAction)?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(DeliveryActionResponse::from_cancel((revision, report)))
    }

    pub(super) fn packet_delivery_response(
        &self,
        account_id: hub_core::ids::AccountId,
        delivery: FriendPacketDelivery,
    ) -> PacketDeliveryResponse {
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        // The account as it is now, as `snapshot` reads it: `operations` is released by now, so a
        // revoke or sign-out in between must not come back as Ready under a newer revision.
        let snapshot = self
            .account
            .lock()
            .map(|account| *account)
            .map_err(|_| DesktopStateError::StateUnavailable)
            .and_then(|account| self.snapshot_for(account, revision));
        packet_delivery_response_from(revision, account_id, delivery, snapshot)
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
    fn from_retry(
        (revision, report): (u64, DeliveryRetryRuntimeReport),
        attempted_at_ms: u64,
        completed_at_ms: u64,
    ) -> Self {
        Self {
            revision,
            attempted: report.attempted,
            delivered: report.delivered,
            deferred: report.deferred,
            state: None,
            retry: Some(retry_outcome_snapshot(
                report,
                attempted_at_ms,
                completed_at_ms,
            )),
        }
    }

    fn from_cancel((revision, report): (u64, DeliveryCancelReport)) -> Self {
        Self {
            revision,
            attempted: 0,
            delivered: 0,
            deferred: 0,
            state: (report.status.state == hub_store::OutboxState::Cancelled)
                .then_some(DeliveryActionState::Cancelled),
            retry: None,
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
        outbox_pending: super::friendship::outbox_pending(delivery.path),
        delivery_state_degraded: delivery.delivery_state_degraded,
        snapshot_refresh_failed,
    }
}

impl From<NetworkActivityItem> for ActivityItemSnapshot {
    fn from(item: NetworkActivityItem) -> Self {
        let issue = activity_issue_snapshot(&item);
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
            } else {
                PacketKindSnapshot::FriendDecision
            },
            content_type: item.content_type.as_str().to_owned(),
            byte_count: item.byte_count,
            created_at_ms: item.created_at_ms,
            state: item.state.into(),
            local_delivery: item.local_delivery.map(Into::into),
            issue,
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

fn activity_issue_snapshot(item: &NetworkActivityItem) -> ActivityDeliveryIssueSnapshot {
    let pending = item.direction == ActivityDirection::SENT
        && matches!(
            item.state,
            NetworkActivityState::Pending | NetworkActivityState::Retrying
        )
        && item.local_delivery.is_some();
    let (reason, recovery) = match item.reason {
        NetworkActivityReason::Queued => ("queued", "wait"),
        NetworkActivityReason::ConfirmationPending => ("confirmation_pending", "wait"),
        NetworkActivityReason::LocalReceiptMissing => {
            ("local_receipt_missing", "check_other_device")
        }
        NetworkActivityReason::LocalDeliveryMissing => {
            ("local_delivery_missing", "check_other_device")
        }
        NetworkActivityReason::Cancelled => ("cancelled", "none"),
        NetworkActivityReason::Expired => ("expired", "open_conversation"),
        NetworkActivityReason::DeliveryStopped => ("delivery_stopped", "open_conversation"),
        NetworkActivityReason::None => ("none", "none"),
    };
    ActivityDeliveryIssueSnapshot {
        reason,
        source: if item.reason == NetworkActivityReason::LocalDeliveryMissing {
            "unknown"
        } else {
            "local_state"
        },
        retry_available: pending && item.packet_kind == PacketKind::GENERIC,
        cancel_available: pending,
        needs_user_action: item.reason == NetworkActivityReason::DeliveryStopped,
        recovery,
    }
}

/// This is the exact one-delivery manual report; automatic/global historical diagnostics
/// are deliberately not consulted or attributed to a row.
fn retry_outcome_snapshot(
    report: DeliveryRetryRuntimeReport,
    attempted_at_ms: u64,
    completed_at_ms: u64,
) -> DeliveryRetryOutcomeSnapshot {
    let failure = report.exact.representative_failure;
    let failure_stage = failure.map(|failure| match failure.stage {
        hub_app::ExactDeliveryFailureStage::RouteAuthority => "route_authority",
        hub_app::ExactDeliveryFailureStage::Connect => "connect",
        hub_app::ExactDeliveryFailureStage::PeerLacksProtocol => "peer_lacks_protocol",
        hub_app::ExactDeliveryFailureStage::Stream => "stream",
        hub_app::ExactDeliveryFailureStage::Frame => "frame",
        hub_app::ExactDeliveryFailureStage::Resource => "resource",
        hub_app::ExactDeliveryFailureStage::Timeout => "timeout",
        hub_app::ExactDeliveryFailureStage::ReceiptSettlement => "receipt_settlement",
    });
    let reason = match failure_stage {
        Some("receipt_settlement") => "confirmation_unverified",
        Some("peer_lacks_protocol") => "peer_needs_update",
        Some("connect" | "stream" | "timeout") => "peer_unreachable",
        Some(_) => "local_failure",
        None if report.failed_routes > 0 => "local_failure",
        None => "confirmation_pending",
    };
    let outcome = if report.delivered > 0 {
        "delivered"
    } else if report.mailbox_acknowledged > 0 {
        "mailbox_queued"
    } else if report.attempted > 0 {
        "still_waiting"
    } else {
        "not_attempted"
    };
    DeliveryRetryOutcomeSnapshot {
        outcome,
        attempted_at_ms: (report.attempted > 0
            || report.mailbox_acknowledged > 0
            || report.mailbox_failed > 0)
            .then_some(attempted_at_ms),
        completed_at_ms,
        reason: if report.delivered > 0 { "none" } else { reason },
        failure_stage,
        failure_code: failure.map(|failure| failure.code.get()),
    }
}

impl From<hub_app::LocalDeliveryDetails> for LocalDeliverySnapshot {
    fn from(details: hub_app::LocalDeliveryDetails) -> Self {
        Self {
            attempt_count: details.attempt_count,
            last_attempt_at_ms: details.last_attempt_at_ms,
            next_retry_at_ms: details.next_retry_at_ms,
            terminal_at_ms: details.terminal_at_ms,
            mailbox_stored: details.mailbox_stored,
            progress: details.progress.and_then(|progress| {
                use hub_core::mailbox::storage_types::client_send::DeliveryProgress;
                match progress {
                    DeliveryProgress::SENDING => Some("sending"),
                    DeliveryProgress::SENT => Some("sent"),
                    DeliveryProgress::DELIVERED => Some("delivered"),
                    DeliveryProgress::READ => Some("read"),
                    _ => None,
                }
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use hub_app::{AccountNetworkFailureClass, FriendDeliveryPath, FriendPacketDelivery};
    use hub_core::ids::{AccountId, DeliveryId, PacketId};

    use super::*;

    #[test]
    fn exact_retry_feedback_keeps_this_attempts_failure_and_does_not_claim_a_missing_attempt() {
        let mut report = DeliveryRetryRuntimeReport {
            attempted: 1,
            deferred: 1,
            ..Default::default()
        };
        report.exact.representative_failure = Some(hub_app::ExactDeliveryFailure {
            lane: hub_app::ExactDeliveryLane::Generic,
            stage: hub_app::ExactDeliveryFailureStage::ReceiptSettlement,
            code: std::num::NonZeroU16::new(50).unwrap(),
        });
        let response =
            serde_json::to_value(DeliveryActionResponse::from_retry((7, report), 100, 200))
                .unwrap();
        assert_eq!(response["retry"]["outcome"], "still_waiting");
        assert_eq!(response["retry"]["reason"], "confirmation_unverified");
        assert_eq!(response["retry"]["failureStage"], "receipt_settlement");
        assert_eq!(response["retry"]["failureCode"], 50);
        assert_eq!(response["retry"]["attemptedAtMs"], 100);
        assert_eq!(response["retry"]["completedAtMs"], 200);
        let no_attempt = serde_json::to_value(DeliveryActionResponse::from_retry(
            (8, Default::default()),
            300,
            400,
        ))
        .unwrap();
        assert_eq!(no_attempt["retry"]["outcome"], "not_attempted");
        assert!(no_attempt["retry"]["attemptedAtMs"].is_null());
        assert!(no_attempt["retry"]["failureCode"].is_null());
    }

    #[test]
    fn exact_retry_feedback_separates_mailbox_queueing_from_verified_delivery() {
        for (report, outcome) in [
            (
                DeliveryRetryRuntimeReport {
                    attempted: 1,
                    mailbox_acknowledged: 1,
                    ..Default::default()
                },
                "mailbox_queued",
            ),
            (
                DeliveryRetryRuntimeReport {
                    attempted: 1,
                    delivered: 1,
                    ..Default::default()
                },
                "delivered",
            ),
        ] {
            let result = serde_json::to_value(retry_outcome_snapshot(report, 100, 200)).unwrap();
            assert_eq!(result["outcome"], outcome);
            assert_eq!(result["attemptedAtMs"], 100);
            if outcome == "delivered" {
                assert_eq!(result["reason"], "none");
            }
        }
    }

    #[test]
    fn activity_issue_capabilities_hide_incoming_terminal_and_unsupported_retries() {
        use hub_core::{ids::DeviceId, wire::ContentType};
        let mut item = NetworkActivityItem {
            author_device_id: DeviceId::from_bytes([2; 32]),
            author_device_generation: 1,
            direction: ActivityDirection::SENT,
            peer_account: AccountId::from_bytes([3; 32]),
            delivery_id: DeliveryId::from_bytes([4; 16]),
            packet_id: PacketId::from_bytes([5; 32]),
            delivery_revision: 0,
            packet_kind: PacketKind::GENERIC,
            content_type: ContentType::new("text/plain".to_owned()).unwrap(),
            byte_count: 1,
            created_at_ms: 1,
            state: NetworkActivityState::Retrying,
            reason: NetworkActivityReason::ConfirmationPending,
            local_delivery: Some(hub_app::LocalDeliveryDetails {
                attempt_count: 4,
                last_attempt_at_ms: Some(1),
                next_retry_at_ms: Some(2),
                terminal_at_ms: None,
                mailbox_stored: false,
                progress: None,
            }),
        };
        let waiting = activity_issue_snapshot(&item);
        assert!(waiting.retry_available && waiting.cancel_available);
        assert!(!waiting.needs_user_action);
        item.packet_kind = PacketKind::FRIEND_DECISION;
        assert!(!activity_issue_snapshot(&item).retry_available);
        assert!(activity_issue_snapshot(&item).cancel_available);
        for reason in [
            NetworkActivityReason::Cancelled,
            NetworkActivityReason::Expired,
            NetworkActivityReason::DeliveryStopped,
        ] {
            item.reason = reason;
            item.state = NetworkActivityState::Failed;
            let issue = activity_issue_snapshot(&item);
            assert!(!issue.retry_available && !issue.cancel_available);
            assert_eq!(
                issue.needs_user_action,
                reason == NetworkActivityReason::DeliveryStopped
            );
        }
        item.direction = ActivityDirection::RECEIVED;
        item.state = NetworkActivityState::Unavailable;
        item.reason = NetworkActivityReason::LocalReceiptMissing;
        item.local_delivery = None;
        let missing = activity_issue_snapshot(&item);
        assert_eq!(missing.reason, "local_receipt_missing");
        assert!(
            !missing.retry_available && !missing.cancel_available && !missing.needs_user_action
        );
    }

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
