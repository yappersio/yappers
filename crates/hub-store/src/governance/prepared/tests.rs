use hub_core::{
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{GovernanceOpId, IrohEndpointId},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::GovernanceAuthoritySnapshot;
use std::collections::BTreeSet;

use redb::ReadableDatabase;

use super::*;
use crate::{Store, schema};

const MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    authorize_a: GovernanceEnvelope,
    authorize_b: GovernanceEnvelope,
    wrong_height: GovernanceEnvelope,
    nested_after_wrong_height: GovernanceEnvelope,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let first = device(1);
        let second = device(11);
        let third = device(21);
        let fourth = device(31);

        let authorize_a = authorize(&root, &first, 41, Vec::new(), 0);
        let authorize_b = authorize(
            &root,
            &second,
            42,
            vec![authorize_a.unsigned.governance_op_id],
            1,
        );
        let wrong_height = authorize(
            &root,
            &third,
            43,
            vec![authorize_a.unsigned.governance_op_id],
            2,
        );
        let nested_after_wrong_height = authorize(
            &root,
            &fourth,
            44,
            vec![wrong_height.unsigned.governance_op_id],
            3,
        );
        Self {
            root,
            authorize_a,
            authorize_b,
            wrong_height,
            nested_after_wrong_height,
        }
    }

    fn base(&self) -> Vec<GovernanceEnvelope> {
        vec![self.authorize_a.clone()]
    }

    fn descendant(&self) -> Vec<GovernanceEnvelope> {
        vec![self.authorize_a.clone(), self.authorize_b.clone()]
    }
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [
                [seed; 32],
                [seed.checked_add(1).unwrap(); 32],
                [seed.checked_add(2).unwrap(); 32],
            ],
            index: 0,
        },
    )
    .unwrap()
}

fn authorize(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint: u8,

    parents: Vec<GovernanceOpId>,
    logical_height: u64,
) -> GovernanceEnvelope {
    root.authorize_device(
        device,
        IrohEndpointId::from_bytes([endpoint; 32]),
        GovernanceRefs::new(parents).unwrap(),
        logical_height,
    )
    .unwrap()
}

fn ids(operations: &[GovernanceEnvelope]) -> Vec<GovernanceOpId> {
    let governance = hub_viewbase::validate_complete_governance(
        operations[0].unsigned.id_body.account_id,
        operations,
    )
    .unwrap();
    governance
        .authority_snapshot()
        .unwrap()
        .manifest()
        .id_body
        .governance_heads
        .as_slice()
        .to_vec()
}

fn authority(operations: &[GovernanceEnvelope]) -> GovernanceAuthoritySnapshot {
    hub_viewbase::validate_complete_governance(
        operations[0].unsigned.id_body.account_id,
        operations,
    )
    .unwrap()
    .authority_snapshot()
    .unwrap()
}

fn prepare_full_closure_capability(
    store: &Store,
    operations: &[GovernanceEnvelope],
) -> PreparedFullClosure {
    let read = store.database().begin_read().unwrap();
    prepare_full_closure_in_read(&read, operations, &ids(operations)).unwrap()
}

fn apply_full_closure_with_injected_abort(
    store: &Store,
    prepared: &PreparedFullClosure,
) -> Result<(), GovernanceDeltaApplyError> {
    let write = store.database().begin_write()?;
    apply_prepared_full_closure_in_write(&write, prepared)?;
    Err(GovernanceDeltaApplyError::InjectedWriteFault)
}

fn install(store: &Store, operations: &[GovernanceEnvelope]) {
    let prepared = store
        .governance()
        .prepare_install_closure(operations, &ids(operations))
        .unwrap();
    assert_eq!(
        store.governance().apply_prepared(&prepared).unwrap(),
        GovernanceDeltaApplyOutcome::Applied
    );
}

#[derive(Debug, PartialEq, Eq)]
struct GovernanceBytes {
    frontier: Option<Vec<u8>>,
    operations: Vec<Option<Vec<u8>>>,
    references: Vec<Option<Vec<u8>>>,
}

