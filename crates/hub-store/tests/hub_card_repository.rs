use hub_core::{
    codec::encode_canonical_body,
    governance::{GovernanceRefsV1, RootGovernanceEnvelopeV1},
    hub_card::HubCardUnsignedV1,
    ids::{IrohEndpointId, MailboxInboxId},
    manifest::{
        DirectAddressesV1, GovernanceProofOperationsV1, ManifestGovernanceProofV1,
        ManifestProofBytesV1, RelayUrlsV1, TransportBindingUnsignedV1, TransportBindingV1,
    },
    wire::{FriendSubmissionSecretV1, WireVersionV1},
};
use hub_crypto::{
    AccountMnemonic, CryptographicallyVerifiedHubCardV1, DeviceKeyBundle, EntropyError,
    EntropySource, RootSigningKey, verify_hub_card,
};
use hub_store::{HubCardPutOutcome, HubCardStoreError, Store, StoreError};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, reduce_governance};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};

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
    authorize_a: RootGovernanceEnvelopeV1,
    authorize_b: RootGovernanceEnvelopeV1,
    revoke_a: RootGovernanceEnvelopeV1,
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
                binding(root.account_id(), &device_a, 40, 1),
                mailbox,
                GovernanceRefsV1::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authorize_b = root
            .authorize_device(
                &device_b,
                binding(root.account_id(), &device_b, 41, 1),
                mailbox,
                GovernanceRefsV1::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let revoke_a = root
            .revoke_device(
                device_a.device_id(),
                device_a.generation(),
                0,
                None,
                GovernanceRefsV1::new(vec![authorize_b.unsigned.governance_op_id]).unwrap(),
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

    fn proof(&self, operations: &[RootGovernanceEnvelopeV1]) -> ManifestGovernanceProofV1 {
        let reduction = reduce_governance(self.root.account_id(), operations).unwrap();
        assert!(reduction.buffered.is_empty());
        assert!(reduction.rejected.is_empty());
        let mut sorted = operations.to_vec();
        sorted.sort_by_key(|operation| operation.unsigned.governance_op_id);
        ManifestGovernanceProofV1 {
            version: WireVersionV1::new(),
            manifest: reduction.manifest.unwrap(),
            governance_operations: GovernanceProofOperationsV1::new(sorted).unwrap(),
            checkpoint: None,
        }
    }

    fn card(
        &self,
        proof: &ManifestGovernanceProofV1,
        signer: &DeviceKeyBundle,
        transport_binding: TransportBindingV1,
        rotation_epoch: u32,
        route_marker: u8,
    ) -> (ValidatedManifest, CryptographicallyVerifiedHubCardV1) {
        self.card_at_mailbox(
            proof,
            signer,
            transport_binding,
            rotation_epoch,
            50,
            route_marker,
        )
    }

    fn card_at_mailbox(
        &self,
        proof: &ManifestGovernanceProofV1,
        signer: &DeviceKeyBundle,
        transport_binding: TransportBindingV1,
        rotation_epoch: u32,
        mailbox_service_marker: u8,
        route_marker: u8,
    ) -> (ValidatedManifest, CryptographicallyVerifiedHubCardV1) {
        let card = signer
            .sign_hub_card(HubCardUnsignedV1 {
                version: WireVersionV1::new(),
                account_id: self.root.account_id(),
                rotation_epoch,
                signer_device_id: signer.device_id(),
                signer_device_generation: signer.generation(),
                signer_public_key: signer.signing_key().public_key(),
                transport_binding,
                manifest_id: proof.manifest.manifest_id,
                manifest_generation: proof.manifest.id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytesV1::new(encode_canonical_body(proof).unwrap()).unwrap(),
                ),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes(
                    [mailbox_service_marker; 32],
                ),
                mailbox_service_direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
                mailbox_inbox_id: self.mailbox,
                friend_submission_secret: FriendSubmissionSecretV1::from_bytes([route_marker; 16]),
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
}

#[test]
fn local_mailbox_route_grace_survives_restart_expires_and_blocks_overlap() {
    const NOW_MS: u64 = 10_000;

    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let binding = proof.manifest.id_body.active_devices.as_slice()[0]
        .transport_binding
        .clone();
    let (manifest, first) =
        fixture.card_at_mailbox(&proof, &fixture.device_a, binding.clone(), 1, 50, 60);
    let (_, second) =
        fixture.card_at_mailbox(&proof, &fixture.device_a, binding.clone(), 2, 51, 60);
    let (_, capability_mismatch) =
        fixture.card_at_mailbox(&proof, &fixture.device_a, binding.clone(), 2, 51, 61);
    let (_, rollback) =
        fixture.card_at_mailbox(&proof, &fixture.device_a, binding.clone(), 3, 50, 60);
    let (_, third) = fixture.card_at_mailbox(&proof, &fixture.device_a, binding, 4, 52, 60);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store
                .hub_cards()
                .put_local_route(&manifest, &first, NOW_MS)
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
                .put_local_route(&manifest, &capability_mismatch, NOW_MS + 1),
            Err(HubCardStoreError::GraceCapabilityMismatch)
        ));
        assert_eq!(
            store
                .hub_cards()
                .put_local_route(&manifest, &second, NOW_MS + 1)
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
        .put_local_route(&manifest, &rollback, NOW_MS + 3)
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
            .put_local_route(&manifest, &third, NOW_MS + 4),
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
        .put_local_route(&manifest, &third, expiry)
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
fn ordinary_peer_route_import_does_not_create_local_grace_state() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let binding = proof.manifest.id_body.active_devices.as_slice()[0]
        .transport_binding
        .clone();
    let (manifest, first) =
        fixture.card_at_mailbox(&proof, &fixture.device_a, binding.clone(), 1, 50, 60);
    let (_, second) = fixture.card_at_mailbox(&proof, &fixture.device_a, binding, 2, 51, 60);
    let store = Store::open(Some(temp.path())).unwrap();
    store.hub_cards().put(&manifest, &first).unwrap();
    store.hub_cards().put(&manifest, &second).unwrap();
    let routes = store
        .hub_cards()
        .mailbox_poll_routes(fixture.root.account_id(), 1)
        .unwrap()
        .unwrap();
    assert_eq!(routes.current().unsigned.rotation_epoch, 2);
    assert!(routes.grace().is_none());
}

#[test]
fn startup_rejects_tampered_grace_expiry_and_signature() {
    fn corrupt_grace(mut tamper: impl FnMut(&mut Vec<u8>)) {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
        let binding = proof.manifest.id_body.active_devices.as_slice()[0]
            .transport_binding
            .clone();
        let (manifest, first) =
            fixture.card_at_mailbox(&proof, &fixture.device_a, binding.clone(), 1, 50, 60);
        let (_, second) = fixture.card_at_mailbox(&proof, &fixture.device_a, binding, 2, 51, 60);
        let database_path = {
            let store = Store::open(Some(temp.path())).unwrap();
            store
                .hub_cards()
                .put_local_route(&manifest, &first, 1)
                .unwrap();
            store
                .hub_cards()
                .put_local_route(&manifest, &second, 2)
                .unwrap();
            store.database_path()
        };
        let database = redb::Database::create(&database_path).unwrap();
        let write = database.begin_write().unwrap();
        {
            const GRACE: TableDefinition<&[u8], &[u8]> =
                TableDefinition::new("mailbox_route_grace_v1");
            let account_id = fixture.root.account_id();
            let key = account_id.as_bytes();
            let mut value = {
                let table = write.open_table(GRACE).unwrap();
                table.get(key.as_slice()).unwrap().unwrap().value().to_vec()
            };
            tamper(&mut value);
            let mut table = write.open_table(GRACE).unwrap();
            table.insert(key.as_slice(), value.as_slice()).unwrap();
        }
        write.commit().unwrap();
        drop(database);
        assert!(matches!(
            Store::open(Some(temp.path())),
            Err(StoreError::Corrupt(
                "mailbox grace route startup audit failed"
            ))
        ));
    }

    corrupt_grace(|value| value[10..18].copy_from_slice(&u64::MAX.to_be_bytes()));
    corrupt_grace(|value| *value.last_mut().unwrap() ^= 1);
}

#[test]
fn imported_card_and_manifest_survive_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, card) = fixture.card(
        &proof,
        &fixture.device_a,
        proof.manifest.id_body.active_devices.as_slice()[0]
            .transport_binding
            .clone(),
        1,
        60,
    );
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
    let baseline = proof.manifest.id_body.active_devices.as_slice()[0]
        .transport_binding
        .clone();
    let (manifest, epoch_two) = fixture.card(&proof, &fixture.device_a, baseline.clone(), 2, 61);
    let (_, rollback) = fixture.card(&proof, &fixture.device_a, baseline.clone(), 1, 60);
    let (_, conflict) = fixture.card(&proof, &fixture.device_a, baseline.clone(), 2, 62);
    let (_, recovered) = fixture.card(&proof, &fixture.device_a, baseline, 3, 63);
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
    let baseline = proof.manifest.id_body.active_devices.as_slice()[0]
        .transport_binding
        .clone();
    let (manifest, first) = fixture.card(&proof, &fixture.device_a, baseline.clone(), 1, 60);
    let (_, second) = fixture.card(&proof, &fixture.device_a, baseline, 1, 61);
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
fn addressing_cas_rejects_rollback_records_conflict_and_recovers() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let baseline = proof.manifest.id_body.active_devices.as_slice()[0]
        .transport_binding
        .clone();
    let (manifest, first) = fixture.card(&proof, &fixture.device_a, baseline.clone(), 1, 60);
    let (_, fresh) = fixture.card(
        &proof,
        &fixture.device_a,
        binding(fixture.root.account_id(), &fixture.device_a, 42, 2),
        1,
        60,
    );
    let (_, equivocation) = fixture.card(
        &proof,
        &fixture.device_a,
        binding(fixture.root.account_id(), &fixture.device_a, 43, 2),
        1,
        60,
    );
    let (_, recovery) = fixture.card(
        &proof,
        &fixture.device_a,
        binding(fixture.root.account_id(), &fixture.device_a, 44, 3),
        1,
        60,
    );
    let store = Store::open(Some(temp.path())).unwrap();
    store.hub_cards().put(&manifest, &first).unwrap();
    store.hub_cards().put(&manifest, &fresh).unwrap();
    assert!(matches!(
        store.hub_cards().put(&manifest, &first),
        Err(HubCardStoreError::AddressingGenerationRollback {
            installed: 2,
            proposed: 1
        })
    ));
    assert!(matches!(
        store.hub_cards().put(&manifest, &equivocation),
        Err(HubCardStoreError::AddressingGenerationConflicted { generation: 2 })
    ));
    assert!(matches!(
        store.hub_cards().current(fixture.root.account_id()),
        Err(HubCardStoreError::AddressingGenerationConflicted { generation: 2 })
    ));
    store.hub_cards().put(&manifest, &recovery).unwrap();
    let current = store
        .hub_cards()
        .current(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        current.cards()[0]
            .unsigned
            .transport_binding
            .unsigned
            .addressing_generation,
        3
    );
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
    let (old_manifest, old_card) = fixture.card(
        &old_proof,
        &fixture.device_a,
        old_proof.manifest.id_body.active_devices.as_slice()[0]
            .transport_binding
            .clone(),
        1,
        60,
    );
    let active_b = revoked_proof
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == fixture.device_b.device_id())
        .unwrap();
    let (revoked_manifest, current_card) = fixture.card(
        &revoked_proof,
        &fixture.device_b,
        active_b.transport_binding.clone(),
        1,
        60,
    );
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
fn addressing_high_water_survives_descendant_manifest_refresh() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let old_proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let next_proof = fixture.proof(&[fixture.authorize_a.clone(), fixture.authorize_b.clone()]);
    let fresh_binding = binding(fixture.root.account_id(), &fixture.device_a, 42, 2);
    let (old_manifest, old_card) =
        fixture.card(&old_proof, &fixture.device_a, fresh_binding.clone(), 1, 60);
    let baseline = next_proof
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == fixture.device_a.device_id())
        .unwrap()
        .transport_binding
        .clone();
    let (next_manifest, rollback) = fixture.card(&next_proof, &fixture.device_a, baseline, 1, 60);
    let (_, refreshed) = fixture.card(&next_proof, &fixture.device_a, fresh_binding, 1, 60);
    let store = Store::open(Some(temp.path())).unwrap();
    store.hub_cards().put(&old_manifest, &old_card).unwrap();
    assert!(matches!(
        store.hub_cards().put(&next_manifest, &rollback),
        Err(HubCardStoreError::AddressingGenerationRollback {
            installed: 2,
            proposed: 1
        })
    ));
    store.hub_cards().put(&next_manifest, &refreshed).unwrap();
    assert_eq!(
        store
            .hub_cards()
            .current(fixture.root.account_id())
            .unwrap()
            .unwrap()
            .manifest_id(),
        next_proof.manifest.manifest_id
    );
}

