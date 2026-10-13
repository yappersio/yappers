use super::super::{
    audit::audit,
    codec::{CHECKSUM_BYTES, SliceReader},
    reactions::{ReactionChange, prepare_reaction},
    repair::{self, set_test_batches},
};
use super::reaction_known_target_tests::{apply, fixture, prepared};
use super::*;
use hub_core::{channel_reaction::ChannelReactionEmoji, direct_message::DirectMessageReaction};
use redb::ReadableTableMetadata;

fn raw_reaction(store: &Store) -> (Vec<u8>, Vec<u8>) {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).unwrap();
    let (key, value) = table.iter().unwrap().next().unwrap().unwrap();
    (key.value().to_vec(), value.value().to_vec())
}

fn replace_raw(store: &Store, old: &[u8], key: &[u8], value: &[u8]) {
    let write = store.database().begin_write().unwrap();
    {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).unwrap();
        table.remove(old).unwrap();
        table.insert(key, value).unwrap();
    }
    write.commit().unwrap();
}

fn quarantined_reactions(store: &Store) -> Vec<(Vec<u8>, Vec<u8>)> {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE).unwrap();
    let mut sources = Vec::new();
    for entry in table.iter().unwrap() {
        let (key, value) = entry.unwrap();
        if key.value().len() != 33 || key.value()[0] != 0 {
            continue;
        }
        let mut reader = SliceReader::new(value.value());
        assert_eq!(reader.u8().unwrap(), 1);
        let length = reader.u32().unwrap() as usize;
        let key = reader.take(length).unwrap().to_vec();
        let length = reader.u32().unwrap() as usize;
        let value = reader.take(length).unwrap().to_vec();
        assert_eq!(reader.remaining(), 0);
        sources.push((key, value));
    }
    sources
}

#[test]
fn reaction_audit_and_repair_quarantine_original_corrupt_and_orphan_sources() {
    for mutation in 0..5 {
        let (_dir, store, device, account, peer, target) = fixture();
        let row = prepared(
            &store, &device, account, peer, target, account, "👍", true, 1000, 10,
        );
        apply(&store, &row);
        let (old, mut value) = raw_reaction(&store);
        let mut key = old.clone();
        match mutation {
            0 => value[0] ^= 1,
            1 => key[32..64].copy_from_slice(test_account(3).as_bytes()),
            2 => key[64..80].copy_from_slice(DeliveryId::from_bytes([99; 16]).as_bytes()),
            3 => key[80..112].copy_from_slice(test_account(3).as_bytes()),
            _ => {
                let write = store.database().begin_write().unwrap();
                super::super::changes::apply_delete_in_write(
                    &write,
                    &super::super::changes::DeleteChange {
                        account_id: account,
                        author_account_id: account,
                        peer_account_id: peer,
                        target,
                        delete_delivery_id: DeliveryId::from_bytes([20; 16]),
                        deleted_at_ms: 2000,
                        admitted_at_ms: 2000,
                    },
                )
                .unwrap();
                write.commit().unwrap();
            }
        }
        replace_raw(&store, &old, &key, &value);
        assert!(audit(&store.database()).is_err());
        repair::repair(&store).unwrap();
        assert_eq!(quarantined_reactions(&store), vec![(key, value)]);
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
        assert!(audit(&store.database()).is_ok());
        assert_eq!(
            store
                .database()
                .begin_read()
                .unwrap()
                .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
                .unwrap()
                .len()
                .unwrap(),
            if mutation == 4 { 0 } else { 1 }
        );
    }
}