fn governance_bytes(store: &Store, operations: &[GovernanceEnvelope]) -> GovernanceBytes {
    let account_id = operations[0].unsigned.id_body.account_id;
    let read = store.database().begin_read().unwrap();
    let frontiers = read.open_table(schema::GOVERNANCE_FRONTIER).unwrap();
    let operation_table = read.open_table(schema::GOVERNANCE).unwrap();
    let referenced = read.open_table(schema::GOVERNANCE_REFERENCED).unwrap();
    let references = operations
        .iter()
        .flat_map(|operation| {
            operation
                .unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .copied()
        })
        .collect::<BTreeSet<_>>();
    GovernanceBytes {
        frontier: frontiers
            .get(account_id.as_bytes().as_slice())
            .unwrap()
            .map(|value| value.value().to_vec()),
        operations: operations
            .iter()
            .map(|operation| {
                operation_table
                    .get(
                        super::super::operation_key(
                            account_id,
                            operation.unsigned.governance_op_id,
                        )
                        .as_slice(),
                    )
                    .unwrap()
                    .map(|value| value.value().to_vec())
            })
            .collect(),
        references: references
            .into_iter()
            .map(|operation_id| {
                referenced
                    .get(super::super::operation_key(account_id, operation_id).as_slice())
                    .unwrap()
                    .map(|value| value.value().to_vec())
            })
            .collect(),
    }
}

fn rejected_closure_does_not_mutate_or_damage_reopen(
    closure: &[GovernanceEnvelope],
    expected_frontier: &[GovernanceOpId],
) {
    let temp = tempfile::tempdir().unwrap();
    let account_id = closure[0].unsigned.id_body.account_id;
    {
        let store = Store::open(Some(temp.path())).unwrap();
        let before = governance_bytes(&store, closure);
        assert!(matches!(
            store
                .governance()
                .prepare_install_closure(closure, expected_frontier),
            Err(GovernanceDeltaPrepareError::InvalidClosure)
        ));
        assert_eq!(governance_bytes(&store, closure), before);
    }
    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(
        reopened
            .governance()
            .frontier(account_id)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn empty_account_closure_install_prepares_authority_and_inserts_exact_rows() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let closure = fixture.descendant();
    let prepared = store
        .governance()
        .prepare_install_closure(&closure, &ids(&closure))
        .unwrap();

    assert_eq!(prepared.derived_operation_count(), 2);
    assert_eq!(prepared.operations().len(), 2);
    assert_eq!(prepared.proposed_frontier(), ids(&closure).as_slice());
    assert_eq!(
        prepared.validated_authority().account_id(),
        fixture.root.account_id()
    );
    assert_eq!(
        prepared.validated_manifest().id_body.account_id,
        fixture.root.account_id()
    );
    assert_eq!(
        store.governance().apply_prepared(&prepared).unwrap(),
        GovernanceDeltaApplyOutcome::Applied
    );
    assert_eq!(
        store
            .governance()
            .frontier(fixture.root.account_id())
            .unwrap(),
        ids(&closure)
    );
}

#[test]
fn exact_closure_replay_is_noop_across_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let closure = fixture.descendant();
    {
        let store = Store::open(Some(temp.path())).unwrap();
        install(&store, &closure);
        let exact = store
            .governance()
            .prepare_full_closure(&closure, &ids(&closure))
            .unwrap();
        assert!(exact.operations().is_empty());
        assert_eq!(
            store.governance().apply_prepared(&exact).unwrap(),
            GovernanceDeltaApplyOutcome::AlreadyCurrent
        );
    }
    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .governance()
            .frontier(fixture.root.account_id())
            .unwrap(),
        ids(&closure)
    );
}

#[test]
fn exact_full_closure_capability_is_already_current_with_exact_authority() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let closure = fixture.descendant();
    install(&store, &closure);
    let expected_authority = authority(&closure);
    let prepared = prepare_full_closure_capability(&store, &closure);
    assert_eq!(prepared.authority(), &expected_authority);

    let write = store.database().begin_write().unwrap();
    {
        let applied = apply_prepared_full_closure_in_write(&write, &prepared).unwrap();
        assert!(std::ptr::eq(applied.write(), &write));
        assert_eq!(
            applied.outcome(),
            GovernanceDeltaApplyOutcome::AlreadyCurrent
        );
        assert_eq!(applied.authority(), &expected_authority);
    }
    write.commit().unwrap();
}

