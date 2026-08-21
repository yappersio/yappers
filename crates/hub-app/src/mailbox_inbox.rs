use std::sync::Arc;

use hub_core::{
    codec::{CanonicalBody, encode_canonical_body},
    friend::{FriendDecisionBody, FriendPacketBody, FriendRequestBody},
    ids::{AccountId, IrohEndpointId, MailboxRequestId, ManifestId},
    limits::{ALLOWED_CLOCK_SKEW_MS, DEFAULT_MAILBOX_COPY_TTL_MS},
    mailbox::{
        MAX_MAILBOX_FETCH_ITEMS, MAX_MAILBOX_LEASE_MS, MailboxAuthorizedRequest,
        MailboxDeviceCommandUnsigned, MailboxFetchIntent, MailboxItemAuthority,
        MailboxLeaseAckIntent, MailboxLeaseItemIds, MailboxSubmitRequest,
        derive_mailbox_payload_hash, derive_mailbox_receipt_item_id,
    },
    manifest::ManifestProofBytes,
    sender_authority::ArtifactKind,
    wire::{MailboxItemKind, MailboxOperation, MailboxOutcome, PacketKind, WireVersion},
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    FriendControlBody, IrohEndpoint, IrohEndpointAddr, MailboxClient, MailboxItemFrame,
    UnverifiedMailboxFetchFrame, endpoint_addr_from_hints,
};

use crate::{
    FriendPacketIngress, FriendPacketIngressError, FriendRequestIngress, HubApp,
    friend_ingress::validate_manifest_proof,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxPollRequestIds {
    pub fetch: MailboxRequestId,
    pub lease_ack: MailboxRequestId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MailboxPollReport {
    pub destinations_attempted: u8,
    pub destinations_succeeded: u8,
    pub destinations_failed: u8,
    pub fetched: u16,
    pub packets_admitted: u16,
    pub receipts_applied: u16,
    pub obsolete_receipt_leases_acknowledged: u16,
    pub receipt_returns_acknowledged: u16,
    pub receipt_returns_failed: u16,
    pub rejected: u16,
    pub lease_items_acknowledged: u16,
}

pub(crate) struct MailboxPollAttempt {
    pub report: MailboxPollReport,
    pub error: Option<MailboxInboxError>,
}

impl MailboxPollAttempt {
    fn succeeded(report: MailboxPollReport) -> Self {
        Self {
            report,
            error: None,
        }
    }

    fn failed(report: MailboxPollReport, error: MailboxInboxError) -> Self {
        Self {
            report,
            error: Some(error),
        }
    }

    fn into_result(self) -> Result<MailboxPollReport, MailboxInboxError> {
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.report),
        }
    }
}

pub struct MailboxInbox {
    app: Arc<HubApp>,
    recipient: Arc<DeviceKeyBundle>,
    account_id: AccountId,
    manifest_id: ManifestId,
    endpoint_id: IrohEndpointId,
    mailbox: MailboxClient,
    friend_control: FriendRequestIngress,
    friend_packet: FriendPacketIngress,
}

impl std::fmt::Debug for MailboxInbox {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MailboxInbox")
            .field("account_id", &self.account_id)
            .field("manifest_id", &self.manifest_id)
            .field("endpoint_id", &self.endpoint_id)
            .finish_non_exhaustive()
    }
}

impl MailboxInbox {
    pub fn new(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof: ManifestProofBytes,
    ) -> Result<Self, MailboxInboxError> {
        let validated = validate_manifest_proof(&recipient_proof)
            .map_err(|error| MailboxInboxError::ManifestProof(Box::new(error)))?;
        let authority = crate::CurrentManifestAuthority::from_manifest_and_operations(
            validated.manifest,
            validated.proof.governance_operations.into_inner(),
        )?;
        Self::new_with_authority(app, recipient, authority)
    }

