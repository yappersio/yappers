//! Source changes and stale selections cannot checkpoint or transmit old own-history work.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::mailbox::send_intent::tests::fixtures;

fn candidate(row: &ClientSendRow) -> TopUpCandidate {
    TopUpCandidate {
        key: SendKey::of(row),
        expected_generation: row.generation,
        semantic_id: row.semantic_id,
        source_revision: row.source_revision,
        target_manifest: row.target_manifest,
        store: StoreId::from_bytes([2; 16]),
        not_after: row.not_after.unwrap(),
        inner_hash: row.inner_hash.unwrap(),
    }
}

#[test]
fn missing_source_and_stale_generation_leave_original_frozen_material_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, true);
    let row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let selected = candidate(&row);
    assert!(matches!(
        store
            .mailbox()
            .begin_topup(selected, row.target_manifest, 172_800_001),
        Err(MailboxError::StateChanged)
    ));
    let old = TopUpCandidate {
        expected_generation: selected.expected_generation - 1,
        ..selected
    };
    assert!(matches!(
        store
            .mailbox()
            .begin_topup(old, row.target_manifest, 172_800_001),
        Err(MailboxError::StateChanged)
    ));
    let loaded = store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(loaded.row.soft_pending, 1);
    assert_eq!(loaded.row.generation, row.generation);
    assert_eq!(loaded.inner.as_deref(), Some(frozen.inner()));
}

#[test]
fn pure_topup_binding_keeps_the_original_header_and_rejects_a_new_manifest_or_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, true);
    let row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let selected = candidate(&row);
    let next = validate_candidate(&row, selected, row.target_manifest, 172_800_001).unwrap();
    assert_eq!(
        next.destinations.as_slice()[1]
            .decode()
            .unwrap()
            .header
            .unwrap()
            .as_bytes(),
        row.destinations.as_slice()[1]
            .decode()
            .unwrap()
            .header
            .unwrap()
            .as_bytes()
    );
    assert!(validate_candidate(&row, selected, [99; 32], 172_800_001).is_err());
    assert!(validate_candidate(&row, selected, row.target_manifest, selected.not_after).is_err());
}
