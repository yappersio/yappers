mod account_scan_tests;
mod copied_atomic;
mod local_clear_tests;
mod pin_tests;
mod polls_audit_tests;
mod polls_tests;
mod reaction_audit_tests;
mod reaction_known_target_tests;
mod text_limit_tests;

use std::fs;

use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    content::ContentFileName,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_CONTENT_TYPE,
        DIRECT_MESSAGE_GIF_CONTENT_TYPE, DirectMessage, DirectMessageAttachment,
        DirectMessageAttachments, DirectMessageAttachmentsText, DirectMessageContentKey,
        DirectMessageGif, DirectMessageText,
    },
    giphy::{GiphyGif, GiphyGifId, GiphyMediaUrl, GiphyTitle},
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

use crate::{Store, schema};

use super::{
    insert_in_write,
    keys::record_key,
    model::{
        ArchivedMessageBody, MessageArchiveCursor, MessageArchiveInsertOutcome,
        MessageArchiveStoreError,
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
            &text_body("hello out"),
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
            &text_body("hello in"),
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
    let sentinel = b"archive plaintext sentinel 7f3d20c1";
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 3);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &packet,
        &text_body(std::str::from_utf8(sentinel).unwrap()),
        2_000,
    )
    .unwrap();
    let database_path = store.database_path();
    drop(store);

    let bytes = fs::read(database_path).unwrap();
    assert!(
        !bytes
            .windows(sentinel.len())
            .any(|window| window == sentinel)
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
            &text_body("body"),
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
            &text_body("body"),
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
            &text_body("body"),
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
            &text_body("body"),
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
            &text_body("same"),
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
            &text_body("same"),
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
            &text_body("different"),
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
            &text_body("kept sealed"),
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
            &text_body("incoming"),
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
        &text_body("outgoing"),
        4_100,
    )
    .unwrap();
    assert!(matches!(
        store.message_archive().mark_read_through(account, peer, 3),
        Err(MessageArchiveStoreError::InvalidCursor)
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
        &text_body("lunch?"),
        5_000,
    )
    .unwrap();
    let reply = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 22);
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
            frame_and_flags(record.value())
        })
    };
    // One record version; the flags byte says a reply follows.
    assert_eq!(versions, [[0, 1, 0], [0, 1, 1]]);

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
    let reply = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 23);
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
            &text_body("message"),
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
        &text_body("elsewhere"),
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
    let body = salted_for(&files, &attachments_body(None, "photos", 1));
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
    let answer = salted_for(&reply, &attachments_body(Some(files.delivery_id), "", 2));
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
            frame_and_flags(record.value())
        })
    };
    // One record version; the flags byte says an attachments body, then also a reply.
    assert_eq!(versions, [[0, 1, 2], [0, 1, 3]]);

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

/// A DM GIF archives its whole canonical body under its own record flag and
/// survives a restart audit; the same delivery again is a duplicate.
#[test]
fn message_archive_seals_a_gif_body_beside_its_reply_target() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(40);
    let account = test_account(40);
    let peer = test_account(41);
    let first = gif_envelope(&device, account, peer, LocalMessageDirection::Incoming, 40);
    let body = salted_for(&first, &gif_body(None));
    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &first,
            &body,
            9_000
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 1 }
    );
    let reply = gif_envelope(&device, account, peer, LocalMessageDirection::Outgoing, 41);
    let answer = salted_for(&reply, &gif_body(Some(first.delivery_id)));
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &reply,
        &answer,
        9_001,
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
            frame_and_flags(record.value())
        })
    };
    assert_eq!(versions, [[0, 1, 4], [0, 1, 5]]);

    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();
    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    for (message, expected, reply_to) in [
        (&page.messages[0], &answer, Some(first.delivery_id)),
        (&page.messages[1], &body, None),
    ] {
        assert_eq!(message.body(), ArchivedMessageBody::Gif);
        assert_eq!(message.reply_to(), reply_to);
        let binding = message.binding(&device).unwrap();
        assert_eq!(
            &open_local_message_body(&device, &binding, message.sealed()).unwrap(),
            expected
        );
    }
    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &first,
            &body,
            9_002
        )
        .unwrap(),
        MessageArchiveInsertOutcome::AlreadyPresent { archive_seq: 1 }
    );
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

/// A record row's frame version and flags byte, after checking its declared body length.
fn frame_and_flags(row: &[u8]) -> [u8; 3] {
    let declared = u32::from_be_bytes(row[2..6].try_into().unwrap()) as usize;
    assert_eq!(
        declared,
        row.len() - 6,
        "the frame declares the exact body length"
    );
    [row[0], row[1], row[6]]
}

