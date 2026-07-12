use std::sync::Arc;

use hub_core::{
    codec::{CanonicalBodyV1, encode_canonical_body},
    friend_v2::{FriendDecisionBodyV2, FriendPacketBodyV2, FriendRequestBodyV2, ReceiptBodyV2},
    ids::{AccountId, IrohEndpointId, MailboxRequestId, ManifestId},
    limits::{ALLOWED_CLOCK_SKEW_MS, DEFAULT_MAILBOX_COPY_TTL_MS},
    mailbox::{
        MAX_MAILBOX_FETCH_ITEMS, MAX_MAILBOX_LEASE_MS, MailboxAuthorizedRequestV1,
        MailboxDeviceCommandUnsignedV1, MailboxFetchIntentV1, MailboxLeaseAckIntentV1,
        MailboxLeaseItemIdsV1, MailboxSubmitRequestV1, derive_mailbox_payload_hash,
        derive_mailbox_receipt_item_id,
    },
    manifest::ManifestProofBytesV1,
    wire::{
        MailboxItemKindV1, MailboxOperationV1, MailboxOutcomeV1, PacketKindV1, WireVersionV1,
        WireVersionV2,
    },
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    FriendControlBodyV2, IrohEndpoint, IrohEndpointAddr, MailboxClientV1, MailboxFetchFrameV1,
    MailboxItemFrameV1, endpoint_addr_from_hints,
};

use crate::{
    FriendPacketIngressError, FriendPacketIngressV2, FriendRequestIngressV2, HubApp,
    friend_ingress::validate_manifest_proof,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxPollRequestIds {
    pub fetch: MailboxRequestId,
    pub lease_ack: MailboxRequestId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MailboxPollReport {
    pub fetched: u16,
    pub packets_persisted: u16,
    pub receipts_applied: u16,
    pub receipt_returns_acknowledged: u16,
    pub rejected: u16,
    pub lease_items_acknowledged: u16,
}

pub struct MailboxInboxV1 {
    app: Arc<HubApp>,
    recipient: Arc<DeviceKeyBundle>,
    recipient_proof: ManifestProofBytesV1,
    account_id: AccountId,
    manifest_id: ManifestId,
    endpoint_id: IrohEndpointId,
    mailbox: MailboxClientV1,
    friend_control: FriendRequestIngressV2,
    friend_packet: FriendPacketIngressV2,
}

impl std::fmt::Debug for MailboxInboxV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MailboxInboxV1")
            .field("account_id", &self.account_id)
            .field("manifest_id", &self.manifest_id)
            .field("endpoint_id", &self.endpoint_id)
            .finish_non_exhaustive()
    }
}

