use std::sync::Arc;

use hub_core::{
    codec::encode_canonical_body,
    friend_v2::{FriendDecisionBodyV2, FriendPacketBodyV2, FriendRequestBodyV2},
    ids::{AccountId, IrohEndpointId, MailboxInboxId, MailboxRequestId, ManifestId},
    limits::{ALLOWED_CLOCK_SKEW_MS, DEFAULT_MAILBOX_COPY_TTL_MS},
    mailbox::{
        MailboxAuthorizedRequestV1, MailboxDeleteIntentV1, MailboxDeviceCommandUnsignedV1,
        MailboxRefreshIntentV1, MailboxSubmitRequestV1, derive_friend_submission_capability_id,
        derive_mailbox_payload_hash, mailbox_packet_item_id,
    },
    manifest::ManifestProofBytesV1,
    wire::{
        FriendSubmissionSecretV1, MailboxItemKindV1, MailboxOperationV1, MailboxOutcomeV1,
        PacketKindV1, WireVersionV1, WireVersionV2,
    },
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    FriendControlBodyV2, FriendPacketClientV2, FriendRequestClientV2, IrohEndpoint,
    IrohEndpointAddr, MailboxClientV1, MailboxItemFrameV1,
};
use hub_store::OutboxStatus;

use crate::HubApp;

const MAILBOX_MAINTENANCE_INTERVAL_MS: u64 = 21_600_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    base_delay_ms: u64,
    max_delay_ms: u64,
}

impl RetryPolicy {
    pub fn new(base_delay_ms: u64, max_delay_ms: u64) -> Result<Self, DeliveryRetryError> {
        if base_delay_ms == 0 || max_delay_ms < base_delay_ms {
            return Err(DeliveryRetryError::InvalidPolicy);
        }
        Ok(Self {
            base_delay_ms,
            max_delay_ms,
        })
    }

