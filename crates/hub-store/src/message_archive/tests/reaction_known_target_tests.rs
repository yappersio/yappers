use super::super::{CopiedArchiveMessage, MessageArchiveHistoryEntry};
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
        admitted_at_ms: 2000,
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
                    admitted_at_ms: 2000,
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

fn pending_bytes(store: &Store) -> Vec<(Vec<u8>, Vec<u8>)> {
    let read = store.database().begin_read().unwrap();
    read.open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .unwrap()
        .iter()
        .unwrap()
        .map(|row| {
            let (key, value) = row.unwrap();
            (key.value().to_vec(), value.value().to_vec())
        })
        .collect()
}
fn queue(store: &Store, row: &PreparedReaction) -> ReactionOutcome {
    let write = store.database().begin_write().unwrap();
    let outcome = super::super::reactions::queue_reaction_in_write(&write, row).unwrap();
    write.commit().unwrap();
    outcome
}
#[test]
fn reaction_pending_survives_target_and_restart_until_prepared_settlement_then_delete_clears() {
    let (dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    let row = prepared(
        &store,
        &device,
        account,
        peer,
        packet.delivery_id,
        peer,
        "👍",
        true,
        100,
        9,
    );
    assert_eq!(queue(&store, &row), ReactionOutcome::MissingTarget);
    let before = pending_bytes(&store);
    assert_eq!(before.len(), 2);
    assert_eq!(queue(&store, &row), ReactionOutcome::MissingTarget);
    assert_eq!(pending_bytes(&store), before);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &packet,
        b"late",
        20_000,
    )
    .unwrap();
    assert_eq!(pending_bytes(&store), before);
    assert!(
        read(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            "👍"
        )
        .is_none()
    );
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    assert_eq!(pending_bytes(&store), before);
    let write = store.database().begin_write().unwrap();
    apply_delete_in_write(
        &write,
        &DeleteChange {
            account_id: account,
            peer_account_id: peer,
            author_account_id: account,
            target: packet.delivery_id,
            delete_delivery_id: DeliveryId::from_bytes([91; 16]),
            deleted_at_ms: 200,
            admitted_at_ms: 20_001,
        },
    )
    .unwrap();
    write.commit().unwrap();
    assert!(pending_bytes(&store).is_empty());
    assert_eq!(queue(&store, &row), ReactionOutcome::Tombstoned);
}
#[test]
fn matching_pending_delete_removes_retained_reaction_atomically() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    let row = prepared(
        &store,
        &device,
        account,
        peer,
        packet.delivery_id,
        peer,
        "👍",
        true,
        100,
        9,
    );
    queue(&store, &row);
    let write = store.database().begin_write().unwrap();
    apply_delete_in_write(
        &write,
        &DeleteChange {
            account_id: account,
            peer_account_id: peer,
            author_account_id: account,
            target: packet.delivery_id,
            delete_delivery_id: DeliveryId::from_bytes([91; 16]),
            deleted_at_ms: 200,
            admitted_at_ms: 20_000,
        },
    )
    .unwrap();
    write.commit().unwrap();
    assert_eq!(pending_bytes(&store).len(), 4);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &packet,
        b"late",
        20_001,
    )
    .unwrap();
    assert!(pending_bytes(&store).is_empty());
    assert_eq!(queue(&store, &row), ReactionOutcome::Tombstoned);
}
#[test]
fn wrong_conversation_target_discards_both_pending_twins() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(
        &device,
        account,
        test_account(3),
        LocalMessageDirection::Outgoing,
        77,
    );
    let row = prepared(
        &store,
        &device,
        account,
        peer,
        packet.delivery_id,
        peer,
        "👍",
        true,
        100,
        9,
    );
    queue(&store, &row);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &packet,
        b"other",
        20_000,
    )
    .unwrap();
    drain_pending_cleanup(&store, account);
    assert!(pending_bytes(&store).is_empty());
    assert_eq!(queue(&store, &row), ReactionOutcome::WrongConversation);
}
#[test]
fn reaction_and_delete_share_exactly_1024_pending_sources() {
    let (_dir, store, device, account, peer, _) = fixture();
    let row = prepared(
        &store,
        &device,
        account,
        peer,
        DeliveryId::from_bytes([77; 16]),
        peer,
        "👍",
        true,
        100,
        9,
    );
    queue(&store, &row);
    let original = pending_bytes(&store);
    let write = store.database().begin_write().unwrap();
    for i in 1..=1024_u64 {
        let mut source = [0; 16];
        source[8..].copy_from_slice(&i.to_be_bytes());
        apply_delete_in_write(
            &write,
            &DeleteChange {
                account_id: account,
                peer_account_id: peer,
                author_account_id: account,
                target: DeliveryId::from_bytes([88; 16]),
                delete_delivery_id: DeliveryId::from_bytes(source),
                deleted_at_ms: 100,
                admitted_at_ms: 10_000 + i,
            },
        )
        .unwrap();
    }
    write.commit().unwrap();
    let rows = pending_bytes(&store);
    assert_eq!(rows.len(), 2048);
    assert!(
        original
            .iter()
            .all(|(key, _)| !rows.iter().any(|(retained, _)| retained == key))
    );
}
#[test]
fn malformed_reaction_pending_stays_byte_exact_and_its_target_admits() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    let row = prepared(
        &store,
        &device,
        account,
        peer,
        packet.delivery_id,
        peer,
        "👍",
        true,
        100,
        9,
    );
    queue(&store, &row);
    let mut rows = pending_bytes(&store);
    let (key, value) = rows.iter_mut().find(|(key, _)| key[0] == 1).unwrap();
    *value.last_mut().unwrap() ^= 1;
    let (key, value) = (key.clone(), value.clone());
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .unwrap()
        .insert(key.as_slice(), value.as_slice())
        .unwrap();
    write.commit().unwrap();
    // A malformed pending reaction no longer blocks its target: admission proceeds, and the
    // damaged row stays byte-exact where it was until the deferred repair quarantines it.
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &packet,
        b"late",
        20_000,
    )
    .unwrap();
    assert!(
        pending_bytes(&store)
            .iter()
            .any(|(retained, bytes)| *retained == key && *bytes == value)
    );
}

