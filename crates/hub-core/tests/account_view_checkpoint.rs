use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers, AccountViewCheckpoint,
        AccountViewIdBody, AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads,
        derive_account_view_id,
    },
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{
        DocumentIdBody, GovernanceRefs, ScopeIdBody, derive_document_id, derive_scope_id,
    },
    ids::{
        AccountId, AccountViewCheckpointId, FriendRequestId, GovernanceOpId, MailboxInboxId,
        ManifestId, RelationshipEventId,
    },
    manifest::{ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id},
    relationship_store::RelationshipQuarantineFrontier,
    view::{ActivityRetentionView, ContactView, RelationshipEventProvenance},
    wire::{ContactState, DocumentKind, WireVersion},
};

fn manifest(account_id: AccountId) -> DeviceManifest {
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(Vec::new()).unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([2; 32]),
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
        created_rooms: BoundedVec::new(Vec::new()).unwrap(),
        room_memberships: BoundedVec::new(Vec::new()).unwrap(),
        activity_retention: None,
        activity: BoundedVec::new(Vec::new()).unwrap(),
    };
    AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id,
        frontier: AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id,
            governance_heads: AccountGovernanceHeads::new(Vec::new()).unwrap(),
            source_heads,
            quarantine: RelationshipQuarantineFrontier::empty(account_id).unwrap(),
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
fn account_view_checkpoint_binds_and_validates_activity_retention() {
    let mut checkpoint = checkpoint_fixture();
    let original_view_id = checkpoint.snapshot.view_id;
    checkpoint.snapshot.id_body.activity_retention = Some(ActivityRetentionView {
        checkpoint_operation_id: hub_core::ids::OperationId::from_bytes([8; 32]),
        minimum_partition: 202_607,
        minimum_generation: 3,
    });
    checkpoint.snapshot.view_id = derive_account_view_id(&checkpoint.snapshot.id_body).unwrap();
    assert_ne!(checkpoint.snapshot.view_id, original_view_id);
    assert!(encode_canonical_body(&checkpoint.snapshot).is_ok());

    checkpoint
        .snapshot
        .id_body
        .activity_retention
        .as_mut()
        .unwrap()
        .minimum_partition = 199_912;
    assert!(encode_canonical_body(&checkpoint.snapshot).is_err());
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
            0x05, 0x64, 0x19, 0x90, 0xb1, 0xb8, 0x6b, 0xb0, 0x3e, 0x2f, 0xe3, 0x97, 0x0b, 0x9d,
            0xe6, 0x6d, 0x67, 0x49, 0x79, 0xb8, 0xd9, 0xc3, 0x98, 0x2d, 0x57, 0xb9, 0xcb, 0xf7,
            0x4f, 0xc2, 0xbc, 0xa8,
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

    let mut checkpoint = checkpoint_fixture();
    checkpoint.frontier.quarantine.peer_gate_count = 1;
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
