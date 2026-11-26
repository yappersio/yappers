use hub_core::mailbox::storage_types::client_send::DeliveryProgress;
use hub_core::{
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    wire::{ActivityDirection, ContentType, PacketKind, ReceiptStatus},
};
use hub_crypto::verify_receipt_for_manifest;
use hub_store::{
    InboxStoreError, ManifestStoreError, OutboxReceivedReceiptIdentity, OutboxState, OutboxStatus,
    OutboxStoreError, PacketActivityRecord,
};

use crate::HubApp;

mod diagnostic_runtime;
mod diagnostics;
mod message_delivery;
mod query;

pub use diagnostic_runtime::LocalDiagnosticRuntime;
pub use diagnostics::LocalDiagnosticQueryError;
pub use hub_store::{
    LocalDiagnosticDirection, LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation,
    LocalDiagnosticOutcome, LocalDiagnosticProtocol, LocalDiagnosticProviderDetail,
    LocalDiagnosticRecord, MAX_RECENT_LOCAL_DIAGNOSTICS,
};
pub use message_delivery::{MAX_MESSAGE_DELIVERY_QUERY, MessageDelivery};
pub use query::{ActivityQueryCursor, ActivityQueryError, ActivityQueryPage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkActivityState {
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

/// T67 read-side facts, never part of a signed activity or the stored outbox carrier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkActivityReason {
    Queued,
    ConfirmationPending,
    LocalReceiptMissing,
    LocalDeliveryMissing,
    Cancelled,
    Expired,
    DeliveryStopped,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDeliveryDetails {
    pub attempt_count: u32,
    pub last_attempt_at_ms: Option<u64>,
    pub next_retry_at_ms: Option<u64>,
    pub terminal_at_ms: Option<u64>,
    /// DM-7: a mailbox of the peer accepted a copy of the newest revision while no device of
    /// the peer confirmed it yet. Only a pending delivery has one.
    pub mailbox_stored: bool,
    /// Existing authenticated mailbox progress, absent when this device has no intent.
    pub progress: Option<DeliveryProgress>,
}

/// One packet of the account's local activity index (P-ACCOUNT-LOG AL2), with its local
/// delivery state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkActivityItem {
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub direction: ActivityDirection,
    pub peer_account: AccountId,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub delivery_revision: u32,
    pub packet_kind: PacketKind,
    pub content_type: ContentType,
    pub byte_count: u64,
    pub created_at_ms: u64,
    pub state: NetworkActivityState,
    pub reason: NetworkActivityReason,
    pub local_delivery: Option<LocalDeliveryDetails>,
}

pub struct NetworkActivityUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> NetworkActivityUseCases<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    /// This device's outbox or inbox state of `record`. A packet a sibling sent or received has
    /// none here.
    fn local_fact(
        &self,
        account_id: AccountId,
        record: &PacketActivityRecord,
    ) -> Result<Option<LocalActivityFact>, NetworkActivityError> {
        if record.direction == ActivityDirection::RECEIVED {
            return self.local_received_fact(account_id, record);
        }
        let repository = self.app.store().outbox();
        let Some(status) = repository.status(record.delivery_id)? else {
            return Ok(None);
        };
        let received_receipt = repository.archived_received_receipt_identity(record.delivery_id)?;
        let delivery = repository.get(record.delivery_id)?;
        let mut revision =
            received_receipt.map_or(record.delivery_revision, |r| r.delivery_revision);
        match (status.state, delivery) {
            (OutboxState::Pending, Some(delivery)) => {
                let envelope = &delivery.envelope;
                if envelope.delivery_id != record.delivery_id
                    || envelope.from_account != account_id
                    || envelope.to_account != record.peer_account
                    || envelope.kind != record.packet_kind
                    || envelope.content_type != record.content_type
                    || envelope.delivery_revision < record.delivery_revision
                    || (envelope.delivery_revision == record.delivery_revision
                        && envelope.packet_id != record.packet_id)
                {
                    return Err(NetworkActivityError::ConflictingDelivery {
                        delivery_id: record.delivery_id,
                    });
                }
                if status.attempt_count != delivery.attempt_count
                    || status.next_retry_at_ms != delivery.next_retry_at_ms
                {
                    return Err(NetworkActivityError::InconsistentOutbox);
                }
                revision = envelope.delivery_revision;
            }
            (OutboxState::Pending, None) | (_, Some(_)) => {
                return Err(NetworkActivityError::InconsistentOutbox);
            }
            (_, None) => {}
        }
        self.outgoing_fact(
            account_id,
            record.delivery_id,
            revision,
            status,
            received_receipt,
        )
    }

    fn outgoing_fact(
        &self,
        account_id: AccountId,
        delivery_id: hub_core::ids::DeliveryId,
        revision: u32,
        status: OutboxStatus,
        received_receipt: Option<OutboxReceivedReceiptIdentity>,
    ) -> Result<Option<LocalActivityFact>, NetworkActivityError> {
        let observation = self
            .app
            .store()
            .mailbox()
            .send_observation(hub_store::mailbox::send_intent::SendKey {
                account: account_id,
                logical_id: delivery_id,
                revision,
                kind: hub_core::mailbox::copy::InnerKind::PACKET,
            })
            .map_err(|error| NetworkActivityError::Mailbox(Box::new(error)))?;
        let receipts_enabled = self
            .app
            .store()
            .mailbox()
            .receipt_emission_enabled(account_id)
            .map_err(|error| NetworkActivityError::Mailbox(Box::new(error)))?;
        let (mailbox_stored, progress) = observation.map_or((false, None), |observation| {
            // Receipts off also means this device does not display the peer's receipts. The
            // packet still shows as sent; no delivered/read evidence is projected.
            let progress = if receipts_enabled {
                observation.progress
            } else {
                match observation.progress {
                    DeliveryProgress::DELIVERED | DeliveryProgress::READ => DeliveryProgress::SENT,
                    progress => progress,
                }
            };
            (observation.ever_committed, Some(progress))
        });
        Ok(Some(LocalActivityFact::Outbox {
            status,
            received_receipt: receipts_enabled.then_some(received_receipt).flatten(),
            mailbox_stored,
            progress,
        }))
    }

    fn local_received_fact(
        &self,
        account_id: AccountId,
        record: &PacketActivityRecord,
    ) -> Result<Option<LocalActivityFact>, NetworkActivityError> {
        let Some(receipt) = self
            .app
            .store()
            .inbox()
            .lookup_activity_display_receipt(record.packet_id)?
        else {
            return Ok(None);
        };
        verify_received_receipt(account_id, record, &receipt, |manifest_id| {
            self.app
                .store()
                .manifests()
                .get_trusted(account_id, manifest_id)
        })?;
        Ok(Some(LocalActivityFact::InboxReceived))
    }
}

