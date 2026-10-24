use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
};

use hub_core::{
    codec::{CanonicalBody, encode_canonical_body},
    friend::{FriendDecisionBody, FriendPacketBody, FriendRequestBody, ReceiptBody},
    ids::{AccountId, IrohEndpointId, MailboxRequestId, ManifestId, PacketId},
    limits::{ALLOWED_CLOCK_SKEW_MS, DEFAULT_MAILBOX_COPY_TTL_MS},
    mailbox::{
        MAX_MAILBOX_FETCH_ITEMS, MAX_MAILBOX_LEASE_MS, MailboxAuthorizedRequest,
        MailboxDeviceCommandUnsigned, MailboxFetchIntent, MailboxItemAuthority,
        MailboxLeaseAckIntent, MailboxLeaseItemIds, MailboxSubmitRequest, MailboxSubmitRequestExt,
        derive_mailbox_payload_hash, derive_mailbox_receipt_item_id,
    },
    manifest::ManifestProofBytes,
    push::PushWakeClass,
    sender_authority::ArtifactKind,
    wire::{MailboxItemKind, MailboxOperation, MailboxOutcome, PacketKind, WireVersion},
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    FriendControlBody, IrohEndpoint, IrohEndpointAddr, MailboxClient, MailboxItemFrame,
    UnverifiedMailboxFetchFrame, endpoint_addr_from_hints,
};
mod terminal;

use terminal::{
    ItemOutcome, MailboxFailureDisposition, MailboxItemResult, ReceiptOutcome, ReceiptPersistence,
    classify_apply_receipt_error, classify_mailbox_ingress_error, classify_sibling_copy_error,
    is_terminal_obsolete_receipt, mailbox_terminal_fingerprint, record_item_result,
};
#[cfg(test)]
use terminal::{
    classify_artifact_evaluation_error, classify_friend_packet_ingress_error,
    classify_inbox_store_error, derive_mailbox_terminal_fingerprint,
};

use crate::{
    FriendPacketIngress, FriendPacketIngressError, FriendRequestIngress, HubApp, RetryPolicy,
    friend_ingress::validate_manifest_proof,
};

