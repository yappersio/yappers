use super::super::{
    changes::{DeleteChange, apply_delete_in_write},
    reactions::{
        PreparedReaction, ReactionChange, ReactionOutcome, apply_reaction_in_write, open_reaction,
        prepare_reaction, read_reaction,
    },
};
use super::*;
use hub_core::{
    channel_reaction::ChannelReactionEmoji, direct_message::DirectMessageReaction,
    limits::ALLOWED_CLOCK_SKEW_MS,
};
use redb::ReadableTableMetadata;

pub(super) fn fixture() -> (
    tempfile::TempDir,
    Store,
    DeviceKeyBundle,
    AccountId,
    AccountId,
    DeliveryId,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let device = test_device(1);
    let account = test_account(1);
    let peer = test_account(2);
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 1);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &packet,
        b"target",
        1000,
    )
    .unwrap();
    (dir, store, device, account, peer, packet.delivery_id)
}

pub(super) fn prepared(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    reactor: AccountId,
    emoji: &str,
    present: bool,
    time: u64,
    marker: u8,
) -> PreparedReaction {
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emoji: ChannelReactionEmoji::new(emoji.to_owned()).unwrap(),
        present,
        ext: Default::default(),
    };
    prepare_reaction(
        store,
        device,
        ReactionChange {
            account,
            peer,
            reactor,
            delivery: DeliveryId::from_bytes([marker; 16]),
            packet: PacketId::from_bytes([marker; 32]),
            reacted_at_ms: time,
            body: &body,
        },
        10_000,
        &mut TestEntropy(marker),
    )
    .unwrap()
}

pub(super) fn apply(store: &Store, row: &PreparedReaction) -> ReactionOutcome {
    let write = store.database().begin_write().unwrap();
    let result = apply_reaction_in_write(&write, row).unwrap();
    write.commit().unwrap();
    result
}

pub(super) fn read(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    reactor: AccountId,
    emoji: &str,
) -> Option<PreparedReaction> {
    read_reaction(
        device,
        &store.database().begin_read().unwrap(),
        account,
        peer,
        target,
        reactor,
        ChannelReactionEmoji::new(emoji.to_owned()).unwrap(),
    )
    .unwrap()
}

#[test]
fn known_reaction_winner_tie_remove_and_restart_preserve_sealed_payload() {
    let (dir, store, device, account, peer, target) = fixture();
    let add = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 1000, 10,
    );
    assert_eq!(apply(&store, &add), ReactionOutcome::Applied);
    let remove = prepared(
        &store, &device, account, peer, target, peer, "👍", false, 1000, 11,
    );
    assert_eq!(apply(&store, &remove), ReactionOutcome::Applied);
    let late = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 999, 12,
    );
    assert_eq!(apply(&store, &late), ReactionOutcome::Older);
    let late_tie = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 1000, 10,
    );
    assert_eq!(apply(&store, &late_tie), ReactionOutcome::Older);
    let row = read(&store, &device, account, peer, target, peer, "👍").unwrap();
    assert!(!open_reaction(&device, &row).unwrap().present);
    drop(store);
    let reopened = Store::open(Some(dir.path())).unwrap();
    let row = read(&reopened, &device, account, peer, target, peer, "👍").unwrap();
    assert!(!open_reaction(&device, &row).unwrap().present);
    assert_eq!(row.rank(), (1000, DeliveryId::from_bytes([11; 16])));
}

#[test]
fn known_reaction_future_timestamp_is_clamped_before_winner_comparison() {
    let (_dir, store, device, account, peer, target) = fixture();
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
        present: true,
        ext: Default::default(),
    };
    let row = prepare_reaction(
        &store,
        &device,
        ReactionChange {
            account,
            peer,
            reactor: account,
            delivery: DeliveryId::from_bytes([10; 16]),
            packet: PacketId::from_bytes([10; 32]),
            reacted_at_ms: u64::MAX,
            body: &body,
        },
        1000,
        &mut TestEntropy(91),
    )
    .unwrap();
    assert_eq!(row.rank().0, 1000 + ALLOWED_CLOCK_SKEW_MS);
    assert_eq!(apply(&store, &row), ReactionOutcome::Applied);
    let opened = read(&store, &device, account, peer, target, account, "👍").unwrap();
    assert_eq!(opened.rank().0, 1000 + ALLOWED_CLOCK_SKEW_MS);
}

