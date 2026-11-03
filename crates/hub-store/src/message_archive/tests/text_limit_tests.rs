use super::super::admission::prepare_direct_message;
use super::*;
use hub_core::direct_message::{DIRECT_MESSAGE_EDIT_CONTENT_TYPE, DirectMessageEdit};

#[test]
fn an_already_stored_over_limit_message_survives_restart_audit_and_exact_replay() {
    use super::super::{
        admission::apply_prepared_in_write_default,
        codec::encode_record,
        model::{ArchivedMessage, PreparedMessageArchiveInsert},
        usage::load_global_usage_in_read,
    };
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let device = test_device(1);
    let account = test_account(1);
    let peer = test_account(2);
    let packet = envelope(&device, account, peer, LocalMessageDirection::Incoming, 2);
    let text = "x".repeat(4_001);
    let read = store.database().begin_read().unwrap();
    let global = load_global_usage_in_read(&read).unwrap();
    drop(read);
    let binding = hub_crypto::LocalMessageBinding::new(
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        packet.delivery_id,
        packet.packet_id,
        packet.created_at_ms,
        1_000,
        global.next_seq,
    );
    // Seed the exact legacy sealed-row format below the new-admission boundary.
    let message = ArchivedMessage {
        account_id: account,
        device_id: device.device_id(),
        device_generation: device.generation(),
        peer_account_id: peer,
        direction: LocalMessageDirection::Incoming,
        delivery_id: packet.delivery_id,
        packet_id: packet.packet_id,
        created_at_ms: packet.created_at_ms,
        admitted_at_ms: 1_000,
        archive_seq: global.next_seq,
        reply_to: None,
        body: ArchivedMessageBody::Text,
        sealed: hub_crypto::seal_local_message(
            &device,
            &binding,
            text.as_bytes(),
            &mut TestEntropy(51),
        )
        .unwrap(),
    };
    let encoded = encode_record(&message).unwrap();
    let prepared = PreparedMessageArchiveInsert::insert(global, message, encoded, Vec::new());
    let write = store.database().begin_write().unwrap();
    apply_prepared_in_write_default(&write, &prepared).unwrap();
    write.commit().unwrap();
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    store.run_deferred_audits();
    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(open(&device, &page.messages[0]), text);
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &packet,
            text.as_bytes(),
            1_001
        )
        .unwrap(),
        MessageArchiveInsertOutcome::AlreadyPresent { .. }
    ));
}

#[test]
fn modified_peer_text_reply_caption_and_edit_admission_enforces_four_thousand_scalars() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(1);
    let account = test_account(1);
    let peer = test_account(2);
    for (n, expected) in [(4_000, true), (4_001, false)] {
        // Both ASCII and multibyte letters exercise characters independently of bytes.
        for character in ['x', 'ş'] {
            let text = character.to_string().repeat(n);
            for (kind, bytes) in [
                (MESSAGE_ARCHIVE_CONTENT_TYPE, text.as_bytes().to_vec()),
                (
                    DIRECT_MESSAGE_REPLY_CONTENT_TYPE,
                    reply_body(DeliveryId::from_bytes([99; 16]), &text),
                ),
                (
                    DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
                    attachments_body(None, &text, 3),
                ),
                (
                    DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
                    encode_canonical_body(&DirectMessageEdit {
                        version: WireVersion::new(),
                        target: DeliveryId::from_bytes([99; 16]),
                        text: DirectMessageText::new(text.clone()).unwrap(),
                        ext: Default::default(),
                    })
                    .unwrap(),
                ),
            ] {
                let mut packet =
                    envelope(&device, account, peer, LocalMessageDirection::Incoming, 2);
                packet.content_type = ContentType::new(kind.to_owned()).unwrap();
                refresh_packet_id(&mut packet);
                let result = prepare_direct_message(
                    &store,
                    &device,
                    account,
                    LocalMessageDirection::Incoming,
                    &packet,
                    &bytes,
                    1_000,
                    &mut TestEntropy(50),
                );
                assert_eq!(result.is_ok(), expected, "{kind}, {n} chars, {character}");
                if !expected {
                    assert!(matches!(
                        result,
                        Err(MessageArchiveStoreError::InvalidPlaintext)
                    ));
                }
            }
        }
    }
}
