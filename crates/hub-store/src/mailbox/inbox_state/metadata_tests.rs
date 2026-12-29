//! Atomic receive planning never infers holding from untrusted outer identities.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
mod scan;
use crate::mailbox::schema;
use hub_core::{
    ids::PacketId,
    mailbox::{
        inbox::AckDisposition,
        storage_types::client_receive::{ClientAckRow, ClientHeldIdentity, ReceiveAckState},
    },
};

fn fixture() -> (tempfile::TempDir, crate::Store) {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    (directory, store)
}
fn held(id: u8) -> ClientHeldIdentity {
    ClientHeldIdentity {
        account: AccountId::from_bytes([1; 32]),
        peer: AccountId::from_bytes([2; 32]),
        logical_id: DeliveryId::from_bytes([id; 16]),
        revision: 1,
        kind: InnerKind::PACKET,
        packet_id: Some(PacketId::from_bytes([id; 32])),
        artifact_hash: [id; 32],
        not_after: 1000,
        received_at_ms: 1,
        ext: Default::default(),
    }
}
fn ack(row: &ClientHeldIdentity, store: u8) -> ClientAckRow {
    ClientAckRow {
        account: row.account,
        store: StoreId::from_bytes([store; 16]),
        copy_id: CopyId::from_bytes([store; 32]),
        identity: identity(
            row.account,
            row.peer,
            row.logical_id,
            row.revision,
            row.kind,
        ),
        not_after: row.not_after,
        disposition: AckDisposition::STORED,
        state: ReceiveAckState::PENDING,
        catchup_pending: false,
        ext: Default::default(),
    }
}