#[test]
fn known_reaction_requires_participant_and_matching_existing_target() {
    let (_dir, store, device, account, peer, target) = fixture();
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
        present: true,
        ext: Default::default(),
    };
    assert!(matches!(
        prepare_reaction(
            &store,
            &device,
            ReactionChange {
                account,
                peer,
                reactor: test_account(3),
                delivery: DeliveryId::from_bytes([10; 16]),
                packet: PacketId::from_bytes([10; 32]),
                reacted_at_ms: 1000,
                body: &body,
            },
            1000,
            &mut TestEntropy(91)
        ),
        Err(MessageArchiveStoreError::InvalidEnvelope)
    ));
    let missing = prepared(
        &store,
        &device,
        account,
        peer,
        DeliveryId::from_bytes([99; 16]),
        peer,
        "👍",
        true,
        1000,
        10,
    );
    assert_eq!(apply(&store, &missing), ReactionOutcome::MissingTarget);
    let other_conversation = prepared(
        &store,
        &device,
        account,
        test_account(3),
        target,
        account,
        "👍",
        true,
        1000,
        11,
    );
    assert_eq!(
        apply(&store, &other_conversation),
        ReactionOutcome::WrongConversation
    );
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_PENDING)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
}

#[test]
fn known_reaction_group_cas_refuses_stale_prepare_without_erasing_newer_winner() {
    let (_dir, store, device, account, peer, target) = fixture();
    let first = prepared(
        &store, &device, account, peer, target, account, "👍", true, 1000, 10,
    );
    let second = prepared(
        &store, &device, account, peer, target, account, "👍", false, 1100, 11,
    );
    assert_eq!(apply(&store, &second), ReactionOutcome::Applied);
    assert_eq!(apply(&store, &first), ReactionOutcome::RetryPrepared);
    let fresh = prepared(
        &store, &device, account, peer, target, account, "👍", true, 1000, 10,
    );
    assert_eq!(apply(&store, &fresh), ReactionOutcome::Older);
    assert!(
        !open_reaction(
            &device,
            &read(&store, &device, account, peer, target, account, "👍").unwrap()
        )
        .unwrap()
        .present
    );
}

#[test]
fn known_reaction_twenty_bound_counts_removals_and_evicts_oldest_removal_per_reactor() {
    let (_dir, store, device, account, peer, target) = fixture();
    let emoji = [
        "😀", "😃", "😄", "😁", "😆", "😅", "😂", "🙂", "🙃", "😉", "😊", "😇", "🥰", "😍", "🤩",
        "😘", "😗", "😚", "😙", "🥲", "😋",
    ];
    for (i, emoji) in emoji[..20].iter().enumerate() {
        let row = prepared(
            &store,
            &device,
            account,
            peer,
            target,
            account,
            emoji,
            true,
            1000 + i as u64,
            10 + i as u8,
        );
        assert_eq!(apply(&store, &row), ReactionOutcome::Applied);
    }
    let full = prepared(
        &store, &device, account, peer, target, account, emoji[20], true, 2000, 40,
    );
    assert_eq!(apply(&store, &full), ReactionOutcome::AtCapacity);
    let other_reactor = prepared(
        &store, &device, account, peer, target, peer, emoji[20], true, 2000, 41,
    );
    assert_eq!(apply(&store, &other_reactor), ReactionOutcome::Applied);
    for (i, time) in [(0, 3000), (1, 4000)] {
        let removal = prepared(
            &store,
            &device,
            account,
            peer,
            target,
            account,
            emoji[i],
            false,
            time,
            50 + i as u8,
        );
        assert_eq!(apply(&store, &removal), ReactionOutcome::Applied);
    }
    let new = prepared(
        &store, &device, account, peer, target, account, emoji[20], true, 5000, 60,
    );
    assert_eq!(apply(&store, &new), ReactionOutcome::Applied);
    assert!(read(&store, &device, account, peer, target, account, emoji[0]).is_none());
    let retained = read(&store, &device, account, peer, target, account, emoji[1]).unwrap();
    assert!(!open_reaction(&device, &retained).unwrap().present);
    assert_eq!(
        store
            .database()
            .begin_read()
            .unwrap()
            .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .len()
            .unwrap(),
        21
    );
}