    #[must_use]
    pub fn next_retry_at(self, attempted_at_ms: u64, prior_attempt_count: u32) -> u64 {
        let delay = self
            .base_delay_ms
            .saturating_mul(1_u64 << prior_attempt_count.min(31))
            .min(self.max_delay_ms);
        attempted_at_ms.saturating_add(delay)
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            base_delay_ms: 5_000,
            max_delay_ms: 300_000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryRetryReport {
    pub attempted: u32,
    pub delivered: u32,
    pub deferred: u32,
    pub unsupported: u32,
    pub mailbox_acknowledged: u32,
    pub mailbox_failed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxDeleteResult {
    NotQueued,
    Deleted,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryCancelReport {
    pub status: OutboxStatus,
    pub mailbox_delete: MailboxDeleteResult,
}

pub struct DeliveryRetry<'app> {
    app: &'app HubApp,
    friend_control: FriendRequestClientV2,
    friend_packet: FriendPacketClientV2,
    mailbox: MailboxClientV1,
    policy: RetryPolicy,
}

#[derive(Clone, Debug)]
pub struct DeliveryMailboxTarget {
    destination: IrohEndpointAddr,
    local_account: AccountId,
    peer_account: AccountId,
    inbox_id: MailboxInboxId,
    submission_secret: FriendSubmissionSecretV1,
    sender: Arc<DeviceKeyBundle>,
    sender_manifest_id: ManifestId,
    sender_mailbox_inbox_id: MailboxInboxId,
    sender_endpoint_id: IrohEndpointId,
    sender_manifest_proof: ManifestProofBytesV1,
}

#[derive(Clone, Debug)]
pub struct DeliveryMailboxDeleteTarget {
    destination: IrohEndpointAddr,
    local_account: AccountId,
    peer_account: AccountId,
    sender: Arc<DeviceKeyBundle>,
    sender_manifest_id: ManifestId,
    sender_mailbox_inbox_id: MailboxInboxId,
    sender_endpoint_id: IrohEndpointId,
    sender_manifest_proof: ManifestProofBytesV1,
}

#[derive(Clone, Copy, Debug)]
pub struct DeliveryRetryTarget<'proof> {
    pub destination: &'proof IrohEndpointAddr,
    pub mailbox: Option<&'proof DeliveryMailboxTarget>,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub local_manifest_proof: &'proof ManifestProofBytesV1,
}

impl<'app> DeliveryRetry<'app> {
    pub(crate) fn new(app: &'app HubApp) -> Self {
        Self {
            app,
            friend_control: FriendRequestClientV2::new(),
            friend_packet: FriendPacketClientV2::new(),
            mailbox: MailboxClientV1::new(),
            policy: RetryPolicy::default(),
        }
    }

    #[must_use]
    pub fn with_policy(mut self, policy: RetryPolicy) -> Self {
        self.policy = policy;
        self
    }

    pub async fn cancel_with_mailbox_delete(
        &self,
        endpoint: &IrohEndpoint,
        mailbox: Option<&DeliveryMailboxDeleteTarget>,
        delivery_id: hub_core::ids::DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<DeliveryCancelReport, DeliveryRetryError> {
        let lock = self
            .app
            .delivery_lock(delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let _guard = lock.lock().await;
        let delivery = self.app.store().outbox().get(delivery_id)?;
        let status = self.app.deliveries().cancel(delivery_id, cancelled_at_ms)?;
        let mailbox_delete = match delivery
            .and_then(|delivery| delivery.mailbox_copy.map(|copy| (delivery.envelope, copy)))
        {
            None => MailboxDeleteResult::NotQueued,
            Some((envelope, copy)) => match mailbox {
                Some(target)
                    if self
                        .delete_mailbox_copy(endpoint, target, &envelope, copy, cancelled_at_ms)
                        .await =>
                {
                    MailboxDeleteResult::Deleted
                }
                _ => MailboxDeleteResult::Failed,
            },
        };
        Ok(DeliveryCancelReport {
            status,
            mailbox_delete,
        })
    }

    pub async fn flush_route(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        now_ms: u64,
        limit: usize,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        let DeliveryRetryTarget {
            destination,
            mailbox,
            local_account,
            peer_account,
            local_manifest_proof,
        } = target;
        let due = self.app.deliveries().pending_due_for_route(
            now_ms,
            local_account,
            peer_account,
            limit,
        )?;
        let mut report = DeliveryRetryReport::default();
        for queued_delivery in due {
            let delivery_id = queued_delivery.envelope.delivery_id;
            let lock = self
                .app
                .delivery_lock(delivery_id)
                .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
            let _guard = lock.lock().await;
            let Some(delivery) = self.app.store().outbox().get(delivery_id)? else {
                continue;
            };
            if delivery.next_retry_at_ms > now_ms {
                continue;
            }
            let envelope = delivery.envelope.clone();
            let receipt = match envelope.kind {
                PacketKindV1::FRIEND_REQUEST => self
                    .friend_control
                    .send(
                        endpoint,
                        destination.clone(),
                        &FriendControlBodyV2::Request(FriendRequestBodyV2 {
                            version: WireVersionV2::new(),
                            sender_manifest_governance_proof: local_manifest_proof.clone(),
                            packet: envelope.clone(),
                        }),
                    )
                    .await
                    .ok(),
                PacketKindV1::FRIEND_DECISION => self
                    .friend_control
                    .send(
                        endpoint,
                        destination.clone(),
                        &FriendControlBodyV2::Decision(FriendDecisionBodyV2 {
                            version: WireVersionV2::new(),
                            sender_manifest_governance_proof: local_manifest_proof.clone(),
                            packet: envelope.clone(),
                        }),
                    )
                    .await
                    .ok(),
                PacketKindV1::GENERIC => self
                    .friend_packet
                    .send(
                        endpoint,
                        destination.clone(),
                        &FriendPacketBodyV2 {
                            version: WireVersionV2::new(),
                            sender_manifest_governance_proof: local_manifest_proof.clone(),
                            packet: envelope.clone(),
                        },
                    )
                    .await
                    .ok(),
                _ => {
                    report.unsupported = report.unsupported.saturating_add(1);
                    continue;
                }
            };
            report.attempted = report.attempted.saturating_add(1);
            let delivered = receipt.is_some_and(|receipt| {
                self.app
                    .deliveries()
                    .apply_receipt_body(&receipt, now_ms)
                    .is_ok()
            });
            if delivered {
                report.delivered = report.delivered.saturating_add(1);
            } else {
                if let Some(mailbox) = mailbox {
                    match self
                        .maintain_mailbox_copy(endpoint, mailbox, &delivery, now_ms)
                        .await
                    {
                        Ok(MailboxMaintenance::NotDue) => {}
                        Ok(MailboxMaintenance::Acknowledged) => {
                            report.mailbox_acknowledged =
                                report.mailbox_acknowledged.saturating_add(1);
                        }
                        Ok(MailboxMaintenance::Failed) => {
                            report.mailbox_failed = report.mailbox_failed.saturating_add(1);
                        }
                        Err(DeliveryRetryError::Outbox(error)) => return Err(error.into()),
                        Err(_) => report.mailbox_failed = report.mailbox_failed.saturating_add(1),
                    }
                }
                self.app.deliveries().record_retry(
                    envelope.delivery_id,
                    now_ms,
                    self.policy.next_retry_at(now_ms, delivery.attempt_count),
                )?;
                report.deferred = report.deferred.saturating_add(1);
            }
        }
        Ok(report)
    }

    async fn maintain_mailbox_copy(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxTarget,
        delivery: &hub_store::OutboxDelivery,
        now_ms: u64,
    ) -> Result<MailboxMaintenance, DeliveryRetryError> {
        target.validate_current(self.app)?;
        let envelope = &delivery.envelope;
        if endpoint.id().as_bytes() != target.sender_endpoint_id.as_bytes()
            || envelope.from_account != target.local_account
            || envelope.to_account != target.peer_account
            || envelope.from_device != target.sender.device_id()
            || envelope.from_device_generation != target.sender.generation()
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let capability_id = derive_friend_submission_capability_id(target.submission_secret);
        let matching_copy = delivery.mailbox_copy.filter(|copy| {
            copy.delivery_revision == envelope.delivery_revision
                && copy.mailbox_endpoint_id.as_bytes() == target.destination.id.as_bytes()
                && copy.mailbox_inbox_id == target.inbox_id
                && copy.submission_capability_id == capability_id
        });
        let renewable_copy =
            matching_copy.filter(|copy| copy.requested_copy_expires_at_ms > now_ms);
        if matching_copy.is_some_and(|copy| {
            copy.acknowledged_at_ms
                .saturating_add(MAILBOX_MAINTENANCE_INTERVAL_MS)
                > now_ms
        }) {
            return Ok(MailboxMaintenance::NotDue);
        }
        let requested_copy_expires_at_ms = now_ms
            .checked_add(DEFAULT_MAILBOX_COPY_TTL_MS)
            .map(|expiry| expiry.min(envelope.expires_at_ms.unwrap_or(u64::MAX)))
            .filter(|expiry| *expiry > now_ms)
            .ok_or(DeliveryRetryError::PacketExpired)?;
        let acknowledged = if renewable_copy.is_some() {
            let refreshed = self
                .refresh_mailbox(
                    endpoint,
                    target,
                    envelope,
                    now_ms,
                    requested_copy_expires_at_ms,
                )
                .await;
            let resubmitted = self
                .submit_mailbox(endpoint, target, envelope, requested_copy_expires_at_ms)
                .await;
            refreshed || resubmitted
        } else {
            self.submit_mailbox(endpoint, target, envelope, requested_copy_expires_at_ms)
                .await
        };
        if !acknowledged {
            return Ok(MailboxMaintenance::Failed);
        }
        target.validate_current(self.app)?;
        self.app.deliveries().record_mailbox_acknowledgement(
            envelope.delivery_id,
            hub_store::OutboxMailboxCopyState {
                delivery_revision: envelope.delivery_revision,
                mailbox_endpoint_id: IrohEndpointId::from_bytes(*target.destination.id.as_bytes()),
                mailbox_inbox_id: target.inbox_id,
                submission_capability_id: capability_id,
                acknowledged_at_ms: now_ms,
                requested_copy_expires_at_ms,
            },
        )?;
        Ok(MailboxMaintenance::Acknowledged)
    }

    async fn submit_mailbox(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxTarget,
        envelope: &hub_core::packet::PacketEnvelopeV1,
        requested_copy_expires_at_ms: u64,
    ) -> bool {
        let mut request_id = [0_u8; 16];
        request_id.copy_from_slice(&envelope.packet_id.as_bytes()[..16]);
        let item_id = mailbox_packet_item_id(envelope.packet_id);
        let request = MailboxSubmitRequestV1 {
            version: WireVersionV1::new(),
            friend_submission_secret: target.submission_secret,
            target_inbox_id: target.inbox_id,
            item_kind: MailboxItemKindV1::PACKET,
            item_id,
            sender_manifest_proof: target.sender_manifest_proof.clone(),
            requested_copy_expires_at_ms,
        };
        self.mailbox
            .submit(
                endpoint,
                target.destination.clone(),
                MailboxRequestId::from_bytes(request_id),
                &request,
                &MailboxItemFrameV1::Packet(envelope.clone()),
            )
            .await
            .is_ok_and(|response| response.outcome == MailboxOutcomeV1::ACCEPTED)
    }

    async fn refresh_mailbox(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxTarget,
        envelope: &hub_core::packet::PacketEnvelopeV1,
        now_ms: u64,
        requested_copy_expires_at_ms: u64,
    ) -> bool {
        if endpoint.id().as_bytes() != target.sender_endpoint_id.as_bytes() {
            return false;
        }
        let intent = MailboxRefreshIntentV1 {
            version: WireVersionV1::new(),
            target_inbox_id: target.inbox_id,
            item_kind: MailboxItemKindV1::PACKET,
            item_id: mailbox_packet_item_id(envelope.packet_id),
            delivery_id: Some(envelope.delivery_id),
            delivery_revision: Some(envelope.delivery_revision),
            requested_copy_expires_at_ms,
        };
        let Ok(payload) = encode_canonical_body(&intent) else {
            return false;
        };
        let Some(expires_at_ms) = now_ms.checked_add(ALLOWED_CLOCK_SKEW_MS) else {
            return false;
        };
        let mut request_transcript = Vec::with_capacity(48);
        request_transcript.extend_from_slice(envelope.packet_id.as_bytes());
        request_transcript.extend_from_slice(&requested_copy_expires_at_ms.to_be_bytes());
        request_transcript.extend_from_slice(b"refresh");
        let request_hash = derive_mailbox_payload_hash(&request_transcript);
        let mut request_id = [0_u8; 16];
        request_id.copy_from_slice(&request_hash.as_bytes()[..16]);
        let Ok(command) =
            target
                .sender
                .sign_mailbox_device_command(MailboxDeviceCommandUnsignedV1 {
                    version: WireVersionV1::new(),
                    operation: MailboxOperationV1::REFRESH,
                    request_id: MailboxRequestId::from_bytes(request_id),
                    account_id: envelope.from_account,
                    device_id: target.sender.device_id(),
                    device_generation: target.sender.generation(),
                    manifest_id: target.sender_manifest_id,
                    client_endpoint_id: target.sender_endpoint_id,
                    mailbox_inbox_id: target.sender_mailbox_inbox_id,
                    issued_at_ms: now_ms,
                    expires_at_ms,
                    payload_hash: derive_mailbox_payload_hash(&payload),
                })
        else {
            return false;
        };
        let Ok(request) =
            MailboxAuthorizedRequestV1::new(command, target.sender_manifest_proof.clone(), &intent)
        else {
            return false;
        };
        self.mailbox
            .refresh(endpoint, target.destination.clone(), &request)
            .await
            .is_ok_and(|response| response.outcome == MailboxOutcomeV1::ACCEPTED)
    }

    async fn delete_mailbox_copy(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxDeleteTarget,
        envelope: &hub_core::packet::PacketEnvelopeV1,
        copy: hub_store::OutboxMailboxCopyState,
        now_ms: u64,
    ) -> bool {
        if endpoint.id().as_bytes() != target.sender_endpoint_id.as_bytes()
            || target.validate_current(self.app).is_err()
            || envelope.from_account != target.local_account
            || envelope.to_account != target.peer_account
            || envelope.from_device != target.sender.device_id()
            || envelope.from_device_generation != target.sender.generation()
            || copy.delivery_revision != envelope.delivery_revision
            || copy.mailbox_endpoint_id.as_bytes() != target.destination.id.as_bytes()
        {
            return false;
        }
        let intent = MailboxDeleteIntentV1 {
            version: WireVersionV1::new(),
            target_inbox_id: copy.mailbox_inbox_id,
            item_kind: MailboxItemKindV1::PACKET,
            item_id: mailbox_packet_item_id(envelope.packet_id),
        };
        let Ok(payload) = encode_canonical_body(&intent) else {
            return false;
        };
        let Some(expires_at_ms) = now_ms.checked_add(ALLOWED_CLOCK_SKEW_MS) else {
            return false;
        };
        let mut request_transcript = Vec::with_capacity(38);
        request_transcript.extend_from_slice(envelope.packet_id.as_bytes());
        request_transcript.extend_from_slice(b"delete");
        let request_hash = derive_mailbox_payload_hash(&request_transcript);
        let mut request_id = [0_u8; 16];
        request_id.copy_from_slice(&request_hash.as_bytes()[..16]);
        let Ok(command) =
            target
                .sender
                .sign_mailbox_device_command(MailboxDeviceCommandUnsignedV1 {
                    version: WireVersionV1::new(),
                    operation: MailboxOperationV1::DELETE,
                    request_id: MailboxRequestId::from_bytes(request_id),
                    account_id: envelope.from_account,
                    device_id: target.sender.device_id(),
                    device_generation: target.sender.generation(),
                    manifest_id: target.sender_manifest_id,
                    client_endpoint_id: target.sender_endpoint_id,
                    mailbox_inbox_id: target.sender_mailbox_inbox_id,
                    issued_at_ms: now_ms,
                    expires_at_ms,
                    payload_hash: derive_mailbox_payload_hash(&payload),
                })
        else {
            return false;
        };
        let Ok(request) =
            MailboxAuthorizedRequestV1::new(command, target.sender_manifest_proof.clone(), &intent)
        else {
            return false;
        };
        self.mailbox
            .delete(endpoint, target.destination.clone(), &request)
            .await
            .is_ok_and(|response| response.outcome == MailboxOutcomeV1::ACCEPTED)
    }
}

impl DeliveryMailboxTarget {
    pub fn new(
        app: &HubApp,
        local_account: AccountId,
        peer_account: AccountId,
        destination: IrohEndpointAddr,
        sender: Arc<DeviceKeyBundle>,
        sender_manifest_proof: ManifestProofBytesV1,
    ) -> Result<Self, DeliveryRetryError> {
        if local_account == peer_account {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let local = crate::friend_ingress::validate_manifest_proof(&sender_manifest_proof)
            .map_err(|error| DeliveryRetryError::ManifestProof(Box::new(error)))?;
        if local.manifest.id_body.account_id != local_account
            || app.store().governance().frontier(local_account)?
                != local.governance.reduction().governance_heads
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let entry = local
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == sender.device_id()
                    && entry.device_generation == sender.generation()
            })
            .ok_or(DeliveryRetryError::InvalidMailboxTarget)?;
        if entry.signing_public_key != sender.signing_key().public_key()
            || entry.encryption_public_key != sender.encryption_key().public_key()
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let current = app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        let mut matching = current.cards().iter().filter(|card| {
            card.unsigned.mailbox_service_endpoint_id.as_bytes() == destination.id.as_bytes()
        });
        let card = matching
            .next()
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        if matching.any(|other| {
            other.unsigned.mailbox_inbox_id != card.unsigned.mailbox_inbox_id
                || other.unsigned.friend_submission_secret != card.unsigned.friend_submission_secret
        }) {
            return Err(DeliveryRetryError::MailboxRouteStale);
        }
        Ok(Self {
            destination,
            local_account,
            peer_account,
            inbox_id: card.unsigned.mailbox_inbox_id,
            submission_secret: card.unsigned.friend_submission_secret,
            sender,
            sender_manifest_id: local.manifest.manifest_id,
            sender_mailbox_inbox_id: local.manifest.id_body.mailbox_inbox_id,
            sender_endpoint_id: entry.transport_binding.unsigned.iroh_endpoint_id,
            sender_manifest_proof,
        })
    }

    fn validate_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        self.validate_sender_current(app)?;
        let current = app
            .store()
            .hub_cards()
            .current(self.peer_account)?
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        if !current.cards().iter().any(|card| {
            card.unsigned.mailbox_service_endpoint_id.as_bytes() == self.destination.id.as_bytes()
                && card.unsigned.mailbox_inbox_id == self.inbox_id
                && card.unsigned.friend_submission_secret == self.submission_secret
        }) {
            return Err(DeliveryRetryError::MailboxRouteStale);
        }
        Ok(())
    }

    fn validate_sender_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        let local = crate::friend_ingress::validate_manifest_proof(&self.sender_manifest_proof)
            .map_err(|error| DeliveryRetryError::ManifestProof(Box::new(error)))?;
        let sender_is_current = local.manifest.id_body.account_id == self.local_account
            && local.manifest.manifest_id == self.sender_manifest_id
            && app.store().governance().frontier(self.local_account)?
                == local.governance.reduction().governance_heads
            && local
                .manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == self.sender.device_id()
                        && entry.device_generation == self.sender.generation()
                        && entry.signing_public_key == self.sender.signing_key().public_key()
                        && entry.encryption_public_key == self.sender.encryption_key().public_key()
                        && entry.transport_binding.unsigned.iroh_endpoint_id
                            == self.sender_endpoint_id
                });
        if !sender_is_current {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        Ok(())
    }
}

