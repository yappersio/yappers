use hub_core::{
    account_view::{
        AccountDocumentFrontiers, AccountEvidenceFrontier, AccountGovernanceHeads,
        AccountPeerGovernanceFrontiers, AccountViewCheckpoint, AccountViewIdBody,
        AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads, derive_account_view_id,
    },
    bounded::BoundedVec,
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, IrohEndpointId},
    manifest::{ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id},
    relationship_store::RelationshipQuarantineFrontier,
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{ValidatedGovernanceClosure, validate_complete_governance};
use redb::ReadableDatabase;

use super::*;
use crate::Store;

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
    authorize_c: GovernanceEnvelope,
    authorize_d: GovernanceEnvelope,
    revoke_a: GovernanceEnvelope,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device_a = device(1);
        let device_b = device(11);
        let device_c = device(21);
        let device_d = device(31);

        let authorize_a = authorize(&root, &device_a, 51, Vec::new(), 0);
        let authorize_b = authorize(
            &root,
            &device_b,
            52,
            vec![authorize_a.unsigned.governance_op_id],
            1,
        );
        let authorize_c = authorize(
            &root,
            &device_c,
            53,
            vec![authorize_a.unsigned.governance_op_id],
            1,
        );
        let authorize_d = authorize(
            &root,
            &device_d,
            54,
            vec![authorize_b.unsigned.governance_op_id],
            2,
        );
        let revoke_a = root
            .revoke_device(
                device_a.device_id(),
                device_a.generation(),
                0,
                None,
                GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        Self {
            root,
            authorize_a,
            authorize_b,
            authorize_c,
            authorize_d,
            revoke_a,
        }
    }

    fn peer_account(&self) -> AccountId {
        self.root.account_id()
    }

    fn base(&self) -> Vec<GovernanceEnvelope> {
        sorted(vec![self.authorize_a.clone()])
    }

    fn descendant(&self) -> Vec<GovernanceEnvelope> {
        sorted(vec![self.authorize_a.clone(), self.authorize_b.clone()])
    }

    fn newer_descendant(&self) -> Vec<GovernanceEnvelope> {
        sorted(vec![
            self.authorize_a.clone(),
            self.authorize_b.clone(),
            self.authorize_d.clone(),
        ])
    }

    fn long_chain(&self, length: usize) -> Vec<GovernanceEnvelope> {
        let mut operations = Vec::with_capacity(length);
        let mut parent = None;
        let mut active = None;
        for index in 0..length {
            let parents = GovernanceRefs::new(parent.into_iter().collect()).unwrap();
            let operation = if index % 2 == 0 {
                let device = device(u16::try_from(index + 100).unwrap());
                let operation = self
                    .root
                    .authorize_device(
                        &device,
                        IrohEndpointId::from_bytes(device.device_id().into_bytes()),
                        parents,
                        u64::try_from(index).unwrap(),
                    )
                    .unwrap();
                active = Some(device);
                operation
            } else {
                let device = active.take().unwrap();
                self.root
                    .revoke_device(
                        device.device_id(),
                        device.generation(),
                        0,
                        None,
                        parents,
                        u64::try_from(index).unwrap(),
                    )
                    .unwrap()
            };
            parent = Some(operation.unsigned.governance_op_id);
            operations.push(operation);
        }
        sorted(operations)
    }
}

fn device(seed: u16) -> DeviceKeyBundle {
    let mut first = [0_u8; 32];
    first[..2].copy_from_slice(&seed.to_be_bytes());
    let mut second = first;
    second[2] = 1;
    let mut third = first;
    third[2] = 2;
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [first, second, third],
            index: 0,
        },
    )
    .unwrap()
}

fn authorize(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint: u8,

    parents: Vec<hub_core::ids::GovernanceOpId>,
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

fn sorted(mut operations: Vec<GovernanceEnvelope>) -> Vec<GovernanceEnvelope> {
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    operations
}

fn manifest(operations: &[GovernanceEnvelope]) -> DeviceManifest {
    validate_complete_governance(operations[0].unsigned.id_body.account_id, operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone()
}

fn prepare(
    store: &Store,
    local_account: AccountId,
    peer_account: AccountId,
    _current: Option<&[GovernanceEnvelope]>,
    proposed: &[GovernanceEnvelope],
) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
    let proposed = ValidatedGovernanceClosure::validate(peer_account, proposed.to_vec())
        .map_err(|_| PeerGovernanceDeltaPrepareError::InvalidEvidence)?;
    store
        .peer_governance()
        .prepare_merge_validated(local_account, peer_account, &proposed)
}

fn evidence_bytes(
    store: &Store,
    local: AccountId,
    peer: AccountId,
    operation_id: hub_core::ids::GovernanceOpId,
) -> Option<Vec<u8>> {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::PEER_GOVERNANCE_EVIDENCE).unwrap();
    table
        .get(super::super::evidence_key(local, peer, operation_id).as_slice())
        .unwrap()
        .map(|value| value.value().to_vec())
}

