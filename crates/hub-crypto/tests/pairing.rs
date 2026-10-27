#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, PairingSessionId},
    limits::{DIRECT_ADDRESS_STRING_BYTES, RELAY_URL_BYTES},
    manifest::{
        ActiveDeviceEntry, DeviceManifest, DeviceRouteDirectAddresses, DeviceRouteEnvelope,
        DeviceRouteHintMode, DeviceRouteUnsigned, ManifestGovernanceProof, ManifestIdBody,
        ManifestProofBytes, RelayUrls, derive_manifest_id,
    },
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
    pairing::{
        PairingApproverChallenge, PairingAuthorizationProposal, PairingDirectAddresses,
        PairingPreAuthorizationTranscript, PairingRelayUrls, PairingSessionOffer,
        PairingSessionSecret,
    },
    wire::{
        Ed25519Signature, PairingConfirmationCiphertext, PairingConfirmationRole, PairingMode,
        PairingNonce, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PairingExporterSecret,
    create_pairing_authorization_proposal, open_pairing_confirmation, pairing_exporter_context,
    seal_pairing_confirmation, verify_device_route_signature,
    verify_pairing_authorization_proposal, verify_pairing_initial_route_for_manifest,
};

const PAIRING_VECTOR: &str =
    include_str!("../../../testdata/crypto-v1/hub-pairing-psk-confirmation.txt");
#[path = "pairing/mailbox_proposals.rs"]
mod mailbox_proposals;
#[path = "pairing/target_binding.rs"]
mod target_binding;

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

#[test]
fn both_roles_confirm_exact_transcript_and_fresh_encapsulations() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let mut entropy = PatternEntropy(80);

    let approver = seal_pairing_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::APPROVER,
        &mut entropy,
    )
    .unwrap();
    open_pairing_confirmation(
        fixture.initiator.encryption_key(),
        &secret,
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::APPROVER,
        &approver,
    )
    .unwrap();

    let initiator = seal_pairing_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::INITIATOR,
        &mut entropy,
    )
    .unwrap();
    open_pairing_confirmation(
        fixture.approver.encryption_key(),
        &secret,
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::INITIATOR,
        &initiator,
    )
    .unwrap();

    let another_approver = seal_pairing_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::APPROVER,
        &mut entropy,
    )
    .unwrap();
    assert_ne!(approver.encapsulation, another_approver.encapsulation);
}

#[test]
fn secret_exporter_transcript_role_recipient_and_ciphertext_swaps_fail() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let confirmation = seal_pairing_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::APPROVER,
        &mut PatternEntropy(80),
    )
    .unwrap();

    let wrong_secret = PairingSessionSecret::from_bytes([72; 32]);
    assert!(
        open_pairing_confirmation(
            fixture.initiator.encryption_key(),
            &wrong_secret,
            &exporter,
            &fixture.transcript,
            PairingConfirmationRole::APPROVER,
            &confirmation,
        )
        .is_err()
    );

    let wrong_exporter = PairingExporterSecret::try_from_bytes([73; 32]).unwrap();
    assert!(
        open_pairing_confirmation(
            fixture.initiator.encryption_key(),
            &secret,
            &wrong_exporter,
            &fixture.transcript,
            PairingConfirmationRole::APPROVER,
            &confirmation,
        )
        .is_err()
    );

    let mut changed_transcript = fixture.transcript.clone();
    changed_transcript.offer.initiator_nonce = PairingNonce::from_bytes([74; 32]);
    assert!(
        open_pairing_confirmation(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &changed_transcript,
            PairingConfirmationRole::APPROVER,
            &confirmation,
        )
        .is_err()
    );

    let mut changed_endpoint = fixture.transcript.clone();
    changed_endpoint.offer.initiator_endpoint_id = IrohEndpointId::from_bytes([75; 32]);
    assert!(
        open_pairing_confirmation(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &changed_endpoint,
            PairingConfirmationRole::APPROVER,
            &confirmation,
        )
        .is_err()
    );

    let mut changed_account = fixture.transcript.clone();
    changed_account.challenge.requested_account_id = AccountId::from_bytes([76; 32]);
    assert!(
        open_pairing_confirmation(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &changed_account,
            PairingConfirmationRole::APPROVER,
            &confirmation,
        )
        .is_err()
    );

    let mut changed_device_key = fixture.transcript.clone();
    changed_device_key.offer.encryption_public_key = fixture.approver.encryption_key().public_key();
    assert!(
        open_pairing_confirmation(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &changed_device_key,
            PairingConfirmationRole::APPROVER,
            &confirmation,
        )
        .is_err()
    );

    assert!(
        open_pairing_confirmation(
            fixture.approver.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            PairingConfirmationRole::INITIATOR,
            &confirmation,
        )
        .is_err()
    );

    let unrelated = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
    assert!(
        open_pairing_confirmation(
            unrelated.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            PairingConfirmationRole::APPROVER,
            &confirmation,
        )
        .is_err()
    );

    let mut tampered = confirmation.clone();
    let mut ciphertext = tampered.ciphertext.into_bytes();
    ciphertext[0] ^= 1;
    tampered.ciphertext = PairingConfirmationCiphertext::from_bytes(ciphertext);
    assert!(
        open_pairing_confirmation(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            PairingConfirmationRole::APPROVER,
            &tampered,
        )
        .is_err()
    );

    let mut tampered = confirmation.clone();
    let mut encapsulation = tampered.encapsulation.into_bytes();
    encapsulation[0] ^= 1;
    tampered.encapsulation = hub_core::wire::HpkeEncapsulation::from_bytes(encapsulation);
    assert!(
        open_pairing_confirmation(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            PairingConfirmationRole::APPROVER,
            &tampered,
        )
        .is_err()
    );
}