    pub fn new_with_authority(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_authority: crate::CurrentManifestAuthority,
    ) -> Result<Self, MailboxInboxError> {
        let account_id = recipient_authority.manifest().id_body.account_id;
        if app.current_manifest_authority(account_id)? != recipient_authority {
            return Err(MailboxInboxError::LocalAuthorityStale);
        }
        let manifest = recipient_authority.manifest();
        let entry = manifest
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
        let endpoint_id = entry.iroh_endpoint_id;
        let manifest_id = manifest.manifest_id;
        let friend_control = FriendRequestIngress::new_with_authority(
            Arc::clone(&app),
            Arc::clone(&recipient),
            recipient_authority.clone(),
        )
        .map_err(|error| MailboxInboxError::FriendIngress(Box::new(error)))?;
        let friend_packet = FriendPacketIngress::new_with_authority(
            Arc::clone(&app),
            Arc::clone(&recipient),
            recipient_authority,
        )
        .map_err(|error| MailboxInboxError::FriendPacketIngress(Box::new(error)))?;
        Ok(Self {
            app,
            recipient,
            account_id,
            manifest_id,
            endpoint_id,
            mailbox: MailboxClient::new(),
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
        self.poll_attempt(endpoint, destination, request_ids, now_ms, max_items)
            .await
            .into_result()
    }

    pub(crate) async fn poll_attempt(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_ids: MailboxPollRequestIds,
        now_ms: u64,
        max_items: u16,
    ) -> MailboxPollAttempt {
        let empty = MailboxPollReport::default();
        if max_items == 0 || usize::from(max_items) > MAX_MAILBOX_FETCH_ITEMS {
            return MailboxPollAttempt::failed(empty, MailboxInboxError::InvalidFetchLimit);
        }
        if let Err(error) = self.validate_current(endpoint) {
            return MailboxPollAttempt::failed(empty, error);
        }
        let fetch_intent = MailboxFetchIntent {
            version: WireVersion::new(),
            max_items,
            lease_duration_ms: MAX_MAILBOX_LEASE_MS,
        };
        let fetch = match self.authorized_request(
            MailboxOperation::FETCH,
            request_ids.fetch,
            now_ms,
            &fetch_intent,
        ) {
            Ok(fetch) => fetch,
            Err(error) => return MailboxPollAttempt::failed(empty, error),
        };
        let batch = match self
            .mailbox
            .fetch(endpoint, destination.clone(), &fetch)
            .await
        {
            Ok(batch) => batch,
            Err(error) => return MailboxPollAttempt::failed(empty, error.into()),
        };
        let mut report = MailboxPollReport {
            fetched: batch.complete.item_count,
            ..MailboxPollReport::default()
        };
        if batch.complete.outcome != MailboxOutcome::ACCEPTED || batch.items.is_empty() {
            return MailboxPollAttempt::succeeded(report);
        }

        let mut acknowledged = Vec::new();
        let mut obsolete_receipts = 0_u16;
        for frame in batch.items.as_slice() {
            if let Err(error) = self.validate_current(endpoint) {
                return MailboxPollAttempt::failed(report, error);
            }
            if frame.header.lease_expires_at_ms <= now_ms {
                report.rejected = report.rejected.saturating_add(1);
                continue;
            }
            match self.process_item(endpoint, frame, now_ms).await {
                Ok(outcome) => {
                    let terminal_obsolete = record_item_outcome(
                        &mut report,
                        &mut acknowledged,
                        frame.header.item_id,
                        outcome,
                    );
                    if terminal_obsolete {
                        obsolete_receipts = obsolete_receipts.saturating_add(1);
                    }
                }
                Err(_) => report.rejected = report.rejected.saturating_add(1),
            }
        }
        if acknowledged.is_empty() {
            return MailboxPollAttempt::succeeded(report);
        }
        acknowledged.sort_unstable();
        let Some(lease_id) = batch.complete.lease_id else {
            return MailboxPollAttempt::failed(report, MailboxInboxError::InvalidFetchResult);
        };
        let ack_intent = MailboxLeaseAckIntent {
            version: WireVersion::new(),
            lease_id,
            item_ids: match MailboxLeaseItemIds::new(acknowledged.clone()) {
                Ok(item_ids) => item_ids,
                Err(error) => return MailboxPollAttempt::failed(report, error.into()),
            },
        };
        if let Err(error) = self.validate_current(endpoint) {
            return MailboxPollAttempt::failed(report, error);
        }
        let ack = match self.authorized_request(
            MailboxOperation::LEASE_ACK,
            request_ids.lease_ack,
            now_ms,
            &ack_intent,
        ) {
            Ok(ack) => ack,
            Err(error) => return MailboxPollAttempt::failed(report, error),
        };
        let outcome = match self.mailbox.lease_ack(endpoint, destination, &ack).await {
            Ok(outcome) => outcome,
            Err(error) => return MailboxPollAttempt::failed(report, error.into()),
        };
        if outcome.outcome == MailboxOutcome::ACCEPTED {
            report.lease_items_acknowledged = u16::try_from(acknowledged.len()).unwrap_or(u16::MAX);
            report.obsolete_receipt_leases_acknowledged = obsolete_receipts;
        }
        MailboxPollAttempt::succeeded(report)
    }

    async fn process_item(
        &self,
        endpoint: &IrohEndpoint,
        frame: &UnverifiedMailboxFetchFrame,
        now_ms: u64,
    ) -> Result<ItemOutcome, MailboxInboxError> {
        match &frame.item {
            MailboxItemFrame::Packet(packet) => {
                let receipt = match packet.kind {
                    PacketKind::FRIEND_REQUEST => self
                        .friend_control
                        .receive_from_mailbox_with_finalized_authority(
                            FriendControlBody::Request(FriendRequestBody {
                                version: WireVersion::new(),
                                authority: frame.header.authority.carrier.clone(),
                                packet: packet.clone(),
                            }),
                            &frame.authority,
                        )
                        .map_err(|error| MailboxInboxError::FriendIngress(Box::new(error)))?,
                    PacketKind::FRIEND_DECISION => self
                        .friend_control
                        .receive_from_mailbox_with_finalized_authority(
                            FriendControlBody::Decision(FriendDecisionBody {
                                version: WireVersion::new(),
                                authority: frame.header.authority.carrier.clone(),
                                packet: packet.clone(),
                            }),
                            &frame.authority,
                        )
                        .map_err(|error| MailboxInboxError::FriendIngress(Box::new(error)))?,
                    PacketKind::GENERIC => self
                        .friend_packet
                        .receive_from_mailbox_with_finalized_authority(
                            FriendPacketBody {
                                version: WireVersion::new(),
                                authority: frame.header.authority.carrier.clone(),
                                packet: packet.clone(),
                            },
                            &frame.authority,
                        )
                        .map_err(|error| MailboxInboxError::FriendPacketIngress(Box::new(error)))?,
                    _ => return Err(MailboxInboxError::UnsupportedPacketKind),
                };
                let receipt_return = self.submit_receipt(endpoint, &receipt, now_ms).await;
                Ok(ItemOutcome::Packet { receipt_return })
            }
            MailboxItemFrame::Receipt(receipt) => {
                match self
                    .app
                    .deliveries()
                    .apply_mailbox_receipt_with_finalized_authority_with_outcome(
                        receipt,
                        &frame.header.authority.carrier,
                        &frame.authority,
                        now_ms,
                    ) {
                    Ok(hub_store::OutboxReceiptApplyOutcome::Applied { .. }) => {
                        Ok(ItemOutcome::Receipt(ReceiptOutcome::Applied))
                    }
                    Ok(hub_store::OutboxReceiptApplyOutcome::AlreadyDelivered { .. }) => {
                        Ok(ItemOutcome::Receipt(ReceiptOutcome::AlreadyDelivered))
                    }
                    Err(error) if is_terminal_obsolete_receipt(&error) => {
                        Ok(ItemOutcome::Receipt(ReceiptOutcome::TerminalObsolete))
                    }
                    Err(error) => Err(error.into()),
                }
            }
        }
    }

    async fn submit_receipt(
        &self,
        endpoint: &IrohEndpoint,
        receipt: &hub_net::PreparedFriendReceipt,
        now_ms: u64,
    ) -> Result<bool, MailboxInboxError> {
        let sender_account = receipt.body.receipt.unsigned.sender_account;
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
        let item_id = derive_mailbox_receipt_item_id(&receipt.body.receipt)?;
        let requested_copy_expires_at_ms = now_ms
            .checked_add(DEFAULT_MAILBOX_COPY_TTL_MS)
            .ok_or(MailboxInboxError::ClockOverflow)?;
        let request = MailboxSubmitRequest {
            version: WireVersion::new(),
            friend_submission_secret: card.unsigned.friend_submission_secret,
            target_inbox_id: card.unsigned.mailbox_inbox_id,
            item_kind: MailboxItemKind::RECEIPT,
            item_id,
            authority: MailboxItemAuthority {
                version: WireVersion::new(),
                kind: ArtifactKind::RECEIPT,
                carrier: receipt.body.authority.clone(),
            },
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
                &MailboxItemFrame::Receipt(receipt.body.receipt.clone()),
                &receipt.authority_plan,
            )
            .await?;
        Ok(response.outcome == MailboxOutcome::ACCEPTED)
    }

    fn authorized_request<T: CanonicalBody>(
        &self,
        operation: MailboxOperation,
        request_id: MailboxRequestId,
        now_ms: u64,
        intent: &T,
    ) -> Result<MailboxAuthorizedRequest, MailboxInboxError> {
        let payload = encode_canonical_body(intent)?;
        let expires_at_ms = now_ms
            .checked_add(ALLOWED_CLOCK_SKEW_MS)
            .ok_or(MailboxInboxError::ClockOverflow)?;
        let command = self
            .recipient
            .sign_mailbox_device_command(MailboxDeviceCommandUnsigned {
                version: WireVersion::new(),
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
        Ok(MailboxAuthorizedRequest::new_without_manifest_proof(
            command, intent,
        )?)
    }

    fn local_mailbox_inbox_id(&self) -> Result<hub_core::ids::MailboxInboxId, MailboxInboxError> {
        let authority = self.app.current_manifest_authority(self.account_id)?;
        Ok(authority.manifest().id_body.mailbox_inbox_id)
    }

    fn validate_current(&self, endpoint: &IrohEndpoint) -> Result<(), MailboxInboxError> {
        if endpoint.id().as_bytes() != self.endpoint_id.as_bytes() {
            return Err(MailboxInboxError::EndpointMismatch);
        }
        let authority = self.app.current_manifest_authority(self.account_id)?;
        let manifest = authority.manifest();
        if manifest.manifest_id != self.manifest_id
            || !manifest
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
                        && entry.iroh_endpoint_id == self.endpoint_id
                })
        {
            return Err(MailboxInboxError::LocalAuthorityStale);
        }
        Ok(())
    }
}

enum ItemOutcome {
    Packet {
        receipt_return: Result<bool, MailboxInboxError>,
    },
    Receipt(ReceiptOutcome),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReceiptOutcome {
    Applied,
    AlreadyDelivered,
    TerminalObsolete,
}

fn is_terminal_obsolete_receipt(error: &crate::ApplyReceiptError) -> bool {
    matches!(
        error,
        crate::ApplyReceiptError::Store(
            hub_store::OutboxStoreError::DeliveryNotFound | hub_store::OutboxStoreError::NotPending
        )
    )
}

fn record_item_outcome(
    report: &mut MailboxPollReport,
    acknowledged: &mut Vec<hub_core::ids::MailboxItemId>,
    item_id: hub_core::ids::MailboxItemId,
    outcome: ItemOutcome,
) -> bool {
    match outcome {
        ItemOutcome::Packet { receipt_return } => {
            report.packets_admitted = report.packets_admitted.saturating_add(1);
            match receipt_return {
                Ok(true) => {
                    report.receipt_returns_acknowledged =
                        report.receipt_returns_acknowledged.saturating_add(1);
                    acknowledged.push(item_id);
                }
                Ok(false) | Err(_) => {
                    report.receipt_returns_failed = report.receipt_returns_failed.saturating_add(1);
                }
            }
            false
        }
        ItemOutcome::Receipt(outcome) => {
            match outcome {
                ReceiptOutcome::Applied => {
                    report.receipts_applied = report.receipts_applied.saturating_add(1);
                }
                ReceiptOutcome::AlreadyDelivered | ReceiptOutcome::TerminalObsolete => {}
            }
            acknowledged.push(item_id);
            outcome == ReceiptOutcome::TerminalObsolete
        }
    }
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
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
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

#[cfg(test)]
mod tests {
    use super::{
        ItemOutcome, MailboxInboxError, MailboxPollReport, ReceiptOutcome,
        is_terminal_obsolete_receipt, record_item_outcome,
    };
    use hub_core::ids::MailboxItemId;
    use hub_store::OutboxStoreError;

    #[test]
    fn admitted_packet_survives_receipt_return_failure_without_lease_ack() {
        let mut report = MailboxPollReport::default();
        let mut acknowledged = Vec::new();
        record_item_outcome(
            &mut report,
            &mut acknowledged,
            MailboxItemId::from_bytes([7; 32]),
            ItemOutcome::Packet {
                receipt_return: Err(MailboxInboxError::ReceiptRouteUnavailable),
            },
        );
        assert_eq!(report.packets_admitted, 1);
        assert_eq!(report.receipt_returns_failed, 1);
        assert_eq!(report.receipt_returns_acknowledged, 0);
        assert!(acknowledged.is_empty());
    }

    #[test]
    fn only_missing_or_terminal_receipt_store_errors_are_obsolete() {
        // Cancelled and expired deliveries both return NotPending.
        assert!(is_terminal_obsolete_receipt(
            &crate::ApplyReceiptError::Store(OutboxStoreError::DeliveryNotFound,)
        ));
        assert!(is_terminal_obsolete_receipt(
            &crate::ApplyReceiptError::Store(OutboxStoreError::NotPending,)
        ));
        assert!(!is_terminal_obsolete_receipt(
            &crate::ApplyReceiptError::Store(OutboxStoreError::MailboxCopyMismatch,)
        ));
        assert!(!is_terminal_obsolete_receipt(
            &crate::ApplyReceiptError::Store(OutboxStoreError::ReceiptMismatch,)
        ));
        assert!(!is_terminal_obsolete_receipt(
            &crate::ApplyReceiptError::Verification(hub_crypto::CryptoError::InvalidSignature,)
        ));
    }

    #[test]
    fn terminal_obsolete_receipt_is_acknowledged_without_applied_count() {
        let mut report = MailboxPollReport::default();
        let mut acknowledged = Vec::new();
        assert!(record_item_outcome(
            &mut report,
            &mut acknowledged,
            MailboxItemId::from_bytes([8; 32]),
            ItemOutcome::Receipt(ReceiptOutcome::TerminalObsolete),
        ));
        assert_eq!(report.receipts_applied, 0);
        assert_eq!(acknowledged, vec![MailboxItemId::from_bytes([8; 32])]);
    }

    #[test]
    fn replayed_receipt_is_acknowledged_without_applied_count() {
        let mut report = MailboxPollReport::default();
        let mut acknowledged = Vec::new();
        assert!(!record_item_outcome(
            &mut report,
            &mut acknowledged,
            MailboxItemId::from_bytes([9; 32]),
            ItemOutcome::Receipt(ReceiptOutcome::AlreadyDelivered),
        ));
        assert_eq!(report.receipts_applied, 0);
        assert_eq!(acknowledged, vec![MailboxItemId::from_bytes([9; 32])]);
    }
}
