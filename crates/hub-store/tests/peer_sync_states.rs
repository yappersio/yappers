use hub_core::{
    governance::GovernanceRefs,
    governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId},
    wire::{DocumentKind, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::{
    CheckpointKind, DocumentDescriptor, DocumentStoreError, DocumentSummary, MAX_DOCUMENT_BYTES,
    MAX_PEER_SYNC_STATE_BYTES, MAX_PEER_SYNC_STATES_PER_DOCUMENT, PeerCommitAuthority, PeerSyncKey,
    PeerSyncStateUpdate, Store,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

fn authorized_document(store: &Store) -> (DocumentDescriptor, PeerSyncKey, PeerCommitAuthority) {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account_id = root.account_id();
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
    let endpoint = IrohEndpointId::from_bytes([91; 32]);
    let authorize = root
        .authorize_device(
            &device,
            endpoint,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    store.governance().append(&authorize, &[]).unwrap();
    let descriptor = DocumentDescriptor::new(
        account_id,
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
            document_kind: DocumentKind::NOTE,
            partition: 1,
            generation: 1,
        },
    )
    .unwrap();
    let key = PeerSyncKey::new(
        account_id,
        descriptor.document_id,
        device.device_id(),
        device.generation(),
    )
    .unwrap();
    let frontier = store.governance().frontier(account_id).unwrap();
    let authority = PeerCommitAuthority::new(frontier).unwrap();
    (descriptor, key, authority)
}

fn descriptor(account: u8) -> DocumentDescriptor {
    let account_id = AccountId::from_bytes([account; 32]);
    DocumentDescriptor::new(
        account_id,
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
            document_kind: DocumentKind::NOTE,
            partition: 1,
            generation: 1,
        },
    )
    .unwrap()
}

fn peer(descriptor: &DocumentDescriptor, device: u8, generation: u32) -> PeerSyncKey {
    PeerSyncKey::new(
        descriptor.account_id,
        descriptor.document_id,
        DeviceId::from_bytes([device; 32]),
        generation,
    )
    .unwrap()
}

fn update(key: PeerSyncKey, expected_revision: Option<u64>, bytes: &[u8]) -> PeerSyncStateUpdate {
    PeerSyncStateUpdate {
        key,
        expected_revision,
        bytes: bytes.to_vec(),
    }
}

#[test]
fn peer_state_survives_restart_and_new_device_generation_uses_new_key() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(20);
    let first = peer(&descriptor, 1, 1);
    let next_generation = peer(&descriptor, 1, 2);
    let commit = store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            None,
            &[[1; 32]],
            b"document",
            &[
                update(first, None, b"first"),
                update(next_generation, None, b"next"),
            ],
        )
        .unwrap();
    assert_eq!(commit.peer_states.len(), 2);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .documents()
            .peer_sync_state(first)
            .unwrap()
            .unwrap()
            .bytes,
        b"first"
    );
    assert_eq!(
        reopened
            .documents()
            .peer_sync_state(next_generation)
            .unwrap()
            .unwrap()
            .bytes,
        b"next"
    );
}

#[test]
fn stale_peer_cas_rolls_back_document_checkpoint_and_states() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(21);
    let key = peer(&descriptor, 2, 1);
    let first = store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            None,
            &[[1; 32]],
            b"first document",
            &[update(key, None, b"first state")],
        )
        .unwrap();
    let checkpoint = store
        .documents()
        .replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            first.document.revision,
            &first.document.heads,
            CheckpointKind::AutomergeSave,
            b"checkpoint",
        )
        .unwrap();

    assert!(matches!(
        store.documents().compare_and_replace_with_peer_states(
            &descriptor,
            Some(first.document.revision),
            &[[2; 32]],
            b"mutated document",
            &[update(key, None, b"mutated state")],
        ),
        Err(DocumentStoreError::PeerSyncStateConflict { .. })
    ));
    assert_eq!(
        store
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(first.document)
    );
    assert_eq!(
        store
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(checkpoint)
    );
    assert_eq!(
        store
            .documents()
            .peer_sync_state(key)
            .unwrap()
            .unwrap()
            .bytes,
        b"first state"
    );
}