#[test]
fn another_signer_refresh_cannot_erase_device_addressing_high_water() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let old_proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let next_proof = fixture.proof(&[fixture.authorize_a.clone(), fixture.authorize_b.clone()]);
    let fresh_a = binding(fixture.root.account_id(), &fixture.device_a, 42, 2);
    let (old_manifest, old_a) = fixture.card(&old_proof, &fixture.device_a, fresh_a.clone(), 1, 60);
    let active_b = next_proof
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == fixture.device_b.device_id())
        .unwrap();
    let (next_manifest, new_b) = fixture.card(
        &next_proof,
        &fixture.device_b,
        active_b.transport_binding.clone(),
        2,
        61,
    );
    let baseline_a = next_proof
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == fixture.device_a.device_id())
        .unwrap();
    let (_, rollback_a) = fixture.card(
        &next_proof,
        &fixture.device_a,
        baseline_a.transport_binding.clone(),
        2,
        61,
    );
    let store = Store::open(Some(temp.path())).unwrap();
    store.hub_cards().put(&old_manifest, &old_a).unwrap();
    store.hub_cards().put(&next_manifest, &new_b).unwrap();
    let snapshot = store
        .hub_cards()
        .current(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert!(snapshot.transport_bindings().iter().any(|binding| {
        binding.unsigned.device_id == fixture.device_a.device_id()
            && binding.unsigned.addressing_generation == 2
    }));
    assert!(matches!(
        store.hub_cards().put(&next_manifest, &rollback_a),
        Err(HubCardStoreError::AddressingGenerationRollback {
            installed: 2,
            proposed: 1
        })
    ));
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
            binding(fixture.root.account_id(), &device_c, 72, 1),
            fixture.mailbox,
            GovernanceRefsV1::new(vec![fixture.authorize_b.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let authorize_d = fixture
        .root
        .authorize_device(
            &device_d,
            binding(fixture.root.account_id(), &device_d, 82, 1),
            fixture.mailbox,
            GovernanceRefsV1::new(vec![authorize_c.unsigned.governance_op_id]).unwrap(),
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
        GovernanceProofOperationsV1::new(advertised_operations).unwrap();
    assert!(larger_branch.manifest.id_body.generation > revoke_branch.manifest.id_body.generation);
    let revoke_b = revoke_branch
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == fixture.device_b.device_id())
        .unwrap();
    let larger_a = larger_branch
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == fixture.device_a.device_id())
        .unwrap();
    let (revoke_manifest, revoke_card) = fixture.card(
        &revoke_branch,
        &fixture.device_b,
        revoke_b.transport_binding.clone(),
        1,
        60,
    );
    let (larger_manifest, larger_card) = fixture.card(
        &larger_branch,
        &fixture.device_a,
        larger_a.transport_binding.clone(),
        1,
        60,
    );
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
fn current_routes_reject_cross_device_endpoint_alias_and_can_recover() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(&[fixture.authorize_a.clone(), fixture.authorize_b.clone()]);
    let (manifest, card_a) = fixture.card(
        &proof,
        &fixture.device_a,
        binding(fixture.root.account_id(), &fixture.device_a, 90, 2),
        1,
        60,
    );
    let (_, card_b_alias) = fixture.card(
        &proof,
        &fixture.device_b,
        binding(fixture.root.account_id(), &fixture.device_b, 90, 2),
        1,
        60,
    );
    let (_, card_b_recovery) = fixture.card(
        &proof,
        &fixture.device_b,
        binding(fixture.root.account_id(), &fixture.device_b, 91, 3),
        1,
        60,
    );
    let store = Store::open(Some(temp.path())).unwrap();
    store.hub_cards().put(&manifest, &card_a).unwrap();
    assert!(matches!(
        store.hub_cards().put(&manifest, &card_b_alias),
        Err(HubCardStoreError::EndpointIdConflicted)
    ));
    assert!(matches!(
        store.hub_cards().current(fixture.root.account_id()),
        Err(HubCardStoreError::EndpointIdConflicted)
    ));
    store.hub_cards().put(&manifest, &card_b_recovery).unwrap();
    assert_eq!(
        store
            .hub_cards()
            .current(fixture.root.account_id())
            .unwrap()
            .unwrap()
            .cards()
            .len(),
        2
    );
}

#[test]
fn explicit_account_eviction_releases_route_cache_rows() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, card) = fixture.card(
        &proof,
        &fixture.device_a,
        proof.manifest.id_body.active_devices.as_slice()[0]
            .transport_binding
            .clone(),
        1,
        60,
    );
    let store = Store::open(Some(temp.path())).unwrap();
    store.hub_cards().put(&manifest, &card).unwrap();
    assert_eq!(
        store
            .hub_cards()
            .remove_account(fixture.root.account_id())
            .unwrap(),
        1
    );
    assert!(
        store
            .hub_cards()
            .current(fixture.root.account_id())
            .unwrap()
            .is_none()
    );
}

#[test]
fn startup_rejects_malformed_hub_card_rows_without_reset() {
    let temp = tempfile::tempdir().unwrap();
    let database_path = {
        let store = Store::open(Some(temp.path())).unwrap();
        store.database_path()
    };
    let database = redb::Database::create(&database_path).unwrap();
    let write = database.begin_write().unwrap();
    let definition: redb::TableDefinition<&[u8], &[u8]> =
        redb::TableDefinition::new("hub_cards_v1");
    write
        .open_table(definition)
        .unwrap()
        .insert(&[1_u8][..], &[2_u8][..])
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("HubCard startup audit failed"))
    ));
    let database = redb::Database::create(&database_path).unwrap();
    assert_eq!(
        database
            .begin_read()
            .unwrap()
            .open_table(definition)
            .unwrap()
            .len()
            .unwrap(),
        1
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

fn binding(
    account_id: hub_core::ids::AccountId,
    device: &DeviceKeyBundle,
    endpoint_marker: u8,
    addressing_generation: u32,
) -> TransportBindingV1 {
    device
        .sign_transport_binding(TransportBindingUnsignedV1 {
            version: WireVersionV1::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_marker; 32]),
            addressing_generation,
            direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
            relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
        })
        .unwrap()
}