#[test]
fn reaction_repair_rebuilds_delivery_targets_then_preserves_associated_originals() {
    let (_dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, account, "👍", true, 1000, 10,
    );
    apply(&store, &row);
    let original = raw_reaction(&store);
    let write = store.database().begin_write().unwrap();
    let message = {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS).unwrap();
        let (key, value) = {
            let mut entries = table.iter().unwrap();
            let (key, value) = entries.next().unwrap().unwrap();
            (key.value().to_vec(), value.value().to_vec())
        };
        let mut bad = value.clone();
        bad[0] ^= 1;
        table.insert(key.as_slice(), bad.as_slice()).unwrap();
        (key, bad)
    };
    write.commit().unwrap();
    repair::repair(&store).unwrap();
    assert!(audit(&store.database()).is_ok());
    assert_eq!(quarantined_reactions(&store), vec![original]);
    let read = store.database().begin_read().unwrap();
    let quarantine = read.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE).unwrap();
    assert_eq!(quarantine.len().unwrap(), 2);
    assert_eq!(
        quarantine
            .get(message.0.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        message.1.as_slice(),
        "legacy40-byte message namespace retains exact bytes"
    );
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
}

#[test]
fn reaction_repair_resumes_whole_overfull_group_even_after_partial_audit_looks_healthy() {
    let (dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, account, "👍", true, 1000, 10,
    );
    apply(&store, &row);
    let (key, value) = raw_reaction(&store);
    let mut originals = Vec::new();
    let write = store.database().begin_write().unwrap();
    // Keep the MD5 log consistent with this raw structural fixture mutation;
    // overfull cardinality alone should make the first audit fail.
    super::super::history::remove_log_subject_in_write(
        &write,
        super::super::reactions::log_subject(&key).unwrap(),
    )
    .unwrap();
    {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).unwrap();
        table.remove(key.as_slice()).unwrap();
        for marker in 0..21 {
            let mut key = key.clone();
            key[143] = marker;
            table.insert(key.as_slice(), value.as_slice()).unwrap();
            super::super::history::append_log_in_write(
                &write,
                super::super::reactions::log_subject(&key).unwrap(),
            )
            .unwrap();
            originals.push((key, value.clone()));
        }
    }
    write.commit().unwrap();
    assert!(audit(&store.database()).is_err());
    set_test_batches(
        1,
        Box::new(|store| {
            if quarantined_reactions(store).len() == 1 {
                panic!("interrupt after committed first reaction quarantine");
            }
        }),
    );
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| repair::repair(&store),)).is_err()
    );
    assert!(
        audit(&store.database()).is_ok(),
        "remaining20 structurally fit, but repair must finish"
    );
    set_test_batches(1, Box::new(|_| {}));
    drop(store);
    let reopened = Store::open(Some(dir.path())).unwrap();
    repair::repair(&reopened).unwrap();
    let mut kept = quarantined_reactions(&reopened);
    kept.sort();
    originals.sort();
    assert_eq!(kept, originals);
    assert_eq!(
        reopened
            .database()
            .begin_read()
            .unwrap()
            .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
    assert!(audit(&reopened.database()).is_ok());
}

#[test]
fn reaction_structural_audit_is_not_a_crypto_or_emoji_index_authority_claim() {
    let (_dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, account, "👍", true, 1000, 10,
    );
    apply(&store, &row);
    let (old, mut value) = raw_reaction(&store);
    let mut key = old.clone();
    key[143] ^= 1;
    // A malformed authentication tag remains a structurally canonical sealed value.
    let end = value.len() - CHECKSUM_BYTES;
    value[end - 1] ^= 1;
    let checksum = super::super::codec::checksum("hub.message-archive-reaction.v1", &value[..end]);
    value[end..].copy_from_slice(checksum.as_bytes());
    replace_raw(&store, &old, &key, &value);
    // Keep the independently derived log metadata consistent with this raw
    // fixture mutation; the assertion still proves locked audit is not crypto authority.
    let write = store.database().begin_write().unwrap();
    super::super::history::remove_log_subject_in_write(
        &write,
        super::super::reactions::log_subject(&old).unwrap(),
    )
    .unwrap();
    super::super::history::append_log_in_write(
        &write,
        super::super::reactions::log_subject(&key).unwrap(),
    )
    .unwrap();
    write.commit().unwrap();
    assert!(audit(&store.database()).is_ok());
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
                reactor: account,
                delivery: DeliveryId::from_bytes([11; 16]),
                reacted_at_ms: 1100,
                body: &body,
            },
            10_000,
            &mut TestEntropy(91)
        )
        .is_err()
    );
}

