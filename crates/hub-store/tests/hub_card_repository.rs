use hub_core::{
    codec::encode_canonical_body,
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::HubCardUnsigned,
    ids::{IrohEndpointId, MailboxInboxId},
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls,
    },
    wire::{FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, CryptographicallyVerifiedHubCard, DeviceKeyBundle, EntropyError,
    EntropySource, RootSigningKey, verify_hub_card,
};
use hub_store::{HubCardPutOutcome, HubCardStoreError, Store};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, reduce_governance};
use redb::{ReadableDatabase, ReadableTableMetadata};

const MNEMONIC: &str =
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
    device_a: DeviceKeyBundle,
    device_b: DeviceKeyBundle,
    mailbox: MailboxInboxId,
    authorize_a: GovernanceEnvelope,
    authorize_b: GovernanceEnvelope,
    revoke_a: GovernanceEnvelope,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device_a = device(10);
        let device_b = device(20);
        let mailbox = MailboxInboxId::from_bytes([30; 32]);
        let authorize_a = root
            .authorize_device(
                &device_a,
                IrohEndpointId::from_bytes([40; 32]),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authorize_b = root
            .authorize_device(
                &device_b,
                IrohEndpointId::from_bytes([41; 32]),
                mailbox,
                GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let revoke_a = root
            .revoke_device(
                device_a.device_id(),
                device_a.generation(),
                0,
                None,
                GovernanceRefs::new(vec![authorize_b.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        Self {
            root,
            device_a,
            device_b,
            mailbox,
            authorize_a,
            authorize_b,
            revoke_a,
        }
    }

    fn proof(&self, operations: &[GovernanceEnvelope]) -> ManifestGovernanceProof {
        let reduction = reduce_governance(self.root.account_id(), operations).unwrap();
        assert!(reduction.buffered.is_empty());
        assert!(reduction.rejected.is_empty());
        let mut sorted = operations.to_vec();
        sorted.sort_by_key(|operation| operation.unsigned.governance_op_id);
        ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: reduction.manifest.unwrap(),
            governance_operations: GovernanceProofOperations::new(sorted).unwrap(),
            checkpoint: None,
        }
    }

    fn card(
        &self,
        proof: &ManifestGovernanceProof,
        signer: &DeviceKeyBundle,
        rotation_epoch: u32,
        route_marker: u8,
    ) -> (ValidatedManifest, CryptographicallyVerifiedHubCard) {
        self.card_at_mailbox(proof, signer, rotation_epoch, 50, route_marker)
    }

    fn card_at_mailbox(
        &self,
        proof: &ManifestGovernanceProof,
        signer: &DeviceKeyBundle,
        rotation_epoch: u32,
        mailbox_service_marker: u8,
        route_marker: u8,
    ) -> (ValidatedManifest, CryptographicallyVerifiedHubCard) {
        let card = signer
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                rotation_epoch,
                signer_device_id: signer.device_id(),
                signer_device_generation: signer.generation(),
                signer_public_key: signer.signing_key().public_key(),
                iroh_endpoint_id: proof
                    .manifest
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .find(|entry| entry.device_id == signer.device_id())
                    .unwrap()
                    .iroh_endpoint_id,
                route: None,
                manifest_id: proof.manifest.manifest_id,
                manifest_generation: proof.manifest.id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap(),
                ),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes(
                    [mailbox_service_marker; 32],
                ),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: self.mailbox,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([route_marker; 16]),
            })
            .unwrap();
        let verified = verify_hub_card(&card, &proof.manifest).unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&proof.manifest, proof.governance_operations.as_slice())
            .unwrap();
        let validated = catalog
            .validated_manifest(proof.manifest.manifest_id)
            .unwrap();
        (validated, verified)
    }

    fn detached_card_at_mailbox(
        &self,
        proof: &ManifestGovernanceProof,
        signer: &DeviceKeyBundle,
        rotation_epoch: u32,
        mailbox_service_marker: u8,
        route_marker: u8,
    ) -> (ValidatedManifest, CryptographicallyVerifiedHubCard) {
        let (manifest, inline) = self.card_at_mailbox(
            proof,
            signer,
            rotation_epoch,
            mailbox_service_marker,
            route_marker,
        );
        let mut unsigned = inline.card().unsigned.clone();
        unsigned.inline_manifest_proof = None;
        let card = signer.sign_hub_card(unsigned).unwrap();
        let verified = verify_hub_card(&card, manifest.manifest()).unwrap();
        (manifest, verified)
    }
}

fn install_current_authority(
    store: &Store,
    manifest: &ValidatedManifest,
    proof: &ManifestGovernanceProof,
) {
    store
        .governance()
        .merge_closure(
            proof.governance_operations.as_slice(),
            manifest.manifest().id_body.governance_heads.as_slice(),
        )
        .unwrap();
    store.manifests().put_trusted(manifest).unwrap();
}

