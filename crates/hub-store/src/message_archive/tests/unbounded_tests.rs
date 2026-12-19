//! R-STORE-1, R-FRIEND-3 and R-STORE-3: the archive keeps every DM, counts it, indexes who may
//! fetch its files and repairs itself after open.

use super::super::{
    ArchivedAttachmentAudience, ArchivedAttachmentRef, AttachmentIndexBackfill,
    CopiedArchiveMessage,
    codec::{encode_conversation_usage, encode_global_usage},
    keys::conversation_key,
    model::{ConversationUsage, GlobalUsage},
    usage::GLOBAL_USAGE_KEY,
};
use super::*;
use crate::StoreTableState;

/// The one file `attachments_body(_, _, marker)` carries.
fn file_of(marker: u8) -> ArchivedAttachmentRef {
    ArchivedAttachmentRef {
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([marker; 32]),
        content_id: ContentId::from_bytes([marker; 32]),
        ciphertext_bytes: 400,
    }
}

fn audience_of(store: &Store, account: AccountId, marker: u8) -> Vec<ArchivedAttachmentAudience> {
    store
        .message_archive()
        .attachment_audience(account, CiphertextBlobHash::from_bytes([marker; 32]))
        .unwrap()
}

fn insert_files(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    direction: LocalMessageDirection,
    marker: u8,
) -> PacketEnvelope {
    let packet = attachments_envelope(device, account, peer, direction, marker);
    insert(
        store,
        device,
        account,
        direction,
        &packet,
        &attachments_body(None, "files", marker),
        20_000 + u64::from(marker),
    )
    .unwrap();
    packet
}

/// The automatic-download budget reads a rolling window of what this device admitted, not the
/// chat's lifetime: older files and the account's own files do not count.
#[test]
fn incoming_attachment_bytes_count_only_what_was_admitted_in_the_window() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(172);
    let account = test_account(172);
    let peer = test_account(173);
    let admit = |marker: u8, direction: LocalMessageDirection, at: u64| {
        let packet = attachments_envelope(&device, account, peer, direction, marker);
        insert(
            &store,
            &device,
            account,
            direction,
            &packet,
            &attachments_body(None, "files", marker),
            at,
        )
        .unwrap();
    };
    admit(1, LocalMessageDirection::Incoming, 20_000);
    admit(2, LocalMessageDirection::Incoming, 30_000);
    admit(3, LocalMessageDirection::Outgoing, 35_000);
    admit(4, LocalMessageDirection::Incoming, 40_000);
    let archive = store.message_archive();
    let since = |ms: u64| {
        archive
            .incoming_attachment_bytes_since(account, peer, ms)
            .unwrap()
    };
    // Each incoming message declares one 400-byte file; the account's own file never counts.
    assert_eq!(since(0), 1_200);
    assert_eq!(
        since(30_000),
        800,
        "the message admitted exactly at the edge counts"
    );
    assert_eq!(
        since(30_001),
        400,
        "an older one leaves as the window moves on"
    );
    assert_eq!(since(40_001), 0);
}

#[test]
fn archive_keeps_local_messages_under_the_incoming_bound() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(170);
    let account = test_account(170);
    let peer = test_account(171);
    let day_ms = 24 * 60 * 60 * 1_000;
    let first = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 1);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &first,
        &text_body("old"),
        1_000,
    )
    .unwrap();
    // The counters claim the old total and per-conversation caps are reached; outgoing
    // messages are local history and are not read as bounded.
    {
        let write = store.database().begin_write().unwrap();
        let mut global = GlobalUsage::zero();
        global.next_seq = 2;
        global.last_admitted_at_ms = 1_000;
        global.records = 50_000;
        global.bytes = 128 * 1024 * 1024;
        write
            .open_table(schema::MESSAGE_ARCHIVE_USAGE)
            .unwrap()
            .insert(GLOBAL_USAGE_KEY, encode_global_usage(global).as_slice())
            .unwrap();
        let conversation = ConversationUsage {
            records: 10_000,
            bytes: 128 * 1024 * 1024,
            ..ConversationUsage::default()
        };
        write
            .open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)
            .unwrap()
            .insert(
                conversation_key(account, peer).as_slice(),
                encode_conversation_usage(conversation).as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
    }
    // Two hundred days later.
    let later = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 2);
    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &later,
            &text_body("new"),
            1_000 + 200 * day_ms,
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 2 }
    );
    let archive = store.message_archive();
    assert!(
        archive
            .message(account, first.delivery_id)
            .unwrap()
            .is_some()
    );
    assert!(
        archive
            .message(account, later.delivery_id)
            .unwrap()
            .is_some()
    );
    let usage = archive.usage(account, peer).unwrap();
    assert_eq!(usage.total_messages, 50_001);
    assert_eq!(usage.conversation_messages, 10_001);
}

