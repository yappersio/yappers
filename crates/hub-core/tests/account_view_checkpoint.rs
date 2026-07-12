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
        DocumentIdBodyV1, GovernanceRefsV1, ScopeIdBodyV1, derive_document_id, derive_scope_id,
    },
    ids::{
        AccountId, AccountViewCheckpointId, FriendRequestId, GovernanceOpId, MailboxInboxId,
        ManifestId, RelationshipEventId,
    },
    manifest::{ActiveDevicesV1, DeviceManifestV1, ManifestIdBodyV1, derive_manifest_id},
    relationship_store::RelationshipQuarantineFrontierV1,
    view::{ContactView, RelationshipEventProvenance},
    wire::{ContactState, DocumentKindV1, WireVersion},
};

fn manifest(account_id: AccountId) -> DeviceManifestV1 {
    let id_body = ManifestIdBodyV1 {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefsV1::new(Vec::new()).unwrap(),
        active_devices: ActiveDevicesV1::new(Vec::new()).unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([2; 32]),
    };
    DeviceManifestV1 {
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
            quarantine: RelationshipQuarantineFrontierV1::empty(account_id).unwrap(),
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
            0x3f, 0xa5, 0x8e, 0x8e, 0xae, 0xbd, 0x7c, 0x61, 0xb9, 0x8d, 0x57, 0x52, 0xa8, 0xcc,
            0x3e, 0x9d, 0xce, 0xe4, 0x11, 0x89, 0x0e, 0x47, 0x1f, 0xdc, 0xb6, 0x11, 0x8b, 0x62,
            0x44, 0x82, 0x20, 0xc1,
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
    let body = DocumentIdBodyV1 {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBodyV1::account(foreign)).unwrap(),
        document_kind: DocumentKindV1::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let frontier = AccountDocumentFrontier {
        document_id: derive_document_id(&body).unwrap(),
        descriptor: SyncDocumentDescriptor::account_v1(body),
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