#[test]
fn pairing_secrets_have_redacted_debug() {
    let qr = PairingSessionSecret::from_bytes([0xab; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([0xcd; 32]).unwrap();
    assert_eq!(format!("{qr:?}"), "PairingSessionSecret([REDACTED])");
    assert_eq!(format!("{exporter:?}"), "PairingExporterSecret([REDACTED])");
    assert!(!format!("{qr:?}{exporter:?}").contains("171"));
    assert!(!format!("{qr:?}{exporter:?}").contains("205"));
}

#[test]
fn zero_qr_secret_and_zero_exporter_fail_closed() {
    assert!(PairingExporterSecret::try_from_bytes([0; 32]).is_err());

    let fixture = Fixture::new();
    let zero_secret = PairingSessionSecret::from_bytes([0; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    assert!(
        seal_pairing_confirmation(
            &zero_secret,
            &exporter,
            &fixture.transcript,
            PairingConfirmationRole::APPROVER,
            &mut PatternEntropy(80),
        )
        .is_err()
    );
}

#[test]
fn stable_authorization_proposal_is_device_signed_and_transcript_bound() {
    let fixture = Fixture::new();
    let initial_route = route(
        fixture.transcript.challenge.requested_account_id,
        &fixture.initiator,
        1,
    );
    let proposal = create_pairing_authorization_proposal(
        &fixture.initiator,
        &fixture.transcript,
        Some(initial_route),
    )
    .unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap();
    assert_eq!(verified.proposal(), &proposal);
    assert_eq!(
        proposal.stable_device_proof.unsigned.iroh_endpoint_id,
        fixture.transcript.offer.initiator_endpoint_id
    );
    assert_eq!(
        proposal.initial_route.as_ref().unwrap().unsigned.hint_mode,
        DeviceRouteHintMode::ENDPOINT_ONLY
    );
    assert_eq!(
        proposal
            .initial_route
            .as_ref()
            .unwrap()
            .unsigned
            .route_generation,
        1
    );

    let mut tampered = proposal.clone();
    tampered.stable_device_proof.device_signature = Ed25519Signature::from_bytes([99; 64]);
    assert!(verify_pairing_authorization_proposal(&tampered, &fixture.transcript).is_err());

    let mut changed_transcript = fixture.transcript.clone();
    changed_transcript.offer.initiator_nonce = PairingNonce::from_bytes([98; 32]);
    assert!(verify_pairing_authorization_proposal(&proposal, &changed_transcript).is_err());

    assert!(
        create_pairing_authorization_proposal(&fixture.approver, &fixture.transcript, None)
            .is_err()
    );
    let mut invalid_route = proposal.initial_route.unwrap();
    invalid_route.unsigned.route_generation = 0;
    assert!(
        create_pairing_authorization_proposal(
            &fixture.initiator,
            &fixture.transcript,
            Some(invalid_route),
        )
        .is_err()
    );
}

#[test]
fn initial_route_signature_is_checked_only_for_manifest_cache_admission() {
    let fixture = Fixture::new();
    let proposal = create_pairing_authorization_proposal(
        &fixture.initiator,
        &fixture.transcript,
        Some(route(
            fixture.transcript.challenge.requested_account_id,
            &fixture.initiator,
            1,
        )),
    )
    .unwrap();
    let mut tampered = proposal.clone();
    tampered.initial_route.as_mut().unwrap().device_signature =
        Ed25519Signature::from_bytes([99; 64]);
    assert!(verify_pairing_authorization_proposal(&tampered, &fixture.transcript).is_ok());
    assert_eq!(
        verify_pairing_initial_route_for_manifest(&tampered, &proposal_manifest(&proposal))
            .unwrap_err(),
        hub_crypto::CryptoError::InvalidSignature
    );
}

#[test]
fn checked_in_pairing_confirmation_vector_is_exact() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let context = pairing_exporter_context(&fixture.transcript).unwrap();
    let approver = seal_pairing_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::APPROVER,
        &mut PatternEntropy(80),
    )
    .unwrap();
    let initiator = seal_pairing_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::INITIATOR,
        &mut PatternEntropy(81),
    )
    .unwrap();

    assert_eq!(context.as_slice(), vector_field("exporter_context"));
    assert_eq!(
        approver.encapsulation.as_bytes().as_slice(),
        vector_field("approver_encapsulation")
    );
    assert_eq!(
        approver.ciphertext.as_bytes().as_slice(),
        vector_field("approver_ciphertext")
    );
    assert_eq!(
        initiator.encapsulation.as_bytes().as_slice(),
        vector_field("initiator_encapsulation")
    );
    assert_eq!(
        initiator.ciphertext.as_bytes().as_slice(),
        vector_field("initiator_ciphertext")
    );
}

#[test]
#[ignore = "manual Hub pairing vector regeneration"]
fn print_pairing_confirmation_vector() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let context = pairing_exporter_context(&fixture.transcript).unwrap();
    let approver = seal_pairing_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::APPROVER,
        &mut PatternEntropy(80),
    )
    .unwrap();
    let initiator = seal_pairing_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::INITIATOR,
        &mut PatternEntropy(81),
    )
    .unwrap();

    println!("exporter_context={}", hex(&context));
    println!(
        "approver_encapsulation={}",
        hex(approver.encapsulation.as_bytes())
    );
    println!(
        "approver_ciphertext={}",
        hex(approver.ciphertext.as_bytes())
    );
    println!(
        "initiator_encapsulation={}",
        hex(initiator.encapsulation.as_bytes())
    );
    println!(
        "initiator_ciphertext={}",
        hex(initiator.ciphertext.as_bytes())
    );
}