impl MailboxInboxV1 {
    pub fn new(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof: ManifestProofBytesV1,
    ) -> Result<Self, MailboxInboxError> {
        let validated = validate_manifest_proof(&recipient_proof)
            .map_err(|error| MailboxInboxError::ManifestProof(Box::new(error)))?;
        let account_id = validated.manifest.id_body.account_id;
        if app.store().governance().frontier(account_id)?
            != validated.governance.reduction().governance_heads
        {
            return Err(MailboxInboxError::LocalAuthorityStale);
        }
        let entry = validated
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == recipient.device_id()
                    && entry.device_generation == recipient.generation()
            })
            .ok_or(MailboxInboxError::RecipientDeviceInactive)?;
        if entry.signing_public_key != recipient.signing_key().public_key()
            || entry.encryption_public_key != recipient.encryption_key().public_key()
        {
            return Err(MailboxInboxError::RecipientKeyMismatch);
        }
        let endpoint_id = entry.transport_binding.unsigned.iroh_endpoint_id;
        let manifest_id = validated.manifest.manifest_id;
        let friend_control = FriendRequestIngressV2::new(
            Arc::clone(&app),
            Arc::clone(&recipient),
            recipient_proof.clone(),
        )
        .map_err(|error| MailboxInboxError::FriendIngress(Box::new(error)))?;
        let friend_packet = FriendPacketIngressV2::new(
            Arc::clone(&app),
            Arc::clone(&recipient),
            recipient_proof.clone(),
        )
        .map_err(|error| MailboxInboxError::FriendPacketIngress(Box::new(error)))?;
        Ok(Self {
            app,
            recipient,
            recipient_proof,
            account_id,
            manifest_id,
            endpoint_id,
            mailbox: MailboxClientV1::new(),
            friend_control,
            friend_packet,
        })
    }

    pub async fn poll(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_ids: MailboxPollRequestIds,
        now_ms: u64,
        max_items: u16,
    ) -> Result<MailboxPollReport, MailboxInboxError> {
        if max_items == 0 || usize::from(max_items) > MAX_MAILBOX_FETCH_ITEMS {
            return Err(MailboxInboxError::InvalidFetchLimit);
        }
        self.validate_current(endpoint)?;
        let fetch_intent = MailboxFetchIntentV1 {
            version: WireVersionV1::new(),
            max_items,
            lease_duration_ms: MAX_MAILBOX_LEASE_MS,
        };
        let fetch = self.authorized_request(
            MailboxOperationV1::FETCH,
            request_ids.fetch,
            now_ms,
            &fetch_intent,
        )?;
        let batch = self
            .mailbox
            .fetch(endpoint, destination.clone(), &fetch)
            .await?;
        let mut report = MailboxPollReport {
            fetched: batch.complete.item_count,
            ..MailboxPollReport::default()
        };
        if batch.complete.outcome != MailboxOutcomeV1::ACCEPTED || batch.items.is_empty() {
            return Ok(report);
        }

        let mut acknowledged = Vec::new();
        for frame in batch.items.as_slice() {
            self.validate_current(endpoint)?;
            if frame.header.lease_expires_at_ms <= now_ms {
                report.rejected = report.rejected.saturating_add(1);
                continue;
            }
            match self.process_item(endpoint, frame, now_ms).await {
                Ok(ItemOutcome::Packet { receipt_returned }) => {
                    report.packets_persisted = report.packets_persisted.saturating_add(1);
                    if receipt_returned {
                        report.receipt_returns_acknowledged =
                            report.receipt_returns_acknowledged.saturating_add(1);
                        acknowledged.push(frame.header.item_id);
                    }
                }
                Ok(ItemOutcome::Receipt) => {
                    report.receipts_applied = report.receipts_applied.saturating_add(1);
                    acknowledged.push(frame.header.item_id);
                }
                Err(_) => report.rejected = report.rejected.saturating_add(1),
            }
        }
        if acknowledged.is_empty() {
            return Ok(report);
        }
        acknowledged.sort_unstable();
        let lease_id = batch
            .complete
            .lease_id
            .ok_or(MailboxInboxError::InvalidFetchResult)?;
        let ack_intent = MailboxLeaseAckIntentV1 {
            version: WireVersionV1::new(),
            lease_id,
            item_ids: MailboxLeaseItemIdsV1::new(acknowledged.clone())?,
        };
        self.validate_current(endpoint)?;
        let ack = self.authorized_request(
            MailboxOperationV1::LEASE_ACK,
            request_ids.lease_ack,
            now_ms,
            &ack_intent,
        )?;
        let outcome = self.mailbox.lease_ack(endpoint, destination, &ack).await?;
        if outcome.outcome == MailboxOutcomeV1::ACCEPTED {
            report.lease_items_acknowledged = u16::try_from(acknowledged.len()).unwrap_or(u16::MAX);
        }
        Ok(report)
    }

    async fn process_item(
        &self,
        endpoint: &IrohEndpoint,
        frame: &MailboxFetchFrameV1,
        now_ms: u64,
    ) -> Result<ItemOutcome, MailboxInboxError> {
        match &frame.item {
            MailboxItemFrameV1::Packet(packet) => {
                let receipt = match packet.kind {
                    PacketKindV1::FRIEND_REQUEST => self
                        .friend_control
                        .receive_from_mailbox(FriendControlBodyV2::Request(FriendRequestBodyV2 {
                            version: WireVersionV2::new(),
                            sender_manifest_governance_proof: frame.header.manifest_proof.clone(),
                            packet: packet.clone(),
                        }))
                        .map_err(|error| MailboxInboxError::FriendIngress(Box::new(error)))?,
                    PacketKindV1::FRIEND_DECISION => self
                        .friend_control
                        .receive_from_mailbox(FriendControlBodyV2::Decision(FriendDecisionBodyV2 {
                            version: WireVersionV2::new(),
                            sender_manifest_governance_proof: frame.header.manifest_proof.clone(),
                            packet: packet.clone(),
                        }))
                        .map_err(|error| MailboxInboxError::FriendIngress(Box::new(error)))?,
                    PacketKindV1::GENERIC => self
                        .friend_packet
                        .receive_from_mailbox(FriendPacketBodyV2 {
                            version: WireVersionV2::new(),
                            sender_manifest_governance_proof: frame.header.manifest_proof.clone(),
                            packet: packet.clone(),
                        })
                        .map_err(|error| MailboxInboxError::FriendPacketIngress(Box::new(error)))?,
                    _ => return Err(MailboxInboxError::UnsupportedPacketKind),
                };
                let receipt_returned = self.submit_receipt(endpoint, &receipt, now_ms).await?;
                Ok(ItemOutcome::Packet { receipt_returned })
            }
            MailboxItemFrameV1::Receipt(receipt) => {
                self.app.deliveries().apply_receipt_body(
                    &ReceiptBodyV2 {
                        version: WireVersionV2::new(),
                        receiver_manifest_governance_proof: frame.header.manifest_proof.clone(),
                        receipt: receipt.clone(),
                    },
                    now_ms,
                )?;
                Ok(ItemOutcome::Receipt)
            }
        }
    }

    async fn submit_receipt(
        &self,
        endpoint: &IrohEndpoint,
        receipt: &ReceiptBodyV2,
        now_ms: u64,
    ) -> Result<bool, MailboxInboxError> {
        let sender_account = receipt.receipt.unsigned.sender_account;
        let current = self
            .app
            .store()
            .hub_cards()
            .current(sender_account)?
            .ok_or(MailboxInboxError::ReceiptRouteUnavailable)?;
        let card = current
            .cards()
            .first()
            .ok_or(MailboxInboxError::ReceiptRouteUnavailable)?;
        let destination = endpoint_addr_from_hints(
            card.unsigned.mailbox_service_endpoint_id,
            &card.unsigned.mailbox_service_direct_addresses,
            &card.unsigned.mailbox_service_relay_urls,
        )?;
        let item_id = derive_mailbox_receipt_item_id(&receipt.receipt)?;
        let requested_copy_expires_at_ms = now_ms
            .checked_add(DEFAULT_MAILBOX_COPY_TTL_MS)
            .ok_or(MailboxInboxError::ClockOverflow)?;
        let request = MailboxSubmitRequestV1 {
            version: WireVersionV1::new(),
            friend_submission_secret: card.unsigned.friend_submission_secret,
            target_inbox_id: card.unsigned.mailbox_inbox_id,
            item_kind: MailboxItemKindV1::RECEIPT,
            item_id,
            sender_manifest_proof: self.recipient_proof.clone(),
            requested_copy_expires_at_ms,
        };
        let mut request_id = [0_u8; 16];
        request_id.copy_from_slice(&item_id.as_bytes()[..16]);
        let response = self
            .mailbox
            .submit(
                endpoint,
                destination,
                MailboxRequestId::from_bytes(request_id),
                &request,
                &MailboxItemFrameV1::Receipt(receipt.receipt.clone()),
            )
            .await?;
        Ok(response.outcome == MailboxOutcomeV1::ACCEPTED)
    }

    fn authorized_request<T: CanonicalBodyV1>(
        &self,
        operation: MailboxOperationV1,
        request_id: MailboxRequestId,
        now_ms: u64,
        intent: &T,
    ) -> Result<MailboxAuthorizedRequestV1, MailboxInboxError> {
        let payload = encode_canonical_body(intent)?;
        let expires_at_ms = now_ms
            .checked_add(ALLOWED_CLOCK_SKEW_MS)
            .ok_or(MailboxInboxError::ClockOverflow)?;
        let command =
            self.recipient
                .sign_mailbox_device_command(MailboxDeviceCommandUnsignedV1 {
                    version: WireVersionV1::new(),
                    operation,
                    request_id,
                    account_id: self.account_id,
                    device_id: self.recipient.device_id(),
                    device_generation: self.recipient.generation(),
                    manifest_id: self.manifest_id,
                    client_endpoint_id: self.endpoint_id,
                    mailbox_inbox_id: self.local_mailbox_inbox_id()?,
                    issued_at_ms: now_ms,
                    expires_at_ms,
                    payload_hash: derive_mailbox_payload_hash(&payload),
                })?;
        Ok(MailboxAuthorizedRequestV1::new(
            command,
            self.recipient_proof.clone(),
            intent,
        )?)
    }

    fn local_mailbox_inbox_id(&self) -> Result<hub_core::ids::MailboxInboxId, MailboxInboxError> {
        let validated = validate_manifest_proof(&self.recipient_proof)
            .map_err(|error| MailboxInboxError::ManifestProof(Box::new(error)))?;
        Ok(validated.manifest.id_body.mailbox_inbox_id)
    }

    fn validate_current(&self, endpoint: &IrohEndpoint) -> Result<(), MailboxInboxError> {
        if endpoint.id().as_bytes() != self.endpoint_id.as_bytes() {
            return Err(MailboxInboxError::EndpointMismatch);
        }
        let validated = validate_manifest_proof(&self.recipient_proof)
            .map_err(|error| MailboxInboxError::ManifestProof(Box::new(error)))?;
        if validated.manifest.manifest_id != self.manifest_id
            || self.app.store().governance().frontier(self.account_id)?
                != validated.governance.reduction().governance_heads
            || !validated
                .manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == self.recipient.device_id()
                        && entry.device_generation == self.recipient.generation()
                        && entry.signing_public_key == self.recipient.signing_key().public_key()
                        && entry.encryption_public_key
                            == self.recipient.encryption_key().public_key()
                        && entry.transport_binding.unsigned.iroh_endpoint_id == self.endpoint_id
                })
        {
            return Err(MailboxInboxError::LocalAuthorityStale);
        }
        Ok(())
    }
}

