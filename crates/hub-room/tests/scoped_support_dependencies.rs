use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::*,
    limits::ROOM_OPERATION_CAUSAL_PARENTS,
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
    room_operation::RoomOperationKind,
    room_scope::*,
    room_scoped_operation::*,
    room_scoped_support::RoomScopedSupportOperation,
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_room::{
    AcceptedRoomAccountAuthority, ScopedSupportDependencyError, VerifiedScopedSupportSignature,
    required_scoped_support_dependencies, validate_scoped_support_dependency,
    verify_scoped_support_signature,
};
use hub_viewbase::validate_complete_governance;

const ROOM: RoomId = RoomId::from_bytes([90; 32]);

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

fn public_scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: ROOM,
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    }
}

fn admin_scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        kind: RoomScopeKind::ADMIN_CONTROL,
        ..public_scope()
    }
}

struct Fixture {
    root: RootSigningKey,
    first: DeviceKeyBundle,
    first_next_generation: DeviceKeyBundle,
    sibling: DeviceKeyBundle,
    governance: Vec<GovernanceEnvelope>,
    historical: DeviceManifest,
    refreshed: DeviceManifest,
    current: DeviceManifest,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let first = device(5, 1);
        let first_next_generation = device(5, 2);
        assert_eq!(first.device_id(), first_next_generation.device_id());
        let sibling = device(6, 1);
        let authorize_first = root
            .authorize_device(
                &first,
                IrohEndpointId::from_bytes([1; 32]),
                MailboxInboxId::from_bytes([42; 32]),
                GovernanceRefs::new(vec![]).unwrap(),
                0,
            )
            .unwrap();
        let historical =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize_first))
                .unwrap()
                .authority_snapshot()
                .unwrap()
                .manifest()
                .clone();
        let authorize_sibling = root
            .authorize_device(
                &sibling,
                IrohEndpointId::from_bytes([2; 32]),
                MailboxInboxId::from_bytes([42; 32]),
                GovernanceRefs::new(vec![authorize_first.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let refreshed_operations = vec![authorize_first.clone(), authorize_sibling.clone()];
        let refreshed = validate_complete_governance(root.account_id(), &refreshed_operations)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let revoke_first = root
            .revoke_device(
                first.device_id(),
                first.generation(),
                0,
                None,
                GovernanceRefs::new(vec![authorize_sibling.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        let authorize_next_generation = root
            .authorize_device(
                &first_next_generation,
                IrohEndpointId::from_bytes([3; 32]),
                MailboxInboxId::from_bytes([42; 32]),
                GovernanceRefs::new(vec![revoke_first.unsigned.governance_op_id]).unwrap(),
                3,
            )
            .unwrap();
        let mut governance = vec![
            authorize_first,
            authorize_sibling,
            revoke_first,
            authorize_next_generation,
        ];
        governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let current = validate_complete_governance(root.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        Self {
            root,
            first,
            first_next_generation,
            sibling,
            governance,
            historical,
            refreshed,
            current,
        }
    }

    fn authority(&self) -> AcceptedRoomAccountAuthority {
        AcceptedRoomAccountAuthority::new(
            ROOM,
            self.root.account_id(),
            ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &self.current,
                &self.governance,
            )
            .unwrap(),
            self.governance.clone(),
            vec![self.historical.clone(), self.refreshed.clone()],
        )
        .unwrap()
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "explicit signed-operation fixture fields"
    )]
    fn operation(
        &self,
        key: &DeviceKeyBundle,
        manifest_id: ManifestId,
        scope: RoomScopeIdBody,
        author_seq: u64,
        previous_operation_id: Option<RoomOperationId>,
        mut causal_parents: Vec<RoomOperationId>,
        body_byte: u8,
    ) -> SignedRoomScopedOperation {
        causal_parents.sort_unstable();
        causal_parents.dedup();
        let space_scope = public_scope();
        let body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope,
            author_account_id: self.root.account_id(),
            author_device_id: key.device_id(),
            author_device_generation: key.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id,
            causal_parents: BoundedVec::new(causal_parents).unwrap(),
            authority: RoomScopedOperationAuthority {
                space_proof: RoomScopeProofReference {
                    scope: space_scope,
                    generation: RoomScopeGenerationIdBody {
                        version: WireVersion::new(),
                        scope_id: derive_room_scope_id(&space_scope).unwrap(),
                        frontier_commitment: [7; 32],
                    },
                },
                channel_proof: None,
                authorizing_grant: RoomScopedGrantReference {
                    kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                    operation_id: None,
                },
            },
            created_at_ms: 1000 + u64::from(body_byte),
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(vec![body_byte]).unwrap(),
        };
        key.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap()
    }
}

fn verified<'a>(
    operation: &'a SignedRoomScopedOperation,
    authority: &'a AcceptedRoomAccountAuthority,
) -> VerifiedScopedSupportSignature<'a> {
    let record = RoomScopedSupportOperation {
        version: WireVersion::new(),
        scope: operation.unsigned.id_body.scope,
        operation_id: operation.unsigned.operation_id,
    };
    verify_scoped_support_signature(&record, operation, authority).unwrap()
}

