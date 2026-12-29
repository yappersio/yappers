//! Capacity and deadline regressions exercise the same durable transition as receipt admission.

use super::*;

#[test]
fn receipt_completion_releases_frozen_material_in_the_evidence_transaction() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, false);
    store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let tx = crate::durable_write(&store.database()).unwrap();
    let row = apply_send_evidence_in_write(
        &tx,
        key,
        SendEvidence::Device {
            peer: row.peer,
            device: DeviceId::from_bytes([4; 32]),
            generation: 1,
            read: false,
        },
    )
    .unwrap();
    assert!(row.hard_complete);
    assert_eq!(persistence::usage(&tx).unwrap().frozen_items, 0);
    assert!(
        tx.open_table(schema::MAILBOX_SEND_INNER)
            .unwrap()
            .get(key.encode().as_slice())
            .unwrap()
            .is_none()
    );
    tx.commit().unwrap();
    assert!(
        store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .is_none()
    );
}

#[test]
fn integrity_terminal_releases_material_and_refuses_a_new_freeze() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, false);
    let row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let mut stopped = row.clone();
    stopped.phase = SendPhase::INTEGRITY_BLOCKED;
    let row = store
        .mailbox()
        .transition_send(key, row.generation, &stopped)
        .unwrap();
    assert_eq!(store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
    assert!(
        store
            .mailbox()
            .freeze_send(key, row.generation, &frozen)
            .is_err()
    );
}

#[test]
fn an_authenticated_ticket_cannot_extend_frozen_custody_beyond_the_protocol_ceiling() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let packet = fixtures::packet(false);
    let draft = CompactSend::packet(
        &packet,
        PacketSendOptions {
            intent_seed: [16; 32],
            receipts_allowed: true,
        },
    )
    .unwrap();
    let inserted = store.mailbox().insert_compact_send(&draft).unwrap();
    let row = store
        .mailbox()
        .prepare_send(
            draft.key(),
            inserted.generation,
            &[fixtures::ticket(1, false, u32::MAX)],
        )
        .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let frozen = materialize_send(
        &row,
        &artifact,
        Some(fixtures::authority(&artifact)),
        2000,
        hub_core::mailbox::copy::Wake::NONE,
    )
    .unwrap();
    let row = store
        .mailbox()
        .freeze_send(draft.key(), row.generation, &frozen)
        .unwrap();
    assert_eq!(
        row.not_after,
        Some(
            2000 + hub_core::mailbox::provisioning::MAX_RETENTION_MS
                - hub_core::limits::ALLOWED_CLOCK_SKEW_MS
        )
    );
    store
        .mailbox()
        .retire_sends(row.account, row.not_after.unwrap(), None)
        .unwrap();
    assert_eq!(store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
}

#[test]
fn phone_own_history_expires_and_releases_without_a_quit_turn() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, true);
    let row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let deadline = row.not_after.unwrap();
    let page = store
        .mailbox()
        .retire_sends(key.account, deadline, None)
        .unwrap();
    assert_eq!(page.expired, 1);
    assert_eq!(store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
    assert_eq!(
        store.mailbox().load_send(key).unwrap().unwrap().row.phase,
        SendPhase::EXPIRED
    );
    let page = store
        .mailbox()
        .retire_sends(
            key.account,
            deadline + hub_core::limits::ALLOWED_CLOCK_SKEW_MS,
            None,
        )
        .unwrap();
    assert_eq!(page.removed, 1);
    assert!(store.mailbox().load_send(key).unwrap().is_none());
    assert_eq!(store.mailbox().send_pool_usage().unwrap().metadata_bytes, 0);
}

#[test]
fn retirement_commits_only_when_it_changes_a_row() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let _ = crate::take_durable_commits_for_test();
    let empty = store
        .mailbox()
        .retire_sends(AccountId::from_bytes([1; 32]), 1000, None)
        .unwrap();
    assert_eq!(empty.scanned, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    assert_eq!(
        store
            .mailbox()
            .retire_sends(AccountId::from_bytes([1; 32]), 1000, None)
            .unwrap()
            .scanned,
        0
    );
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    let (key, row, frozen) = fixtures::frozen(&store, true);
    let row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let deadline = row.not_after.unwrap();
    let _ = crate::take_durable_commits_for_test();
    let expired = store
        .mailbox()
        .retire_sends(key.account, deadline, None)
        .unwrap();
    assert_eq!(expired.expired, 1);
    assert_eq!(crate::take_durable_commits_for_test(), 1);
    drop(store);
    let reopened = crate::Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .row
            .phase,
        SendPhase::EXPIRED
    );
    let _ = crate::take_durable_commits_for_test();
    let removed = reopened
        .mailbox()
        .retire_sends(
            key.account,
            deadline + hub_core::limits::ALLOWED_CLOCK_SKEW_MS,
            None,
        )
        .unwrap();
    assert_eq!(removed.removed, 1);
    assert_eq!(crate::take_durable_commits_for_test(), 1);
    drop(reopened);
    let reopened = crate::Store::open(Some(temp.path())).unwrap();
    let _ = crate::take_durable_commits_for_test();
    let after = reopened
        .mailbox()
        .retire_sends(
            key.account,
            deadline + hub_core::limits::ALLOWED_CLOCK_SKEW_MS,
            None,
        )
        .unwrap();
    assert_eq!(after.scanned, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
}

#[test]
fn ten_thousand_sends_with_pruning_have_no_lifetime_metadata_charge() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    for batch in 0..160_u64 {
        let tx = crate::durable_write(&store.database()).unwrap();
        for index in 0..64_u64 {
            let id = batch * 64 + index + 1;
            let mut bytes = [0; 16];
            bytes[..8].copy_from_slice(&id.to_be_bytes());
            let draft = CompactSend::new(
                SendKey {
                    account: AccountId::from_bytes([1; 32]),
                    logical_id: DeliveryId::from_bytes(bytes),
                    revision: 0,
                    kind: InnerKind::PACKET,
                },
                AccountId::from_bytes([2; 32]),
                DeliveryId::from_bytes(bytes),
                0,
                [3; 32],
            )
            .unwrap();
            insert_compact_send_in_write(&tx, &draft).unwrap();
        }
        tx.commit().unwrap();
        let page = store
            .mailbox()
            .retire_sends(
                AccountId::from_bytes([1; 32]),
                2 * super::super::retirement::MAX_UNFROZEN_AGE_MS
                    + hub_core::limits::ALLOWED_CLOCK_SKEW_MS,
                None,
            )
            .unwrap();
        assert_eq!(page.removed, 64);
        assert_eq!(store.mailbox().send_pool_usage().unwrap().metadata_items, 0);
    }
}
