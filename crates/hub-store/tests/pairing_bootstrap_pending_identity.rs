#![cfg(windows)]

use hub_core::{
    bounded::BoundedString,
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{DeviceAuthorizedPayload, GovernanceRefs, RootGovernanceEnvelope},
    ids::{AccountId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls, TransportBinding, TransportBindingUnsigned,
    },
    pairing::{
        PairingApproverChallenge, PairingAuthorizationProposal, PairingDirectAddresses,
        PairingPreAuthorizationTranscript, PairingRelayUrls, PairingSessionOffer,
        PairingSessionSecret,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
    },
    pairing_recovery::PairingRecoveryDeviceSelector,
    wire::{Ed25519Signature, PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    OpenedPairingBootstrap, OpenedPairingRecoveryBootstrap, PairingExporterSecret,
    PairingRecoveryExporterSecret, RootSigningKey, VaultRecord,
    create_pairing_authorization_proposal, create_pairing_recovery_request, open_pairing_bootstrap,
    open_pairing_recovery_bootstrap, prepare_pairing_recovery_request, seal_pairing_bootstrap,
    seal_pairing_recovery_bootstrap, verify_pairing_recovery_request,
};
use hub_store::{
    PairedIdentity, PairingBootstrapInstallOutcome, PairingBootstrapStoreError, Store,
    TransportBindingSelector,
};
use hub_viewbase::validate_complete_governance;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    approver: DeviceKeyBundle,
    target: DeviceKeyBundle,
    endpoint_secret: IrohEndpointSecret,
    transcript: PairingPreAuthorizationTranscript,
    proposal: PairingAuthorizationProposal,
    governance: Vec<RootGovernanceEnvelope>,
    bundle: PairingBootstrapBundle,
}