#[test]
fn scoped_dependency_list_is_bounded_sorted_and_unique() {
    let fixture = Fixture::new();
    let authority = fixture.authority();
    let first = fixture.operation(
        &fixture.first,
        fixture.historical.manifest_id,
        public_scope(),
        1,
        None,
        vec![],
        1,
    );
    assert!(required_scoped_support_dependencies(&verified(&first, &authority)).is_empty());

    let causal = fixture.operation(
        &fixture.sibling,
        fixture.current.manifest_id,
        public_scope(),
        1,
        None,
        vec![],
        2,
    );
    let child = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        public_scope(),
        2,
        Some(first.unsigned.operation_id),
        vec![first.unsigned.operation_id, causal.unsigned.operation_id],
        3,
    );
    let mut expected = vec![first.unsigned.operation_id, causal.unsigned.operation_id];
    expected.sort_unstable();
    assert_eq!(
        required_scoped_support_dependencies(&verified(&child, &authority)),
        expected
    );

    let causal_ids: Vec<_> = (1..=ROOM_OPERATION_CAUSAL_PARENTS)
        .map(|value| RoomOperationId::from_bytes([value as u8; 32]))
        .collect();
    let previous = RoomOperationId::from_bytes([200; 32]);
    let maximum = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        public_scope(),
        2,
        Some(previous),
        causal_ids.clone(),
        4,
    );
    let mut expected = causal_ids;
    expected.push(previous);
    expected.sort_unstable();
    let dependencies = required_scoped_support_dependencies(&verified(&maximum, &authority));
    assert_eq!(dependencies.len(), ROOM_OPERATION_CAUSAL_PARENTS + 1);
    assert_eq!(dependencies, expected);
}

#[test]
fn scoped_predecessor_allows_manifest_refresh_and_rejects_lane_or_sequence_changes() {
    let fixture = Fixture::new();
    let authority = fixture.authority();
    let parent = fixture.operation(
        &fixture.first,
        fixture.historical.manifest_id,
        public_scope(),
        1,
        None,
        vec![],
        1,
    );
    let refreshed = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        public_scope(),
        2,
        Some(parent.unsigned.operation_id),
        vec![],
        2,
    );
    assert_eq!(
        validate_scoped_support_dependency(
            &verified(&refreshed, &authority),
            &verified(&parent, &authority),
        ),
        Ok(())
    );

    let skipped = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        public_scope(),
        3,
        Some(parent.unsigned.operation_id),
        vec![],
        3,
    );
    let wrong_device = fixture.operation(
        &fixture.sibling,
        fixture.current.manifest_id,
        public_scope(),
        2,
        Some(parent.unsigned.operation_id),
        vec![],
        4,
    );
    let wrong_generation = fixture.operation(
        &fixture.first_next_generation,
        fixture.current.manifest_id,
        public_scope(),
        2,
        Some(parent.unsigned.operation_id),
        vec![],
        5,
    );
    for child in [&skipped, &wrong_device, &wrong_generation] {
        assert_eq!(
            validate_scoped_support_dependency(
                &verified(child, &authority),
                &verified(&parent, &authority),
            ),
            Err(ScopedSupportDependencyError::InvalidPredecessor)
        );
    }

    let maximum = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        public_scope(),
        u64::MAX,
        Some(RoomOperationId::from_bytes([88; 32])),
        vec![],
        6,
    );
    let wraps = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        public_scope(),
        2,
        Some(maximum.unsigned.operation_id),
        vec![],
        7,
    );
    assert_eq!(
        validate_scoped_support_dependency(
            &verified(&wraps, &authority),
            &verified(&maximum, &authority),
        ),
        Err(ScopedSupportDependencyError::InvalidPredecessor)
    );
}

