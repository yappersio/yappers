//! Positive custody/device evidence never reopens or regresses a transport attempt.

use super::*;

#[test]
fn the_first_placement_attempt_advances_pending_to_hard_pending_then_completion() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, false);
    let row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    assert_eq!(row.phase, SendPhase::PENDING);
    let row = store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::Uncertain {
                store: StoreId::from_bytes([1; 16]),
                retry_at_ms: 172800100,
            },
        )
        .unwrap();
    assert_eq!(row.phase, SendPhase::HARD_PENDING);
    assert_eq!(row.progress, DeliveryProgress::SENDING);
    for store_id in [1, 2] {
        store
            .mailbox()
            .apply_send_evidence(
                key,
                SendEvidence::StoreCommitted {
                    store: StoreId::from_bytes([store_id; 16]),
                    observed_at_ms: 172800101,
                },
            )
            .unwrap();
    }
    let row = store.mailbox().load_send(key).unwrap().unwrap().row;
    assert_eq!(row.phase, SendPhase::HARD_COMPLETE);
    assert_eq!(row.progress, DeliveryProgress::SENT);
}

#[test]
fn sent_survives_gone_and_all_store_completion_stays_latched() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, false);
    let mut row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    row = reduce_evidence(
        &row,
        SendEvidence::StoreCommitted {
            store: StoreId::from_bytes([1; 16]),
            observed_at_ms: 172_800_001,
        },
    )
    .unwrap();
    assert_eq!(row.progress, DeliveryProgress::SENT);
    assert!(!row.hard_complete);
    row = reduce_evidence(
        &row,
        SendEvidence::StoreGone {
            store: StoreId::from_bytes([1; 16]),
            observed_at_ms: 172_800_002,
        },
    )
    .unwrap();
    assert_eq!(row.progress, DeliveryProgress::SENT);
    assert!(
        row.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .ever_committed
    );
    for store in [1, 2] {
        row = reduce_evidence(
            &row,
            SendEvidence::StoreCommitted {
                store: StoreId::from_bytes([store; 16]),
                observed_at_ms: 172_800_003,
            },
        )
        .unwrap();
    }
    assert!(row.hard_complete);
    row = reduce_evidence(
        &row,
        SendEvidence::StoreGone {
            store: StoreId::from_bytes([2; 16]),
            observed_at_ms: 172_800_004,
        },
    )
    .unwrap();
    assert!(row.hard_complete);
    assert_eq!(row.progress, DeliveryProgress::SENT);
}

#[test]
fn disabled_receipts_have_no_hidden_completion_and_late_enabled_receipt_does_not_reopen_expiry() {
    let packet = fixtures::packet(false);
    let row = CompactSend::packet(
        &packet,
        PacketSendOptions {
            intent_seed: [6; 32],
            receipts_allowed: false,
        },
    )
    .unwrap()
    .row()
    .clone();
    let evidence = SendEvidence::Device {
        peer: row.peer,
        device: DeviceId::from_bytes([4; 32]),
        generation: 1,
        read: true,
    };
    let unchanged = reduce_evidence(&row, evidence).unwrap();
    assert!(!unchanged.hard_complete);
    assert_eq!(unchanged.progress, DeliveryProgress::SENDING);
    let mut expired = row;
    expired.receipts_allowed = true;
    expired.phase = SendPhase::EXPIRED;
    let arrived = reduce_evidence(&expired, evidence).unwrap();
    assert_eq!(arrived.progress, DeliveryProgress::READ);
    assert_eq!(arrived.phase, SendPhase::PROTECTION_INCOMPLETE);
    assert_eq!(arrived.soft_pending, 0);
}

#[test]
fn receipt_winning_secondary_race_keeps_only_uncertain_status_work() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, false);
    let row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let row = reduce_evidence(
        &row,
        SendEvidence::Uncertain {
            store: StoreId::from_bytes([2; 16]),
            retry_at_ms: 172_800_020,
        },
    )
    .unwrap();
    let row = reduce_evidence(
        &row,
        SendEvidence::Device {
            peer: row.peer,
            device: DeviceId::from_bytes([4; 32]),
            generation: 1,
            read: false,
        },
    )
    .unwrap();
    assert!(row.hard_complete);
    assert_eq!(row.soft_pending, 0);
    assert!(persistence::network_work(&row));
    assert_eq!(row.due_at_ms, 172_800_020);
}

#[test]
fn altered_authority_or_regressing_progress_cannot_rewrite_a_frozen_identity() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, false);
    let committed = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let artifact = encode_canonical_body(&fixtures::packet(false)).unwrap();
    let mut authority = fixtures::authority(&artifact).decode().unwrap();
    let mut locator = authority.account.decode().unwrap();
    locator.revision += 1;
    authority.account = CanonicalBytes::from_value(&locator).unwrap();
    let variant = materialize_send(
        &row,
        &artifact,
        Some(CanonicalBytes::from_value(&authority).unwrap()),
        172_800_000,
        hub_core::mailbox::copy::Wake::NONE,
    )
    .unwrap();
    assert!(matches!(
        store
            .mailbox()
            .freeze_send(key, committed.generation, &variant),
        Err(MailboxError::ImmutableConflict)
    ));
    let advanced = store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::StoreCommitted {
                store: StoreId::from_bytes([1; 16]),
                observed_at_ms: 172_800_001,
            },
        )
        .unwrap();
    let mut regressed = advanced.clone();
    regressed.progress = DeliveryProgress::SENDING;
    assert!(matches!(
        store
            .mailbox()
            .transition_send(key, advanced.generation, &regressed),
        Err(MailboxError::Integrity(_))
    ));
    assert_eq!(
        store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .as_deref(),
        Some(frozen.inner())
    );
}