#[test]
fn a_held_identity_schedules_other_store_ack_without_another_get() {
    let (_directory, store) = fixture();
    let row = held(3);
    let first = ack(&row, 4);
    let second = ack(&row, 5);
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    persist_held(&write, &row).unwrap();
    persist_ack(&write, &first).unwrap();
    persist_ack(&write, &second).unwrap();
    write.commit().unwrap();
    let unknown = CopyId::from_bytes([99; 32]);
    let plan = store
        .mailbox()
        .plan_receive(row.account, second.store, &[second.copy_id, unknown])
        .unwrap();
    assert_eq!(plan.missing, vec![unknown]);
    assert_eq!(plan.acknowledgements.len(), 1);
    assert_eq!(
        plan.acknowledgements[0].decode().unwrap().copy_id,
        second.copy_id
    );
    store
        .mailbox()
        .acknowledge_entries(row.account, second.store, &plan.acknowledgements)
        .unwrap();
    assert!(
        store
            .mailbox()
            .pending_acks(row.account, second.store, 64)
            .unwrap()
            .is_empty()
    );
    let retry = store
        .mailbox()
        .plan_receive(row.account, second.store, &[second.copy_id])
        .unwrap();
    assert!(retry.missing.is_empty());
    assert!(retry.acknowledgements == plan.acknowledgements);
    assert_eq!(
        store
            .mailbox()
            .pending_acks(row.account, first.store, 64)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn no_ack_is_granted_by_an_outer_id_or_an_orphaned_stored_disposition() {
    let (_directory, store) = fixture();
    let row = held(3);
    let ack = ack(&row, 4);
    let plan = store
        .mailbox()
        .plan_receive(row.account, ack.store, &[ack.copy_id])
        .unwrap();
    assert_eq!(plan.missing, vec![ack.copy_id]);
    assert!(plan.acknowledgements.is_empty());
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    persist_ack(&write, &ack).unwrap();
    write.commit().unwrap();
    let plan = store
        .mailbox()
        .plan_receive(row.account, ack.store, &[ack.copy_id])
        .unwrap();
    assert_eq!(plan.missing, vec![ack.copy_id]);
    assert!(plan.acknowledgements.is_empty());
    assert!(plan.issues.contains(&ReceiveScanIssue::Misbound));
    assert!(
        store
            .mailbox()
            .plan_receive(row.account, ack.store, &[])
            .unwrap()
            .acknowledgements
            .is_empty()
    );
    assert!(
        store
            .mailbox()
            .pending_acks(row.account, ack.store, 64)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        store
            .mailbox()
            .queue_known_ack(row.account, ack.store, ack.copy_id),
        Err(crate::mailbox::MailboxError::Integrity(_))
    ));
}

#[test]
fn ack_read_and_confirmation_reject_misbound_local_rows() {
    let (_directory, store) = fixture();
    let row = held(3);
    let original = ack(&row, 4);
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    persist_held(&write, &row).unwrap();
    persist_ack(&write, &original).unwrap();
    let mut moved = original.clone();
    moved.store = StoreId::from_bytes([5; 16]);
    let bytes = hub_core::codec::encode_canonical_body(&moved).unwrap();
    write
        .open_table(schema::MAILBOX_RECEIVE_ACKS)
        .unwrap()
        .insert(
            ack_key(row.account, original.store, original.copy_id).as_slice(),
            bytes.as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
    let page = store
        .mailbox()
        .pending_ack_page(row.account, original.store, 64)
        .unwrap();
    assert!(page.entries.is_empty());
    assert!(page.issues.contains(&ReceiveScanIssue::Misbound));
    let entry = hub_core::codec::CanonicalBytes::from_value(&hub_core::mailbox::inbox::AckEntry {
        copy_id: original.copy_id,
        disposition: original.disposition,
        ext: Default::default(),
    })
    .unwrap();
    let outcome = store
        .mailbox()
        .acknowledge_entries(row.account, original.store, &[entry])
        .unwrap();
    assert_eq!(outcome.applied, 0);
    assert!(outcome.issues.contains(&ReceiveScanIssue::Misbound));
}

#[test]
fn not_addressed_catchup_can_settle_during_the_retained_transport_window() {
    let (_directory, store) = fixture();
    let row = held(3);
    let mut ack = ack(&row, 4);
    ack.disposition = AckDisposition::NOT_ADDRESSED;
    ack.catchup_pending = true;
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    persist_ack(&write, &ack).unwrap();
    write.commit().unwrap();
    let plan = store
        .mailbox()
        .plan_receive(row.account, ack.store, &[ack.copy_id])
        .unwrap();
    assert!(plan.missing.is_empty());
    assert_eq!(
        plan.acknowledgements[0].decode().unwrap().disposition,
        AckDisposition::NOT_ADDRESSED
    );
    let now = row.not_after + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1;
    let page = store
        .mailbox()
        .cleanup_receive(row.account, row.not_after, ReceiveCleanupCursor::default())
        .unwrap();
    assert_eq!(page.removed, 0);
    store
        .mailbox()
        .settle_receive_catchup(row.account, ack.store, &[ack.copy_id])
        .unwrap();
    let page = store
        .mailbox()
        .cleanup_receive(row.account, now, ReceiveCleanupCursor::default())
        .unwrap();
    assert_eq!(page.removed, 1);
    assert!(
        store
            .mailbox()
            .pending_acks(row.account, ack.store, 64)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn cleanup_advances_in_bounded_pages_without_removing_current_history() {
    let (_directory, store) = fixture();
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    for id in 1..=65 {
        persist_held(&write, &held(id)).unwrap();
    }
    write.commit().unwrap();
    let account = held(1).account;
    let first = store
        .mailbox()
        .cleanup_receive(account, 500_000, ReceiveCleanupCursor::default())
        .unwrap();
    assert_eq!(first.scanned, 0);
    let second = store
        .mailbox()
        .cleanup_receive(account, 500_000, first.next.unwrap())
        .unwrap();
    assert_eq!(second.scanned, 64);
    assert_eq!(second.removed, 64);
    let third = store
        .mailbox()
        .cleanup_receive(account, 500_000, second.next.unwrap())
        .unwrap();
    assert_eq!(third.removed, 1);
    assert!(third.next.is_none());
    let read = database.begin_read().unwrap();
    use redb::{ReadableDatabase, ReadableTableMetadata};
    assert_eq!(
        read.open_table(schema::MAILBOX_RECEIVE_IDENTITIES)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
}

/// MC-2: one peer's held identities stop at its share of the receive metadata, with a
/// peer-share refusal that pauses nobody else; another peer is still held, and expiry gives the
/// share back.
#[test]
fn one_peer_fills_only_its_own_share_of_the_receive_metadata() {
    let (_directory, store) = fixture();
    let database = store.database();
    let flooder = |id: u32| {
        let mut row = held(7);
        let mut logical = [7_u8; 16];
        logical[..4].copy_from_slice(&id.to_be_bytes());
        row.logical_id = DeliveryId::from_bytes(logical);
        row
    };
    let share = storage::RECEIVE.rows / 8;
    let write = crate::durable_write(&database).unwrap();
    for id in 0..share {
        persist_received_held(&write, &flooder(id)).unwrap();
    }
    assert!(matches!(
        persist_received_held(&write, &flooder(share)),
        Err(super::super::MailboxError::Capacity(
            super::super::MailboxPool::PeerShare
        ))
    ));
    let mut other = held(9);
    other.peer = AccountId::from_bytes([3; 32]);
    assert!(persist_received_held(&write, &other).unwrap());
    write.commit().unwrap();
    // Expiry gives the flooder's share back.
    let account = held(7).account;
    let mut cursor = Some(ReceiveCleanupCursor::default());
    while let Some(next) = cursor {
        cursor = store
            .mailbox()
            .cleanup_receive(account, 500_000, next)
            .unwrap()
            .next;
    }
    let write = crate::durable_write(&database).unwrap();
    assert!(persist_received_held(&write, &flooder(share)).unwrap());
}

/// MC-2: a confirmed REJECTED ACK leaves the receive metadata at once.
#[test]
fn a_confirmed_rejected_ack_frees_its_row() {
    let (_directory, store) = fixture();
    let row = held(3);
    let mut rejected = ack(&row, 4);
    rejected.disposition = AckDisposition::REJECTED;
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    persist_ack(&write, &rejected).unwrap();
    write.commit().unwrap();
    let pending = store
        .mailbox()
        .pending_acks(row.account, rejected.store, 64)
        .unwrap();
    assert_eq!(pending.len(), 1);
    store
        .mailbox()
        .acknowledge_entries(row.account, rejected.store, &pending)
        .unwrap();
    use redb::ReadableDatabase;
    let read = database.begin_read().unwrap();
    assert!(
        read.open_table(schema::MAILBOX_RECEIVE_ACKS)
            .unwrap()
            .get(ack_key(row.account, rejected.store, rejected.copy_id).as_slice())
            .unwrap()
            .is_none()
    );
    assert!(
        read.open_table(schema::MAILBOX_RECEIVE_USAGE)
            .unwrap()
            .get(storage::RECEIVE.key)
            .unwrap()
            .is_none(),
        "the device-wide pool is empty again"
    );
    drop(read);
    // A2: the store lists the copy again; its tombstone answers with the same ACK, no GET.
    let relisted = store
        .mailbox()
        .plan_receive(row.account, rejected.store, &[rejected.copy_id])
        .unwrap();
    assert!(relisted.missing.is_empty());
    assert!(relisted.acknowledgements == pending);
}

/// A peer's share keeps its usage row while either counter is non-zero: a byte count that
/// reaches zero must not reset the row count and let the share grow past its row cap.
#[test]
fn a_peer_share_keeps_its_rows_until_both_counters_are_zero() {
    let (_directory, store) = fixture();
    let row = held(7);
    store
        .mailbox()
        .set_peer_share_for_test(row.account, row.peer, 2, 10);
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    storage::release_peer_share(&write, row.account, row.peer, 20, 0).unwrap();
    write.commit().unwrap();

    use redb::ReadableDatabase;
    let read = database.begin_read().unwrap();
    let (limit, key) = storage::peer_share(row.account, row.peer);
    let usage = read
        .open_table(limit.usage)
        .unwrap()
        .get(key.as_slice())
        .unwrap()
        .unwrap();
    let usage = hub_core::codec::decode_canonical_body::<
        hub_core::mailbox::storage_types::client_receive::ClientReceiveUsage,
    >(usage.value())
    .unwrap();
    assert_eq!((usage.rows, usage.bytes), (1, 0));
}

/// MC-2: an own-history identity naming the same peer was charged to the device pool alone, so
/// its expiry gives nothing back to that peer's share.
#[test]
fn an_own_history_identity_does_not_release_its_peers_share() {
    let (_directory, store) = fixture();
    let database = store.database();
    let received = |id: u32| {
        let mut row = held(7);
        let mut logical = [7_u8; 16];
        logical[..4].copy_from_slice(&id.to_be_bytes());
        row.logical_id = DeliveryId::from_bytes(logical);
        row.not_after = u64::MAX / 2;
        row
    };
    let share = storage::RECEIVE.rows / 8;
    let write = crate::durable_write(&database).unwrap();
    for id in 0..share {
        persist_received_held(&write, &received(id)).unwrap();
    }
    let mut own = held(8);
    own.kind = InnerKind::OWN_HISTORY;
    assert!(persist_held(&write, &own).unwrap());
    write.commit().unwrap();
    let mut cursor = Some(ReceiveCleanupCursor::default());
    while let Some(next) = cursor {
        cursor = store
            .mailbox()
            .cleanup_receive(own.account, 500_000, next)
            .unwrap()
            .next;
    }
    let write = crate::durable_write(&database).unwrap();
    assert!(
        matches!(
            persist_received_held(&write, &received(share)),
            Err(super::super::MailboxError::Capacity(
                super::super::MailboxPool::PeerShare
            ))
        ),
        "the peer's share is still full"
    );
}

#[test]
fn receive_cleanup_commits_only_when_it_removes_a_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let write = crate::durable_write(&store.database()).unwrap();
    persist_held(&write, &held(3)).unwrap();
    write.commit().unwrap();
    let account = held(3).account;
    let _ = crate::take_durable_commits_for_test();
    let first = store
        .mailbox()
        .cleanup_receive(account, 500_000, ReceiveCleanupCursor::default())
        .unwrap();
    assert_eq!(first.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    let kept = store
        .mailbox()
        .cleanup_receive(account, 1000, first.next.unwrap())
        .unwrap();
    assert_eq!(kept.scanned, 1);
    assert_eq!(kept.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    let _ = crate::take_durable_commits_for_test();
    let page = store
        .mailbox()
        .cleanup_receive(account, 500_000, ReceiveCleanupCursor::default())
        .unwrap();
    assert_eq!(page.removed, 0);
    let removed = store
        .mailbox()
        .cleanup_receive(account, 500_000, page.next.unwrap())
        .unwrap();
    assert_eq!(removed.removed, 1);
    assert_eq!(crate::take_durable_commits_for_test(), 1);
    drop(store);
    let reopened = crate::Store::open(Some(directory.path())).unwrap();
    let _ = crate::take_durable_commits_for_test();
    let after = reopened
        .mailbox()
        .cleanup_receive(account, 500_000, ReceiveCleanupCursor::default())
        .unwrap();
    assert_eq!(after.scanned, 0);
    assert_eq!(after.removed, 0);
    let identities = reopened
        .mailbox()
        .cleanup_receive(account, 500_000, after.next.unwrap())
        .unwrap();
    assert_eq!(identities.scanned, 0);
    assert_eq!(identities.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
}

#[test]
fn receive_catchup_settlement_commits_only_when_a_row_changes() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let row = held(3);
    let mut pending = ack(&row, 4);
    pending.catchup_pending = true;
    let write = crate::durable_write(&store.database()).unwrap();
    persist_ack(&write, &pending).unwrap();
    write.commit().unwrap();
    let _ = crate::take_durable_commits_for_test();
    store
        .mailbox()
        .settle_receive_catchup(row.account, pending.store, &[pending.copy_id])
        .unwrap();
    assert_eq!(crate::take_durable_commits_for_test(), 1);
    let _ = crate::take_durable_commits_for_test();
    store
        .mailbox()
        .settle_receive_catchup(row.account, pending.store, &[pending.copy_id])
        .unwrap();
    assert_eq!(crate::take_durable_commits_for_test(), 0);
}