impl Fixture {
    fn new(target_seed: u8, endpoint_seed: u8) -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let approver = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let source = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(target_seed)).unwrap();
        let endpoint_secret = IrohEndpointSecret::from_bytes([endpoint_seed; 32]);
        let mailbox = MailboxInboxId::from_bytes([30; 32]);

        let approver_authorization = root
            .authorize_device(
                &approver,
                binding(&root, &approver, IrohEndpointId::from_bytes([31; 32])),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let approver_governance = vec![approver_authorization.clone()];
        let approver_manifest =
            validate_complete_governance(root.account_id(), &approver_governance)
                .unwrap()
                .authority_snapshot()
                .unwrap()
                .manifest()
                .clone();
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: approver_manifest.clone(),
            governance_operations: GovernanceProofOperations::new(approver_governance).unwrap(),
            checkpoint: None,
        };
        let session_id = PairingSessionId::from_bytes([40; 16]);
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            offer: PairingSessionOffer {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id,
                expires_at_ms: 300_000,
                initiator_endpoint_id: endpoint_secret.endpoint_id(),
                initiator_device_id: target.device_id(),
                proposed_device_generation: target.generation(),
                signing_public_key: target.signing_key().public_key(),
                encryption_public_key: target.encryption_key().public_key(),
                direct_addresses: PairingDirectAddresses::new(vec![
                    BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into())
                        .unwrap(),
                ])
                .unwrap(),
                relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
                initiator_nonce: PairingNonce::from_bytes([41; 32]),
            },
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id,
                requested_account_id: root.account_id(),
                approver_endpoint_id: approver_manifest.id_body.active_devices.as_slice()[0]
                    .transport_binding
                    .unsigned
                    .iroh_endpoint_id,
                approver_device_id: approver.device_id(),
                approver_device_generation: approver.generation(),
                approver_manifest_id: approver_manifest.manifest_id,
                approver_encryption_public_key: approver.encryption_key().public_key(),
                approver_transport_binding: approver_manifest.id_body.active_devices.as_slice()[0]
                    .transport_binding
                    .clone(),
                approver_nonce: PairingNonce::from_bytes([42; 32]),
                manifest_authority:
                    hub_core::manifest_authority::ManifestAuthorityCarrier::inline_for_pairing(
                        ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                        session_id,
                        approver.device_id(),
                        approver.generation(),
                        hub_core::wire::Ed25519Signature::from_bytes([43; 64]),
                    )
                    .unwrap(),
            },
        };
        let proposal = create_pairing_authorization_proposal(&target, &transcript, 1).unwrap();

        let parent =
            GovernanceRefs::new(vec![approver_authorization.unsigned.governance_op_id]).unwrap();
        let source_authorization = root
            .authorize_device(
                &source,
                binding(&root, &source, IrohEndpointId::from_bytes([32; 32])),
                mailbox,
                parent.clone(),
                1,
            )
            .unwrap();
        let target_authorization = root
            .authorize_device(
                &target,
                proposal.initial_transport_binding.clone(),
                mailbox,
                parent,
                1,
            )
            .unwrap();
        let governance = vec![
            approver_authorization,
            source_authorization.clone(),
            target_authorization.clone(),
        ];
        let manifest = validate_complete_governance(root.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let source_transport_binding = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == approver.device_id())
            .unwrap()
            .transport_binding
            .clone();
        let bundle = PairingBootstrapBundle {
            version: WireVersion::new(),
            session_id,
            transcript_digest: proposal.transcript_digest,
            authorization_operation_id: target_authorization.unsigned.governance_op_id,
            authorization_operation: target_authorization,
            manifest: manifest.clone(),
            source_transport_binding,
            account_route: None,
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads: manifest.id_body.governance_heads.clone(),
                governance_page_records: 512,
                document_catalog_page_records: 256,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
        };
        Self {
            root,
            approver,
            target,
            endpoint_secret,
            transcript,
            proposal,
            governance,
            bundle,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn paired_identity(&self) -> PairedIdentity {
        let vault = VaultRecord::seal_device_windows(
            self.account_id(),
            &self.target,
            &self.endpoint_secret,
            &mut PatternEntropy(80),
        )
        .unwrap();
        PairedIdentity::new(vault, self.transcript.clone(), self.proposal.clone()).unwrap()
    }

    fn opened_initial(&self, bundle: &PairingBootstrapBundle) -> OpenedPairingBootstrap {
        self.opened_initial_result(bundle).unwrap()
    }

    fn opened_initial_result(
        &self,
        bundle: &PairingBootstrapBundle,
    ) -> Result<OpenedPairingBootstrap, hub_crypto::CryptoError> {
        let session = PairingSessionSecret::from_bytes([70; 32]);
        let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
        let envelope = seal_pairing_bootstrap(
            &session,
            &exporter,
            &self.transcript,
            bundle,
            &mut PatternEntropy(72),
        )?;
        open_pairing_bootstrap(
            self.target.encryption_key(),
            &session,
            &exporter,
            &self.transcript,
            &envelope,
        )
    }

    fn opened_recovery(&self, bundle: &PairingBootstrapBundle) -> OpenedPairingRecoveryBootstrap {
        let source = PairingRecoveryDeviceSelector {
            account_id: self.account_id(),
            device_id: self.approver.device_id(),
            device_generation: self.approver.generation(),
        };
        let exporter = PairingRecoveryExporterSecret::try_from_bytes([73; 32]).unwrap();
        let prepared = prepare_pairing_recovery_request(
            &self.target,
            &self.transcript,
            &self.proposal,
            source,
            bundle.source_transport_binding.unsigned.iroh_endpoint_id,
            &mut PatternEntropy(74),
        )
        .unwrap();
        let request = create_pairing_recovery_request(&self.target, prepared, &exporter).unwrap();
        let verified = verify_pairing_recovery_request(
            &request,
            source,
            bundle.source_transport_binding.unsigned.iroh_endpoint_id,
            &exporter,
        )
        .unwrap();
        let bootstrap = seal_pairing_recovery_bootstrap(
            &self.approver,
            &verified,
            bundle,
            &exporter,
            &mut PatternEntropy(75),
        )
        .unwrap();
        open_pairing_recovery_bootstrap(
            self.target.encryption_key(),
            &request,
            self.approver.signing_key().public_key(),
            &exporter,
            &bootstrap,
        )
        .unwrap()
    }
}

