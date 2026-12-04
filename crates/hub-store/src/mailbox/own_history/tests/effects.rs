//! Current atomic own-history replaces the old fetch-frame effect and direction regressions.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    channel_reaction::ChannelReactionEmoji,
    direct_message::DirectMessageText,
    dm_history::{
        DecodedDmHistoryEntry as Entry, DmHistoryDelete, DmHistoryEdit, DmHistoryEditExt,
        DmHistoryEntry, DmHistoryMessage, DmHistoryReaction, DmHistoryRead,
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
fn sent(f: &Fixture, marker: u8, direction: ActivityDirection) -> Entry {
    let author = if direction == ActivityDirection::SENT {
        f.local.account()
    } else {
        f.peer.account()
    };
    Entry::Message(DmHistoryMessage {
        direction,
        delivery_id: crate::dm_id_fixtures::bound_id(author, marker),
        packet_id: PacketId::from_bytes([marker; 32]),
        created_at_ms: 1000,
        content_type: ContentType::new(
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
        )
        .unwrap(),
        body: BoundedBytes::new(
            hub_core::direct_message::DirectMessage::encode_text(
                "copied own message",
                None,
                crate::dm_id_fixtures::fixture_salt(marker),
            )
            .unwrap(),
        )
        .unwrap(),
        ext: Default::default(),
    })
}

#[test]
fn own_copies_apply_message_edit_reaction_delete_read_without_advancing_live_cursor() {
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
                delivery_id: crate::dm_id_fixtures::bound_id(peer, 10),
                packet_id: PacketId::from_bytes([10; 32]),
                created_at_ms: 1000,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_core::direct_message::DirectMessage::encode_text(
                    "incoming",
                    None,
                    crate::dm_id_fixtures::fixture_salt(10),
                )
                .unwrap(),
            },
            1000,
            &mut Entropy(101),
        )
        .unwrap();
    assert!(apply(&f, 1, sent(&f, 11, ActivityDirection::SENT), 111).changed);
    assert!(!apply(&f, 1, sent(&f, 11, ActivityDirection::SENT), 112).changed);
    assert!(apply(&f, 2, sent(&f, 12, ActivityDirection::SENT), 113).changed);
    let edited = apply(
        &f,
        3,
        Entry::Edit(DmHistoryEdit {
            target: crate::dm_id_fixtures::bound_id(account, 11),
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
            .edit(account, crate::dm_id_fixtures::bound_id(account, 11))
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
                target: crate::dm_id_fixtures::bound_id(account, 11),
                reaction_delivery_id: DeliveryId::from_bytes([14; 16]),
                reactor: account,
                emojis: vec![ChannelReactionEmoji::new("👍".to_owned()).unwrap()]
                    .try_into()
                    .unwrap(),
                revision: 1,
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
            .reactions(account, peer, crate::dm_id_fixtures::bound_id(account, 11))
            .unwrap()
            .len(),
        1
    );
    assert!(
        apply(
            &f,
            5,
            Entry::Delete(DmHistoryDelete {
                target: crate::dm_id_fixtures::bound_id(account, 12),
                direction: hub_core::wire::ActivityDirection::SENT,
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
            .message(account, crate::dm_id_fixtures::bound_id(account, 12))
            .unwrap()
            .is_none()
    );
    let read = apply(
        &f,
        6,
        Entry::Read(DmHistoryRead {
            through_created_at_ms: 1000,
            ext: Default::default(),
        }),
        117,
    );
    assert!(read.changed);
    assert!(
        read.read,
        "a moved read marker dismisses the conversation's notices"
    );
    assert_eq!(
        f.store
            .message_archive()
            .page_at(account, peer, None, 64, 3000)
            .unwrap()
            .read_through_created_at_ms,
        Some(1000)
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
        sent(&f, 21, ActivityDirection::RECEIVED),
        Entry::Reaction(DmHistoryReaction {
            target: crate::dm_id_fixtures::bound_id(f.peer.account(), 21),
            reaction_delivery_id: DeliveryId::from_bytes([22; 16]),
            reactor: outsider,
            emojis: vec![ChannelReactionEmoji::new("👍".to_owned()).unwrap()]
                .try_into()
                .unwrap(),
            revision: 1,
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
    apply(&f, 1, sent(&f, 81, ActivityDirection::SENT), 181);
    let ahead = 3000 + 6 * 60 * 1000;
    let edited = apply(
        &f,
        2,
        Entry::Edit(DmHistoryEdit {
            target: crate::dm_id_fixtures::bound_id(f.local.account(), 81),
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
        .edit(
            f.local.account(),
            crate::dm_id_fixtures::bound_id(f.local.account(), 81),
        )
        .unwrap()
        .unwrap();
    assert_eq!(stored.edited_at_ms(), ahead);
}

fn space_reads() -> hub_core::sibling_wake::SiblingWakeReads {
    hub_core::sibling_wake::SiblingWakeReads {
        version: hub_core::wire::WireVersion::new(),
        reads: hub_core::bounded::BoundedVec::new(vec![hub_core::sibling_wake::WakeRead {
            room: hub_core::ids::RoomId::from_bytes([1; 32]),
            channel: hub_core::ids::RoomChannelId::from_bytes([2; 32]),
            created_at_ms: 1000,
            operation: hub_core::ids::RoomOperationId::from_bytes([3; 32]),
        }])
        .unwrap(),
        ext: Default::default(),
    }
}

/// The account's own Space read positions (owner decision 2026-11-21) arrive through the
/// own-history carrier, change no archive row, and are handed to the application to adopt.
#[test]
fn own_space_reads_copy_is_handed_to_the_application_and_changes_no_archive_row() {
    let f = Fixture::new();
    let account = f.local.account();
    let entry = DmHistoryEntry::encode(9, account, &Entry::SpaceReads(space_reads())).unwrap();
    let body = OwnBody::with_marker(&f, entry, Targets::Local, 130);
    let prepared = f
        .store
        .mailbox()
        .prepare_own_history(body.input(account), &f.local.device, &[], &mut Entropy(130))
        .unwrap();
    let result = f.store.mailbox().commit_own_history(prepared).unwrap();
    assert!(!result.changed && !result.parked && !result.read);
    assert_eq!(result.space_reads.as_deref(), Some(&space_reads()));
}

/// A Space reads row must name the account itself; one naming a contact is refused.
#[test]
fn own_space_reads_copy_about_a_contact_is_refused() {
    let f = Fixture::new();
    let entry =
        DmHistoryEntry::encode(9, f.peer.account(), &Entry::SpaceReads(space_reads())).unwrap();
    let body = OwnBody::with_marker(&f, entry, Targets::Local, 131);
    assert!(matches!(
        f.store.mailbox().prepare_own_history(
            body.input(f.local.account()),
            &f.local.device,
            &[],
            &mut Entropy(131),
        ),
        Err(crate::mailbox::MailboxError::InvalidInput(_))
    ));
}