/// A friend's long history and large declared files never refuse the next message: the archive
/// has no lifetime bound, and declared file sizes are not stored bytes. The automatic-download
/// budget reads the second counter, not the archive.
#[test]
fn a_heavy_friend_past_the_old_lifetime_size_still_arrives() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(172);
    let account = test_account(172);
    let peer = test_account(173);
    let first = envelope(&device, account, peer, LocalMessageDirection::Incoming, 1);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &first,
        &text_body("first"),
        1_000,
    )
    .unwrap();
    // A year of messages and 900 GiB of declared files from one friend.
    let lifetime = 900 * 1024_u64 * 1024 * 1024;
    {
        let write = store.database().begin_write().unwrap();
        let mut global = GlobalUsage::zero();
        global.next_seq = 2;
        global.last_admitted_at_ms = 1_000;
        global.records = 1;
        global.bytes = lifetime;
        write
            .open_table(schema::MESSAGE_ARCHIVE_USAGE)
            .unwrap()
            .insert(GLOBAL_USAGE_KEY, encode_global_usage(global).as_slice())
            .unwrap();
        let conversation = ConversationUsage {
            records: 1,
            bytes: lifetime,
            incoming_attachment_bytes: lifetime,
        };
        write
            .open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)
            .unwrap()
            .insert(
                conversation_key(account, peer).as_slice(),
                encode_conversation_usage(conversation).as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
    }

    let next = envelope(&device, account, peer, LocalMessageDirection::Incoming, 2);
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &next,
            &text_body("still here"),
            2_000,
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    let usage = store.message_archive().usage(account, peer).unwrap();
    assert!(usage.total_encoded_bytes > lifetime);
    assert_eq!(
        usage.conversation_incoming_attachment_bytes, lifetime,
        "declared files stay a download advisory, not stored archive bytes"
    );

    let own = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 3);
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &own,
            &text_body("mine"),
            3_000,
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
}

#[test]
fn usage_counts_admissions_and_removals() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(175);
    let account = test_account(175);
    let peer = test_account(176);
    let other = test_account(177);
    for (marker, conversation) in [(1, peer), (2, peer), (3, other)] {
        let packet = envelope(
            &device,
            account,
            conversation,
            LocalMessageDirection::Outgoing,
            marker,
        );
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            &text_body("counted"),
            30_000 + u64::from(marker),
        )
        .unwrap();
    }
    let archive = store.message_archive();
    let before = archive.usage(account, peer).unwrap();
    let other_before = archive.usage(account, other).unwrap();
    assert_eq!(before.total_messages, 3);
    assert_eq!(before.conversation_messages, 2);
    assert_eq!(
        before.total_encoded_bytes,
        before.conversation_encoded_bytes + other_before.conversation_encoded_bytes
    );
    assert_eq!(archive.clear_conversation(account, peer).unwrap(), 2);
    let after = archive.usage(account, peer).unwrap();
    assert_eq!(after.total_messages, 1);
    assert_eq!(after.conversation_messages, 0);
    assert_eq!(after.conversation_encoded_bytes, 0);
    assert_eq!(
        after.total_encoded_bytes,
        other_before.conversation_encoded_bytes
    );
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    reopened.run_deferred_audits();
    assert_eq!(reopened.table_state("message_archive"), None);
}