fn frontier_bytes(store: &Store, local: AccountId, peer: AccountId) -> Option<Vec<u8>> {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::PEER_GOVERNANCE_FRONTIER).unwrap();
    table
        .get(super::super::frontier_key(local, peer).as_slice())
        .unwrap()
        .map(|value| value.value().to_vec())
}

fn usage_bytes(store: &Store, local: AccountId) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let read = store.database().begin_read().unwrap();
    let account = {
        let table = read.open_table(schema::PEER_GOVERNANCE_USAGE).unwrap();
        table
            .get(local.as_bytes().as_slice())
            .unwrap()
            .map(|value| value.value().to_vec())
    };
    let directory = {
        let table = read
            .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)
            .unwrap();
        table
            .get(crate::repository_usage::DIRECTORY_USAGE_KEY.as_slice())
            .unwrap()
            .map(|value| value.value().to_vec())
    };
    (account, directory)
}

fn checkpoint_bytes(store: &Store, account: AccountId) -> Option<Vec<u8>> {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS).unwrap();
    table
        .get(account.as_bytes().as_slice())
        .unwrap()
        .map(|value| value.value().to_vec())
}

/// Publishes a checkpoint the store treats as current: its peer-governance frontiers are the
/// persisted ones of `relationship_peer` and its validated evidence token is recorded, as a real
/// publication would. Only a relationship peer is account-view evidence (R-SYNC-4), so that
/// peer gets a reservation, left unmaterialized: a materialized one needs its relationship
/// document in the evidence too.
fn install_current_checkpoint(
    store: &Store,
    local: AccountId,
    relationship_peer: Option<AccountId>,
) {
    let frontiers = relationship_peer
        .map(|peer| {
            let write = store.database().begin_write().unwrap();
            crate::relationship::reservation::install_reserved_for_test(&write, local, peer);
            write.commit().unwrap();
            store
                .peer_governance()
                .snapshot(local, peer)
                .unwrap()
                .unwrap()
                .frontier
        })
        .into_iter()
        .collect::<Vec<_>>();
    let manifest = empty_manifest(local);
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id: local,
        manifest,
        source_heads: BoundedVec::new(Vec::new()).unwrap(),
        relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
        profile: None,
        contacts: ContactViews::new(Vec::new()).unwrap(),
        space_directory: BoundedVec::new(Vec::new()).unwrap(),
    };
    let checkpoint = AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id: local,
        frontier: AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: local,
            governance_heads: AccountGovernanceHeads::new(Vec::new()).unwrap(),
            source_heads: BoundedVec::new(Vec::new()).unwrap(),
            quarantine: RelationshipQuarantineFrontier::empty(local).unwrap(),
            documents: AccountDocumentFrontiers::new(Vec::new()).unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(frontiers).unwrap(),
        },
        snapshot: AccountViewSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        },
    };
    checkpoint.validate_integrity().unwrap();
    crate::account_view::put_trusted_checkpoint_for_test(store, &checkpoint);
}

fn empty_manifest(account: AccountId) -> DeviceManifest {
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: account,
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

#[test]
fn absent_bootstrap_applies_owned_delta_and_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([61; 32]);
    let closure = fixture.base();

    let prepared = prepare(&store, local, fixture.peer_account(), None, &closure).unwrap();
    assert_eq!(prepared.local_account(), local);
    assert_eq!(prepared.peer_account(), fixture.peer_account());
    assert!(matches!(
        prepared.expected(),
        PreparedPeerGovernanceExpected::Absent
    ));
    assert_eq!(prepared.operations().len(), 1);
    assert_eq!(
        store.peer_governance().apply_prepared(&prepared).unwrap(),
        PeerGovernanceDeltaApplyOutcome::Applied
    );

    let snapshot = store
        .peer_governance()
        .snapshot(local, fixture.peer_account())
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.frontier, *prepared.proposed_frontier());
    assert_eq!(snapshot.operations, closure);
    assert_eq!(
        store
            .manifests()
            .get_trusted(
                fixture.peer_account(),
                prepared.proposed_manifest().manifest_id
            )
            .unwrap(),
        Some(prepared.proposed_manifest().clone())
    );
}

