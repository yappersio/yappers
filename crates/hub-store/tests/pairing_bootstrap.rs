#![cfg(windows)]

use hub_core::{
    bounded::{BoundedBytes, BoundedString},
    codec::encode_canonical_body,
    governance::{
        DocumentIdBody, GovernanceRefs, OperationIdBody, RootGovernanceEnvelope, ScopeIdBody,
        SignedOpUnsigned, derive_document_id, derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls, TransportBindingUnsigned,
    },
    pairing::{
        PairingApproverChallenge, PairingAuthorizationProposal, PairingDirectAddresses,
        PairingPreAuthorizationTranscript, PairingRelayUrls, PairingSessionOffer,
        PairingSessionSecret,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
    },
    wire::{DeviceOperationKind, DocumentKind, PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    OpenedPairingBootstrap, PairingExporterSecret, RootSigningKey, VaultRecord,
    create_pairing_authorization_proposal, open_pairing_bootstrap, seal_pairing_bootstrap,
};
use hub_store::{
    OutboxStoreError, PairedIdentity, PairingBootstrapInstallOutcome, PairingBootstrapStage,
    PairingBootstrapStoreError, SenderSelector, SourceSelector, SourceStoreError, Store,
    StoreError, TransportBindingInstallOutcome, TransportBindingSelector,
};
use hub_viewbase::validate_complete_governance;
use redb::TableDefinition;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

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
    first: DeviceKeyBundle,
    second: DeviceKeyBundle,
    governance: Vec<RootGovernanceEnvelope>,
    bundle: PairingBootstrapBundle,
    transcript: PairingPreAuthorizationTranscript,
    proposal: PairingAuthorizationProposal,
    endpoint_secret: IrohEndpointSecret,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let endpoint_secret = IrohEndpointSecret::from_bytes([30; 32]);
        let mailbox = MailboxInboxId::from_bytes([30; 32]);
        let first_authorization = root
            .authorize_device(
                &first,
                binding(&root, &first, IrohEndpointId::from_bytes([31; 32])),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let first_governance = vec![first_authorization.clone()];
        let first_manifest = validate_complete_governance(root.account_id(), &first_governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: first_manifest.clone(),
            governance_operations: GovernanceProofOperations::new(first_governance).unwrap(),
            checkpoint: None,
        };
        let session_id = PairingSessionId::from_bytes([33; 16]);
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            offer: PairingSessionOffer {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id,
                expires_at_ms: 300_000,
                initiator_endpoint_id: endpoint_secret.endpoint_id(),
                initiator_device_id: second.device_id(),
                proposed_device_generation: second.generation(),
                signing_public_key: second.signing_key().public_key(),
                encryption_public_key: second.encryption_key().public_key(),
                direct_addresses: PairingDirectAddresses::new(vec![
                    BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into())
                        .unwrap(),
                ])
                .unwrap(),
                relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
                initiator_nonce: PairingNonce::from_bytes([33; 32]),
            },
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id,
                requested_account_id: root.account_id(),
                approver_endpoint_id: IrohEndpointId::from_bytes([31; 32]),
                approver_device_id: first.device_id(),
                approver_device_generation: first.generation(),
                approver_manifest_id: first_manifest.manifest_id,
                approver_encryption_public_key: first.encryption_key().public_key(),
                approver_transport_binding: first_manifest.id_body.active_devices.as_slice()[0]
                    .transport_binding
                    .clone(),
                approver_nonce: PairingNonce::from_bytes([34; 32]),
                manifest_authority:
                    hub_core::manifest_authority::ManifestAuthorityCarrier::inline_for_pairing(
                        ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                        session_id,
                        first.device_id(),
                        first.generation(),
                        hub_core::wire::Ed25519Signature::from_bytes([35; 64]),
                    )
                    .unwrap(),
            },
        };
        let proposal = create_pairing_authorization_proposal(&second, &transcript, 1).unwrap();
        let second_authorization = root
            .authorize_device(
                &second,
                proposal.initial_transport_binding.clone(),
                mailbox,
                GovernanceRefs::new(vec![first_authorization.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let governance = vec![first_authorization, second_authorization.clone()];
        let manifest = validate_complete_governance(root.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let bundle = PairingBootstrapBundle {
            version: WireVersion::new(),
            session_id,
            transcript_digest: proposal.transcript_digest,
            authorization_operation_id: second_authorization.unsigned.governance_op_id,
            authorization_operation: second_authorization,
            source_transport_binding: manifest.id_body.active_devices.as_slice()[0]
                .transport_binding
                .clone(),
            account_route: None,
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads: manifest.id_body.governance_heads.clone(),
                governance_page_records: 512,
                document_catalog_page_records: 256,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            manifest,
            document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
        };
        Self {
            root,
            first,
            second,
            governance,
            bundle,
            transcript,
            proposal,
            endpoint_secret,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn opened(&self, bundle: &PairingBootstrapBundle) -> OpenedPairingBootstrap {
        let session = PairingSessionSecret::from_bytes([36; 32]);
        let exporter = PairingExporterSecret::try_from_bytes([37; 32]).unwrap();
        let envelope = seal_pairing_bootstrap(
            &session,
            &exporter,
            &self.transcript,
            bundle,
            &mut PatternEntropy(38),
        )
        .unwrap();
        open_pairing_bootstrap(
            self.second.encryption_key(),
            &session,
            &exporter,
            &self.transcript,
            &envelope,
        )
        .unwrap()
    }

    fn paired_identity(&self) -> PairedIdentity {
        let vault = VaultRecord::seal_device_windows(
            self.account_id(),
            &self.second,
            &self.endpoint_secret,
            &mut PatternEntropy(39),
        )
        .unwrap();
        PairedIdentity::new(vault, self.transcript.clone(), self.proposal.clone()).unwrap()
    }

    fn stage(&self, store: &Store) {
        store
            .stage_paired_identity(&self.paired_identity())
            .unwrap();
    }

    fn install(&self, store: &Store) {
        self.stage(store);
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(&self.opened(&self.bundle), &self.governance)
            .unwrap();
    }
}

#[test]
fn atomic_install_survives_restart_and_exact_replay() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let reversed = fixture.governance.iter().cloned().rev().collect::<Vec<_>>();
    fixture.stage(&store);

    assert_eq!(
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(&fixture.opened(&fixture.bundle), &reversed)
            .unwrap(),
        PairingBootstrapInstallOutcome::Installed
    );
    let snapshot = store
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.stage, PairingBootstrapStage::CatchingUp);
    assert_eq!(snapshot.bundle, fixture.bundle);
    assert_eq!(
        store
            .governance()
            .persisted_frontier_token(fixture.account_id())
            .unwrap(),
        fixture.bundle.manifest.id_body.governance_heads.as_slice()
    );
    assert_eq!(
        store
            .manifests()
            .get_trusted(fixture.account_id(), fixture.bundle.manifest.manifest_id)
            .unwrap(),
        Some(fixture.bundle.manifest.clone())
    );
    for device in [&fixture.first, &fixture.second] {
        let entry = fixture
            .bundle
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == device.device_id())
            .unwrap();
        assert_eq!(
            store
                .transport_bindings()
                .get(TransportBindingSelector {
                    account_id: fixture.account_id(),
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                })
                .unwrap(),
            Some(entry.transport_binding.clone())
        );
    }

    let authority = validate_complete_governance(fixture.account_id(), &fixture.governance)
        .unwrap()
        .authority_snapshot()
        .unwrap();
    let updated = fixture
        .second
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.second.device_id(),
            device_generation: fixture.second.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([41; 32]),
            addressing_generation: 2,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    assert_eq!(
        store
            .transport_bindings()
            .install_update(&authority, &updated)
            .unwrap(),
        TransportBindingInstallOutcome::Updated
    );
    let third = DeviceKeyBundle::generate(1, &mut PatternEntropy(50)).unwrap();
    let later = fixture
        .root
        .authorize_device(
            &third,
            binding(&fixture.root, &third, IrohEndpointId::from_bytes([51; 32])),
            fixture.bundle.manifest.id_body.mailbox_inbox_id,
            GovernanceRefs::new(
                fixture
                    .bundle
                    .manifest
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            2,
        )
        .unwrap();
    store
        .governance()
        .append(
            &later,
            fixture.bundle.manifest.id_body.governance_heads.as_slice(),
        )
        .unwrap();
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .pairing_bootstraps()
            .install_opened_for_pending_identity(
                &fixture.opened(&fixture.bundle),
                &fixture.governance
            )
            .unwrap(),
        PairingBootstrapInstallOutcome::AlreadyInstalled
    );
    assert_eq!(
        reopened
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .bundle,
        fixture.bundle
    );
}

#[test]
fn history_unavailable_requires_durable_catch_up_evidence() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    assert!(matches!(
        store
            .pairing_bootstraps()
            .mark_history_unavailable(fixture.account_id()),
        Err(PairingBootstrapStoreError::HistoryEvidenceMissing)
    ));
    assert_eq!(
        store
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::CatchingUp
    );
}

