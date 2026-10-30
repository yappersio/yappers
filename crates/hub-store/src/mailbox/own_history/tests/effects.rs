//! Current atomic own-history replaces the old fetch-frame effect and direction regressions.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    channel_reaction::ChannelReactionEmoji,
    direct_message::DirectMessageText,
    dm_history::{
        DecodedDmHistoryEntry as Entry, DmHistoryClear, DmHistoryDelete, DmHistoryEdit,
        DmHistoryEditExt, DmHistoryEntry, DmHistoryMessage, DmHistoryReaction, DmHistoryRead,
    },
    wire::{ActivityDirection, ContentType},
};

fn apply(f: &Fixture, sequence: u64, entry: Entry, marker: u8) -> super::super::OwnHistoryCommit {
    let entry = DmHistoryEntry::encode(sequence, f.peer.account(), &entry).unwrap();
    let body = OwnBody::with_marker(f, entry, Targets::Local, marker);
    let prepared = f
        .store
        .mailbox()
        .prepare_own_history(
            body.input(f.local.account()),
            &f.local.device,
            &[],
            &mut Entropy(marker),
        )
        .unwrap();
    f.store.mailbox().commit_own_history(prepared).unwrap()
}
fn sent(marker: u8, direction: ActivityDirection) -> Entry {
    Entry::Message(DmHistoryMessage {
        direction,
        delivery_id: DeliveryId::from_bytes([marker; 16]),
        packet_id: PacketId::from_bytes([marker; 32]),
        created_at_ms: 1000,
        content_type: ContentType::new(crate::MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
        body: BoundedBytes::new(b"copied own message".to_vec()).unwrap(),
        ext: Default::default(),
    })
}

#[test]
fn own_copies_apply_message_edit_reaction_delete_read_clear_without_advancing_live_cursor() {
    let f = Fixture::new();
    let account = f.local.account();
    let peer = f.peer.account();
    let log = [71; 16];
    assert_eq!(
        f.store
            .message_archive()
            .history_cursor(account, f.sibling.device_id(), f.sibling.generation(), log)
            .unwrap(),
        0
    );
    f.store
        .message_archive()
        .admit_copied(
            &f.local.device,
            account,
            crate::CopiedArchiveMessage {
                sibling_device_id: f.local.device.device_id(),
                sibling_device_generation: f.local.device.generation(),
                peer_account_id: peer,
                direction: hub_crypto::LocalMessageDirection::Incoming,
                delivery_id: DeliveryId::from_bytes([10; 16]),
                packet_id: PacketId::from_bytes([10; 32]),
                created_at_ms: 1000,
                content_type: crate::MESSAGE_ARCHIVE_CONTENT_TYPE,
                body: b"incoming",
            },
            1000,
            &mut Entropy(101),
        )
        .unwrap();
    assert!(apply(&f, 1, sent(11, ActivityDirection::SENT), 111).changed);
    assert!(!apply(&f, 1, sent(11, ActivityDirection::SENT), 112).changed);
    assert!(apply(&f, 2, sent(12, ActivityDirection::SENT), 113).changed);
    let edited = apply(
        &f,
        3,
        Entry::Edit(DmHistoryEdit {
            target: DeliveryId::from_bytes([11; 16]),
            edit_delivery_id: DeliveryId::from_bytes([13; 16]),
            edit_packet_id: PacketId::from_bytes([13; 32]),
            edited_at_ms: 1500,
            text: DirectMessageText::new("edited".to_owned()).unwrap(),
            ext: DmHistoryEditExt {
                direction: Some(ActivityDirection::SENT),
                ..Default::default()
            },
        }),
        114,
    );
    assert!(edited.changed);
    assert_eq!(
        f.store
            .message_archive()
            .edit(account, DeliveryId::from_bytes([11; 16]))
            .unwrap()
            .unwrap()
            .edited_at_ms(),
        1500
    );
    assert!(
        apply(
            &f,
            4,
            Entry::Reaction(DmHistoryReaction {
                target: DeliveryId::from_bytes([11; 16]),
                reaction_delivery_id: DeliveryId::from_bytes([14; 16]),
                reactor: account,
                emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
                present: true,
                reacted_at_ms: 1600,
                ext: Default::default(),
            }),
            115
        )
        .changed
    );
    assert_eq!(
        f.store
            .message_archive()
            .reactions(account, peer, DeliveryId::from_bytes([11; 16]))
            .unwrap()
            .len(),
        1
    );
    assert!(
        apply(
            &f,
            5,
            Entry::Delete(DmHistoryDelete {
                target: DeliveryId::from_bytes([12; 16]),
                deleted_at_ms: 1700,
                ext: Default::default()
            }),
            116
        )
        .changed
    );
    assert!(
        f.store
            .message_archive()
            .message(account, DeliveryId::from_bytes([12; 16]))
            .unwrap()
            .is_none()
    );
    assert!(
        apply(
            &f,
            6,
            Entry::Read(DmHistoryRead {
                through_created_at_ms: 1000,
                ext: Default::default()
            }),
            117
        )
        .changed
    );
    assert_eq!(
        f.store
            .message_archive()
            .page_at(account, peer, None, 64, 3000)
            .unwrap()
            .read_through_created_at_ms,
        Some(1000)
    );
    assert!(
        apply(
            &f,
            7,
            Entry::Clear(DmHistoryClear {
                through_created_at_ms: 1000,
                ext: Default::default()
            }),
            118
        )
        .changed
    );
    assert!(
        f.store
            .message_archive()
            .page_at(account, peer, None, 64, 3000)
            .unwrap()
            .messages
            .is_empty()
    );
    assert_eq!(
        f.store
            .message_archive()
            .history_cursor(account, f.sibling.device_id(), f.sibling.generation(), log)
            .unwrap(),
        0
    );
    assert!(
        f.store
            .mailbox()
            .receipt_intent_page(account, None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
}

#[test]
fn received_direction_or_foreign_reactor_never_gets_an_own_copy_ack() {
    let f = Fixture::new();
    let outsider = crate::mailbox::test_support::TestAccount::new(44).account();
    let cases = [
        sent(21, ActivityDirection::RECEIVED),
        Entry::Reaction(DmHistoryReaction {
            target: DeliveryId::from_bytes([21; 16]),
            reaction_delivery_id: DeliveryId::from_bytes([22; 16]),
            reactor: outsider,
            emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
            present: true,
            reacted_at_ms: 1600,
            ext: Default::default(),
        }),
    ];
    for (index, entry) in cases.into_iter().enumerate() {
        let entry = DmHistoryEntry::encode(1, f.peer.account(), &entry).unwrap();
        let body = OwnBody::with_marker(
            &f,
            entry,
            Targets::Local,
            121 + u8::try_from(index).unwrap(),
        );
        assert!(
            f.store
                .mailbox()
                .prepare_own_history(
                    body.input(f.local.account()),
                    &f.local.device,
                    &[],
                    &mut Entropy(123)
                )
                .is_err()
        );
    }
    for service in Fixture::stores() {
        assert!(
            f.store
                .mailbox()
                .pending_acks(f.local.account(), service, 64)
                .unwrap()
                .is_empty()
        );
    }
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
fn a_revoked_sibling_cannot_admit_an_old_signed_copy_beyond_its_frozen_prefix() {
    let f = Fixture::new();
    let account = f.local.account();
    let body = OwnBody::new(&f, message(&f), Targets::Local);
    let revoked = f
        .local
        .root
        .revoke_device(
            f.sibling.device_id(),
            f.sibling.generation(),
            0,
            None,
            hub_core::governance::GovernanceRefs::new(
                f.local.authority.governance_heads().to_vec(),
            )
            .unwrap(),
            2,
        )
        .unwrap();
    let mut operations = f.local.authority.operations().to_vec();
    operations.push(revoked);
    let current = hub_viewbase::ValidatedMailboxAuthority::validate(account, operations).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(account, current)
        .unwrap();
    f.store
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .prepare_own_history(body.input(account), &f.local.device, &[], &mut Entropy(131))
            .is_err()
    );
    assert!(
        f.store
            .message_archive()
            .page_at(account, f.peer.account(), None, 64, 3000)
            .unwrap()
            .messages
            .is_empty()
    );
    for service in Fixture::stores() {
        assert!(
            f.store
                .mailbox()
                .pending_acks(account, service, 64)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn an_own_edit_six_minutes_ahead_is_applied_as_written() {
    let f = Fixture::new();
    apply(&f, 1, sent(81, ActivityDirection::SENT), 181);
    let ahead = 3000 + 6 * 60 * 1000;
    let edited = apply(
        &f,
        2,
        Entry::Edit(DmHistoryEdit {
            target: DeliveryId::from_bytes([81; 16]),
            edit_delivery_id: DeliveryId::from_bytes([82; 16]),
            edit_packet_id: PacketId::from_bytes([82; 32]),
            edited_at_ms: ahead,
            text: DirectMessageText::new("own edit ahead".to_owned()).unwrap(),
            ext: DmHistoryEditExt {
                direction: Some(ActivityDirection::SENT),
                ..Default::default()
            },
        }),
        182,
    );
    assert!(edited.changed);
    let stored = f
        .store
        .message_archive()
        .edit(f.local.account(), DeliveryId::from_bytes([81; 16]))
        .unwrap()
        .unwrap();
    assert_eq!(stored.edited_at_ms(), ahead);
}