#[test]
fn raw_and_validated_merge_prepare_equal() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([80; 32]);
    let operations = fixture.descendant();
    let validated =
        ValidatedGovernanceClosure::validate(fixture.peer_account(), operations.clone()).unwrap();

    let raw = store
        .peer_governance()
        .prepare_merge(local, fixture.peer_account(), &operations)
        .unwrap();
    let prepared = store
        .peer_governance()
        .prepare_merge_validated(local, fixture.peer_account(), &validated)
        .unwrap();

    assert_eq!(raw, prepared);
    assert_eq!(
        raw.expected_governance()
            .map(|closure| closure.operations()),
        prepared
            .expected_governance()
            .map(|closure| closure.operations())
    );
    assert_eq!(
        raw.expected_governance().map(|closure| closure.manifest()),
        prepared
            .expected_governance()
            .map(|closure| closure.manifest())
    );
    assert_eq!(raw.expected_cas(), prepared.expected_cas());
    assert_eq!(
        raw.proposed_governance().operations(),
        prepared.proposed_governance().operations()
    );
    assert_eq!(
        raw.proposed_governance().manifest(),
        prepared.proposed_governance().manifest()
    );
    assert_eq!(raw.proposed_cas(), prepared.proposed_cas());
}

#[test]
fn fresh_validated_513_prepare_reuses_capability_without_store_validation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([81; 32]);
    let validated =
        ValidatedGovernanceClosure::validate(fixture.peer_account(), fixture.long_chain(513))
            .unwrap();

    super::reset_prepared_validation_activity();
    let prepared = store
        .peer_governance()
        .prepare_merge_validated(local, fixture.peer_account(), &validated)
        .unwrap();

    assert_eq!(prepared.operations().len(), 513);
    assert_eq!(super::prepared_validation_activity().calls, 0);
    assert_eq!(super::prepared_validation_activity().signature_checks, 0);
    assert_eq!(super::prepared_validation_activity().reductions, 0);
}

#[test]
fn durable_descendant_validated_union_writes_only_missing_operation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([82; 32]);
    let base = fixture.base();
    let descendant = fixture.descendant();
    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &base)
        .unwrap();
    let validated =
        ValidatedGovernanceClosure::validate(fixture.peer_account(), descendant.clone()).unwrap();

    let prepared = store
        .peer_governance()
        .prepare_merge_validated(local, fixture.peer_account(), &validated)
        .unwrap();
    assert_eq!(prepared.operations().len(), 1);
    assert_eq!(
        store.peer_governance().apply_prepared(&prepared).unwrap(),
        PeerGovernanceDeltaApplyOutcome::Applied
    );
    assert_eq!(
        store
            .peer_governance()
            .snapshot(local, fixture.peer_account())
            .unwrap()
            .unwrap()
            .operations,
        descendant
    );
}

#[test]
fn validated_incoming_ancestor_is_a_noop() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([83; 32]);
    let descendant = fixture.descendant();
    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &descendant)
        .unwrap();
    let ancestor =
        ValidatedGovernanceClosure::validate(fixture.peer_account(), fixture.base()).unwrap();

    let prepared = store
        .peer_governance()
        .prepare_merge_validated(local, fixture.peer_account(), &ancestor)
        .unwrap();
    assert!(prepared.operations().is_empty());
    assert_eq!(
        store.peer_governance().apply_prepared(&prepared).unwrap(),
        PeerGovernanceDeltaApplyOutcome::AlreadyCurrent
    );
}

#[test]
fn exact_durable_and_current_share_closure_cas_and_apply_already_current() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([84; 32]);
    let closure = fixture.descendant();
    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &closure)
        .unwrap();
    let incoming = ValidatedGovernanceClosure::validate(fixture.peer_account(), closure).unwrap();

    let prepared = store
        .peer_governance()
        .prepare_merge_validated(local, fixture.peer_account(), &incoming)
        .unwrap();
    assert!(prepared.operations().is_empty());
    assert_eq!(prepared.expected_cas(), incoming.governance_cas_snapshot());
    assert_eq!(prepared.proposed_cas(), incoming.governance_cas_snapshot());
    assert_eq!(
        store.peer_governance().apply_prepared(&prepared).unwrap(),
        PeerGovernanceDeltaApplyOutcome::AlreadyCurrent
    );
}

#[test]
fn durable_branch_and_sibling_union_write_only_sibling_and_survive_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([84; 32]);
    let durable = fixture.descendant();
    let sibling = sorted(vec![
        fixture.authorize_a.clone(),
        fixture.authorize_c.clone(),
    ]);
    let expected = sorted(vec![
        fixture.authorize_a.clone(),
        fixture.authorize_b.clone(),
        fixture.authorize_c.clone(),
    ]);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .peer_governance()
            .merge_verified_closure(local, fixture.peer_account(), &durable)
            .unwrap();
        let incoming =
            ValidatedGovernanceClosure::validate(fixture.peer_account(), sibling).unwrap();
        super::reset_prepared_validation_activity();
        let prepared = store
            .peer_governance()
            .prepare_merge_validated(local, fixture.peer_account(), &incoming)
            .unwrap();
        assert_eq!(prepared.operations().len(), 1);
        assert!(
            super::prepared_validation_activity().containment_comparisons
                <= u64::try_from(expected.len() + durable.len()).unwrap()
        );
        store.peer_governance().apply_prepared(&prepared).unwrap();
    }
    assert_eq!(
        Store::open(Some(temp.path()))
            .unwrap()
            .peer_governance()
            .snapshot(local, fixture.peer_account())
            .unwrap()
            .unwrap()
            .operations,
        expected
    );
}