#[test]
fn pending_identity_install_survives_restart_and_replays_exactly() {
    let fixture = Fixture::new(50, 60);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .stage_paired_identity(&fixture.paired_identity())
        .unwrap();
    let reversed = fixture.governance.iter().cloned().rev().collect::<Vec<_>>();
    assert_eq!(
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(
                &fixture.opened_initial(&fixture.bundle),
                &reversed
            )
            .unwrap(),
        PairingBootstrapInstallOutcome::Installed
    );
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert!(reopened.pending_paired_identity().unwrap().is_some());
    assert_eq!(
        reopened
            .pairing_bootstraps()
            .install_opened_for_pending_identity(
                &fixture.opened_initial(&fixture.bundle),
                &fixture.governance,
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

    let mut conflicting = fixture.bundle.clone();
    conflicting.source_transport_binding = fixture
        .approver
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.approver.device_id(),
            device_generation: fixture.approver.generation(),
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
        reopened
            .pairing_bootstraps()
            .install_opened_for_pending_identity(
                &fixture.opened_initial(&conflicting),
                &fixture.governance,
            ),
        Err(PairingBootstrapStoreError::InstallConflict)
    ));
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
fn recovery_opened_token_installs_only_its_exact_bundle() {
    let fixture = Fixture::new(50, 60);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .stage_paired_identity(&fixture.paired_identity())
        .unwrap();

    assert_eq!(
        store
            .pairing_bootstraps()
            .install_opened_recovery_for_pending_identity(
                &fixture.opened_recovery(&fixture.bundle),
                &fixture.governance,
            )
            .unwrap(),
        PairingBootstrapInstallOutcome::Installed
    );
    assert_eq!(
        store
            .pairing_bootstraps()
            .install_opened_recovery_for_pending_identity(
                &fixture.opened_recovery(&fixture.bundle),
                &fixture.governance,
            )
            .unwrap(),
        PairingBootstrapInstallOutcome::AlreadyInstalled
    );

    let mut conflicting = fixture.bundle.clone();
    conflicting.source_transport_binding = fixture
        .approver
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.approver.device_id(),
            device_generation: fixture.approver.generation(),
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
            .install_opened_recovery_for_pending_identity(
                &fixture.opened_recovery(&conflicting),
                &fixture.governance,
            ),
        Err(PairingBootstrapStoreError::InstallConflict)
    ));
}

#[test]
fn missing_pending_identity_is_distinct_and_writes_nothing() {
    let fixture = Fixture::new(51, 61);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    assert!(matches!(
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(
                &fixture.opened_initial(&fixture.bundle),
                &fixture.governance,
            ),
        Err(PairingBootstrapStoreError::PendingIdentityMissing)
    ));
    assert_no_bootstrap_rows(&store, &fixture);
}

#[test]
fn mismatched_vault_or_proposal_writes_nothing_and_preserves_journal() {
    let fixture = Fixture::new(52, 62);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let wrong_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
    let wrong_vault = VaultRecord::seal_device_windows(
        fixture.account_id(),
        &wrong_device,
        &IrohEndpointSecret::from_bytes([91; 32]),
        &mut PatternEntropy(92),
    )
    .unwrap();
    let wrong_pending = PairedIdentity::new(
        wrong_vault,
        fixture.transcript.clone(),
        fixture.proposal.clone(),
    )
    .unwrap();
    store.stage_paired_identity(&wrong_pending).unwrap();
    let journal = directory.path().join("paired-identity.pending");
    let before = std::fs::read(&journal).unwrap();
    assert_pending_mismatch(
        &store,
        &fixture.opened_initial(&fixture.bundle),
        &fixture.governance,
    );
    assert_eq!(std::fs::read(&journal).unwrap(), before);
    assert_no_bootstrap_rows(&store, &fixture);

    drop(store);
    let other_directory = tempfile::tempdir().unwrap();
    let other_store = Store::open(Some(other_directory.path())).unwrap();
    other_store
        .stage_paired_identity(&fixture.paired_identity())
        .unwrap();
    let other = Fixture::new(53, 63);
    assert_pending_mismatch(
        &other_store,
        &other.opened_initial(&other.bundle),
        &other.governance,
    );
    assert_no_bootstrap_rows(&other_store, &other);
}

