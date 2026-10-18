use hub_core::{
    bounded::BoundedVec,
    device_catalog::{
        CatalogIdBody, CatalogPageUnsigned, CatalogRequestUnsigned, derive_catalog_id,
    },
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{
        AccountId, AccountViewCheckpointId, IrohEndpointId, MailboxInboxId, ManifestId,
        PairingSessionId,
    },
    manifest::{ActiveDevices, DeviceManifest, derive_manifest_id},
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
    },
    wire::{CatalogRequestNonce, PairingTranscriptDigest, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::ManifestCatalog;
use redb::ReadableDatabase;

use super::super::bootstrap_snapshot_in_read;
use super::*;
use crate::{PairingCatchUpEvidence, Store, schema};

const MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const FOREIGN_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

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
    responder: DeviceKeyBundle,
    writer: DeviceKeyBundle,
    governance: Vec<GovernanceEnvelope>,
    snapshot: PairingBootstrapSnapshot,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let responder = device(10);
        let writer = device(20);
        let mailbox = MailboxInboxId::from_bytes([30; 32]);
        let responder_authorization = root
            .authorize_device(
                &responder,
                IrohEndpointId::from_bytes([40; 32]),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let writer_authorization = root
            .authorize_pending_device(
                &writer,
                IrohEndpointId::from_bytes([41; 32]),
                mailbox,
                GovernanceRefs::new(vec![responder_authorization.unsigned.governance_op_id])
                    .unwrap(),
                1,
            )
            .unwrap();
        let activation = writer
            .signing_key()
            .activate_device(
                hub_core::governance::DeviceActivatedPayload {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    device_id: writer.device_id(),
                    device_generation: writer.generation(),
                    authorization_op_id: writer_authorization.unsigned.governance_op_id,
                    bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                        [85; 32],
                    ),
                },
                GovernanceRefs::new(vec![writer_authorization.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        let governance = vec![
            responder_authorization,
            writer_authorization.clone(),
            activation,
        ];
        let manifest = validate_complete_governance(root.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let catalog_id = derive_catalog_id(&empty_catalog(root.account_id())).unwrap();
        let bundle = PairingBootstrapBundle {
            version: WireVersion::new(),
            session_id: PairingSessionId::from_bytes([50; 16]),
            transcript_digest: PairingTranscriptDigest::from_bytes([51; 32]),
            authorization_operation_id: writer_authorization.unsigned.governance_op_id,
            authorization_operation: writer_authorization,
            manifest: manifest.clone(),
            source_device_id: responder.device_id(),
            source_device_generation: responder.generation(),
            source_endpoint_id: IrohEndpointId::from_bytes([40; 32]),
            source_route: None,
            account_route: None,
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads: manifest.id_body.governance_heads.clone(),
                governance_page_records: 1,
                document_catalog_page_records: 1,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
        };
        let snapshot = PairingBootstrapSnapshot {
            stage: PairingBootstrapStage::Ready,
            ready: Some(PairingReadyState {
                catalog_id,
                ready_manifest_id: manifest.manifest_id,
                writer_authority: PairingWriterAuthority::Enabled(manifest.manifest_id),
                checkpoint_id: AccountViewCheckpointId::from_bytes([53; 32]),
                writer_device_id: writer.device_id(),
                writer_device_generation: writer.generation(),
                responder_device_id: responder.device_id(),
                responder_device_generation: responder.generation(),
            }),
            bundle,
        };
        Self {
            root,
            responder,
            writer,
            governance,
            snapshot,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn current_manifest(&self) -> &DeviceManifest {
        &self.snapshot.bundle.manifest
    }

    fn advanced_manifest(&self) -> DeviceManifest {
        let mut target = self.current_manifest().clone();
        target.id_body.generation += 1;
        target.manifest_id = derive_manifest_id(&target.id_body).unwrap();
        target
    }

    fn disabled_manifest(&self) -> DeviceManifest {
        let mut target = self.current_manifest().clone();
        target.id_body.generation += 1;
        target.id_body.active_devices = ActiveDevices::new(
            target
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .filter(|entry| entry.device_id != self.writer.device_id())
                .cloned()
                .collect(),
        )
        .unwrap();
        target.manifest_id = derive_manifest_id(&target.id_body).unwrap();
        target
    }

    fn key_mismatch_manifest(&self) -> DeviceManifest {
        let mut target = self.advanced_manifest();
        let mut devices = target.id_body.active_devices.as_slice().to_vec();
        let writer = devices
            .iter_mut()
            .find(|entry| entry.device_id == self.writer.device_id())
            .unwrap();
        writer.signing_public_key = device(60).signing_key().public_key();
        target.id_body.active_devices = ActiveDevices::new(devices).unwrap();
        target.manifest_id = derive_manifest_id(&target.id_body).unwrap();
        target
    }

    fn revoke_writer(&self) -> GovernanceEnvelope {
        self.root
            .revoke_device(
                self.writer.device_id(),
                self.writer.generation(),
                0,
                None,
                GovernanceRefs::new(
                    self.current_manifest()
                        .id_body
                        .governance_heads
                        .as_slice()
                        .to_vec(),
                )
                .unwrap(),
                self.governance
                    .iter()
                    .map(|operation| operation.unsigned.id_body.logical_height)
                    .max()
                    .unwrap()
                    .checked_add(1)
                    .unwrap(),
            )
            .unwrap()
    }

    fn catch_up_evidence(&self) -> PairingCatchUpEvidence {
        let manifest = self.current_manifest();
        let requester_endpoint = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.writer.device_id())
            .unwrap()
            .iroh_endpoint_id;
        let responder_endpoint = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.responder.device_id())
            .unwrap()
            .iroh_endpoint_id;
        let request = self
            .writer
            .sign_catalog_request(CatalogRequestUnsigned {
                version: WireVersion::new(),
                account_id: self.account_id(),
                requester_device_id: self.writer.device_id(),
                requester_device_generation: self.writer.generation(),
                requester_manifest_id: manifest.manifest_id,
                initiator_endpoint_id: requester_endpoint,
                responder_endpoint_id: responder_endpoint,
                request_nonce: CatalogRequestNonce::from_bytes([54; 32]),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                limit: self.snapshot.bundle.catch_up.document_catalog_page_records,
            })
            .unwrap();
        let catalog_id = derive_catalog_id(&empty_catalog(self.account_id())).unwrap();
        let page = self
            .responder
            .sign_catalog_page(CatalogPageUnsigned {
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                account_id: self.account_id(),
                responder_device_id: self.responder.device_id(),
                responder_device_generation: self.responder.generation(),
                responder_manifest_id: manifest.manifest_id,
                initiator_endpoint_id: requester_endpoint,
                responder_endpoint_id: responder_endpoint,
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

fn foreign_account_manifest() -> DeviceManifest {
    let root = AccountMnemonic::import(FOREIGN_MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let foreign = device(70);
    let authorization = root
        .authorize_device(
            &foreign,
            IrohEndpointId::from_bytes([71; 32]),
            MailboxInboxId::from_bytes([72; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    validate_complete_governance(root.account_id(), &[authorization])
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone()
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[seed; 32], [seed + 1; 32], [seed + 2; 32]],
            index: 0,
        },
    )
    .unwrap()
}

fn store_with_ready(fixture: &Fixture) -> (tempfile::TempDir, Store) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let session_id = fixture.snapshot.bundle.session_id;
    store.begin_pairing_attempt(session_id).unwrap();
    let opened = super::super::OpenedBootstrapRef::durable(&fixture.snapshot.bundle).unwrap();
    let prepared = super::super::PreparedBootstrap::new(&opened, &fixture.governance).unwrap();
    store
        .pairing_bootstraps()
        .install_prepared(&fixture.snapshot.bundle, &prepared)
        .unwrap();
    store
        .pairing_catch_up()
        .record(session_id, &fixture.catch_up_evidence())
        .unwrap();
    let encoded = encode_value(&fixture.snapshot).unwrap();
    let read = store.database().begin_read().unwrap();
    let prepared =
        state::prepare_mutation_in_read(&read, fixture.account_id(), Some(encoded)).unwrap();
    drop(read);
    let write = store.database().begin_write().unwrap();
    let checked = state::check_prepared_in_write(&write, &prepared).unwrap();
    state::apply_checked_in_write(checked).unwrap();
    write.commit().unwrap();
    (directory, store)
}

fn prepare(
    store: &Store,
    fixture: &Fixture,
    expected_manifest_id: ManifestId,
    target: &DeviceManifest,
) -> PreparedWriterManifestTransition {
    let read = store.database().begin_read().unwrap();
    prepare_writer_manifest_transition_in_read(
        &read,
        fixture.account_id(),
        expected_manifest_id,
        target,
    )
    .unwrap()
}

fn apply(
    store: &Store,
    prepared: &PreparedWriterManifestTransition,
) -> PairingWriterManifestOutcome {
    let write = store.database().begin_write().unwrap();
    let checked = check_prepared_writer_manifest_transition_in_write(&write, prepared).unwrap();
    let outcome = apply_checked_writer_manifest_transition_in_write(checked).unwrap();
    write.commit().unwrap();
    outcome
}

fn raw_row(store: &Store, account_id: AccountId) -> Option<Vec<u8>> {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::PAIRING_BOOTSTRAPS).unwrap();
    let value = table.get(account_id.as_bytes().as_slice()).unwrap();
    value.map(|value| value.value().to_vec())
}

fn raw_state(store: &Store) -> Vec<u8> {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::PAIRING_BOOTSTRAP_STATE).unwrap();
    let value = table.get(&b"global"[..]).unwrap().unwrap();
    value.value().to_vec()
}

fn authority(store: &Store, account_id: AccountId) -> PairingWriterAuthority {
    let read = store.database().begin_read().unwrap();
    bootstrap_snapshot_in_read(&read, account_id)
        .unwrap()
        .unwrap()
        .ready
        .unwrap()
        .writer_authority
}

fn install_revoked_writer_authority(store: &Store, fixture: &Fixture) -> DeviceManifest {
    let revoke = fixture.revoke_writer();
    store
        .governance()
        .append(
            &revoke,
            fixture
                .current_manifest()
                .id_body
                .governance_heads
                .as_slice(),
        )
        .unwrap();
    let mut operations = fixture.governance.clone();
    operations.push(revoke);
    let authority = validate_complete_governance(fixture.account_id(), &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap();
    let manifest = authority.manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    store
        .manifests()
        .put_trusted(&catalog.validated_manifest(manifest.manifest_id).unwrap())
        .unwrap();

    let prepared = prepare(
        store,
        fixture,
        fixture.current_manifest().manifest_id,
        &manifest,
    );
    let write = store.database().begin_write().unwrap();
    let checked = check_prepared_writer_manifest_transition_in_write(&write, &prepared).unwrap();
    assert_eq!(
        apply_checked_writer_manifest_transition_in_write(checked).unwrap(),
        PairingWriterManifestOutcome::Disabled
    );
    write.commit().unwrap();
    manifest
}

#[test]
fn prepared_writer_manifest_advance_and_exact_replay() {
    let fixture = Fixture::new();
    let (_directory, store) = store_with_ready(&fixture);
    let target = fixture.advanced_manifest();
    let prepared = prepare(
        &store,
        &fixture,
        fixture.current_manifest().manifest_id,
        &target,
    );
    assert_eq!(prepared.account_id(), fixture.account_id());
    assert_eq!(prepared.target_manifest_id(), target.manifest_id);
    assert_eq!(prepared.outcome(), PairingWriterManifestOutcome::Advanced);
    assert_ne!(prepared.digest(), [0; 32]);
    assert_eq!(
        apply(&store, &prepared),
        PairingWriterManifestOutcome::Advanced
    );
    assert_eq!(
        authority(&store, fixture.account_id()),
        PairingWriterAuthority::Enabled(target.manifest_id)
    );

    let before_row = raw_row(&store, fixture.account_id());
    let before_state = raw_state(&store);
    let replay = prepare(&store, &fixture, target.manifest_id, &target);
    assert_eq!(
        replay.outcome(),
        PairingWriterManifestOutcome::AlreadyCurrent
    );
    assert_eq!(
        apply(&store, &replay),
        PairingWriterManifestOutcome::AlreadyCurrent
    );
    assert_eq!(raw_row(&store, fixture.account_id()), before_row);
    assert_eq!(raw_state(&store), before_state);
}

#[test]
fn prepared_writer_manifest_disable_and_exact_replay() {
    let fixture = Fixture::new();
    let (_directory, store) = store_with_ready(&fixture);
    let target = fixture.disabled_manifest();
    let prepared = prepare(
        &store,
        &fixture,
        fixture.current_manifest().manifest_id,
        &target,
    );
    assert_eq!(prepared.outcome(), PairingWriterManifestOutcome::Disabled);
    assert_eq!(
        apply(&store, &prepared),
        PairingWriterManifestOutcome::Disabled
    );
    assert_eq!(
        authority(&store, fixture.account_id()),
        PairingWriterAuthority::Disabled
    );

    let before_row = raw_row(&store, fixture.account_id());
    let before_state = raw_state(&store);
    let replay = prepare(&store, &fixture, target.manifest_id, &target);
    assert_eq!(
        replay.outcome(),
        PairingWriterManifestOutcome::AlreadyDisabled
    );
    assert_eq!(
        apply(&store, &replay),
        PairingWriterManifestOutcome::AlreadyDisabled
    );
    assert_eq!(raw_row(&store, fixture.account_id()), before_row);
    assert_eq!(raw_state(&store), before_state);
}

#[test]
fn outbox_rechecks_writer_disable_after_packet_preparation_without_durable_allocation() {
    use redb::ReadableTableMetadata;
    use std::cell::Cell;
    let fixture = Fixture::new();
    let (_directory, store) = store_with_ready(&fixture);
    let sender = crate::SenderSelector {
        account_id: fixture.account_id(),
        device_id: fixture.writer.device_id(),
        device_generation: fixture.writer.generation(),
    };
    let recipient = foreign_account_manifest();
    let sender_manifest = fixture.current_manifest();
    let counts = || {
        let read = store.database().begin_read().unwrap();
        [
            read.open_table(schema::OUTBOX).unwrap().len().unwrap(),
            read.open_table(schema::OUTBOX_REVISIONS)
                .unwrap()
                .len()
                .unwrap(),
            read.open_table(schema::PACKET_ALLOCATORS)
                .unwrap()
                .len()
                .unwrap(),
            read.open_table(schema::PACKET_NONCES)
                .unwrap()
                .len()
                .unwrap(),
            read.open_table(schema::PACKET_SEQUENCES)
                .unwrap()
                .len()
                .unwrap(),
        ]
    };
    let before = counts();
    let built = Cell::new(false);
    let result = store.outbox().enqueue_new(
        sender,
        recipient.id_body.account_id,
        &mut hub_crypto::OsEntropy,
        |allocation, entropy| {
            let envelope = hub_crypto::encrypt_packet_with_nonce(
                &fixture.writer,
                sender_manifest,
                &recipient,
                hub_crypto::PacketMetadata {
                    delivery_id: allocation.delivery_id,
                    delivery_revision: allocation.delivery_revision,
                    packet_seq: allocation.packet_seq,
                    created_at_ms: 1_000,
                    expires_at_ms: None,
                    kind: hub_core::wire::PacketKind::GENERIC,
                    content_type: hub_core::wire::ContentType::new(
                        "application/octet-stream".to_owned(),
                    )
                    .unwrap(),
                    schema_version: 1,
                    payload_class: hub_core::wire::PayloadClass::INLINE,
                },
                allocation.nonce,
                b"writer race",
                entropy,
            )?;
            install_revoked_writer_authority(&store, &fixture);
            built.set(true);
            Ok::<_, hub_crypto::CryptoError>(envelope)
        },
    );
    assert!(built.get());
    assert!(matches!(
        result,
        Err(crate::OutboxStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterUnauthorized
        ))
    ));
    assert_eq!(counts(), before);
    assert_eq!(
        authority(&store, fixture.account_id()),
        PairingWriterAuthority::Disabled
    );
}

#[test]
fn prepared_writer_manifest_not_managed_has_no_effect() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let target = fixture.advanced_manifest();
    let before_state = raw_state(&store);
    let prepared = prepare(
        &store,
        &fixture,
        fixture.current_manifest().manifest_id,
        &target,
    );
    assert_eq!(prepared.outcome(), PairingWriterManifestOutcome::NotManaged);
    assert_eq!(
        apply(&store, &prepared),
        PairingWriterManifestOutcome::NotManaged
    );
    assert_eq!(raw_row(&store, fixture.account_id()), None);
    assert_eq!(raw_state(&store), before_state);
}

#[test]
fn stale_prepared_writer_manifest_row_and_state_races_have_no_effects() {
    let fixture = Fixture::new();
    let target = fixture.advanced_manifest();

    let (_row_directory, row_store) = store_with_ready(&fixture);
    let row_prepared = prepare(
        &row_store,
        &fixture,
        fixture.current_manifest().manifest_id,
        &target,
    );
    let mut raced_row = raw_row(&row_store, fixture.account_id()).unwrap();
    let last = raced_row.len() - 1;
    raced_row[last] ^= 1;
    let write = row_store.database().begin_write().unwrap();
    write
        .open_table(schema::PAIRING_BOOTSTRAPS)
        .unwrap()
        .insert(
            fixture.account_id().as_bytes().as_slice(),
            raced_row.as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
    let raced_state = raw_state(&row_store);
    let write = row_store.database().begin_write().unwrap();
    assert!(matches!(
        check_prepared_writer_manifest_transition_in_write(&write, &row_prepared),
        Err(PairingBootstrapStoreError::PreparedStateChanged)
    ));
    drop(write);
    assert_eq!(raw_row(&row_store, fixture.account_id()), Some(raced_row));
    assert_eq!(raw_state(&row_store), raced_state);

    let (_state_directory, state_store) = store_with_ready(&fixture);
    let state_prepared = prepare(
        &state_store,
        &fixture,
        fixture.current_manifest().manifest_id,
        &target,
    );
    let raced_row = raw_row(&state_store, fixture.account_id());
    let mut raced_state = raw_state(&state_store);
    let last = raced_state.len() - 1;
    raced_state[last] ^= 1;
    let write = state_store.database().begin_write().unwrap();
    write
        .open_table(schema::PAIRING_BOOTSTRAP_STATE)
        .unwrap()
        .insert(&b"global"[..], raced_state.as_slice())
        .unwrap();
    write.commit().unwrap();
    let write = state_store.database().begin_write().unwrap();
    assert!(matches!(
        check_prepared_writer_manifest_transition_in_write(&write, &state_prepared),
        Err(PairingBootstrapStoreError::PreparedStateChanged)
    ));
    drop(write);
    assert_eq!(raw_row(&state_store, fixture.account_id()), raced_row);
    assert_eq!(raw_state(&state_store), raced_state);
}

#[test]
fn prepared_writer_manifest_key_and_account_mismatch_reject_without_effects() {
    let fixture = Fixture::new();
    let (_directory, store) = store_with_ready(&fixture);
    let before_row = raw_row(&store, fixture.account_id());
    let before_state = raw_state(&store);

    let read = store.database().begin_read().unwrap();
    assert!(matches!(
        prepare_writer_manifest_transition_in_read(
            &read,
            fixture.account_id(),
            fixture.current_manifest().manifest_id,
            &fixture.key_mismatch_manifest(),
        ),
        Err(PairingBootstrapStoreError::WriterUnauthorized)
    ));
    drop(read);

    let wrong_account = foreign_account_manifest();
    let read = store.database().begin_read().unwrap();
    assert!(matches!(
        prepare_writer_manifest_transition_in_read(
            &read,
            fixture.account_id(),
            fixture.current_manifest().manifest_id,
            &wrong_account,
        ),
        Err(PairingBootstrapStoreError::WriterUnauthorized)
    ));
    drop(read);

    assert_eq!(raw_row(&store, fixture.account_id()), before_row);
    assert_eq!(raw_state(&store), before_state);
}

#[test]
fn dropped_outer_writer_manifest_transition_reopens_unchanged() {
    let fixture = Fixture::new();
    let (directory, store) = store_with_ready(&fixture);
    let target = fixture.advanced_manifest();
    let before_row = raw_row(&store, fixture.account_id());
    let before_state = raw_state(&store);
    let prepared = prepare(
        &store,
        &fixture,
        fixture.current_manifest().manifest_id,
        &target,
    );
    let write = store.database().begin_write().unwrap();
    let checked = check_prepared_writer_manifest_transition_in_write(&write, &prepared).unwrap();
    assert_eq!(
        apply_checked_writer_manifest_transition_in_write(checked).unwrap(),
        PairingWriterManifestOutcome::Advanced
    );
    drop(write);
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(raw_row(&reopened, fixture.account_id()), before_row);
    assert_eq!(raw_state(&reopened), before_state);
    assert_eq!(
        authority(&reopened, fixture.account_id()),
        PairingWriterAuthority::Enabled(fixture.current_manifest().manifest_id)
    );
}

#[test]
fn ready_disabled_after_writer_revoke_reopens_with_current_authority() {
    let fixture = Fixture::new();
    let (directory, store) = store_with_ready(&fixture);
    let manifest = install_revoked_writer_authority(&store, &fixture);
    assert!(
        manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .all(|entry| entry.device_id != fixture.writer.device_id())
    );
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        authority(&reopened, fixture.account_id()),
        PairingWriterAuthority::Disabled
    );
}

#[test]
fn ready_disabled_with_active_writer_is_reported_at_startup() {
    let fixture = Fixture::new();
    let (directory, store) = store_with_ready(&fixture);
    let target = fixture.disabled_manifest();
    let prepared = prepare(
        &store,
        &fixture,
        fixture.current_manifest().manifest_id,
        &target,
    );
    assert_eq!(
        apply(&store, &prepared),
        PairingWriterManifestOutcome::Disabled
    );
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert!(reopened.health().unwrap().tables.iter().any(|finding| {
        finding.table == "pairing_bootstraps" && finding.state == crate::StoreTableState::Degraded
    }));
}

#[test]
fn ready_enabled_manifest_mismatch_is_reported_at_startup() {
    let fixture = Fixture::new();
    let (directory, store) = store_with_ready(&fixture);
    let target = fixture.advanced_manifest();
    let prepared = prepare(
        &store,
        &fixture,
        fixture.current_manifest().manifest_id,
        &target,
    );
    assert_eq!(
        apply(&store, &prepared),
        PairingWriterManifestOutcome::Advanced
    );
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert!(reopened.health().unwrap().tables.iter().any(|finding| {
        finding.table == "pairing_bootstraps" && finding.state == crate::StoreTableState::Degraded
    }));
}