#[test]
fn startup_audit_requires_exact_governance_manifest_row() {
    for corruption in ["missing", "wrong-value"] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::new();
        let local = AccountId::from_bytes([60; 32]);
        let closure = fixture.base();
        store
            .peer_governance()
            .merge_verified_closure(local, fixture.peer_account(), &closure)
            .unwrap();
        let current_manifest = manifest(&closure);
        let (key, _) = crate::manifest::trusted_record(&current_manifest).unwrap();
        let write = store.database().begin_write().unwrap();
        {
            let mut manifests = write.open_table(schema::MANIFESTS).unwrap();
            match corruption {
                "missing" => {
                    manifests.remove(key.as_slice()).unwrap();
                }
                "wrong-value" => {
                    manifests.insert(key.as_slice(), &[1_u8][..]).unwrap();
                }
                _ => unreachable!(),
            }
        }
        write.commit().unwrap();

        assert!(
            super::super::audit(&store.database()).is_err(),
            "{corruption}"
        );
    }
}

#[test]
fn descendant_apply_writes_only_missing_operation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([62; 32]);
    let base = fixture.base();
    let descendant = fixture.descendant();
    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &base)
        .unwrap();

    let prepared = prepare(
        &store,
        local,
        fixture.peer_account(),
        Some(&base),
        &descendant,
    )
    .unwrap();
    assert_eq!(prepared.operations().len(), 1);
    assert_eq!(
        prepared.operations()[0].operation_id(),
        fixture.authorize_b.unsigned.governance_op_id
    );
    store.peer_governance().apply_prepared(&prepared).unwrap();

    let snapshot = store
        .peer_governance()
        .snapshot(local, fixture.peer_account())
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.operations, descendant);
    assert_eq!(snapshot.frontier, *prepared.proposed_frontier());
}

#[test]
fn exact_current_application_is_idempotent() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([63; 32]);
    let closure = fixture.base();
    let bootstrap = prepare(&store, local, fixture.peer_account(), None, &closure).unwrap();
    store.peer_governance().apply_prepared(&bootstrap).unwrap();

    let exact = prepare(
        &store,
        local,
        fixture.peer_account(),
        Some(&closure),
        &closure,
    )
    .unwrap();
    assert!(exact.operations().is_empty());
    assert_eq!(
        store.peer_governance().apply_prepared(&exact).unwrap(),
        PeerGovernanceDeltaApplyOutcome::AlreadyCurrent
    );
    assert_eq!(
        store.peer_governance().apply_prepared(&exact).unwrap(),
        PeerGovernanceDeltaApplyOutcome::AlreadyCurrent
    );
}

#[test]
fn exact_replay_preserves_current_checkpoint_but_advance_invalidates_it() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([73; 32]);
    let base = fixture.base();
    let descendant = fixture.descendant();
    let bootstrap = prepare(&store, local, fixture.peer_account(), None, &base).unwrap();
    assert_eq!(
        store.peer_governance().apply_prepared(&bootstrap).unwrap(),
        PeerGovernanceDeltaApplyOutcome::Applied
    );
    install_current_checkpoint(&store, local, Some(fixture.peer_account()));

    let checkpoint_before = checkpoint_bytes(&store, local).unwrap();
    let current_before = store
        .account_views()
        .load_current_checkpoint(local)
        .unwrap()
        .unwrap();
    let exact = prepare(&store, local, fixture.peer_account(), Some(&base), &base).unwrap();
    assert_eq!(
        store.peer_governance().apply_prepared(&exact).unwrap(),
        PeerGovernanceDeltaApplyOutcome::AlreadyCurrent
    );
    assert_eq!(checkpoint_bytes(&store, local).unwrap(), checkpoint_before);
    assert_eq!(
        store
            .account_views()
            .load_current_checkpoint(local)
            .unwrap(),
        Some(current_before)
    );

    let advance = prepare(
        &store,
        local,
        fixture.peer_account(),
        Some(&base),
        &descendant,
    )
    .unwrap();
    assert_eq!(advance.operations().len(), 1);
    assert_eq!(
        store.peer_governance().apply_prepared(&advance).unwrap(),
        PeerGovernanceDeltaApplyOutcome::Applied
    );
    assert_eq!(checkpoint_bytes(&store, local), None);
    assert_eq!(
        store
            .account_views()
            .load_current_checkpoint(local)
            .unwrap(),
        None
    );
}

