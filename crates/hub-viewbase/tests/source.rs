mod governance {
    pub use hub_viewbase::{CompleteGovernance, DeviceGenerationState, GovernanceReduction};
}

mod manifest_catalog {
    pub use hub_viewbase::ManifestCatalog;
}

#[allow(dead_code)]
#[path = "../src/source.rs"]
mod source;

use std::collections::BTreeMap;

use governance::DeviceGenerationState;
use hub_core::{
    codec::encode_canonical_body,
    governance::{
        DomainOperationPayload, GovernanceRefs, OperationIdBody, SignedOp, SignedOpUnsigned,
        derive_operation_id,
    },
    ids::{
        AccountId, DocumentId, GovernanceOpId, IrohEndpointId, ManifestId, OperationId, ScopeId,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    wire::{DeviceOperationKind, Ed25519Signature, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{
    CompleteGovernance, FreezeConstraint, ManifestCatalog, SourceReduceError,
    reduce_source_generation as reduce_trusted_source, validate_complete_governance,
};
use source::{
    ManifestLookup, SourceBufferReason, SourceLimits,
    SourceReduceError as InternalSourceReduceError, SourceReduction, SourceRejectionReason,
    enforce_input_limits_with_limits, reduce_source_generation_with_lookup_and_limits,
};

#[test]
fn exact_replay_is_deduped_and_gap_is_buffered() {
    let fixture = Fixture::new();
    let first = fixture.operation(1, None, 10);
    let missing = OperationId::from_bytes([91; 32]);
    let third = fixture.operation(3, Some(missing), 12);
    let result = fixture.reduce(&[third.clone(), first.clone(), first.clone()], no_freeze());

    assert_eq!(result.governance_manifest_id(), None);
    assert_eq!(accepted_ids(&result), vec![id(&first)]);
    assert_eq!(result.buffered().len(), 1);
    assert_eq!(
        result.buffered()[0].reason,
        SourceBufferReason::MissingPredecessor {
            predecessor: missing
        }
    );
}

#[test]
fn unfrozen_fork_rejects_divergence_and_descendants() {
    let fixture = Fixture::new();
    let first = fixture.operation(1, None, 10);
    let left = fixture.operation(2, Some(id(&first)), 11);
    let right = fixture.operation(2, Some(id(&first)), 12);
    let descendant = fixture.operation(3, Some(id(&left)), 13);
    let result = fixture.reduce(&[descendant, right, first.clone(), left], no_freeze());

    assert_eq!(accepted_ids(&result), vec![id(&first)]);
    assert_eq!(result.rejected().len(), 3);
    assert!(
        result
            .rejected()
            .iter()
            .all(|item| { item.reason == SourceRejectionReason::Fork { divergence_seq: 2 } })
    );
}

#[test]
fn revoke_rejects_unseen_device_branch() {
    let fixture = Fixture::new();
    let first = fixture.operation(1, None, 10);
    let selected = fixture.operation(2, Some(id(&first)), 11);
    let sibling = fixture.operation(2, Some(id(&first)), 12);
    let future = fixture.operation(3, Some(id(&selected)), 13);
    let state = frozen(2, Some(id(&selected)));
    let result = fixture.reduce(
        &[future, sibling.clone(), selected.clone(), first.clone()],
        state,
    );

    assert_eq!(accepted_ids(&result), vec![id(&first), id(&selected)]);
    assert_eq!(result.rejected().len(), 2);
    assert!(
        result
            .rejected()
            .iter()
            .all(|item| { item.reason == SourceRejectionReason::FreezeExcluded })
    );
    assert!(rejected_ids(&result).contains(&id(&sibling)));
}

#[test]
fn missing_frozen_head_buffers_generation() {
    let fixture = Fixture::new();
    let first = fixture.operation(1, None, 10);
    let frozen_head = OperationId::from_bytes([77; 32]);
    let result = fixture.reduce(&[first], frozen(2, Some(frozen_head)));

    assert!(result.accepted().is_empty());
    assert_eq!(result.buffered().len(), 1);
    assert_eq!(
        result.buffered()[0].reason,
        SourceBufferReason::MissingFrozenHead { frozen_head }
    );
}

#[test]
fn invalid_frozen_head_rejects_generation() {
    let fixture = Fixture::new();
    let first = fixture.operation(1, None, 10);
    let mut second = fixture.operation(2, Some(id(&first)), 11);
    let frozen_head = id(&second);
    let mut signature = second.device_signature.into_bytes();
    signature[0] ^= 1;
    second.device_signature = Ed25519Signature::from_bytes(signature);
    let result = fixture.reduce(&[first.clone(), second], frozen(2, Some(frozen_head)));

    assert!(result.accepted().is_empty());
    assert!(result.buffered().is_empty());
    assert_eq!(result.rejected().len(), 2);
    assert!(result.rejected().iter().any(|item| {
        item.operation_id == id(&first)
            && item.reason == SourceRejectionReason::InvalidFrozenHead { frozen_head }
    }));
    assert!(result.rejected().iter().any(|item| {
        item.operation_id == frozen_head && item.reason == SourceRejectionReason::InvalidSignature
    }));
}

#[test]
fn invalid_freeze_outranks_an_earlier_missing_freeze() {
    let fixture = Fixture::new();
    let first = fixture.operation(1, None, 10);
    let mut invalid = fixture.operation(2, Some(id(&first)), 11);
    let invalid_head = id(&invalid);
    let mut signature = invalid.device_signature.into_bytes();
    signature[0] ^= 1;
    invalid.device_signature = Ed25519Signature::from_bytes(signature);
    let mut state = frozen(3, Some(OperationId::from_bytes([77; 32])));
    state.freezes.push(FreezeConstraint {
        governance_op_id: GovernanceOpId::from_bytes([2; 32]),
        frozen_seq: 2,
        frozen_head: Some(invalid_head),
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
        revoked_at_ms: 1,
    });
    let result = fixture.reduce(&[first.clone(), invalid], state);

    assert!(result.buffered().is_empty());
    assert!(result.rejected().iter().any(|item| {
        item.operation_id == id(&first)
            && item.reason
                == SourceRejectionReason::InvalidFrozenHead {
                    frozen_head: invalid_head,
                }
    }));
    assert!(result.rejected().iter().any(|item| {
        item.operation_id == invalid_head && item.reason == SourceRejectionReason::InvalidSignature
    }));
}

#[test]
fn divergent_freezes_preserve_only_common_verified_prefix() {
    let fixture = Fixture::new();
    let first = fixture.operation(1, None, 10);
    let left = fixture.operation(2, Some(id(&first)), 11);
    let right = fixture.operation(2, Some(id(&first)), 12);
    let mut state = frozen(2, Some(id(&left)));
    state.freezes.push(FreezeConstraint {
        governance_op_id: GovernanceOpId::from_bytes([2; 32]),
        frozen_seq: 2,
        frozen_head: Some(id(&right)),
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
        revoked_at_ms: 1,
    });
    let result = fixture.reduce(&[right, left, first.clone()], state);

    assert_eq!(accepted_ids(&result), vec![id(&first)]);
    assert_eq!(result.rejected().len(), 2);
}

#[test]
fn zero_freeze_accepts_no_source_operations() {
    let fixture = Fixture::new();
    let first = fixture.operation(1, None, 10);
    let result = fixture.reduce(&[first], frozen(0, None));

    assert!(result.accepted().is_empty());
    assert_eq!(result.rejected().len(), 1);
    assert_eq!(
        result.rejected()[0].reason,
        SourceRejectionReason::FreezeExcluded
    );
}

#[test]
fn permutations_converge_with_replay_gap_and_fork() {
    let fixture = Fixture::new();
    let first = fixture.operation(1, None, 10);
    let left = fixture.operation(2, Some(id(&first)), 11);
    let right = fixture.operation(2, Some(id(&first)), 12);
    let inputs = [first.clone(), left, right, first];
    let mut expected = None;

    for order in permutations4() {
        let operations: Vec<_> = order
            .into_iter()
            .map(|index| inputs[index].clone())
            .collect();
        let result = fixture.reduce(&operations, no_freeze());
        if let Some(expected) = &expected {
            assert_eq!(&result, expected);
        } else {
            expected = Some(result);
        }
    }
}

#[test]
fn source_input_count_and_canonical_bytes_accept_boundary_and_reject_plus_one() {
    let fixture = Fixture::new();
    let operation = fixture.operation(1, None, 10);
    let encoded_bytes = encode_canonical_body(&operation).unwrap().len();

    assert_eq!(
        enforce_input_limits_with_limits(std::slice::from_ref(&operation), 1, encoded_bytes,),
        Ok(())
    );
    assert_eq!(
        enforce_input_limits_with_limits(&[operation.clone(), operation.clone()], 1, usize::MAX),
        Err(InternalSourceReduceError::InputLimit {
            actual: 2,
            limit: 1,
        })
    );
    assert_eq!(
        enforce_input_limits_with_limits(&[operation], 1, encoded_bytes - 1),
        Err(InternalSourceReduceError::InputBytesLimit {
            actual: encoded_bytes,
            limit: encoded_bytes - 1,
        })
    );
}

#[test]
fn source_full_reducer_enforces_injected_input_and_traversal_limits() {
    let fixture = Fixture::new();
    let first = fixture.operation(1, None, 10);
    let second = fixture.operation(2, Some(id(&first)), 11);
    let state = frozen(2, Some(id(&second)));
    let encoded_bytes = encode_canonical_body(&first).unwrap().len()
        + encode_canonical_body(&second).unwrap().len();
    let exact = SourceLimits {
        max_operations: 2,
        max_canonical_bytes: encoded_bytes,
        max_traversal_steps: 2,
    };

    let accepted =
        fixture.reduce_with_limits(&[second.clone(), first.clone()], state.clone(), exact);
    assert_eq!(accepted.unwrap().accepted().len(), 2);

    let count_error = fixture.reduce_with_limits(
        &[first.clone(), second.clone()],
        state.clone(),
        SourceLimits {
            max_operations: 1,
            ..exact
        },
    );
    assert_eq!(
        count_error,
        Err(InternalSourceReduceError::InputLimit {
            actual: 2,
            limit: 1,
        })
    );

    let byte_error = fixture.reduce_with_limits(
        &[first.clone(), second.clone()],
        state.clone(),
        SourceLimits {
            max_canonical_bytes: encoded_bytes - 1,
            ..exact
        },
    );
    assert_eq!(
        byte_error,
        Err(InternalSourceReduceError::InputBytesLimit {
            actual: encoded_bytes,
            limit: encoded_bytes - 1,
        })
    );

    let traversal_error = fixture.reduce_with_limits(
        &[second, first],
        state,
        SourceLimits {
            max_traversal_steps: 1,
            ..exact
        },
    );
    assert_eq!(
        traversal_error,
        Err(InternalSourceReduceError::TraversalWorkLimit { limit: 1 })
    );
}

#[test]
fn public_source_api_requires_trusted_catalog_and_matching_governance() {
    let fixture = TrustedFixture::new();
    let operation = fixture.operation(1, None, 10);
    let accepted = reduce_trusted_source(
        fixture.root.account_id(),
        fixture.device.device_id(),
        1,
        &fixture.governance,
        std::slice::from_ref(&operation),
        &fixture.catalog,
    )
    .unwrap();
    assert_eq!(
        accepted.governance_manifest_id(),
        Some(fixture.manifest.manifest_id)
    );
    assert_eq!(accepted.accepted().len(), 1);
    assert_eq!(
        accepted.accepted()[0].operation().unsigned.operation_id,
        id(&operation)
    );

    assert_eq!(
        reduce_trusted_source(
            AccountId::from_bytes([99; 32]),
            fixture.device.device_id(),
            1,
            &fixture.governance,
            std::slice::from_ref(&operation),
            &fixture.catalog,
        ),
        Err(SourceReduceError::GovernanceAccountMismatch)
    );
    assert_eq!(
        reduce_trusted_source(
            fixture.root.account_id(),
            fixture.device.device_id(),
            2,
            &fixture.governance,
            &[operation],
            &fixture.catalog,
        ),
        Err(SourceReduceError::UnknownDeviceGeneration)
    );
}

#[test]
fn public_source_api_rejects_manifest_from_an_unaccepted_governance_branch() {
    let fixture = TrustedFixture::new();
    let mut peer_entropy = ScriptEntropy {
        values: [[4; 32], [5; 32], [6; 32]],
        index: 0,
    };
    let peer = DeviceKeyBundle::generate(1, &mut peer_entropy).unwrap();
    let alternate = fixture
        .root
        .authorize_device(
            &peer,
            IrohEndpointId::from_bytes([18; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let alternate_operations = [fixture.authorize.clone(), alternate];
    let alternate_governance =
        validate_complete_governance(fixture.root.account_id(), &alternate_operations).unwrap();
    let alternate_manifest = alternate_governance.reduction().manifest.clone().unwrap();
    let mut catalog = fixture.catalog.clone();
    catalog
        .validate_and_insert(&alternate_manifest, &alternate_operations)
        .unwrap();
    let operation = fixture.operation_with_manifest(alternate_manifest.manifest_id, 1, None, 10);

    let result = reduce_trusted_source(
        fixture.root.account_id(),
        fixture.device.device_id(),
        1,
        &fixture.governance,
        &[operation],
        &catalog,
    )
    .unwrap();

    assert!(result.accepted().is_empty());
    assert_eq!(result.rejected().len(), 1);
    assert_eq!(
        result.rejected()[0].reason,
        hub_viewbase::SourceRejectionReason::ManifestOutsideGovernance
    );
}

#[test]
fn public_source_api_applies_root_signed_freeze_boundary() {
    let fixture = TrustedFixture::new();
    let first = fixture.operation(1, None, 10);
    let selected = fixture.operation(2, Some(id(&first)), 11);
    let sibling = fixture.operation(2, Some(id(&first)), 12);
    let future = fixture.operation(3, Some(id(&selected)), 13);
    let governance = fixture.governance_with_freezes(&[(2, Some(id(&selected)))]);
    let result = reduce_trusted_source(
        fixture.root.account_id(),
        fixture.device.device_id(),
        1,
        &governance,
        &[future, sibling.clone(), selected.clone(), first.clone()],
        &fixture.catalog,
    )
    .unwrap();
    let current_manifest_id = governance
        .reduction()
        .manifest
        .as_ref()
        .unwrap()
        .manifest_id;

    assert_eq!(result.governance_manifest_id(), Some(current_manifest_id));
    assert_ne!(current_manifest_id, fixture.manifest.manifest_id);
    assert_eq!(result.accepted().len(), 2);
    assert_eq!(
        result.accepted()[0].operation().unsigned.operation_id,
        id(&first)
    );
    assert_eq!(
        result.accepted()[1].operation().unsigned.operation_id,
        id(&selected)
    );
    assert!(result.rejected().iter().any(|item| {
        item.operation_id == id(&sibling)
            && item.reason == hub_viewbase::SourceRejectionReason::FreezeExcluded
    }));
}

#[test]
fn public_source_api_rejects_wrong_account_and_invalid_signature() {
    let fixture = TrustedFixture::new();
    let mut wrong_body = fixture.operation(1, None, 11).unsigned.id_body;
    wrong_body.account_id = AccountId::from_bytes([99; 32]);
    let wrong_account = fixture
        .device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&wrong_body).unwrap(),
            id_body: wrong_body,
        })
        .unwrap();
    let mut invalid_signature = fixture.operation(1, None, 10);
    let mut signature = invalid_signature.device_signature.into_bytes();
    signature[0] ^= 1;
    invalid_signature.device_signature = Ed25519Signature::from_bytes(signature);

    let result = reduce_trusted_source(
        fixture.root.account_id(),
        fixture.device.device_id(),
        1,
        &fixture.governance,
        &[invalid_signature, wrong_account],
        &fixture.catalog,
    )
    .unwrap();
    assert!(
        result
            .rejected()
            .iter()
            .any(|item| { item.reason == hub_viewbase::SourceRejectionReason::WrongAccount })
    );
    assert!(
        result
            .rejected()
            .iter()
            .any(|item| { item.reason == hub_viewbase::SourceRejectionReason::InvalidSignature })
    );
}

/// Blocker 2, option C: a source operation naming a manifest below the base checkpoint gets the
/// same verdict on a checkpoint-only holder (no such manifest) and on a full-history holder
/// (which still holds it): both check the author against the checkpoint's generation table.
#[test]
fn a_checkpoint_only_and_a_full_history_holder_agree_on_an_old_source_operation() {
    let fixture = TrustedFixture::new();
    let first = fixture.operation(1, None, 10);
    let second = fixture.operation(2, Some(id(&first)), 11);
    let mut forged = fixture.operation(3, Some(id(&second)), 12);
    forged.device_signature = Ed25519Signature::from_bytes([3; 64]);
    let operations = [first.clone(), second.clone(), forged.clone()];
    let account = fixture.root.account_id();
    let device = fixture.device.device_id();
    let before = reduce_trusted_source(
        account,
        device,
        1,
        &fixture.governance,
        &operations,
        &fixture.catalog,
    )
    .unwrap();

    let parts =
        hub_viewbase::sign_governance_checkpoint(&fixture.root, &fixture.governance).unwrap();
    let mut full_history = vec![fixture.authorize.clone()];
    full_history.extend(parts.iter().cloned());
    let full = validate_complete_governance(account, &full_history).unwrap();
    let pruned = validate_complete_governance(account, &parts).unwrap();
    let on_full =
        reduce_trusted_source(account, device, 1, &full, &operations, &fixture.catalog).unwrap();
    let checkpoint_only = reduce_trusted_source(
        account,
        device,
        1,
        &pruned,
        &operations,
        &ManifestCatalog::new(),
    )
    .unwrap();
    assert_eq!(public_accepted(&before), vec![id(&first), id(&second)]);
    assert_eq!(public_accepted(&on_full), public_accepted(&before));
    assert_eq!(public_accepted(&checkpoint_only), public_accepted(&on_full));
    assert_eq!(public_rejected(&checkpoint_only), vec![id(&forged)]);
    assert_eq!(public_rejected(&on_full), public_rejected(&checkpoint_only));
}

fn public_accepted(result: &hub_viewbase::SourceReduction) -> Vec<OperationId> {
    result
        .accepted()
        .iter()
        .map(|item| item.operation().unsigned.operation_id)
        .collect()
}

fn public_rejected(result: &hub_viewbase::SourceReduction) -> Vec<OperationId> {
    result
        .rejected()
        .iter()
        .map(|item| item.operation_id)
        .collect()
}

fn accepted_ids(result: &SourceReduction) -> Vec<OperationId> {
    result
        .accepted()
        .iter()
        .map(|item| item.operation().unsigned.operation_id)
        .collect()
}

fn rejected_ids(result: &SourceReduction) -> Vec<OperationId> {
    result
        .rejected()
        .iter()
        .map(|item| item.operation_id)
        .collect()
}

fn id(operation: &SignedOp) -> OperationId {
    operation.unsigned.operation_id
}

fn no_freeze() -> DeviceGenerationState {
    state(Vec::new())
}

fn frozen(frozen_seq: u64, frozen_head: Option<OperationId>) -> DeviceGenerationState {
    state(vec![FreezeConstraint {
        governance_op_id: GovernanceOpId::from_bytes([1; 32]),
        frozen_seq,
        frozen_head,
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
        revoked_at_ms: 1,
    }])
}

fn state(freezes: Vec<FreezeConstraint>) -> DeviceGenerationState {
    DeviceGenerationState {
        activation_id: None,
        pending: false,
        device_generation: 1,
        authorization_ids: Vec::new(),
        selected_authorization_id: None,
        authorization: None,
        requires_activation: false,
        conflicting_authorizations: false,
        conflict_resolved: true,
        freezes,
        restatements: Vec::new(),
        active: false,
    }
}

struct Fixture {
    account_id: AccountId,
    device: DeviceKeyBundle,
    manifest: DeviceManifest,
    manifests: BTreeMap<ManifestId, DeviceManifest>,
}

impl Fixture {
    fn new() -> Self {
        let account_id = AccountId::from_bytes([7; 32]);
        let device = DeviceKeyBundle::generate(1, &mut ScriptEntropy::new()).unwrap();
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([8; 32]),
            }])
            .unwrap(),
        };
        let manifest = DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        };
        let manifests = BTreeMap::from([(manifest.manifest_id, manifest.clone())]);
        Self {
            account_id,
            device,
            manifest,
            manifests,
        }
    }

    fn operation(
        &self,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        marker: u8,
    ) -> SignedOp {
        self.operation_with_manifest(
            self.manifest.manifest_id,
            source_seq,
            previous_operation_id,
            marker,
        )
    }

    fn operation_with_manifest(
        &self,
        manifest_id: ManifestId,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        marker: u8,
    ) -> SignedOp {
        let id_body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account_id,
            scope_id: ScopeId::from_bytes([20; 32]),
            document_id: DocumentId::from_bytes([21; 32]),
            author_device_id: self.device.device_id(),
            author_device_generation: self.device.generation(),
            author_manifest_id: manifest_id,
            source_seq,
            previous_operation_id,
            created_at_ms: u64::from(marker),
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(vec![marker]).unwrap(),
        };
        let unsigned = SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        };
        self.device.sign_operation(unsigned).unwrap()
    }

    fn reduce(&self, operations: &[SignedOp], state: DeviceGenerationState) -> SourceReduction {
        self.reduce_with_limits(operations, state, SourceLimits::PRODUCTION)
            .unwrap()
    }

    fn reduce_with_limits(
        &self,
        operations: &[SignedOp],
        state: DeviceGenerationState,
        limits: SourceLimits,
    ) -> Result<SourceReduction, InternalSourceReduceError> {
        reduce_source_generation_with_lookup_and_limits(
            self.account_id,
            self.device.device_id(),
            &state,
            operations,
            self,
            None,
            limits,
        )
    }
}

