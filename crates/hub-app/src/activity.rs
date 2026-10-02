use std::{cmp::Ordering, collections::BTreeMap};

use hub_core::{
    account_view::AccountViewSnapshot,
    ids::{AccountId, DeliveryId, DeviceId, OperationId, PacketId},
    view::ActivityView,
    wire::{ActivityDirection, ContentType, PacketKind, ReceiptStatus},
};
use hub_crypto::verify_receipt_for_manifest;
use hub_store::{
    AccountViewCheckpointStoreError, InboxStoreError, ManifestStoreError,
    OutboxReceivedReceiptIdentity, OutboxState, OutboxStatus, OutboxStoreError,
};

use crate::HubApp;

mod authoring;
mod diagnostic_runtime;
mod diagnostics;
mod query;
mod recovery;
mod retention;
mod stream;

pub use authoring::{ActivityAuthoringError, ActivityPublishKind, ActivityPublishOutcome};
pub use diagnostic_runtime::LocalDiagnosticRuntime;
pub use diagnostics::LocalDiagnosticQueryError;
pub use hub_store::{
    LocalDiagnosticDirection, LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation,
    LocalDiagnosticOutcome, LocalDiagnosticProtocol, LocalDiagnosticProviderDetail,
    LocalDiagnosticRecord, LocalDiagnosticRoomSyncFailure, MAX_RECENT_LOCAL_DIAGNOSTICS,
};
pub use query::{ActivityQueryCursor, ActivityQueryError, ActivityQueryPage};
pub use recovery::{ActivityRecoveryCursor, ActivityRecoveryError, ActivityRecoveryPage};
pub use retention::{
    ActivityRetentionError, ActivityRetentionKind, ActivityRetentionOutcome,
    DEFAULT_ACTIVITY_RETENTION_DAYS,
};
pub use stream::{
    StreamActivityError, StreamActivityItem, StreamActivityObservation, StreamActivityState,
    StreamActivityTransportPath,
};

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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkActivityItem {
    pub operation_id: OperationId,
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

    pub fn current(
        &self,
        account_id: AccountId,
    ) -> Result<Vec<NetworkActivityItem>, NetworkActivityError> {
        let checkpoint = self
            .app
            .store()
            .account_views()
            .load_current_checkpoint(account_id)?
            .ok_or(NetworkActivityError::AccountViewUnavailable)?;
        project_snapshot(&checkpoint.snapshot, |view| {
            self.local_fact(account_id, view)
        })
    }

    fn local_fact(
        &self,
        account_id: AccountId,
        view: &ActivityView,
    ) -> Result<Option<LocalActivityFact>, NetworkActivityError> {
        if view.activity.direction == ActivityDirection::RECEIVED {
            return self.local_received_fact(account_id, view);
        }
        let repository = self.app.store().outbox();
        let Some(status) = repository.status(view.activity.delivery_id)? else {
            return Ok(None);
        };
        let received_receipt =
            repository.archived_received_receipt_identity(view.activity.delivery_id)?;
        let delivery = repository.get(view.activity.delivery_id)?;
        match (status.state, delivery) {
            (OutboxState::Pending, Some(delivery)) => {
                let envelope = &delivery.envelope;
                if envelope.delivery_id != view.activity.delivery_id
                    || envelope.from_account != account_id
                    || envelope.to_account != view.activity.peer_account
                    || envelope.kind != view.activity.packet_kind
                    || envelope.content_type != view.activity.content_type
                    || envelope.delivery_revision < view.activity.delivery_revision
                    || (envelope.delivery_revision == view.activity.delivery_revision
                        && envelope.packet_id != view.activity.packet_id)
                {
                    return Err(NetworkActivityError::ConflictingDelivery {
                        delivery_id: view.activity.delivery_id,
                    });
                }
                if status.attempt_count != delivery.attempt_count
                    || status.next_retry_at_ms != delivery.next_retry_at_ms
                {
                    return Err(NetworkActivityError::InconsistentOutbox);
                }
            }
            (OutboxState::Pending, None) | (_, Some(_)) => {
                return Err(NetworkActivityError::InconsistentOutbox);
            }
            (_, None) => {}
        }
        Ok(Some(LocalActivityFact::Outbox {
            status,
            received_receipt,
        }))
    }

    fn local_received_fact(
        &self,
        account_id: AccountId,
        view: &ActivityView,
    ) -> Result<Option<LocalActivityFact>, NetworkActivityError> {
        let Some(receipt) = self
            .app
            .store()
            .inbox()
            .lookup_receipt(view.activity.packet_id)?
        else {
            return Ok(None);
        };
        let unsigned = &receipt.unsigned;
        if unsigned.delivery_id != view.activity.delivery_id
            || unsigned.delivery_revision != view.activity.delivery_revision
            || unsigned.packet_id != view.activity.packet_id
            || unsigned.sender_account != view.activity.peer_account
            || unsigned.receiver_account != account_id
            || unsigned.receiving_device != view.author_device_id
            || unsigned.receiving_device_generation != view.author_device_generation
            || unsigned.status != ReceiptStatus::RECEIVED
        {
            return Err(NetworkActivityError::InvalidReceiptEvidence);
        }
        let manifest = self
            .app
            .store()
            .manifests()
            .get_trusted(account_id, unsigned.recipient_manifest_id)?
            .ok_or(NetworkActivityError::ReceiptManifestUnavailable)?;
        verify_receipt_for_manifest(&receipt, &manifest)
            .map_err(|_| NetworkActivityError::InvalidReceiptEvidence)?;
        Ok(Some(LocalActivityFact::InboxReceived))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocalActivityFact {
    Outbox {
        status: OutboxStatus,
        received_receipt: Option<OutboxReceivedReceiptIdentity>,
    },
    InboxReceived,
}

fn project_snapshot<F>(
    snapshot: &AccountViewSnapshot,
    local_status: F,
) -> Result<Vec<NetworkActivityItem>, NetworkActivityError>
where
    F: FnMut(&ActivityView) -> Result<Option<LocalActivityFact>, NetworkActivityError>,
{
    snapshot
        .validate_integrity()
        .map_err(|_| NetworkActivityError::InvalidAccountView)?;
    project_views(
        snapshot.id_body.account_id,
        snapshot.id_body.activity.as_slice(),
        local_status,
    )
}

fn project_views<F>(
    owner_account: AccountId,
    views: &[ActivityView],
    mut local_status: F,
) -> Result<Vec<NetworkActivityItem>, NetworkActivityError>
where
    F: FnMut(&ActivityView) -> Result<Option<LocalActivityFact>, NetworkActivityError>,
{
    let mut grouped = BTreeMap::<DeliveryId, Vec<ActivityView>>::new();
    for candidate in views {
        if candidate.activity.peer_account == owner_account {
            return Err(NetworkActivityError::InvalidAccountView);
        }
        let delivery_views = grouped.entry(candidate.activity.delivery_id).or_default();
        if let Some(current) = delivery_views.first() {
            require_same_delivery(current, candidate)?;
        }
        delivery_views.push(candidate.clone());
    }

    let mut items = Vec::with_capacity(grouped.len());
    for delivery_views in grouped.values() {
        let preferred_view = delivery_views
            .iter()
            .min_by(|left, right| preferred(left, right))
            .expect("activity delivery group is nonempty");
        let fact = local_status(preferred_view)?;
        let view = match fact {
            Some(LocalActivityFact::Outbox {
                received_receipt: Some(receipt),
                ..
            }) => delivery_views
                .iter()
                .find(|candidate| {
                    candidate.activity.delivery_revision == receipt.delivery_revision
                        && candidate.activity.packet_id == receipt.packet_id
                })
                .ok_or(NetworkActivityError::ConflictingDelivery {
                    delivery_id: preferred_view.activity.delivery_id,
                })?,
            _ => preferred_view,
        };
        let state = project_state(view.activity.direction, fact);
        let local_delivery = match fact {
            Some(LocalActivityFact::Outbox { status, .. }) => Some(local_delivery_details(status)),
            None | Some(LocalActivityFact::InboxReceived) => None,
        };
        items.push(NetworkActivityItem {
            operation_id: view.operation_id,
            author_device_id: view.author_device_id,
            author_device_generation: view.author_device_generation,
            direction: view.activity.direction,
            peer_account: view.activity.peer_account,
            delivery_id: view.activity.delivery_id,
            packet_id: view.activity.packet_id,
            delivery_revision: view.activity.delivery_revision,
            packet_kind: view.activity.packet_kind,
            content_type: view.activity.content_type.clone(),
            byte_count: view.activity.byte_count,
            created_at_ms: view.created_at_ms,
            state,
            reason: project_reason(view.activity.direction, fact),
            local_delivery,
        });
    }
    items.sort_by(|left, right| {
        right
            .created_at_ms
            .cmp(&left.created_at_ms)
            .then_with(|| left.delivery_id.cmp(&right.delivery_id))
    });
    Ok(items)
}

fn require_same_delivery(
    current: &ActivityView,
    candidate: &ActivityView,
) -> Result<(), NetworkActivityError> {
    let current_activity = &current.activity;
    let candidate_activity = &candidate.activity;
    let immutable_match = current_activity.direction == candidate_activity.direction
        && current_activity.peer_account == candidate_activity.peer_account
        && current_activity.packet_kind == candidate_activity.packet_kind
        && current_activity.content_type == candidate_activity.content_type;
    let same_revision_match = current_activity.delivery_revision
        != candidate_activity.delivery_revision
        || (current_activity.packet_id == candidate_activity.packet_id
            && current_activity.byte_count == candidate_activity.byte_count);
    if immutable_match && same_revision_match {
        Ok(())
    } else {
        Err(NetworkActivityError::ConflictingDelivery {
            delivery_id: current_activity.delivery_id,
        })
    }
}

fn preferred(left: &ActivityView, right: &ActivityView) -> Ordering {
    right
        .activity
        .delivery_revision
        .cmp(&left.activity.delivery_revision)
        .then_with(|| right.created_at_ms.cmp(&left.created_at_ms))
        .then_with(|| left.author_device_id.cmp(&right.author_device_id))
        .then_with(|| {
            right
                .author_device_generation
                .cmp(&left.author_device_generation)
        })
        .then_with(|| right.source_seq.cmp(&left.source_seq))
        .then_with(|| left.operation_id.cmp(&right.operation_id))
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

fn local_delivery_details(status: OutboxStatus) -> LocalDeliveryDetails {
    LocalDeliveryDetails {
        attempt_count: status.attempt_count,
        last_attempt_at_ms: status.last_attempt_at_ms,
        next_retry_at_ms: (status.state == OutboxState::Pending).then_some(status.next_retry_at_ms),
        terminal_at_ms: status.terminal_at_ms,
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
    #[error("current account view is unavailable or stale")]
    AccountViewUnavailable,
    #[error("current account view is invalid")]
    InvalidAccountView,
    #[error("activity revisions conflict for delivery {delivery_id:?}")]
    ConflictingDelivery { delivery_id: DeliveryId },
    #[error("local outbox status is internally inconsistent")]
    InconsistentOutbox,
    #[error("local receipt evidence is invalid")]
    InvalidReceiptEvidence,
    #[error("trusted manifest for local receipt evidence is unavailable")]
    ReceiptManifestUnavailable,
    #[error(transparent)]
    AccountView(#[from] AccountViewCheckpointStoreError),
    #[error(transparent)]
    Outbox(#[from] OutboxStoreError),
    #[error(transparent)]
    Inbox(#[from] InboxStoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
}

#[cfg(test)]
mod tests;