/// R-SYNC-5: a peer without a relationship -- a Space member -- is no account-view evidence, so
/// its governance advancing leaves the checkpoint current.
/// R-SYNC-6: a closure past the per-peer room cap is refused for a peer without a relationship,
/// and stored once a sibling's catalog reserves the peer as one, as account sync does before it
/// refreshes a friend accepted on another device.
#[test]
fn sibling_catalog_reservation_lifts_the_room_cap_for_a_friend() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([75; 32]);
    let closure = fixture.long_chain(usize::try_from(MAX_ROOM_RECORDS_PER_PEER).unwrap() + 1);
    assert!(matches!(
        store
            .peer_governance()
            .merge_verified_closure(local, fixture.peer_account(), &closure),
        Err(PeerGovernanceStoreError::QuotaExceeded)
    ));

    let descriptor = hub_core::document::RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local,
        peer_account: fixture.peer_account(),
        generation: 1,
    };
    let entry = hub_core::device_catalog::CatalogEntry {
        version: WireVersion::new(),
        document_id: hub_core::document::derive_relationship_document_id(&descriptor).unwrap(),
        descriptor: hub_core::document::SyncDocumentDescriptor::relationship(descriptor),
        heads: hub_core::device_sync::SyncHeads::new(Vec::new()).unwrap(),
    };
    store
        .relationships()
        .reserve_sibling_catalog(local, &[entry])
        .unwrap();
    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &closure)
        .unwrap();
    assert_eq!(
        store
            .peer_governance()
            .snapshot(local, fixture.peer_account())
            .unwrap()
            .unwrap()
            .operations
            .len(),
        closure.len()
    );
}

#[test]
fn non_relationship_peer_advance_keeps_current_checkpoint() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([74; 32]);
    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &fixture.base())
        .unwrap();
    install_current_checkpoint(&store, local, None);
    let checkpoint_before = checkpoint_bytes(&store, local).unwrap();

    assert_eq!(
        store
            .peer_governance()
            .merge_verified_closure(local, fixture.peer_account(), &fixture.descendant())
            .unwrap()
            .record_count,
        2
    );
    assert_eq!(checkpoint_bytes(&store, local).unwrap(), checkpoint_before);
    assert!(
        store
            .account_views()
            .load_current_checkpoint(local)
            .unwrap()
            .is_some()
    );
}

#[test]
fn advance_revoke_and_fork_after_prepare_all_lose_cas_without_partial_writes() {
    let races = ["advance", "revoke", "fork"];
    for race in races {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::new();
        let local = AccountId::from_bytes([64; 32]);
        let base = fixture.base();
        let proposed = fixture.descendant();
        store
            .peer_governance()
            .merge_verified_closure(local, fixture.peer_account(), &base)
            .unwrap();
        let prepared = prepare(
            &store,
            local,
            fixture.peer_account(),
            Some(&base),
            &proposed,
        )
        .unwrap();
        let raced = match race {
            "advance" => sorted(vec![
                fixture.authorize_a.clone(),
                fixture.authorize_c.clone(),
            ]),
            "revoke" => sorted(vec![
                fixture.authorize_a.clone(),
                fixture.authorize_b.clone(),
                fixture.revoke_a.clone(),
            ]),
            "fork" => sorted(vec![
                fixture.authorize_a.clone(),
                fixture.authorize_b.clone(),
                fixture.authorize_c.clone(),
            ]),
            _ => unreachable!(),
        };
        store
            .peer_governance()
            .merge_verified_closure(local, fixture.peer_account(), &raced)
            .unwrap_or_else(|error| panic!("{race}: {error:?}"));
        let before = store
            .peer_governance()
            .snapshot(local, fixture.peer_account())
            .unwrap()
            .unwrap();

        assert!(matches!(
            store.peer_governance().apply_prepared(&prepared),
            Err(PeerGovernanceDeltaApplyError::CasChanged)
        ));
        assert_eq!(
            store
                .peer_governance()
                .snapshot(local, fixture.peer_account())
                .unwrap()
                .unwrap(),
            before,
            "{race}"
        );
        assert!(
            store
                .manifests()
                .get_trusted(
                    fixture.peer_account(),
                    prepared.proposed_manifest().manifest_id
                )
                .unwrap()
                .is_none(),
            "{race}"
        );
    }
}

#[test]
fn absent_insertion_race_is_not_treated_as_retry() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([65; 32]);
    let closure = fixture.base();
    let prepared = prepare(&store, local, fixture.peer_account(), None, &closure).unwrap();
    let inserted = store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &closure)
        .unwrap();

    assert!(matches!(
        store.peer_governance().apply_prepared(&prepared),
        Err(PeerGovernanceDeltaApplyError::CasChanged)
    ));
    assert_eq!(
        store
            .peer_governance()
            .snapshot(local, fixture.peer_account())
            .unwrap()
            .unwrap()
            .frontier,
        inserted
    );
}

