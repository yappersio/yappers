use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::*,
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
    room_operation::RoomOperationKind,
    room_scope::*,
    room_scoped_control::{RoomDeviceRevokedAction, RoomScopedControlAction},
    room_scoped_governance::{GovernanceHeader, GovernanceRecord},
    room_scoped_operation::*,
    room_scoped_support::RoomScopedSupportOperation,
    wire::*,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_room::{
    AcceptedRoomAccountAuthority, ScopedSupportSignatureError, verify_device_loss_provenance,
    verify_scoped_support_signature,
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
/// `control` as a GOVERNANCE operation's body (ADR 0055 plan slice S46m): a
/// governance record with the empty header.
fn governance_body(control: &RoomScopedControlAction) -> Vec<u8> {
    encode_canonical_body(&GovernanceRecord {
        header: GovernanceHeader {
            writes: BoundedVec::new(vec![]).unwrap(),
            reads: BoundedVec::new(vec![]).unwrap(),
            authority: BoundedVec::new(vec![]).unwrap(),
        },
        action: control.clone(),
    })
    .unwrap()
}
struct Fixture {
    root: RootSigningKey,
    first: DeviceKeyBundle,
    operations: Vec<GovernanceEnvelope>,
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
        self.operation_with(key, manifest, vec![1])
    }
    /// `key`'s Space-scope operation under `manifest`, carrying `body`.
    fn operation_with(
        &self,
        key: &DeviceKeyBundle,
        manifest: ManifestId,
        body: Vec<u8>,
    ) -> SignedRoomScopedOperation {
        let scope = RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id: ROOM,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        };
        let body = RoomScopedOperationIdBody {
            ext: Default::default(),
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
            operation_body: BoundedBytes::new(body).unwrap(),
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

/// ADR 0055 plan slice S37g, owner decision 88: a device loss names a
/// manifest of its author's account in which the device is no longer active,
/// a device the account's governance revoked, and is signed under that
/// manifest or a later one. The revoked first device can state no loss --
/// not even of the second, which the older manifest it signs under did not
/// hold yet -- and no device states the loss of one still active.
#[test]
fn device_loss_provenance_binds_a_revoked_device_and_the_manifest_revoking_it() {
    let f = Fixture::new();
    let authority = f.authority(ROOM, true);
    let second = device(6, 1);
    let loss = |key: &DeviceKeyBundle,
                signed_under: ManifestId,
                account: AccountId,
                lost: &DeviceKeyBundle,
                revoking: ManifestId| {
        let action = RoomDeviceRevokedAction {
            version: WireVersion::new(),
            subject_account_id: account,
            device_id: lost.device_id(),
            device_generation: lost.generation(),
            revoking_manifest_id: revoking,
            cutoffs: BoundedVec::new(vec![]).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::device_revoked(&action).unwrap();
        f.operation_with(key, signed_under, governance_body(&control))
    };
    let account = f.root.account_id();
    let (current, historical) = (f.current.manifest_id, f.historical.manifest_id);

    let stated = loss(&second, current, account, &f.first, current);
    verify_scoped_support_signature(&record(&stated), &stated, &authority).unwrap();
    verify_device_loss_provenance(&stated, &authority).unwrap();
    let plain = f.operation(&second, current);
    verify_device_loss_provenance(&plain, &authority).unwrap();

    for unrevoked in [
        loss(&second, current, account, &f.first, historical),
        loss(&f.first, historical, account, &second, historical),
        loss(&second, current, account, &second, current),
    ] {
        assert_eq!(
            verify_device_loss_provenance(&unrevoked, &authority),
            Err(ScopedSupportSignatureError::DeviceLossOfUnrevokedDevice)
        );
    }
    let early = loss(&f.first, historical, account, &f.first, current);
    assert_eq!(
        verify_device_loss_provenance(&early, &authority),
        Err(ScopedSupportSignatureError::DeviceLossBeforeRevocation)
    );
    let unknown = ManifestId::from_bytes([9; 32]);
    let stray = loss(&second, current, account, &f.first, unknown);
    assert_eq!(
        verify_device_loss_provenance(&stray, &authority),
        Err(ScopedSupportSignatureError::MissingManifest {
            manifest_id: unknown,
        })
    );
    let foreign = loss(
        &second,
        current,
        AccountId::from_bytes([9; 32]),
        &f.first,
        current,
    );
    assert_eq!(
        verify_device_loss_provenance(&foreign, &authority),
        Err(ScopedSupportSignatureError::AccountAuthorityMismatch)
    );
}

/// The account's governance forks: one branch pairs a second device and
/// revokes the first, the other pairs a third and a fourth. The third
/// device's manifest is as high a generation as the revoking one but does
/// not include the revocation, so the third device states the first's loss
/// only under a manifest descending from the revoking one.
#[test]
fn device_loss_provenance_needs_a_manifest_descending_from_the_revocation() {
    let f = Fixture::new();
    let third = device(7, 1);
    let fourth = device(8, 1);
    let first_id = f
        .operations
        .iter()
        .find(|operation| operation.unsigned.id_body.parents.as_slice().is_empty())
        .unwrap()
        .unsigned
        .governance_op_id;
    let paired = f
        .root
        .authorize_device(
            &third,
            IrohEndpointId::from_bytes([3; 32]),
            MailboxInboxId::from_bytes([42; 32]),
            GovernanceRefs::new(vec![first_id]).unwrap(),
            1,
        )
        .unwrap();
    let paired_again = f
        .root
        .authorize_device(
            &fourth,
            IrohEndpointId::from_bytes([4; 32]),
            MailboxInboxId::from_bytes([42; 32]),
            GovernanceRefs::new(vec![paired.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let manifest_of = |operations: &[GovernanceEnvelope]| {
        let mut operations = operations.to_vec();
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let manifest = validate_complete_governance(f.root.account_id(), &operations)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        (operations, manifest)
    };
    let branch = f
        .operations
        .iter()
        .find(|operation| operation.unsigned.governance_op_id == first_id)
        .unwrap()
        .clone();
    let (_, concurrent) = manifest_of(&[branch, paired.clone(), paired_again.clone()]);
    let mut merged = f.operations.clone();
    merged.extend([paired, paired_again]);
    let (operations, current) = manifest_of(&merged);
    let authority = AcceptedRoomAccountAuthority::new(
        ROOM,
        f.root.account_id(),
        ManifestAuthorityCommitment::from_manifest_and_envelopes(&current, &operations).unwrap(),
        operations.clone(),
        vec![f.current.clone(), concurrent.clone()],
    )
    .unwrap();
    assert!(concurrent.id_body.generation >= f.current.id_body.generation);

    let loss = |signed_under: ManifestId| {
        let action = RoomDeviceRevokedAction {
            version: WireVersion::new(),
            subject_account_id: f.root.account_id(),
            device_id: f.first.device_id(),
            device_generation: f.first.generation(),
            revoking_manifest_id: f.current.manifest_id,
            cutoffs: BoundedVec::new(vec![]).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::device_revoked(&action).unwrap();
        f.operation_with(&third, signed_under, governance_body(&control))
    };
    assert_eq!(
        verify_device_loss_provenance(&loss(concurrent.manifest_id), &authority),
        Err(ScopedSupportSignatureError::DeviceLossBeforeRevocation)
    );
    verify_device_loss_provenance(&loss(current.manifest_id), &authority).unwrap();
}
