mod account_scan_tests;

use std::fs;

#[path = "cr11_tests.rs"]
mod cr11_tests;

#[path = "cr11_correctness_tests.rs"]
mod cr11_correctness_tests;

use hub_core::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    content::ContentFileName,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_REPLY_CONTENT_TYPE,
        DirectMessageAttachment, DirectMessageAttachments, DirectMessageAttachmentsText,
        DirectMessageContentKey, DirectMessageReply, DirectMessageText,
    },
    ids::{
        AccountId, CiphertextBlobHash, ContentId, DeliveryId, DeviceId, EncryptionKeyId,
        ManifestId, PacketId,
    },
    packet::{
        PacketCiphertext, PacketEnvelope, RecipientKeySlot, RecipientKeySlots, derive_packet_id,
    },
    wire::{
        ContentType, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite, PacketKind, PacketNonce,
        PayloadClass, WireVersion, WrappedKeyCiphertext,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropyError, EntropySource, LocalMessageDirection, open_local_message,
    open_local_message_body,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

use super::{
    admission::insert_in_write_with_limits,
    insert_in_write,
    keys::record_key,
    model::{
        ArchiveLimits, ArchivedMessageBody, MAX_MESSAGE_ARCHIVE_BYTES, MAX_MESSAGE_ARCHIVE_RECORDS,
        MAX_MESSAGES_PER_CONVERSATION, MESSAGE_ARCHIVE_CONTENT_TYPE, MESSAGE_ARCHIVE_RETENTION_MS,
        MessageArchiveInsertOutcome, MessageArchiveStoreError,
    },
};

#[test]
fn message_archive_roundtrip_and_restart_audit() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(1);
    let account = test_account(1);
    let peer = test_account(2);
    let outgoing = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 1);
    let incoming = envelope(&device, account, peer, LocalMessageDirection::Incoming, 2);

    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &outgoing,
            b"hello out",
            1_000
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 1 }
    );
    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &incoming,
            b"hello in",
            1_001
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 2 }
    );

    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(page.messages.len(), 2);
    assert_eq!(page.messages[0].archive_seq(), 2);
    assert_eq!(open(&device, &page.messages[0]), "hello in");
    assert_eq!(open(&device, &page.messages[1]), "hello out");
    assert_eq!(
        store
            .message_archive()
            .usage(account, peer)
            .unwrap()
            .conversation_messages,
        2
    );

    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    let page = reopened
        .message_archive()
        .page(account, peer, None, 1)
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].archive_seq(), 2);
    assert_eq!(page.next_before, Some(page.messages[0].cursor()));
    let older = reopened
        .message_archive()
        .page(account, peer, page.next_before, 1)
        .unwrap();
    assert_eq!(open(&device, &older.messages[0]), "hello out");
}

#[test]
fn message_archive_plaintext_is_absent_from_database_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(3);
    let account = test_account(3);
    let peer = test_account(4);
    let plaintext = b"archive plaintext sentinel 7f3d20c1";
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 3);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &packet,
        plaintext,
        2_000,
    )
    .unwrap();
    let database_path = store.database_path();
    drop(store);

    let bytes = fs::read(database_path).unwrap();
    assert!(
        !bytes
            .windows(plaintext.len())
            .any(|window| window == plaintext)
    );
}

#[test]
fn message_archive_rejects_wrong_carrier_content_and_device() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(5);
    let other_device = test_device(6);
    let account = test_account(5);
    let peer = test_account(6);
    let mut packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 5);

    packet.kind = PacketKind::FRIEND_DECISION;
    refresh_packet_id(&mut packet);
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"body",
            3_000
        ),
        Err(MessageArchiveStoreError::InvalidEnvelope)
    ));

    packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 6);
    packet.payload_class = PayloadClass::SESSION_CONTROL;
    refresh_packet_id(&mut packet);
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"body",
            3_001
        ),
        Err(MessageArchiveStoreError::InvalidEnvelope)
    ));

    packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 7);
    packet.content_type = ContentType::new("text/plain;charset=utf-8".to_owned()).unwrap();
    refresh_packet_id(&mut packet);
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"body",
            3_002
        ),
        Err(MessageArchiveStoreError::InvalidEnvelope)
    ));

    packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 8);
    assert!(matches!(
        insert(
            &store,
            &other_device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"body",
            3_003
        ),
        Err(MessageArchiveStoreError::WrongDevice)
    ));
}