#[test]
fn identical_and_conflicting_operation_insertions_fail_closed_without_overwrite() {
    for conflicting in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let fixture = Fixture::new();
        let local = AccountId::from_bytes([74; 32]);
        let closure = fixture.descendant();
        let prepared = prepare(&store, local, fixture.peer_account(), None, &closure).unwrap();
        let operation = &prepared.operations()[1];
        let inserted = if conflicting {
            vec![0xa5; operation.canonical_bytes().len()]
        } else {
            operation.canonical_bytes().to_vec()
        };
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::PEER_GOVERNANCE_EVIDENCE)
            .unwrap()
            .insert(
                super::super::evidence_key(local, fixture.peer_account(), operation.operation_id())
                    .as_slice(),
                inserted.as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
        let usage_before = usage_bytes(&store, local);

        super::super::reset_prepared_writer_activity();
        assert!(matches!(
            store.peer_governance().apply_prepared(&prepared),
            Err(PeerGovernanceDeltaApplyError::EvidenceChanged)
        ));
        let activity = super::super::prepared_writer_activity();
        assert_eq!(activity.point_reads, prepared.operations().len());
        assert_eq!(activity.closure_iterations, 0);
        assert_eq!(activity.closure_decodes, 0);
        assert_eq!(activity.trust_reductions, 0);
        assert_eq!(
            evidence_bytes(
                &store,
                local,
                fixture.peer_account(),
                operation.operation_id()
            ),
            Some(inserted),
            "conflicting={conflicting}"
        );
        assert_eq!(
            evidence_bytes(
                &store,
                local,
                fixture.peer_account(),
                prepared.operations()[0].operation_id()
            ),
            None
        );
        assert_eq!(frontier_bytes(&store, local, fixture.peer_account()), None);
        assert_eq!(usage_bytes(&store, local), usage_before);
        assert!(
            store
                .manifests()
                .get_trusted(
                    fixture.peer_account(),
                    prepared.proposed_manifest().manifest_id
                )
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn stale_delta_cannot_regress_newer_descendant() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([66; 32]);
    let base = fixture.base();
    let proposed = fixture.descendant();
    let newer = fixture.newer_descendant();
    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &base)
        .unwrap();
    let prepared = prepare(
        &store,
        local,
        fixture.peer_account(),
        Some(&base),
        &proposed,
    )
    .unwrap();
    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &newer)
        .unwrap();

    assert!(matches!(
        store.peer_governance().apply_prepared(&prepared),
        Err(PeerGovernanceDeltaApplyError::CasChanged)
    ));
    assert_eq!(
        store
            .peer_governance()
            .snapshot(local, fixture.peer_account())
            .unwrap()
            .unwrap()
            .operations,
        newer
    );
}

#[test]
fn malformed_digest_and_scope_tampering_are_denied_before_write() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([67; 32]);
    let closure = fixture.descendant();
    let prepared = prepare(&store, local, fixture.peer_account(), None, &closure).unwrap();

    let mut bad_bytes = prepared.clone();
    bad_bytes.operations[0].canonical_bytes[0] ^= 1;
    assert!(matches!(
        store.peer_governance().apply_prepared(&bad_bytes),
        Err(PeerGovernanceDeltaApplyError::InvalidPrepared)
    ));

    let mut bad_digest = prepared.clone();
    bad_digest.digest[0] ^= 1;
    assert!(matches!(
        store.peer_governance().apply_prepared(&bad_digest),
        Err(PeerGovernanceDeltaApplyError::InvalidPrepared)
    ));

    let mut bad_scope = prepared.clone();
    bad_scope.local_account = fixture.peer_account();
    bad_scope.digest = prepared_digest(&bad_scope).unwrap();
    assert!(matches!(
        store.peer_governance().apply_prepared(&bad_scope),
        Err(PeerGovernanceDeltaApplyError::InvalidPrepared)
    ));

    let mut malformed = prepared;
    malformed.operations.reverse();
    malformed.digest = prepared_digest(&malformed).unwrap();
    assert!(matches!(
        store.peer_governance().apply_prepared(&malformed),
        Err(PeerGovernanceDeltaApplyError::InvalidPrepared)
    ));
    assert!(
        store
            .peer_governance()
            .snapshot(local, fixture.peer_account())
            .unwrap()
            .is_none()
    );
}

#[test]
fn preparation_rejects_invalid_scope() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let closure = fixture.base();
    assert!(matches!(
        prepare(
            &store,
            fixture.peer_account(),
            fixture.peer_account(),
            None,
            &closure
        ),
        Err(PeerGovernanceDeltaPrepareError::InvalidScope)
    ));
}