/// An archive record with an unknown flag, or under another frame version, is refused.
#[test]
fn message_archive_record_refuses_unknown_flags_and_other_versions() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(23);
    let account = test_account(23);
    let peer = test_account(24);
    let original = envelope(&device, account, peer, LocalMessageDirection::Incoming, 23);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &original,
        &DirectMessage::encode_text(
            "hello",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        5_000,
    )
    .unwrap();
    let row = {
        let read = store.database().begin_read().unwrap();
        let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS).unwrap();
        records
            .get(record_key(account, 1).as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec()
    };
    assert_eq!(frame_and_flags(&row), [0, 1, 0]);
    assert!(super::codec::decode_record(account, 1, &row).is_ok());
    let mut flagged = row.clone();
    flagged[6] = 8;
    assert!(super::codec::decode_record(account, 1, &flagged).is_err());
    let mut newer = row.clone();
    newer[1] = 3;
    assert!(super::codec::decode_record(account, 1, &newer).is_err());
    assert!(super::codec::decode_record(account, 1, &row[6..]).is_err());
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

fn gif_envelope(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    peer_account_id: AccountId,
    direction: LocalMessageDirection,
    marker: u8,
) -> PacketEnvelope {
    let mut gif = envelope(device, account_id, peer_account_id, direction, marker);
    gif.content_type = ContentType::new(DIRECT_MESSAGE_GIF_CONTENT_TYPE.to_owned()).unwrap();
    refresh_packet_id(&mut gif);
    gif
}

fn gif_body(reply_to: Option<DeliveryId>) -> Vec<u8> {
    unchecked_plaintext(&DirectMessageGif {
        version: WireVersion::new(),
        id_salt: hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        reply_to,
        gif: GiphyGif {
            id: GiphyGifId::parse("abc123").unwrap(),
            title: GiphyTitle::sanitized("A waving crab"),
            animated_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy.gif")
                .unwrap(),
            still_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy_s.gif")
                .unwrap(),
            width: 480,
            height: 270,
        },
        ext: Default::default(),
    })
    .unwrap()
}

fn attachments_body(reply_to: Option<DeliveryId>, text: &str, marker: u8) -> Vec<u8> {
    unchecked_plaintext(&DirectMessageAttachments {
        version: WireVersion::new(),
        id_salt: hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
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
            ext: Default::default(),
        }])
        .unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

fn text_body(text: &str) -> Vec<u8> {
    DirectMessage::encode_text(
        text,
        None,
        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
    )
    .unwrap()
}