#[test]
fn legacy_v1_reaction_remains_readable_and_next_winner_is_local_v2() {
    let (_dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 100, 9,
    );
    assert_eq!(apply(&store, &row), ReactionOutcome::Applied);
    let read_tx = store.database().begin_read().unwrap();
    let table = read_tx
        .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
        .unwrap();
    let key = {
        let (key, _) = table.iter().unwrap().next().unwrap().unwrap();
        key.value().to_vec()
    };
    drop(table);
    drop(read_tx);
    let legacy = super::super::reactions::legacy_v1_test_row(&device, &row, &mut TestEntropy(91));
    assert_eq!(&legacy[..2], &1_u16.to_be_bytes());
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
        .unwrap()
        .insert(key.as_slice(), legacy.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(
        open_reaction(
            &device,
            &read(&store, &device, account, peer, target, peer, "👍").unwrap()
        )
        .unwrap()
        .present
    );
    let next = prepared(
        &store, &device, account, peer, target, peer, "👍", false, 101, 10,
    );
    assert_eq!(apply(&store, &next), ReactionOutcome::Applied);
    let read_tx = store.database().begin_read().unwrap();
    assert_eq!(
        &read_tx
            .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value()[..2],
        &2_u16.to_be_bytes()
    );
}

fn malformed_pending_source(
    store: &Store,
    account: AccountId,
    oversized: bool,
) -> (Vec<u8>, Vec<u8>) {
    let mut key = vec![1];
    key.extend_from_slice(account.as_bytes());
    key.extend_from_slice(&[77; 16]);
    key.extend_from_slice(&[9; 16]);
    let mut value = vec![0, 1, 3];
    value.resize(
        if oversized {
            hub_crypto::MAX_SEALED_LOCAL_MESSAGE_BYTES + 513
        } else {
            72
        },
        91,
    );
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .unwrap()
        .insert(key.as_slice(), value.as_slice())
        .unwrap();
    write.commit().unwrap();
    (key, value)
}
#[test]
fn pending_repair_preserves_exact_corrupt_original_and_conflict_rolls_back() {
    let (_dir, store, _device, account, _peer, _) = fixture();
    let original = malformed_pending_source(&store, account, false);
    super::super::repair::repair(&store).unwrap();
    assert!(pending_bytes(&store).is_empty());
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE).unwrap();
    let (key, value) = {
        let (key, value) = table.iter().unwrap().next().unwrap().unwrap();
        (key.value().to_vec(), value.value().to_vec())
    };
    let mut expected = vec![2];
    expected.extend_from_slice(&(original.0.len() as u32).to_be_bytes());
    expected.extend_from_slice(&original.0);
    expected.extend_from_slice(&(original.1.len() as u32).to_be_bytes());
    expected.extend_from_slice(&original.1);
    assert_eq!(value, expected);
    drop(table);
    drop(read);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)
        .unwrap()
        .insert(key.as_slice(), b"different original".as_slice())
        .unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .unwrap()
        .insert(original.0.as_slice(), original.1.as_slice())
        .unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_USAGE)
        .unwrap()
        .remove(super::super::repair::REPAIR_KEY)
        .unwrap();
    write.commit().unwrap();
    assert!(super::super::repair::repair(&store).is_err());
    assert_eq!(pending_bytes(&store), vec![original]);
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        b"different original".as_slice()
    );
}
#[test]
fn oversized_pending_repair_preserves_source_without_copying_or_clipping() {
    let (_dir, store, _device, account, _peer, _) = fixture();
    let original = malformed_pending_source(&store, account, true);
    assert!(super::super::repair::repair(&store).is_err());
    assert_eq!(pending_bytes(&store), vec![original]);
    assert_eq!(
        store
            .database()
            .begin_read()
            .unwrap()
            .open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
}

fn prepare_target(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    packet: &PacketEnvelope,
    body: &[u8],
) -> super::super::model::PreparedMessageArchiveInsert {
    super::super::admission::prepare_insert(
        store,
        device,
        account,
        LocalMessageDirection::Outgoing,
        packet,
        body,
        20_000,
        &mut TestEntropy(101),
    )
    .unwrap()
}
fn commit_target(
    store: &Store,
    plan: &super::super::model::PreparedMessageArchiveInsert,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    let write = store.database().begin_write().unwrap();
    let result = super::super::admission::apply_prepared_in_write_default(&write, plan)?;
    write.commit().unwrap();
    Ok(result)
}
#[test]
fn prepared_target_settles_matching_pending_lww_and_publishes_only_sealed_winner() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    for (present, time, source) in [(true, 100, 9), (false, 102, 10), (true, 101, 11)] {
        queue(
            &store,
            &prepared(
                &store,
                &device,
                account,
                peer,
                packet.delivery_id,
                peer,
                "👍",
                present,
                time,
                source,
            ),
        );
    }
    let plan = prepare_target(&store, &device, account, &packet, b"late");
    commit_target(&store, &plan).unwrap();
    assert!(pending_bytes(&store).is_empty());
    let kept = read(
        &store,
        &device,
        account,
        peer,
        packet.delivery_id,
        peer,
        "👍",
    )
    .unwrap();
    assert!(!open_reaction(&device, &kept).unwrap().present);
    assert_eq!(kept.rank(), (102, DeliveryId::from_bytes([10; 16])));
    let entries = store
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap()
        .entries;
    let reactions = entries
        .iter()
        .filter_map(|entry| {
            if let MessageArchiveHistoryEntry::Reaction { reaction, .. } = entry {
                Some(reaction)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(reactions.len(), 1);
    assert_eq!(reactions[0].target(), packet.delivery_id);
    assert!(!reactions[0].open(&device).unwrap().present);
    assert!(super::super::audit::audit(&store.database()).is_ok());
}
#[test]
fn settlement_never_opens_wrong_conversation_ciphertext_and_discards_its_twins() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    let foreign_device = test_device(2);
    let foreign_peer = test_account(3);
    let wrong = prepared(
        &store,
        &foreign_device,
        account,
        foreign_peer,
        packet.delivery_id,
        foreign_peer,
        "👍",
        true,
        100,
        9,
    );
    queue(&store, &wrong);
    let right = prepared(
        &store,
        &device,
        account,
        peer,
        packet.delivery_id,
        peer,
        "👍",
        true,
        101,
        10,
    );
    queue(&store, &right);
    let plan = prepare_target(&store, &device, account, &packet, b"late");
    commit_target(&store, &plan).unwrap();
    drain_pending_cleanup(&store, account);
    assert!(pending_bytes(&store).is_empty());
    assert!(
        read(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            "👍"
        )
        .is_some()
    );
    assert!(
        read(
            &store,
            &device,
            account,
            foreign_peer,
            packet.delivery_id,
            foreign_peer,
            "👍"
        )
        .is_none()
    );
}
#[test]
fn matching_pending_change_after_prepare_rejects_without_partial_target_or_consumption() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            "👍",
            true,
            100,
            9,
        ),
    );
    let plan = prepare_target(&store, &device, account, &packet, b"late");
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            "👍",
            false,
            101,
            10,
        ),
    );
    let before = pending_bytes(&store);
    assert!(matches!(
        commit_target(&store, &plan),
        Err(MessageArchiveStoreError::PreparedStateChanged)
    ));
    assert_eq!(pending_bytes(&store), before);
    assert!(
        store
            .message_archive()
            .message(account, packet.delivery_id)
            .unwrap()
            .is_none()
    );
    commit_target(
        &store,
        &prepare_target(&store, &device, account, &packet, b"late"),
    )
    .unwrap();
    assert!(pending_bytes(&store).is_empty());
    assert!(
        !open_reaction(
            &device,
            &read(
                &store,
                &device,
                account,
                peer,
                packet.delivery_id,
                peer,
                "👍"
            )
            .unwrap()
        )
        .unwrap()
        .present
    );
}
#[test]
fn existing_target_group_change_rejects_pending_plan_without_consuming_originals() {
    let (_dir, store, device, account, peer, target) = fixture();
    let pending = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 100, 9,
    );
    let write = store.database().begin_write().unwrap();
    super::super::changes::insert_pending_reaction_in_write(
        &write,
        super::super::reactions::PendingReaction::from_prepared(&pending).unwrap(),
    )
    .unwrap();
    write.commit().unwrap();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 1);
    let plan = prepare_target(&store, &device, account, &packet, b"target");
    let newer = prepared(
        &store, &device, account, peer, target, peer, "👍", false, 101, 10,
    );
    assert_eq!(apply(&store, &newer), ReactionOutcome::Applied);
    let before = pending_bytes(&store);
    assert!(matches!(
        commit_target(&store, &plan),
        Err(MessageArchiveStoreError::PreparedStateChanged)
    ));
    assert_eq!(pending_bytes(&store), before);
    assert!(
        !open_reaction(
            &device,
            &read(&store, &device, account, peer, target, peer, "👍").unwrap()
        )
        .unwrap()
        .present
    );
}
#[test]
fn copied_target_settlement_and_reaction_history_log_survive_restart_and_repair() {
    let (dir, store, device, account, peer, _) = fixture();
    let target = DeliveryId::from_bytes([77; 16]);
    queue(
        &store,
        &prepared(
            &store, &device, account, peer, target, peer, "👍", true, 100, 9,
        ),
    );
    store
        .message_archive()
        .admit_copied(
            &device,
            account,
            CopiedArchiveMessage {
                sibling_device_id: DeviceId::from_bytes([92; 32]),
                sibling_device_generation: 1,
                peer_account_id: peer,
                direction: LocalMessageDirection::Outgoing,
                delivery_id: target,
                packet_id: PacketId::from_bytes([77; 32]),
                created_at_ms: 1000,
                content_type: MESSAGE_ARCHIVE_CONTENT_TYPE,
                body: b"copied",
            },
            20_000,
            &mut TestEntropy(102),
        )
        .unwrap();
    assert!(pending_bytes(&store).is_empty());
    let log_id = store.message_archive().history_log().unwrap().0;
    let write = store.database().begin_write().unwrap();
    {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_LOG).unwrap();
        let keys = table
            .iter()
            .unwrap()
            .map(|row| {
                let (key, value) = row.unwrap();
                (key.value().to_vec(), value.value().to_vec())
            })
            .filter(|(key, value)| {
                if key[0] == 1 {
                    value.first() == Some(&6)
                } else {
                    key.get(1) == Some(&6)
                }
            })
            .map(|(key, _)| key)
            .collect::<Vec<_>>();
        for key in keys {
            table.remove(key.as_slice()).unwrap();
        }
    }
    write.commit().unwrap();
    assert!(super::super::audit::audit(&store.database()).is_err());
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    super::super::repair::repair(&store).unwrap();
    assert_eq!(store.message_archive().history_log().unwrap().0, log_id);
    assert!(super::super::audit::audit(&store.database()).is_ok());
    assert!(
        store
            .message_archive()
            .history_page(account, 0, 64, usize::MAX)
            .unwrap()
            .entries
            .iter()
            .any(|entry| matches!(entry, MessageArchiveHistoryEntry::Reaction { .. }))
    );
}