#[test]
fn replacement_clears_unmentioned_peer_states() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(26);
    let first = peer(&descriptor, 1, 1);
    let second = peer(&descriptor, 2, 1);
    let initial = store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            None,
            &[],
            b"first",
            &[update(first, None, b"one"), update(second, None, b"two")],
        )
        .unwrap();
    let replacement = store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            Some(initial.document.revision),
            &[],
            b"second",
            &[update(second, Some(1), b"two updated")],
        )
        .unwrap();
    assert!(store.documents().peer_sync_state(first).unwrap().is_none());
    assert_eq!(
        store
            .documents()
            .peer_sync_state(second)
            .unwrap()
            .unwrap()
            .revision,
        2
    );

    store
        .documents()
        .compare_and_replace(
            &descriptor,
            Some(replacement.document.revision),
            &[],
            b"plain replacement",
        )
        .unwrap();
    assert!(store.documents().peer_sync_state(second).unwrap().is_none());
}

#[test]
fn single_peer_state_update_preserves_another_peer() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (descriptor, first, authority) = authorized_document(&store);
    let second = peer(&descriptor, 2, 1);
    let mut initial_updates = vec![update(first, None, b"one"), update(second, None, b"two")];
    initial_updates.sort_by_key(|update| update.key);
    let initial = store
        .documents()
        .compare_and_replace_with_peer_states(&descriptor, None, &[], b"first", &initial_updates)
        .unwrap();

    let commit = store
        .documents()
        .compare_and_replace_with_peer_state(
            &descriptor,
            Some(initial.document.revision),
            &authority,
            &[],
            b"second",
            &update(first, Some(1), b"one updated"),
        )
        .unwrap();

    assert_eq!(commit.peer_states.len(), 2);
    assert_eq!(
        store
            .documents()
            .peer_sync_state(first)
            .unwrap()
            .unwrap()
            .bytes,
        b"one updated"
    );
    assert_eq!(
        store
            .documents()
            .peer_sync_state(second)
            .unwrap()
            .unwrap()
            .bytes,
        b"two"
    );
}

#[test]
fn peer_state_only_commit_preserves_document_revision_and_checkpoint() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (descriptor, key, authority) = authorized_document(&store);
    let initial = store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            None,
            &[[1; 32]],
            b"document",
            &[update(key, None, b"first state")],
        )
        .unwrap();
    let checkpoint = store
        .documents()
        .replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            initial.document.revision,
            &initial.document.heads,
            CheckpointKind::AutomergeSave,
            b"checkpoint",
        )
        .unwrap();

    assert!(matches!(
        store.documents().commit_peer_state_only(
            &descriptor,
            initial.document.revision,
            &authority,
            &update(key, None, b"stale peer state"),
        ),
        Err(DocumentStoreError::PeerSyncStateConflict { .. })
    ));
    assert!(matches!(
        store.documents().commit_peer_state_only(
            &descriptor,
            initial.document.revision,
            &PeerCommitAuthority::new(vec![GovernanceOpId::from_bytes([1; 32])]).unwrap(),
            &update(key, Some(1), b"stale authority"),
        ),
        Err(DocumentStoreError::GovernanceFrontierConflict { .. })
    ));
    assert_eq!(
        store
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(initial.document.clone())
    );
    assert_eq!(
        store
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(checkpoint.clone())
    );
    assert_eq!(
        store
            .documents()
            .peer_sync_state(key)
            .unwrap()
            .unwrap()
            .bytes,
        b"first state"
    );

    let commit = store
        .documents()
        .commit_peer_state_only(
            &descriptor,
            initial.document.revision,
            &authority,
            &update(key, Some(1), b"updated state"),
        )
        .unwrap();

    assert_eq!(commit.document, initial.document);
    assert_eq!(
        commit.peer_states,
        vec![store.documents().peer_sync_state(key).unwrap().unwrap()]
    );
    assert_eq!(commit.peer_states[0].revision, 2);
    assert_eq!(commit.peer_states[0].bytes, b"updated state");
    assert_eq!(
        store
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(checkpoint)
    );
}

