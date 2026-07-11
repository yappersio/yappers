use hub_app::{
    HubApp,
    sync::{
        AccountDocumentDescriptor, DocumentActor, DocumentLimits, DocumentRegistry,
        DocumentRegistryError, PublicationError,
    },
};
use hub_core::{
    bounded::BoundedBytes,
    governance::{
        DocumentIdBodyV1, OperationIdBodyV1, ScopeIdBodyV1, SignedOpUnsignedV1, SignedOpV1,
        derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, DeviceId, ManifestId},
    wire::{DeviceOperationKindV1, DocumentKindV1, Ed25519SignatureV1, WireVersionV1},
};
use hub_store::{DocumentDescriptor, DocumentStoreError, PeerSyncKey, PeerSyncStateUpdate};

fn descriptor() -> AccountDocumentDescriptor {
    let account_id = AccountId::from_bytes([1; 32]);
    AccountDocumentDescriptor::new(
        account_id,
        DocumentIdBodyV1 {
            version: WireVersionV1::new(),
            scope_id: derive_scope_id(&ScopeIdBodyV1::account(account_id)).unwrap(),
            document_kind: DocumentKindV1::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        },
    )
    .unwrap()
}

fn actor(byte: u8) -> DocumentActor {
    DocumentActor::new(DeviceId::from_bytes([byte; 32]), 1).unwrap()
}

fn operation(descriptor: &AccountDocumentDescriptor, byte: u8) -> SignedOpV1 {
    let id_body = OperationIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: DeviceId::from_bytes([byte; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([2; 32]),
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: u64::from(byte),
        carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![byte]).unwrap(),
    };
    SignedOpV1 {
        version: WireVersionV1::new(),
        unsigned: SignedOpUnsignedV1 {
            version: WireVersionV1::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519SignatureV1::from_bytes([byte; 64]),
    }
}

#[test]
fn persisted_document_reloads_with_exact_heads_and_new_actor() {
    let temp = tempfile::tempdir().unwrap();
    let descriptor = descriptor();
    let signed = operation(&descriptor, 7);
    {
        let app = HubApp::open(Some(temp.path())).unwrap();
        let registry = DocumentRegistry::new(app.store());
        let mut persisted = registry
            .load_or_create(descriptor.clone(), actor(7), DocumentLimits::production())
            .unwrap();
        persisted.document_mut().append(&signed).unwrap();
        assert_eq!(
            app.local_documents()
                .persist_candidate(&mut persisted)
                .unwrap(),
            1
        );
        assert_eq!(persisted.revision(), Some(1));
    }

    let app = HubApp::open(Some(temp.path())).unwrap();
    let registry = DocumentRegistry::new(app.store());
    let mut reloaded = registry
        .load_or_create(descriptor, actor(8), DocumentLimits::production())
        .unwrap();
    assert_eq!(reloaded.revision(), Some(1));
    assert_eq!(
        reloaded.document_mut().extract().unwrap().operations,
        vec![signed]
    );
}

#[test]
fn stale_registry_writer_fails_without_advancing_its_revision() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let registry = DocumentRegistry::new(app.store());
    let descriptor = descriptor();
    let mut initial = registry
        .load_or_create(descriptor.clone(), actor(1), DocumentLimits::production())
        .unwrap();
    app.local_documents()
        .persist_candidate(&mut initial)
        .unwrap();

    let mut first = registry
        .load_or_create(descriptor.clone(), actor(2), DocumentLimits::production())
        .unwrap();
    let mut stale = registry
        .load_or_create(descriptor.clone(), actor(3), DocumentLimits::production())
        .unwrap();
    first
        .document_mut()
        .append(&operation(&descriptor, 2))
        .unwrap();
    stale
        .document_mut()
        .append(&operation(&descriptor, 3))
        .unwrap();
    app.local_documents().persist_candidate(&mut first).unwrap();

    assert!(matches!(
        app.local_documents().persist_candidate(&mut stale),
        Err(PublicationError::Registry(DocumentRegistryError::Store(
            DocumentStoreError::DocumentConflict {
                expected: Some(1),
                actual: Some(2)
            }
        )))
    ));
    assert_eq!(stale.revision(), Some(1));
}

#[test]
fn stored_heads_must_match_saved_automerge_document() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let store = app.store();
    let descriptor = descriptor();
    let registry = DocumentRegistry::new(store);
    let mut persisted = registry
        .load_or_create(descriptor.clone(), actor(4), DocumentLimits::production())
        .unwrap();
    persisted
        .document_mut()
        .append(&operation(&descriptor, 4))
        .unwrap();
    app.local_documents()
        .persist_candidate(&mut persisted)
        .unwrap();

    let snapshot = store
        .documents()
        .get(descriptor.account_id, descriptor.document_id)
        .unwrap()
        .unwrap();
    let stored_descriptor =
        DocumentDescriptor::new(descriptor.account_id, descriptor.body.clone()).unwrap();
    store
        .documents()
        .compare_and_replace(
            &stored_descriptor,
            Some(snapshot.revision),
            &[[0xff; 32]],
            &snapshot.bytes,
        )
        .unwrap();

    assert!(matches!(
        registry.load_or_create(descriptor, actor(4), DocumentLimits::production()),
        Err(DocumentRegistryError::PersistedHeadsMismatch)
    ));
}

#[test]
fn malformed_saved_document_fails_closed_on_load() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let store = app.store();
    let descriptor = descriptor();
    let stored_descriptor =
        DocumentDescriptor::new(descriptor.account_id, descriptor.body.clone()).unwrap();
    store
        .documents()
        .compare_and_replace(&stored_descriptor, None, &[], b"not-an-automerge-save")
        .unwrap();

    let registry = DocumentRegistry::new(store);
    assert!(matches!(
        registry.load_or_create(descriptor, actor(5), DocumentLimits::production()),
        Err(DocumentRegistryError::Document(_))
    ));
}

#[test]
fn explicitly_named_local_persist_clears_peer_sync_state() {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let store = app.store();
    let descriptor = descriptor();
    let stored_descriptor =
        DocumentDescriptor::new(descriptor.account_id, descriptor.body.clone()).unwrap();
    let registry = DocumentRegistry::new(store);
    let mut persisted = registry
        .load_or_create(descriptor.clone(), actor(6), DocumentLimits::production())
        .unwrap();
    app.local_documents()
        .persist_candidate(&mut persisted)
        .unwrap();

    let snapshot = store
        .documents()
        .get(descriptor.account_id, descriptor.document_id)
        .unwrap()
        .unwrap();
    let peer_key = PeerSyncKey::new(
        descriptor.account_id,
        descriptor.document_id,
        DeviceId::from_bytes([9; 32]),
        1,
    )
    .unwrap();
    store
        .documents()
        .compare_and_replace_with_peer_states(
            &stored_descriptor,
            Some(snapshot.revision),
            &snapshot.heads,
            &snapshot.bytes,
            &[PeerSyncStateUpdate {
                key: peer_key,
                expected_revision: None,
                bytes: vec![1, 2, 3],
            }],
        )
        .unwrap();
    assert!(
        store
            .documents()
            .peer_sync_state(peer_key)
            .unwrap()
            .is_some()
    );

    let mut reloaded = registry
        .load_or_create(descriptor, actor(6), DocumentLimits::production())
        .unwrap();
    app.local_documents()
        .persist_candidate(&mut reloaded)
        .unwrap();
    assert!(
        store
            .documents()
            .peer_sync_state(peer_key)
            .unwrap()
            .is_none()
    );
}