#[test]
fn pending_settlement_twenty_cap_folds_removal_and_keeps_other_reactor_independent() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    let emoji = [
        "😀", "😃", "😄", "😁", "😆", "😅", "😂", "🙂", "🙃", "😉", "😊", "😇", "🥰", "😍", "🤩",
        "😘", "😗", "😚", "😙", "🥲", "😋",
    ];
    for (i, emoji) in emoji[..20].iter().enumerate() {
        queue(
            &store,
            &prepared(
                &store,
                &device,
                account,
                peer,
                packet.delivery_id,
                account,
                emoji,
                true,
                100 + i as u64,
                10 + i as u8,
            ),
        );
    }
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            account,
            emoji[20],
            true,
            200,
            40,
        ),
    );
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            account,
            emoji[0],
            false,
            201,
            41,
        ),
    );
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            account,
            emoji[20],
            true,
            202,
            42,
        ),
    );
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            emoji[20],
            true,
            200,
            43,
        ),
    );
    commit_target(
        &store,
        &prepare_target(&store, &device, account, &packet, b"late"),
    )
    .unwrap();
    assert!(pending_bytes(&store).is_empty());
    assert!(
        read(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            account,
            emoji[0]
        )
        .is_none()
    );
    assert_eq!(
        read(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            account,
            emoji[20]
        )
        .unwrap()
        .rank(),
        (202, DeliveryId::from_bytes([42; 16]))
    );
    assert!(
        read(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            emoji[20]
        )
        .is_some()
    );
    let entries = store
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap()
        .entries;
    assert_eq!(
        entries
            .iter()
            .filter(|entry| matches!(entry, MessageArchiveHistoryEntry::Reaction { .. }))
            .count(),
        21
    );
    assert!(super::super::audit::audit(&store.database()).is_ok());
}
#[test]
fn reaction_history_subjects_are_removed_with_target_delete_in_one_writer() {
    let (_dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 100, 9,
    );
    apply(&store, &row);
    let write = store.database().begin_write().unwrap();
    apply_delete_in_write(
        &write,
        &DeleteChange {
            account_id: account,
            peer_account_id: peer,
            author_account_id: account,
            target,
            delete_delivery_id: DeliveryId::from_bytes([91; 16]),
            deleted_at_ms: 200,
            admitted_at_ms: 20_000,
        },
    )
    .unwrap();
    write.commit().unwrap();
    assert!(super::super::audit::audit(&store.database()).is_ok());
    assert!(
        !store
            .message_archive()
            .history_page(account, 0, 64, usize::MAX)
            .unwrap()
            .entries
            .iter()
            .any(|entry| matches!(entry, MessageArchiveHistoryEntry::Reaction { .. }))
    );
}