#[test]
fn append_commit_extends_only_the_exact_summarized_payload() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (descriptor, key, authority) = authorized_document(&store);
    let initial = store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            None,
            &[[1; 32]],
            b"document",
            &[update(key, None, b"first state")],
        )
        .unwrap();
    store
        .documents()
        .replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            initial.document.revision,
            &initial.document.heads,
            CheckpointKind::AutomergeSave,
            b"checkpoint",
        )
        .unwrap();
    let summary = DocumentSummary {
        descriptor: descriptor.clone(),
        revision: initial.document.revision,
        heads: initial.document.heads.clone(),
        byte_len: initial.document.bytes.len(),
    };
    let append = |expected: &DocumentSummary, authority: &PeerCommitAuthority, appended: &[u8]| {
        store.documents().compare_and_append_with_peer_state(
            expected,
            authority,
            &[[2; 32]],
            appended,
            &update(key, Some(1), b"next state"),
        )
    };

    let mut other_length = summary.clone();
    other_length.byte_len += 1;
    assert!(matches!(
        append(&other_length, &authority, b"+delta"),
        Err(DocumentStoreError::DescriptorConflict)
    ));
    let mut other_heads = summary.clone();
    other_heads.heads = vec![[3; 32]];
    assert!(matches!(
        append(&other_heads, &authority, b"+delta"),
        Err(DocumentStoreError::DescriptorConflict)
    ));
    let mut other_revision = summary.clone();
    other_revision.revision += 1;
    assert!(matches!(
        append(&other_revision, &authority, b"+delta"),
        Err(DocumentStoreError::DocumentConflict { .. })
    ));
    let stale_authority =
        PeerCommitAuthority::new(vec![GovernanceOpId::from_bytes([1; 32])]).unwrap();
    assert!(matches!(
        append(&summary, &stale_authority, b"+delta"),
        Err(DocumentStoreError::GovernanceFrontierConflict { .. })
    ));
    assert!(matches!(
        append(&summary, &authority, &vec![0; MAX_DOCUMENT_BYTES]),
        Err(DocumentStoreError::DocumentTooLarge)
    ));
    assert_eq!(
        store
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(initial.document.clone())
    );

    let appended = append(&summary, &authority, b"+delta").unwrap();
    assert_eq!(
        appended.document,
        DocumentSummary {
            descriptor: descriptor.clone(),
            revision: initial.document.revision + 1,
            heads: vec![[2; 32]],
            byte_len: b"document+delta".len(),
        }
    );
    assert_eq!(appended.peer_state.revision, 2);
    assert_eq!(appended.peer_state.bytes, b"next state");
    assert_eq!(
        store
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        None
    );
    drop(store);

    // The startup audit accepts the appended row and reads it back exactly.
    let store = Store::open(Some(temp.path())).unwrap();
    let stored = store
        .documents()
        .get(descriptor.account_id, descriptor.document_id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.bytes, b"document+delta");
    assert_eq!(stored.revision, appended.document.revision);
    assert_eq!(stored.heads, appended.document.heads);
    assert_eq!(
        store.documents().peer_sync_state(key).unwrap(),
        Some(appended.peer_state)
    );
}

#[test]
fn stale_single_peer_state_cas_rolls_back_document() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (descriptor, key, authority) = authorized_document(&store);
    let initial = store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            None,
            &[],
            b"first",
            &[update(key, None, b"state")],
        )
        .unwrap();

    assert!(matches!(
        store.documents().compare_and_replace_with_peer_state(
            &descriptor,
            Some(initial.document.revision),
            &authority,
            &[],
            b"mutated",
            &update(key, None, b"mutated state"),
        ),
        Err(DocumentStoreError::PeerSyncStateConflict { .. })
    ));
    assert_eq!(
        store
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(initial.document)
    );
}