#[test]
fn audience_index_covers_sent_received_and_copied_files() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(180);
    let sibling = test_device(181);
    let account = test_account(180);
    let peer = test_account(182);
    let other = test_account(183);
    let sent = insert_files(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        41,
    );
    let received = insert_files(
        &store,
        &device,
        account,
        other,
        LocalMessageDirection::Incoming,
        42,
    );
    let by_sibling =
        attachments_envelope(&sibling, account, peer, LocalMessageDirection::Outgoing, 43);
    let body = attachments_body(None, "from my phone", 43);
    store
        .message_archive()
        .admit_copied(
            &device,
            account,
            CopiedArchiveMessage {
                sibling_device_id: sibling.device_id(),
                sibling_device_generation: sibling.generation(),
                peer_account_id: peer,
                direction: LocalMessageDirection::Outgoing,
                delivery_id: by_sibling.delivery_id,
                packet_id: by_sibling.packet_id,
                created_at_ms: by_sibling.created_at_ms,
                content_type: by_sibling.content_type.as_str(),
                body: &salted(
                    by_sibling.delivery_id,
                    by_sibling.content_type.as_str(),
                    &body,
                ),
            },
            20_100,
            &mut TestEntropy(184),
        )
        .unwrap();
    let row = |delivery_id, peer_account_id, direction, marker| ArchivedAttachmentAudience {
        peer_account_id,
        delivery_id,
        direction,
        content_id: file_of(marker).content_id,
        ciphertext_bytes: file_of(marker).ciphertext_bytes,
    };
    assert_eq!(
        audience_of(&store, account, 41),
        [row(
            sent.delivery_id,
            peer,
            LocalMessageDirection::Outgoing,
            41
        )]
    );
    assert_eq!(
        audience_of(&store, account, 42),
        [row(
            received.delivery_id,
            other,
            LocalMessageDirection::Incoming,
            42
        )]
    );
    assert_eq!(
        audience_of(&store, account, 43),
        [row(
            by_sibling.delivery_id,
            peer,
            LocalMessageDirection::Outgoing,
            43
        )]
    );
    // An unknown hash, and another account's view of a known one, name nobody.
    assert!(audience_of(&store, account, 99).is_empty());
    assert!(audience_of(&store, other, 41).is_empty());
    assert_eq!(
        store.message_archive().attachment_index_backfill().unwrap(),
        None
    );

    // Removing the DMs takes their files' rows along.
    store
        .message_archive()
        .clear_conversation(account, peer)
        .unwrap();
    assert!(audience_of(&store, account, 41).is_empty());
    assert!(audience_of(&store, account, 43).is_empty());
    assert_eq!(audience_of(&store, account, 42).len(), 1);
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    reopened.run_deferred_audits();
    assert_eq!(reopened.table_state("message_archive"), None);
}

/// A file index the deferred archive repair finds damaged is rebuilt by the paged backfill:
/// a page at a time, a stale step writes nothing, and it resumes after a restart.
#[test]
fn repaired_file_index_backfill_pages_and_resumes_after_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let device = test_device(185);
    let account = test_account(185);
    let peer = test_account(186);
    let store = Store::open(Some(directory.path())).unwrap();
    let first = insert_files(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        51,
    );
    let incoming = envelope(&device, account, peer, LocalMessageDirection::Incoming, 52);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &incoming,
        &text_body("plain"),
        20_052,
    )
    .unwrap();
    let second = insert_files(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        53,
    );
    let page_before = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    // The file index loses its rows and holds one that does not decode.
    {
        let write = store.database().begin_write().unwrap();
        write
            .delete_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)
            .unwrap();
        write
            .open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)
            .unwrap()
            .insert([1_u8, 0xEE].as_slice(), [0_u8].as_slice())
            .unwrap();
        write.commit().unwrap();
    }
    store.run_deferred_audits();
    assert_eq!(
        store.table_state("message_archive"),
        Some(StoreTableState::Repaired),
        "{:?}",
        store.table_findings()
    );
    let page_after = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(page_after, page_before);
    let archive = store.message_archive();
    let pending = AttachmentIndexBackfill {
        after_seq: 0,
        through_seq: 3,
    };
    assert_eq!(archive.attachment_index_backfill().unwrap(), Some(pending));
    assert!(audience_of(&store, account, 51).is_empty());

    // First page: sequences 1 and 2.
    let next = archive
        .index_backfilled_attachments(
            account,
            pending,
            2,
            &[(first.delivery_id, vec![file_of(51)])],
        )
        .unwrap();
    let resumed = AttachmentIndexBackfill {
        after_seq: 2,
        through_seq: 3,
    };
    assert_eq!(next, Some(resumed));
    // A second step from the old state writes nothing and reports where the backfill is.
    assert_eq!(
        archive
            .index_backfilled_attachments(
                account,
                pending,
                2,
                &[(second.delivery_id, vec![file_of(53)])]
            )
            .unwrap(),
        Some(resumed)
    );
    assert!(audience_of(&store, account, 53).is_empty());
    drop(store);

    // The backfill resumes after a restart.
    let store = Store::open(Some(directory.path())).unwrap();
    let archive = store.message_archive();
    assert_eq!(archive.attachment_index_backfill().unwrap(), Some(resumed));
    assert_eq!(
        archive
            .index_backfilled_attachments(
                account,
                resumed,
                u64::MAX,
                &[(second.delivery_id, vec![file_of(53)])],
            )
            .unwrap(),
        None
    );
    assert_eq!(archive.attachment_index_backfill().unwrap(), None);
    assert_eq!(audience_of(&store, account, 51).len(), 1);
    assert_eq!(
        audience_of(&store, account, 53)[0].direction,
        LocalMessageDirection::Incoming
    );
    store.run_deferred_audits();
    assert_eq!(store.table_state("message_archive"), None);
}

