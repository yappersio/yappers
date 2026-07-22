use hub_core::{
    governance::GovernanceRefs,
    governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, MailboxInboxId},
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    wire::{DocumentKind, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::{
    CheckpointKind, DocumentDescriptor, DocumentStoreError, MAX_PEER_SYNC_STATE_BYTES,
    MAX_PEER_SYNC_STATES_PER_DOCUMENT, PeerCommitAuthority, PeerSyncKey, PeerSyncStateUpdate,
    Store, TransportBindingCommitToken, TransportBindingSelector,
};
use hub_viewbase::validate_complete_governance;
use redb::{ReadableTable, TableDefinition};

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

fn authorized_document(
    store: &Store,
) -> (
    DocumentDescriptor,
    PeerSyncKey,
    PeerCommitAuthority,
    TransportBindingCommitToken,
) {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account_id = root.account_id();
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
    let endpoint = IrohEndpointId::from_bytes([91; 32]);
    let binding = device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint,
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let authorize = root
        .authorize_device(
            &device,
            binding,
            MailboxInboxId::from_bytes([92; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    store.governance().append(&authorize, &[]).unwrap();
    let authority = validate_complete_governance(account_id, &[authorize])
        .unwrap()
        .authority_snapshot()
        .unwrap();
    store
        .transport_bindings()
        .reconcile_baseline(&authority, device.device_id(), device.generation())
        .unwrap();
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
    let token = store
        .transport_bindings()
        .commit_token(
            TransportBindingSelector {
                account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
            },
            endpoint,
            1,
        )
        .unwrap();
    let frontier = store.governance().frontier(account_id).unwrap();
    let authority = PeerCommitAuthority::new(frontier, token.clone()).unwrap();
    (descriptor, key, authority, token)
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
    let (descriptor, first, authority, _) = authorized_document(&store);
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
    let (descriptor, key, authority, token) = authorized_document(&store);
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
            &PeerCommitAuthority::new(vec![GovernanceOpId::from_bytes([1; 32])], token).unwrap(),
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
fn stale_single_peer_state_cas_rolls_back_document() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (descriptor, key, authority, _) = authorized_document(&store);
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

#[test]
fn single_peer_state_update_rejects_thirty_third_peer() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (descriptor, authorized_key, authority, _) = authorized_document(&store);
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
    let (descriptor, key, _, token) = authorized_document(&store);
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
            &PeerCommitAuthority::new(stale_frontier.to_vec(), token).unwrap(),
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

#[test]
fn startup_audit_rejects_orphan_peer_state() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(24);
    let key = peer(&descriptor, 1, 1);
    store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            None,
            &[],
            b"document",
            &[update(key, None, b"state")],
        )
        .unwrap();
    drop(store);

    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    let mut document_key = [0_u8; 64];
    document_key[..32].copy_from_slice(descriptor.account_id.as_bytes());
    document_key[32..].copy_from_slice(descriptor.document_id.as_bytes());
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("documents"))
        .unwrap()
        .remove(document_key.as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(Store::open(Some(temp.path())).is_err());
}

#[test]
fn startup_audit_rejects_zero_generation_peer_key() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(25);
    let key = peer(&descriptor, 1, 1);
    store
        .documents()
        .compare_and_replace_with_peer_states(
            &descriptor,
            None,
            &[],
            b"document",
            &[update(key, None, b"state")],
        )
        .unwrap();
    drop(store);

    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    let definition = TableDefinition::<&[u8], &[u8]>::new("peer_sync_states");
    let mut states = write.open_table(definition).unwrap();
    let (stored_key, value) = {
        let (stored_key, value) = states.iter().unwrap().next().unwrap().unwrap();
        (stored_key.value().to_vec(), value.value().to_vec())
    };
    let mut malformed = stored_key.clone();
    states.remove(stored_key.as_slice()).unwrap();
    malformed[96..].fill(0);
    states
        .insert(malformed.as_slice(), value.as_slice())
        .unwrap();
    drop(states);
    write.commit().unwrap();
    drop(database);

    assert!(Store::open(Some(temp.path())).is_err());
}
