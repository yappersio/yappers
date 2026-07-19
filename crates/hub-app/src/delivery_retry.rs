use std::sync::Arc;

use hub_core::{
    codec::encode_canonical_body,
    friend::{FriendDecisionBody, FriendPacketBody, FriendRequestBody},
    ids::{AccountId, DeliveryId, IrohEndpointId, MailboxInboxId, MailboxRequestId, ManifestId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, DEFAULT_MAILBOX_COPY_TTL_MS, RETRY_INITIAL_DELAY_MS,
        RETRY_JITTER_PERCENT, RETRY_MAXIMUM_DELAY_MS, RETRY_MULTIPLIER,
    },
    mailbox::{
        MailboxAuthorizedRequest, MailboxDeleteIntent, MailboxDeviceCommandUnsigned,
        MailboxRefreshIntent, MailboxSubmitRequest, derive_friend_submission_capability_id,
        derive_mailbox_payload_hash, mailbox_packet_item_id,
    },
    manifest::ManifestProofBytes,
    wire::{
        FriendSubmissionSecret, MailboxItemKind, MailboxOperation, MailboxOutcome, PacketKind,
        WireVersion,
    },
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    FriendControlBody, FriendPacketClient, FriendRequestClient, IrohEndpoint, IrohEndpointAddr,
    MailboxClient, MailboxItemFrame,
};
use hub_store::{
    LocalDiagnosticDirection, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, OutboxState, OutboxStatus, OutboxStoreError,
};

use crate::{ApplyReceiptError, HubApp};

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
    pub fn next_retry_at(
        self,
        attempted_at_ms: u64,
        prior_attempt_count: u32,
        delivery_id: DeliveryId,
    ) -> u64 {
        let mut entropy = OsEntropy;
        self.next_retry_at_with_entropy(
            attempted_at_ms,
            prior_attempt_count,
            delivery_id,
            &mut entropy,
        )
    }

    pub fn next_retry_at_with_entropy(
        self,
        attempted_at_ms: u64,
        prior_attempt_count: u32,
        delivery_id: DeliveryId,
        entropy: &mut impl EntropySource,
    ) -> u64 {
        let delay = self.nominal_delay(prior_attempt_count);
        let span = u64::try_from((u128::from(delay) * u128::from(RETRY_JITTER_PERCENT)) / 100)
            .unwrap_or(u64::MAX);
        let lower = delay.saturating_sub(span);
        let upper = delay.saturating_add(span).min(self.max_delay_ms);
        let width = upper.saturating_sub(lower);
        let mut bytes = [0_u8; 8];
        let sample = if entropy.fill(&mut bytes).is_ok() {
            u64::from_le_bytes(bytes)
        } else {
            fallback_jitter_sample(delivery_id, attempted_at_ms, prior_attempt_count)
        };
        let offset = if width == u64::MAX {
            sample
        } else {
            sample % (width + 1)
        };
        attempted_at_ms.saturating_add(lower.saturating_add(offset))
    }

    fn nominal_delay(self, prior_attempt_count: u32) -> u64 {
        let multiplier = u64::from(RETRY_MULTIPLIER).saturating_pow(prior_attempt_count.min(31));
        self.base_delay_ms
            .saturating_mul(multiplier)
            .min(self.max_delay_ms)
    }
}

fn fallback_jitter_sample(
    delivery_id: DeliveryId,
    attempted_at_ms: u64,
    prior_attempt_count: u32,
) -> u64 {
    let bytes = delivery_id.as_bytes();
    let first = u64::from_le_bytes(bytes[..8].try_into().expect("delivery id first half"));
    let second = u64::from_le_bytes(bytes[8..].try_into().expect("delivery id second half"));
    first
        ^ second.rotate_left(23)
        ^ attempted_at_ms.rotate_left(41)
        ^ u64::from(prior_attempt_count).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            base_delay_ms: RETRY_INITIAL_DELAY_MS,
            max_delay_ms: RETRY_MAXIMUM_DELAY_MS,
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
    friend_control: FriendRequestClient,
    friend_packet: FriendPacketClient,
    mailbox: MailboxClient,
    policy: RetryPolicy,
}

#[derive(Clone, Debug)]
pub struct DeliveryMailboxTarget {
    destination: IrohEndpointAddr,
    local_account: AccountId,
    peer_account: AccountId,
    inbox_id: MailboxInboxId,
    submission_secret: FriendSubmissionSecret,
    sender: Arc<DeviceKeyBundle>,
    sender_manifest_id: ManifestId,
    sender_mailbox_inbox_id: MailboxInboxId,
    sender_endpoint_id: IrohEndpointId,
    sender_manifest_proof: ManifestProofBytes,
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
    sender_manifest_proof: ManifestProofBytes,
}