#[test]
fn corrupt_archive_row_opens_degraded_and_is_kept() {
    let directory = tempfile::tempdir().unwrap();
    let device = test_device(190);
    let account = test_account(190);
    let peer = test_account(191);
    let store = Store::open(Some(directory.path())).unwrap();
    for marker in 1..=3 {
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
            &text_body("kept"),
            40_000 + u64::from(marker),
        )
        .unwrap();
    }
    let corrupted = {
        let write = store.database().begin_write().unwrap();
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS).unwrap();
        let key = record_key(account, 2);
        let mut value = table.get(key.as_slice()).unwrap().unwrap().value().to_vec();
        value[0] ^= 0xFF;
        table.insert(key.as_slice(), value.as_slice()).unwrap();
        drop(table);
        write.commit().unwrap();
        value
    };
    drop(store);

    // The open never reads the records.
    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();
    assert_eq!(
        store.table_state("message_archive_records"),
        Some(StoreTableState::Degraded)
    );
    assert_eq!(
        store.table_state("message_archive"),
        Some(StoreTableState::Repaired)
    );
    let quarantined = {
        let read = store.database().begin_read().unwrap();
        read.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)
            .unwrap()
            .get(record_key(account, 2).as_slice())
            .unwrap()
            .map(|value| value.value().to_vec())
    };
    assert_eq!(quarantined, Some(corrupted));
    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(
        page.messages
            .iter()
            .map(super::super::ArchivedMessage::archive_seq)
            .collect::<Vec<_>>(),
        [3, 1]
    );
    assert_eq!(page.read_through_seq, Some(3));
    let usage = store.message_archive().usage(account, peer).unwrap();
    assert_eq!(usage.total_messages, 2);
    // New DMs take sequences past every record ever written.
    let next = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 4);
    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &next,
            &text_body("after repair"),
            40_010,
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 4 }
    );
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    reopened.run_deferred_audits();
    assert_eq!(reopened.table_state("message_archive"), None);
}

/// A prepared admission applies only to the archive it was prepared against; a duplicate stays
/// a duplicate until the conversation is cleared, and sequences never repeat after a clear.
#[test]
fn prepared_admission_detects_a_changed_archive() {
    use super::super::admission::{apply_prepared_in_write_default, prepare_insert};

    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(195);
    let account = test_account(195);
    let peer = test_account(196);
    let first = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 1);
    let second = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 2);
    let prepare = |packet: &PacketEnvelope, admitted| {
        prepare_insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            packet,
            &salted_for(packet, &text_body("prepared")),
            admitted,
            &mut TestEntropy(197),
        )
        .unwrap()
    };
    let commit = |prepared: &super::super::model::PreparedMessageArchiveInsert| {
        let write = store.database().begin_write().unwrap();
        let outcome = apply_prepared_in_write_default(&write, prepared)?;
        write.commit().unwrap();
        Ok::<_, MessageArchiveStoreError>(outcome)
    };
    let first_prepared = prepare(&first, 50_001);
    let stale = prepare(&second, 50_002);
    assert_eq!(
        commit(&first_prepared).unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 1 }
    );
    assert!(matches!(
        commit(&stale),
        Err(MessageArchiveStoreError::PreparedStateChanged)
    ));
    let duplicate = prepare(&first, 59_000);
    assert_eq!(
        commit(&duplicate).unwrap(),
        MessageArchiveInsertOutcome::AlreadyPresent { archive_seq: 1 }
    );
    store
        .message_archive()
        .clear_conversation(account, peer)
        .unwrap();
    assert!(matches!(
        commit(&duplicate),
        Err(MessageArchiveStoreError::PreparedStateChanged)
    ));
    assert_eq!(
        commit(&prepare(&second, 50_000)).unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 2 }
    );
}