fn reply_body(reply_to: DeliveryId, text: &str) -> Vec<u8> {
    unchecked_plaintext(&DirectMessage {
        version: WireVersion::new(),
        id_salt: hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        reply_to: Some(reply_to),
        text: DirectMessageText::new(text.to_owned()).unwrap(),
        ext: Default::default(),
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
    let plaintext = salted_for(envelope, plaintext);
    let result = insert_in_write(
        &write,
        device,
        account_id,
        direction,
        envelope,
        &plaintext,
        admitted_at_ms,
        &mut TestEntropy(90),
    )?;
    write.commit().unwrap();
    Ok(result)
}

fn open(device: &DeviceKeyBundle, message: &super::ArchivedMessage) -> String {
    let body = open_local_message_body(device, &message.binding(device).unwrap(), message.sealed())
        .unwrap();
    decode_canonical_body::<DirectMessage>(&body)
        .unwrap()
        .text
        .into_inner()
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
        aad_ext: Default::default(),
        version: WireVersion::new(),
        delivery_id: bound_id(
            if incoming {
                peer_account_id
            } else {
                account_id
            },
            marker,
        ),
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
        content_type: ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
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

pub(super) use crate::dm_id_fixtures::{
    bound_id, bound_id_with_salt, fixture_delivery, fixture_salt, fixture_side, resalted, salted,
};

/// [`salted`] for the delivery and content type of `envelope`.
pub(super) fn salted_for(envelope: &PacketEnvelope, plaintext: &[u8]) -> Vec<u8> {
    salted(
        envelope.delivery_id,
        envelope.content_type.as_str(),
        plaintext,
    )
}

fn refresh_packet_id(envelope: &mut PacketEnvelope) {
    envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
}

#[cfg(test)]
fn refresh_fixture_packet_id(envelope: &mut PacketEnvelope, index: u32) {
    envelope.packet_id = derive_packet_id(&envelope.packet_id_body())
        .unwrap_or_else(|error| panic!("fixture packet {index}: {error:?}"));
}

struct TestEntropy(u8);

impl EntropySource for TestEntropy {
    fn fill(&mut self, output: &mut [u8]) -> Result<(), EntropyError> {
        output.fill(self.0);
        self.0 = self.0.wrapping_add(1).max(1);
        Ok(())
    }
}

mod carrier_tests;
mod changes_tests;
mod history_tests;
mod incoming_tip_tests;
mod own_floor_tests;
mod repair_tests;
mod sibling_changes_tests;
mod space_reads_carrier_tests;
mod timestamp_floor_tests;
mod unbounded_tests;

// Modified-peer fixtures bypass encoder validation while retaining canonical framing.
fn unchecked_plaintext<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, postcard::Error> {
    let mut bytes = postcard::to_allocvec(value)?;
    assert_eq!(bytes.pop(), Some(0));
    Ok(bytes)
}

/// Test-only bridge for the salvage tests: writes one outgoing and one incoming DM into
/// `store` and answers the device and accounts they use.
#[cfg(test)]
pub(crate) fn salvage_fixture(store: &Store, seed: u8) -> (DeviceKeyBundle, AccountId, AccountId) {
    let device = test_device(seed);
    let account = test_account(seed);
    let peer = test_account(seed.wrapping_add(1));
    let outgoing = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 1);
    let incoming = envelope(&device, account, peer, LocalMessageDirection::Incoming, 2);
    insert(
        store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &outgoing,
        &text_body("salvage out"),
        1_000,
    )
    .unwrap();
    insert(
        store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &incoming,
        &text_body("salvage in"),
        1_001,
    )
    .unwrap();
    (device, account, peer)
}

/// Test-only bridge for the salvage tests: writes one friend's shared copy into `store` and
/// answers the device, accounts and delivery it uses.
#[cfg(test)]
pub(crate) fn salvage_friend_copy_fixture(
    store: &Store,
    seed: u8,
) -> (DeviceKeyBundle, AccountId, AccountId, DeliveryId) {
    let device = test_device(seed);
    let account = test_account(seed);
    let peer = test_account(seed.wrapping_add(1));
    let delivery_id = bound_id(account, seed);
    let body = salted(
        delivery_id,
        DIRECT_MESSAGE_CONTENT_TYPE,
        &text_body("salvaged friend copy"),
    );
    store
        .message_archive()
        .admit_friend_copy(
            &device,
            account,
            crate::CopiedArchiveMessage {
                sibling_device_id: DeviceId::from_bytes([0x6f; 32]),
                sibling_device_generation: 1,
                peer_account_id: peer,
                direction: LocalMessageDirection::Outgoing,
                delivery_id,
                packet_id: PacketId::from_bytes([seed; 32]),
                created_at_ms: 1_000,
                content_type: DIRECT_MESSAGE_CONTENT_TYPE,
                body: &body,
            },
            2_000,
            &mut TestEntropy(seed),
        )
        .unwrap();
    (device, account, peer, delivery_id)
}

/// Test-only bridge for a large salvage import: writes `count` distinct outgoing DMs in one
/// transaction and answers the device and accounts they use.
#[cfg(test)]
pub(crate) fn salvage_messages_fixture(
    store: &Store,
    seed: u8,
    count: u32,
) -> (DeviceKeyBundle, AccountId, AccountId) {
    let device = test_device(seed);
    let account = test_account(seed);
    let peer = test_account(seed.wrapping_add(1));
    let write = store.database().begin_write().unwrap();
    for index in 0..count {
        let marker = u8::try_from(index % 250 + 1).unwrap();
        let mut envelope = envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Outgoing,
            marker,
        );
        let unique = (index + 1).to_be_bytes();
        let mut delivery = [marker; 16];
        delivery[..4].copy_from_slice(&unique);
        envelope.delivery_id = bound_id_with_salt(account, delivery);
        envelope.packet_seq = u64::from(index) + 1;
        let mut nonce = [marker; 24];
        nonce[..4].copy_from_slice(&unique);
        envelope.nonce = PacketNonce::from_bytes(nonce);
        envelope.created_at_ms = 10_000 + u64::from(index);
        refresh_fixture_packet_id(&mut envelope, index);
        insert_in_write(
            &write,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &envelope,
            &salted_for(&envelope, &text_body("salvage message")),
            1_000 + u64::from(index),
            &mut TestEntropy(90),
        )
        .unwrap();
    }
    write.commit().unwrap();
    (device, account, peer)
}

#[cfg(test)]
pub(crate) fn salvage_device(seed: u8) -> DeviceKeyBundle {
    test_device(seed)
}

/// #182: a share serves nothing "clear chat" removed, while the reclaim job still holds the
/// sealed records, and the grant's estimate counts none of them.
#[test]
fn a_share_page_and_its_estimate_skip_a_locally_cleared_conversation() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(63);
    let account = test_account(63);
    let peer = test_account(64);
    // More than one reclaim batch, so records remain after the clear returns.
    for marker in 1..=80 {
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &envelope(
                &device,
                account,
                peer,
                LocalMessageDirection::Outgoing,
                marker,
            ),
            &text_body("cleared share message"),
            20_000,
        )
        .unwrap();
    }
    let archive = store.message_archive();
    assert_eq!(
        archive
            .count_messages_between(account, peer, 0, u64::MAX)
            .unwrap(),
        80
    );
    archive.clear_conversation(account, peer).unwrap();
    let page = archive
        .timeline_history_entries(account, peer, 0, u64::MAX, None, 64)
        .unwrap();
    assert!(page.entries.is_empty(), "{} entries", page.entries.len());
    assert!(page.exhausted);
    assert_eq!(
        archive
            .count_messages_between(account, peer, 0, u64::MAX)
            .unwrap(),
        0
    );
}

