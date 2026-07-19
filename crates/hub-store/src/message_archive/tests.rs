use std::fs;

use hub_core::{
    ids::{AccountId, DeliveryId, DeviceId, EncryptionKeyId, ManifestId, PacketId},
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
};
use redb::ReadableTable;

use crate::{Store, StoreError, schema};

use super::{
    admission::insert_in_write_with_limits,
    insert_in_write,
    model::{
        ArchiveLimits, MAX_MESSAGE_ARCHIVE_BYTES, MAX_MESSAGE_ARCHIVE_RECORDS,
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
    assert_eq!(page.next_before_seq, Some(2));
    let older = reopened
        .message_archive()
        .page(account, peer, page.next_before_seq, 1)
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