#[test]
fn author_delete_added_after_reaction_prepare_wins_atomic_settlement() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            "👍",
            true,
            100,
            9,
        ),
    );
    let plan = prepare_target(&store, &device, account, &packet, b"late");
    let write = store.database().begin_write().unwrap();
    apply_delete_in_write(
        &write,
        &DeleteChange {
            account_id: account,
            peer_account_id: peer,
            author_account_id: account,
            target: packet.delivery_id,
            delete_delivery_id: DeliveryId::from_bytes([91; 16]),
            deleted_at_ms: 200,
            admitted_at_ms: 20_000,
        },
    )
    .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        commit_target(&store, &plan).unwrap(),
        MessageArchiveInsertOutcome::Deleted
    ));
    assert!(pending_bytes(&store).is_empty());
    assert!(
        store
            .message_archive()
            .message(account, packet.delivery_id)
            .unwrap()
            .is_none()
    );
    assert!(
        !store
            .message_archive()
            .history_page(account, 0, 64, usize::MAX)
            .unwrap()
            .entries
            .iter()
            .any(|entry| matches!(entry, MessageArchiveHistoryEntry::Reaction { .. }))
    );
    assert!(super::super::audit::audit(&store.database()).is_ok());
}

fn corrupt_pending_reaction_aead(store: &Store) {
    let mut rows = pending_bytes(store);
    let (key, value) = rows
        .iter_mut()
        .find(|(key, value)| key[0] == 1 && value.get(2) == Some(&3))
        .unwrap();
    let checksum_bytes = super::super::codec::CHECKSUM_BYTES;
    let wrapper_start = 3 + 32 + 32;
    let wrapper_end = value.len() - checksum_bytes * 2;
    value[wrapper_end - 1] ^= 1;
    let checksum = super::super::codec::checksum(
        "hub.message-archive-reaction.v1",
        &value[wrapper_start..wrapper_end],
    );
    value[wrapper_end..wrapper_end + checksum_bytes].copy_from_slice(checksum.as_bytes());
    let end = value.len() - checksum_bytes;
    let checksum = super::super::codec::checksum("hub.message-archive-pending.v1", &value[..end]);
    value[end..].copy_from_slice(checksum.as_bytes());
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .unwrap()
        .insert(key.as_slice(), value.as_slice())
        .unwrap();
    write.commit().unwrap();
}
#[test]
fn valid_pending_author_delete_suppresses_before_bad_reaction_aead_is_opened() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            "👍",
            true,
            100,
            9,
        ),
    );
    corrupt_pending_reaction_aead(&store);
    assert!(
        super::super::admission::prepare_insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"late",
            20_000,
            &mut TestEntropy(101)
        )
        .is_err()
    );
    let write = store.database().begin_write().unwrap();
    apply_delete_in_write(
        &write,
        &DeleteChange {
            account_id: account,
            peer_account_id: peer,
            author_account_id: account,
            target: packet.delivery_id,
            delete_delivery_id: DeliveryId::from_bytes([91; 16]),
            deleted_at_ms: 200,
            admitted_at_ms: 20_000,
        },
    )
    .unwrap();
    write.commit().unwrap();
    let plan = prepare_target(&store, &device, account, &packet, b"late");
    assert!(matches!(
        commit_target(&store, &plan).unwrap(),
        MessageArchiveInsertOutcome::Deleted
    ));
    assert!(pending_bytes(&store).is_empty());
    assert!(
        store
            .message_archive()
            .message(account, packet.delivery_id)
            .unwrap()
            .is_none()
    );
    assert!(
        !store
            .message_archive()
            .history_page(account, 0, 64, usize::MAX)
            .unwrap()
            .entries
            .iter()
            .any(|entry| matches!(entry, MessageArchiveHistoryEntry::Reaction { .. }))
    );
    assert!(super::super::audit::audit(&store.database()).is_ok());
}
#[test]
fn removed_pending_author_delete_proof_retries_without_opening_or_exposing_target() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            "👍",
            true,
            100,
            9,
        ),
    );
    corrupt_pending_reaction_aead(&store);
    let write = store.database().begin_write().unwrap();
    apply_delete_in_write(
        &write,
        &DeleteChange {
            account_id: account,
            peer_account_id: peer,
            author_account_id: account,
            target: packet.delivery_id,
            delete_delivery_id: DeliveryId::from_bytes([91; 16]),
            deleted_at_ms: 200,
            admitted_at_ms: 20_000,
        },
    )
    .unwrap();
    write.commit().unwrap();
    let plan = prepare_target(&store, &device, account, &packet, b"late");
    let write = store.database().begin_write().unwrap();
    {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING).unwrap();
        let keys = table
            .iter()
            .unwrap()
            .filter_map(|row| {
                let (key, _) = row.unwrap();
                (key.value().ends_with(&[91; 16])).then(|| key.value().to_vec())
            })
            .collect::<Vec<_>>();
        assert_eq!(keys.len(), 2);
        for key in keys {
            table.remove(key.as_slice()).unwrap();
        }
    }
    write.commit().unwrap();
    let before = pending_bytes(&store);
    assert!(matches!(
        commit_target(&store, &plan),
        Err(MessageArchiveStoreError::PreparedStateChanged)
    ));
    assert_eq!(pending_bytes(&store), before);
    assert!(
        store
            .message_archive()
            .message(account, packet.delivery_id)
            .unwrap()
            .is_none()
    );
}
#[test]
fn wrong_pending_author_does_not_skip_bad_reaction_crypto() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            "👍",
            true,
            100,
            9,
        ),
    );
    corrupt_pending_reaction_aead(&store);
    let write = store.database().begin_write().unwrap();
    apply_delete_in_write(
        &write,
        &DeleteChange {
            account_id: account,
            peer_account_id: peer,
            author_account_id: peer,
            target: packet.delivery_id,
            delete_delivery_id: DeliveryId::from_bytes([91; 16]),
            deleted_at_ms: 200,
            admitted_at_ms: 20_000,
        },
    )
    .unwrap();
    write.commit().unwrap();
    let before = pending_bytes(&store);
    assert!(
        super::super::admission::prepare_insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"late",
            20_000,
            &mut TestEntropy(101)
        )
        .is_err()
    );
    assert_eq!(pending_bytes(&store), before);
    assert!(
        store
            .message_archive()
            .message(account, packet.delivery_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn decoded_native_and_copied_suppression_skip_bad_reaction_aead_and_revalidate_exact_proof() {
    for copied in [false, true] {
        let (_dir, store, device, account, peer, _) = fixture();
        let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
        queue(
            &store,
            &prepared(
                &store,
                &device,
                account,
                peer,
                packet.delivery_id,
                peer,
                "👍",
                true,
                100,
                9,
            ),
        );
        corrupt_pending_reaction_aead(&store);
        let original = pending_bytes(&store);
        if copied {
            store
                .message_archive()
                .admit_copied_delete(
                    account,
                    peer,
                    &hub_core::dm_history::DmHistoryDelete {
                        target: packet.delivery_id,
                        deleted_at_ms: 200,
                        ext: Default::default(),
                    },
                    20_000,
                )
                .unwrap();
            let write = store.database().begin_write().unwrap();
            for (key, value) in &original {
                write
                    .open_table(schema::MESSAGE_ARCHIVE_PENDING)
                    .unwrap()
                    .insert(key.as_slice(), value.as_slice())
                    .unwrap();
            }
            write.commit().unwrap();
        } else {
            let write = store.database().begin_write().unwrap();
            super::super::changes::write_tombstone_in_write(
                &write,
                account,
                packet.delivery_id,
                super::super::changes::Tombstone {
                    peer_account_id: peer,
                    author_account_id: account,
                    deleted_at_ms: 200,
                },
            )
            .unwrap();
            write.commit().unwrap();
        }
        let plan = prepare_target(&store, &device, account, &packet, b"late");
        let key = super::super::keys::delivery_index_key(account, packet.delivery_id);
        let original_proof = {
            let read = store.database().begin_read().unwrap();
            let table = read
                .open_table(if copied {
                    schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES
                } else {
                    schema::MESSAGE_ARCHIVE_TOMBSTONES
                })
                .unwrap();
            let bytes = table.get(key.as_slice()).unwrap().unwrap().value().to_vec();
            bytes
        };
        let write = store.database().begin_write().unwrap();
        if copied {
            write
                .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
                .unwrap()
                .remove(key.as_slice())
                .unwrap();
        } else {
            write
                .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)
                .unwrap()
                .remove(key.as_slice())
                .unwrap();
        }
        write.commit().unwrap();
        assert!(matches!(
            commit_target(&store, &plan),
            Err(MessageArchiveStoreError::PreparedStateChanged)
        ));
        assert_eq!(pending_bytes(&store), original);
        assert!(
            store
                .message_archive()
                .message(account, packet.delivery_id)
                .unwrap()
                .is_none()
        );
        let write = store.database().begin_write().unwrap();
        write
            .open_table(if copied {
                schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES
            } else {
                schema::MESSAGE_ARCHIVE_TOMBSTONES
            })
            .unwrap()
            .insert(key.as_slice(), original_proof.as_slice())
            .unwrap();
        write.commit().unwrap();
        let fresh = prepare_target(&store, &device, account, &packet, b"late");
        assert!(matches!(
            commit_target(&store, &fresh).unwrap(),
            MessageArchiveInsertOutcome::Deleted
        ));
        assert!(pending_bytes(&store).is_empty());
        assert!(
            store
                .message_archive()
                .message(account, packet.delivery_id)
                .unwrap()
                .is_none()
        );
        assert!(super::super::audit::audit(&store.database()).is_ok());
    }
}
#[test]
fn copied_tombstone_drops_late_reaction_before_shared_pending_insertion() {
    let (_dir, store, device, account, peer, _) = fixture();
    let target = DeliveryId::from_bytes([77; 16]);
    store
        .message_archive()
        .admit_copied_delete(
            account,
            peer,
            &hub_core::dm_history::DmHistoryDelete {
                target,
                deleted_at_ms: 200,
                ext: Default::default(),
            },
            20_000,
        )
        .unwrap();
    let row = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 100, 9,
    );
    assert_eq!(apply(&store, &row), ReactionOutcome::Tombstoned);
    assert_eq!(queue(&store, &row), ReactionOutcome::Tombstoned);
    assert!(pending_bytes(&store).is_empty());
}
#[test]
fn corrupted_native_marker_cannot_grant_suppression_authority() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            peer,
            packet.delivery_id,
            peer,
            "👍",
            true,
            100,
            9,
        ),
    );
    corrupt_pending_reaction_aead(&store);
    let before = pending_bytes(&store);
    let write = store.database().begin_write().unwrap();
    super::super::changes::write_tombstone_in_write(
        &write,
        account,
        packet.delivery_id,
        super::super::changes::Tombstone {
            peer_account_id: peer,
            author_account_id: account,
            deleted_at_ms: 200,
        },
    )
    .unwrap();
    {
        let key = super::super::keys::delivery_index_key(account, packet.delivery_id);
        let mut table = write
            .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)
            .unwrap();
        let mut value = table.get(key.as_slice()).unwrap().unwrap().value().to_vec();
        *value.last_mut().unwrap() ^= 1;
        table.insert(key.as_slice(), value.as_slice()).unwrap();
    }
    write.commit().unwrap();
    assert!(
        super::super::admission::prepare_insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"late",
            20_000,
            &mut TestEntropy(101)
        )
        .is_err()
    );
    assert_eq!(pending_bytes(&store), before);
    assert!(
        store
            .message_archive()
            .message(account, packet.delivery_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn clear_suppression_skips_bad_reaction_only_for_incoming_below_cutoff() {
    for (incoming, cutoff, deleted) in [
        (true, 20_000, true),
        (true, 50, false),
        (false, 20_000, false),
    ] {
        let (_dir, store, device, account, peer, _) = fixture();
        let direction = if incoming {
            LocalMessageDirection::Incoming
        } else {
            LocalMessageDirection::Outgoing
        };
        let packet = envelope(&device, account, peer, direction, 77);
        queue(
            &store,
            &prepared(
                &store,
                &device,
                account,
                peer,
                packet.delivery_id,
                peer,
                "👍",
                true,
                100,
                9,
            ),
        );
        corrupt_pending_reaction_aead(&store);
        store
            .message_archive()
            .apply_copied_clear_at(account, peer, cutoff, 20_000)
            .unwrap();
        let before = pending_bytes(&store);
        let plan = super::super::admission::prepare_insert(
            &store,
            &device,
            account,
            direction,
            &packet,
            b"late",
            20_000,
            &mut TestEntropy(101),
        );
        if deleted {
            assert!(matches!(
                commit_target(&store, &plan.unwrap()).unwrap(),
                MessageArchiveInsertOutcome::Deleted
            ));
            assert!(pending_bytes(&store).is_empty());
        } else {
            assert!(plan.is_err());
            assert_eq!(pending_bytes(&store), before);
        }
        assert!(
            store
                .message_archive()
                .message(account, packet.delivery_id)
                .unwrap()
                .is_none()
        );
    }
}
#[test]
fn copied_outgoing_below_clear_cutoff_suppresses_before_bad_reaction_crypto() {
    let (_dir, store, device, account, peer, _) = fixture();
    let target = DeliveryId::from_bytes([77; 16]);
    queue(
        &store,
        &prepared(
            &store, &device, account, peer, target, peer, "👍", true, 100, 9,
        ),
    );
    corrupt_pending_reaction_aead(&store);
    store
        .message_archive()
        .apply_copied_clear_at(account, peer, 20_000, 20_000)
        .unwrap();
    let outcome = store
        .message_archive()
        .admit_copied(
            &device,
            account,
            CopiedArchiveMessage {
                sibling_device_id: DeviceId::from_bytes([92; 32]),
                sibling_device_generation: 1,
                peer_account_id: peer,
                direction: LocalMessageDirection::Outgoing,
                delivery_id: target,
                packet_id: PacketId::from_bytes([77; 32]),
                created_at_ms: 10_000,
                content_type: MESSAGE_ARCHIVE_CONTENT_TYPE,
                body: b"copied",
            },
            20_000,
            &mut TestEntropy(102),
        )
        .unwrap();
    assert!(matches!(outcome, MessageArchiveInsertOutcome::Deleted));
    assert!(pending_bytes(&store).is_empty());
    assert!(
        store
            .message_archive()
            .message(account, target)
            .unwrap()
            .is_none()
    );
}

fn drain_pending_cleanup(store: &Store, account: AccountId) {
    store
        .message_archive()
        .request_pending_cleanup(account)
        .unwrap();
    for _ in 0..10_000 {
        if !store
            .message_archive()
            .progress_pending_cleanup(account)
            .unwrap()
            .more
        {
            return;
        }
    }
    panic!("bounded pending cleanup must finish its finite fixture");
}
#[test]
fn valid_target_is_admitted_without_cross_peer_prefix_scan_and_cleanup_resumes_sixty_four() {
    let (dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    let foreign = test_account(3);
    let write = store.database().begin_write().unwrap();
    for i in 1..=200_u64 {
        let mut source = [0; 16];
        source[8..].copy_from_slice(&i.to_be_bytes());
        apply_delete_in_write(
            &write,
            &DeleteChange {
                account_id: account,
                peer_account_id: foreign,
                author_account_id: account,
                target: packet.delivery_id,
                delete_delivery_id: DeliveryId::from_bytes(source),
                deleted_at_ms: 100,
                admitted_at_ms: 1000 + i,
            },
        )
        .unwrap();
    }
    write.commit().unwrap();
    commit_target(
        &store,
        &prepare_target(&store, &device, account, &packet, b"valid"),
    )
    .unwrap();
    assert!(
        store
            .message_archive()
            .message(account, packet.delivery_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(pending_bytes(&store).len(), 400);
    let first = store
        .message_archive()
        .progress_pending_cleanup(account)
        .unwrap();
    assert_eq!(first.removed_sources, 64);
    assert!(first.more);
    assert_eq!(pending_bytes(&store).len(), 272);
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    drain_pending_cleanup(&store, account);
    assert!(pending_bytes(&store).is_empty());
    assert!(
        store
            .message_archive()
            .message(account, packet.delivery_id)
            .unwrap()
            .is_some()
    );
    assert!(super::super::audit::audit(&store.database()).is_ok());
}
#[test]
fn cleanup_authority_disappearing_preserves_all_original_pending_twins() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    let foreign = test_account(3);
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            foreign,
            packet.delivery_id,
            foreign,
            "👍",
            true,
            100,
            9,
        ),
    );
    commit_target(
        &store,
        &prepare_target(&store, &device, account, &packet, b"valid"),
    )
    .unwrap();
    let before = pending_bytes(&store);
    store
        .message_archive()
        .clear_conversation(account, peer)
        .unwrap();
    drain_pending_cleanup(&store, account);
    assert_eq!(pending_bytes(&store), before);
    assert!(
        store
            .message_archive()
            .message(account, packet.delivery_id)
            .unwrap()
            .is_none()
    );
}
#[test]
fn cleanup_does_not_blind_remove_malformed_pair_and_does_not_block_valid_target() {
    let (_dir, store, device, account, peer, _) = fixture();
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    let foreign = test_account(3);
    queue(
        &store,
        &prepared(
            &store,
            &device,
            account,
            foreign,
            packet.delivery_id,
            foreign,
            "👍",
            true,
            100,
            9,
        ),
    );
    let mut original = pending_bytes(&store);
    let (key, value) = original.iter_mut().find(|(key, _)| key[0] == 1).unwrap();
    *value.last_mut().unwrap() ^= 1;
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .unwrap()
        .insert(key.as_slice(), value.as_slice())
        .unwrap();
    write.commit().unwrap();
    let before = pending_bytes(&store);
    commit_target(
        &store,
        &prepare_target(&store, &device, account, &packet, b"valid"),
    )
    .unwrap();
    let progress = store
        .message_archive()
        .progress_pending_cleanup(account)
        .unwrap();
    assert!(progress.degraded);
    assert_eq!(pending_bytes(&store), before);
    assert!(
        store
            .message_archive()
            .message(account, packet.delivery_id)
            .unwrap()
            .is_some()
    );
}
#[test]
fn cleanup_terminal_marker_removes_foreign_pairs_without_opening_their_ciphertext() {
    let (_dir, store, device, account, peer, _) = fixture();
    let target = DeliveryId::from_bytes([77; 16]);
    let foreign = test_account(3);
    queue(
        &store,
        &prepared(
            &store,
            &test_device(2),
            account,
            foreign,
            target,
            foreign,
            "👍",
            true,
            100,
            9,
        ),
    );
    let write = store.database().begin_write().unwrap();
    super::super::changes::write_tombstone_in_write(
        &write,
        account,
        target,
        super::super::changes::Tombstone {
            peer_account_id: peer,
            author_account_id: account,
            deleted_at_ms: 200,
        },
    )
    .unwrap();
    write.commit().unwrap();
    drain_pending_cleanup(&store, account);
    assert!(pending_bytes(&store).is_empty());
    assert!(
        store
            .message_archive()
            .message(account, target)
            .unwrap()
            .is_none()
    );
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
    assert!(matches!(
        commit_target(
            &store,
            &prepare_target(&store, &device, account, &packet, b"late")
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Deleted
    ));
}

#[test]
fn cleanup_includes_malformed_short_long_and_oversized_suffixes_without_blind_removal() {
    for suffix in [0, 17, 1024] {
        let (_dir, store, device, account, peer, _) = fixture();
        let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 77);
        let mut key = super::super::changes::pending_target_prefix(account, packet.delivery_id);
        key.extend(std::iter::repeat_n(9, suffix));
        let original = b"opaque malformed original".to_vec();
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::MESSAGE_ARCHIVE_PENDING)
            .unwrap()
            .insert(key.as_slice(), original.as_slice())
            .unwrap();
        write.commit().unwrap();
        commit_target(
            &store,
            &prepare_target(&store, &device, account, &packet, b"valid"),
        )
        .unwrap();
        let progress = store
            .message_archive()
            .progress_pending_cleanup(account)
            .unwrap();
        assert!(progress.degraded);
        assert_eq!(pending_bytes(&store), vec![(key, original)]);
        assert!(
            store
                .message_archive()
                .message(account, packet.delivery_id)
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn opened_read_rejects_wrong_author_marker_instead_of_hiding_bad_reaction_ciphertext() {
    let (_dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, peer, "👍", true, 100, 9,
    );
    apply(&store, &row);
    let write = store.database().begin_write().unwrap();
    let original = {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).unwrap();
        let (key, mut value) = {
            let (key, value) = table.iter().unwrap().next().unwrap().unwrap();
            (key.value().to_vec(), value.value().to_vec())
        };
        let end = value.len() - super::super::codec::CHECKSUM_BYTES;
        value[end - 1] ^= 1;
        let checksum =
            super::super::codec::checksum("hub.message-archive-reaction.v1", &value[..end]);
        value[end..].copy_from_slice(checksum.as_bytes());
        table.insert(key.as_slice(), value.as_slice()).unwrap();
        (key, value)
    };
    // The outgoing target's real author is account, not peer.
    super::super::changes::write_tombstone_in_write(
        &write,
        account,
        target,
        super::super::changes::Tombstone {
            peer_account_id: peer,
            author_account_id: peer,
            deleted_at_ms: 200,
        },
    )
    .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.message_archive().reactions(account, peer, target),
        Err(MessageArchiveStoreError::InvalidRecord)
    ));
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).unwrap();
    assert_eq!(
        table.get(original.0.as_slice()).unwrap().unwrap().value(),
        original.1.as_slice()
    );
    drop(table);
    drop(read);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)
        .unwrap()
        .remove(super::super::keys::delivery_index_key(account, target).as_slice())
        .unwrap();
    write.commit().unwrap();
    let opened = store
        .message_archive()
        .reactions(account, peer, target)
        .unwrap();
    assert_eq!(opened.len(), 1);
    assert!(
        opened[0].open(&device).is_err(),
        "a marker cannot make damaged sealed content disappear silently"
    );
}

