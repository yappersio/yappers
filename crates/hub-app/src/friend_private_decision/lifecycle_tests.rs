use std::{
    collections::BTreeSet,
    future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::{
    codec::encode_canonical_body,
    friend::FriendDisplayName,
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::{AccountId, IrohEndpointId, OperationId, RelationshipEventId},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof},
    relationship_policy::{
        ContactBlocked, PrivateOperationParents, PrivateRelationshipParents,
        PrivateRelationshipPolicyBody, PrivateRelationshipPolicyPayload,
    },
    wire::{ContactState, ContentType, PrivateRelationshipPolicyCode, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey, VaultPassword, VaultRecord,
};
use hub_net::{
    EndpointConfig, EndpointMode, HubConnection, HubProtocol, HubProtocolHandler, HubRouterBuilder,
    IrohEndpoint, IrohSecretKey,
};
use hub_store::{InitialIdentity, OutboxDelivery, OutboxState, SourceSelector};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use iroh::protocol::Router;
use tokio::{sync::oneshot, task::JoinHandle};

use crate::{
    DeliveryRetryError, DeliveryRetryReport, DeliveryRetryTarget, FriendPrivateDecisionError,
    FriendPrivateDecisionKind, FriendPrivateDecisionWrite, HubApp, RelationshipDeliveryClosed,
    RelationshipDeliveryKey, StateInvalidationScope,
    scoped_room::test_support::blocked_accounts_for_tests,
    sync::{AccountDocumentDescriptor, DocumentActor, DocumentLimits},
};

const LOCAL_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

pub(crate) struct PatternEntropy(pub(crate) u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

pub(crate) struct AccountFixture {
    pub(crate) mnemonic: AccountMnemonic,
    pub(crate) root: RootSigningKey,
    pub(crate) devices: Vec<Arc<DeviceKeyBundle>>,
    pub(crate) endpoint_secrets: Vec<IrohSecretKey>,
    governance: Vec<hub_core::governance::GovernanceEnvelope>,
    pub(crate) proof: ManifestGovernanceProof,
}

impl AccountFixture {
    fn new(mnemonic: &str, marker: u8, device_count: usize) -> Self {
        let mnemonic = AccountMnemonic::import(mnemonic).unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let mut devices = Vec::with_capacity(device_count);
        let mut endpoint_secrets = Vec::with_capacity(device_count);
        let mut governance = Vec::with_capacity(device_count);
        let mut parents = GovernanceRefs::new(Vec::new()).unwrap();
        for index in 0..device_count {
            let offset = u8::try_from(index).unwrap();
            let device = Arc::new(
                DeviceKeyBundle::generate(
                    1,
                    &mut PatternEntropy(marker.wrapping_add(offset.wrapping_mul(7))),
                )
                .unwrap(),
            );
            let endpoint_secret =
                IrohSecretKey::from_bytes(&[marker.wrapping_add(20).wrapping_add(offset); 32]);
            let authorization = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes()),
                    parents,
                    u64::try_from(index).unwrap(),
                )
                .unwrap();
            parents = GovernanceRefs::new(vec![authorization.unsigned.governance_op_id]).unwrap();
            governance.push(authorization);
            devices.push(device);
            endpoint_secrets.push(endpoint_secret);
        }
        let complete = validate_complete_governance(root.account_id(), &governance).unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let mut proof_operations = governance.clone();
        proof_operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        Self {
            mnemonic,
            root,
            devices,
            endpoint_secrets,
            governance,
            proof: ManifestGovernanceProof {
                ext: Default::default(),
                version: WireVersion::new(),
                manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest))
                    .expect("canonical manifest fixture"),
                governance_operations: GovernanceProofOperations::new(proof_operations).unwrap(),
                checkpoint: None,
            },
        }
    }

    pub(crate) fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    pub(crate) fn device(&self, index: usize) -> Arc<DeviceKeyBundle> {
        Arc::clone(&self.devices[index])
    }

    pub(crate) fn endpoint_id(&self, index: usize) -> IrohEndpointId {
        IrohEndpointId::from_bytes(*self.endpoint_secrets[index].public().as_bytes())
    }

    pub(crate) fn card(&self) -> hub_core::hub_card::HubCard {
        let device = &self.devices[0];
        let entry = self
            .proof
            .manifest
            .decode()
            .unwrap()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == device.device_id())
            .unwrap()
            .clone();
        device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account_id(),
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: entry.iroh_endpoint_id,
                route: None,
                manifest_id: self.proof.manifest.decode().unwrap().manifest_id,
                manifest_generation: self.proof.manifest.decode().unwrap().id_body.generation,
                inline_manifest_proof: Some(
                    hub_core::manifest::ManifestProofBytes::new(
                        encode_canonical_body(&self.proof).unwrap(),
                    )
                    .unwrap(),
                ),
            })
            .unwrap()
    }
}

fn authored_friend_request(
    sender: &AccountFixture,
    receiver: &AccountFixture,
) -> crate::AuthoredFriendRequest {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, sender, PEER_MNEMONIC, 81);
    crate::friend_test_support::install_peer(
        &app,
        &receiver.mnemonic,
        &receiver.devices[0],
        &receiver.governance,
    );
    crate::friend_test_support::install_peer_card(&app, &receiver.card(), &receiver.governance);
    app.friend_authoring()
        .request(
            sender.device(0),
            app.current_manifest_authority(sender.account_id()).unwrap(),
            &sender.card(),
            &receiver.card(),
            FriendDisplayName::new("Peer".to_owned()).unwrap(),
            1_000,
            &mut PatternEntropy(151),
        )
        .unwrap()
}

pub(crate) struct AcceptedFixture {
    pub(crate) app: Arc<HubApp>,
    pub(crate) local: AccountFixture,
    pub(crate) peer: AccountFixture,
    pub(crate) descriptor: AccountDocumentDescriptor,
    _directory: tempfile::TempDir,
}

/// HIGH: a relationship publication in flight for the pair blocks a friend decision on that
/// peer, instead of validating it against the pre-publication contact.
#[test]
fn a_friend_decision_waits_for_the_pairs_publication_gate() {
    let fixture = AcceptedFixture::with_pending_request(true);
    let account = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    let (view, _) = fixture.app.action_projection(account).unwrap();
    let request = view
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .unwrap()
        .request_id
        .unwrap();
    hub_store::hold_relationship_publication_gate_for_test(fixture.app.store(), account, peer);

    let result = fixture.app.friend_private_decisions().apply(
        &fixture.local.device(0),
        peer,
        Some(request),
        FriendPrivateDecisionKind::Ignored,
        2_600,
        crate::SettleWait::Skip,
    );
    assert!(
        matches!(
            &result,
            Err(FriendPrivateDecisionError::Rebuild(error)) if error.publication_in_flight()
        ),
        "a gated pair refuses the decision: {result:?}"
    );
    let (after, _) = fixture.app.action_projection(account).unwrap();
    let contact = after
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .unwrap();
    assert_eq!(contact.state, ContactState::PENDING);
}

/// Every record `account` holds of its pair with `peer`, from the pair's stored document.
fn held_records(
    app: &HubApp,
    account: AccountId,
    peer: AccountId,
) -> Vec<hub_core::relationship_publication::RelationshipDocumentRecord> {
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(
        hub_core::document::RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: account,
            peer_account: peer,
            generation: 1,
        },
    )
    .unwrap();
    let Some(snapshot) = app
        .store()
        .documents()
        .get_relationship(&descriptor)
        .unwrap()
    else {
        return Vec::new();
    };
    hub_viewbase::RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)
        .unwrap()
        .records()
        .unwrap()
}