#[test]
fn corrupt_persisted_bootstrap_fails_startup_audit() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("pairing_bootstraps"))
        .unwrap()
        .insert(fixture.account_id().as_bytes().as_slice(), &[1, 2, 3][..])
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt(
            "pairing bootstrap state mismatches rows"
        ))
    ));
}

#[test]
fn missing_pairing_bootstrap_state_fails_startup() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    assert!(
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new(
                "pairing_bootstrap_state"
            ))
            .unwrap()
            .remove(&b"global"[..])
            .unwrap()
            .is_some()
    );
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt("pairing bootstrap state audit failed"))
    ));
}

#[test]
fn orphan_pairing_bootstrap_state_fails_startup() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    assert!(
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new("pairing_bootstraps"))
            .unwrap()
            .remove(fixture.account_id().as_bytes().as_slice())
            .unwrap()
            .is_some()
    );
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt(
            "pairing bootstrap state mismatches rows"
        ))
    ));
}

#[test]
fn oversized_pairing_bootstrap_state_fails_before_decode() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "pairing_bootstrap_state",
        ))
        .unwrap()
        .insert(&b"global"[..], vec![0_u8; 8 * 1024].as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt("pairing bootstrap state audit failed"))
    ));
}

#[test]
fn missing_trusted_manifest_fails_bootstrap_cross_audit() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    let mut key = Vec::new();
    key.extend_from_slice(fixture.account_id().as_bytes());
    key.extend_from_slice(fixture.bundle.manifest.manifest_id.as_bytes());
    assert!(
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new("manifests"))
            .unwrap()
            .remove(key.as_slice())
            .unwrap()
            .is_some()
    );
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt(
            "trusted manifest account state is dangling"
        ))
    ));
}