#[test]
fn known_reaction_delete_cleanup_is_atomic_and_local_clear_cleans_other_targets() {
    let (_dir, store, device, account, peer, target) = fixture();
    let second = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 2);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &second,
        b"second",
        1000,
    )
    .unwrap();
    for (target, reactor, marker) in [
        (target, account, 10),
        (target, peer, 11),
        (second.delivery_id, account, 12),
    ] {
        let row = prepared(
            &store, &device, account, peer, target, reactor, "👍", true, 1000, marker,
        );
        assert_eq!(apply(&store, &row), ReactionOutcome::Applied);
    }
    let change = DeleteChange {
        account_id: account,
        author_account_id: account,
        peer_account_id: peer,
        target,
        delete_delivery_id: DeliveryId::from_bytes([20; 16]),
        deleted_at_ms: 2000,
    };
    {
        let write = store.database().begin_write().unwrap();
        apply_delete_in_write(&write, &change).unwrap();
        assert_eq!(
            write
                .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
                .unwrap()
                .len()
                .unwrap(),
            1
        );
        // Drop without commit: message deletion and reaction removal roll back together.
    }
    assert_eq!(
        store
            .database()
            .begin_read()
            .unwrap()
            .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .len()
            .unwrap(),
        3
    );
    assert_eq!(
        store
            .database()
            .begin_read()
            .unwrap()
            .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .unwrap()
            .len()
            .unwrap(),
        2
    );
    let write = store.database().begin_write().unwrap();
    apply_delete_in_write(&write, &change).unwrap();
    write.commit().unwrap();
    let late = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 3000, 30,
    );
    assert_eq!(apply(&store, &late), ReactionOutcome::Tombstoned);
    assert_eq!(
        store
            .database()
            .begin_read()
            .unwrap()
            .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .len()
            .unwrap(),
        1
    );
    store
        .message_archive()
        .clear_conversation(account, peer)
        .unwrap();
    assert_eq!(
        store
            .database()
            .begin_read()
            .unwrap()
            .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
}

#[test]
fn known_reaction_sealed_ciphertext_tamper_and_wrong_device_cannot_be_promoted() {
    let (_dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 1000, 10,
    );
    assert_eq!(apply(&store, &row), ReactionOutcome::Applied);
    assert!(open_reaction(&test_device(2), &row).is_err());
    let write = store.database().begin_write().unwrap();
    {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).unwrap();
        let (key, mut value) = {
            let mut rows = table.iter().unwrap();
            let (key, value) = rows.next().unwrap().unwrap();
            (key.value().to_vec(), value.value().to_vec())
        };
        let body_len = value.len() - super::super::codec::CHECKSUM_BYTES;
        value[body_len - 1] ^= 1;
        let checksum =
            super::super::codec::checksum("hub.message-archive-reaction.v1", &value[..body_len]);
        value[body_len..].copy_from_slice(checksum.as_bytes());
        table.insert(key.as_slice(), value.as_slice()).unwrap();
    }
    write.commit().unwrap();
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
        present: false,
        ext: Default::default(),
    };
    assert!(
        prepare_reaction(
            &store,
            &device,
            ReactionChange {
                account,
                peer,
                reactor: peer,
                delivery: DeliveryId::from_bytes([11; 16]),
                packet: PacketId::from_bytes([11; 32]),
                reacted_at_ms: 1100,
                body: &body,
            },
            10_000,
            &mut TestEntropy(91)
        )
        .is_err()
    );
    assert_eq!(
        store
            .database()
            .begin_read()
            .unwrap()
            .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .unwrap()
            .len()
            .unwrap(),
        1
    );
}

#[test]
fn reaction_schema106_migration_is_empty_rollback_safe_and_preserves_existing_archive() {
    let (dir, store, _, _, _, _) = fixture();
    let write = store.database().begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 105);
    write.commit().unwrap();
    drop(store);
    crate::schema_init::fail_next_migration();
    assert!(Store::open(Some(dir.path())).is_err());
    {
        let database = redb::Database::open(dir.path().join("hub.redb")).unwrap();
        let read = database.begin_read().unwrap();
        assert_eq!(
            read.open_table(schema::META)
                .unwrap()
                .get(schema::SCHEMA_VERSION_KEY)
                .unwrap()
                .unwrap()
                .value(),
            105
        );
        assert!(read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).is_err());
        assert_eq!(
            read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)
                .unwrap()
                .len()
                .unwrap(),
            1
        );
    }
    let reopened = Store::open(Some(dir.path())).unwrap();
    assert_eq!(
        reopened.schema_version().unwrap(),
        crate::CURRENT_SCHEMA_VERSION
    );
    let read = reopened.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .unwrap()
            .len()
            .unwrap(),
        1
    );
}

#[test]
fn known_reaction_keys_hold_only_fixed_opaque_device_indexes() {
    let (_dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 1000, 10,
    );
    assert_eq!(apply(&store, &row), ReactionOutcome::Applied);
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).unwrap();
    let (key, _) = table.iter().unwrap().next().unwrap().unwrap();
    let index = hub_crypto::local_message::local_reaction_emoji_index(
        &device,
        &ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
    )
    .unwrap();
    assert_eq!(key.value().len(), 144);
    assert_eq!(&key.value()[112..], index.as_bytes());
    assert_eq!(open_reaction(&device, &row).unwrap().emoji.as_str(), "👍");
}

