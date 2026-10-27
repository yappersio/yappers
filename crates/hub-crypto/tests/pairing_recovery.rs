#[path = "support/pairing_activation.rs"]
mod pairing_activation;
#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

#[path = "pairing_recovery/targets.rs"]
mod targets;

use hub_core::{
    bounded::BoundedString,
    governance::GovernanceRefs,
    ids::{GovernanceOpId, IrohEndpointId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DeviceRouteDirectAddresses,
        DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, RelayUrls, derive_manifest_id,
    },
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingRelayUrls, PairingSessionOffer, derive_pairing_transcript_digest,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
    },
    pairing_recovery::{PairingRecoveryCiphertext, PairingRecoveryDeviceSelector},
    wire::{PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PairingRecoveryExporterSecret,
    RootSigningKey, create_pairing_authorization_proposal, create_pairing_recovery_installed,
    create_pairing_recovery_request, open_pairing_recovery_bootstrap,
    pairing_recovery_exporter_context, prepare_pairing_recovery_request,
    seal_pairing_recovery_bootstrap, verify_pairing_recovery_installed,
    verify_pairing_recovery_request,
};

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

#[test]
fn recovery_roundtrip_accepts_authorization_ancestor_and_alternate_active_source() {
    let fixture = Fixture::new();
    assert!(
        !fixture
            .bundle
            .manifest
            .decode()
            .unwrap()
            .id_body
            .governance_heads
            .as_slice()
            .contains(&fixture.bundle.authorization_operation_id)
    );
    assert_ne!(
        fixture.source.device_id(),
        fixture.transcript.challenge.approver_device_id
    );
    let prepared = fixture.prepare(80);
    let context = prepared.exporter_context();
    assert_eq!(
        format!("{prepared:?}"),
        "PreparedPairingRecoveryRequest([PREPARED])"
    );
    let exporter = exporter_for_context(context);
    let request = create_pairing_recovery_request(&fixture.requester, prepared, &exporter).unwrap();
    assert_eq!(
        pairing_recovery_exporter_context(&request).unwrap(),
        context
    );
    let changed_context = fixture.prepare(81).exporter_context();
    assert_ne!(context, changed_context);
    let verified = fixture.verify_request(&request, &exporter);
    let bootstrap = seal_pairing_recovery_bootstrap(
        &fixture.source,
        &verified,
        &fixture.bundle,
        &exporter,
        &mut PatternEntropy(90),
    )
    .unwrap();
    let opened = open_pairing_recovery_bootstrap(
        fixture.requester.encryption_key(),
        &request,
        fixture.source.signing_key().public_key(),
        &exporter,
        &bootstrap,
    )
    .unwrap();
    assert_eq!(opened.bundle(), &fixture.bundle);

    let installed = create_pairing_recovery_installed(
        &fixture.requester,
        &request,
        &opened,
        &pairing_activation::pairing_activation(&fixture.requester, &fixture.bundle, 3),
    )
    .unwrap();
    verify_pairing_recovery_installed(&request, &bootstrap, &installed).unwrap();
    assert_eq!(
        installed.unsigned.bootstrap_hash,
        bootstrap.unsigned.metadata.bootstrap_hash
    );

    assert_eq!(
        format!("{exporter:?}"),
        "PairingRecoveryExporterSecret([REDACTED])"
    );
    assert!(format!("{opened:?}").contains("PLAINTEXT REDACTED"));
}

#[test]
fn request_wrong_device_exporter_and_tamper_fail_before_use() {
    let fixture = Fixture::new();
    let (request, exporter) = fixture.request(80);

    assert!(
        verify_pairing_recovery_request(
            &request,
            fixture.source_selector(),
            fixture.source_endpoint,
            &raw_exporter(71),
        )
        .is_err()
    );

    let wrong_requester = DeviceKeyBundle::generate(1, &mut PatternEntropy(100)).unwrap();
    assert!(
        prepare_pairing_recovery_request(
            &wrong_requester,
            &fixture.transcript,
            &fixture.proposal,
            fixture.source_selector(),
            fixture.source_endpoint,
            &mut PatternEntropy(101),
        )
        .is_err()
    );
    let prepared = fixture.prepare(102);
    assert!(create_pairing_recovery_request(&wrong_requester, prepared, &exporter).is_err());

    let mut tampered = request.clone();
    tampered.unsigned.source_endpoint_id = IrohEndpointId::from_bytes([0x92; 32]);
    assert!(
        verify_pairing_recovery_request(
            &tampered,
            fixture.source_selector(),
            tampered.unsigned.source_endpoint_id,
            &exporter,
        )
        .is_err()
    );
}

