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