#[test]
fn parked_reaction_real_group_cas_reprepares_after_one_race_and_preserves_exact_row_on_exhaustion()
{
    use std::{cell::Cell, rc::Rc};
    for exhaust in [false, true] {
        let (_dir, store, device, account, peer, target) = fixture();
        let body = DirectMessageReaction {
            version: WireVersion::new(),
            target,
            emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
            present: true,
            ext: Default::default(),
        };
        let plaintext = hub_core::codec::encode_canonical_body(&body).unwrap();
        let mut packet = envelope(&device, account, peer, LocalMessageDirection::Incoming, 55);
        packet.content_type = ContentType::new(
            hub_core::direct_message::DIRECT_MESSAGE_REACTION_CONTENT_TYPE.to_owned(),
        )
        .unwrap();
        refresh_packet_id(&mut packet);
        let parked = crate::ParkedUnknown {
            key: crate::ParkedUnknownKey {
                category: crate::ParkedUnknownCategory::DirectMessageContent,
                peer,
                parked_at_ms: 10_000,
                item: *packet.packet_id.as_bytes(),
            },
            format_level: 1,
            bytes: hub_core::codec::encode_canonical_body(&packet).unwrap(),
        };
        let write = store.database().begin_write().unwrap();
        crate::parked_unknown::park_in_write(&write, &parked).unwrap();
        write.commit().unwrap();
        let mutations = Rc::new(Cell::new(0_u8));
        let observed = Rc::clone(&mutations);
        let other_device = test_device(1);
        let guard = crate::parked_unknown::set_parked_prepare_hook(Box::new(move |store| {
            let current = observed.get();
            if exhaust || current == 0 {
                // This real independent writer succeeds only because replay has
                // released its read/preparation and holds no writer yet.
                let newer = prepared(
                    store,
                    &other_device,
                    account,
                    peer,
                    target,
                    peer,
                    "👎",
                    true,
                    20_000 + u64::from(current),
                    100 + current,
                );
                assert_eq!(apply(store, &newer), ReactionOutcome::Applied);
                observed.set(current + 1);
            }
        }));
        let outcome = store.archive_parked_message(
            &parked.key,
            &device,
            &packet,
            &plaintext,
            10_000,
            &mut TestEntropy(171),
        );
        drop(guard);
        if exhaust {
            assert!(matches!(
                outcome,
                Err(MessageArchiveStoreError::PreparedStateChanged)
            ));
            assert_eq!(mutations.get(), 8);
            assert_eq!(
                store
                    .parked_unknown(crate::ParkedUnknownCategory::DirectMessageContent, peer)
                    .unwrap(),
                vec![parked.clone()],
                "every original parked key/value and format-level survive exhaustion"
            );
            assert_eq!(
                store.parked_unknown_below(hub_core::FORMAT_LEVEL).unwrap(),
                Some(vec![parked])
            );
            assert!(read(&store, &device, account, peer, target, peer, "👍").is_none());
        } else {
            outcome.unwrap();
            assert_eq!(mutations.get(), 1);
            assert!(
                store
                    .parked_unknown(crate::ParkedUnknownCategory::DirectMessageContent, peer)
                    .unwrap()
                    .is_empty()
            );
            assert!(read(&store, &device, account, peer, target, peer, "👍").is_some());
        }
        assert_eq!(
            read(&store, &device, account, peer, target, peer, "👎")
                .unwrap()
                .rank(),
            (
                20_000 + u64::from(mutations.get() - 1),
                DeliveryId::from_bytes([99 + mutations.get(); 16])
            )
        );
    }
}