#[derive(Clone, Copy, Debug)]
pub struct DeliveryRetryTarget<'proof> {
    pub destination: &'proof IrohEndpointAddr,
    pub mailbox: Option<&'proof DeliveryMailboxTarget>,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub local_manifest_proof: &'proof ManifestProofBytes,
}

impl<'app> DeliveryRetry<'app> {
    pub(crate) fn new(app: &'app HubApp) -> Self {
        Self {
            app,
            friend_control: FriendRequestClient::new(),
            friend_packet: FriendPacketClient::new(),
            mailbox: MailboxClient::new(),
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

    pub async fn cancel_local(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<DeliveryCancelReport, DeliveryRetryError> {
        self.cancel_local_capture(local_account, peer_account, delivery_id, cancelled_at_ms)
            .await
            .map(|(report, _)| report)
    }

    pub(crate) async fn cancel_local_capture(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<
        (
            DeliveryCancelReport,
            Option<(
                hub_core::packet::PacketEnvelope,
                hub_store::OutboxMailboxCopyState,
            )>,
        ),
        DeliveryRetryError,
    > {
        let lock = self
            .app
            .delivery_lock(delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let _guard = lock.lock().await;
        let delivery = self
            .app
            .store()
            .outbox()
            .get(delivery_id)?
            .ok_or(OutboxStoreError::DeliveryNotFound)?;
        if delivery.state != OutboxState::Pending {
            return Err(OutboxStoreError::NotPending.into());
        }
        if delivery.envelope.from_account != local_account
            || delivery.envelope.to_account != peer_account
        {
            return Err(DeliveryRetryError::DeliveryRouteMismatch);
        }
        let mailbox_copy = delivery
            .mailbox_copy
            .map(|copy| (delivery.envelope.clone(), copy));
        let mailbox_delete = if mailbox_copy.is_some() {
            MailboxDeleteResult::Failed
        } else {
            MailboxDeleteResult::NotQueued
        };
        let status = self.app.deliveries().cancel(delivery_id, cancelled_at_ms)?;
        Ok((
            DeliveryCancelReport {
                status,
                mailbox_delete,
            },
            mailbox_copy,
        ))
    }

    pub(crate) async fn delete_cancelled_mailbox_copy(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxDeleteTarget,
        envelope: &hub_core::packet::PacketEnvelope,
        copy: hub_store::OutboxMailboxCopyState,
        now_ms: u64,
    ) -> bool {
        self.delete_mailbox_copy(endpoint, target, envelope, copy, now_ms)
            .await
    }

    pub async fn flush_route(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        now_ms: u64,
        limit: usize,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        self.flush_route_inner(endpoint, target, now_ms, limit, false, None)
            .await
    }

    pub async fn flush_route_after_recovery(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        now_ms: u64,
        limit: usize,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        self.flush_route_inner(endpoint, target, now_ms, limit, true, None)
            .await
    }

    pub async fn flush_delivery_after_recovery(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        self.flush_route_inner(endpoint, target, now_ms, 1, true, Some(delivery_id))
            .await
    }

    async fn flush_route_inner(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        now_ms: u64,
        limit: usize,
        reset_backoff: bool,
        delivery_id: Option<DeliveryId>,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        let DeliveryRetryTarget {
            destination,
            mailbox,
            local_account,
            peer_account,
            local_manifest_proof,
        } = target;
        let due = match delivery_id {
            Some(delivery_id) => {
                let delivery = self
                    .app
                    .store()
                    .outbox()
                    .get(delivery_id)?
                    .ok_or(OutboxStoreError::DeliveryNotFound)?;
                if delivery.state != OutboxState::Pending {
                    return Err(OutboxStoreError::NotPending.into());
                }
                if delivery.envelope.from_account != local_account
                    || delivery.envelope.to_account != peer_account
                {
                    return Err(DeliveryRetryError::DeliveryRouteMismatch);
                }
                vec![delivery]
            }
            None => self.app.deliveries().pending_due_for_route(
                if reset_backoff { u64::MAX } else { now_ms },
                local_account,
                peer_account,
                limit,
            )?,
        };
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
            if delivery.state != OutboxState::Pending {
                continue;
            }
            if !reset_backoff && delivery.next_retry_at_ms > now_ms {
                continue;
            }
            let envelope = delivery.envelope.clone();
            if envelope.kind == PacketKind::GENERIC
                && !contact_is_accepted(self.app, local_account, peer_account)?
            {
                report.unsupported = report.unsupported.saturating_add(1);
                continue;
            }
            let receipt = match envelope.kind {
                PacketKind::FRIEND_REQUEST => self
                    .friend_control
                    .send(
                        endpoint,
                        destination.clone(),
                        &FriendControlBody::Request(FriendRequestBody {
                            version: WireVersion::new(),
                            sender_manifest_governance_proof: local_manifest_proof.clone(),
                            packet: envelope.clone(),
                        }),
                    )
                    .await
                    .ok(),
                PacketKind::FRIEND_DECISION => self
                    .friend_control
                    .send(
                        endpoint,
                        destination.clone(),
                        &FriendControlBody::Decision(FriendDecisionBody {
                            version: WireVersion::new(),
                            sender_manifest_governance_proof: local_manifest_proof.clone(),
                            packet: envelope.clone(),
                        }),
                    )
                    .await
                    .ok(),
                PacketKind::GENERIC => self
                    .friend_packet
                    .send(
                        endpoint,
                        destination.clone(),
                        &FriendPacketBody {
                            version: WireVersion::new(),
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
            let (delivered, diagnostic_outcome) = match receipt.as_ref() {
                Some(receipt) => match self.app.deliveries().apply_receipt_body(receipt, now_ms) {
                    Ok(_) => (true, LocalDiagnosticOutcome::Accepted),
                    Err(ApplyReceiptError::Carrier(_)) => {
                        (false, LocalDiagnosticOutcome::Malformed)
                    }
                    Err(
                        ApplyReceiptError::ManifestProof(_) | ApplyReceiptError::Verification(_),
                    ) => (false, LocalDiagnosticOutcome::InvalidSignature),
                    Err(ApplyReceiptError::Store(OutboxStoreError::ReceiptMismatch)) => {
                        (false, LocalDiagnosticOutcome::Rejected)
                    }
                    Err(ApplyReceiptError::Store(_)) => {
                        (false, LocalDiagnosticOutcome::RetryScheduled)
                    }
                },
                None => (false, LocalDiagnosticOutcome::TransportError),
            };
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
                    self.policy
                        .next_retry_at(now_ms, delivery.attempt_count, envelope.delivery_id),
                )?;
                report.deferred = report.deferred.saturating_add(1);
            }
            if let Some(protocol) = direct_diagnostic_protocol(envelope.kind) {
                let _ = self.app.activity().record_local_diagnostic(
                    local_account,
                    now_ms,
                    LocalDiagnosticObservation {
                        direction: LocalDiagnosticDirection::Outbound,
                        protocol,
                        outcome: diagnostic_outcome,
                        byte_count: u64::try_from(envelope.ciphertext.len()).unwrap_or(u64::MAX),
                        provider_detail: None,
                        stream_detail: None,
                    },
                );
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
        envelope: &hub_core::packet::PacketEnvelope,
        requested_copy_expires_at_ms: u64,
    ) -> bool {
        let mut request_id = [0_u8; 16];
        request_id.copy_from_slice(&envelope.packet_id.as_bytes()[..16]);
        let item_id = mailbox_packet_item_id(envelope.packet_id);
        let request = MailboxSubmitRequest {
            version: WireVersion::new(),
            friend_submission_secret: target.submission_secret,
            target_inbox_id: target.inbox_id,
            item_kind: MailboxItemKind::PACKET,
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
                &MailboxItemFrame::Packet(envelope.clone()),
            )
            .await
            .is_ok_and(|response| response.outcome == MailboxOutcome::ACCEPTED)
    }

    async fn refresh_mailbox(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxTarget,
        envelope: &hub_core::packet::PacketEnvelope,
        now_ms: u64,
        requested_copy_expires_at_ms: u64,
    ) -> bool {
        if endpoint.id().as_bytes() != target.sender_endpoint_id.as_bytes() {
            return false;
        }
        let intent = MailboxRefreshIntent {
            version: WireVersion::new(),
            target_inbox_id: target.inbox_id,
            item_kind: MailboxItemKind::PACKET,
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
        let Ok(command) = target
            .sender
            .sign_mailbox_device_command(MailboxDeviceCommandUnsigned {
                version: WireVersion::new(),
                operation: MailboxOperation::REFRESH,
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
            MailboxAuthorizedRequest::new(command, target.sender_manifest_proof.clone(), &intent)
        else {
            return false;
        };
        self.mailbox
            .refresh(endpoint, target.destination.clone(), &request)
            .await
            .is_ok_and(|response| response.outcome == MailboxOutcome::ACCEPTED)
    }

    async fn delete_mailbox_copy(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxDeleteTarget,
        envelope: &hub_core::packet::PacketEnvelope,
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
        let intent = MailboxDeleteIntent {
            version: WireVersion::new(),
            target_inbox_id: copy.mailbox_inbox_id,
            item_kind: MailboxItemKind::PACKET,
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
        let Ok(command) = target
            .sender
            .sign_mailbox_device_command(MailboxDeviceCommandUnsigned {
                version: WireVersion::new(),
                operation: MailboxOperation::DELETE,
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
            MailboxAuthorizedRequest::new(command, target.sender_manifest_proof.clone(), &intent)
        else {
            return false;
        };
        self.mailbox
            .delete(endpoint, target.destination.clone(), &request)
            .await
            .is_ok_and(|response| response.outcome == MailboxOutcome::ACCEPTED)
    }
}

fn direct_diagnostic_protocol(kind: PacketKind) -> Option<LocalDiagnosticProtocol> {
    match kind {
        PacketKind::FRIEND_REQUEST | PacketKind::FRIEND_DECISION => {
            Some(LocalDiagnosticProtocol::FriendRequest)
        }
        PacketKind::GENERIC => Some(LocalDiagnosticProtocol::FriendPacket),
        _ => None,
    }
}

fn contact_is_accepted(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, DeliveryRetryError> {
    Ok(app
        .store()
        .account_views()
        .load_current_checkpoint(local_account)?
        .is_some_and(|checkpoint| {
            checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .binary_search_by_key(&peer_account, |contact| contact.peer_account)
                .ok()
                .is_some_and(|index| {
                    checkpoint.snapshot.id_body.contacts.as_slice()[index].state
                        == hub_core::wire::ContactState::ACCEPTED
                })
        }))
}

impl DeliveryMailboxTarget {
    pub fn new(
        app: &HubApp,
        local_account: AccountId,
        peer_account: AccountId,
        destination: IrohEndpointAddr,
        sender: Arc<DeviceKeyBundle>,
        sender_manifest_proof: ManifestProofBytes,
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
        sender_manifest_proof: ManifestProofBytes,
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

impl DeliveryMailboxTarget {
    pub(crate) fn delete_target(&self) -> DeliveryMailboxDeleteTarget {
        DeliveryMailboxDeleteTarget {
            destination: self.destination.clone(),
            local_account: self.local_account,
            peer_account: self.peer_account,
            sender: Arc::clone(&self.sender),
            sender_manifest_id: self.sender_manifest_id,
            sender_mailbox_inbox_id: self.sender_mailbox_inbox_id,
            sender_endpoint_id: self.sender_endpoint_id,
            sender_manifest_proof: self.sender_manifest_proof.clone(),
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
    AccountView(Box<hub_store::AccountViewCheckpointStoreError>),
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
    #[error("delivery does not belong to the selected account route")]
    DeliveryRouteMismatch,
    #[error("retry policy requires a positive base delay bounded by its maximum")]
    InvalidPolicy,
}

impl From<hub_store::AccountViewCheckpointStoreError> for DeliveryRetryError {
    fn from(error: hub_store::AccountViewCheckpointStoreError) -> Self {
        Self::AccountView(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::RetryPolicy;
    use hub_core::ids::DeliveryId;
    use hub_crypto::{EntropyError, EntropySource};

    struct FixedEntropy(u64);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.copy_from_slice(&self.0.to_le_bytes());
            Ok(())
        }
    }

    struct FailingEntropy;

    impl EntropySource for FailingEntropy {
        fn fill(&mut self, _: &mut [u8]) -> Result<(), EntropyError> {
            Err(EntropyError::Unavailable)
        }
    }

    #[test]
    fn retry_policy_is_exponential_and_bounded() {
        let policy = RetryPolicy::new(10, 50).unwrap();
        let delivery_id = DeliveryId::from_bytes([1; 16]);
        assert_eq!(
            policy.next_retry_at_with_entropy(100, 0, delivery_id, &mut FixedEntropy(0)),
            108
        );
        assert_eq!(
            policy.next_retry_at_with_entropy(100, 0, delivery_id, &mut FixedEntropy(4)),
            112
        );
        assert_eq!(
            policy.next_retry_at_with_entropy(100, 1, delivery_id, &mut FixedEntropy(8)),
            124
        );
        assert_eq!(
            policy.next_retry_at_with_entropy(100, 2, delivery_id, &mut FixedEntropy(16)),
            148
        );
        assert_eq!(
            policy.next_retry_at_with_entropy(100, 3, delivery_id, &mut FixedEntropy(10)),
            150
        );
        assert_eq!(
            policy.next_retry_at_with_entropy(u64::MAX - 5, 0, delivery_id, &mut FixedEntropy(0),),
            u64::MAX
        );
    }

    #[test]
    fn entropy_failure_keeps_bounded_delivery_specific_jitter() {
        let policy = RetryPolicy::new(100, 1_000).unwrap();
        let first = policy.next_retry_at_with_entropy(
            1_000,
            0,
            DeliveryId::from_bytes([1; 16]),
            &mut FailingEntropy,
        );
        let second = policy.next_retry_at_with_entropy(
            1_000,
            0,
            DeliveryId::from_bytes([2; 16]),
            &mut FailingEntropy,
        );
        assert!((1_080..=1_120).contains(&first));
        assert!((1_080..=1_120).contains(&second));
        assert_ne!(first, second);
    }
}
