use hub_core::{
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    wire::{ActivityDirection, ContentType, PacketKind},
};

use super::*;

fn record(account: AccountId, index: u64, direction: ActivityDirection) -> PacketActivityRecord {
    let mut delivery = [0_u8; 16];
    delivery[8..].copy_from_slice(&index.to_be_bytes());
    PacketActivityRecord {
        account_id: account,
        direction,
        author_device_id: DeviceId::from_bytes([3; 32]),
        author_device_generation: 1,
        peer_account: AccountId::from_bytes([4; 32]),
        delivery_id: DeliveryId::from_bytes(delivery),
        packet_id: PacketId::from_bytes([5; 32]),
        delivery_revision: 0,
        packet_kind: PacketKind::GENERIC,
        content_type: ContentType::new("text/plain".to_owned()).unwrap(),
        byte_count: 100 + index,
        created_at_ms: 1_000 + index,
    }
}

fn insert_all(store: &Store, records: &[PacketActivityRecord]) {
    let write = store.database().begin_write().unwrap();
    for record in records {
        insert_in_write(&write, record).unwrap();
    }
    write.commit().unwrap();
}

#[test]
fn activity_index_drops_its_oldest_row_past_the_bound() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let other = AccountId::from_bytes([2; 32]);
    let records = (0..=MAX_PACKET_ACTIVITY_ROWS)
        .map(|index| record(account, index, ActivityDirection::SENT))
        .collect::<Vec<_>>();
    insert_all(&store, &records);
    insert_all(&store, &[record(other, 0, ActivityDirection::RECEIVED)]);

    let activity = store.packet_activity();
    assert_eq!(activity.count(account).unwrap(), MAX_PACKET_ACTIVITY_ROWS);
    assert_eq!(activity.count(other).unwrap(), 1);
    // The newest row leads; the oldest, index 0, was dropped in the write that passed the bound.
    let first = activity.page(account, None, 1).unwrap();
    assert_eq!(first.records, vec![records[records.len() - 1].clone()]);
    assert!(first.has_more);
    let last = activity
        .page(
            account,
            Some(PacketActivityCursor {
                created_at_ms: records[2].created_at_ms,
                delivery_id: records[2].delivery_id,
            }),
            MAX_PACKET_ACTIVITY_PAGE,
        )
        .unwrap();
    assert_eq!(last.records, vec![records[1].clone()]);
    assert!(!last.has_more);
    audit(&store.database()).unwrap();
}

#[test]
fn page_runs_newest_first_and_a_rewrite_keeps_one_row() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let sent = record(account, 1, ActivityDirection::SENT);
    let received = record(account, 2, ActivityDirection::RECEIVED);
    insert_all(&store, &[sent.clone(), received.clone(), sent.clone()]);

    let activity = store.packet_activity();
    let page = activity.page(account, None, 10).unwrap();
    assert_eq!(page.records, vec![received.clone(), sent.clone()]);
    assert!(!page.has_more);
    assert_eq!(activity.count(account).unwrap(), 2);
    assert!(matches!(
        activity.page(account, None, 0),
        Err(PacketActivityStoreError::InvalidLimit)
    ));
    assert!(matches!(
        activity.page(account, None, MAX_PACKET_ACTIVITY_PAGE + 1),
        Err(PacketActivityStoreError::InvalidLimit)
    ));

    let write = store.database().begin_write().unwrap();
    remove_in_write(
        &write,
        account,
        received.created_at_ms,
        received.delivery_id,
        ActivityDirection::RECEIVED,
    )
    .unwrap();
    write.commit().unwrap();
    assert_eq!(
        activity.page(account, None, 10).unwrap().records,
        vec![sent]
    );
    assert_eq!(activity.count(account).unwrap(), 1);
}

#[test]
fn a_damaged_count_is_rebuilt_from_the_rows() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    insert_all(
        &store,
        &[
            record(account, 1, ActivityDirection::SENT),
            record(account, 2, ActivityDirection::SENT),
        ],
    );
    let write = store.database().begin_write().unwrap();
    {
        let mut table = write.open_table(schema::LOCAL_PACKET_ACTIVITY).unwrap();
        write_count(&mut table, account, 7).unwrap();
        table
            .insert([9_u8; ROW_KEY_BYTES].as_slice(), b"junk".as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    assert!(audit(&store.database()).is_err());

    rebuild_counts(&store.database()).unwrap();
    audit(&store.database()).unwrap();
    assert_eq!(store.packet_activity().count(account).unwrap(), 2);
}

/// One activity row that does not decode never fails a send or receive: replacing it, or
/// evicting it as the oldest past the bound, treats it as gone.
#[test]
fn an_unreadable_row_is_replaced_or_evicted_without_failing_the_write() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let records = (0..MAX_PACKET_ACTIVITY_ROWS)
        .map(|index| record(account, index, ActivityDirection::SENT))
        .collect::<Vec<_>>();
    insert_all(&store, &records);
    let damage = |index: usize| {
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::LOCAL_PACKET_ACTIVITY)
            .unwrap()
            .insert(records[index].key().as_slice(), [7_u8; 3].as_slice())
            .unwrap();
        write.commit().unwrap();
    };
    damage(5);
    insert_all(&store, &[records[5].clone()]);
    damage(0);
    insert_all(
        &store,
        &[record(
            account,
            MAX_PACKET_ACTIVITY_ROWS,
            ActivityDirection::SENT,
        )],
    );
    let activity = store.packet_activity();
    assert_eq!(activity.count(account).unwrap(), MAX_PACKET_ACTIVITY_ROWS);
}