#[test]
fn message_archive_deduplicates_exactly_and_conflicts_fail_closed() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(9);
    let account = test_account(9);
    let peer = test_account(10);
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 9);

    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"same",
            4_000
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 1 }
    ));
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"same",
            4_100
        )
        .unwrap(),
        MessageArchiveInsertOutcome::AlreadyPresent { archive_seq: 1 }
    ));
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"different",
            4_100
        ),
        Err(MessageArchiveStoreError::DeliveryConflict)
    ));
    assert_eq!(
        store
            .message_archive()
            .usage(account, peer)
            .unwrap()
            .total_messages,
        1
    );
}

#[test]
fn message_archive_retention_count_conversation_and_byte_eviction() {
    assert_eq!(MAX_MESSAGE_ARCHIVE_RECORDS, 50_000);
    assert_eq!(MAX_MESSAGE_ARCHIVE_BYTES, 128 * 1024 * 1024);
    assert_eq!(MAX_MESSAGES_PER_CONVERSATION, 10_000);
    assert_eq!(MESSAGE_ARCHIVE_RETENTION_MS, 90 * 24 * 60 * 60 * 1_000);

    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(11);
    let account = test_account(11);
    let peer = test_account(12);
    let limits = ArchiveLimits {
        total_records: 10,
        total_bytes: MAX_MESSAGE_ARCHIVE_BYTES,
        conversation_records: 2,
        retention_ms: 100,
    };
    for (marker, admitted) in [(11, 1_000), (12, 900), (13, 1_010)] {
        let packet = envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Outgoing,
            marker,
        );
        insert_with_limits(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"bounded",
            admitted,
            limits,
        )
        .unwrap();
    }
    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(
        page.messages
            .iter()
            .map(|message| message.archive_seq())
            .collect::<Vec<_>>(),
        vec![3, 2]
    );
    assert_eq!(page.messages[1].admitted_at_ms(), 1_000);

    let aged = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 14);
    insert_with_limits(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &aged,
        b"bounded",
        1_101,
        limits,
    )
    .unwrap();
    let retained = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(
        retained
            .messages
            .iter()
            .map(|message| message.archive_seq())
            .collect::<Vec<_>>(),
        vec![4, 3]
    );

    let peer_two = test_account(13);
    let first = envelope(
        &device,
        account,
        peer_two,
        LocalMessageDirection::Outgoing,
        15,
    );
    insert_with_limits(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &first,
        b"byte cap",
        1_102,
        limits,
    )
    .unwrap();
    let one_record_bytes = store
        .message_archive()
        .usage(account, peer_two)
        .unwrap()
        .conversation_encoded_bytes;
    let byte_limits = ArchiveLimits {
        total_records: 10,
        total_bytes: one_record_bytes * 2 - 1,
        conversation_records: 10,
        retention_ms: 10_000,
    };
    let second = envelope(
        &device,
        account,
        test_account(14),
        LocalMessageDirection::Outgoing,
        16,
    );
    insert_with_limits(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &second,
        b"byte cap",
        1_103,
        byte_limits,
    )
    .unwrap();
    assert_eq!(
        store
            .message_archive()
            .usage(account, peer_two)
            .unwrap()
            .conversation_messages,
        0
    );

    let count_directory = tempfile::tempdir().unwrap();
    let count_store = Store::open(Some(count_directory.path())).unwrap();
    let count_limits = ArchiveLimits {
        total_records: 2,
        total_bytes: MAX_MESSAGE_ARCHIVE_BYTES,
        conversation_records: 10,
        retention_ms: 10_000,
    };
    for marker in 20..=22 {
        let packet = envelope(
            &device,
            account,
            test_account(marker),
            LocalMessageDirection::Outgoing,
            marker,
        );
        insert_with_limits(
            &count_store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"count",
            2_000 + u64::from(marker),
            count_limits,
        )
        .unwrap();
    }
    assert_eq!(
        count_store
            .message_archive()
            .usage(account, test_account(22))
            .unwrap()
            .total_messages,
        2
    );
    assert!(
        count_store
            .message_archive()
            .page(account, test_account(20), None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn message_archive_clear_preserves_unrelated_conversations() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(30);
    let account = test_account(30);
    let peer_a = test_account(31);
    let peer_b = test_account(32);
    for (peer, marker) in [(peer_a, 30), (peer_a, 31), (peer_b, 32)] {
        let packet = envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Outgoing,
            marker,
        );
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"kept sealed",
            3_000 + u64::from(marker),
        )
        .unwrap();
    }
    assert_eq!(
        store
            .message_archive()
            .clear_conversation(account, peer_a)
            .unwrap(),
        2
    );
    assert!(
        store
            .message_archive()
            .page(account, peer_a, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
    assert_eq!(
        store
            .message_archive()
            .page(account, peer_b, None, 10)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(
        store
            .message_archive()
            .usage(account, peer_b)
            .unwrap()
            .total_messages,
        1
    );
}

#[test]
fn message_archive_read_cursor_is_incoming_and_monotonic() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(40);
    let account = test_account(40);
    let peer = test_account(41);
    for marker in [40, 41] {
        let packet = envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Incoming,
            marker,
        );
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &packet,
            b"incoming",
            4_000 + u64::from(marker),
        )
        .unwrap();
    }
    assert_eq!(
        store
            .message_archive()
            .mark_read_through(account, peer, 2)
            .unwrap(),
        2
    );
    assert_eq!(
        store
            .message_archive()
            .mark_read_through(account, peer, 1)
            .unwrap(),
        2
    );
    assert_eq!(
        store
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_seq,
        Some(2)
    );

    let outgoing = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 42);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &outgoing,
        b"outgoing",
        4_100,
    )
    .unwrap();
    assert!(matches!(
        store.message_archive().mark_read_through(account, peer, 3),
        Err(MessageArchiveStoreError::InvalidCursor)
    ));
}