impl ManifestLookup for Fixture {
    fn manifest(&self, manifest_id: ManifestId) -> Option<&DeviceManifest> {
        self.manifests.get(&manifest_id)
    }
}

struct TrustedFixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    manifest: DeviceManifest,
    authorize: hub_core::governance::GovernanceEnvelope,
    governance: CompleteGovernance,
    catalog: ManifestCatalog,
}

impl TrustedFixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut ScriptEntropy::new()).unwrap();
        let authorize = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([8; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))
                .unwrap();
        let manifest = governance.reduction().manifest.clone().unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, std::slice::from_ref(&authorize))
            .unwrap();
        Self {
            root,
            device,
            manifest,
            authorize,
            governance,
            catalog,
        }
    }

    fn governance_with_freezes(
        &self,
        freezes: &[(u64, Option<OperationId>)],
    ) -> CompleteGovernance {
        let mut peer_entropy = ScriptEntropy {
            values: [[4; 32], [5; 32], [6; 32]],
            index: 0,
        };
        let peer = DeviceKeyBundle::generate(1, &mut peer_entropy).unwrap();
        let authorize_peer = self
            .root
            .authorize_device(
                &peer,
                IrohEndpointId::from_bytes([18; 32]),
                GovernanceRefs::new(vec![self.authorize.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let mut operations = vec![self.authorize.clone(), authorize_peer.clone()];
        for (frozen_seq, frozen_head) in freezes {
            operations.push(
                self.root
                    .revoke_device(
                        self.device.device_id(),
                        1,
                        *frozen_seq,
                        *frozen_head,
                        GovernanceRefs::new(vec![authorize_peer.unsigned.governance_op_id])
                            .unwrap(),
                        2,
                    )
                    .unwrap(),
            );
        }
        validate_complete_governance(self.root.account_id(), &operations).unwrap()
    }

    fn operation(
        &self,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        marker: u8,
    ) -> SignedOp {
        self.operation_with_manifest(
            self.manifest.manifest_id,
            source_seq,
            previous_operation_id,
            marker,
        )
    }

    fn operation_with_manifest(
        &self,
        manifest_id: ManifestId,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        marker: u8,
    ) -> SignedOp {
        let id_body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.root.account_id(),
            scope_id: ScopeId::from_bytes([20; 32]),
            document_id: DocumentId::from_bytes([21; 32]),
            author_device_id: self.device.device_id(),
            author_device_generation: 1,
            author_manifest_id: manifest_id,
            source_seq,
            previous_operation_id,
            created_at_ms: u64::from(marker),
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(vec![marker]).unwrap(),
        };
        self.device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }
}

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl ScriptEntropy {
    fn new() -> Self {
        Self {
            values: [[1; 32], [2; 32], [3; 32]],
            index: 0,
        }
    }
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}

fn permutations4() -> [[usize; 4]; 24] {
    let mut output = [[0; 4]; 24];
    let mut index = 0;
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                for d in 0..4 {
                    if a != b && a != c && a != d && b != c && b != d && c != d {
                        output[index] = [a, b, c, d];
                        index += 1;
                    }
                }
            }
        }
    }
    output
}