#[test]
fn scoped_dependencies_require_direct_requests_and_exact_scope() {
    let fixture = Fixture::new();
    let authority = fixture.authority();
    let public_parent = fixture.operation(
        &fixture.first,
        fixture.historical.manifest_id,
        public_scope(),
        1,
        None,
        vec![],
        1,
    );
    let cross_scope_predecessor = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        admin_scope(),
        2,
        Some(public_parent.unsigned.operation_id),
        vec![],
        2,
    );
    assert_eq!(
        validate_scoped_support_dependency(
            &verified(&cross_scope_predecessor, &authority),
            &verified(&public_parent, &authority),
        ),
        Err(ScopedSupportDependencyError::ScopeMismatch)
    );

    let admin_parent = fixture.operation(
        &fixture.first,
        fixture.historical.manifest_id,
        admin_scope(),
        1,
        None,
        vec![],
        3,
    );
    let cross_scope_causal = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        admin_scope(),
        2,
        Some(admin_parent.unsigned.operation_id),
        vec![public_parent.unsigned.operation_id],
        4,
    );
    assert_eq!(
        validate_scoped_support_dependency(
            &verified(&cross_scope_causal, &authority),
            &verified(&public_parent, &authority),
        ),
        Err(ScopedSupportDependencyError::ScopeMismatch)
    );

    let unrelated = fixture.operation(
        &fixture.sibling,
        fixture.current.manifest_id,
        public_scope(),
        1,
        None,
        vec![],
        5,
    );
    assert_eq!(
        validate_scoped_support_dependency(
            &verified(&cross_scope_predecessor, &authority),
            &verified(&unrelated, &authority),
        ),
        Err(ScopedSupportDependencyError::UnexpectedDependency)
    );
}

#[test]
fn scoped_causal_edges_allow_siblings_but_require_earlier_same_lane_sequence() {
    let fixture = Fixture::new();
    let authority = fixture.authority();
    let first = fixture.operation(
        &fixture.first,
        fixture.historical.manifest_id,
        public_scope(),
        1,
        None,
        vec![],
        1,
    );
    let sibling = fixture.operation(
        &fixture.sibling,
        fixture.current.manifest_id,
        public_scope(),
        1,
        None,
        vec![],
        2,
    );
    let child = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        public_scope(),
        2,
        Some(first.unsigned.operation_id),
        vec![sibling.unsigned.operation_id],
        3,
    );
    assert_eq!(
        validate_scoped_support_dependency(
            &verified(&child, &authority),
            &verified(&sibling, &authority),
        ),
        Ok(())
    );

    let equal = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        public_scope(),
        2,
        Some(first.unsigned.operation_id),
        vec![],
        4,
    );
    let future = fixture.operation(
        &fixture.first,
        fixture.refreshed.manifest_id,
        public_scope(),
        3,
        Some(equal.unsigned.operation_id),
        vec![],
        5,
    );
    for causal_parent in [&equal, &future] {
        let invalid_child = fixture.operation(
            &fixture.first,
            fixture.refreshed.manifest_id,
            public_scope(),
            2,
            Some(first.unsigned.operation_id),
            vec![causal_parent.unsigned.operation_id],
            6,
        );
        assert_eq!(
            validate_scoped_support_dependency(
                &verified(&invalid_child, &authority),
                &verified(causal_parent, &authority),
            ),
            Err(ScopedSupportDependencyError::InvalidCausalSequence)
        );
    }
}