#[test]
fn message_archive_eviction_below_read_cursor_preserves_it() {
    assert_cursor_after_eviction(2, Some(2), 1);
}

#[test]
fn message_archive_eviction_at_read_cursor_removes_it() {
    assert_cursor_after_eviction(1, None, 2);
}

fn assert_cursor_after_eviction(cursor: u64, expected: Option<u64>, unread: usize) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(45);
    let account = test_account(45);
    let peer = test_account(46);
    let limits = ArchiveLimits {
        total_records: 2,
        total_bytes: MAX_MESSAGE_ARCHIVE_BYTES,
        conversation_records: 2,
        retention_ms: MESSAGE_ARCHIVE_RETENTION_MS,
    };
    for marker in 1..=3 {
        if marker == 3 {
            store
                .message_archive()
                .mark_read_through(account, peer, cursor)
                .unwrap();
        }
        let packet = envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Incoming,
            marker,
        );
        insert_with_limits(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &packet,
            b"incoming",
            4_000 + u64::from(marker),
            limits,
        )
        .unwrap();
    }
    drop(store);
    let reopened = Store::open(Some(directory.path())).expect("cursor passes startup audit");
    let page = reopened
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(page.read_through_seq, expected);
    assert_eq!(page.messages.len(), 2);
    assert_eq!(
        page.messages
            .iter()
            .filter(|message| message.archive_seq() > expected.unwrap_or(0))
            .count(),
        unread
    );
}

#[test]
fn message_archive_startup_corruption_fails_closed() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(50);
    let account = test_account(50);
    let peer = test_account(51);
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 50);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &packet,
        b"corrupt me",
        5_000,
    )
    .unwrap();

    let write = store.database().begin_write().unwrap();
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS).unwrap();
    let (key, mut value) = {
        let (key, value) = table.iter().unwrap().next().unwrap().unwrap();
        (key.value().to_vec(), value.value().to_vec())
    };
    value[0] ^= 0xFF;
    table.insert(key.as_slice(), value.as_slice()).unwrap();
    drop(table);
    write.commit().unwrap();
    drop(store);

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt(_))
    ));
}