#[test]
fn preparation_reports_current_refresh_required() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([72; 32]);
    let closure = fixture.base();
    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &closure)
        .unwrap();
    let write = store.database().begin_write().unwrap();
    super::super::mark_refresh_required_in_write(&write, local, fixture.peer_account()).unwrap();
    write.commit().unwrap();

    assert!(matches!(
        prepare(
            &store,
            local,
            fixture.peer_account(),
            Some(&closure),
            &closure
        ),
        Err(PeerGovernanceDeltaPrepareError::CurrentRefreshRequired)
    ));
}

#[test]
fn deleted_frontier_after_prepare_loses_cas_without_closure_load() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([73; 32]);
    let base = fixture.base();
    let proposed = fixture.descendant();
    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &base)
        .unwrap();
    let prepared = prepare(
        &store,
        local,
        fixture.peer_account(),
        Some(&base),
        &proposed,
    )
    .unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)
        .unwrap()
        .remove(super::super::frontier_key(local, fixture.peer_account()).as_slice())
        .unwrap();
    write.commit().unwrap();

    super::super::reset_prepared_writer_activity();
    assert!(matches!(
        store.peer_governance().apply_prepared(&prepared),
        Err(PeerGovernanceDeltaApplyError::CasChanged)
    ));
    let activity = super::super::prepared_writer_activity();
    assert_eq!(activity.point_reads, 0);
    assert_eq!(activity.closure_iterations, 0);
    assert_eq!(activity.closure_decodes, 0);
    assert_eq!(activity.trust_reductions, 0);
    assert_eq!(activity.manifest_scans, 0);
    assert_eq!(activity.manifest_decodes, 0);
    assert_eq!(activity.manifest_trust_reductions, 0);
    assert_eq!(activity.manifest_quota_computations, 0);
    assert_eq!(activity.hub_card_scans, 0);
    assert_eq!(activity.hub_card_decodes, 0);
    assert_eq!(activity.hub_card_trust_reductions, 0);
}

#[test]
fn prepared_delta_persists_across_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([69; 32]);
    let closure = fixture.descendant();
    let manifest_id = manifest(&closure).manifest_id;
    {
        let store = Store::open(Some(temp.path())).unwrap();
        let prepared = prepare(&store, local, fixture.peer_account(), None, &closure).unwrap();
        store.peer_governance().apply_prepared(&prepared).unwrap();
    }

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .peer_governance()
            .snapshot(local, fixture.peer_account())
            .unwrap()
            .unwrap()
            .operations,
        closure
    );
    assert!(
        reopened
            .manifests()
            .get_trusted(fixture.peer_account(), manifest_id)
            .unwrap()
            .is_some()
    );
}

#[test]
fn writer_path_never_loads_or_decodes_governance_closure() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([70; 32]);
    let closure = fixture.descendant();
    let prepared = prepare(&store, local, fixture.peer_account(), None, &closure).unwrap();

    super::super::reset_prepared_writer_activity();
    super::reset_prepared_validation_activity();
    store.peer_governance().apply_prepared(&prepared).unwrap();
    assert_eq!(super::prepared_validation_activity().calls, 0);
    assert_eq!(super::prepared_validation_activity().signature_checks, 0);
    assert_eq!(super::prepared_validation_activity().reductions, 0);
    let activity = super::super::prepared_writer_activity();
    assert_eq!(activity.point_reads, prepared.operations().len() + 6);
    assert_eq!(activity.closure_iterations, 0);
    assert_eq!(activity.closure_decodes, 0);
    assert_eq!(activity.trust_reductions, 0);
    assert_eq!(activity.manifest_scans, 0);
    assert_eq!(activity.manifest_decodes, 0);
    assert_eq!(activity.manifest_trust_reductions, 0);
    assert_eq!(activity.manifest_quota_computations, 0);
    assert_eq!(activity.hub_card_scans, 0);
    assert_eq!(activity.hub_card_decodes, 0);
    assert_eq!(activity.hub_card_trust_reductions, 0);
}

#[test]
fn prepared_containment_comparisons_stay_linear_for_large_interleaved_closures() {
    let fixture = Fixture::new();
    let durable = fixture.long_chain(512);
    let proposed = fixture.long_chain(1024);

    super::reset_prepared_validation_activity();
    let (contained, dropped) = super::contained_operation_ids(&durable, &proposed).unwrap();
    let activity = super::prepared_validation_activity();

    assert_eq!(contained.len(), durable.len());
    assert!(dropped.is_empty());
    assert!(
        activity.containment_comparisons <= u64::try_from(durable.len() + proposed.len()).unwrap()
    );
}