#[test]
fn local_mailbox_route_grace_survives_restart_expires_and_blocks_overlap() {
    const NOW_MS: u64 = 10_000;

    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, first) = fixture.card_at_mailbox(&proof, &fixture.device_a, 1, 50, 60);
    let (_, second) = fixture.card_at_mailbox(&proof, &fixture.device_a, 2, 51, 60);
    let (_, capability_mismatch) = fixture.card_at_mailbox(&proof, &fixture.device_a, 2, 51, 61);
    let (_, rollback) = fixture.card_at_mailbox(&proof, &fixture.device_a, 3, 50, 60);
    let (_, third) = fixture.card_at_mailbox(&proof, &fixture.device_a, 4, 52, 60);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        install_current_authority(&store, &manifest, &proof);
        assert_eq!(
            store
                .hub_cards()
                .put_current_local_route(&manifest, &first, NOW_MS)
                .unwrap(),
            HubCardPutOutcome::Inserted
        );
        assert!(
            store
                .hub_cards()
                .mailbox_poll_routes(fixture.root.account_id(), NOW_MS)
                .unwrap()
                .unwrap()
                .grace()
                .is_none()
        );
        assert!(matches!(
            store
                .hub_cards()
                .put_current_local_route(&manifest, &capability_mismatch, NOW_MS + 1),
            Err(HubCardStoreError::GraceCapabilityMismatch)
        ));
        assert_eq!(
            store
                .hub_cards()
                .put_current_local_route(&manifest, &second, NOW_MS + 1)
                .unwrap(),
            HubCardPutOutcome::Updated
        );
    }

    let reopened = Store::open(Some(temp.path())).unwrap();
    let routes = reopened
        .hub_cards()
        .mailbox_poll_routes(fixture.root.account_id(), NOW_MS + 2)
        .unwrap()
        .unwrap();
    assert_eq!(routes.current().unsigned.rotation_epoch, 2);
    let grace = routes.grace().unwrap();
    assert_eq!(grace.card().unsigned.rotation_epoch, 1);
    assert_eq!(
        grace.expires_at_ms(),
        NOW_MS + 1 + hub_store::MAILBOX_ROUTE_GRACE_MS
    );
    reopened
        .hub_cards()
        .put_current_local_route(&manifest, &rollback, NOW_MS + 3)
        .unwrap();
    let rolled_back = reopened
        .hub_cards()
        .mailbox_poll_routes(fixture.root.account_id(), NOW_MS + 4)
        .unwrap()
        .unwrap();
    assert_eq!(rolled_back.current().unsigned.rotation_epoch, 3);
    assert_eq!(
        rolled_back
            .current()
            .unsigned
            .mailbox_service_endpoint_id
            .as_bytes(),
        rollback
            .card()
            .unsigned
            .mailbox_service_endpoint_id
            .as_bytes()
    );
    assert_eq!(
        rolled_back.grace().unwrap().card().unsigned.rotation_epoch,
        2
    );
    assert!(matches!(
        reopened
            .hub_cards()
            .put_current_local_route(&manifest, &third, NOW_MS + 4),
        Err(HubCardStoreError::GraceRotationInProgress)
    ));

    let expiry = NOW_MS + 3 + hub_store::MAILBOX_ROUTE_GRACE_MS;
    let expired = reopened
        .hub_cards()
        .mailbox_poll_routes(fixture.root.account_id(), expiry)
        .unwrap()
        .unwrap();
    assert!(expired.grace().is_none());
    reopened
        .hub_cards()
        .put_current_local_route(&manifest, &third, expiry)
        .unwrap();
    let rotated = reopened
        .hub_cards()
        .mailbox_poll_routes(fixture.root.account_id(), expiry)
        .unwrap()
        .unwrap();
    assert_eq!(rotated.current().unsigned.rotation_epoch, 4);
    assert_eq!(rotated.grace().unwrap().card().unsigned.rotation_epoch, 3);
}

#[test]
fn cached_peer_card_never_becomes_a_local_poll_route() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, first) = fixture.card_at_mailbox(&proof, &fixture.device_a, 1, 50, 60);
    let (_, second) = fixture.card_at_mailbox(&proof, &fixture.device_a, 2, 51, 60);
    let store = Store::open(Some(temp.path())).unwrap();
    store.hub_cards().put(&manifest, &first).unwrap();
    store.hub_cards().put(&manifest, &second).unwrap();
    assert!(
        store
            .hub_cards()
            .mailbox_poll_routes(fixture.root.account_id(), 1)
            .unwrap()
            .is_none()
    );
}