/// Test round 1, T20: a DM reply archives its text and the delivery it
/// answers; a DM that answers nothing keeps the record layout it always had,
/// and both survive the startup audit.
#[test]
fn message_archive_keeps_a_reply_target_beside_plain_records() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(21);
    let account = test_account(21);
    let peer = test_account(22);
    let original = envelope(&device, account, peer, LocalMessageDirection::Incoming, 21);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &original,
        b"lunch?",
        5_000,
    )
    .unwrap();
    let reply = reply_envelope(&device, account, peer, LocalMessageDirection::Outgoing, 22);
    let body = reply_body(original.delivery_id, "on my way");
    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &reply,
            &body,
            5_001
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 2 }
    );

    let versions = {
        let read = store.database().begin_read().unwrap();
        let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS).unwrap();
        [1, 2].map(|archive_seq| {
            let record = records
                .get(record_key(account, archive_seq).as_slice())
                .unwrap()
                .unwrap();
            [record.value()[0], record.value()[1]]
        })
    };
    assert_eq!(versions, [[0, 1], [0, 2]]);

    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();
    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(page.messages[0].reply_to(), Some(original.delivery_id));
    assert_eq!(open(&device, &page.messages[0]), "on my way");
    assert_eq!(page.messages[1].reply_to(), None);
    assert_eq!(open(&device, &page.messages[1]), "lunch?");

    let found = store
        .message_archive()
        .message(account, original.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(found.archive_seq(), 1);
    assert_eq!(found.peer_account_id(), peer);
    assert!(
        store
            .message_archive()
            .message(account, DeliveryId::from_bytes([0x5a; 16]))
            .unwrap()
            .is_none()
    );
}

#[test]
fn message_archive_refuses_malformed_or_conflicting_replies() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(23);
    let account = test_account(23);
    let peer = test_account(24);
    let reply = reply_envelope(&device, account, peer, LocalMessageDirection::Outgoing, 23);
    let insert_reply = |plaintext: &[u8]| {
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &reply,
            plaintext,
            6_000,
        )
    };

    assert!(matches!(
        insert_reply(b"not a reply body"),
        Err(MessageArchiveStoreError::InvalidPlaintext)
    ));
    assert!(matches!(
        insert_reply(&reply_body(reply.delivery_id, "answers itself")),
        Err(MessageArchiveStoreError::InvalidPlaintext)
    ));
    let target = DeliveryId::from_bytes([0x31; 16]);
    assert!(matches!(
        insert_reply(&reply_body(target, "first")).unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 1 }
    ));
    assert!(matches!(
        insert_reply(&reply_body(target, "first")).unwrap(),
        MessageArchiveInsertOutcome::AlreadyPresent { archive_seq: 1 }
    ));
    assert!(matches!(
        insert_reply(&reply_body(DeliveryId::from_bytes([0x32; 16]), "first")),
        Err(MessageArchiveStoreError::DeliveryConflict)
    ));
}

#[test]
fn message_archive_pages_around_a_delivery() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(25);
    let account = test_account(25);
    let peer = test_account(26);
    let other_peer = test_account(27);
    let mut deliveries = Vec::new();
    for marker in 1..=7_u8 {
        let packet = envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Outgoing,
            marker,
        );
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"message",
            7_000 + u64::from(marker),
        )
        .unwrap();
        deliveries.push(packet.delivery_id);
    }
    let elsewhere = envelope(
        &device,
        account,
        other_peer,
        LocalMessageDirection::Outgoing,
        40,
    );
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &elsewhere,
        b"elsewhere",
        7_100,
    )
    .unwrap();
    let archive = store.message_archive();
    let sequences = |page: &super::MessageArchivePage| {
        page.messages
            .iter()
            .map(super::ArchivedMessage::archive_seq)
            .collect::<Vec<_>>()
    };

    let (page, has_newer) = archive
        .page_around(account, peer, deliveries[2], 4)
        .unwrap()
        .unwrap();
    assert_eq!(sequences(&page), [5, 4, 3, 2]);
    assert_eq!(page.next_before, Some(page.messages[3].cursor()));
    assert!(has_newer);

    let (page, has_newer) = archive
        .page_around(account, peer, deliveries[5], 4)
        .unwrap()
        .unwrap();
    assert_eq!(sequences(&page), [7, 6, 5, 4]);
    assert!(!has_newer);

    assert!(
        archive
            .page_around(account, peer, elsewhere.delivery_id, 4)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        archive.page_around(account, peer, deliveries[0], 0),
        Err(MessageArchiveStoreError::InvalidPage)
    ));
}

