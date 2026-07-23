use std::collections::BTreeMap;

use hub_core::{
    bounded::BoundedVec,
    device_catalog::{
        CatalogIdBody, CatalogPageUnsigned, CatalogRequestUnsigned, derive_catalog_id,
    },
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, AccountViewCheckpointId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    manifest::{
        DeviceManifest, DirectAddresses, RelayUrls, TransportBinding, TransportBindingUnsigned,
    },
    manifest_refresh::{
        AssembledManifestRefreshClosure, ManifestRefreshClosureIdBody,
        ManifestRefreshEvidenceEntry, ManifestRefreshEvidenceSetHashBody, ManifestRefreshRequest,
        ManifestRefreshRequestUnsigned, derive_manifest_refresh_envelope_digest,
        derive_manifest_refresh_evidence_set_hash, derive_manifest_refresh_route_hash,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
    },
    wire::{
        CatalogRequestNonce, FriendSubmissionSecret, ManifestRefreshRequestNonce,
        PairingTranscriptDigest, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey, verify_hub_card,
};
use hub_viewbase::{GovernanceAuthoritySnapshot, ManifestCatalog, ValidatedManifest};
use redb::{ReadableDatabase, ReadableTable, TableDefinition};

use super::*;
use crate::{
    PairingBootstrapSnapshot, PairingBootstrapStage, PairingCatchUpEvidence, PairingReadyState,
    PairingWriterAuthority, TransportBindingInstallOutcome, schema,
};

const REQUESTER_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([31; 32]);
const RESPONDER_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([32; 32]);
const DYNAMIC_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([33; 32]);
const CONFLICT_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([34; 32]);

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    requester: DeviceKeyBundle,
    responder: DeviceKeyBundle,
    initial_governance: Vec<RootGovernanceEnvelope>,
    target_governance: Vec<RootGovernanceEnvelope>,
    initial_manifest: DeviceManifest,
    target_manifest: DeviceManifest,
    initial_responder: TransportBinding,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::generate(&mut PatternEntropy(1))
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let requester = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let responder = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let added = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
        let mailbox = MailboxInboxId::from_bytes([40; 32]);
        let responder_binding = binding(&root, &responder, RESPONDER_ENDPOINT, 1);
        let authorize_responder = root
            .authorize_device(
                &responder,
                responder_binding.clone(),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authorize_requester = root
            .authorize_device(
                &requester,
                binding(&root, &requester, REQUESTER_ENDPOINT, 1),
                mailbox,
                GovernanceRefs::new(vec![authorize_responder.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let authorize_added = root
            .authorize_device(
                &added,
                binding(&root, &added, IrohEndpointId::from_bytes([35; 32]), 1),
                mailbox,
                GovernanceRefs::new(vec![authorize_requester.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        let initial_governance = vec![authorize_responder, authorize_requester];
        let mut target_governance = initial_governance.clone();
        target_governance.push(authorize_added);
        let initial_manifest = authority(&initial_governance).manifest().clone();
        let target_manifest = authority(&target_governance).manifest().clone();
        Self {
            root,
            requester,
            responder,
            initial_governance,
            target_governance,
            initial_manifest,
            target_manifest,
            initial_responder: responder_binding,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn setup(&self, store: &Store) {
        let authority = authority(&self.initial_governance);
        store
            .governance()
            .merge_closure(
                &self.initial_governance,
                self.initial_manifest.id_body.governance_heads.as_slice(),
            )
            .unwrap();
        let validated = validated(&self.initial_governance);
        assert_eq!(
            store.manifests().put_trusted(&validated).unwrap(),
            ManifestPutOutcome::Inserted
        );
        for entry in self.initial_manifest.id_body.active_devices.as_slice() {
            store
                .transport_bindings()
                .reconcile_baseline(&authority, entry.device_id, entry.device_generation)
                .unwrap();
        }
        let initial_card = self.card(self.initial_responder.clone(), &self.initial_manifest, 1);
        let verified = verify_hub_card(&initial_card, &self.initial_manifest).unwrap();
        store
            .hub_cards()
            .put_current_local_route(&validated, &verified, 1)
            .unwrap();
        install_ready_writer(store, self);
        put_checkpoint_bytes(store, &[9, 8, 7, 6]);
    }

    fn case(&self, endpoint: IrohEndpointId, addressing_generation: u32) -> AdoptionCase {
        self.case_with_requester_endpoint(endpoint, addressing_generation, REQUESTER_ENDPOINT)
    }

    fn case_with_requester_endpoint(
        &self,
        endpoint: IrohEndpointId,
        addressing_generation: u32,
        requester_endpoint: IrohEndpointId,
    ) -> AdoptionCase {
        let advertised = binding(&self.root, &self.responder, endpoint, addressing_generation);
        let route_card = self.card(advertised, &self.target_manifest, 2);
        let mut envelopes = self.target_governance.clone();
        envelopes.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let evidence = ManifestRefreshEvidenceSetHashBody::new(
            self.account_id(),
            envelopes
                .iter()
                .map(|envelope| ManifestRefreshEvidenceEntry {
                    governance_op_id: envelope.unsigned.governance_op_id,
                    envelope_digest: derive_manifest_refresh_envelope_digest(envelope).unwrap(),
                })
                .collect(),
        )
        .unwrap();
        let refresh = AssembledManifestRefreshClosure {
            closure: ManifestRefreshClosureIdBody {
                version: WireVersion::new(),
                responder_account: self.account_id(),
                target_manifest_id: self.target_manifest.manifest_id,
                target_governance_heads: self.target_manifest.id_body.governance_heads.clone(),
                evidence_set_hash: derive_manifest_refresh_evidence_set_hash(&evidence).unwrap(),
                route_hash: derive_manifest_refresh_route_hash(&route_card).unwrap(),
                record_count: envelopes.len() as u64,
            },
            envelopes,
            route_card,
        };
        let request = self
            .requester
            .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
                version: WireVersion::new(),
                requester_account: self.account_id(),
                requester_device_id: self.requester.device_id(),
                requester_device_generation: self.requester.generation(),
                requester_manifest_id: self.initial_manifest.manifest_id,
                initiator_endpoint_id: requester_endpoint,
                responder_account: self.account_id(),
                responder_device_id: self.responder.device_id(),
                responder_device_generation: self.responder.generation(),
                responder_endpoint_id: endpoint,
                request_nonce: ManifestRefreshRequestNonce::from_bytes([44; 32]),
                limit: 512,
            })
            .unwrap();
        AdoptionCase { request, refresh }
    }

    fn card(
        &self,
        transport_binding: TransportBinding,
        manifest: &DeviceManifest,
        rotation_epoch: u32,
    ) -> HubCard {
        self.responder
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: self.account_id(),
                rotation_epoch,
                signer_device_id: self.responder.device_id(),
                signer_device_generation: self.responder.generation(),
                signer_public_key: self.responder.signing_key().public_key(),
                transport_binding,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([80; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([81; 16]),
            })
            .unwrap()
    }

    fn requester_token(&self, store: &Store) -> TransportBindingCommitToken {
        store
            .transport_bindings()
            .commit_token(
                selector(self.account_id(), &self.requester),
                REQUESTER_ENDPOINT,
                1,
            )
            .unwrap()
    }

    fn catch_up_evidence(&self, bundle: &PairingBootstrapBundle) -> PairingCatchUpEvidence {
        let catalog = empty_catalog(self.account_id());
        let catalog_id = derive_catalog_id(&catalog).unwrap();
        let request = self
            .requester
            .sign_catalog_request(CatalogRequestUnsigned {
                version: WireVersion::new(),
                account_id: self.account_id(),
                requester_device_id: self.requester.device_id(),
                requester_device_generation: self.requester.generation(),
                requester_manifest_id: self.initial_manifest.manifest_id,
                initiator_endpoint_id: REQUESTER_ENDPOINT,
                responder_endpoint_id: RESPONDER_ENDPOINT,
                request_nonce: CatalogRequestNonce::from_bytes([55; 32]),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                limit: bundle.catch_up.document_catalog_page_records,
            })
            .unwrap();
        let page = self
            .responder
            .sign_catalog_page(CatalogPageUnsigned {
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                account_id: self.account_id(),
                responder_device_id: self.responder.device_id(),
                responder_device_generation: self.responder.generation(),
                responder_manifest_id: self.initial_manifest.manifest_id,
                initiator_endpoint_id: REQUESTER_ENDPOINT,
                responder_endpoint_id: RESPONDER_ENDPOINT,
                catalog_id,
                page_index: 0,
                entries: BoundedVec::new(Vec::new()).unwrap(),
                manifests: BoundedVec::new(Vec::new()).unwrap(),
                hub_cards: BoundedVec::new(Vec::new()).unwrap(),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                next_cursor: None,
                next_manifest_cursor: None,
                next_hub_card_cursor: None,
                complete: true,
            })
            .unwrap();
        PairingCatchUpEvidence {
            version: WireVersion::new(),
            request,
            pages: vec![page],
        }
    }
}

struct AdoptionCase {
    request: ManifestRefreshRequest,
    refresh: AssembledManifestRefreshClosure,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RawState {
    governance: BTreeMap<Vec<u8>, Vec<u8>>,
    governance_frontier: BTreeMap<Vec<u8>, Vec<u8>>,
    manifests: BTreeMap<Vec<u8>, Vec<u8>>,
    manifest_state: BTreeMap<Vec<u8>, Vec<u8>>,
    pairing: BTreeMap<Vec<u8>, Vec<u8>>,
    pairing_state: BTreeMap<Vec<u8>, Vec<u8>>,
    transport: BTreeMap<Vec<u8>, Vec<u8>>,
    routes: BTreeMap<Vec<u8>, Vec<u8>>,
    grace: BTreeMap<Vec<u8>, Vec<u8>>,
    route_current: BTreeMap<Vec<u8>, Vec<u8>>,
    checkpoints: BTreeMap<Vec<u8>, Vec<u8>>,
}

#[test]
fn dynamic_responder_binding_adopts_atomically_and_installs_route() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.setup(&store);
    let case = fixture.case(DYNAMIC_ENDPOINT, 2);
    let token = fixture.requester_token(&store);
    let before = raw_state(&store);
    let revision = transport_revision(&before);

    let result = store
        .adopt_same_account_manifest(&case.request, &token, &case.refresh, 2)
        .unwrap();
    let after = raw_state(&store);

    assert_eq!(result.governance, GovernanceDeltaApplyOutcome::Applied);
    assert_eq!(result.manifest, ManifestPutOutcome::Inserted);
    assert_eq!(result.writer, PairingWriterManifestOutcome::Advanced);
    assert_eq!(
        result.transport.responder_outcome.outcome,
        SameAccountTransportRowOutcome::Updated
    );
    assert!(matches!(
        result.route,
        SameAccountRouteOutcome::Installed(HubCardPutOutcome::Updated)
    ));
    assert!(result.changed);
    assert_eq!(transport_revision(&after), revision + 1);
    assert_ne!(after.governance, before.governance);
    assert_ne!(after.manifests, before.manifests);
    assert_ne!(after.pairing, before.pairing);
    assert_ne!(after.transport, before.transport);
    assert_ne!(after.routes, before.routes);
    assert!(after.checkpoints.is_empty());
    assert_eq!(
        store
            .transport_bindings()
            .get(selector(fixture.account_id(), &fixture.responder))
            .unwrap()
            .unwrap()
            .unsigned
            .iroh_endpoint_id,
        DYNAMIC_ENDPOINT
    );
    assert_eq!(
        store
            .hub_cards()
            .mailbox_poll_routes(fixture.account_id(), 2)
            .unwrap()
            .unwrap()
            .current()
            .unsigned
            .transport_binding
            .unsigned
            .iroh_endpoint_id,
        DYNAMIC_ENDPOINT
    );
}

#[test]
fn requester_binding_rotation_after_prepare_has_no_effects() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.setup(&store);
    let case = fixture.case(DYNAMIC_ENDPOINT, 2);
    let token = fixture.requester_token(&store);
    let prepared =
        prepare_same_account_manifest_adoption(&store, &case.request, &token, &case.refresh, 2)
            .unwrap();
    let initial_authority = authority(&fixture.initial_governance);
    let rotated = binding(
        &fixture.root,
        &fixture.requester,
        IrohEndpointId::from_bytes([36; 32]),
        2,
    );
    assert!(matches!(
        store
            .transport_bindings()
            .install_update(&initial_authority, &rotated)
            .unwrap(),
        TransportBindingInstallOutcome::Updated
    ));
    let after_rotation = raw_state(&store);

    assert!(apply_prepared_same_account_manifest_adoption(&store, &prepared, false).is_err());
    assert_eq!(raw_state(&store), after_rotation);
}

#[test]
fn newer_selected_requester_binding_authorizes_old_manifest_member() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.setup(&store);
    let newer_endpoint = IrohEndpointId::from_bytes([36; 32]);
    let initial_authority = authority(&fixture.initial_governance);
    let newer = binding(&fixture.root, &fixture.requester, newer_endpoint, 2);
    assert_eq!(
        store
            .transport_bindings()
            .install_update(&initial_authority, &newer)
            .unwrap(),
        TransportBindingInstallOutcome::Updated
    );
    let token = store
        .transport_bindings()
        .commit_token(
            selector(fixture.account_id(), &fixture.requester),
            newer_endpoint,
            2,
        )
        .unwrap();
    let case = fixture.case_with_requester_endpoint(DYNAMIC_ENDPOINT, 2, newer_endpoint);

    let result = store
        .adopt_same_account_manifest(&case.request, &token, &case.refresh, 2)
        .unwrap();

    assert!(result.changed);
    assert_eq!(result.governance, GovernanceDeltaApplyOutcome::Applied);
    assert_eq!(
        store
            .transport_bindings()
            .get(selector(fixture.account_id(), &fixture.requester))
            .unwrap()
            .unwrap(),
        newer
    );
}

#[test]
fn equal_responder_binding_conflict_commits_authority_and_removes_route() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.setup(&store);
    let case = fixture.case(CONFLICT_ENDPOINT, 1);
    let token = fixture.requester_token(&store);

    let result = store
        .adopt_same_account_manifest(&case.request, &token, &case.refresh, 2)
        .unwrap();
    let state = raw_state(&store);

    assert_eq!(result.governance, GovernanceDeltaApplyOutcome::Applied);
    assert_eq!(result.manifest, ManifestPutOutcome::Inserted);
    assert_eq!(result.writer, PairingWriterManifestOutcome::Advanced);
    assert_eq!(
        result.transport.responder_outcome.outcome,
        SameAccountTransportRowOutcome::Conflicted
    );
    assert!(!result.transport.conflicts.is_empty());
    assert_eq!(result.route, SameAccountRouteOutcome::Removed);
    assert!(state.routes.is_empty());
    assert!(state.grace.is_empty());
    assert!(state.checkpoints.is_empty());
    assert!(
        store
            .transport_bindings()
            .get(selector(fixture.account_id(), &fixture.responder))
            .is_err()
    );
    assert!(
        store
            .hub_cards()
            .mailbox_poll_routes(fixture.account_id(), 2)
            .unwrap()
            .is_none()
    );
}

#[test]
fn exact_replay_preserves_checkpoint_and_reports_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.setup(&store);
    let case = fixture.case(DYNAMIC_ENDPOINT, 2);
    let first_token = fixture.requester_token(&store);
    store
        .adopt_same_account_manifest(&case.request, &first_token, &case.refresh, 2)
        .unwrap();
    put_checkpoint_bytes(&store, &[1, 3, 3, 7]);
    let before = raw_state(&store);
    let replay_token = fixture.requester_token(&store);

    let result = store
        .adopt_same_account_manifest(&case.request, &replay_token, &case.refresh, 2)
        .unwrap();

    assert_eq!(
        result.governance,
        GovernanceDeltaApplyOutcome::AlreadyCurrent
    );
    assert_eq!(result.manifest, ManifestPutOutcome::AlreadyPresent);
    assert_eq!(result.writer, PairingWriterManifestOutcome::AlreadyCurrent);
    assert!(!result.transport.changed);
    assert!(matches!(
        result.route,
        SameAccountRouteOutcome::Installed(HubCardPutOutcome::AlreadyPresent)
    ));
    assert!(!result.changed);
    assert_eq!(raw_state(&store), before);
}

#[test]
fn injected_adoption_fault_reopens_all_state_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.setup(&store);
    remove_checkpoint(&store, fixture.account_id());
    let case = fixture.case(DYNAMIC_ENDPOINT, 2);
    let token = fixture.requester_token(&store);
    let prepared =
        prepare_same_account_manifest_adoption(&store, &case.request, &token, &case.refresh, 2)
            .unwrap();
    let before = raw_state(&store);

    assert!(matches!(
        apply_prepared_same_account_manifest_adoption(&store, &prepared, true),
        Err(SameAccountManifestAdoptionError::InjectedWriteFault)
    ));
    assert_eq!(raw_state(&store), before);
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(raw_state(&reopened), before);
    assert!(
        reopened
            .manifests()
            .get(fixture.account_id(), fixture.target_manifest.manifest_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        reopened
            .hub_cards()
            .mailbox_poll_routes(fixture.account_id(), 2)
            .unwrap()
            .unwrap()
            .current()
            .unsigned
            .transport_binding,
        fixture.initial_responder
    );
}

#[test]
fn adoption_guard_races_have_no_effects() {
    for race in [
        GuardRace::Governance,
        GuardRace::Manifest,
        GuardRace::Writer,
        GuardRace::TransportControl,
        GuardRace::TransportRow,
        GuardRace::Route,
        GuardRace::RouteRevision,
    ] {
        let directory = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        let store = Store::open(Some(directory.path())).unwrap();
        fixture.setup(&store);
        let case = fixture.case(DYNAMIC_ENDPOINT, 2);
        let token = fixture.requester_token(&store);
        let prepared =
            prepare_same_account_manifest_adoption(&store, &case.request, &token, &case.refresh, 2)
                .unwrap();

        race.mutate(&store, &fixture);
        let after_racer = raw_state(&store);
        assert!(
            !after_racer.checkpoints.is_empty(),
            "{race:?} racer invalidated checkpoint"
        );
        assert!(
            apply_prepared_same_account_manifest_adoption(&store, &prepared, false).is_err(),
            "{race:?} unexpectedly committed"
        );
        assert_eq!(
            raw_state(&store),
            after_racer,
            "{race:?} left adoption effects"
        );
        assert!(
            store
                .manifests()
                .get(fixture.account_id(), fixture.target_manifest.manifest_id)
                .is_err()
                || store
                    .manifests()
                    .get(fixture.account_id(), fixture.target_manifest.manifest_id)
                    .unwrap()
                    .is_none(),
            "{race:?} installed target manifest"
        );
    }
}

#[derive(Clone, Copy, Debug)]
enum GuardRace {
    Governance,
    Manifest,
    Writer,
    TransportControl,
    TransportRow,
    Route,
    RouteRevision,
}

impl GuardRace {
    fn mutate(self, store: &Store, fixture: &Fixture) {
        let write = store.database().begin_write().unwrap();
        match self {
            Self::Governance => mutate_existing(
                &write,
                schema::GOVERNANCE_FRONTIER,
                fixture.account_id().as_bytes(),
            ),
            Self::Manifest => {
                let key = crate::manifest::manifest_key(
                    fixture.account_id(),
                    fixture.target_manifest.manifest_id,
                );
                write
                    .open_table(schema::MANIFESTS)
                    .unwrap()
                    .insert(key.as_slice(), [0xa5].as_slice())
                    .unwrap();
            }
            Self::Writer => mutate_existing(
                &write,
                schema::PAIRING_BOOTSTRAPS,
                fixture.account_id().as_bytes(),
            ),
            Self::TransportControl => mutate_existing(
                &write,
                schema::TRANSPORT_BINDINGS,
                b"\xffhub.transport-binding-state.v1",
            ),
            Self::TransportRow => {
                let key = transport_key(selector(fixture.account_id(), &fixture.responder));
                mutate_existing(&write, schema::TRANSPORT_BINDINGS, &key);
            }
            Self::Route => mutate_existing(
                &write,
                schema::LOCAL_MAILBOX_ROUTES,
                fixture.account_id().as_bytes(),
            ),
            Self::RouteRevision => mutate_existing(&write, schema::HUB_CARD_CURRENT, b"revision"),
        }
        write.commit().unwrap();
    }
}

fn mutate_existing(
    write: &redb::WriteTransaction,
    definition: TableDefinition<'static, &'static [u8], &'static [u8]>,
    key: &[u8],
) {
    let mut table = write.open_table(definition).unwrap();
    let mut value = table.get(key).unwrap().unwrap().value().to_vec();
    let last = value.last_mut().unwrap();
    *last ^= 0x5a;
    table.insert(key, value.as_slice()).unwrap();
}

fn transport_key(selector: TransportBindingSelector) -> Vec<u8> {
    let mut key = Vec::with_capacity(68);
    key.extend_from_slice(selector.account_id.as_bytes());
    key.extend_from_slice(selector.device_id.as_bytes());
    key.extend_from_slice(&selector.device_generation.to_be_bytes());
    key
}

fn binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
    addressing_generation: u32,
) -> TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint,
            addressing_generation,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn selector(account_id: AccountId, device: &DeviceKeyBundle) -> TransportBindingSelector {
    TransportBindingSelector {
        account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
    }
}

fn authority(operations: &[RootGovernanceEnvelope]) -> GovernanceAuthoritySnapshot {
    hub_viewbase::validate_complete_governance(
        operations[0].unsigned.id_body.account_id,
        operations,
    )
    .unwrap()
    .authority_snapshot()
    .unwrap()
}

fn validated(operations: &[RootGovernanceEnvelope]) -> ValidatedManifest {
    let authority = authority(operations);
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(authority.manifest(), operations)
        .unwrap();
    catalog
        .validated_manifest(authority.manifest().manifest_id)
        .unwrap()
}

fn install_ready_writer(store: &Store, fixture: &Fixture) {
    let bundle = PairingBootstrapBundle {
        version: WireVersion::new(),
        session_id: PairingSessionId::from_bytes([51; 16]),
        transcript_digest: PairingTranscriptDigest::from_bytes([52; 32]),
        authorization_operation_id: fixture.initial_governance[1].unsigned.governance_op_id,
        authorization_operation: fixture.initial_governance[1].clone(),
        manifest: fixture.initial_manifest.clone(),
        source_transport_binding: fixture.initial_responder.clone(),
        account_route: None,
        catch_up: PairingBootstrapCatchUpPlan {
            governance_heads: fixture.initial_manifest.id_body.governance_heads.clone(),
            governance_page_records: 512,
            document_catalog_page_records: 256,
            require_complete_governance: true,
            require_complete_document_catalog: true,
        },
        document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
    };
    install_bootstrap_snapshot(
        store,
        fixture.account_id(),
        PairingBootstrapSnapshot {
            stage: PairingBootstrapStage::CatchingUp,
            ready: None,
            bundle: bundle.clone(),
        },
    );
    let requester = fixture.requester_token(store);
    let responder = store
        .transport_bindings()
        .commit_token(
            selector(fixture.account_id(), &fixture.responder),
            RESPONDER_ENDPOINT,
            1,
        )
        .unwrap();
    store
        .pairing_catch_up()
        .record(&fixture.catch_up_evidence(&bundle), &requester, &responder)
        .unwrap();

    let ready = PairingReadyState {
        catalog_id: derive_catalog_id(&empty_catalog(fixture.account_id())).unwrap(),
        ready_manifest_id: fixture.initial_manifest.manifest_id,
        writer_authority: PairingWriterAuthority::Enabled(fixture.initial_manifest.manifest_id),
        checkpoint_id: AccountViewCheckpointId::from_bytes([54; 32]),
        writer_device_id: fixture.requester.device_id(),
        writer_device_generation: fixture.requester.generation(),
        responder_device_id: fixture.responder.device_id(),
        responder_device_generation: fixture.responder.generation(),
    };
    install_bootstrap_snapshot(
        store,
        fixture.account_id(),
        PairingBootstrapSnapshot {
            stage: PairingBootstrapStage::Ready,
            ready: Some(ready),
            bundle,
        },
    );
}

fn install_bootstrap_snapshot(
    store: &Store,
    account_id: AccountId,
    snapshot: PairingBootstrapSnapshot,
) {
    let encoded = crate::pairing_bootstrap::encode_bootstrap_value(&snapshot).unwrap();
    let read = store.database().begin_read().unwrap();
    let prepared =
        crate::pairing_bootstrap::state::prepare_mutation_in_read(&read, account_id, Some(encoded))
            .unwrap();
    drop(read);
    let write = store.database().begin_write().unwrap();
    let checked =
        crate::pairing_bootstrap::state::check_prepared_in_write(&write, &prepared).unwrap();
    crate::pairing_bootstrap::state::apply_checked_in_write(checked).unwrap();
    write.commit().unwrap();
}

fn empty_catalog(account_id: AccountId) -> CatalogIdBody {
    CatalogIdBody {
        version: WireVersion::new(),
        account_id,
        entries: BoundedVec::new(Vec::new()).unwrap(),
        manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
        hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
    }
}

fn put_checkpoint_bytes(store: &Store, bytes: &[u8]) {
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .unwrap()
        .insert(store_account_id(store).as_bytes().as_slice(), bytes)
        .unwrap();
    write.commit().unwrap();
}

fn remove_checkpoint(store: &Store, account_id: AccountId) {
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .unwrap()
        .remove(account_id.as_bytes().as_slice())
        .unwrap();
    write.commit().unwrap();
}

fn store_account_id(store: &Store) -> AccountId {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::GOVERNANCE_FRONTIER).unwrap();
    let first = table.iter().unwrap().next().unwrap().unwrap();
    AccountId::from_bytes(first.0.value().try_into().unwrap())
}