/// Without an active device set nothing is retired, so the per-document bound still holds.
#[test]
fn single_peer_state_update_rejects_thirty_third_peer() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (descriptor, authorized_key, authority) = authorized_document(&store);
    let mut updates = (0..MAX_PEER_SYNC_STATES_PER_DOCUMENT)
        .map(|index| update(peer(&descriptor, index as u8, 1), None, b"state"))
        .collect::<Vec<_>>();
    updates.sort_by_key(|update| update.key);
    let initial = store
        .documents()
        .compare_and_replace_with_peer_states(&descriptor, None, &[], b"first", &updates)
        .unwrap();

    assert!(matches!(
        store.documents().compare_and_replace_with_peer_state(
            &descriptor,
            Some(initial.document.revision),
            &authority,
            &[],
            b"over quota",
            &update(authorized_key, None, b"extra"),
        ),
        Err(DocumentStoreError::PeerSyncStateQuotaExceeded)
    ));
    assert_eq!(
        store
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(initial.document)
    );
}

#[test]
fn governance_frontier_conflict_rolls_back_single_peer_commit() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (descriptor, key, _) = authorized_document(&store);
    let initial = store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            None,
            &[],
            b"first",
            &[update(key, None, b"state")],
        )
        .unwrap();
    let stale_frontier = [GovernanceOpId::from_bytes([1; 32])];

    assert!(matches!(
        store.documents().compare_and_replace_with_peer_state(
            &descriptor,
            Some(initial.document.revision),
            &PeerCommitAuthority::new(stale_frontier.to_vec()).unwrap(),
            &[],
            b"mutated",
            &update(key, Some(1), b"mutated state"),
        ),
        Err(DocumentStoreError::GovernanceFrontierConflict { .. })
    ));
    assert_eq!(
        store
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(initial.document)
    );
    assert_eq!(
        store
            .documents()
            .peer_sync_state(key)
            .unwrap()
            .unwrap()
            .bytes,
        b"state"
    );
}

#[test]
fn document_and_peer_state_load_share_one_read_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let document_descriptor = descriptor(31);
    let key = peer(&document_descriptor, 1, 1);
    let initial = store
        .documents()
        .compare_and_replace_with_peer_states(
            &document_descriptor,
            None,
            &[],
            b"document",
            &[update(key, None, b"state")],
        )
        .unwrap();

    let loaded = store
        .documents()
        .get_with_peer_sync_state(
            document_descriptor.account_id,
            document_descriptor.document_id,
            key,
        )
        .unwrap();
    assert_eq!(loaded.document, Some(initial.document));
    assert_eq!(loaded.peer_state, Some(initial.peer_states[0].clone()));

    let foreign_descriptor = descriptor(32);
    assert!(matches!(
        store.documents().get_with_peer_sync_state(
            document_descriptor.account_id,
            document_descriptor.document_id,
            peer(&foreign_descriptor, 1, 1),
        ),
        Err(DocumentStoreError::PeerSyncScopeMismatch)
    ));
}

#[test]
fn peer_state_quota_size_and_update_order_are_enforced() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(22);
    let document = store
        .documents()
        .compare_and_replace(&descriptor, None, &[], b"document")
        .unwrap();
    let updates = (0..MAX_PEER_SYNC_STATES_PER_DOCUMENT)
        .map(|index| update(peer(&descriptor, index as u8, 1), None, b"state"))
        .collect::<Vec<_>>();
    let commit = store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            Some(document.revision),
            &[],
            b"document two",
            &updates,
        )
        .unwrap();
    let over = (0..=MAX_PEER_SYNC_STATES_PER_DOCUMENT)
        .map(|index| {
            update(
                peer(&descriptor, index as u8, 1),
                (index < MAX_PEER_SYNC_STATES_PER_DOCUMENT).then_some(1),
                b"over",
            )
        })
        .collect::<Vec<_>>();
    assert!(matches!(
        store.documents().compare_and_replace_with_peer_states(
            &descriptor,
            Some(commit.document.revision),
            &[],
            b"over quota",
            &over,
        ),
        Err(DocumentStoreError::PeerSyncStateQuotaExceeded)
    ));
    assert!(matches!(
        store.documents().compare_and_replace_with_peer_states(
            &descriptor,
            Some(commit.document.revision),
            &[],
            b"oversized",
            &[update(
                peer(&descriptor, 40, 1),
                None,
                &vec![0; MAX_PEER_SYNC_STATE_BYTES + 1],
            )],
        ),
        Err(DocumentStoreError::PeerSyncStateTooLarge)
    ));
    let high = update(peer(&descriptor, 42, 1), None, b"high");
    let low = update(peer(&descriptor, 41, 1), None, b"low");
    assert!(matches!(
        store.documents().compare_and_replace_with_peer_states(
            &descriptor,
            Some(commit.document.revision),
            &[],
            b"unsorted",
            &[high, low],
        ),
        Err(DocumentStoreError::PeerSyncUpdatesNotSortedUnique)
    ));
}