/// Test round 1, T29h: a DM that carries files archives its whole canonical
/// body sealed as a body, beside its reply target, under record versions of
/// its own that survive the startup audit; the same delivery again is a
/// duplicate, and a different body under it a conflict.
#[test]
fn message_archive_seals_an_attachments_body_beside_its_reply_target() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(28);
    let account = test_account(28);
    let peer = test_account(29);
    let files = attachments_envelope(&device, account, peer, LocalMessageDirection::Incoming, 28);
    let body = attachments_body(None, "photos", 1);
    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &files,
            &body,
            8_000
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 1 }
    );
    let reply = attachments_envelope(&device, account, peer, LocalMessageDirection::Outgoing, 29);
    let answer = attachments_body(Some(files.delivery_id), "", 2);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &reply,
        &answer,
        8_001,
    )
    .unwrap();

    let versions = {
        let read = store.database().begin_read().unwrap();
        let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS).unwrap();
        [1, 2].map(|archive_seq| {
            let record = records
                .get(record_key(account, archive_seq).as_slice())
                .unwrap()
                .unwrap();
            [record.value()[0], record.value()[1]]
        })
    };
    assert_eq!(versions, [[0, 3], [0, 4]]);

    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();
    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    for (message, expected, reply_to) in [
        (&page.messages[0], &answer, Some(files.delivery_id)),
        (&page.messages[1], &body, None),
    ] {
        assert_eq!(message.body(), ArchivedMessageBody::Attachments);
        assert_eq!(message.reply_to(), reply_to);
        let binding = message.binding(&device).unwrap();
        assert_eq!(
            &open_local_message_body(&device, &binding, message.sealed()).unwrap(),
            expected
        );
        assert!(open_local_message(&device, &binding, message.sealed()).is_err());
    }

    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &files,
            &body,
            8_002
        )
        .unwrap(),
        MessageArchiveInsertOutcome::AlreadyPresent { archive_seq: 1 }
    );
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &files,
            &attachments_body(None, "photos", 3),
            8_003
        ),
        Err(MessageArchiveStoreError::DeliveryConflict)
    ));
}

#[test]
fn message_archive_refuses_malformed_attachments_bodies() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(30);
    let account = test_account(30);
    let peer = test_account(31);
    let files = attachments_envelope(&device, account, peer, LocalMessageDirection::Outgoing, 30);
    let insert_files = |plaintext: &[u8]| {
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &files,
            plaintext,
            9_000,
        )
    };
    assert!(matches!(
        insert_files(b"not an attachments body"),
        Err(MessageArchiveStoreError::InvalidPlaintext)
    ));
    assert!(matches!(
        insert_files(&attachments_body(Some(files.delivery_id), "", 1)),
        Err(MessageArchiveStoreError::InvalidPlaintext)
    ));
}

fn attachments_envelope(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    peer_account_id: AccountId,
    direction: LocalMessageDirection,
    marker: u8,
) -> PacketEnvelope {
    let mut files = envelope(device, account_id, peer_account_id, direction, marker);
    files.content_type =
        ContentType::new(DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE.to_owned()).unwrap();
    refresh_packet_id(&mut files);
    files
}