/// Test round #33: checks this account's receipt for `record`. It must name the record's packet
/// and delivery and verify against the own-account manifest it names (`recipient_manifest_id`,
/// which stays trusted after later manifests, so a removed device's old receipt stays valid).
/// The receiving device is bound by that signature check alone: it must be, or have been, an
/// active device of this account, so a receipt a foreign device signed is still refused. It need
/// not be the row's author, which is the sibling whose synced row this is when both devices
/// received the packet.
fn verify_received_receipt(
    account_id: AccountId,
    record: &PacketActivityRecord,
    receipt: &hub_core::receipt::Receipt,
    trusted_manifest: impl FnOnce(
        hub_core::ids::ManifestId,
    ) -> Result<
        Option<hub_core::manifest::DeviceManifest>,
        ManifestStoreError,
    >,
) -> Result<(), NetworkActivityError> {
    let unsigned = &receipt.unsigned;
    if unsigned.delivery_id != record.delivery_id
        || unsigned.delivery_revision != record.delivery_revision
        || unsigned.packet_id != record.packet_id
        || unsigned.sender_account != record.peer_account
        || unsigned.receiver_account != account_id
        || unsigned.status != ReceiptStatus::RECEIVED
    {
        return Err(NetworkActivityError::InvalidReceiptEvidence);
    }
    let manifest = trusted_manifest(unsigned.recipient_manifest_id)?
        .ok_or(NetworkActivityError::ReceiptManifestUnavailable)?;
    verify_receipt_for_manifest(receipt, &manifest)
        .map_err(|_| NetworkActivityError::InvalidReceiptEvidence)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocalActivityFact {
    Outbox {
        status: OutboxStatus,
        received_receipt: Option<OutboxReceivedReceiptIdentity>,
        /// A mailbox holds a copy of the pending delivery's newest revision (DM-7).
        mailbox_stored: bool,
        progress: Option<DeliveryProgress>,
    },
    InboxReceived,
}

/// `record` with its local delivery state. A delivery the peer acknowledged at another revision
/// than its newest shows the revision acknowledged.
fn project_record(
    owner_account: AccountId,
    record: &PacketActivityRecord,
    fact: Option<LocalActivityFact>,
) -> Result<NetworkActivityItem, NetworkActivityError> {
    if record.account_id != owner_account || record.peer_account == owner_account {
        return Err(NetworkActivityError::InvalidActivityRecord);
    }
    let (delivery_revision, packet_id) = match fact {
        Some(LocalActivityFact::Outbox {
            received_receipt: Some(receipt),
            ..
        }) => (receipt.delivery_revision, receipt.packet_id),
        _ => (record.delivery_revision, record.packet_id),
    };
    let local_delivery = match fact {
        Some(LocalActivityFact::Outbox {
            status,
            mailbox_stored,
            progress,
            ..
        }) => Some(local_delivery_details(status, mailbox_stored, progress)),
        None | Some(LocalActivityFact::InboxReceived) => None,
    };
    Ok(NetworkActivityItem {
        author_device_id: record.author_device_id,
        author_device_generation: record.author_device_generation,
        direction: record.direction,
        peer_account: record.peer_account,
        delivery_id: record.delivery_id,
        packet_id,
        delivery_revision,
        packet_kind: record.packet_kind,
        content_type: record.content_type.clone(),
        byte_count: record.byte_count,
        created_at_ms: record.created_at_ms,
        state: project_state(record.direction, fact),
        reason: project_reason(record.direction, fact),
        local_delivery,
    })
}

fn project_state(
    direction: ActivityDirection,
    fact: Option<LocalActivityFact>,
) -> NetworkActivityState {
    let Some(fact) = fact else {
        return if direction == ActivityDirection::RECEIVED {
            NetworkActivityState::Unavailable
        } else {
            NetworkActivityState::Sent
        };
    };
    let LocalActivityFact::Outbox { status, .. } = fact else {
        return NetworkActivityState::Received;
    };
    match status.state {
        OutboxState::Pending if status.attempt_count == 0 => NetworkActivityState::Pending,
        OutboxState::Pending => NetworkActivityState::Retrying,
        OutboxState::Delivered => NetworkActivityState::Received,
        OutboxState::Expired => NetworkActivityState::Expired,
        OutboxState::Cancelled | OutboxState::DeadLetter => NetworkActivityState::Failed,
    }
}

fn local_delivery_details(
    status: OutboxStatus,
    mailbox_stored: bool,
    progress: Option<DeliveryProgress>,
) -> LocalDeliveryDetails {
    let pending = status.state == OutboxState::Pending;
    LocalDeliveryDetails {
        attempt_count: status.attempt_count,
        last_attempt_at_ms: status.last_attempt_at_ms,
        next_retry_at_ms: pending.then_some(status.next_retry_at_ms),
        terminal_at_ms: status.terminal_at_ms,
        mailbox_stored: pending && mailbox_stored,
        progress,
    }
}

fn project_reason(
    direction: ActivityDirection,
    fact: Option<LocalActivityFact>,
) -> NetworkActivityReason {
    match fact {
        None if direction == ActivityDirection::RECEIVED => {
            NetworkActivityReason::LocalReceiptMissing
        }
        None => NetworkActivityReason::LocalDeliveryMissing,
        Some(LocalActivityFact::InboxReceived) => NetworkActivityReason::None,
        Some(LocalActivityFact::Outbox { status, .. }) => match status.state {
            OutboxState::Pending if status.attempt_count == 0 => NetworkActivityReason::Queued,
            OutboxState::Pending => NetworkActivityReason::ConfirmationPending,
            OutboxState::Cancelled => NetworkActivityReason::Cancelled,
            OutboxState::Expired => NetworkActivityReason::Expired,
            OutboxState::DeadLetter => NetworkActivityReason::DeliveryStopped,
            OutboxState::Delivered => NetworkActivityReason::None,
        },
    }
}

#[derive(Debug, thiserror::Error)]
pub enum NetworkActivityError {
    /// Current compact transport evidence could not be read without interpretation loss.
    #[error(transparent)]
    Mailbox(Box<hub_store::mailbox::MailboxError>),
    #[error("activity record does not belong to its account")]
    InvalidActivityRecord,
    #[error("activity revisions conflict for delivery {delivery_id:?}")]
    ConflictingDelivery { delivery_id: DeliveryId },
    #[error("local outbox status is internally inconsistent")]
    InconsistentOutbox,
    #[error("local receipt evidence is invalid")]
    InvalidReceiptEvidence,
    #[error("trusted manifest for local receipt evidence is unavailable")]
    ReceiptManifestUnavailable,
    #[error(transparent)]
    Outbox(#[from] OutboxStoreError),
    #[error(transparent)]
    Inbox(#[from] InboxStoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
}

#[cfg(test)]
mod flow_tests;
#[cfg(test)]
mod tests;