struct Fixture {
    initiator: DeviceKeyBundle,
    approver: DeviceKeyBundle,
    transcript: PairingPreAuthorizationTranscript,
}

impl Fixture {
    fn new() -> Self {
        let initiator = DeviceKeyBundle::generate(2, &mut PatternEntropy(10)).unwrap();
        let approver = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let account_id = root.account_id();

        let approver_endpoint_id = IrohEndpointId::from_bytes([31; 32]);
        let approver_route = route(account_id, &approver, 1);
        let authorize_approver = root
            .authorize_device(
                &approver,
                approver_endpoint_id,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: BoundedVec::new(vec![authorize_approver.unsigned.governance_op_id])
                .unwrap(),
            active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
                device_id: approver.device_id(),
                device_generation: approver.generation(),
                signing_public_key: approver.signing_key().public_key(),
                encryption_public_key: approver.encryption_key().public_key(),
                iroh_endpoint_id: approver_endpoint_id,
            }])
            .unwrap(),
        };
        let manifest_id = derive_manifest_id(&id_body).unwrap();
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(
                &(DeviceManifest {
                    version: WireVersion::new(),
                    manifest_id,
                    id_body,
                }),
            )
            .expect("canonical manifest fixture"),
            governance_operations: BoundedVec::new(vec![authorize_approver]).unwrap(),
            checkpoint: None,
        };
        let session_id = PairingSessionId::from_bytes([40; 16]);
        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            expires_at_ms: 300_000,
            initiator_endpoint_id: IrohEndpointId::from_bytes([41; 32]),
            initiator_device_id: initiator.device_id(),
            proposed_device_generation: initiator.generation(),
            signing_public_key: initiator.signing_key().public_key(),
            encryption_public_key: initiator.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(vec![
                BoundedString::<RELAY_URL_BYTES>::new("https://relay.example/".into()).unwrap(),
            ])
            .unwrap(),
            initiator_nonce: PairingNonce::from_bytes([42; 32]),
        };
        let challenge = PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: account_id,
            approver_endpoint_id,
            approver_device_id: approver.device_id(),
            approver_device_generation: approver.generation(),
            approver_manifest_id: manifest_id,
            approver_encryption_public_key: approver.encryption_key().public_key(),
            approver_route: Some(approver_route),
            approver_nonce: PairingNonce::from_bytes([43; 32]),
            manifest_authority: pairing_manifest_authority(&proof, &approver, session_id),

            ext: Default::default(),
        };
        Self {
            initiator,
            approver,
            transcript: PairingPreAuthorizationTranscript {
                version: WireVersion::new(),
                offer,
                challenge,
            },
        }
    }
}

fn proposal_manifest(proposal: &PairingAuthorizationProposal) -> DeviceManifest {
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: proposal.requested_account_id,
        generation: 1,
        governance_heads: BoundedVec::new(Vec::new()).unwrap(),
        active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
            device_id: proposal.initiator_device_id,
            device_generation: proposal.proposed_device_generation,
            signing_public_key: proposal.signing_public_key,
            encryption_public_key: proposal.encryption_public_key,
            iroh_endpoint_id: proposal.stable_device_proof.unsigned.iroh_endpoint_id,
        }])
        .unwrap(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

fn route(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    route_generation: u64,
) -> DeviceRouteEnvelope {
    let route = device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation,
            issued_at_ms: 1_000,
            expires_at_ms: 2_000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    verify_device_route_signature(device.signing_key().public_key(), &route).unwrap();
    route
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

fn hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

fn vector_field(name: &str) -> Vec<u8> {
    let value = PAIRING_VECTOR
        .lines()
        .filter_map(|line| line.split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
        .unwrap();
    data_encoding::HEXLOWER.decode(value.as_bytes()).unwrap()
}