#[test]
fn reaction_repair_preserves_unrepresentably_large_original_rows_in_place() {
    for large_key in [true, false] {
        let (_dir, store, device, account, peer, target) = fixture();
        let row = prepared(
            &store, &device, account, peer, target, account, "👍", true, 1000, 10,
        );
        apply(&store, &row);
        let (old, mut value) = raw_reaction(&store);
        let mut key = old.clone();
        if large_key {
            key.resize(1025, 0);
        } else {
            value.resize(hub_crypto::MAX_SEALED_LOCAL_MESSAGE_BYTES + 513, 0);
        }
        replace_raw(&store, &old, &key, &value);
        assert!(repair::repair(&store).is_err());
        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS).unwrap();
        assert_eq!(
            table.get(key.as_slice()).unwrap().unwrap().value(),
            value.as_slice()
        );
        assert!(quarantined_reactions(&store).is_empty());
    }
}

fn one_quarantined_reaction(store: &Store) -> (Vec<u8>, Vec<u8>) {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE).unwrap();
    let (key, value) = table.iter().unwrap().next().unwrap().unwrap();
    assert_eq!(key.value().len(), 33);
    (key.value().to_vec(), value.value().to_vec())
}

#[test]
fn reaction_quarantine_collision_preserves_existing_value_and_active_original_source() {
    let (_dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, account, "👍", true, 1000, 10,
    );
    apply(&store, &row);
    let (source_key, mut source_value) = raw_reaction(&store);
    source_value[0] ^= 1;
    replace_raw(&store, &source_key, &source_key, &source_value);
    repair::repair(&store).unwrap();
    let (collision_key, _) = one_quarantined_reaction(&store);
    let existing_original = b"previous malformed legacy source at this arbitrary33-byte key";
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)
        .unwrap()
        .insert(collision_key.as_slice(), existing_original.as_slice())
        .unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
        .unwrap()
        .insert(source_key.as_slice(), source_value.as_slice())
        .unwrap();
    // A fresh repair attempt must reach the insertion guard, rather than the
    // already-failed-audit shortcut of the earlier completed fixture repair.
    write
        .open_table(schema::MESSAGE_ARCHIVE_USAGE)
        .unwrap()
        .remove(super::super::repair::REPAIR_KEY)
        .unwrap();
    write.commit().unwrap();
    assert!(repair::repair(&store).is_err());
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)
            .unwrap()
            .get(collision_key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        existing_original.as_slice()
    );
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)
            .unwrap()
            .get(source_key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        source_value.as_slice()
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
fn legacy_raw_quarantine_collision_preserves_reaction_original_and_active_legacy_original() {
    let (_dir, store, device, account, peer, target) = fixture();
    let row = prepared(
        &store, &device, account, peer, target, account, "👍", true, 1000, 10,
    );
    apply(&store, &row);
    let (source_key, mut source_value) = raw_reaction(&store);
    source_value[0] ^= 1;
    replace_raw(&store, &source_key, &source_key, &source_value);
    repair::repair(&store).unwrap();
    let (collision_key, quarantined_original) = one_quarantined_reaction(&store);
    let legacy_original = b"new malformed legacy source whose original key is33 bytes";
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .unwrap()
        .insert(collision_key.as_slice(), legacy_original.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(repair::repair(&store).is_err());
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)
            .unwrap()
            .get(collision_key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        quarantined_original.as_slice()
    );
    assert_eq!(
        read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .unwrap()
            .get(collision_key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        legacy_original.as_slice()
    );
    assert_eq!(
        quarantined_reactions(&store),
        vec![(source_key, source_value)]
    );
}
