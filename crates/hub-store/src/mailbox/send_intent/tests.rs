//! Real-redb send material survives restart, remains immutable and shares bounded accounting.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
mod capacity;
mod control_authoring;
mod evidence;
mod fair;
pub(crate) mod fixtures;
mod forward;
mod observation;
mod retirement;
mod terminal;
mod ticket_exchange;

#[test]
fn first_storage_attempt_uses_all_named_retentions_and_retries_identical_inner() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, false);
    let committed = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let deadline = 172_800_000 + 3_600_000 - hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    assert_eq!(committed.not_after, Some(deadline));
    let first = encode_canonical_body(
        &store
            .mailbox()
            .sealed_send_copy(key, StoreId::from_bytes([1; 16]))
            .unwrap(),
    )
    .unwrap();
    assert!(store.mailbox().freeze_send(key, 0, &frozen).is_ok());
    drop(store);
    let store = crate::Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .as_deref(),
        Some(frozen.inner())
    );
    let retried = encode_canonical_body(
        &store
            .mailbox()
            .sealed_send_copy(key, StoreId::from_bytes([1; 16]))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(first, retried);
    assert_eq!(store.mailbox().send_pool_usage().unwrap().frozen_items, 1);
}

#[test]
fn own_packet_staging_survives_restart_and_becomes_one_full_inner_without_double_charge() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, true);
    let artifact = encode_canonical_body(&fixtures::packet(true)).unwrap();
    assert_eq!(
        store.mailbox().load_send(key).unwrap().unwrap().artifact,
        Some(artifact.clone())
    );
    assert_eq!(
        store.mailbox().send_pool_usage().unwrap().frozen_bytes,
        artifact.len() as u64
    );
    drop(store);
    let store = crate::Store::open(Some(temp.path())).unwrap();
    store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let loaded = store.mailbox().load_send(key).unwrap().unwrap();
    assert!(loaded.artifact.is_none());
    assert_eq!(loaded.inner.as_deref(), Some(frozen.inner()));
    let usage = store.mailbox().send_pool_usage().unwrap();
    assert_eq!(usage.frozen_items, 1);
    assert_eq!(usage.frozen_bytes, frozen.inner().len() as u64);
    let mut canceled = loaded.row.clone();
    canceled.phase = SendPhase::CANCELED;
    canceled.soft_pending = 0;
    store
        .mailbox()
        .transition_send(key, loaded.row.generation, &canceled)
        .unwrap();
    assert!(!store.mailbox().release_send_inner(key).unwrap());
    assert_eq!(store.mailbox().send_pool_usage().unwrap().frozen_bytes, 0);
}

#[test]
fn frozen_pool_pressure_does_not_block_ordinary_compact_metadata_but_refuses_new_own_artifact() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let write = crate::durable_write(&store.database()).unwrap();
    let mut usage = persistence::usage(&write).unwrap();
    usage.frozen_bytes = MAX_SEND_FROZEN_BYTES;
    usage.frozen_items = MAX_SEND_FROZEN_ITEMS;
    persistence::save_usage(&write, &usage).unwrap();
    write.commit().unwrap();
    let packet = fixtures::packet(false);
    let draft = CompactSend::packet(
        &packet,
        PacketSendOptions {
            intent_seed: [17; 32],
            receipts_allowed: true,
        },
    )
    .unwrap();
    assert!(store.mailbox().insert_compact_send(&draft).is_ok());
    let own = CompactSend::own_history(
        &fixtures::packet(true),
        DeliveryId::from_bytes([18; 16]),
        2,
        [19; 32],
    )
    .unwrap();
    assert!(matches!(
        store.mailbox().insert_compact_send(&own),
        Err(MailboxError::Capacity(_))
    ));
    assert!(store.mailbox().load_send(own.key()).unwrap().is_none());
    assert_eq!(store.mailbox().send_pool_usage().unwrap().metadata_items, 1);
}

#[test]
fn metadata_reservation_counts_both_index_keys_and_values_before_evidence_headroom() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, true);
    let row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let read = store.database().begin_read().unwrap();
    let meta = read.open_table(schema::MAILBOX_SEND_META).unwrap();
    let meta_value = meta.get(key.encode().as_slice()).unwrap().unwrap();
    let due = read.open_table(schema::MAILBOX_SEND_DUE).unwrap();
    let created = read.open_table(schema::MAILBOX_SEND_CREATED).unwrap();
    let due_key = persistence::index(row.due_at_ms, key);
    let created_key = persistence::index(row.created_at_ms, key);
    let due_value = due.get(due_key.as_slice()).unwrap().unwrap();
    let created_value = created.get(created_key.as_slice()).unwrap().unwrap();
    let retirement_bytes = 1 + 8 + KEY_BYTES + KEY_BYTES;
    let index_bytes = retirement_bytes
        + key.encode().len()
        + due_key.len()
        + due_value.value().len()
        + created_key.len()
        + created_value.value().len();
    assert_eq!(INDEX_BYTES as usize, index_bytes);
    let actual = meta_value.value().len() + index_bytes;
    assert!(row.metadata_reservation as usize >= actual + EVIDENCE_RESERVE as usize);
    assert_eq!(
        store.mailbox().send_pool_usage().unwrap().metadata_bytes,
        u64::from(row.metadata_reservation)
    );
}

#[test]
fn own_primary_completion_retains_future_secondary_bytes_until_secondary_commits() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, true);
    store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::StoreCommitted {
                store: StoreId::from_bytes([1; 16]),
                observed_at_ms: 172_800_001,
            },
        )
        .unwrap();
    assert!(matches!(
        store.mailbox().release_send_inner(key),
        Err(MailboxError::InvalidInput(_))
    ));
    assert_eq!(
        store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .as_deref(),
        Some(frozen.inner())
    );
    store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::StoreCommitted {
                store: StoreId::from_bytes([2; 16]),
                observed_at_ms: 172_800_002,
            },
        )
        .unwrap();
    assert!(!store.mailbox().release_send_inner(key).unwrap());
    assert_eq!(store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
    assert_eq!(
        store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .row
            .progress,
        DeliveryProgress::SENT
    );
}
