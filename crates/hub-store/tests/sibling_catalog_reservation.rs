use hub_core::{
    device_catalog::CatalogEntry,
    device_sync::SyncHeads,
    document::{
        RelationshipDocumentIdBody, SyncDocumentDescriptor, derive_relationship_document_id,
    },
    ids::AccountId,
    wire::WireVersion,
};
use hub_store::Store;

#[test]
fn sibling_catalog_reservation_survives_audit_before_document_arrives() {
    let directory = tempfile::tempdir().unwrap();
    let account = AccountId::from_bytes([31; 32]);
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: account,
        peer_account: AccountId::from_bytes([32; 32]),
        generation: 1,
    };
    let entry = CatalogEntry {
        version: WireVersion::new(),
        document_id: derive_relationship_document_id(&descriptor).unwrap(),
        descriptor: SyncDocumentDescriptor::relationship(descriptor),
        heads: SyncHeads::new(Vec::new()).unwrap(),
    };
    {
        let store = Store::open(Some(directory.path())).unwrap();
        assert!(
            store
                .run_deferred_audits()
                .iter()
                .all(|finding| finding.table != "relationships")
        );
        store
            .relationships()
            .reserve_sibling_catalog(account, &[entry])
            .unwrap();
    }
    let reopened = Store::open(Some(directory.path())).unwrap();
    let findings = reopened.run_deferred_audits();
    assert!(
        findings
            .iter()
            .all(|finding| finding.table != "relationships"),
        "a committed sibling reservation must pass its own store audit"
    );
}
