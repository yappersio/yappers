use hub_core::{
    domain::PacketActivity,
    ids::{AccountId, DeliveryId, DeviceId, OperationId, PacketId},
    view::ActivityView,
    wire::{ActivityDirection, ContentType, PacketKind, WireVersion},
};
use hub_store::{OutboxReceivedReceiptIdentity, OutboxState, OutboxStatus};

use super::{
    LocalActivityFact, NetworkActivityError, NetworkActivityReason, NetworkActivityState,
    project_views,
};

#[test]
fn activity_reasons_distinguish_expected_wait_cancelled_stopped_and_missing_local_receipts() {
    let owner = AccountId::from_bytes([1; 32]);
    let outgoing = view(1, 0, 100, ActivityDirection::SENT);
    for (state, attempts, reason) in [
        (OutboxState::Pending, 0, NetworkActivityReason::Queued),
        (
            OutboxState::Pending,
            4,
            NetworkActivityReason::ConfirmationPending,
        ),
        (OutboxState::Cancelled, 4, NetworkActivityReason::Cancelled),
        (
            OutboxState::DeadLetter,
            4,
            NetworkActivityReason::DeliveryStopped,
        ),
        (OutboxState::Expired, 4, NetworkActivityReason::Expired),
        (OutboxState::Delivered, 4, NetworkActivityReason::None),
    ] {
        let projected = project_views(owner, std::slice::from_ref(&outgoing), |_| {
            Ok(Some(LocalActivityFact::Outbox {
                status: status(state, attempts),
                received_receipt: None,
            }))
        })
        .unwrap();
        assert_eq!(projected[0].reason, reason);
    }
    let incoming = view(2, 0, 200, ActivityDirection::RECEIVED);
    let missing = project_views(owner, &[incoming], |_| Ok(None)).unwrap();
    assert_eq!(
        missing[0].reason,
        NetworkActivityReason::LocalReceiptMissing
    );
    assert_eq!(missing[0].state, NetworkActivityState::Unavailable);
    let other_device = project_views(owner, &[outgoing], |_| Ok(None)).unwrap();
    assert_eq!(
        other_device[0].reason,
        NetworkActivityReason::LocalDeliveryMissing
    );
}

fn view(
    delivery: u8,
    revision: u32,
    created_at_ms: u64,
    direction: ActivityDirection,
) -> ActivityView {
    ActivityView {
        operation_id: OperationId::from_bytes([delivery.wrapping_add(revision as u8); 32]),
        author_device_id: DeviceId::from_bytes([delivery; 32]),
        author_device_generation: 1,
        source_seq: u64::from(revision) + 1,
        created_at_ms,
        activity: PacketActivity {
            version: WireVersion::new(),
            direction,
            peer_account: AccountId::from_bytes([9; 32]),
            delivery_id: DeliveryId::from_bytes([delivery; 16]),
            packet_id: PacketId::from_bytes([revision as u8; 32]),
            delivery_revision: revision,
            packet_kind: PacketKind::GENERIC,
            content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            byte_count: u64::from(revision) + 100,
            ext: Default::default(),
        },
    }
}

fn status(state: OutboxState, attempt_count: u32) -> OutboxStatus {
    OutboxStatus {
        state,
        attempt_count,
        next_retry_at_ms: 500,
        last_attempt_at_ms: (attempt_count > 0).then_some(400),
        terminal_at_ms: (state != OutboxState::Pending).then_some(450),
    }
}

#[test]
fn delivery_revisions_coalesce_and_sort_newest_first() {
    let owner = AccountId::from_bytes([1; 32]);
    let views = vec![
        view(1, 0, 100, ActivityDirection::SENT),
        view(2, 0, 300, ActivityDirection::RECEIVED),
        view(1, 1, 200, ActivityDirection::SENT),
    ];
    let projected = project_views(owner, &views, |_| Ok(None)).unwrap();

    assert_eq!(projected.len(), 2);
    assert_eq!(projected[0].delivery_id, DeliveryId::from_bytes([2; 16]));
    assert_eq!(projected[0].state, NetworkActivityState::Unavailable);
    assert_eq!(projected[1].delivery_revision, 1);
    assert_eq!(projected[1].state, NetworkActivityState::Sent);
}

