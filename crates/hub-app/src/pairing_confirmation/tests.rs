use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::encode_canonical_body,
    ids::{AccountId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    limits::{DIRECT_ADDRESS_STRING_BYTES, RELAY_URL_BYTES},
    manifest::{
        ActiveDeviceEntry, DeviceManifest, ManifestGovernanceProof, ManifestIdBody,
        ManifestProofBytes, TransportBindingUnsigned, derive_manifest_id,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingQrPayload, PairingRelayUrls, PairingSessionOffer, PairingSessionSecret,
    },
    wire::{
        PairingConfirmationCiphertext, PairingConfirmationRole, PairingMode, PairingNonce,
        WireVersion,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropyError, EntropySource, PairingExporterSecret, open_pairing_confirmation,
    seal_pairing_confirmation,
};

use super::prepare_validated_pairing_claim;
use crate::{
    PAIRING_PROVISIONAL_CLAIM_TTL_MS, PairingClaimReservation, PairingClaimToken,
    PairingSessionRegistry, PairingSessionRegistryError,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn validated_claim_confirms_both_roles_once() {
    let fixture = Fixture::new();
    let (mut registry, token) = fixture.proof_validated_registry();
    let exporter = PairingExporterSecret::try_from_bytes([70; 32]).unwrap();
    let approver_confirmation = fixture.approver_confirmation(&exporter);

    let response = prepare_validated_pairing_claim(
        &mut registry,
        token,
        &fixture.transcript,
        &exporter,
        &approver_confirmation,
        fixture.initiator.encryption_key(),
        &mut PatternEntropy(80),
        0,
        0,
    )
    .unwrap();
    assert_eq!(response.role, PairingConfirmationRole::INITIATOR);
    open_pairing_confirmation(
        fixture.approver.encryption_key(),
        &fixture.session_secret(),
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::INITIATOR,
        &response,
    )
    .unwrap();
    assert!(registry.validated_session_secret(token, 0, 0).is_ok());
    assert_eq!(
        registry.release_claim(token, 0, 0),
        Err(PairingSessionRegistryError::ClaimAlreadyValidated)
    );

    registry.mark_confirmation_validated(token, 0, 0).unwrap();
    assert_eq!(
        registry.validated_session_secret(token, 0, 0),
        Err(PairingSessionRegistryError::ClaimNotAwaitingConfirmation)
    );
}

#[test]
fn failed_confirmation_terminally_consumes_qr_session() {
    let fixture = Fixture::new();
    let (mut registry, token) = fixture.proof_validated_registry();
    let exporter = PairingExporterSecret::try_from_bytes([70; 32]).unwrap();
    let mut approver_confirmation = fixture.approver_confirmation(&exporter);
    let mut ciphertext = approver_confirmation.ciphertext.into_bytes();
    ciphertext[0] ^= 1;
    approver_confirmation.ciphertext = PairingConfirmationCiphertext::from_bytes(ciphertext);

    assert!(
        prepare_validated_pairing_claim(
            &mut registry,
            token,
            &fixture.transcript,
            &exporter,
            &approver_confirmation,
            fixture.initiator.encryption_key(),
            &mut PatternEntropy(80),
            0,
            0,
        )
        .is_err()
    );
    assert_eq!(
        registry.reserve_claim(fixture.session_id(), fixture.approver_endpoint_id(), 0, 1),
        Err(PairingSessionRegistryError::TerminalReplay)
    );
}

#[test]
fn validated_claim_timeout_is_terminal_not_retryable() {
    let fixture = Fixture::new();
    let (mut registry, _) = fixture.proof_validated_registry();
    assert_eq!(registry.prune(0, PAIRING_PROVISIONAL_CLAIM_TTL_MS), 1);
    assert_eq!(
        registry.reserve_claim(
            fixture.session_id(),
            fixture.approver_endpoint_id(),
            0,
            PAIRING_PROVISIONAL_CLAIM_TTL_MS,
        ),
        Err(PairingSessionRegistryError::TerminalReplay)
    );
}

struct Fixture {
    initiator: DeviceKeyBundle,
    approver: DeviceKeyBundle,
    transcript: PairingPreAuthorizationTranscript,
}

impl Fixture {
    const SESSION_SECRET: [u8; 32] = [60; 32];

    fn new() -> Self {
        let initiator = DeviceKeyBundle::generate(2, &mut PatternEntropy(10)).unwrap();
        let approver = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let account_id = AccountId::from_bytes([30; 32]);
        let approver_endpoint_id = IrohEndpointId::from_bytes([31; 32]);
        let transport_binding = approver
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id,
                device_id: approver.device_id(),
                device_generation: approver.generation(),
                iroh_endpoint_id: approver_endpoint_id,
                addressing_generation: 1,
                direct_addresses: BoundedVec::new(Vec::new()).unwrap(),
                relay_urls: BoundedVec::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: BoundedVec::new(Vec::new()).unwrap(),
            active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
                device_id: approver.device_id(),
                device_generation: approver.generation(),
                signing_public_key: approver.signing_key().public_key(),
                encryption_public_key: approver.encryption_key().public_key(),
                transport_binding: transport_binding.clone(),
            }])
            .unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([33; 32]),
        };
        let manifest_id = derive_manifest_id(&id_body).unwrap();
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: DeviceManifest {
                version: WireVersion::new(),
                manifest_id,
                id_body,
            },
            governance_operations: BoundedVec::new(Vec::new()).unwrap(),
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
            approver_transport_binding: transport_binding,
            approver_nonce: PairingNonce::from_bytes([43; 32]),
            manifest_authority:
                hub_core::manifest_authority::ManifestAuthorityCarrier::inline_for_pairing(
                    ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                    session_id,
                    approver.device_id(),
                    approver.generation(),
                    hub_core::wire::Ed25519Signature::from_bytes([44; 64]),
                )
                .unwrap(),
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

    fn proof_validated_registry(&self) -> (PairingSessionRegistry, PairingClaimToken) {
        let mut registry = PairingSessionRegistry::new();
        registry
            .create_local(
                PairingQrPayload {
                    version: WireVersion::new(),
                    offer: self.transcript.offer.clone(),
                    session_secret: self.session_secret(),
                },
                0,
                0,
            )
            .unwrap();
        let token = match registry
            .reserve_claim(self.session_id(), self.approver_endpoint_id(), 0, 0)
            .unwrap()
        {
            PairingClaimReservation::Reserved(token) => token,
            PairingClaimReservation::Busy => panic!("pairing claim unexpectedly busy"),
        };
        registry.mark_proof_validated(token, 0, 0).unwrap();
        (registry, token)
    }

    fn approver_confirmation(
        &self,
        exporter: &PairingExporterSecret,
    ) -> hub_core::pairing::PairingConfirmation {
        seal_pairing_confirmation(
            &self.session_secret(),
            exporter,
            &self.transcript,
            PairingConfirmationRole::APPROVER,
            &mut PatternEntropy(70),
        )
        .unwrap()
    }

    fn session_secret(&self) -> PairingSessionSecret {
        PairingSessionSecret::from_bytes(Self::SESSION_SECRET)
    }

    fn session_id(&self) -> PairingSessionId {
        self.transcript.offer.session_id
    }

    fn approver_endpoint_id(&self) -> IrohEndpointId {
        self.transcript.challenge.approver_endpoint_id
    }
}
