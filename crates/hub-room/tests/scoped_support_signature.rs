use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::*,
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
    room_operation::RoomOperationKind,
    room_scope::*,
    room_scoped_operation::*,
    room_scoped_support::RoomScopedSupportOperation,
    wire::*,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_room::{
    AcceptedRoomAccountAuthority, ScopedSupportSignatureError, verify_scoped_support_signature,
};
use hub_viewbase::validate_complete_governance;
struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        Ok(())
    }
}
fn device(seed: u8, generation: u32) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(generation, &mut Entropy(seed)).unwrap()
}
const ROOM: RoomId = RoomId::from_bytes([90; 32]);
struct Fixture {
    root: RootSigningKey,
    first: DeviceKeyBundle,
    operations: Vec<RootGovernanceEnvelope>,
    historical: DeviceManifest,
    current: DeviceManifest,
}
impl Fixture {
    fn new() -> Self {
        let root=AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap().derive_root_signing_key().unwrap();
        let first = device(5, 1);
        let second = device(6, 1);
        let a = root
            .authorize_device(
                &first,
                IrohEndpointId::from_bytes([1; 32]),
                MailboxInboxId::from_bytes([42; 32]),
                GovernanceRefs::new(vec![]).unwrap(),
                0,
            )
            .unwrap();
        let historical = validate_complete_governance(root.account_id(), std::slice::from_ref(&a))
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let b = root
            .authorize_device(
                &second,
                IrohEndpointId::from_bytes([2; 32]),
                MailboxInboxId::from_bytes([42; 32]),
                GovernanceRefs::new(vec![a.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let revoke = root
            .revoke_device(
                first.device_id(),
                1,
                0,
                None,
                GovernanceRefs::new(vec![b.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        let mut operations = vec![a, b, revoke];
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let current = validate_complete_governance(root.account_id(), &operations)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        Self {
            root,
            first,
            operations,
            historical,
            current,
        }
    }
    fn authority(&self, room: RoomId, historical: bool) -> AcceptedRoomAccountAuthority {
        AcceptedRoomAccountAuthority::new(
            room,
            self.root.account_id(),
            ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &self.current,
                &self.operations,
            )
            .unwrap(),
            self.operations.clone(),
            if historical {
                vec![self.historical.clone()]
            } else {
                vec![]
            },
        )
        .unwrap()
    }
    fn operation(&self, key: &DeviceKeyBundle, manifest: ManifestId) -> SignedRoomScopedOperation {
        let scope = RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id: ROOM,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        };
        let body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope,
            author_account_id: self.root.account_id(),
            author_device_id: key.device_id(),
            author_device_generation: key.generation(),
            author_manifest_id: manifest,
            author_seq: 1,
            previous_operation_id: None,
            causal_parents: BoundedVec::new(vec![]).unwrap(),
            authority: RoomScopedOperationAuthority {
                space_proof: RoomScopeProofReference {
                    scope,
                    generation: RoomScopeGenerationIdBody {
                        version: WireVersion::new(),
                        scope_id: derive_room_scope_id(&scope).unwrap(),
                        frontier_commitment: [7; 32],
                    },
                },
                channel_proof: None,
                authorizing_grant: RoomScopedGrantReference {
                    kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                    operation_id: None,
                },
            },
            created_at_ms: 1000,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(vec![1]).unwrap(),
        };
        key.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap()
    }
}
fn record(op: &SignedRoomScopedOperation) -> RoomScopedSupportOperation {
    RoomScopedSupportOperation {
        version: WireVersion::new(),
        scope: op.unsigned.id_body.scope,
        operation_id: op.unsigned.operation_id,
    }
}

#[test]
fn historical_signature_provenance_survives_revoke_without_current_permission() {
    let f = Fixture::new();
    let authority = f.authority(ROOM, true);
    assert!(
        !authority
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|d| d.device_id == f.first.device_id())
    );
    let historical = f.operation(&f.first, f.historical.manifest_id);
    let proof =
        verify_scoped_support_signature(&record(&historical), &historical, &authority).unwrap();
    assert_eq!(proof.operation(), &historical);
    assert_eq!(proof.account_authority_commitment(), authority.commitment());
    let current = f.operation(&device(6, 1), f.current.manifest_id);
    verify_scoped_support_signature(&record(&current), &current, &authority).unwrap();
}

#[test]
fn missing_historical_support_and_absent_generation_are_distinct() {
    let f = Fixture::new();
    let op = f.operation(&f.first, f.historical.manifest_id);
    let missing = f.authority(ROOM, false);
    assert!(
        matches!(verify_scoped_support_signature(&record(&op),&op,&missing),Err(ScopedSupportSignatureError::MissingManifest{manifest_id}) if manifest_id==f.historical.manifest_id)
    );
    let authority = f.authority(ROOM, true);
    for op in [
        f.operation(&device(5, 2), f.historical.manifest_id),
        f.operation(&f.first, f.current.manifest_id),
    ] {
        assert!(matches!(
            verify_scoped_support_signature(&record(&op), &op, &authority),
            Err(ScopedSupportSignatureError::DeviceNotInManifest)
        ));
    }
}

#[test]
fn record_authority_and_signature_substitutions_fail_closed() {
    let f = Fixture::new();
    let authority = f.authority(ROOM, true);
    let op = f.operation(&f.first, f.historical.manifest_id);
    let mut wrong = record(&op);
    wrong.operation_id = RoomOperationId::from_bytes([9; 32]);
    assert!(matches!(
        verify_scoped_support_signature(&wrong, &op, &authority),
        Err(ScopedSupportSignatureError::RecordMismatch)
    ));
    wrong = record(&op);
    wrong.scope.room_id = RoomId::from_bytes([9; 32]);
    assert!(matches!(
        verify_scoped_support_signature(&wrong, &op, &authority),
        Err(ScopedSupportSignatureError::RecordMismatch)
    ));
    let otherroom = f.authority(RoomId::from_bytes([9; 32]), true);
    assert!(matches!(
        verify_scoped_support_signature(&record(&op), &op, &otherroom),
        Err(ScopedSupportSignatureError::AccountAuthorityMismatch)
    ));
    let mut account = op.clone();
    account.unsigned.id_body.author_account_id = AccountId::from_bytes([9; 32]);
    account.unsigned.operation_id =
        derive_room_scoped_operation_id(&account.unsigned.id_body).unwrap();
    let account = f
        .first
        .sign_room_scoped_operation(account.unsigned)
        .unwrap();
    assert!(matches!(
        verify_scoped_support_signature(&record(&account), &account, &authority),
        Err(ScopedSupportSignatureError::AccountAuthorityMismatch)
    ));
    let mut tampered = op;
    tampered.device_signature = Ed25519Signature::from_bytes([9; 64]);
    assert!(matches!(
        verify_scoped_support_signature(&record(&tampered), &tampered, &authority),
        Err(ScopedSupportSignatureError::InvalidSignature)
    ));
}

#[test]
fn forged_historical_manifest_cannot_enter_accepted_authority() {
    let f = Fixture::new();
    let mut forged = f.historical.clone();
    forged.manifest_id = ManifestId::from_bytes([9; 32]);
    assert!(
        AcceptedRoomAccountAuthority::new(
            ROOM,
            f.root.account_id(),
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&f.current, &f.operations)
                .unwrap(),
            f.operations.clone(),
            vec![forged]
        )
        .is_err()
    );
}