#[test]
fn advanced_full_closure_capability_is_applied_with_exact_authority() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let base = fixture.base();
    let descendant = fixture.descendant();
    install(&store, &base);
    let expected_authority = authority(&descendant);
    let prepared = prepare_full_closure_capability(&store, &descendant);

    let write = store.database().begin_write().unwrap();
    {
        let applied = apply_prepared_full_closure_in_write(&write, &prepared).unwrap();
        assert!(std::ptr::eq(applied.write(), &write));
        assert_eq!(applied.outcome(), GovernanceDeltaApplyOutcome::Applied);
        assert_eq!(applied.authority(), &expected_authority);
    }
    write.commit().unwrap();
    assert_eq!(
        store
            .governance()
            .frontier(fixture.root.account_id())
            .unwrap(),
        ids(&descendant)
    );
}

#[test]
fn stale_full_closure_frontier_operation_and_usage_races_have_no_effects() {
    for race in ["frontier", "operation", "usage"] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::new();
        let base = fixture.base();
        let descendant = fixture.descendant();
        install(&store, &base);
        let prepared = prepare_full_closure_capability(&store, &descendant);

        let write = store.database().begin_write().unwrap();
        match race {
            "frontier" => {
                write
                    .open_table(schema::GOVERNANCE_FRONTIER)
                    .unwrap()
                    .insert(fixture.root.account_id().as_bytes().as_slice(), &[9_u8][..])
                    .unwrap();
            }
            "operation" => {
                let guard = prepared
                    .delta
                    .operation_rows
                    .iter()
                    .find(|guard| guard.expected.is_some())
                    .unwrap();
                write
                    .open_table(schema::GOVERNANCE)
                    .unwrap()
                    .insert(guard.key.as_slice(), &[9_u8][..])
                    .unwrap();
            }
            "usage" => {
                let guard = prepared
                    .delta
                    .operation_rows
                    .iter()
                    .find(|guard| guard.expected.is_none())
                    .unwrap();
                write
                    .open_table(schema::GOVERNANCE)
                    .unwrap()
                    .insert(guard.key.as_slice(), guard.proposed.as_deref().unwrap())
                    .unwrap();
            }
            _ => unreachable!(),
        }
        write.commit().unwrap();
        let before = governance_bytes(&store, &descendant);

        let write = store.database().begin_write().unwrap();
        assert!(
            matches!(
                apply_prepared_full_closure_in_write(&write, &prepared),
                Err(GovernanceDeltaApplyError::CasChanged)
            ),
            "{race}"
        );
        drop(write);
        assert_eq!(governance_bytes(&store, &descendant), before, "{race}");
    }
}

#[test]
fn injected_abort_rolls_back_full_closure_capability_writes() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let base = fixture.base();
    let descendant = fixture.descendant();
    let before;
    {
        let store = Store::open(Some(temp.path())).unwrap();
        install(&store, &base);
        let prepared = prepare_full_closure_capability(&store, &descendant);
        before = governance_bytes(&store, &descendant);
        assert!(matches!(
            apply_full_closure_with_injected_abort(&store, &prepared),
            Err(GovernanceDeltaApplyError::InjectedWriteFault)
        ));
    }

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(governance_bytes(&reopened, &descendant), before);
    assert_eq!(
        reopened
            .governance()
            .frontier(fixture.root.account_id())
            .unwrap(),
        ids(&base)
    );
}

#[test]
fn same_frontier_race_has_one_winner_without_partial_insert() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let base = fixture.base();
    install(&store, &base);
    let expected = ids(&base);
    let prepared = store
        .governance()
        .prepare_append(&fixture.authorize_b, &expected)
        .unwrap();
    store
        .governance()
        .append(&fixture.authorize_b, &expected)
        .unwrap();

    assert!(matches!(
        store.governance().apply_prepared(&prepared),
        Err(GovernanceDeltaApplyError::CasChanged)
    ));
    assert_eq!(
        store
            .governance()
            .frontier(fixture.root.account_id())
            .unwrap(),
        ids(&fixture.descendant())
    );
}