#[test]
fn detach_removes_every_peer_state() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(23);
    let keys = [peer(&descriptor, 1, 1), peer(&descriptor, 2, 1)];
    let commit = store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            None,
            &[],
            b"document",
            &[update(keys[0], None, b"one"), update(keys[1], None, b"two")],
        )
        .unwrap();
    store
        .documents()
        .detach(
            descriptor.account_id,
            descriptor.document_id,
            commit.document.revision,
        )
        .unwrap();
    for key in keys {
        assert!(store.documents().peer_sync_state(key).unwrap().is_none());
    }
}

/// The peer commit authority of a sync with `active` as the account's active devices.
fn authority_with_active(
    authority: &PeerCommitAuthority,
    active: &[(DeviceId, u32)],
) -> PeerCommitAuthority {
    authority
        .clone()
        .with_active_devices(active.iter().copied())
        .unwrap()
}

/// Lifetime churn: 32 sibling device generations synced this document one after another and
/// were removed again. The next active device's sync still commits, and only active devices'
/// states stay.
#[test]
fn retired_sibling_states_do_not_block_a_new_device_sync() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (descriptor, current_key, authority) = authorized_document(&store);
    let mut document = store
        .documents()
        .compare_and_replace(&descriptor, None, &[], b"v0")
        .unwrap();
    for index in 0..MAX_PEER_SYNC_STATES_PER_DOCUMENT {
        // Each earlier device was the active sibling while it synced.
        let key = peer(&descriptor, index as u8, 1);
        let synced = authority_with_active(&authority, &[(key.peer_device_id, 1)]);
        let body = format!("v{}", index + 1);
        document = store
            .documents()
            .compare_and_replace_with_peer_state(
                &descriptor,
                Some(document.revision),
                &synced,
                &[],
                body.as_bytes(),
                &update(key, None, b"state"),
            )
            .unwrap()
            .document;
    }
    // The last of them is still an active sibling; the rest were removed.
    let survivor = peer(
        &descriptor,
        (MAX_PEER_SYNC_STATES_PER_DOCUMENT - 1) as u8,
        1,
    );
    let current = authority_with_active(
        &authority,
        &[
            (survivor.peer_device_id, survivor.peer_generation),
            (current_key.peer_device_id, current_key.peer_generation),
        ],
    );
    let commit = store
        .documents()
        .compare_and_replace_with_peer_state(
            &descriptor,
            Some(document.revision),
            &current,
            &[],
            b"incoming changes",
            &update(current_key, None, b"new device"),
        )
        .expect("a new active device's sync commits after lifetime churn");
    assert_eq!(commit.document.bytes, b"incoming changes");
    let mut expected = vec![survivor, current_key];
    expected.sort();
    assert_eq!(
        commit
            .peer_states
            .iter()
            .map(|state| state.key)
            .collect::<Vec<_>>(),
        expected
    );
    for index in 0..MAX_PEER_SYNC_STATES_PER_DOCUMENT - 1 {
        assert_eq!(
            store
                .documents()
                .peer_sync_state(peer(&descriptor, index as u8, 1))
                .unwrap(),
            None
        );
    }
}