#[test]
fn bootstrap_tamper_wrong_keys_and_reused_request_get_fresh_encapsulation() {
    let fixture = Fixture::new();
    let (request, exporter) = fixture.request(80);
    let verified = fixture.verify_request(&request, &exporter);
    let mut wrong_authorization = fixture.bundle.clone();
    wrong_authorization.authorization_operation_id =
        fixture.other_authorization.unsigned.governance_op_id;
    wrong_authorization.authorization_operation = fixture.other_authorization.clone();
    assert!(
        seal_pairing_recovery_bootstrap(
            &fixture.source,
            &verified,
            &wrong_authorization,
            &exporter,
            &mut PatternEntropy(89),
        )
        .is_err()
    );
    let first = seal_pairing_recovery_bootstrap(
        &fixture.source,
        &verified,
        &fixture.bundle,
        &exporter,
        &mut PatternEntropy(90),
    )
    .unwrap();
    let second = seal_pairing_recovery_bootstrap(
        &fixture.source,
        &verified,
        &fixture.bundle,
        &exporter,
        &mut PatternEntropy(91),
    )
    .unwrap();
    assert_ne!(
        first.unsigned.metadata.encapsulation,
        second.unsigned.metadata.encapsulation
    );
    assert_ne!(
        first.unsigned.metadata.source_nonce,
        second.unsigned.metadata.source_nonce
    );

    let wrong_recipient = DeviceKeyBundle::generate(1, &mut PatternEntropy(110)).unwrap();
    assert!(
        open_pairing_recovery_bootstrap(
            wrong_recipient.encryption_key(),
            &request,
            fixture.source.signing_key().public_key(),
            &exporter,
            &first,
        )
        .is_err()
    );
    assert!(
        open_pairing_recovery_bootstrap(
            fixture.requester.encryption_key(),
            &request,
            fixture.requester.signing_key().public_key(),
            &exporter,
            &first,
        )
        .is_err()
    );

    let mut tampered = first.clone();
    let mut ciphertext = tampered.unsigned.ciphertext.as_slice().to_vec();
    ciphertext[0] ^= 0x80;
    tampered.unsigned.ciphertext = PairingRecoveryCiphertext::new(ciphertext).unwrap();
    assert!(
        open_pairing_recovery_bootstrap(
            fixture.requester.encryption_key(),
            &request,
            fixture.source.signing_key().public_key(),
            &exporter,
            &tampered,
        )
        .is_err()
    );
}

fn raw_exporter(byte: u8) -> PairingRecoveryExporterSecret {
    PairingRecoveryExporterSecret::try_from_bytes([byte; 32]).unwrap()
}

fn exporter_for_context(context: [u8; 32]) -> PairingRecoveryExporterSecret {
    PairingRecoveryExporterSecret::try_from_bytes(blake3::derive_key(
        "hub.test-pairing-recovery-exporter.v1",
        &context,
    ))
    .unwrap()
}

struct Fixture {
    root: RootSigningKey,
    source: DeviceKeyBundle,
    requester: DeviceKeyBundle,
    source_endpoint: IrohEndpointId,
    transcript: PairingPreAuthorizationTranscript,
    proposal: hub_core::pairing::PairingAuthorizationProposal,
    bundle: PairingBootstrapBundle,
    other_authorization: hub_core::governance::GovernanceEnvelope,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();