/// The incarnation of every lane event and request node `account` holds of its pair with
/// `peer`, from the pair's stored document.
fn held_incarnations(
    app: &HubApp,
    account: AccountId,
    peer: AccountId,
) -> std::collections::BTreeSet<hub_core::ids::RelationshipEventId> {
    use hub_core::relationship_publication::RelationshipDocumentRecordKind as Kind;
    held_records(app, account, peer)
        .iter()
        .filter_map(|record| {
            if record.record_kind == Kind::RELATIONSHIP_EVENT {
                hub_core::codec::decode_canonical_body::<
                    hub_core::relationship::SignedRelationshipEvent,
                >(record.value.as_slice())
                .ok()
                .map(|event| event.unsigned.id_body.incarnation())
            } else if record.record_kind == Kind::MAILBOX_REQUEST {
                let (request, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
                    hub_core::mailbox::request::RequestPlain,
                >(record.value.as_slice())
                .ok()?;
                Some(
                    hub_core::relationship_publication::relationship_request_incarnation(
                        &request,
                        record.event_id?,
                    ),
                )
            } else {
                None
            }
        })
        .collect()
}

/// L11 test 1 (one device): an ignored request removed from the list, and a friendship
/// removed, are each retired and their pair deleted whole -- no reservation, document or
/// events, only the retired incarnation in the retired set -- once the owned removal is no
/// longer queued; a live friendship is never retired; asking the former friend again starts a
/// fresh incarnation, whose lane starts at its first place, and the pair lives again.
#[test]
fn an_ended_pair_is_retired_and_deleted_whole_and_a_new_request_starts_a_fresh_incarnation() {
    let pending = AcceptedFixture::with_pending_request(true);
    let account = pending.local.account_id();
    let peer = pending.peer.account_id();
    let (view, _) = pending.app.action_projection(account).unwrap();
    let request = view
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .unwrap()
        .request_id
        .unwrap();
    let ignored_incarnations = held_incarnations(&pending.app, account, peer);
    assert_eq!(
        ignored_incarnations.len(),
        1,
        "one request, one incarnation"
    );
    pending
        .app
        .friend_private_decisions()
        .ignore(&pending.local.device(0), peer, request, 2_600)
        .unwrap();
    // Test 0.0.1 #62: an ignored request stays listed (no retirement) until it is removed.
    assert!(
        pending
            .app
            .store()
            .relationships()
            .retired_incarnations(account, peer)
            .unwrap()
            .is_empty()
    );
    pending
        .app
        .friend_private_decisions()
        .remove_ignored(&pending.local.device(0), peer, request, 2_650)
        .unwrap();
    let store = pending.app.store();
    assert_eq!(
        store
            .relationships()
            .retired_incarnations(account, peer)
            .unwrap(),
        ignored_incarnations
    );
    assert!(
        store
            .relationships()
            .pair_is_retired(account, peer)
            .unwrap()
    );
    assert!(held_incarnations(&pending.app, account, peer).is_empty());
    let usage = store.relationships().usage(account).unwrap();
    assert_eq!(usage.peer_reservation_count, 0, "the pair keeps no row");
    assert_eq!(usage.event_count, 0, "the pair keeps no event");
    store.audit_relationships_for_tests().unwrap();

    let fixture = AcceptedFixture::new();
    let account = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    fixture
        .app
        .install_local_hub_card(&fixture.local.card(), 2_502)
        .unwrap();
    let before = fixture.app.store().relationships().usage(account).unwrap();
    assert_eq!(
        fixture
            .app
            .friend_private_decisions()
            .retire_ended(&fixture.local.device(0), peer, 2_900)
            .unwrap(),
        None,
        "a live friendship cannot be retired"
    );
    assert_eq!(
        fixture.app.store().relationships().usage(account).unwrap(),
        before
    );
    let first = held_incarnations(&fixture.app, account, peer);
    assert_eq!(first.len(), 1);
    let ended = fixture
        .app
        .friend_private_decisions()
        .remove_friend(&fixture.local.device(0), peer, 3_000)
        .unwrap();
    assert!(!ended.is_empty());
    for removal in &ended {
        fixture
            .app
            .store()
            .outbox()
            .cancel(removal.delivery.envelope.delivery_id, 3_010)
            .unwrap();
    }
    fixture
        .app
        .friend_private_decisions()
        .retire_ended(&fixture.local.device(0), peer, 3_020)
        .unwrap()
        .expect("the ended pair is retired");
    let relationships = fixture.app.store().relationships();
    assert_eq!(
        relationships.retired_incarnations(account, peer).unwrap(),
        first
    );
    assert!(relationships.pair_is_retired(account, peer).unwrap());
    let after = relationships.usage(account).unwrap();
    assert_eq!(
        after.peer_reservation_count + 1,
        before.peer_reservation_count
    );
    assert_eq!(
        after.event_count, 0,
        "the retired incarnation's events are deleted"
    );
    assert_eq!(
        after.materialized_document_count + 1,
        before.materialized_document_count
    );
    fixture.app.store().audit_relationships_for_tests().unwrap();
    // L11 test 8: the incremental view after the RETIRE equals a full rebuild from evidence.
    assert_view_matches_rebuild(&fixture.app, account);

    // Asking again starts a fresh incarnation: a root node, named by nothing retired.
    let authority = fixture.app.current_manifest_authority(account).unwrap();
    fixture
        .app
        .friend_authoring()
        .request(
            fixture.local.device(0),
            authority,
            &fixture.local.card(),
            &fixture.peer.card(),
            hub_core::friend::FriendDisplayName::new("New request".to_owned()).unwrap(),
            3_030,
            &mut PatternEntropy(151),
        )
        .unwrap();
    let second = held_incarnations(&fixture.app, account, peer);
    assert_eq!(second.len(), 1);
    assert!(
        second.is_disjoint(&first),
        "a new request is a new incarnation"
    );
    assert!(!relationships.pair_is_retired(account, peer).unwrap());
    let current = fixture.app.prepare_rebuilt_account_view(account).unwrap();
    let contact = current
        .checkpoint
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .cloned()
        .expect("the new request is the pair's contact");
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(
        relationships.retired_incarnations(account, peer).unwrap(),
        first,
        "the retired set only grows"
    );
    assert_view_matches_rebuild(&fixture.app, account);
}

/// L11 test 8: the published account view equals the oracle's full rebuild from evidence,
/// bypassing the pair view cache, and the oracle did run.
fn assert_view_matches_rebuild(app: &HubApp, account: AccountId) {
    app.current_view(account).unwrap();
    let _ = crate::account_view_publication::take_oracle_runs_for_test();
    crate::account_view_publication::assert_rows_match_oracle(app.store(), account);
    assert_eq!(
        crate::account_view_publication::take_oracle_runs_for_test(),
        1,
        "the oracle compared the view"
    );
}

/// L11 test 9: an old backup taken before the retirement brings the retired incarnation's
/// records again; they are no change -- nothing returns, the pair stays retired and is not
/// parked to ride in later backups -- and the view still equals a full rebuild.
#[test]
fn an_old_backups_records_of_a_retired_incarnation_never_return() {
    let fixture = AcceptedFixture::new();
    let account = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    fixture
        .app
        .install_local_hub_card(&fixture.local.card(), 2_502)
        .unwrap();
    let ended = fixture
        .app
        .friend_private_decisions()
        .remove_friend(&fixture.local.device(0), peer, 3_000)
        .unwrap();
    for removal in &ended {
        fixture
            .app
            .store()
            .outbox()
            .cancel(removal.delivery.envelope.delivery_id, 3_010)
            .unwrap();
    }
    // The backup: the pair's records before the retirement.
    let backup = held_records(&fixture.app, account, peer);
    assert!(!backup.is_empty());
    fixture
        .app
        .friend_private_decisions()
        .retire_ended(&fixture.local.device(0), peer, 3_020)
        .unwrap()
        .expect("the ended pair is retired");
    let relationships = fixture.app.store().relationships();
    let usage = relationships.usage(account).unwrap();
    assert!(
        !fixture
            .app
            .adopt_relationship_records(account, peer, &backup)
            .unwrap(),
        "the backup's retired records change nothing"
    );
    assert!(held_records(&fixture.app, account, peer).is_empty());
    assert!(relationships.pair_is_retired(account, peer).unwrap());
    assert_eq!(relationships.usage(account).unwrap(), usage);
    fixture.app.store().audit_relationships_for_tests().unwrap();
    assert_view_matches_rebuild(&fixture.app, account);
}

/// Signs, as the local account's second device, a RETIRE of every incarnation the pair holds
/// and publishes it into the account core without applying it here: a sibling's RETIRE that
/// reached this device with the account's sources.
fn publish_sibling_retirement(fixture: &AcceptedFixture, created_at_ms: u64) -> OperationId {
    let app = &fixture.app;
    let local = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    let device = fixture.local.device(1);
    let prepared = app.prepare_rebuilt_account_view(local).unwrap();
    let mut heads = prepared
        .checkpoint
        .retirement_frontier(peer)
        .expect("the ended pair has a frontier")
        .to_vec();
    heads.sort_unstable();
    let manifest = &prepared.checkpoint.checkpoint().snapshot.id_body.manifest;
    let descriptor = AccountDocumentDescriptor::account_core(local).unwrap();
    let selector = SourceSelector {
        account_id: local,
        device_id: device.device_id(),
        device_generation: device.generation(),
    };
    let expected_head = app.store().local_sources().head(selector).unwrap();
    let payload = PrivateRelationshipPolicyPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        policy_kind: PrivateRelationshipPolicyCode::RETIRE,
        operation_parents: PrivateOperationParents::new(Vec::new()).unwrap(),
        relationship_parents: PrivateRelationshipParents::new(heads).unwrap(),
        body: PrivateRelationshipPolicyBody::new(
            encode_canonical_body(
                &hub_core::relationship_policy::RelationshipRetired::new(
                    peer,
                    held_incarnations(app, local, peer),
                )
                .unwrap(),
            )
            .unwrap(),
        )
        .unwrap(),
    };
    let operation = super::sign_policy_operation(
        &device,
        manifest.manifest_id,
        &descriptor,
        expected_head,
        &payload,
        created_at_ms,
    )
    .unwrap();
    app.local_documents()
        .publish_at_governance_frontier(
            &operation,
            expected_head,
            manifest.id_body.governance_heads.as_slice(),
            descriptor,
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    operation.unsigned.operation_id
}

/// L11 tests 5 and 13: a sibling's RETIRE that arrives with the account's sources folds into
/// this device's retired set on the next view refresh and deletes the pair here too; until it
/// is folded the account core is not rotated over it (the checkpoint rule), and once folded
/// the rule lets rotation go on.
#[test]
fn a_siblings_retirement_folds_here_and_holds_rotation_until_it_does() {
    let fixture = AcceptedFixture::new();
    let local = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    fixture
        .app
        .install_local_hub_card(&fixture.local.card(), 2_502)
        .unwrap();
    let incarnations = held_incarnations(&fixture.app, local, peer);
    let ended = fixture
        .app
        .friend_private_decisions()
        .remove_friend(&fixture.local.device(0), peer, 3_000)
        .unwrap();
    for removal in &ended {
        fixture
            .app
            .store()
            .outbox()
            .cancel(removal.delivery.envelope.delivery_id, 3_010)
            .unwrap();
    }
    publish_sibling_retirement(&fixture, 3_020);
    let sources = fixture
        .app
        .prepare_rebuilt_account_view(local)
        .unwrap()
        .sources;
    // Rebuilding the view above folds it already, so the rule is checked against a store
    // that has not folded yet by reading the sources before any refresh would.
    let folded = fixture
        .app
        .store()
        .relationships()
        .retired_incarnations(local, peer)
        .unwrap();
    if folded.is_empty() {
        assert_eq!(
            crate::account_checkpoint::unfolded_retirement(&fixture.app, local, &sources),
            Some(peer),
            "a checkpoint never covers an unfolded RETIRE"
        );
    }
    fixture.app.current_view(local).unwrap();
    let relationships = fixture.app.store().relationships();
    assert_eq!(
        relationships.retired_incarnations(local, peer).unwrap(),
        incarnations
    );
    assert!(relationships.pair_is_retired(local, peer).unwrap());
    assert!(held_incarnations(&fixture.app, local, peer).is_empty());
    assert_eq!(contact_state(&fixture.app, local, peer), None);
    assert_eq!(
        crate::account_checkpoint::unfolded_retirement(&fixture.app, local, &sources),
        None,
        "a folded RETIRE no longer holds rotation"
    );
    assert_view_matches_rebuild(&fixture.app, local);
    fixture.app.store().audit_relationships_for_tests().unwrap();
}

/// L11 test 11 (R4): block, ignore, unblock and expire are private policies keyed by peer, so
/// deleting a retired pair never removes a block: once the ignored request's pair is retired
/// and deleted, a block of the peer stands with no pair row -- read from the policy alone into
/// the block index -- across a rebuild.
#[test]
fn a_block_stands_after_its_pair_is_retired_and_deleted() {
    let pending = AcceptedFixture::with_pending_request(true);
    let local = pending.local.account_id();
    let peer = pending.peer.account_id();
    let (view, _) = pending.app.action_projection(local).unwrap();
    let request = view
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .unwrap()
        .request_id
        .unwrap();
    let decisions = pending.app.friend_private_decisions();
    decisions
        .ignore(&pending.local.device(0), peer, request, 2_600)
        .unwrap();
    decisions
        .remove_ignored(&pending.local.device(0), peer, request, 2_650)
        .unwrap();
    assert!(
        pending
            .app
            .store()
            .relationships()
            .pair_is_retired(local, peer)
            .unwrap()
    );
    decisions
        .block(&pending.local.device(0), peer, 2_700)
        .unwrap();
    // An account blocked with no relationship row takes no contact entry, only its row of
    // the block index (P-NO-CAPS D2), read from the policy alone.
    assert!(
        pending
            .app
            .store()
            .account_block(local, peer)
            .unwrap()
            .is_some(),
        "the block stands without the pair"
    );
    pending.app.rebuild_account_view(local).unwrap();
    assert!(
        pending
            .app
            .store()
            .account_block(local, peer)
            .unwrap()
            .is_some()
    );
    assert_ne!(
        contact_state(&pending.app, local, peer),
        Some(ContactState::PENDING)
    );
    assert!(
        pending
            .app
            .store()
            .relationships()
            .pair_is_retired(local, peer)
            .unwrap(),
        "a block revives no pair"
    );
}

impl AcceptedFixture {
    pub(crate) fn new() -> Self {
        Self::with_pending_request(false)
    }

    fn with_pending_request(pending: bool) -> Self {
        let local = AccountFixture::new(LOCAL_MNEMONIC, 101, 2);
        let peer = AccountFixture::new(PEER_MNEMONIC, 81, 1);
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        install_initial_account(&app, &local, LOCAL_MNEMONIC, 101);
        crate::friend_test_support::install_peer(
            &app,
            &peer.mnemonic,
            &peer.devices[0],
            &peer.governance,
        );
        let descriptor = AccountDocumentDescriptor::account_core(local.account_id()).unwrap();
        let requested = authored_friend_request(&peer, &local);
        let request_id = requested.request_id;
        let _ = crate::friend_test_support::admit_request(
            &app,
            &local.device(0),
            &requested.request,
            &peer.governance,
            2_000,
        );
        if pending {
            return Self {
                app,
                local,
                peer,
                descriptor,
                _directory: directory,
            };
        }
        let authority = app.current_manifest_authority(local.account_id()).unwrap();
        let accepted = app
            .friend_authoring()
            .accept(
                local.device(0),
                authority,
                &local.card(),
                peer.account_id(),
                request_id,
                2_500,
                &mut PatternEntropy(131),
            )
            .unwrap();
        app.store()
            .outbox()
            .cancel(accepted.delivery.envelope.delivery_id, 2_501)
            .unwrap();
        Self {
            app,
            local,
            peer,
            descriptor,
            _directory: directory,
        }
    }

    pub(crate) fn enqueue_generic(&self, marker: u8) -> OutboxDelivery {
        let authority = self
            .app
            .current_manifest_authority(self.local.account_id())
            .unwrap();
        self.app
            .friend_packet_authoring()
            .enqueue(
                self.local.device(0),
                authority,
                self.peer.account_id(),
                ContentType::new("application/octet-stream".to_owned()).unwrap(),
                b"relationship lifecycle",
                3_000,
                &mut PatternEntropy(marker),
            )
            .unwrap()
    }

    pub(crate) fn install_second_device_app(&self) -> (tempfile::TempDir, Arc<HubApp>) {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        install_replica_account(&app, &self.local, &self.descriptor);
        (directory, app)
    }

    pub(crate) async fn start_stalled_retry(self: &Arc<Self>) -> StalledRetry {
        let (entered, entered_waiter) = oneshot::channel();
        let accepts = Arc::new(AtomicUsize::new(0));
        let peer_endpoint = EndpointConfig::new(
            self.peer.endpoint_secrets[0].clone(),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let router = HubRouterBuilder::new(peer_endpoint)
            .accept_handler(
                HubProtocol::FriendPacket,
                HoldPacket {
                    entered: Mutex::new(Some(entered)),
                    accepts: Arc::clone(&accepts),
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let endpoint = EndpointConfig::new(
            self.local.endpoint_secrets[0].clone(),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let destination = router.endpoint().addr();
        let fixture = Arc::clone(self);
        let task_endpoint = endpoint.clone();
        let task = tokio::spawn(async move {
            fixture
                .app
                .delivery_retry()
                .flush_route(
                    &task_endpoint,
                    DeliveryRetryTarget {
                        destination: &destination,
                        mailbox: None,
                        local_device: fixture.local.devices[0].as_ref(),
                        local_account: fixture.local.account_id(),
                        peer_account: fixture.peer.account_id(),
                    },
                    3_000,
                    10,
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), entered_waiter)
            .await
            .expect("retry reached network boundary")
            .unwrap();
        StalledRetry {
            endpoint,
            router,
            task: Some(task),
            accepts,
        }
    }
}

#[derive(Debug)]
struct HoldPacket {
    entered: Mutex<Option<oneshot::Sender<()>>>,
    accepts: Arc<AtomicUsize>,
}

impl HubProtocolHandler for HoldPacket {
    async fn accept(&self, _connection: HubConnection) -> Result<(), iroh::protocol::AcceptError> {
        self.accepts.fetch_add(1, Ordering::AcqRel);
        if let Some(entered) = self.entered.lock().unwrap().take() {
            let _ = entered.send(());
        }
        future::pending().await
    }
}

pub(crate) struct StalledRetry {
    pub(crate) endpoint: IrohEndpoint,
    pub(crate) router: Router,
    task: Option<JoinHandle<Result<DeliveryRetryReport, DeliveryRetryError>>>,
    pub(crate) accepts: Arc<AtomicUsize>,
}

impl StalledRetry {
    pub(crate) async fn finish_cancelled(&mut self) -> DeliveryRetryReport {
        tokio::time::timeout(
            Duration::from_secs(10),
            self.task.take().expect("retry task available"),
        )
        .await
        .expect("retry stopped after relationship close")
        .unwrap()
        .unwrap()
    }

    pub(crate) async fn shutdown(mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
        self.endpoint.close().await;
        self.router.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn local_block_cancels_real_retry_and_keeps_outbox_pending() {
    let fixture = Arc::new(AcceptedFixture::new());
    let queued = fixture.enqueue_generic(151);
    let before = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let key = RelationshipDeliveryKey::new(fixture.local.account_id(), fixture.peer.account_id());
    let observer = fixture.app.relationship_delivery().acquire(key).unwrap();
    let (started, started_waiter) = oneshot::channel();
    let classification = tokio::spawn(async move {
        observer
            .run(async move {
                started.send(()).unwrap();
                future::pending::<()>().await;
            })
            .await
    });
    started_waiter.await.unwrap();
    let mut stalled = fixture.start_stalled_retry().await;

    let blocked = fixture
        .app
        .friend_private_decisions()
        .block(&fixture.local.devices[0], fixture.peer.account_id(), 3_500)
        .unwrap();

    assert_eq!(blocked.write, FriendPrivateDecisionWrite::Inserted);
    assert_eq!(
        classification.await.unwrap(),
        Err(RelationshipDeliveryClosed::StartedThenCancelled)
    );
    assert_eq!(
        stalled.finish_cancelled().await,
        DeliveryRetryReport::default()
    );
    let after = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(after.state, OutboxState::Pending);
    assert_eq!(after.attempt_count, before.attempt_count);
    assert_eq!(after.next_retry_at_ms, before.next_retry_at_ms);
    assert_eq!(stalled.accepts.load(Ordering::Acquire), 1);

    let destination = stalled.router.endpoint().addr();
    let second = fixture
        .app
        .delivery_retry()
        .flush_route(
            &stalled.endpoint,
            DeliveryRetryTarget {
                destination: &destination,
                mailbox: None,
                local_device: fixture.local.devices[0].as_ref(),
                local_account: fixture.local.account_id(),
                peer_account: fixture.peer.account_id(),
            },
            3_500,
            10,
        )
        .await
        .unwrap();
    assert_eq!(second, DeliveryRetryReport::default());
    assert_eq!(stalled.accepts.load(Ordering::Acquire), 1);
    stalled.endpoint.close().await;
    stalled.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_block_publication_releases_intent_for_fresh_real_retry() {
    let fixture = Arc::new(AcceptedFixture::new());
    fixture.enqueue_generic(152);
    let key = RelationshipDeliveryKey::new(fixture.local.account_id(), fixture.peer.account_id());
    let old = fixture.app.relationship_delivery().acquire(key).unwrap();
    let owner = fixture
        .app
        .document_owners
        .owner(fixture.local.account_id(), fixture.descriptor.document_id)
        .unwrap();
    let poison_target = Arc::clone(&owner);
    let _ = std::thread::spawn(move || {
        let _guard = poison_target.lock().unwrap();
        panic!("poison account-core owner");
    })
    .join();

    assert!(
        fixture
            .app
            .friend_private_decisions()
            .block(&fixture.local.devices[0], fixture.peer.account_id(), 3_500)
            .is_err()
    );
    assert!(old.is_cancelled());

    let stalled = fixture.start_stalled_retry().await;
    assert_eq!(stalled.accepts.load(Ordering::Acquire), 1);
    stalled.shutdown().await;
}

/// The local account's contact of `peer` in `app`'s current account view,
/// `None` when it has none.
fn contact_state(app: &HubApp, local: AccountId, peer: AccountId) -> Option<ContactState> {
    app.current_checkpoint(local)
        .unwrap()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .map(|contact| contact.state)
}

/// Plan slice S40b: unblocking a blocked friend restores no friendship --
/// the peer has no contact left, as on Discord -- lifts the block from the
/// blocks every Space surface reads, and announces it with the account's
/// `AccountProjection` invalidation, which the Space session runtime and the
/// voice links follow.
#[tokio::test]
async fn unblock_lifts_the_block_without_restoring_the_friendship() {
    let fixture = AcceptedFixture::new();
    let (local, peer) = (fixture.local.account_id(), fixture.peer.account_id());
    let app = &fixture.app;
    assert_eq!(
        contact_state(app, local, peer),
        Some(ContactState::ACCEPTED)
    );
    assert!(blocked_accounts_for_tests(app).is_empty());

    let blocked = app
        .friend_private_decisions()
        .block(&fixture.local.devices[0], peer, 3_500)
        .unwrap();
    assert_eq!(contact_state(app, local, peer), Some(ContactState::BLOCKED));
    assert!(blocked_accounts_for_tests(app).contains(&peer));

    let mut invalidations = app.subscribe_state_invalidations();
    let unblocked = app
        .friend_private_decisions()
        .unblock(&fixture.local.devices[0], peer, 3_600)
        .unwrap();
    assert_eq!(unblocked.peer_account, peer);
    assert_eq!(unblocked.unblocked.len(), 1);
    assert_eq!(unblocked.unblocked[0].1, blocked.operation_id);
    assert_eq!(contact_state(app, local, peer), None);
    assert!(!blocked_accounts_for_tests(app).contains(&peer));
    let mut announced = false;
    while let Ok(invalidation) = invalidations.try_recv() {
        announced |= invalidation.account_id == local
            && invalidation
                .scopes
                .as_slice()
                .contains(&StateInvalidationScope::AccountProjection);
    }
    assert!(
        announced,
        "the unblock was not announced to the Space surfaces"
    );
}

/// Plan slice S40b: once unblocked, the two may become friends again -- a
/// new request goes out and shows pending.
#[tokio::test]
async fn an_unblocked_person_can_be_sent_a_friend_request_again() {
    let fixture = AcceptedFixture::new();
    let (local, peer) = (fixture.local.account_id(), fixture.peer.account_id());
    let app = &fixture.app;
    let decisions = app.friend_private_decisions();
    let device = &fixture.local.devices[0];
    decisions.block(device, peer, 3_500).unwrap();
    decisions.unblock(device, peer, 3_600).unwrap();

    let requested = app
        .friend_authoring()
        .request(
            fixture.local.device(0),
            app.current_manifest_authority(local).unwrap(),
            &fixture.local.card(),
            &fixture.peer.card(),
            FriendDisplayName::new("Local".to_owned()).unwrap(),
            3_700,
            &mut PatternEntropy(171),
        )
        .unwrap();
    assert_eq!(contact_state(app, local, peer), Some(ContactState::PENDING));
    let checkpoint = app.current_checkpoint(local).unwrap();
    let contact = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .unwrap();
    assert_eq!(contact.request_id, Some(requested.request_id));
}

/// Plan slice S40b: unblocking a contact that is not blocked -- a friend, or
/// one already unblocked -- is refused with a typed error, and writes
/// nothing.
#[tokio::test]
async fn unblock_of_a_contact_that_is_not_blocked_is_refused() {
    let fixture = AcceptedFixture::new();
    let (local, peer) = (fixture.local.account_id(), fixture.peer.account_id());
    let decisions = fixture.app.friend_private_decisions();
    let device = &fixture.local.devices[0];
    assert!(matches!(
        decisions.unblock(device, peer, 3_400),
        Err(FriendPrivateDecisionError::NotBlocked)
    ));
    assert_eq!(
        contact_state(&fixture.app, local, peer),
        Some(ContactState::ACCEPTED)
    );

    decisions.block(device, peer, 3_500).unwrap();
    decisions.unblock(device, peer, 3_600).unwrap();
    assert!(matches!(
        decisions.unblock(device, peer, 3_700),
        Err(FriendPrivateDecisionError::NotBlocked)
    ));
}

/// Publishes, on `fixture`'s app, a block of the peer by the local account's
/// second device that names `request` and knows of no other policy: one
/// concurrent with a block the first device wrote, as when both devices
/// blocked the peer before either heard of the other's.
fn publish_concurrent_block(
    fixture: &AcceptedFixture,
    request: RelationshipEventId,
    created_at_ms: u64,
) -> OperationId {
    let app = &fixture.app;
    let local = fixture.local.account_id();
    let device = fixture.local.device(1);
    let checkpoint = app.rebuild_account_view(local).unwrap();
    let manifest = &checkpoint.snapshot.id_body.manifest;
    let descriptor = AccountDocumentDescriptor::account_core(local).unwrap();
    let selector = SourceSelector {
        account_id: local,
        device_id: device.device_id(),
        device_generation: device.generation(),
    };
    let expected_head = app.store().local_sources().head(selector).unwrap();
    let payload = PrivateRelationshipPolicyPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        policy_kind: PrivateRelationshipPolicyCode::BLOCK,
        operation_parents: PrivateOperationParents::new(Vec::new()).unwrap(),
        relationship_parents: PrivateRelationshipParents::new(vec![request]).unwrap(),
        body: PrivateRelationshipPolicyBody::new(
            encode_canonical_body(&ContactBlocked {
                ext: Default::default(),
                version: WireVersion::new(),
                peer_account: fixture.peer.account_id(),
                request_id: None,
            })
            .unwrap(),
        )
        .unwrap(),
    };
    let operation = super::sign_policy_operation(
        &device,
        manifest.manifest_id,
        &descriptor,
        expected_head,
        &payload,
        created_at_ms,
    )
    .unwrap();
    let authored = operation.clone();
    app.local_documents()
        .publish_at_governance_frontier(
            &authored,
            expected_head,
            manifest.id_body.governance_heads.as_slice(),
            descriptor,
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    operation.unsigned.operation_id
}

/// Plan slice S40b (review m5): with two blocks standing at once -- one per
/// device -- an unblock lifts both, and returns only once the contact is
/// blocked no more.
#[tokio::test]
async fn unblock_lifts_every_block_that_stands() {
    let fixture = AcceptedFixture::new();
    let (local, peer) = (fixture.local.account_id(), fixture.peer.account_id());
    let app = &fixture.app;
    let request = authored_friend_request(&fixture.peer, &fixture.local).node;
    let first = app
        .friend_private_decisions()
        .block(&fixture.local.devices[0], peer, 3_500)
        .unwrap();
    let second = publish_concurrent_block(&fixture, request, 3_550);
    assert_eq!(contact_state(app, local, peer), Some(ContactState::BLOCKED));

    let unblocked = app
        .friend_private_decisions()
        .unblock(&fixture.local.devices[0], peer, 3_600)
        .unwrap();
    let lifted: BTreeSet<OperationId> = unblocked
        .unblocked
        .iter()
        .map(|(_, block)| *block)
        .collect();
    assert_eq!(lifted, BTreeSet::from([first.operation_id, second]));
    assert_eq!(contact_state(app, local, peer), None);
    assert!(!blocked_accounts_for_tests(app).contains(&peer));
}

fn share_decision_entries(app: &HubApp, account: AccountId) -> usize {
    app.store()
        .message_archive()
        .history_page(account, 0, 64, 1 << 20)
        .unwrap()
        .entries
        .iter()
        .filter(|entry| {
            matches!(
                entry,
                hub_store::MessageArchiveHistoryEntry::ShareDecision { .. }
            )
        })
        .count()
}

/// #182: a block another device of this account published ends the pair's share handshake
/// here too, when the blocked peer's owed friendships are processed.
#[test]
fn a_siblings_block_removes_every_share_row_here() {
    let fixture = AcceptedFixture::new();
    let (local, peer) = (fixture.local.account_id(), fixture.peer.account_id());
    let app = &fixture.app;
    let request_id = [0x62; 16];
    let incoming = |state| hub_store::IncomingShare {
        account_id: local,
        peer_account_id: peer,
        request_id,
        days: 7,
        requester_device_id: fixture.peer.devices[0].device_id(),
        requester_device_generation: fixture.peer.devices[0].generation(),
        received_at_ms: 2_900,
        state,
        decided_at_ms: None,
        grant_expires_at_ms: None,
    };
    app.store()
        .put_dm_history_share_incoming(&incoming(hub_store::IncomingShareState::Pending))
        .unwrap();
    app.store()
        .put_dm_history_share_outgoing(&hub_store::OutgoingShare {
            account_id: local,
            peer_account_id: peer,
            request_id,
            days: 7,
            asked_at_ms: 2_900,
            state: hub_store::OutgoingShareState::Asked,
            grant: None,
            server_device_id: None,
            cursor: None,
            imported: 0,
            estimate: None,
        })
        .unwrap();
    crate::dm_history_share::decline(app, local, peer, request_id, 3_000).unwrap();
    app.store()
        .put_dm_history_share_incoming(&incoming(hub_store::IncomingShareState::Pending))
        .unwrap();
    assert_eq!(share_decision_entries(app, local), 1);
    assert_eq!(
        app.store().dm_history_share_pending(local).unwrap().len(),
        1
    );

    assert!(
        crate::dm_history_share::contact_is_friend(app, local, peer).unwrap(),
        "the accepted contact passes the share gate before the block"
    );
    let request = authored_friend_request(&fixture.peer, &fixture.local).node;
    publish_concurrent_block(&fixture, request, 3_550);
    assert_eq!(contact_state(app, local, peer), Some(ContactState::BLOCKED));
    assert!(
        !crate::dm_history_share::contact_is_friend(app, local, peer).unwrap(),
        "a blocked peer fails the share gate that hides its rows"
    );
    app.install_local_hub_card(&fixture.local.card(), 2_502)
        .unwrap();
    let (view, _) = app.friend_view(local, crate::SettleWait::Wait).unwrap();
    let heads = crate::relationship_authoring::relationship_heads_by_peer(view.checkpoint(), local);
    app.friend_private_decisions()
        .author_owed_friendships_in_view(
            &fixture.local.device(0),
            view.checkpoint(),
            &heads,
            &[peer],
            3_600,
        )
        .unwrap();

    assert!(
        app.store()
            .dm_history_share_incoming(local, peer)
            .unwrap()
            .is_none()
    );
    assert!(
        app.store()
            .dm_history_share_outgoing(local, peer)
            .unwrap()
            .is_none()
    );
    assert!(
        app.store()
            .dm_history_share_pending(local)
            .unwrap()
            .is_empty()
    );
    assert_eq!(share_decision_entries(app, local), 0);
}

/// Plan slice S40b (review m6): a block names every request event of the
/// pair, including the peer's request and the local account's own later node,
/// rather than only the contact's current requested node.
#[tokio::test]
async fn a_block_names_every_request_of_the_pair() {
    let fixture = AcceptedFixture::new();
    let (local, peer) = (fixture.local.account_id(), fixture.peer.account_id());
    let app = &fixture.app;
    let original = authored_friend_request(&fixture.peer, &fixture.local).node;
    let decisions = app.friend_private_decisions();
    let device = &fixture.local.devices[0];
    decisions.block(device, peer, 3_500).unwrap();
    decisions.unblock(device, peer, 3_600).unwrap();
    let renewed = app
        .friend_authoring()
        .request(
            fixture.local.device(0),
            app.current_manifest_authority(local).unwrap(),
            &fixture.local.card(),
            &fixture.peer.card(),
            FriendDisplayName::new("Local".to_owned()).unwrap(),
            3_700,
            &mut PatternEntropy(171),
        )
        .unwrap()
        .node;

    let view = app.current_view(local).unwrap();
    let named = super::pair_request_events(app, local, peer, &view, Some(renewed)).unwrap();
    assert!(named.contains(&original), "the peer's request is not named");
    assert!(
        named.contains(&renewed),
        "the local account's request is not named"
    );
    assert!(named.is_sorted(), "a policy's parents are sorted");

    decisions.block(device, peer, 3_800).unwrap();
    decisions.unblock(device, peer, 3_900).unwrap();
    assert_eq!(contact_state(app, local, peer), None);
}

/// Plan slice S40b: a lane holding more requests than a block may name
/// never crowds out another lane's latest request -- the crossing request
/// the peer may have accepted -- nor the winner.
#[test]
fn a_crowded_lane_leaves_the_crossing_request_named() {
    let id = |byte: u8| RelationshipEventId::from_bytes([byte; 32]);
    let crowded: Vec<RelationshipEventId> = (1..=40).rev().map(id).collect();
    let crossing = vec![id(200)];
    let winner = id(100);

    let named = super::block_request_parents(Some(winner), &[crowded.clone(), crossing]);
    assert_eq!(named.len(), hub_core::limits::RELATIONSHIP_CAUSAL_PARENTS);
    assert!(
        named.contains(&id(200)),
        "the crossing request was crowded out"
    );
    assert!(named.contains(&winner), "the winner was crowded out");
    assert!(
        named.contains(&id(40)),
        "the crowded lane lost its latest request"
    );
    assert!(named.is_sorted(), "a policy's parents are sorted");
    assert_eq!(
        named,
        super::block_request_parents(Some(winner), &[crowded, vec![id(200)]]),
        "the choice is deterministic"
    );
}

fn install_initial_account(
    app: &HubApp,
    account: &AccountFixture,
    mnemonic_words: &str,
    marker: u8,
) {
    let mnemonic = AccountMnemonic::import(mnemonic_words).unwrap();
    let password = VaultPassword::new("relationship-lifecycle-test");
    let mut entropy = PatternEntropy(marker.wrapping_add(80));
    let root_vault = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
    let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(20); 32]);
    let device_vault = VaultRecord::seal_device_password(
        account.account_id(),
        &account.devices[0],
        &endpoint_secret,
        &password,
        &mut entropy,
    )
    .unwrap();
    app.store()
        .install_initial_identity(
            &InitialIdentity::new(root_vault, device_vault, account.governance[0].clone()).unwrap(),
        )
        .unwrap();
    let first = account.governance[0].unsigned.governance_op_id;
    for authorization in account.governance.iter().skip(1) {
        app.store()
            .governance()
            .append(authorization, &[first])
            .unwrap();
    }
    install_manifest(app, account);
    let descriptor = AccountDocumentDescriptor::account_core(account.account_id()).unwrap();
    app.rebuild_account(account.account_id(), std::slice::from_ref(&descriptor.body))
        .unwrap();
    app.rebuild_account_view(account.account_id()).unwrap();
    crate::friend_test_support::install_local(
        app,
        &mnemonic,
        &account.devices[0],
        &account.governance,
    );
}

fn install_replica_account(
    app: &HubApp,
    account: &AccountFixture,
    descriptor: &AccountDocumentDescriptor,
) {
    let mut frontier = Vec::new();
    for authorization in &account.governance {
        frontier = app
            .store()
            .governance()
            .append(authorization, &frontier)
            .unwrap();
    }
    install_manifest(app, account);
    app.rebuild_account(account.account_id(), std::slice::from_ref(&descriptor.body))
        .unwrap();
    app.rebuild_account_view(account.account_id()).unwrap();
}

fn install_manifest(app: &HubApp, account: &AccountFixture) {
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(
            &account.proof.manifest.decode().unwrap(),
            account.proof.governance_operations.as_slice(),
        )
        .unwrap();
    app.persist_validated_manifest(
        &catalog,
        account.proof.manifest.decode().unwrap().manifest_id,
    )
    .unwrap();
}

/// R2/NET-10: an expired stranger's request leaves nothing behind -- no live or retired peer
/// slot, no relationship document, no usage -- however many strangers expire.
#[test]
fn an_expired_stranger_request_leaves_no_trace() {
    let pending = AcceptedFixture::with_pending_request(true);
    let account = pending.local.account_id();
    let peer = pending.peer.account_id();
    let store = pending.app.store();
    let before = store.relationships().usage(account).unwrap();
    let (_, created_at) = pending
        .app
        .friend_private_decisions()
        .unanswered_request_created_at(account, peer)
        .unwrap()
        .expect("the request waits");
    assert_eq!(
        pending
            .app
            .friend_private_decisions()
            .expire_unanswered_requests(
                &pending.local.device(0),
                created_at + crate::friend_private_decision::UNANSWERED_REQUEST_LIFETIME_MS,
            )
            .unwrap(),
        1
    );
    let after = store.relationships().usage(account).unwrap();
    assert!(
        store
            .relationships()
            .retired_incarnations(account, peer)
            .unwrap()
            .is_empty(),
        "nothing retired"
    );
    assert_eq!(
        after.peer_reservation_count + 1,
        before.peer_reservation_count,
        "the stranger's live slot is free"
    );
    assert_eq!(
        after.materialized_document_count + 1,
        before.materialized_document_count
    );
    assert!(after.record_count < before.record_count);
    assert!(after.event_count < before.event_count);
    assert!(
        store
            .mailbox()
            .load_control_authority(account, peer)
            .unwrap()
            .is_none(),
        "the stranger's authority rows leave the shared control pool"
    );
    assert_eq!(
        pending
            .app
            .action_projection(account)
            .unwrap()
            .0
            .pending_inbound_slots(),
        0
    );
    store.audit_relationships_for_tests().unwrap();
}

/// REL-2 (hostile review): a stranger that asks and withdraws its own request leaves an ended
/// pair holding nothing of this account's. Retiring it is forgetting it: no RETIRE is signed
/// into this account's source and the retired set does not grow, however often it repeats.
#[test]
fn a_withdrawn_strangers_pair_is_forgotten_never_retired() {
    use hub_core::{
        bounded::BoundedBytes,
        codec::encode_canonical_body,
        relationship::{
            RelationshipCausalParents, RelationshipEventIdBody, RelationshipEventIdExtensions,
            RelationshipEventUnsigned, RelationshipRequestWithdrawn, derive_relationship_event_id,
        },
        relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
        wire::RelationshipEventKind,
    };
    let pending = AcceptedFixture::with_pending_request(true);
    let account = pending.local.account_id();
    let peer = pending.peer.account_id();
    let node = held_records(&pending.app, account, peer)
        .into_iter()
        .find(|record| record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST)
        .unwrap();
    let node_id = node.event_id.unwrap();
    let (request, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
        hub_core::mailbox::request::RequestPlain,
    >(node.value.as_slice())
    .unwrap();
    let device = pending.peer.device(0);
    let selected = RelationshipRequestWithdrawn {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: hub_core::ids::FriendRequestId::from_bytes(request.request_id),
        peer_account: account,
        requested_event_id: node_id,
    };
    let id_body = RelationshipEventIdBody {
        ext: RelationshipEventIdExtensions::at(node_id, 0, None),
        version: WireVersion::new(),
        account_id: peer,
        peer_account: account,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: pending.peer.proof.manifest.decode().unwrap().manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(vec![node_id]).unwrap(),
        created_at_ms: 2_100,
        event_kind: RelationshipEventKind::REQUEST_WITHDRAWN,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    let withdrawal = device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    assert!(
        pending
            .app
            .adopt_relationship_records(
                account,
                peer,
                &[RelationshipDocumentRecord::relationship_event(&withdrawal).unwrap()],
            )
            .unwrap()
    );
    assert_eq!(
        contact_state(&pending.app, account, peer),
        None,
        "the pair ended"
    );
    let selector = SourceSelector {
        account_id: account,
        device_id: pending.local.device(0).device_id(),
        device_generation: pending.local.device(0).generation(),
    };
    let head = pending.app.store().local_sources().head(selector).unwrap();
    assert_eq!(
        pending
            .app
            .friend_private_decisions()
            .forget_or_retire_ended(&pending.local.device(0), peer, 2_200)
            .unwrap(),
        None,
        "a stranger's ended pair is forgotten, not retired"
    );
    let store = pending.app.store();
    assert_eq!(
        store.local_sources().head(selector).unwrap(),
        head,
        "nothing signed"
    );
    assert!(
        store
            .relationships()
            .retired_incarnations(account, peer)
            .unwrap()
            .is_empty()
    );
    assert!(
        held_records(&pending.app, account, peer).is_empty(),
        "the pair is forgotten"
    );
    store.audit_relationships_for_tests().unwrap();
}

/// A stranger's pending pair this device learns only from a sibling takes its own arrival
/// here, so this device's 30-day expiry reaches it: a sibling's forgetting never syncs.
#[test]
fn a_stranger_request_synced_from_a_sibling_expires_here_too() {
    let pending = AcceptedFixture::with_pending_request(true);
    let account = pending.local.account_id();
    let peer = pending.peer.account_id();
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(
        hub_core::document::RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: account,
            peer_account: peer,
            generation: 1,
        },
    )
    .unwrap();
    let snapshot = pending
        .app
        .store()
        .documents()
        .get_relationship(&descriptor)
        .unwrap()
        .expect("the sibling holds the pending pair");
    let records =
        hub_viewbase::RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)
            .unwrap()
            .records()
            .unwrap();
    let (_directory, replica) = pending.install_second_device_app();
    replica
        .store()
        .peer_governance()
        .merge_verified_closure(account, peer, &pending.peer.governance)
        .unwrap();
    install_manifest(&replica, &pending.peer);
    // Sibling sync reserves the catalog's pairs first, then their documents arrive.
    replica
        .store()
        .relationships()
        .reserve_sibling_catalog(
            account,
            &[hub_core::device_catalog::CatalogEntry {
                version: hub_core::wire::WireVersion::new(),
                document_id: descriptor.document_id,
                descriptor: hub_core::document::SyncDocumentDescriptor::relationship(
                    descriptor.id_body.clone(),
                ),
                heads: hub_core::bounded::BoundedVec::new(snapshot.heads.clone()).unwrap(),
            }],
        )
        .unwrap();
    replica.rebuild_account_view(account).unwrap();
    assert!(
        replica
            .adopt_relationship_records(account, peer, &records)
            .unwrap()
    );
    let arrivals = replica
        .store()
        .relationships()
        .oldest_pending_inbound(account, None, 128)
        .unwrap();
    assert!(
        arrivals
            .entries
            .iter()
            .any(|entry| entry.peer_account == peer),
        "the synced pending pair has its own arrival here"
    );
    assert!(
        replica
            .friend_private_decisions()
            .unanswered_request_created_at(account, peer)
            .unwrap()
            .is_some(),
        "the synced request waits here"
    );
    // The expiry sweep walks exactly these arrivals and forgets a stranger's pair whole (the
    // fixture's replica holds no local identity to run the sweep itself).
    let before = replica.store().relationships().usage(account).unwrap();
    assert!(
        replica
            .store()
            .relationships()
            .forget_stranger_pair(account, peer)
            .unwrap()
    );
    let after = replica.store().relationships().usage(account).unwrap();
    assert_eq!(
        after.peer_reservation_count + 1,
        before.peer_reservation_count
    );
    assert!(
        replica
            .store()
            .relationships()
            .retired_incarnations(account, peer)
            .unwrap()
            .is_empty()
    );
    replica.store().audit_relationships_for_tests().unwrap();
}

fn arrivals(app: &HubApp, account: AccountId) -> Vec<AccountId> {
    let mut peers = Vec::new();
    let mut after = None;
    loop {
        let page = app
            .store()
            .relationships()
            .oldest_pending_inbound(account, after, 128)
            .unwrap();
        peers.extend(page.entries.iter().map(|entry| entry.peer_account));
        match page.next_sequence {
            Some(next) => after = Some(next),
            None => return peers,
        }
    }
}

/// Never brick: an accepted request leaves the window in the same write, so a lifetime of
/// request-and-accept cycles never fills it with answered pairs.
#[test]
fn an_accepted_request_leaves_the_window() {
    let accepted = AcceptedFixture::new();
    let account = accepted.local.account_id();
    let peer = accepted.peer.account_id();
    assert!(
        !arrivals(&accepted.app, account).contains(&peer),
        "the answered pair keeps no arrival row"
    );
}

/// A sibling's stranger pair learned past a full window: this device drops the hot source's
/// newest request in the same write, so its window never holds the union of both devices'.
#[test]
fn a_stranger_pair_learned_past_a_full_window_keeps_the_window() {
    let pending = AcceptedFixture::with_pending_request(true);
    let account = pending.local.account_id();
    let peer = pending.peer.account_id();
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(
        hub_core::document::RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: account,
            peer_account: peer,
            generation: 1,
        },
    )
    .unwrap();
    let snapshot = pending
        .app
        .store()
        .documents()
        .get_relationship(&descriptor)
        .unwrap()
        .unwrap();
    let records =
        hub_viewbase::RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)
            .unwrap()
            .records()
            .unwrap();
    let (_directory, replica) = pending.install_second_device_app();
    replica
        .store()
        .peer_governance()
        .merge_verified_closure(account, peer, &pending.peer.governance)
        .unwrap();
    install_manifest(&replica, &pending.peer);
    let window = hub_core::limits::MAX_PENDING_INBOUND_REQUESTS;
    replica
        .store()
        .relationships()
        .insert_arrivals_for_test(account, window as u32, [0x77; 32])
        .unwrap();
    replica
        .store()
        .relationships()
        .reserve_sibling_catalog(
            account,
            &[hub_core::device_catalog::CatalogEntry {
                version: hub_core::wire::WireVersion::new(),
                document_id: descriptor.document_id,
                descriptor: hub_core::document::SyncDocumentDescriptor::relationship(
                    descriptor.id_body.clone(),
                ),
                heads: hub_core::bounded::BoundedVec::new(snapshot.heads.clone()).unwrap(),
            }],
        )
        .unwrap();
    replica.rebuild_account_view(account).unwrap();
    assert!(
        replica
            .adopt_relationship_records(account, peer, &records)
            .unwrap()
    );
    let after = arrivals(&replica, account);
    assert_eq!(
        after.len(),
        window,
        "the window holds no more than its size"
    );
    assert!(after.contains(&peer), "the learned pair keeps its place");
}

/// An expiring stranger pair held by a publication just now is tried again on the next
/// sweep -- never ignored and retired -- and forgotten whole once free.
#[test]
fn an_expiring_stranger_pair_under_a_gate_waits_for_the_next_sweep() {
    let pending = AcceptedFixture::with_pending_request(true);
    let account = pending.local.account_id();
    let peer = pending.peer.account_id();
    let decisions = pending.app.friend_private_decisions();
    let (_, created_at) = decisions
        .unanswered_request_created_at(account, peer)
        .unwrap()
        .unwrap();
    let due = created_at + crate::friend_private_decision::UNANSWERED_REQUEST_LIFETIME_MS;
    let store = pending.app.store();
    store
        .relationships()
        .publication_gate_for_test(account, peer, true)
        .unwrap();
    assert_eq!(
        decisions
            .expire_unanswered_requests(&pending.local.device(0), due)
            .unwrap(),
        0
    );
    assert!(
        store
            .relationships()
            .retired_incarnations(account, peer)
            .unwrap()
            .is_empty(),
        "no ignore and retire was signed"
    );
    assert!(
        store
            .relationships()
            .is_stranger_pair(account, peer)
            .unwrap()
    );
    store
        .relationships()
        .publication_gate_for_test(account, peer, false)
        .unwrap();
    assert_eq!(
        decisions
            .expire_unanswered_requests(&pending.local.device(0), due)
            .unwrap(),
        1
    );
    assert!(
        !store
            .relationships()
            .is_stranger_pair(account, peer)
            .unwrap()
    );
    assert!(
        store
            .relationships()
            .retired_incarnations(account, peer)
            .unwrap()
            .is_empty()
    );
}

/// R1/A2: a stranger's request evicted from a full window for a newcomer leaves nothing
/// behind: no live peer slot it can never give back, no document, no evicted marker.
#[test]
fn an_evicted_stranger_request_leaves_no_trace() {
    let pending = AcceptedFixture::with_pending_request(true);
    let account = pending.local.account_id();
    let peer = pending.peer.account_id();
    let store = pending.app.store();
    // An older request from the same source makes it the hot one; the real pending request
    // is that source's newest, so it is the one evicted.
    store
        .relationships()
        .insert_older_inbound_for_test(account, AccountId::from_bytes([0xE1; 32]), peer)
        .unwrap();
    let before = store.relationships().usage(account).unwrap();
    assert!(
        pending
            .app
            .friend_private_decisions()
            .evict_newest_pending_for_incoming(AccountId::from_bytes([0xF4; 32]))
            .unwrap()
    );
    let after = store.relationships().usage(account).unwrap();
    assert_eq!(
        after.peer_reservation_count + 1,
        before.peer_reservation_count,
        "the evicted stranger keeps no live slot"
    );
    assert!(
        store
            .relationships()
            .retired_incarnations(account, peer)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .relationships()
            .evicted_inbound_request(account, peer)
            .unwrap(),
        None,
        "no evicted marker stays"
    );
    assert!(
        pending
            .app
            .friend_private_decisions()
            .unanswered_request_created_at(account, peer)
            .unwrap()
            .is_none()
    );
    store.audit_relationships_for_tests().unwrap();
}

/// Decision 2026-11-22: a stranger's request left unanswered for a month expires on its own,
/// freeing its pending slot; one inside its lifetime stays.
#[test]
fn an_unanswered_request_expires_after_its_lifetime() {
    let pending = AcceptedFixture::with_pending_request(true);
    let account = pending.local.account_id();
    let peer = pending.peer.account_id();
    let decisions = pending.app.friend_private_decisions();
    let (_, created_at) = decisions
        .unanswered_request_created_at(account, peer)
        .unwrap()
        .expect("the request waits");
    let device = pending.local.device(0);
    let lifetime = crate::friend_private_decision::UNANSWERED_REQUEST_LIFETIME_MS;
    assert_eq!(
        decisions
            .expire_unanswered_requests(&device, created_at + lifetime - 1)
            .unwrap(),
        0
    );
    assert_eq!(
        pending
            .app
            .action_projection(account)
            .unwrap()
            .0
            .pending_inbound_slots(),
        1
    );
    assert_eq!(
        decisions
            .expire_unanswered_requests(&device, created_at + lifetime)
            .unwrap(),
        1
    );
    assert_eq!(
        pending
            .app
            .action_projection(account)
            .unwrap()
            .0
            .pending_inbound_slots(),
        0
    );
}
