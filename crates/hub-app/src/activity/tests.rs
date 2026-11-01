use hub_core::{
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    wire::{ActivityDirection, ContentType, PacketKind},
};
use hub_store::{OutboxReceivedReceiptIdentity, OutboxState, OutboxStatus, PacketActivityRecord};

use super::{
    LocalActivityFact, NetworkActivityError, NetworkActivityReason, NetworkActivityState,
    project_record,
};

const OWNER: AccountId = AccountId::from_bytes([1; 32]);

fn record(delivery: u8, revision: u32, direction: ActivityDirection) -> PacketActivityRecord {
    PacketActivityRecord {
        account_id: OWNER,
        direction,
        author_device_id: DeviceId::from_bytes([delivery; 32]),
        author_device_generation: 1,
        peer_account: AccountId::from_bytes([9; 32]),
        delivery_id: DeliveryId::from_bytes([delivery; 16]),
        packet_id: PacketId::from_bytes([revision as u8; 32]),
        delivery_revision: revision,
        packet_kind: PacketKind::GENERIC,
        content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        byte_count: u64::from(revision) + 100,
        created_at_ms: 100,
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

fn outbox(state: OutboxState, attempt_count: u32) -> Option<LocalActivityFact> {
    Some(LocalActivityFact::Outbox {
        status: status(state, attempt_count),
        received_receipt: None,
        mailbox_stored: false,
        progress: None,
    })
}

#[test]
fn activity_reasons_distinguish_expected_wait_cancelled_stopped_and_missing_local_receipts() {
    let outgoing = record(1, 0, ActivityDirection::SENT);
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
        let projected = project_record(OWNER, &outgoing, outbox(state, attempts)).unwrap();
        assert_eq!(projected.reason, reason);
    }
    let incoming = record(2, 0, ActivityDirection::RECEIVED);
    let missing = project_record(OWNER, &incoming, None).unwrap();
    assert_eq!(missing.reason, NetworkActivityReason::LocalReceiptMissing);
    assert_eq!(missing.state, NetworkActivityState::Unavailable);
    // A packet a sibling sent has no delivery state on this device.
    let other_device = project_record(OWNER, &outgoing, None).unwrap();
    assert_eq!(
        other_device.reason,
        NetworkActivityReason::LocalDeliveryMissing
    );
    assert_eq!(other_device.state, NetworkActivityState::Sent);
}

/// DM-7: a pending delivery a mailbox of the peer holds says so, so the conversation can show it
/// in the mailbox rather than as waiting for a receipt; once settled, nothing claims a copy.
#[test]
fn a_pending_delivery_a_mailbox_holds_reports_it() {
    let activity = record(1, 0, ActivityDirection::SENT);
    let stored = |state: OutboxState, mailbox_stored: bool| {
        project_record(
            OWNER,
            &activity,
            Some(LocalActivityFact::Outbox {
                status: status(state, 2),
                received_receipt: None,
                mailbox_stored,
                progress: None,
            }),
        )
        .unwrap()
        .local_delivery
        .unwrap()
        .mailbox_stored
    };
    assert!(stored(OutboxState::Pending, true));
    assert!(!stored(OutboxState::Pending, false));
    assert!(!stored(OutboxState::Delivered, true));
    assert!(!stored(OutboxState::Cancelled, true));
}

#[test]
fn outgoing_state_comes_only_from_local_outbox_fact() {
    let activity = record(1, 0, ActivityDirection::SENT);
    for (state, attempts, expected) in [
        (OutboxState::Pending, 0, NetworkActivityState::Pending),
        (OutboxState::Pending, 2, NetworkActivityState::Retrying),
        (OutboxState::Delivered, 1, NetworkActivityState::Received),
        (OutboxState::Expired, 2, NetworkActivityState::Expired),
        (OutboxState::DeadLetter, 3, NetworkActivityState::Failed),
        (OutboxState::Cancelled, 0, NetworkActivityState::Failed),
    ] {
        let projected = project_record(OWNER, &activity, outbox(state, attempts)).unwrap();
        assert_eq!(projected.state, expected);
        assert_eq!(projected.local_delivery.unwrap().attempt_count, attempts);
    }
}

#[test]
fn archived_receipt_selects_exact_acknowledged_revision() {
    let refreshed = record(1, 1, ActivityDirection::SENT);
    let acknowledged = PacketId::from_bytes([0; 32]);
    let projected = project_record(
        OWNER,
        &refreshed,
        Some(LocalActivityFact::Outbox {
            status: status(OutboxState::Delivered, 1),
            received_receipt: Some(OutboxReceivedReceiptIdentity {
                delivery_revision: 0,
                packet_id: acknowledged,
            }),
            mailbox_stored: false,
            progress: None,
        }),
    )
    .unwrap();

    assert_eq!(projected.delivery_revision, 0);
    assert_eq!(projected.packet_id, acknowledged);
    assert_eq!(projected.state, NetworkActivityState::Received);
}

#[test]
fn incoming_requires_local_verified_receipt_fact() {
    let activity = record(1, 0, ActivityDirection::RECEIVED);
    assert_eq!(
        project_record(OWNER, &activity, None).unwrap().state,
        NetworkActivityState::Unavailable
    );
    assert_eq!(
        project_record(OWNER, &activity, Some(LocalActivityFact::InboxReceived))
            .unwrap()
            .state,
        NetworkActivityState::Received
    );
}

#[test]
fn a_record_of_another_account_or_with_the_owner_as_peer_fails_closed() {
    let mut foreign = record(1, 0, ActivityDirection::SENT);
    foreign.account_id = AccountId::from_bytes([8; 32]);
    assert!(matches!(
        project_record(OWNER, &foreign, None),
        Err(NetworkActivityError::InvalidActivityRecord)
    ));
    let mut to_self = record(1, 0, ActivityDirection::SENT);
    to_self.peer_account = OWNER;
    assert!(matches!(
        project_record(OWNER, &to_self, None),
        Err(NetworkActivityError::InvalidActivityRecord)
    ));
}
