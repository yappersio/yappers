use hub_core::{
    account_view::{
        AccountDocumentFrontiers, AccountEvidenceFrontier, AccountGovernanceHeads,
        AccountPeerGovernanceFrontiers, AccountViewCheckpoint, AccountViewIdBody,
        AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads, derive_account_view_id,
    },
    bounded::BoundedVec,
    codec::encode_canonical_body,
    document::RelationshipDocumentIdBody,
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDevices, DeviceManifest, DirectAddresses, ManifestIdBody, RelayUrls,
        TransportBindingUnsigned, derive_manifest_id,
    },
    relationship_store::RelationshipQuarantineFrontier,
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{GovernanceCasSnapshot, validate_complete_governance};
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
    authorize_a: RootGovernanceEnvelope,
    authorize_b: RootGovernanceEnvelope,
    authorize_c: RootGovernanceEnvelope,
    authorize_d: RootGovernanceEnvelope,
    revoke_a: RootGovernanceEnvelope,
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
        let mailbox = MailboxInboxId::from_bytes([41; 32]);
        let authorize_a = authorize(&root, &device_a, 51, mailbox, Vec::new(), 0);
        let authorize_b = authorize(
            &root,
            &device_b,
            52,
            mailbox,
            vec![authorize_a.unsigned.governance_op_id],
            1,
        );
        let authorize_c = authorize(
            &root,
            &device_c,
            53,
            mailbox,
            vec![authorize_a.unsigned.governance_op_id],
            1,
        );
        let authorize_d = authorize(
            &root,
            &device_d,
            54,
            mailbox,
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

    fn base(&self) -> Vec<RootGovernanceEnvelope> {
        sorted(vec![self.authorize_a.clone()])
    }

    fn descendant(&self) -> Vec<RootGovernanceEnvelope> {
        sorted(vec![self.authorize_a.clone(), self.authorize_b.clone()])
    }

    fn newer_descendant(&self) -> Vec<RootGovernanceEnvelope> {
        sorted(vec![
            self.authorize_a.clone(),
            self.authorize_b.clone(),
            self.authorize_d.clone(),
        ])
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
    mailbox: MailboxInboxId,
    parents: Vec<hub_core::ids::GovernanceOpId>,
    logical_height: u64,
) -> RootGovernanceEnvelope {
    let binding = device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    root.authorize_device(
        device,
        binding,
        mailbox,
        GovernanceRefs::new(parents).unwrap(),
        logical_height,
    )
    .unwrap()
}

fn sorted(mut operations: Vec<RootGovernanceEnvelope>) -> Vec<RootGovernanceEnvelope> {
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    operations
}

fn manifest(operations: &[RootGovernanceEnvelope]) -> DeviceManifest {
    validate_complete_governance(operations[0].unsigned.id_body.account_id, operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone()
}

fn snapshots(
    current: Option<&[RootGovernanceEnvelope]>,
    proposed: &[RootGovernanceEnvelope],
) -> (GovernanceCasSnapshot, GovernanceCasSnapshot) {
    let expected = current.map_or(GovernanceCasSnapshot::Absent, |operations| {
        manifest_snapshot(&manifest(operations)).unwrap()
    });
    let proposed_manifest = manifest(proposed);
    let commitment =
        ManifestAuthorityCommitment::from_manifest_and_envelopes(&proposed_manifest, proposed)
            .unwrap();
    (expected, commitment_snapshot(&commitment).unwrap())
}

fn prepare(
    store: &Store,
    local_account: AccountId,
    peer_account: AccountId,
    current: Option<&[RootGovernanceEnvelope]>,
    proposed: &[RootGovernanceEnvelope],
) -> Result<PreparedPeerGovernanceDelta, PeerGovernanceDeltaPrepareError> {
    let (expected, proposed_cas) = snapshots(current, proposed);
    store.peer_governance().prepare_delta_from_snapshots(
        local_account,
        peer_account,
        proposed,
        &expected,
        &proposed_cas,
        false,
    )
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

fn install_current_checkpoint(store: &Store, local: AccountId, peer: AccountId) {
    let frontier = store
        .peer_governance()
        .snapshot(local, peer)
        .unwrap()
        .unwrap()
        .frontier;
    let relationship = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local,
        peer_account: peer,
        generation: 1,
    };
    let manifest = empty_manifest(local);
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id: local,
        manifest,
        source_heads: BoundedVec::new(Vec::new()).unwrap(),
        relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
        profile: None,
        contacts: ContactViews::new(Vec::new()).unwrap(),
        created_rooms: BoundedVec::new(Vec::new()).unwrap(),
        room_memberships: BoundedVec::new(Vec::new()).unwrap(),
        activity_retention: None,
        activity: BoundedVec::new(Vec::new()).unwrap(),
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
            peer_governance: AccountPeerGovernanceFrontiers::new(vec![frontier]).unwrap(),
        },
        snapshot: AccountViewSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        },
    };
    checkpoint.validate_integrity().unwrap();

    let write = store.database().begin_write().unwrap();
    crate::relationship::reservation::install_materialized_for_test(&write, &relationship);
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .unwrap()
        .insert(
            local.as_bytes().as_slice(),
            encode_canonical_body(&checkpoint).unwrap().as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
}

fn empty_manifest(account: AccountId) -> DeviceManifest {
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: account,
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(Vec::new()).unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([40; 32]),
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
            super::super::audit(store.database()).is_err(),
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
    install_current_checkpoint(&store, local, fixture.peer_account());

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
fn preparation_rejects_scope_and_stale_expected_facts() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let local = AccountId::from_bytes([68; 32]);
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

    store
        .peer_governance()
        .merge_verified_closure(local, fixture.peer_account(), &closure)
        .unwrap();
    let (_, proposed) = snapshots(Some(&closure), &closure);
    assert!(matches!(
        store.peer_governance().prepare_delta_from_snapshots(
            local,
            fixture.peer_account(),
            &closure,
            &GovernanceCasSnapshot::Absent,
            &proposed,
            false,
        ),
        Err(PeerGovernanceDeltaPrepareError::CurrentConflict)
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
    store.peer_governance().apply_prepared(&prepared).unwrap();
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
fn writer_source_has_no_direct_closure_iteration_decode_or_trust_reduction() {
    let source = include_str!("../prepared_delta.rs");
    let writer = source
        .split_once("pub(crate) fn apply_prepared_in_write")
        .unwrap()
        .1
        .split_once("fn verify_prepared")
        .unwrap()
        .0;
    for forbidden in [
        ".range(",
        "decode_canonical_body",
        "validate_complete_governance",
        "validate_closure",
        "ManifestCatalog",
        "load_pair_in_write",
        "pair_snapshot_in_write",
    ] {
        assert!(!writer.contains(forbidden), "{forbidden}");
    }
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
