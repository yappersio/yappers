use hub_core::{
    document_v2::RelationshipDocumentIdBodyV1,
    ids::{AccountId, DeviceId, DocumentId},
    wire::WireVersionV1,
};
use hub_store::{DocumentStoreError, PeerSyncKey, RelationshipDocumentDescriptor, Store};

#[test]
fn relationship_peer_state_rejects_wrong_document_scope() {
    let temp = tempfile::tempdir().unwrap();
    let owner = AccountId::from_bytes([11; 32]);
    let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBodyV1 {
        version: WireVersionV1::new(),
        owner_account: owner,
        peer_account: AccountId::from_bytes([12; 32]),
        generation: 1,
    })
    .unwrap();
    let wrong = PeerSyncKey::new(
        owner,
        DocumentId::from_bytes([13; 32]),
        DeviceId::from_bytes([14; 32]),
        1,
    )
    .unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    assert!(matches!(
        store
            .documents()
            .get_relationship_with_peer_sync_state(&descriptor, wrong),
        Err(DocumentStoreError::PeerSyncScopeMismatch)
    ));
}
