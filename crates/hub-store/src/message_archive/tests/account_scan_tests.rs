use super::*;

#[test]
fn cold_account_scan_is_bounded_isolated_incremental_and_preserves_sealed_rows_on_restart() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(1);
    let own = test_account(1);
    let other = test_account(2);
    let peer = test_account(3);
    let mut expected = Vec::new();
    for marker in 1..=5 {
        let packet = envelope(&device, own, peer, LocalMessageDirection::Outgoing, marker);
        insert(
            &store,
            &device,
            own,
            LocalMessageDirection::Outgoing,
            &packet,
            &text_body("cold source"),
            1_000 + u64::from(marker),
        )
        .unwrap();
        expected.push(
            store
                .message_archive()
                .message(own, packet.delivery_id)
                .unwrap()
                .unwrap(),
        );
    }
    let foreign = envelope(&device, other, peer, LocalMessageDirection::Outgoing, 9);
    insert(
        &store,
        &device,
        other,
        LocalMessageDirection::Outgoing,
        &foreign,
        &text_body("different account"),
        1_009,
    )
    .unwrap();
    let mut cursor = None;
    let mut collected = Vec::new();
    loop {
        let (page, next) = store
            .message_archive()
            .scan_account_page(own, cursor, 2)
            .unwrap();
        assert!(page.len() <= 2);
        assert!(page.iter().all(|row| row.account_id() == own));
        collected.extend(page);
        cursor = next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        collected, expected,
        "original sealed records and device/peer/delivery bindings are unchanged"
    );
    let tail = envelope(&device, own, peer, LocalMessageDirection::Outgoing, 6);
    insert(
        &store,
        &device,
        own,
        LocalMessageDirection::Outgoing,
        &tail,
        &text_body("incremental tail"),
        1_010,
    )
    .unwrap();
    let (page, next) = store
        .message_archive()
        .scan_account_page(own, Some(expected.last().unwrap().archive_seq()), 2)
        .unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].delivery_id(), tail.delivery_id);
    assert_eq!(next, None);
    assert!(matches!(
        store.message_archive().scan_account_page(own, Some(0), 2),
        Err(MessageArchiveStoreError::InvalidCursor)
    ));
    assert!(matches!(
        store.message_archive().scan_account_page(own, None, 101),
        Err(MessageArchiveStoreError::InvalidPage)
    ));
    assert_eq!(
        store
            .message_archive()
            .scan_account_page(own, Some(u64::MAX), 2)
            .unwrap(),
        (Vec::new(), None)
    );
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .message_archive()
            .scan_account_page(own, None, 2)
            .unwrap()
            .0,
        expected[..2]
    );
}