#[test]
fn outgoing_state_comes_only_from_local_outbox_fact() {
    let owner = AccountId::from_bytes([1; 32]);
    let activity = view(1, 0, 100, ActivityDirection::SENT);
    for (fact, expected) in [
        (
            status(OutboxState::Pending, 0),
            NetworkActivityState::Pending,
        ),
        (
            status(OutboxState::Pending, 2),
            NetworkActivityState::Retrying,
        ),
        (
            status(OutboxState::Delivered, 1),
            NetworkActivityState::Received,
        ),
        (
            status(OutboxState::Expired, 2),
            NetworkActivityState::Expired,
        ),
        (
            status(OutboxState::DeadLetter, 3),
            NetworkActivityState::Failed,
        ),
        (
            status(OutboxState::Cancelled, 0),
            NetworkActivityState::Failed,
        ),
    ] {
        let projected = project_views(owner, std::slice::from_ref(&activity), |_| {
            Ok(Some(LocalActivityFact::Outbox {
                status: fact,
                received_receipt: None,
            }))
        })
        .unwrap();
        assert_eq!(projected[0].state, expected);
    }

    let without_fact = project_views(owner, &[activity], |_| Ok(None)).unwrap();
    assert_eq!(without_fact[0].state, NetworkActivityState::Sent);
}

#[test]
fn archived_receipt_selects_exact_acknowledged_revision() {
    let owner = AccountId::from_bytes([1; 32]);
    let revision_zero = view(1, 0, 100, ActivityDirection::SENT);
    let revision_one = view(1, 1, 200, ActivityDirection::SENT);
    let receipt = OutboxReceivedReceiptIdentity {
        delivery_revision: 0,
        packet_id: revision_zero.activity.packet_id,
    };

    let projected = project_views(
        owner,
        &[revision_zero.clone(), revision_one.clone()],
        |_| {
            Ok(Some(LocalActivityFact::Outbox {
                status: status(OutboxState::Delivered, 1),
                received_receipt: Some(receipt),
            }))
        },
    )
    .unwrap();

    assert_eq!(projected.len(), 1);
    assert_eq!(projected[0].delivery_revision, 0);
    assert_eq!(projected[0].packet_id, revision_zero.activity.packet_id);
    assert_ne!(projected[0].packet_id, revision_one.activity.packet_id);
    assert_eq!(projected[0].state, NetworkActivityState::Received);
}

#[test]
fn incoming_requires_local_verified_receipt_fact() {
    let owner = AccountId::from_bytes([1; 32]);
    let activity = view(1, 0, 100, ActivityDirection::RECEIVED);

    let without_fact = project_views(owner, std::slice::from_ref(&activity), |_| Ok(None)).unwrap();
    assert_eq!(without_fact[0].state, NetworkActivityState::Unavailable);

    let with_fact = project_views(owner, &[activity], |_| {
        Ok(Some(LocalActivityFact::InboxReceived))
    })
    .unwrap();
    assert_eq!(with_fact[0].state, NetworkActivityState::Received);
}

#[test]
fn conflicting_logical_delivery_fails_closed() {
    let owner = AccountId::from_bytes([1; 32]);
    let first = view(1, 0, 100, ActivityDirection::SENT);
    let mut conflict = view(1, 1, 200, ActivityDirection::SENT);
    conflict.activity.peer_account = AccountId::from_bytes([8; 32]);

    assert!(matches!(
        project_views(owner, &[first, conflict], |_| Ok(None)),
        Err(NetworkActivityError::ConflictingDelivery { .. })
    ));
}