        let approver = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let source = DeviceKeyBundle::generate(1, &mut PatternEntropy(15)).unwrap();
        let requester = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let newer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(25)).unwrap();
        let approver_endpoint = IrohEndpointId::from_bytes([31; 32]);
        let requester_endpoint = IrohEndpointId::from_bytes([32; 32]);
        let source_endpoint = IrohEndpointId::from_bytes([36; 32]);
        let newer_endpoint = IrohEndpointId::from_bytes([37; 32]);
        let approver_route = route(&root, &approver);
        let authorize_approver = root
            .authorize_device(
                &approver,
                approver_endpoint,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let stale_manifest = manifest(
            &root,
            1,
            vec![authorize_approver.unsigned.governance_op_id],
            vec![entry(&approver, approver_endpoint)],
        );
        let stale_proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(stale_manifest.clone()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(vec![authorize_approver.clone()])
                .unwrap(),
            checkpoint: None,
        };
        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: PairingSessionId::from_bytes([33; 16]),
            expires_at_ms: 300_000,
            initiator_endpoint_id: requester_endpoint,
            initiator_device_id: requester.device_id(),
            proposed_device_generation: requester.generation(),
            signing_public_key: requester.signing_key().public_key(),
            encryption_public_key: requester.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([34; 32]),
        };
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id: offer.session_id,
                requested_account_id: root.account_id(),
                approver_endpoint_id: approver_endpoint,
                approver_device_id: approver.device_id(),
                approver_device_generation: approver.generation(),
                approver_manifest_id: stale_manifest.manifest_id,
                approver_encryption_public_key: approver.encryption_key().public_key(),
                approver_route: Some(approver_route),
                approver_nonce: PairingNonce::from_bytes([35; 32]),
                manifest_authority: pairing_manifest_authority(
                    &stale_proof,
                    &approver,
                    offer.session_id,
                ),

                ext: Default::default(),
            },
            offer,
        };
        let requester_route = route(&root, &requester);
        let proposal =
            create_pairing_authorization_proposal(&requester, &transcript, Some(requester_route))
                .unwrap();
        let authorization = root
            .authorize_pending_device(
                &requester,
                requester_endpoint,
                GovernanceRefs::new(vec![authorize_approver.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let source_route = route(&root, &source);
        let authorize_source = root
            .authorize_device(
                &source,
                source_endpoint,
                GovernanceRefs::new(vec![authorize_approver.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let mut newer_parents = vec![
            authorization.unsigned.governance_op_id,
            authorize_source.unsigned.governance_op_id,
        ];
        newer_parents.sort();
        let authorize_newer = root
            .authorize_device(
                &newer_device,
                newer_endpoint,
                GovernanceRefs::new(newer_parents).unwrap(),
                2,
            )
            .unwrap();
        let current_manifest = manifest(
            &root,
            3,
            vec![authorize_newer.unsigned.governance_op_id],
            vec![
                entry(&approver, approver_endpoint),
                entry(&source, source_endpoint),
                entry(&newer_device, newer_endpoint),
            ],
        );
        let bundle = PairingBootstrapBundle {
            ext: Default::default(),
            version: WireVersion::new(),
            session_id: proposal.session_id,
            transcript_digest: derive_pairing_transcript_digest(&transcript).unwrap(),
            authorization_operation_id: authorization.unsigned.governance_op_id,
            authorization_operation: authorization,
            source_device_id: source.device_id(),
            source_device_generation: source.generation(),
            source_endpoint_id: source_endpoint,
            source_route: Some(source_route),
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads: current_manifest.id_body.governance_heads.clone(),
                governance_page_records: 512,
                document_catalog_page_records: 256,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            manifest: hub_core::codec::CanonicalBytes::from_value(&(current_manifest))
                .expect("canonical manifest fixture"),
            account_route: None,
            document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
        };
        Self {
            root,
            source,
            requester,
            source_endpoint,
            transcript,
            proposal,
            bundle,
            other_authorization: authorize_source,
        }
    }

    fn source_selector(&self) -> PairingRecoveryDeviceSelector {
        PairingRecoveryDeviceSelector {
            account_id: self.root.account_id(),
            device_id: self.source.device_id(),
            device_generation: self.source.generation(),
        }
    }

    fn prepare(&self, entropy: u8) -> hub_crypto::PreparedPairingRecoveryRequest {
        prepare_pairing_recovery_request(
            &self.requester,
            &self.transcript,
            &self.proposal,
            self.source_selector(),
            self.source_endpoint,
            &mut PatternEntropy(entropy),
        )
        .unwrap()
    }

    fn request(
        &self,
        entropy: u8,
    ) -> (
        hub_core::pairing_recovery::PairingRecoveryRequest,
        PairingRecoveryExporterSecret,
    ) {
        let prepared = self.prepare(entropy);
        let exporter = exporter_for_context(prepared.exporter_context());
        let request =
            create_pairing_recovery_request(&self.requester, prepared, &exporter).unwrap();
        (request, exporter)
    }

    fn verify_request(
        &self,
        request: &hub_core::pairing_recovery::PairingRecoveryRequest,
        exporter: &PairingRecoveryExporterSecret,
    ) -> hub_crypto::VerifiedPairingRecoveryRequest {
        verify_pairing_recovery_request(
            request,
            self.source_selector(),
            self.source_endpoint,
            exporter,
        )
        .unwrap()
    }
}

fn pairing_manifest_authority(
    proof: &ManifestGovernanceProof,
    approver: &DeviceKeyBundle,
    session_id: PairingSessionId,
) -> ManifestAuthorityCarrier {
    let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
        &proof.manifest.decode().unwrap(),
        proof.governance_operations.as_slice(),
    )
    .unwrap();
    let binding = approver
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::Pairing(session_id),
            signer_device_id: approver.device_id(),
            signer_device_generation: approver.generation(),
            commitment,
        })
        .unwrap();
    ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding,
        inline_manifest_proof: Some(
            ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap(),
        ),
    }
}

fn route(root: &RootSigningKey, device: &DeviceKeyBundle) -> DeviceRouteEnvelope {
    let route = device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation: 1,
            issued_at_ms: 1_000,
            expires_at_ms: 2_000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    hub_crypto::verify_device_route_signature(device.signing_key().public_key(), &route).unwrap();
    route
}

fn entry(device: &DeviceKeyBundle, iroh_endpoint_id: IrohEndpointId) -> ActiveDeviceEntry {
    ActiveDeviceEntry {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id,
    }
}

fn manifest(
    root: &RootSigningKey,

    generation: u32,
    mut heads: Vec<GovernanceOpId>,
    mut entries: Vec<ActiveDeviceEntry>,
) -> DeviceManifest {
    entries.sort_by_key(|value| value.device_id);
    heads.sort();
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation,
        governance_heads: GovernanceRefs::new(heads).unwrap(),
        active_devices: ActiveDevices::new(entries).unwrap(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
