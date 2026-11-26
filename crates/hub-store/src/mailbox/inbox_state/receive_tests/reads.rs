//! Explicit read obligations remain independent from transport ACK and metadata retirement.
use super::*;

#[test]
fn user_read_marker_drains_all_messages_in_bounded_restartable_pages() {
    let f = Fixture::new();
    for id in 1..=65 {
        let case = PacketCase::new(
            &f,
            id,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
            &hub_core::direct_message::DirectMessage::encode_text(
                "read through",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
        );
        let prepared = f
            .store
            .mailbox()
            .prepare_receive(
                case.input(&f, ReceiveContent::DirectMessage),
                &f.local.device,
                &mut Entropy(id),
            )
            .unwrap();
        f.store.mailbox().commit_receive(prepared).unwrap();
    }
    let account = f.local.account();
    f.store
        .message_archive()
        .mark_read_through_with_outcome_at(account, f.peer.account(), 65, 3000, false)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .stage_read_receipts(account, &f.local.device, 3000, 5000)
            .unwrap()
    );
    let reads = |store: &crate::Store| {
        let mut after = None;
        let mut reads = Vec::new();
        loop {
            let page = store
                .mailbox()
                .receipt_intent_page(account, after.as_ref(), 64)
                .unwrap();
            reads.extend(
                page.entries
                    .into_iter()
                    .filter(|row| row.receipt_state == ReceiptState::READ),
            );
            after = page.after;
            if after.is_none() {
                return reads;
            }
        }
    };
    assert_eq!(reads(&f.store).len(), 64);
    let Fixture {
        directory,
        store,
        local,
        ..
    } = f;
    drop(store);
    let store = crate::Store::open(Some(directory.path())).unwrap();
    assert!(
        store
            .mailbox()
            .stage_read_receipts(account, &local.device, 4000, 5000)
            .unwrap()
    );
    let rows = reads(&store);
    assert_eq!(rows.len(), 65);
    assert!(
        rows.iter()
            .all(|row| row.peer != account && (8000..=9000).contains(&row.not_before_ms))
    );
    assert!(
        !store
            .mailbox()
            .stage_read_receipts(account, &local.device, 4000, 5000)
            .unwrap()
    );
}

#[test]
fn user_read_marker_respects_receipt_privacy_at_mark_and_drain() {
    for disable_before_mark in [false, true] {
        let f = Fixture::new();
        let case = PacketCase::new(
            &f,
            66,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
            &hub_core::direct_message::DirectMessage::encode_text(
                "private read",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
        );
        let prepared = f
            .store
            .mailbox()
            .prepare_receive(
                case.input(&f, ReceiveContent::DirectMessage),
                &f.local.device,
                &mut Entropy(166),
            )
            .unwrap();
        f.store.mailbox().commit_receive(prepared).unwrap();
        if disable_before_mark {
            f.store
                .mailbox()
                .set_receipt_preference(f.local.account(), ReceiptPreference::Disabled)
                .unwrap();
        }
        f.store
            .message_archive()
            .mark_read_through_with_outcome_at(f.local.account(), f.peer.account(), 1, 3000, false)
            .unwrap();
        f.store
            .mailbox()
            .set_receipt_preference(f.local.account(), ReceiptPreference::Disabled)
            .unwrap();
        f.store
            .mailbox()
            .stage_read_receipts(f.local.account(), &f.local.device, 3000, 5000)
            .unwrap();
        let rows = f
            .store
            .mailbox()
            .receipt_intent_page(f.local.account(), None, 64)
            .unwrap();
        assert!(
            rows.entries
                .iter()
                .all(|row| row.receipt_state != ReceiptState::READ)
        );
    }
}

#[test]
fn explicit_read_requires_held_revision_and_obeys_current_preference() {
    let f = Fixture::new();
    let case = PacketCase::new(
        &f,
        64,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "read explicitly",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    assert!(matches!(
        f.store.mailbox().queue_read_receipt(
            f.local.account(),
            f.peer.account(),
            case.packet.delivery_id,
            1,
            &f.local.device,
            3000,
            5000
        ),
        Err(MailboxError::NotFound)
    ));
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(164),
        )
        .unwrap();
    f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(
        f.store
            .mailbox()
            .queue_read_receipt(
                f.local.account(),
                f.peer.account(),
                case.packet.delivery_id,
                1,
                &f.local.device,
                3000,
                5000
            )
            .unwrap()
    );
    assert!(
        !f.store
            .mailbox()
            .queue_read_receipt(
                f.local.account(),
                f.peer.account(),
                case.packet.delivery_id,
                1,
                &f.local.device,
                4000,
                5000
            )
            .unwrap()
    );
    assert!(matches!(
        f.store.mailbox().queue_read_receipt(
            f.local.account(),
            f.peer.account(),
            case.packet.delivery_id,
            2,
            &f.local.device,
            4000,
            5000
        ),
        Err(MailboxError::NotFound)
    ));
    let rows = f
        .store
        .mailbox()
        .receipt_intent_page(f.local.account(), None, 64)
        .unwrap();
    assert_eq!(rows.entries.len(), 2);
    assert_eq!(
        rows.entries
            .iter()
            .filter(|row| row.receipt_state == ReceiptState::READ)
            .count(),
        1
    );
    f.store
        .mailbox()
        .set_receipt_preference(f.local.account(), ReceiptPreference::Disabled)
        .unwrap();
    assert!(
        !f.store
            .mailbox()
            .queue_read_receipt(
                f.local.account(),
                f.peer.account(),
                case.packet.delivery_id,
                1,
                &f.local.device,
                5000,
                5000
            )
            .unwrap()
    );
}

#[test]
fn late_read_uses_shared_archive_and_inbox_after_disposable_mailbox_metadata_expires() {
    let f = Fixture::new();
    let case = PacketCase::new(
        &f,
        65,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "read after storage retention",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(165),
        )
        .unwrap();
    f.store.mailbox().commit_receive(prepared).unwrap();
    let now = case.header.not_after + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1;
    let page = f
        .store
        .mailbox()
        .cleanup_receive(f.local.account(), now, ReceiveCleanupCursor::default())
        .unwrap();
    f.store
        .mailbox()
        .cleanup_receive(f.local.account(), now, page.next.unwrap())
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .held_disposition(f.local.account(), Fixture::stores()[0], case.header.copy_id)
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .queue_read_receipt(
                f.local.account(),
                f.peer.account(),
                case.packet.delivery_id,
                1,
                &f.local.device,
                now,
                5000
            )
            .unwrap()
    );
    assert!(matches!(
        f.store.mailbox().queue_read_receipt(
            f.local.account(),
            f.peer.account(),
            case.packet.delivery_id,
            2,
            &f.local.device,
            now,
            5000
        ),
        Err(MailboxError::NotFound)
    ));
}
