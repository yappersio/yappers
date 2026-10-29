//! Explicit read obligations remain independent from transport ACK and metadata retirement.
use super::*;

#[test]
fn explicit_read_requires_held_revision_and_obeys_current_preference() {
    let f = Fixture::new();
    let case = PacketCase::new(
        &f,
        64,
        crate::MESSAGE_ARCHIVE_CONTENT_TYPE,
        b"read explicitly",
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
        crate::MESSAGE_ARCHIVE_CONTENT_TYPE,
        b"read after storage retention",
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