#[test]
fn known_reaction_group_checks_key_and_reaction_value_bounds_before_snapshot_copy() {
    for mutation in 0..3 {
        let (_dir, store, device, account, peer, target) = fixture();
        let row = prepared(
            &store, &device, account, peer, target, peer, "👍", true, 1000, 10,
        );
        assert_eq!(apply(&store, &row), ReactionOutcome::Applied);
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).unwrap();
            let (original_key, original_value) = {
                let mut rows = table.iter().unwrap();
                let (key, value) = rows.next().unwrap().unwrap();
                (key.value().to_vec(), value.value().to_vec())
            };
            table.remove(original_key.as_slice()).unwrap();
            let mut key = original_key;
            let mut value = original_value;
            match mutation {
                0 => {
                    key.pop();
                }
                1 => key.push(0),
                _ => value.resize(super::super::reactions::max_value_bytes() + 1, 0),
            }
            table.insert(key.as_slice(), value.as_slice()).unwrap();
        }
        write.commit().unwrap();
        let body = DirectMessageReaction {
            version: WireVersion::new(),
            target,
            emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
            present: false,
            ext: Default::default(),
        };
        assert!(matches!(
            prepare_reaction(
                &store,
                &device,
                ReactionChange {
                    account,
                    peer,
                    reactor: peer,
                    delivery: DeliveryId::from_bytes([11; 16]),
                    packet: PacketId::from_bytes([11; 32]),
                    reacted_at_ms: 1100,
                    body: &body,
                },
                10_000,
                &mut TestEntropy(91)
            ),
            Err(MessageArchiveStoreError::InvalidRecord)
        ));
    }
}

#[test]
fn known_reaction_target_delete_has_a_forty_plus_one_scan_guard_and_rolls_back() {
    let (_dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 1000, 10,
    );
    assert_eq!(apply(&store, &row), ReactionOutcome::Applied);
    let write = store.database().begin_write().unwrap();
    {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).unwrap();
        let (key, value) = {
            let mut rows = table.iter().unwrap();
            let (key, value) = rows.next().unwrap().unwrap();
            (key.value().to_vec(), value.value().to_vec())
        };
        table.remove(key.as_slice()).unwrap();
        for marker in 0..41_u8 {
            let mut key = key.clone();
            key[143] = marker;
            table.insert(key.as_slice(), value.as_slice()).unwrap();
        }
    }
    write.commit().unwrap();
    {
        let write = store.database().begin_write().unwrap();
        assert!(
            apply_delete_in_write(
                &write,
                &DeleteChange {
                    account_id: account,
                    author_account_id: account,
                    peer_account_id: peer,
                    target,
                    delete_delivery_id: DeliveryId::from_bytes([20; 16]),
                    deleted_at_ms: 2000,
                }
            )
            .is_err()
        );
    }
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .unwrap()
            .len()
            .unwrap(),
        1
    );
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .len()
            .unwrap(),
        41
    );
}

#[test]
fn known_reaction_preserves_a_valid_full_1024_byte_opaque_extension_region() {
    use hub_core::codec::ExtensionRegion;
    let (_dir, store, device, account, peer, target) = fixture();
    // Existing region codec: even unknown field2, LEB128 length1019. Its
    // three entry bytes plus two length-prefix bytes exactly consume1024.
    let mut entries = vec![2_u8, 0xfb, 0x07];
    entries.resize(1022, 0);
    let ext: hub_core::codec::OpaqueExtensions =
        postcard::from_bytes(&postcard::to_allocvec(&entries).unwrap()).unwrap();
    assert_eq!(ext.encoded_len(), 1024);
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
        present: true,
        ext,
    };
    let row = prepare_reaction(
        &store,
        &device,
        ReactionChange {
            account,
            peer,
            reactor: peer,
            delivery: DeliveryId::from_bytes([10; 16]),
            packet: PacketId::from_bytes([10; 32]),
            reacted_at_ms: 1000,
            body: &body,
        },
        10_000,
        &mut TestEntropy(91),
    )
    .unwrap();
    assert_eq!(apply(&store, &row), ReactionOutcome::Applied);
    let kept = read(&store, &device, account, peer, target, peer, "👍").unwrap();
    assert_eq!(open_reaction(&device, &kept).unwrap().ext, body.ext);
}
