use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers, AccountViewCheckpoint,
        AccountViewIdBody, AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads,
        derive_account_view_id,
    },
    bounded::BoundedVec,
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{
        DocumentIdBody, GovernanceRefs, ScopeIdBody, derive_document_id, derive_scope_id,
    },
    ids::{
        AccountId, AccountViewCheckpointId, FriendRequestId, GovernanceOpId, ManifestId,
        RelationshipEventId,
    },
    manifest::{ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id},
    view::{ContactView, RelationshipEventProvenance},
    wire::{ContactState, DocumentKind, SyncDocumentDescriptorKind, WireVersion},
};

fn manifest(account_id: AccountId) -> DeviceManifest {
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(Vec::new()).unwrap(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

fn checkpoint_fixture() -> AccountViewCheckpoint {
    let account_id = AccountId::from_bytes([1; 32]);
    let source_heads = BoundedVec::new(Vec::new()).unwrap();
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id,
        manifest: manifest(account_id),
        source_heads: source_heads.clone(),
        relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
        profile: None,
        contacts: ContactViews::new(Vec::new()).unwrap(),
        space_directory: BoundedVec::new(Vec::new()).unwrap(),
    };
    AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id,
        frontier: AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id,
            governance_heads: AccountGovernanceHeads::new(Vec::new()).unwrap(),
            source_heads,
            documents: AccountDocumentFrontiers::new(Vec::new()).unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(Vec::new()).unwrap(),
        },
        snapshot: AccountViewSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        },
    }
}

#[test]
fn account_view_checkpoint_round_trips_and_has_stable_view_id() {
    let checkpoint = checkpoint_fixture();
    let bytes = encode_canonical_body(&checkpoint).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountViewCheckpoint>(&bytes).unwrap(),
        checkpoint
    );
    assert_eq!(
        checkpoint.snapshot.view_id,
        AccountViewCheckpointId::from_bytes([
            0xb9, 0x30, 0x0d, 0xfa, 0xfb, 0xf5, 0xb5, 0x6b, 0xd1, 0x12, 0x00, 0xd5, 0xb5, 0x3f,
            0x89, 0x03, 0x5a, 0x22, 0x3d, 0x2a, 0x64, 0x8c, 0x75, 0x0b, 0xae, 0x8e, 0x24, 0x17,
            0x3b, 0x9a, 0xd8, 0x0c,
        ])
    );
}

#[test]
fn account_view_checkpoint_rejects_cross_component_mismatch() {
    let mut checkpoint = checkpoint_fixture();
    checkpoint.frontier.account_id = AccountId::from_bytes([9; 32]);
    assert!(encode_canonical_body(&checkpoint).is_err());

    let mut checkpoint = checkpoint_fixture();
    checkpoint.snapshot.view_id = AccountViewCheckpointId::from_bytes([9; 32]);
    assert!(encode_canonical_body(&checkpoint).is_err());
}

#[test]
fn frontier_rejects_foreign_account_document_scope() {
    let local = AccountId::from_bytes([1; 32]);
    let foreign = AccountId::from_bytes([8; 32]);
    let body = DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(foreign)).unwrap(),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let frontier = AccountDocumentFrontier {
        document_id: derive_document_id(&body).unwrap(),
        descriptor: SyncDocumentDescriptor::account(body),
        revision: 1,
        heads: SyncHeads::new(Vec::new()).unwrap(),
    };
    assert!(frontier.validate_shape(local).is_err());
}

#[test]
fn an_unknown_document_kind_with_an_account_body_is_unknown_not_a_document_frontier() {
    let mut checkpoint = checkpoint_fixture();
    let account_id = checkpoint.account_id;
    let body = DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let document_id = derive_document_id(&body).unwrap();
    let mut descriptor = SyncDocumentDescriptor::account(body);
    descriptor.descriptor_kind = SyncDocumentDescriptorKind::from_code(3).unwrap();
    checkpoint.frontier.documents = AccountDocumentFrontiers::new(vec![AccountDocumentFrontier {
        document_id,
        descriptor,
        revision: 1,
        heads: SyncHeads::new(Vec::new()).unwrap(),
    }])
    .unwrap();

    assert!(matches!(
        decode_canonical_body::<AccountEvidenceFrontier>(
            &postcard::to_allocvec(&checkpoint.frontier).unwrap()
        ),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
    ));
}

#[test]
fn account_view_checkpoint_rejects_contact_without_relationship_evidence() {
    let mut checkpoint = checkpoint_fixture();
    let peer = AccountId::from_bytes([3; 32]);
    checkpoint.snapshot.id_body.contacts = ContactViews::new(vec![ContactView {
        version: WireVersion::new(),
        peer_account: peer,
        state: ContactState::PENDING,
        request_id: Some(FriendRequestId::from_bytes([4; 16])),
        requested: Some(RelationshipEventProvenance {
            version: WireVersion::new(),
            event_id: RelationshipEventId::from_bytes([5; 32]),
            event_account: peer,
            author_manifest_id: ManifestId::from_bytes([6; 32]),
            governance_heads: BoundedVec::new(vec![GovernanceOpId::from_bytes([7; 32])]).unwrap(),
            freeze_governance_ids: BoundedVec::new(Vec::new()).unwrap(),
        }),
        accepted: None,
        private_policy_operation_id: None,
    }])
    .unwrap();
    checkpoint.snapshot.view_id = derive_account_view_id(&checkpoint.snapshot.id_body).unwrap();
    assert!(encode_canonical_body(&checkpoint).is_err());
}