#[test]
fn parked_reaction_entropy_failure_is_effect_free_and_keeps_original_for_retry() {
    struct FailingEntropy;
    impl hub_crypto::EntropySource for FailingEntropy {
        fn fill(&mut self, _bytes: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
            Err(hub_crypto::EntropyError::Unavailable)
        }
    }
    let (_dir, store, device, account, peer, target) = fixture();
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
        present: true,
        ext: Default::default(),
    };
    let plaintext = hub_core::codec::encode_canonical_body(&body).unwrap();
    let mut packet = envelope(&device, account, peer, LocalMessageDirection::Incoming, 55);
    packet.content_type =
        ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_REACTION_CONTENT_TYPE.to_owned())
            .unwrap();
    refresh_packet_id(&mut packet);
    let parked = crate::ParkedUnknown {
        key: crate::ParkedUnknownKey {
            category: crate::ParkedUnknownCategory::DirectMessageContent,
            peer,
            parked_at_ms: 10_000,
            item: *packet.packet_id.as_bytes(),
        },
        format_level: 1,
        bytes: hub_core::codec::encode_canonical_body(&packet).unwrap(),
    };
    let write = store.database().begin_write().unwrap();
    crate::parked_unknown::park_in_write(&write, &parked).unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.archive_parked_message(
            &parked.key,
            &device,
            &packet,
            &plaintext,
            10_000,
            &mut FailingEntropy
        ),
        Err(MessageArchiveStoreError::LocalMessage(
            hub_crypto::LocalMessageError::EntropyUnavailable
        )) | Err(MessageArchiveStoreError::Entropy(_))
    ));
    assert_eq!(
        store
            .parked_unknown(crate::ParkedUnknownCategory::DirectMessageContent, peer)
            .unwrap(),
        vec![parked]
    );
    assert!(read(&store, &device, account, peer, target, peer, "👍").is_none());
}