#[test]
fn tampered_guard_is_rejected_before_writer_reads() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let closure = fixture.base();
    let mut prepared = store
        .governance()
        .prepare_install_closure(&closure, &ids(&closure))
        .unwrap();
    prepared.derived_operation_count += 1;

    assert!(matches!(
        store.governance().apply_prepared(&prepared),
        Err(GovernanceDeltaApplyError::InvalidPrepared)
    ));
    assert!(
        store
            .governance()
            .frontier(fixture.root.account_id())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn signed_wrong_height_rejection_leaves_all_governance_bytes_unchanged() {
    let fixture = Fixture::new();
    let closure = vec![fixture.authorize_a.clone(), fixture.wrong_height.clone()];
    let expected = ids(&fixture.base());
    rejected_closure_does_not_mutate_or_damage_reopen(&closure, &expected);
}

#[test]
fn nested_rejected_node_leaves_all_governance_bytes_unchanged() {
    let fixture = Fixture::new();
    let closure = vec![
        fixture.authorize_a.clone(),
        fixture.wrong_height.clone(),
        fixture.nested_after_wrong_height.clone(),
    ];
    let expected = ids(&fixture.base());
    rejected_closure_does_not_mutate_or_damage_reopen(&closure, &expected);
}

#[test]
fn operation_guard_race_is_rejected_before_any_prepared_write() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let base = fixture.base();
    install(&store, &base);
    let prepared = store
        .governance()
        .prepare_append(&fixture.authorize_b, &ids(&base))
        .unwrap();
    let write = store.database().begin_write().unwrap();
    let key = super::super::operation_key(
        fixture.root.account_id(),
        fixture.authorize_b.unsigned.governance_op_id,
    );
    write
        .open_table(schema::GOVERNANCE)
        .unwrap()
        .insert(key.as_slice(), &[9_u8][..])
        .unwrap();
    write.commit().unwrap();

    assert!(matches!(
        store.governance().apply_prepared(&prepared),
        Err(GovernanceDeltaApplyError::CasChanged)
    ));
}

#[test]
fn reference_and_frontier_guard_races_leave_the_prepared_operation_absent() {
    for race in ["reference", "frontier"] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::new();
        let base = fixture.base();
        install(&store, &base);
        let prepared = store
            .governance()
            .prepare_append(&fixture.authorize_b, &ids(&base))
            .unwrap();
        let write = store.database().begin_write().unwrap();
        match race {
            "reference" => {
                let key = super::super::operation_key(
                    fixture.root.account_id(),
                    fixture.authorize_a.unsigned.governance_op_id,
                );
                write
                    .open_table(schema::GOVERNANCE_REFERENCED)
                    .unwrap()
                    .insert(key.as_slice(), &[9_u8][..])
                    .unwrap();
            }
            "frontier" => {
                write
                    .open_table(schema::GOVERNANCE_FRONTIER)
                    .unwrap()
                    .insert(fixture.root.account_id().as_bytes().as_slice(), &[9_u8][..])
                    .unwrap();
            }
            _ => unreachable!(),
        }
        write.commit().unwrap();

        assert!(matches!(
            store.governance().apply_prepared(&prepared),
            Err(GovernanceDeltaApplyError::CasChanged)
        ));
        let read = store.database().begin_read().unwrap();
        let key = super::super::operation_key(
            fixture.root.account_id(),
            fixture.authorize_b.unsigned.governance_op_id,
        );
        assert!(
            read.open_table(schema::GOVERNANCE)
                .unwrap()
                .get(key.as_slice())
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn writer_instrumentation_records_only_prepared_point_reads() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let closure = fixture.descendant();
    let prepared = prepare_full_closure_capability(&store, &closure);

    crate::peer_governance::reset_prepared_writer_activity();
    let write = store.database().begin_write().unwrap();
    {
        let applied = apply_prepared_full_closure_in_write(&write, &prepared).unwrap();
        assert_eq!(applied.outcome(), GovernanceDeltaApplyOutcome::Applied);
    }
    let activity = crate::peer_governance::prepared_writer_activity();
    assert_eq!(activity.point_reads, 4);
    assert_eq!(activity.closure_iterations, 0);
    assert_eq!(activity.closure_decodes, 0);
    assert_eq!(activity.trust_reductions, 0);
    write.commit().unwrap();
}

#[test]
fn fixed_fixture_digest_vector_is_stable_and_collection_boundaries_are_sealed() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let closure = fixture.descendant();
    let first = store
        .governance()
        .prepare_install_closure(&closure, &ids(&closure))
        .unwrap();
    let second = store
        .governance()
        .prepare_install_closure(&closure, &ids(&closure))
        .unwrap();
    assert_eq!(first.digest(), second.digest());

    let mut boundary_moved = first.clone();
    boundary_moved
        .reference_rows
        .push(boundary_moved.operation_rows.pop().unwrap());
    assert_ne!(
        super::prepared_digest(&boundary_moved).unwrap(),
        *first.digest()
    );
}