const RECEIPT_RETURN_ATTEMPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(75);
/// D1-04: the packets [`MailboxInbox::receipt_overflow`] remembers, one global obligation
/// table's worth.
const MAX_RECEIPT_OVERFLOW: usize = hub_store::MAX_MAILBOX_RECEIPT_OBLIGATIONS;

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
    /// Own-account copies of a sibling's DM change (P-SIBLING-MAILBOX-CARRIER) whose admission
    /// changed this device's archive.
    pub sibling_copies_admitted: u16,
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
    /// D1-04: admitted mailbox packets whose receipt found the obligation table full (for its
    /// sender or in all), oldest first. Their lease is acknowledged all the same, so the mailbox
    /// never offers them again; each receipt return round moves them into the table as it has
    /// room ([`Self::refill_receipt_obligations`]), and their receipts go back like any other.
    /// Memory only: after a restart such a receipt waits for the sender's own retry again.
    receipt_overflow: Mutex<VecDeque<PacketId>>,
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
            receipt_overflow: Mutex::new(VecDeque::new()),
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

    /// One fetch from `destination`, and the acknowledgement of what it
    /// settled.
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
            ext: Default::default(),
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
            // The lease's expiry is the server's clock: judge it with the
            // skew every command is allowed, and let the ack's own check
            // refuse a lease the server already ended.
            if frame
                .header
                .lease_expires_at_ms
                .saturating_add(ALLOWED_CLOCK_SKEW_MS)
                <= now_ms
            {
                report.rejected = report.rejected.saturating_add(1);
                continue;
            }
            let terminal_obsolete = record_item_result(
                &mut report,
                &mut acknowledged,
                frame.header.item_id,
                self.process_item(frame, Some(endpoint), now_ms).await,
            );
            if terminal_obsolete {
                obsolete_receipts = obsolete_receipts.saturating_add(1);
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
            ext: Default::default(),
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
        frame: &UnverifiedMailboxFetchFrame,
        endpoint: Option<&IrohEndpoint>,
        now_ms: u64,
    ) -> MailboxItemResult {
        let fingerprint = match mailbox_terminal_fingerprint(frame) {
            Ok(fingerprint) => fingerprint,
            Err(_) => return MailboxItemResult::TransientRetry,
        };
        let item_kind = frame.item.kind();
        let item_id = frame.header.item_id;
        let inbox_id = match self.local_mailbox_inbox_id() {
            Ok(inbox_id) => inbox_id,
            Err(_) => return MailboxItemResult::TransientRetry,
        };
        terminal::dispatch_with_terminal_policy(
            self.app.store(),
            inbox_id,
            item_kind,
            item_id,
            fingerprint,
            now_ms,
            || self.process_untombstoned_item(frame, endpoint, now_ms),
        )
        .await
    }

    async fn process_untombstoned_item(
        &self,
        frame: &UnverifiedMailboxFetchFrame,
        endpoint: Option<&IrohEndpoint>,
        now_ms: u64,
    ) -> MailboxItemResult {
        match &frame.item {
            MailboxItemFrame::Packet(packet) => {
                let receipt = match packet.kind {
                    PacketKind::FRIEND_REQUEST => self
                        .friend_control
                        .receive_from_mailbox_with_finalized_authority(
                            FriendControlBody::Request(FriendRequestBody {
                                ext: Default::default(),
                                version: WireVersion::new(),
                                authority: frame.header.authority.carrier.clone(),
                                packet: packet.clone(),
                            }),
                            &frame.authority,
                        )
                        .map_err(|error| MailboxInboxError::FriendIngress(Box::new(error))),
                    PacketKind::FRIEND_DECISION => self
                        .friend_control
                        .receive_from_mailbox_with_finalized_authority(
                            FriendControlBody::Decision(FriendDecisionBody {
                                ext: Default::default(),
                                version: WireVersion::new(),
                                authority: frame.header.authority.carrier.clone(),
                                packet: packet.clone(),
                            }),
                            &frame.authority,
                        )
                        .map_err(|error| MailboxInboxError::FriendIngress(Box::new(error))),
                    // P-SIBLING-MAILBOX-CARRIER: the account's own packets are sibling copies.
                    PacketKind::GENERIC if packet.from_account == self.account_id => {
                        return self.receive_sibling_copy(packet, endpoint, now_ms).await;
                    }
                    PacketKind::GENERIC => self
                        .friend_packet
                        .receive_from_mailbox_with_finalized_authority(
                            FriendPacketBody {
                                ext: Default::default(),
                                version: WireVersion::new(),
                                authority: frame.header.authority.carrier.clone(),
                                packet: packet.clone(),
                            },
                            &frame.authority,
                        )
                        .map_err(|error| MailboxInboxError::FriendPacketIngress(Box::new(error))),
                    _ => {
                        return MailboxItemResult::TerminalInvalid;
                    }
                };
                let receipt = match receipt {
                    Ok(receipt) => receipt,
                    Err(error) => {
                        let disposition = classify_mailbox_ingress_error(&error);
                        if disposition == MailboxFailureDisposition::TerminalInvalid {
                            return MailboxItemResult::TerminalInvalid;
                        }
                        if disposition == MailboxFailureDisposition::AdmittedNeedsReceiptRetry {
                            return MailboxItemResult::AdmittedReceipt(
                                self.record_persisted_receipt_obligation(packet, now_ms),
                            );
                        }
                        return disposition.with_error(error);
                    }
                };
                if crate::message_history::is_direct_message_packet(packet) {
                    tracing::info!(
                        delivery = %crate::latency_trace::Short(packet.delivery_id.as_bytes()),
                        revision = packet.delivery_revision,
                        "dm mailbox receive: admitted"
                    );
                }
                MailboxItemResult::AdmittedReceipt(self.record_receipt_obligation(
                    packet,
                    &receipt.body.receipt,
                    now_ms,
                ))
            }
            MailboxItemFrame::Receipt(receipt) => {
                let delivery = crate::latency_trace::Short(receipt.unsigned.delivery_id.as_bytes());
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
                        tracing::info!(%delivery, "mailbox receipt: applied");
                        MailboxItemResult::Success(ItemOutcome::Receipt(ReceiptOutcome::Applied))
                    }
                    Ok(hub_store::OutboxReceiptApplyOutcome::AlreadyDelivered { .. }) => {
                        tracing::info!(%delivery, "mailbox receipt: already delivered");
                        MailboxItemResult::Success(ItemOutcome::Receipt(
                            ReceiptOutcome::AlreadyDelivered,
                        ))
                    }
                    Err(crate::ApplyReceiptError::RetryLater) => {
                        tracing::info!(%delivery, "mailbox receipt: retry later");
                        MailboxItemResult::Success(ItemOutcome::Receipt(ReceiptOutcome::RetryLater))
                    }
                    Err(error) if is_terminal_obsolete_receipt(&error) => {
                        tracing::info!(%delivery, "mailbox receipt: obsolete");
                        MailboxItemResult::Success(ItemOutcome::Receipt(
                            ReceiptOutcome::TerminalObsolete,
                        ))
                    }
                    Err(error) => {
                        let error = MailboxInboxError::from(error);
                        let disposition = classify_apply_receipt_error(&error);
                        tracing::info!(%delivery, ?disposition, "mailbox receipt: refused");
                        if disposition == MailboxFailureDisposition::TerminalInvalid {
                            return MailboxItemResult::TerminalInvalid;
                        }
                        disposition.with_error(error)
                    }
                }
            }
        }
    }

    /// An own-account packet: a sibling's copy of a DM change it authored. Acknowledged once
    /// committed or refused for good; no receipt is owed.
    async fn receive_sibling_copy(
        &self,
        packet: &hub_core::packet::PacketEnvelope,
        endpoint: Option<&IrohEndpoint>,
        now_ms: u64,
    ) -> MailboxItemResult {
        match crate::dm_history::receive_sibling_copy(
            &self.app,
            &self.recipient,
            packet,
            endpoint,
            now_ms,
        )
        .await
        {
            Ok(outcome) => MailboxItemResult::Success(ItemOutcome::SiblingCopy(outcome)),
            Err(error) => {
                let disposition = classify_sibling_copy_error(&error);
                tracing::info!(
                    delivery = %crate::latency_trace::Short(packet.delivery_id.as_bytes()),
                    revision = packet.delivery_revision,
                    ?disposition,
                    %error,
                    "dm sibling copy: refused"
                );
                match disposition {
                    MailboxFailureDisposition::TerminalInvalid => {
                        MailboxItemResult::TerminalInvalid
                    }
                    MailboxFailureDisposition::AdmittedNeedsReceiptRetry
                    | MailboxFailureDisposition::TransientRetry => {
                        MailboxItemResult::TransientRetry
                    }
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
            friend_submission_secret: card.unsigned.friend_submission_secret.clone(),
            target_inbox_id: card.unsigned.mailbox_inbox_id,
            item_kind: MailboxItemKind::RECEIPT,
            item_id,
            authority: MailboxItemAuthority {
                version: WireVersion::new(),
                kind: ArtifactKind::RECEIPT,
                carrier: receipt.body.authority.clone(),
            },
            requested_copy_expires_at_ms,
            // A receipt is never new mail for the user.
            ext: MailboxSubmitRequestExt {
                wake: Some(PushWakeClass::NONE),
                ..Default::default()
            },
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

    fn record_persisted_receipt_obligation(
        &self,
        packet: &hub_core::packet::PacketEnvelope,
        now_ms: u64,
    ) -> ReceiptPersistence {
        let Some(receipt) = self.authoritative_receipt(packet) else {
            return ReceiptPersistence::Failed;
        };
        self.record_receipt_obligation(packet, &receipt, now_ms)
    }

    fn authoritative_receipt(
        &self,
        packet: &hub_core::packet::PacketEnvelope,
    ) -> Option<hub_core::receipt::Receipt> {
        let receipt = self
            .app
            .store()
            .inbox()
            .lookup_authoritative_receipt_for_exact_envelope(
                packet,
                self.account_id,
                self.recipient.device_id(),
                self.recipient.generation(),
            )
            .ok()??;
        let manifest = self
            .app
            .store()
            .manifests()
            .get_trusted(self.account_id, receipt.unsigned.recipient_manifest_id)
            .ok()??;
        hub_crypto::verify_receipt_for_manifest(&receipt, &manifest).ok()?;
        Some(receipt)
    }

    fn record_receipt_obligation(
        &self,
        packet: &hub_core::packet::PacketEnvelope,
        receipt: &hub_core::receipt::Receipt,
        now_ms: u64,
    ) -> ReceiptPersistence {
        let obligations = self.app.store().mailbox_receipt_obligations();
        if obligations
            .sweep_expired(now_ms, hub_store::MAX_MAILBOX_RECEIPT_OBLIGATION_PAGE)
            .is_err()
        {
            return ReceiptPersistence::Failed;
        }
        match obligations.record_before_ack(receipt, now_ms) {
            Ok(_) => ReceiptPersistence::Queued,
            Err(
                hub_store::MailboxReceiptObligationStoreError::CapacityExceeded
                | hub_store::MailboxReceiptObligationStoreError::SenderCapacityExceeded,
            ) => {
                if self.authoritative_receipt(packet).as_ref() == Some(receipt) {
                    self.note_receipt_overflow(packet.packet_id);
                    ReceiptPersistence::DurableReceiptOnly
                } else {
                    ReceiptPersistence::Failed
                }
            }
            Err(_) => ReceiptPersistence::Failed,
        }
    }

    /// Remembers `packet_id` in [`Self::receipt_overflow`] while it has room.
    fn note_receipt_overflow(&self, packet_id: PacketId) {
        let mut overflow = self
            .receipt_overflow
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if overflow.len() < MAX_RECEIPT_OVERFLOW && !overflow.contains(&packet_id) {
            overflow.push_back(packet_id);
        }
    }

    /// D1-04: gives up to one obligation page of [`Self::receipt_overflow`] its return
    /// obligation, oldest first, from the receipt the inbox keeps for it. One whose sender
    /// still has no room waits at the back; a full table ends the round; one whose packet or
    /// receipt is gone, or that the table refuses otherwise, is forgotten.
    fn refill_receipt_obligations(&self, now_ms: u64) {
        let mut overflow = self
            .receipt_overflow
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let obligations = self.app.store().mailbox_receipt_obligations();
        let mut waiting = Vec::new();
        for _ in 0..hub_store::MAX_MAILBOX_RECEIPT_OBLIGATION_PAGE {
            let Some(packet_id) = overflow.pop_front() else {
                break;
            };
            let Some(packet) = self
                .app
                .store()
                .inbox()
                .lookup_packet(packet_id)
                .ok()
                .flatten()
            else {
                continue;
            };
            let Some(receipt) = self.authoritative_receipt(&packet) else {
                continue;
            };
            match obligations.record_before_ack(&receipt, now_ms) {
                Ok(_) => {}
                Err(hub_store::MailboxReceiptObligationStoreError::SenderCapacityExceeded) => {
                    waiting.push(packet_id);
                }
                Err(hub_store::MailboxReceiptObligationStoreError::CapacityExceeded) => {
                    // The whole table is full: the rest waits for the next round.
                    overflow.push_front(packet_id);
                    break;
                }
                Err(_) => {}
            }
        }
        overflow.extend(waiting);
    }

    /// Returns one page of due receipt obligations to their senders' mailboxes, as the poll
    /// runtime does after polling, and reports how many receipts were delivered.
    pub async fn retry_receipt_obligations(
        self: &Arc<Self>,
        endpoint: &IrohEndpoint,
        now_ms: u64,
    ) -> u16 {
        if self
            .app
            .store()
            .mailbox_receipt_obligations()
            .sweep_expired(now_ms, hub_store::MAX_MAILBOX_RECEIPT_OBLIGATION_PAGE)
            .is_err()
        {
            return 0;
        }
        self.refill_receipt_obligations(now_ms);
        let Ok(obligations) = self
            .app
            .store()
            .mailbox_receipt_obligations()
            .due(now_ms, hub_store::MAX_MAILBOX_RECEIPT_OBLIGATION_PAGE)
        else {
            return 0;
        };
        let mut delivered = 0_u16;
        for wave in obligations.chunks(4) {
            let mut attempts = tokio::task::JoinSet::new();
            for obligation in wave {
                let inbox = Arc::clone(self);
                let endpoint = endpoint.clone();
                let obligation = obligation.clone();
                attempts.spawn(async move {
                    inbox
                        .retry_receipt_obligation(&endpoint, obligation, now_ms)
                        .await
                });
            }
            while let Some(attempt) = attempts.join_next().await {
                if matches!(attempt, Ok(true)) {
                    delivered = delivered.saturating_add(1);
                }
            }
        }
        delivered
    }

    async fn retry_receipt_obligation(
        &self,
        endpoint: &IrohEndpoint,
        obligation: hub_store::MailboxReceiptObligation,
        now_ms: u64,
    ) -> bool {
        let packet_id = obligation.receipt.unsigned.packet_id;
        let prepared = self
            .app
            .prepare_receipt_authority(&obligation.receipt, &self.recipient)
            .map(|authority| hub_net::PreparedFriendReceipt {
                body: ReceiptBody {
                    version: WireVersion::new(),
                    authority: authority.carrier,
                    receipt: obligation.receipt.clone(),
                },
                authority_plan: authority.page_plan,
            });
        let delivered = match prepared {
            Ok(prepared) => tokio::time::timeout(
                RECEIPT_RETURN_ATTEMPT_TIMEOUT,
                self.submit_receipt(endpoint, &prepared, now_ms),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false),
            Err(_) => false,
        };
        if delivered {
            let _ = self
                .app
                .store()
                .mailbox_receipt_obligations()
                .retire(packet_id);
            return true;
        }
        let next_retry_at_ms = RetryPolicy::default().next_retry_at(
            now_ms,
            obligation.attempt_count,
            obligation.receipt.unsigned.delivery_id,
        );
        let _ = self
            .app
            .store()
            .mailbox_receipt_obligations()
            .record_attempt(packet_id, now_ms, next_retry_at_ms);
        false
    }

    pub(crate) fn authorized_request<T: CanonicalBody>(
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
                ext: Default::default(),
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

    pub(crate) fn validate_current(
        &self,
        endpoint: &IrohEndpoint,
    ) -> Result<(), MailboxInboxError> {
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
    #[error("mailbox poll round deadline elapsed")]
    PollRoundTimeout,
    #[error("mailbox packet kind is unsupported")]
    UnsupportedPacketKind,
    #[error("mailbox terminal tombstone fingerprint mismatches fetched item")]
    TerminalFingerprintMismatch,
    #[error("mailbox item authority historical evidence reference is invalid")]
    InvalidHistoricalAuthorityReference,
    #[error(transparent)]
    TerminalStore(#[from] hub_store::MailboxTerminalStoreError),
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
#[path = "mailbox_inbox/receipt_capacity_tests.rs"]
mod receipt_capacity_tests;

#[cfg(test)]
#[path = "mailbox_inbox/sibling_copy_tests.rs"]
mod sibling_copy_tests;

#[cfg(test)]
mod tests {
    use super::{
        ItemOutcome, MailboxFailureDisposition, MailboxInboxError, MailboxItemResult,
        MailboxPollReport, ReceiptOutcome, ReceiptPersistence, classify_apply_receipt_error,
        classify_artifact_evaluation_error, classify_friend_packet_ingress_error,
        classify_inbox_store_error, derive_mailbox_terminal_fingerprint,
        is_terminal_obsolete_receipt, record_item_result,
    };
    use hub_core::{
        governance::GovernanceRefs,
        ids::{
            AccountId, DeviceId, GovernanceOpId, MailboxItemId, ManifestAuthorityEvidenceSetHash,
            ManifestId, PacketId,
        },
        manifest_authority::ManifestAuthorityCommitment,
        sender_authority::{
            ArtifactAuthorityCarrier, ArtifactAuthorityEvidence, ArtifactAuthorityEvidenceSlots,
            ArtifactSubject, CurrentCarriageProof, CurrentCarriageProofUnsigned,
            CurrentCarriageSlot,
        },
        wire::{Ed25519Signature, MailboxItemKind, WireVersion},
    };
    use hub_store::OutboxStoreError;

    #[test]
    fn admitted_packet_survives_receipt_return_failure_without_lease_ack() {
        let mut report = MailboxPollReport::default();
        let mut acknowledged = Vec::new();
        record_item_result(
            &mut report,
            &mut acknowledged,
            MailboxItemId::from_bytes([7; 32]),
            MailboxItemResult::AdmittedReceipt(ReceiptPersistence::Failed),
        );
        assert_eq!(report.packets_admitted, 1);
        assert_eq!(report.receipt_returns_failed, 1);
        assert_eq!(report.receipt_returns_acknowledged, 0);
        assert!(acknowledged.is_empty());
    }

    #[test]
    fn durable_receipt_retry_allows_packet_lease_ack() {
        let mut report = MailboxPollReport::default();
        let mut acknowledged = Vec::new();
        let item = MailboxItemId::from_bytes([6; 32]);
        record_item_result(
            &mut report,
            &mut acknowledged,
            item,
            MailboxItemResult::AdmittedReceipt(ReceiptPersistence::Queued),
        );
        assert_eq!(report.packets_admitted, 1);
        assert_eq!(report.receipt_returns_failed, 1);
        assert_eq!(acknowledged, vec![item]);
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
        assert!(record_item_result(
            &mut report,
            &mut acknowledged,
            MailboxItemId::from_bytes([8; 32]),
            MailboxItemResult::Success(ItemOutcome::Receipt(ReceiptOutcome::TerminalObsolete)),
        ));
        assert_eq!(report.receipts_applied, 0);
        assert_eq!(acknowledged, vec![MailboxItemId::from_bytes([8; 32])]);
    }

    #[test]
    fn replayed_receipt_is_acknowledged_without_applied_count() {
        let mut report = MailboxPollReport::default();
        let mut acknowledged = Vec::new();
        assert!(!record_item_result(
            &mut report,
            &mut acknowledged,
            MailboxItemId::from_bytes([9; 32]),
            MailboxItemResult::Success(ItemOutcome::Receipt(ReceiptOutcome::AlreadyDelivered)),
        ));
        assert_eq!(report.receipts_applied, 0);
        assert_eq!(acknowledged, vec![MailboxItemId::from_bytes([9; 32])]);
    }

    #[test]
    fn terminal_and_transient_results_have_exact_ack_state() {
        let mut report = MailboxPollReport::default();
        let mut acknowledged = Vec::new();
        let terminal = MailboxItemId::from_bytes([10; 32]);
        let transient = MailboxItemId::from_bytes([11; 32]);
        record_item_result(
            &mut report,
            &mut acknowledged,
            terminal,
            MailboxItemResult::TerminalInvalid,
        );
        record_item_result(
            &mut report,
            &mut acknowledged,
            transient,
            MailboxItemResult::TransientRetry,
        );
        assert_eq!(report.rejected, 2);
        assert_eq!(acknowledged, vec![terminal]);
    }

    #[test]
    fn terminal_fingerprint_uses_only_historical_authority_projection() {
        let item_id = MailboxItemId::from_bytes([12; 32]);
        let historical = commitment(1);
        let refreshed = commitment(2);
        let refreshed_again = commitment(3);
        let first_carrier = carrier(historical.clone(), refreshed, false);
        let reordered_carrier = carrier(historical, refreshed_again, true);
        let first = derive_mailbox_terminal_fingerprint(
            MailboxItemKind::PACKET,
            item_id,
            b"canonical-item",
            &first_carrier,
        )
        .unwrap();
        let redelivered = derive_mailbox_terminal_fingerprint(
            MailboxItemKind::PACKET,
            item_id,
            b"canonical-item",
            &reordered_carrier,
        )
        .unwrap();
        let different_historical = carrier(commitment(4), commitment(5), false);
        let substituted = derive_mailbox_terminal_fingerprint(
            MailboxItemKind::PACKET,
            item_id,
            b"canonical-item",
            &different_historical,
        )
        .unwrap();
        assert_eq!(first, redelivered);
        assert_ne!(first, substituted);
    }

    fn commitment(marker: u8) -> ManifestAuthorityCommitment {
        ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([marker; 32]),
            target_manifest_id: ManifestId::from_bytes([marker.wrapping_add(10); 32]),
            target_manifest_generation: u32::from(marker),
            target_governance_heads: GovernanceRefs::new(vec![GovernanceOpId::from_bytes(
                [marker.wrapping_add(20); 32],
            )])
            .unwrap(),
            evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes(
                [marker.wrapping_add(30); 32],
            ),
            operation_count: 1,
            aggregate_closure_byte_count: 1,
        }
    }

    fn carrier(
        historical: ManifestAuthorityCommitment,
        current: ManifestAuthorityCommitment,
        historical_second: bool,
    ) -> ArtifactAuthorityCarrier {
        let subject = ArtifactSubject::packet(PacketId::from_bytes([12; 32]));
        let historical_ref = u8::from(historical_second);
        let current_ref = u8::from(!historical_second);
        let evidence = if historical_second {
            vec![current.clone(), historical]
        } else {
            vec![historical, current.clone()]
        }
        .into_iter()
        .map(|commitment| ArtifactAuthorityEvidence {
            version: WireVersion::new(),
            commitment,
            inline_manifest_proof: None,
        })
        .collect();
        ArtifactAuthorityCarrier {
            version: WireVersion::new(),
            subject,
            historical_evidence_ref: historical_ref,
            current: Some(CurrentCarriageSlot {
                version: WireVersion::new(),
                proof: CurrentCarriageProof {
                    version: WireVersion::new(),
                    unsigned: CurrentCarriageProofUnsigned {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        subject,
                        signer_device_id: DeviceId::from_bytes([9; 32]),
                        signer_device_generation: 1,
                        current_authority: current,
                    },
                    device_signature: Ed25519Signature::from_bytes([8; 64]),
                },
                evidence_ref: current_ref,
            }),
            evidence: ArtifactAuthorityEvidenceSlots::new(evidence).unwrap(),
        }
    }

    #[test]
    fn crypto_provenance_controls_terminal_retirement() {
        let remote = crate::FriendPacketIngressError::RemoteCrypto(
            hub_crypto::CryptoError::InvalidSignature,
        );
        let local = crate::FriendPacketIngressError::LocalReceiptCrypto(
            hub_crypto::CryptoError::CanonicalTranscriptFailed,
        );
        assert_eq!(
            classify_friend_packet_ingress_error(&remote),
            MailboxFailureDisposition::TerminalInvalid
        );
        assert_eq!(
            classify_friend_packet_ingress_error(&local),
            MailboxFailureDisposition::TransientRetry
        );
    }

    #[test]
    fn mutable_authority_and_guard_failures_remain_retryable() {
        assert_eq!(
            classify_artifact_evaluation_error(
                &hub_viewbase::ArtifactAuthorityEvaluationError::CurrentSignerMissing,
            ),
            MailboxFailureDisposition::TransientRetry
        );
        assert_eq!(
            classify_artifact_evaluation_error(
                &hub_viewbase::ArtifactAuthorityEvaluationError::InvalidArtifact,
            ),
            MailboxFailureDisposition::TerminalInvalid
        );
        assert_eq!(
            classify_inbox_store_error(&hub_store::InboxStoreError::SenderManifestStale),
            MailboxFailureDisposition::TransientRetry
        );
        let receipt_guard = MailboxInboxError::Receipt(crate::ApplyReceiptError::Store(
            hub_store::OutboxStoreError::PeerGovernanceGuardMismatch,
        ));
        assert_eq!(
            classify_apply_receipt_error(&receipt_guard),
            MailboxFailureDisposition::TransientRetry
        );
    }
}