/// #182: a switched-device resume sends `seq = u64::MAX`; the grant's `until_ms` still caps the
/// range, so the requester never reads messages newer than the approval.
#[test]
fn a_share_cursor_past_until_ms_never_reads_newer_messages() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(61);
    let account = test_account(61);
    let peer = test_account(62);
    for marker in 1..=3 {
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &envelope(
                &device,
                account,
                peer,
                LocalMessageDirection::Outgoing,
                marker,
            ),
            &text_body("share range message"),
            20_000,
        )
        .unwrap();
    }

    let page = store
        .message_archive()
        .timeline_history_entries(
            account,
            peer,
            0,
            10_002,
            Some(MessageArchiveCursor {
                created_at_ms: u64::MAX,
                archive_seq: u64::MAX,
            }),
            64,
        )
        .unwrap();
    assert!(page.exhausted);
    let messages = page
        .entries
        .iter()
        .filter_map(|entry| match entry {
            super::model::MessageArchiveHistoryEntry::Message { message, .. } => Some(message),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        messages.len(),
        2,
        "only the two messages at or before until_ms"
    );
    assert!(
        messages
            .iter()
            .all(|message| message.created_at_ms() <= 10_002)
    );
}

/// Yapp data cleanup: the Yapp the DM `delivery` between `account` and `peer` starts, sent by
/// `sender`, with an update, a webview storage row, a hosted mark and an open time on this
/// device.
fn seeded_dm_yapp(
    store: &Store,
    account: AccountId,
    peer: AccountId,
    sender: AccountId,
    delivery: DeliveryId,
) -> crate::WebxdcInstance {
    let salt = [0x44; 32];
    let recipient = if sender == account { peer } else { account };
    let record = crate::WebxdcInstance {
        account,
        instance: hub_core::webxdc::dm_instance_id(sender, recipient, &salt),
        created_by: sender,
        place: crate::WebxdcPlace::Dm {
            peer,
            message_delivery_id: delivery,
        },
        salt,
        manifest_name: "Checklist".to_owned(),
        icon_hash: None,
        bundle_hash: [0x45; 32],
        bundle: crate::WebxdcBundleRef {
            content_id: ContentId::from_bytes([0x46; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([0x47; 32]),
            ciphertext_bytes: 10,
            plaintext_bytes: 8,
            file_name: "checklist.xdc".to_owned(),
            media_type: "application/zip".to_owned(),
        },
        next_sequence: 1,
        next_serial: 1,
        dropped_updates: 0,
        last_seen_serial: 0,
        created_at_ms: 1,
        mode: Default::default(),
    };
    let device = test_device(0x48);
    let key = hub_crypto::WebxdcStorageKey::for_device(&device);
    let state = store.webxdc_state();
    assert!(state.insert_instance(&key, &record).unwrap());
    state
        .append_update(
            &key,
            account,
            &record.instance,
            peer,
            DeviceId::from_bytes([0x49; 32]),
            1,
            br#"{"move":1}"#.to_vec(),
            String::new(),
            Vec::new(),
            1_000,
            Some(1_000),
        )
        .unwrap();
    store
        .webxdc_storage()
        .save(account, &record.instance_hex(), &[0x55; 48])
        .unwrap();
    state.mark_hosted(account, &record.instance).unwrap();
    state.mark_opened(account, &record.instance, 2_000).unwrap();
    record
}

/// Nothing of `record` is left on this device: instance, updates, webview storage, hosted mark,
/// open time and activity row.
fn assert_no_yapp_rows(store: &Store, record: &crate::WebxdcInstance) {
    let (account, instance) = (record.account, &record.instance);
    let state = store.webxdc_state();
    assert_eq!(state.instance(account, instance).unwrap(), None);
    assert_eq!(state.local_bytes(account, record).unwrap().total(), 0);
    assert!(!state.is_hosted(account, instance).unwrap());
    assert_eq!(state.opened_at(account, instance).unwrap(), None);
    assert!(
        state
            .recent_instances(account, None, 10, 10, &mut |_| true)
            .unwrap()
            .rows
            .is_empty()
    );
    assert_eq!(
        store
            .webxdc_storage()
            .load(account, &record.instance_hex())
            .unwrap(),
        None
    );
}