impl DeliveryMailboxDeleteTarget {
    pub fn new(
        app: &HubApp,
        local_account: AccountId,
        peer_account: AccountId,
        destination: IrohEndpointAddr,
        sender: Arc<DeviceKeyBundle>,
        sender_manifest_proof: ManifestProofBytesV1,
    ) -> Result<Self, DeliveryRetryError> {
        if local_account == peer_account {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let local = crate::friend_ingress::validate_manifest_proof(&sender_manifest_proof)
            .map_err(|error| DeliveryRetryError::ManifestProof(Box::new(error)))?;
        if local.manifest.id_body.account_id != local_account
            || app.store().governance().frontier(local_account)?
                != local.governance.reduction().governance_heads
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let entry = local
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == sender.device_id()
                    && entry.device_generation == sender.generation()
            })
            .ok_or(DeliveryRetryError::InvalidMailboxTarget)?;
        if entry.signing_public_key != sender.signing_key().public_key()
            || entry.encryption_public_key != sender.encryption_key().public_key()
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        Ok(Self {
            destination,
            local_account,
            peer_account,
            sender,
            sender_manifest_id: local.manifest.manifest_id,
            sender_mailbox_inbox_id: local.manifest.id_body.mailbox_inbox_id,
            sender_endpoint_id: entry.transport_binding.unsigned.iroh_endpoint_id,
            sender_manifest_proof,
        })
    }

    fn validate_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        let local = crate::friend_ingress::validate_manifest_proof(&self.sender_manifest_proof)
            .map_err(|error| DeliveryRetryError::ManifestProof(Box::new(error)))?;
        let sender_is_current = local.manifest.id_body.account_id == self.local_account
            && local.manifest.manifest_id == self.sender_manifest_id
            && app.store().governance().frontier(self.local_account)?
                == local.governance.reduction().governance_heads
            && local
                .manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == self.sender.device_id()
                        && entry.device_generation == self.sender.generation()
                        && entry.signing_public_key == self.sender.signing_key().public_key()
                        && entry.encryption_public_key == self.sender.encryption_key().public_key()
                        && entry.transport_binding.unsigned.iroh_endpoint_id
                            == self.sender_endpoint_id
                });
        if sender_is_current {
            Ok(())
        } else {
            Err(DeliveryRetryError::InvalidMailboxTarget)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MailboxMaintenance {
    NotDue,
    Acknowledged,
    Failed,
}

#[derive(Debug, thiserror::Error)]
pub enum DeliveryRetryError {
    #[error(transparent)]
    Outbox(#[from] hub_store::OutboxStoreError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    Governance(#[from] hub_store::GovernanceStoreError),
    #[error("delivery retry manifest proof is invalid: {0}")]
    ManifestProof(Box<crate::FriendIngressError>),
    #[error("delivery retry mailbox target is invalid")]
    InvalidMailboxTarget,
    #[error("delivery retry coordination state is unavailable")]
    CoordinationUnavailable,
    #[error("delivery retry mailbox route is stale")]
    MailboxRouteStale,
    #[error("delivery retry packet has no renewable mailbox lifetime")]
    PacketExpired,
    #[error("retry policy requires a positive base delay bounded by its maximum")]
    InvalidPolicy,
}

#[cfg(test)]
mod tests {
    use super::RetryPolicy;

    #[test]
    fn retry_policy_is_exponential_and_bounded() {
        let policy = RetryPolicy::new(10, 50).unwrap();
        assert_eq!(policy.next_retry_at(100, 0), 110);
        assert_eq!(policy.next_retry_at(100, 1), 120);
        assert_eq!(policy.next_retry_at(100, 2), 140);
        assert_eq!(policy.next_retry_at(100, 3), 150);
        assert_eq!(policy.next_retry_at(u64::MAX - 5, 0), u64::MAX);
    }
}