#[test]
fn current_inline_and_detached_routes_survive_restart_and_polling() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, inline) = fixture.card_at_mailbox(&proof, &fixture.device_a, 1, 50, 60);
    let (_, detached) = fixture.detached_card_at_mailbox(&proof, &fixture.device_a, 2, 51, 60);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        install_current_authority(&store, &manifest, &proof);
        store
            .hub_cards()
            .put_current_local_route(&manifest, &inline, 1)
            .unwrap();
        assert_eq!(
            store
                .hub_cards()
                .mailbox_poll_routes(fixture.root.account_id(), 1)
                .unwrap()
                .unwrap()
                .current()
                .unsigned
                .rotation_epoch,
            1
        );
        store
            .hub_cards()
            .put_current_local_route(&manifest, &detached, 2)
            .unwrap();
    }
    let reopened = Store::open(Some(temp.path())).unwrap();
    let routes = reopened
        .hub_cards()
        .mailbox_poll_routes(fixture.root.account_id(), 2)
        .unwrap()
        .unwrap();
    assert_eq!(routes.current().unsigned.rotation_epoch, 2);
    assert_eq!(routes.grace().unwrap().card().unsigned.rotation_epoch, 1);
}

#[test]
fn historical_inline_card_cannot_become_a_local_poll_route() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let historical_proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (historical_manifest, historical_card) =
        fixture.card_at_mailbox(&historical_proof, &fixture.device_a, 1, 50, 60);
    let current_proof = fixture.proof(&[fixture.authorize_a.clone(), fixture.authorize_b.clone()]);
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(
            &current_proof.manifest,
            current_proof.governance_operations.as_slice(),
        )
        .unwrap();
    let current_manifest = catalog
        .validated_manifest(current_proof.manifest.manifest_id)
        .unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    install_current_authority(&store, &current_manifest, &current_proof);
    assert!(matches!(
        store
            .hub_cards()
            .put_current_local_route(&historical_manifest, &historical_card, 1),
        Err(HubCardStoreError::AuthorityMismatch)
    ));
    assert!(
        store
            .hub_cards()
            .mailbox_poll_routes(fixture.root.account_id(), 1)
            .unwrap()
            .is_none()
    );
}

#[test]
fn imported_card_and_manifest_survive_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, card) = fixture.card(&proof, &fixture.device_a, 1, 60);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store.hub_cards().put(&manifest, &card).unwrap(),
            HubCardPutOutcome::Inserted
        );
        assert_eq!(
            store.hub_cards().put(&manifest, &card).unwrap(),
            HubCardPutOutcome::AlreadyPresent
        );
    }

    let reopened = Store::open(Some(temp.path())).unwrap();
    let current = reopened
        .hub_cards()
        .current(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(current.manifest_id(), proof.manifest.manifest_id);
    assert_eq!(current.manifest(), &proof.manifest);
    assert_eq!(current.rotation_epoch(), 1);
    assert_eq!(current.cards(), std::slice::from_ref(card.card()));
}

#[test]
fn rotation_rollback_and_equal_epoch_conflict_survive_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, epoch_two) = fixture.card(&proof, &fixture.device_a, 2, 61);
    let (_, rollback) = fixture.card(&proof, &fixture.device_a, 1, 60);
    let (_, conflict) = fixture.card(&proof, &fixture.device_a, 2, 62);
    let (_, recovered) = fixture.card(&proof, &fixture.device_a, 3, 63);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        store.hub_cards().put(&manifest, &epoch_two).unwrap();
        assert!(matches!(
            store.hub_cards().put(&manifest, &rollback),
            Err(HubCardStoreError::RotationEpochRollback {
                installed: 2,
                proposed: 1
            })
        ));
        assert!(matches!(
            store.hub_cards().put(&manifest, &conflict),
            Err(HubCardStoreError::RotationEpochConflicted { epoch: 2 })
        ));
        assert!(matches!(
            store.hub_cards().current(fixture.root.account_id()),
            Err(HubCardStoreError::RotationEpochConflicted { epoch: 2 })
        ));
    }
    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(matches!(
        reopened.hub_cards().current(fixture.root.account_id()),
        Err(HubCardStoreError::RotationEpochConflicted { epoch: 2 })
    ));
    reopened.hub_cards().put(&manifest, &recovered).unwrap();
    assert_eq!(
        reopened
            .hub_cards()
            .current(fixture.root.account_id())
            .unwrap()
            .unwrap()
            .rotation_epoch(),
        3
    );
}