fn attachments_body(reply_to: Option<DeliveryId>, text: &str, marker: u8) -> Vec<u8> {
    encode_canonical_body(&DirectMessageAttachments {
        version: WireVersion::new(),
        reply_to,
        text: DirectMessageAttachmentsText::new(text.to_owned()).unwrap(),
        attachments: BoundedVec::new(vec![DirectMessageAttachment {
            content_id: ContentId::from_bytes([marker; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([marker; 32]),
            ciphertext_bytes: 400,
            plaintext_bytes: 100,
            content_key: DirectMessageContentKey::from_bytes([marker; 32]),
            file_name: ContentFileName::new("photo.png".to_owned()).unwrap(),
            media_type: ContentType::new("image/png".to_owned()).unwrap(),
            provider_device_id: DeviceId::from_bytes([marker; 32]),
            provider_device_generation: 1,
        }])
        .unwrap(),
    })
    .unwrap()
}

fn reply_envelope(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    peer_account_id: AccountId,
    direction: LocalMessageDirection,
    marker: u8,
) -> PacketEnvelope {
    let mut reply = envelope(device, account_id, peer_account_id, direction, marker);
    reply.content_type = ContentType::new(DIRECT_MESSAGE_REPLY_CONTENT_TYPE.to_owned()).unwrap();
    refresh_packet_id(&mut reply);
    reply
}

fn reply_body(reply_to: DeliveryId, text: &str) -> Vec<u8> {
    encode_canonical_body(&DirectMessageReply {
        version: WireVersion::new(),
        reply_to,
        text: DirectMessageText::new(text.to_owned()).unwrap(),
    })
    .unwrap()
}

fn insert(
    store: &Store,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    envelope: &PacketEnvelope,
    plaintext: &[u8],
    admitted_at_ms: u64,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    let write = store.database().begin_write().unwrap();
    let result = insert_in_write(
        &write,
        device,
        account_id,
        direction,
        envelope,
        plaintext,
        admitted_at_ms,
        &mut TestEntropy(90),
    )?;
    write.commit().unwrap();
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
fn insert_with_limits(
    store: &Store,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    envelope: &PacketEnvelope,
    plaintext: &[u8],
    admitted_at_ms: u64,
    limits: ArchiveLimits,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    let write = store.database().begin_write().unwrap();
    let result = insert_in_write_with_limits(
        &write,
        device,
        account_id,
        direction,
        envelope,
        plaintext,
        admitted_at_ms,
        &mut TestEntropy(100),
        limits,
    )?;
    write.commit().unwrap();
    Ok(result)
}

fn open(device: &DeviceKeyBundle, message: &super::ArchivedMessage) -> String {
    open_local_message(device, &message.binding(device).unwrap(), message.sealed()).unwrap()
}

fn test_device(marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut TestEntropy(marker)).unwrap()
}

fn test_account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn envelope(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    peer_account_id: AccountId,
    direction: LocalMessageDirection,
    marker: u8,
) -> PacketEnvelope {
    let incoming = direction == LocalMessageDirection::Incoming;
    let target_device = if incoming {
        device.device_id()
    } else {
        DeviceId::from_bytes([0x70; 32])
    };
    let target_generation = if incoming { device.generation() } else { 1 };
    let target_key = if incoming {
        device.encryption_key().key_id()
    } else {
        EncryptionKeyId::from_bytes([0x71; 32])
    };
    let mut envelope = PacketEnvelope {
        version: WireVersion::new(),
        delivery_id: DeliveryId::from_bytes([marker; 16]),
        delivery_revision: 0,
        from_account: if incoming {
            peer_account_id
        } else {
            account_id
        },
        from_device: if incoming {
            DeviceId::from_bytes([0x72; 32])
        } else {
            device.device_id()
        },
        from_device_generation: if incoming { 1 } else { device.generation() },
        to_account: if incoming {
            account_id
        } else {
            peer_account_id
        },
        packet_seq: u64::from(marker),
        nonce: PacketNonce::from_bytes([marker; 24]),
        created_at_ms: 10_000 + u64::from(marker),
        expires_at_ms: None,
        sender_manifest_id: ManifestId::from_bytes([0x73; 32]),
        recipient_manifest_id: ManifestId::from_bytes([0x74; 32]),
        kind: PacketKind::GENERIC,
        content_type: ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
        key_wrap_suite: KeyWrapSuite::new(),
        recipient_key_slots: RecipientKeySlots::new(vec![RecipientKeySlot {
            target_device,
            target_device_generation: target_generation,
            encryption_key_id: target_key,
            hpke_enc: HpkeEncapsulation::from_bytes([0x75; 32]),
            wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes([0x76; 48]),
        }])
        .unwrap(),
        ciphertext: PacketCiphertext::new(vec![0x77; 16]).unwrap(),
        packet_id: PacketId::from_bytes([0; 32]),
        device_signature: Ed25519Signature::from_bytes([0x78; 64]),
    };
    refresh_packet_id(&mut envelope);
    envelope
}

fn refresh_packet_id(envelope: &mut PacketEnvelope) {
    envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
}

struct TestEntropy(u8);

impl EntropySource for TestEntropy {
    fn fill(&mut self, output: &mut [u8]) -> Result<(), EntropyError> {
        output.fill(self.0);
        self.0 = self.0.wrapping_add(1).max(1);
        Ok(())
    }
}

mod history_tests;
mod own_floor_tests;