/// Finding #4 (honest break): an admin authorizes D, D activates, and the user removes the
/// pending D before the activation reaches the admin. A device holding the activation and one
/// holding the removal both take the union, in which the activation is void and D removed.
#[test]
fn a_removal_that_did_not_see_the_activation_merges_on_either_side() {
    use hub_core::{
        codec::decode_canonical_body,
        governance::{DeviceActivatedPayload, DeviceAuthorizedPayload},
        pairing_bootstrap::PairingBootstrapHash,
        wire::WireVersion,
    };
    let fixture = Fixture::new();
    let first = fixture.authorize_a.clone();
    let first_id = first.unsigned.governance_op_id;
    let joiner = device(61);
    let legacy = authorize(&fixture.root, &joiner, 45, vec![first_id], 1);
    let payload: DeviceAuthorizedPayload =
        decode_canonical_body(legacy.unsigned.id_body.action_payload.as_slice()).unwrap();
    let pending = fixture
        .root
        .authorize_pending_device_payload(payload, GovernanceRefs::new(vec![first_id]).unwrap(), 1)
        .unwrap();
    let pending_id = pending.unsigned.governance_op_id;
    let activation = joiner
        .signing_key()
        .activate_device(
            DeviceActivatedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: fixture.root.account_id(),
                device_id: joiner.device_id(),
                device_generation: joiner.generation(),
                authorization_op_id: pending_id,
                bootstrap_hash: PairingBootstrapHash::from_bytes([91; 32]),
            },
            GovernanceRefs::new(vec![pending_id]).unwrap(),
            2,
        )
        .unwrap();
    let removal = fixture
        .root
        .revoke_device(
            joiner.device_id(),
            1,
            0,
            None,
            GovernanceRefs::new(vec![pending_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut union = vec![
        first.clone(),
        pending.clone(),
        activation.clone(),
        removal.clone(),
    ];
    union.sort_by_key(|operation| operation.unsigned.governance_op_id);
    for held in [
        vec![first.clone(), pending.clone(), activation.clone()],
        vec![first.clone(), pending.clone(), removal.clone()],
    ] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let mut held = held;
        held.sort_by_key(|operation| operation.unsigned.governance_op_id);
        install(&store, &held);
        let prepared = store
            .governance()
            .prepare_full_closure(&union, &ids(&union))
            .unwrap();
        assert_eq!(
            store.governance().apply_prepared(&prepared).unwrap(),
            GovernanceDeltaApplyOutcome::Applied
        );
        assert_eq!(
            store
                .governance()
                .frontier(fixture.root.account_id())
                .unwrap(),
            ids(&union)
        );
        let complete =
            hub_viewbase::validate_complete_governance(fixture.root.account_id(), &union).unwrap();
        assert_eq!(
            complete.reduction().void_activations,
            vec![activation.unsigned.governance_op_id]
        );
    }
}