#[test]
fn conflict_and_invalid_closure_leave_no_partial_install() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mut duplicated = fixture.governance.clone();
    duplicated.push(fixture.governance[0].clone());
    fixture.stage(&store);
    assert!(matches!(
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(&fixture.opened(&fixture.bundle), &duplicated),
        Err(PairingBootstrapStoreError::InvalidGovernanceClosure)
    ));
    assert!(
        store
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .governance()
            .persisted_frontier_token(fixture.account_id())
            .unwrap()
            .is_empty()
    );

    store
        .pairing_bootstraps()
        .install_opened_for_pending_identity(&fixture.opened(&fixture.bundle), &fixture.governance)
        .unwrap();
    let mut conflicting = fixture.bundle.clone();
    conflicting.source_transport_binding = fixture
        .first
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.first.device_id(),
            device_generation: fixture.first.generation(),
            iroh_endpoint_id: fixture
                .bundle
                .source_transport_binding
                .unsigned
                .iroh_endpoint_id,
            addressing_generation: 2,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    assert!(matches!(
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(
                &fixture.opened(&conflicting),
                &fixture.governance
            ),
        Err(PairingBootstrapStoreError::InstallConflict)
    ));
    assert_eq!(
        store
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .bundle,
        fixture.bundle
    );
}

#[test]
fn preexisting_account_governance_rejects_pairing_install() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .governance()
        .append(&fixture.governance[0], &[])
        .unwrap();
    fixture.stage(&store);
    assert!(matches!(
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(
                &fixture.opened(&fixture.bundle),
                &fixture.governance
            ),
        Err(PairingBootstrapStoreError::ExistingAccountState)
    ));
    assert!(
        store
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .is_none()
    );
}

#[test]
fn catching_up_blocks_source_and_outbox_before_mutation() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    fixture.install(&store);
    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();

    let scope_id = derive_scope_id(&ScopeIdBody::account(fixture.account_id())).unwrap();
    let document_id = derive_document_id(&DocumentIdBody {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    })
    .unwrap();
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: fixture.account_id(),
        scope_id,
        document_id,
        author_device_id: fixture.second.device_id(),
        author_device_generation: fixture.second.generation(),
        author_manifest_id: fixture.bundle.manifest.manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1]).unwrap(),
    };
    let operation = fixture
        .second
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let local = fixture.second.prove_locally_authored(&operation).unwrap();
    assert!(matches!(
        store.local_sources().append_idempotent(&local, None),
        Err(SourceStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterCatchingUp
        ))
    ));
    let source_selector = SourceSelector {
        account_id: fixture.account_id(),
        device_id: fixture.second.device_id(),
        device_generation: fixture.second.generation(),
    };
    assert!(
        store
            .local_sources()
            .load_chain(source_selector)
            .unwrap()
            .is_empty()
    );

    let sender = SenderSelector {
        account_id: fixture.account_id(),
        device_id: fixture.second.device_id(),
        device_generation: fixture.second.generation(),
    };
    assert!(matches!(
        store.outbox().enqueue_new(
            sender,
            AccountId::from_bytes([80; 32]),
            &mut PatternEntropy(81),
            |_, _| -> Result<hub_core::packet::PacketEnvelope, hub_crypto::CryptoError> {
                panic!("writer gate must run before packet allocation")
            },
        ),
        Err(OutboxStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterCatchingUp
        ))
    ));
    assert!(store.outbox().pending_due(0, 10).unwrap().is_empty());
}

fn binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
) -> hub_core::manifest::TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint,
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}