#[test]
fn injected_write_fault_aborts_evidence_frontier_manifest_and_usage() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([71; 32]);
    let closure = fixture.descendant();
    let prepared = prepare(&store, local, fixture.peer_account(), None, &closure).unwrap();
    let usage_before = usage_bytes(&store, local);
    let manifest_id = prepared.proposed_manifest().manifest_id;
    let operation_ids = prepared
        .operations()
        .iter()
        .map(PreparedPeerGovernanceOperation::operation_id)
        .collect::<Vec<_>>();

    assert!(matches!(
        store
            .peer_governance()
            .apply_prepared_with_injected_fault(&prepared),
        Err(PeerGovernanceDeltaApplyError::InjectedWriteFault)
    ));
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(
        reopened
            .peer_governance()
            .snapshot(local, fixture.peer_account())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        frontier_bytes(&reopened, local, fixture.peer_account()),
        None
    );
    for operation_id in operation_ids {
        assert_eq!(
            evidence_bytes(&reopened, local, fixture.peer_account(), operation_id),
            None
        );
    }
    assert!(
        reopened
            .manifests()
            .get_trusted(fixture.peer_account(), manifest_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(usage_bytes(&reopened, local), usage_before);
}

/// Finding #4: a friend that stored a removed device's late activation takes the honest
/// authority, which refuses it: the refused activation's evidence row is deleted and the usage
/// shrinks with it.
#[test]
fn honest_authority_replaces_a_stored_activation_it_refuses() {
    use hub_core::{
        codec::decode_canonical_body,
        governance::{DeviceActivatedPayload, DeviceAuthorizedPayload},
        pairing_bootstrap::PairingBootstrapHash,
    };
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([87; 32]);
    let first = fixture.authorize_a.clone();
    let first_id = first.unsigned.governance_op_id;
    let joiner = device(41);
    let legacy = authorize(&fixture.root, &joiner, 55, vec![first_id], 1);
    let payload: DeviceAuthorizedPayload =
        decode_canonical_body(legacy.unsigned.id_body.action_payload.as_slice()).unwrap();
    let pending = fixture
        .root
        .authorize_pending_device_payload(payload, GovernanceRefs::new(vec![first_id]).unwrap(), 1)
        .unwrap();
    let pending_id = pending.unsigned.governance_op_id;
    let activate = |marker: u8| {
        joiner
            .signing_key()
            .activate_device(
                DeviceActivatedPayload {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: fixture.peer_account(),
                    device_id: joiner.device_id(),
                    device_generation: joiner.generation(),
                    authorization_op_id: pending_id,
                    bootstrap_hash: PairingBootstrapHash::from_bytes([marker; 32]),
                },
                GovernanceRefs::new(vec![pending_id]).unwrap(),
                2,
            )
            .unwrap()
    };
    let honest_activation = activate(91);
    let late_activation = activate(92);
    let removal = fixture
        .root
        .revoke_device(
            joiner.device_id(),
            1,
            0,
            None,
            GovernanceRefs::new(vec![honest_activation.unsigned.governance_op_id]).unwrap(),
            3,
        )
        .unwrap();
    store
        .peer_governance()
        .merge_verified_closure(
            local,
            fixture.peer_account(),
            &sorted(vec![
                first.clone(),
                pending.clone(),
                late_activation.clone(),
            ]),
        )
        .unwrap();
    let usage_before = usage_bytes(&store, local);

    let honest = sorted(vec![first, pending, honest_activation, removal]);
    let prepared = prepare(&store, local, fixture.peer_account(), None, &honest).unwrap();
    assert_eq!(prepared.operations().len(), 2);
    assert_eq!(
        store.peer_governance().apply_prepared(&prepared).unwrap(),
        PeerGovernanceDeltaApplyOutcome::Applied
    );
    assert_eq!(
        store
            .peer_governance()
            .snapshot(local, fixture.peer_account())
            .unwrap()
            .unwrap()
            .operations,
        honest
    );
    assert_eq!(
        evidence_bytes(
            &store,
            local,
            fixture.peer_account(),
            late_activation.unsigned.governance_op_id
        ),
        None
    );
    assert_ne!(usage_bytes(&store, local), usage_before);

    // The honest authority is current: the late activation alone is now stale.
    let stale = ValidatedGovernanceClosure::validate(
        fixture.peer_account(),
        sorted(vec![
            fixture.authorize_a.clone(),
            late_activation,
            honest[..]
                .iter()
                .find(|op| op.unsigned.governance_op_id == pending_id)
                .unwrap()
                .clone(),
        ]),
    )
    .unwrap();
    let replay = store
        .peer_governance()
        .prepare_merge_validated(local, fixture.peer_account(), &stale)
        .unwrap();
    assert!(replay.operations().is_empty());
    assert_eq!(
        store.peer_governance().apply_prepared(&replay).unwrap(),
        PeerGovernanceDeltaApplyOutcome::AlreadyCurrent
    );
}
