//! Existing history deletion/clear rules hide future placeholders without erasing their proof.
use super::*;
use hub_core::{
    direct_message::{DIRECT_MESSAGE_DELETE_CONTENT_TYPE, DirectMessageDelete},
    dm_history::DmHistoryDelete,
    wire::WireVersion,
};

fn opaque(f: &Fixture) -> PacketCase {
    let case = PacketCase::new(
        f,
        122,
        "application/vnd.hub.direct-message.future.v9",
        b"opaque future text",
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(f, ReceiveContent::UnknownContent),
            &f.local.device,
            &mut Entropy(222),
        )
        .unwrap();
    f.store.mailbox().commit_receive(prepared).unwrap();
    case
}

#[test]
fn paired_peer_delete_copied_delete_and_clear_hide_placeholders_but_keep_full_inner() {
    for policy in 0..3 {
        let f = Fixture::new();
        let case = opaque(&f);
        let original = f
            .store
            .parked_unknown(
                crate::ParkedUnknownCategory::MailboxContent,
                f.peer.account(),
            )
            .unwrap();
        assert_eq!(
            f.store
                .mailbox()
                .mailbox_placeholders(f.local.account(), f.peer.account())
                .unwrap()
                .len(),
            1
        );
        match policy {
            0 => {
                let delete = PacketCase::new(
                    &f,
                    123,
                    DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
                    &encode_canonical_body(&DirectMessageDelete {
                        version: WireVersion::new(),
                        target: case.packet.delivery_id,
                        ext: Default::default(),
                    })
                    .unwrap(),
                );
                let prepared = f
                    .store
                    .mailbox()
                    .prepare_receive(
                        delete.input(&f, ReceiveContent::DirectMessage),
                        &f.local.device,
                        &mut Entropy(223),
                    )
                    .unwrap();
                f.store.mailbox().commit_receive(prepared).unwrap();
            }
            1 => {
                f.store
                    .message_archive()
                    .admit_copied_delete(
                        f.local.account(),
                        f.peer.account(),
                        &DmHistoryDelete {
                            target: case.packet.delivery_id,
                            deleted_at_ms: 1500,
                            ext: Default::default(),
                        },
                        2000,
                    )
                    .unwrap();
            }
            _ => {
                f.store
                    .message_archive()
                    .apply_copied_clear_at(f.local.account(), f.peer.account(), 1500, 2000)
                    .unwrap();
            }
        }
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
}

#[test]
fn copied_delete_written_during_block_does_not_hide_a_preblock_placeholder() {
    let f = Fixture::new();
    let case = opaque(&f);
    crate::mailbox::test_support::record_block_interval(
        &f.store,
        f.local.account(),
        f.peer.account(),
        1500,
        Some(2500),
    )
    .unwrap();
    f.store
        .message_archive()
        .admit_copied_delete(
            f.local.account(),
            f.peer.account(),
            &DmHistoryDelete {
                target: case.packet.delivery_id,
                deleted_at_ms: 2000,
                ext: Default::default(),
            },
            3000,
        )
        .unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .mailbox_placeholders(f.local.account(), f.peer.account())
            .unwrap()
            .len(),
        1
    );
}