#[test]
fn concurrent_equal_epoch_imports_converge_to_durable_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, first) = fixture.card(&proof, &fixture.device_a, 1, 60);
    let (_, second) = fixture.card(&proof, &fixture.device_a, 1, 61);
    let store = Store::open(Some(temp.path())).unwrap();
    let barrier = std::sync::Barrier::new(3);
    let results = std::thread::scope(|scope| {
        let first_result = scope.spawn(|| {
            barrier.wait();
            store.hub_cards().put(&manifest, &first)
        });
        let second_result = scope.spawn(|| {
            barrier.wait();
            store.hub_cards().put(&manifest, &second)
        });
        barrier.wait();
        [first_result.join().unwrap(), second_result.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(
                result,
                Err(HubCardStoreError::RotationEpochConflicted { epoch: 1 })
            ))
            .count(),
        1
    );
    assert!(matches!(
        store.hub_cards().current(fixture.root.account_id()),
        Err(HubCardStoreError::RotationEpochConflicted { epoch: 1 })
    ));
}

#[test]
fn newer_revoke_manifest_prevents_old_signer_card_replay() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let old_proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let revoked_proof = fixture.proof(&[
        fixture.authorize_a.clone(),
        fixture.authorize_b.clone(),
        fixture.revoke_a.clone(),
    ]);
    let (old_manifest, old_card) = fixture.card(&old_proof, &fixture.device_a, 1, 60);
    let (revoked_manifest, current_card) = fixture.card(&revoked_proof, &fixture.device_b, 1, 60);
    let store = Store::open(Some(temp.path())).unwrap();
    store.hub_cards().put(&old_manifest, &old_card).unwrap();
    store
        .hub_cards()
        .put(&revoked_manifest, &current_card)
        .unwrap();
    assert!(matches!(
        store.hub_cards().put(&old_manifest, &old_card),
        Err(HubCardStoreError::ManifestLineageRollback)
    ));
    let current = store
        .hub_cards()
        .current(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(current.manifest_generation(), 3);
    assert_eq!(
        current.cards()[0].unsigned.signer_device_id,
        fixture.device_b.device_id()
    );
}

#[test]
fn larger_incomparable_governance_branch_records_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let device_c = device(70);
    let device_d = device(80);
    let authorize_c = fixture
        .root
        .authorize_device(
            &device_c,
            IrohEndpointId::from_bytes([72; 32]),
            fixture.mailbox,
            GovernanceRefs::new(vec![fixture.authorize_b.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let authorize_d = fixture
        .root
        .authorize_device(
            &device_d,
            IrohEndpointId::from_bytes([82; 32]),
            fixture.mailbox,
            GovernanceRefs::new(vec![authorize_c.unsigned.governance_op_id]).unwrap(),
            3,
        )
        .unwrap();
    let revoke_branch = fixture.proof(&[
        fixture.authorize_a.clone(),
        fixture.authorize_b.clone(),
        fixture.revoke_a.clone(),
    ]);
    let mut larger_branch = fixture.proof(&[
        fixture.authorize_a.clone(),
        fixture.authorize_b.clone(),
        authorize_c,
        authorize_d,
    ]);
    let mut advertised_operations = larger_branch.governance_operations.into_inner();
    advertised_operations.push(fixture.revoke_a.clone());
    advertised_operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    larger_branch.governance_operations =
        GovernanceProofOperations::new(advertised_operations).unwrap();
    assert!(larger_branch.manifest.id_body.generation > revoke_branch.manifest.id_body.generation);
    let (revoke_manifest, revoke_card) = fixture.card(&revoke_branch, &fixture.device_b, 1, 60);
    let (larger_manifest, larger_card) = fixture.card(&larger_branch, &fixture.device_a, 1, 60);
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .hub_cards()
        .put(&revoke_manifest, &revoke_card)
        .unwrap();
    assert!(matches!(
        store.hub_cards().put(&larger_manifest, &larger_card),
        Err(HubCardStoreError::ManifestLineageConflicted)
    ));
    assert!(matches!(
        store.hub_cards().current(fixture.root.account_id()),
        Err(HubCardStoreError::ManifestLineageConflicted)
    ));
}

#[test]
fn startup_drops_malformed_hub_card_rows_after_open() {
    let temp = tempfile::tempdir().unwrap();
    let database_path = {
        let store = Store::open(Some(temp.path())).unwrap();
        store.database_path()
    };
    let database = redb::Database::create(&database_path).unwrap();
    let write = database.begin_write().unwrap();
    let definition: redb::TableDefinition<&[u8], &[u8]> = redb::TableDefinition::new("hub_cards");
    write
        .open_table(definition)
        .unwrap()
        .insert(&[1_u8][..], &[2_u8][..])
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(
        Store::open(Some(temp.path()))
            .unwrap()
            .run_deferred_audits()
            .iter()
            .any(|finding| finding.table == "hub_cards"
                && finding.state == hub_store::StoreTableState::Repaired)
    );
    let database = redb::Database::create(&database_path).unwrap();
    assert_eq!(
        database
            .begin_read()
            .unwrap()
            .open_table(definition)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
}

fn device(marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[marker; 32], [marker + 1; 32], [marker + 2; 32]],
            index: 0,
        },
    )
    .unwrap()
}
