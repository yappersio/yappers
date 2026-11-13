use super::super::keys::conversation_key;
use super::*;

fn raw_cursor(store: &Store, account: AccountId, peer: AccountId) -> Option<u64> {
    let read = store.database().begin_read().unwrap();
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)
        .unwrap();
    table
        .get(conversation_key(account, peer).as_slice())
        .unwrap()
        .map(|value| value.value())
}

#[test]
fn own_query_floor_reads_exact_prefix_without_writing_the_outgoing_cursor() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(120);
    let account = test_account(120);
    let peer = test_account(121);
    let foreign = envelope(&device, account, peer, LocalMessageDirection::Incoming, 120);
    let own = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 121);
    let later = envelope(&device, account, peer, LocalMessageDirection::Incoming, 122);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &foreign,
        &text_body("before"),
        5000,
    )
    .unwrap();
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &own,
        &text_body("own"),
        5001,
    )
    .unwrap();
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &later,
        &text_body("later"),
        5002,
    )
    .unwrap();
    assert_eq!(
        raw_cursor(&store, account, peer),
        None,
        "no new cursor row/format is written"
    );
    let own_cursor = super::super::MessageArchiveCursor {
        created_at_ms: own.created_at_ms,
        archive_seq: 2,
    };
    assert_eq!(
        store
            .message_archive()
            .page(account, peer, None, 1)
            .unwrap()
            .read_through_seq,
        Some(2),
        "own floor exists even when the own record is outside the loaded page"
    );
    assert_eq!(
        store
            .message_archive()
            .page(account, peer, Some(own_cursor), 10)
            .unwrap()
            .read_through_seq,
        Some(2),
        "historical page uses the same conversation floor"
    );
    assert!(matches!(
        store.message_archive().mark_read_through(account, peer, 2),
        Err(MessageArchiveStoreError::InvalidCursor)
    ));
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &own,
        &text_body("own"),
        5003,
    )
    .unwrap();
    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(page.read_through_seq, Some(2));
    assert_eq!(
        page.messages
            .iter()
            .filter(
                |message| message.direction() == LocalMessageDirection::Incoming
                    && message.archive_seq() > page.read_through_seq.unwrap()
            )
            .count(),
        1
    );
    drop(store);
    let reopened =
        Store::open(Some(directory.path())).expect("unchanged startup audit accepts the store");
    assert_eq!(raw_cursor(&reopened, account, peer), None);
    assert_eq!(
        reopened
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_seq,
        Some(2)
    );
}

#[test]
fn manual_incoming_cursor_and_own_floor_are_monotonic_and_isolated_by_account_and_peer() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(125);
    let account = test_account(125);
    let peer = test_account(126);
    let other_peer = test_account(127);
    let other_account = test_account(128);
    for (direction, marker) in [
        (LocalMessageDirection::Incoming, 1),
        (LocalMessageDirection::Outgoing, 2),
        (LocalMessageDirection::Incoming, 3),
    ] {
        let packet = envelope(&device, account, peer, direction, marker);
        insert(
            &store,
            &device,
            account,
            direction,
            &packet,
            &text_body("first conversation"),
            5000 + u64::from(marker),
        )
        .unwrap();
    }
    for (owner, target, marker) in [(account, other_peer, 4), (other_account, peer, 5)] {
        let packet = envelope(
            &device,
            owner,
            target,
            LocalMessageDirection::Incoming,
            marker,
        );
        insert(
            &store,
            &device,
            owner,
            LocalMessageDirection::Incoming,
            &packet,
            &text_body("unrelated"),
            5000 + u64::from(marker),
        )
        .unwrap();
        assert_eq!(
            store
                .message_archive()
                .page(owner, target, None, 10)
                .unwrap()
                .read_through_seq,
            None
        );
    }
    assert_eq!(
        store
            .message_archive()
            .mark_read_through(account, peer, 3)
            .unwrap(),
        3
    );
    assert_eq!(raw_cursor(&store, account, peer), Some(3));
    assert_eq!(
        store
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_seq,
        Some(3)
    );
    assert_eq!(
        store
            .message_archive()
            .page(account, other_peer, None, 10)
            .unwrap()
            .read_through_seq,
        None
    );
    assert_eq!(
        store
            .message_archive()
            .page(other_account, peer, None, 10)
            .unwrap()
            .read_through_seq,
        None
    );
}

#[test]
fn a_backdated_foreign_arrival_after_own_archive_sequence_stays_unread_and_clearing_the_archive_clears_the_derived_floor()
 {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(130);
    let account = test_account(130);
    let peer = test_account(131);
    let own = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 130);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &own,
        &text_body("own"),
        5000,
    )
    .unwrap();
    let mut late = envelope(&device, account, peer, LocalMessageDirection::Incoming, 131);
    late.created_at_ms = own.created_at_ms - 1000;
    refresh_packet_id(&mut late);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &late,
        &text_body("backdated foreign"),
        5001,
    )
    .unwrap();
    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(page.read_through_seq, Some(1));
    // The page follows creation time: the backdated arrival sits below the own message,
    // while its later archive sequence keeps it unread.
    assert_eq!(page.messages[0].archive_seq(), 1);
    assert_eq!(page.messages[1].archive_seq(), 2);
    assert!(page.messages[1].created_at_ms() < page.messages[0].created_at_ms());
    assert_eq!(
        store
            .message_archive()
            .clear_conversation(account, peer)
            .unwrap(),
        2
    );
    assert_eq!(
        store
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_seq,
        None
    );
}
