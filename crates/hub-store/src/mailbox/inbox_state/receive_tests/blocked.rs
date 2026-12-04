//! Authenticated block-history rejection has a wire disposition, but no holder or delivery signal.
use super::*;
use hub_core::{direct_message::*, ids::OperationId, wire::WireVersion};
use hub_viewbase::BlockInterval;
use redb::ReadableDatabase;

fn block(f: &Fixture) {
    let tx = crate::durable_write(&f.store.database()).unwrap();
    crate::account_blocks::record_intervals_in_write(
        &tx,
        f.local.account(),
        &std::collections::BTreeMap::from([(
            f.peer.account(),
            vec![BlockInterval {
                block_operation_id: OperationId::from_bytes([77; 32]),
                blocked_at_ms: 1500,
                unblocked_at_ms: Some(2500),
            }],
        )]),
    )
    .unwrap();
    tx.commit().unwrap();
}
fn during(f: &Fixture, id: u8, content: &str, body: &[u8]) -> PacketCase {
    let mut meta = metadata(id, content);
    meta.created_at_ms = 2000;
    PacketCase::from_packet(
        f,
        hub_crypto::encrypt_mailbox_packet(
            &f.peer.device,
            f.peer.manifest(),
            f.local.manifest(),
            meta,
            body,
            &mut Entropy(id),
        )
        .unwrap(),
    )
}
fn no_holder(f: &Fixture, case: &PacketCase) {
    let database = f.store.database();
    let read = database.begin_read().unwrap();
    let key = held_key(
        f.local.account(),
        &identity(
            f.local.account(),
            f.peer.account(),
            case.packet.delivery_id,
            1,
            InnerKind::PACKET,
        ),
    );
    assert!(
        read.open_table(crate::mailbox::schema::MAILBOX_RECEIVE_IDENTITIES)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .inbox()
            .lookup_authoritative_receipt_for_exact_envelope(
                &case.packet,
                f.local.account(),
                f.local.device.device_id(),
                1
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(
        f.store
            .mailbox()
            .held_disposition(f.local.account(), Fixture::stores()[0], case.header.copy_id)
            .unwrap(),
        Some(AckDisposition::REJECTED)
    );
}

#[test]
fn every_blocked_dm_kind_rejects_without_parsing_plaintext_or_creating_holder_receipts() {
    let f = Fixture::new();
    block(&f);
    for (index, content) in [
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
        DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
    ]
    .into_iter()
    .enumerate()
    {
        let case = during(&f, 100 + index as u8, content, b"opaque rejected plaintext");
        let prepared = f
            .store
            .mailbox()
            .prepare_receive(
                case.input(&f, ReceiveContent::DirectMessage),
                &f.local.device,
                &mut Entropy(200),
            )
            .unwrap();
        let result = f.store.mailbox().commit_receive(prepared).unwrap();
        assert!(result.rejected);
        assert!(!result.new_delivery);
        assert!(!result.receipt_queued);
        assert!(!result.catchup_pending);
        no_holder(&f, &case);
    }
    assert!(
        f.store
            .mailbox()
            .receipt_intent_page(f.local.account(), None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
    assert!(
        f.store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 3000)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn block_arriving_after_prepare_fences_edits_deletes_and_reactions_in_the_writer() {
    for kind in 0..3 {
        let f = Fixture::new();
        let base = PacketCase::new(
            &f,
            110,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
            &hub_core::direct_message::DirectMessage::encode_text(
                "keep this original",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
        );
        let prepared = f
            .store
            .mailbox()
            .prepare_receive(
                base.input(&f, ReceiveContent::DirectMessage),
                &f.local.device,
                &mut Entropy(210),
            )
            .unwrap();
        f.store.mailbox().commit_receive(prepared).unwrap();
        let target = base.packet.delivery_id;
        let (content, body) = match kind {
            0 => (
                DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
                encode_canonical_body(&DirectMessageEdit {
                    version: WireVersion::new(),
                    target,
                    text: DirectMessageText::new("blocked edit".to_owned()).unwrap(),
                    ext: Default::default(),
                })
                .unwrap(),
            ),
            1 => (
                DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
                encode_canonical_body(&DirectMessageDelete {
                    version: WireVersion::new(),
                    target,
                    ext: Default::default(),
                })
                .unwrap(),
            ),
            _ => (
                DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
                encode_canonical_body(&DirectMessageReaction {
                    version: WireVersion::new(),
                    target,
                    emojis: vec![
                        hub_core::channel_reaction::ChannelReactionEmoji::new(
                            "\u{1f44d}".to_owned(),
                        )
                        .unwrap(),
                    ]
                    .try_into()
                    .unwrap(),
                    revision: 1,
                    ext: Default::default(),
                })
                .unwrap(),
            ),
        };
        let case = during(&f, 111 + kind, content, &body);
        let prepared = f
            .store
            .mailbox()
            .prepare_receive(
                case.input(&f, ReceiveContent::DirectMessage),
                &f.local.device,
                &mut Entropy(211),
            )
            .unwrap();
        let before = f
            .store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 3000)
            .unwrap();
        block(&f);
        let result = f.store.mailbox().commit_receive(prepared).unwrap();
        assert!(result.rejected);
        no_holder(&f, &case);
        let after = f
            .store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 3000)
            .unwrap();
        assert_eq!(before, after);
        assert!(
            f.store
                .message_archive()
                .reactions(f.local.account(), f.peer.account(), target)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            f.store
                .mailbox()
                .receipt_intent_page(f.local.account(), None, 64)
                .unwrap()
                .entries
                .len(),
            1
        );
    }
}

#[test]
fn mailbox_placeholder_requires_the_exact_existing_held_artifact_witness() {
    let f = Fixture::new();
    let case = PacketCase::new(
        &f,
        120,
        "application/vnd.hub.direct-message.future.v9",
        b"kept opaque",
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::UnknownContent),
            &f.local.device,
            &mut Entropy(220),
        )
        .unwrap();
    f.store.mailbox().commit_receive(prepared).unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .mailbox_placeholders(f.local.account(), f.peer.account())
            .unwrap()
            .len(),
        1
    );
    let original = f
        .store
        .parked_unknown(
            crate::ParkedUnknownCategory::MailboxContent,
            f.peer.account(),
        )
        .unwrap();
    let tx = crate::durable_write(&f.store.database()).unwrap();
    tx.open_table(crate::mailbox::schema::MAILBOX_RECEIVE_IDENTITIES)
        .unwrap()
        .remove(
            held_key(
                f.local.account(),
                &identity(
                    f.local.account(),
                    f.peer.account(),
                    case.packet.delivery_id,
                    1,
                    InnerKind::PACKET,
                ),
            )
            .as_slice(),
        )
        .unwrap();
    tx.commit().unwrap();
    assert!(
        f.store
            .mailbox()
            .mailbox_placeholders(f.local.account(), f.peer.account())
            .unwrap()
            .is_empty()
    );
    let after = f
        .store
        .parked_unknown(
            crate::ParkedUnknownCategory::MailboxContent,
            f.peer.account(),
        )
        .unwrap();
    assert_eq!(original[0].bytes, after[0].bytes);
}