fn raw_state(store: &Store) -> RawState {
    let read = store.database().begin_read().unwrap();
    RawState {
        governance: raw_table(&read, schema::GOVERNANCE),
        governance_frontier: raw_table(&read, schema::GOVERNANCE_FRONTIER),
        manifests: raw_table(&read, schema::MANIFESTS),
        manifest_state: raw_table(&read, schema::MANIFEST_STATE),
        pairing: raw_table(&read, schema::PAIRING_BOOTSTRAPS),
        pairing_state: raw_table(&read, schema::PAIRING_BOOTSTRAP_STATE),
        transport: raw_table(&read, schema::TRANSPORT_BINDINGS),
        routes: raw_table(&read, schema::LOCAL_MAILBOX_ROUTES),
        grace: raw_table(&read, schema::LOCAL_MAILBOX_ROUTE_GRACE),
        route_current: raw_table(&read, schema::HUB_CARD_CURRENT),
        checkpoints: raw_table(&read, schema::ACCOUNT_VIEW_CHECKPOINTS),
    }
}

fn raw_table(
    read: &redb::ReadTransaction,
    definition: TableDefinition<'static, &'static [u8], &'static [u8]>,
) -> BTreeMap<Vec<u8>, Vec<u8>> {
    read.open_table(definition)
        .unwrap()
        .iter()
        .unwrap()
        .map(|entry| {
            let (key, value) = entry.unwrap();
            (key.value().to_vec(), value.value().to_vec())
        })
        .collect()
}

fn transport_revision(state: &RawState) -> u64 {
    let control = state
        .transport
        .get(b"\xffhub.transport-binding-state.v1".as_slice())
        .unwrap();
    u64::from_be_bytes(control[2..10].try_into().unwrap())
}