#[test]
fn mismatched_authorization_or_source_binding_writes_nothing() {
    let fixture = Fixture::new(54, 64);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .stage_paired_identity(&fixture.paired_identity())
        .unwrap();

    let source_authorization = fixture
        .governance
        .iter()
        .find(|operation| {
            operation.unsigned.governance_op_id != fixture.bundle.authorization_operation_id
                && operation.unsigned.id_body.logical_height == 1
        })
        .unwrap()
        .clone();
    let mut wrong_authorization = fixture.bundle.clone();
    wrong_authorization.authorization_operation_id = source_authorization.unsigned.governance_op_id;
    wrong_authorization.authorization_operation = source_authorization;
    assert!(fixture.opened_initial_result(&wrong_authorization).is_err());
    assert_no_bootstrap_rows(&store, &fixture);

    let mut wrong_binding = fixture.bundle.clone();
    wrong_binding.source_transport_binding.device_signature =
        Ed25519Signature::from_bytes([0x99; 64]);
    assert!(fixture.opened_initial_result(&wrong_binding).is_err());
    assert_no_bootstrap_rows(&store, &fixture);
}

#[test]
fn non_selected_matching_authorization_fails_closed_without_partial_rows() {
    let fixture = Fixture::new(55, 65);
    let original = fixture.bundle.authorization_operation.clone();
    let competing = fixture
        .root
        .authorize_device_payload(
            decode_canonical_body::<DeviceAuthorizedPayload>(
                original.unsigned.id_body.action_payload.as_slice(),
            )
            .unwrap(),
            GovernanceRefs::new(vec![fixture.governance[1].unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let governance = [fixture.governance.clone(), vec![competing.clone()]].concat();
    let complete = validate_complete_governance(fixture.account_id(), &governance).unwrap();
    assert!(complete.reduction().rejected.is_empty());

    let selected_id = original
        .unsigned
        .governance_op_id
        .min(competing.unsigned.governance_op_id);
    let target_generation = complete
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == fixture.target.device_id())
        .unwrap()
        .generations
        .iter()
        .find(|generation| generation.device_generation == fixture.target.generation())
        .unwrap();
    assert!(target_generation.active);
    assert!(!target_generation.conflicting_authorizations);
    assert_eq!(
        target_generation.selected_authorization_id,
        Some(selected_id)
    );

    let mut bundle = fixture.bundle.clone();
    let non_selected = if original.unsigned.governance_op_id == selected_id {
        competing
    } else {
        original
    };
    bundle.authorization_operation_id = non_selected.unsigned.governance_op_id;
    bundle.authorization_operation = non_selected;
    bundle.manifest = complete.authority_snapshot().unwrap().manifest().clone();
    bundle.catch_up.governance_heads = bundle.manifest.id_body.governance_heads.clone();

    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .stage_paired_identity(&fixture.paired_identity())
        .unwrap();
    assert!(matches!(
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(&fixture.opened_initial(&bundle), &governance),
        Err(PairingBootstrapStoreError::AuthorityMismatch)
    ));
    assert_no_bootstrap_rows(&store, &fixture);

    assert!(matches!(
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(&fixture.opened_initial(&bundle), &governance),
        Err(PairingBootstrapStoreError::AuthorityMismatch)
    ));
    assert_no_bootstrap_rows(&store, &fixture);
    assert!(store.pending_paired_identity().unwrap().is_some());
}

fn assert_pending_mismatch(
    store: &Store,
    opened: &OpenedPairingBootstrap,
    governance: &[RootGovernanceEnvelope],
) {
    let pending = store.pending_paired_identity().unwrap().unwrap();
    let transcript = pending.transcript().clone();
    let proposal = pending.proposal().clone();
    assert!(matches!(
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(opened, governance),
        Err(PairingBootstrapStoreError::PendingIdentityMismatch)
    ));
    assert!(
        store
            .pending_paired_identity()
            .unwrap()
            .unwrap()
            .matches_authorization(&transcript, &proposal)
    );
}

fn assert_no_bootstrap_rows(store: &Store, fixture: &Fixture) {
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
            .frontier(fixture.account_id())
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .manifests()
            .get_trusted(fixture.account_id(), fixture.bundle.manifest.manifest_id)
            .unwrap()
            .is_none()
    );
    for entry in fixture.bundle.manifest.id_body.active_devices.as_slice() {
        assert!(
            store
                .transport_bindings()
                .get(TransportBindingSelector {
                    account_id: fixture.account_id(),
                    device_id: entry.device_id,
                    device_generation: entry.device_generation,
                })
                .unwrap()
                .is_none()
        );
    }
}

fn binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
) -> TransportBinding {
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