enum ItemOutcome {
    Packet { receipt_returned: bool },
    Receipt,
}

#[derive(Debug, thiserror::Error)]
pub enum MailboxInboxError {
    #[error("mailbox recipient manifest proof is invalid: {0}")]
    ManifestProof(Box<crate::FriendIngressError>),
    #[error("mailbox recipient device is inactive")]
    RecipientDeviceInactive,
    #[error("mailbox recipient keys do not match the manifest")]
    RecipientKeyMismatch,
    #[error("mailbox local authority is stale")]
    LocalAuthorityStale,
    #[error("mailbox endpoint does not match the recipient transport binding")]
    EndpointMismatch,
    #[error("mailbox fetch limit is outside 1..=16")]
    InvalidFetchLimit,
    #[error("mailbox fetch result is inconsistent")]
    InvalidFetchResult,
    #[error("mailbox packet kind is unsupported")]
    UnsupportedPacketKind,
    #[error("sender mailbox route is unavailable for receipt return")]
    ReceiptRouteUnavailable,
    #[error("mailbox clock arithmetic overflow")]
    ClockOverflow,
    #[error(transparent)]
    Governance(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    FriendIngress(Box<crate::FriendIngressError>),
    #[error(transparent)]
    FriendPacketIngress(Box<FriendPacketIngressError>),
    #[error(transparent)]
    Receipt(#[from] crate::ApplyReceiptError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Mailbox(#[from] hub_core::mailbox::MailboxError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Network(#[from] hub_net::MailboxClientError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
}
