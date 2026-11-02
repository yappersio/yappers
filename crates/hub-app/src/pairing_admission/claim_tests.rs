//! A pairing approver's claim admission as the approver service drives it
//! (`PairingConfirmationService`): reserve the claim, check the offer it names, verify the
//! approver's root-signed proof, then record a failed attempt or validate the claim.

use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    ids::{DeviceId, IrohEndpointId, PairingSessionId},
    limits::{DIRECT_ADDRESS_STRING_BYTES, RELAY_URL_BYTES},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingQrPayload, PairingRelayUrls, PairingSessionOffer, PairingSessionSecret,
    },
    wire::{Ed25519PublicKey, PairingMode, PairingNonce, WireVersion, X25519PublicKey},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey,
};
use hub_net::AuthenticatedTransportPeer;
use hub_viewbase::validate_complete_governance;

use super::{
    PairingApproverAdmissionError, VerifiedPairingApproverProof, commit_verified_pairing_approver,
    validate_pairing_claim_offer, verify_pairing_approver_proof,
};
use crate::{
    MAX_PAIRING_ATTEMPTS, PairingClaimReservation, PairingClaimToken, PairingSessionRegistry,
    PairingSessionRegistryError,
};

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

struct ApproverFixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    endpoint: IrohEndpointId,
    proof: ManifestGovernanceProof,
}

impl ApproverFixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let endpoint = IrohEndpointSecret::from_bytes([30; 32]).endpoint_id();
        let authorize = root
            .authorize_device(
                &device,
                endpoint,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))
                .unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        Self {
            root,
            device,
            endpoint,
            proof: ManifestGovernanceProof {
                ext: Default::default(),
                version: WireVersion::new(),
                manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest))
                    .expect("canonical manifest fixture"),
                governance_operations: GovernanceProofOperations::new(vec![authorize]).unwrap(),
                checkpoint: None,
            },
        }
    }

    /// The approver's own authenticated transport peer.
    fn peer(&self) -> AuthenticatedTransportPeer {
        AuthenticatedTransportPeer::from_endpoint_id(self.endpoint)
    }

    fn transcript(&self, proof: &ManifestGovernanceProof) -> PairingPreAuthorizationTranscript {
        let manifest = proof.manifest.decode().unwrap();
        let entry = &manifest.id_body.active_devices.as_slice()[0];
        PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            offer: offer(),
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id: session_id(),
                requested_account_id: self.root.account_id(),
                approver_endpoint_id: self.endpoint,
                approver_device_id: self.device.device_id(),
                approver_device_generation: self.device.generation(),
                approver_manifest_id: proof.manifest.decode().unwrap().manifest_id,
                approver_encryption_public_key: entry.encryption_public_key,
                approver_route: None,
                approver_nonce: PairingNonce::from_bytes([44; 32]),
                manifest_authority: self.manifest_authority(proof),

                ext: Default::default(),
            },
        }
    }

    /// The approver device signs the pairing binding over the proof's exact closure.
    fn manifest_authority(&self, proof: &ManifestGovernanceProof) -> ManifestAuthorityCarrier {
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &proof.manifest.decode().unwrap(),
            proof.governance_operations.as_slice(),
        )
        .unwrap();
        let binding = self
            .device
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::Pairing(session_id()),
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                commitment,
            })
            .unwrap();
        ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding,
            inline_manifest_proof: Some(proof_bytes(proof)),
        }
    }

    fn add_newer_authorization(&self, proof: &mut ManifestGovernanceProof) {
        let newer = DeviceKeyBundle::generate(1, &mut PatternEntropy(60)).unwrap();
        let endpoint = IrohEndpointSecret::from_bytes([61; 32]).endpoint_id();
        let first = proof.governance_operations.as_slice()[0]
            .unsigned
            .governance_op_id;
        let authorize = self
            .root
            .authorize_device(
                &newer,
                endpoint,
                GovernanceRefs::new(vec![first]).unwrap(),
                1,
            )
            .unwrap();
        let mut operations = proof.governance_operations.clone().into_inner();
        operations.push(authorize);
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        proof.governance_operations = GovernanceProofOperations::new(operations).unwrap();
    }
}

/// Admits the reserved claim `token` for `transcript` as the approver service does: a claim
/// whose offer does not match fails an attempt, then the proof is verified against its inline
/// manifest proof, and the claim is validated or fails an attempt.
fn admit(
    registry: &mut PairingSessionRegistry,
    transcript: &PairingPreAuthorizationTranscript,
    token: PairingClaimToken,
    peer: AuthenticatedTransportPeer,
    now_monotonic_ms: u64,
) -> Result<VerifiedPairingApproverProof, PairingApproverAdmissionError> {
    if let Err(error) =
        validate_pairing_claim_offer(registry, transcript, token, peer, 0, now_monotonic_ms)
    {
        let _ = registry.record_failed_attempt(token, 0, now_monotonic_ms);
        return Err(error);
    }
    let verified = verify_pairing_approver_proof(transcript, &[], peer);
    match &verified {
        Ok(_) => commit_verified_pairing_approver(registry, token, 0, now_monotonic_ms)?,
        Err(_) => {
            registry.record_failed_attempt(token, 0, now_monotonic_ms)?;
        }
    }
    verified
}

#[test]
fn reserved_peer_with_complete_root_proof_is_admitted() {
    let fixture = ApproverFixture::new();
    let transcript = fixture.transcript(&fixture.proof);
    let (mut registry, token) = reserved(&fixture, transcript.offer.clone());

    let verified = admit(&mut registry, &transcript, token, fixture.peer(), 0).unwrap();

    assert_eq!(
        verified.manifest(),
        &fixture.proof.manifest.decode().unwrap()
    );
    assert_eq!(verified.device().device_id, fixture.device.device_id());
    assert_eq!(verified.device().iroh_endpoint_id, fixture.endpoint);
    assert!(matches!(
        admit(&mut registry, &transcript, token, fixture.peer(), 1),
        Err(PairingApproverAdmissionError::Registry(
            PairingSessionRegistryError::ClaimAlreadyValidated
        ))
    ));
    assert_eq!(
        registry.record_failed_attempt(token, 0, 1),
        Err(PairingSessionRegistryError::ClaimAlreadyValidated)
    );
}

#[test]
fn admission_rejects_wrong_peer_claim_or_changed_local_offer() {
    let fixture = ApproverFixture::new();
    let transcript = fixture.transcript(&fixture.proof);
    let (mut registry, token) = reserved(&fixture, transcript.offer.clone());
    let wrong_peer = AuthenticatedTransportPeer::from_endpoint_id(
        IrohEndpointSecret::from_bytes([90; 32]).endpoint_id(),
    );
    assert!(matches!(
        admit(&mut registry, &transcript, token, wrong_peer, 0),
        Err(PairingApproverAdmissionError::TransportPeerMismatch)
    ));

    let (mut registry, token) = reserved(&fixture, transcript.offer.clone());
    let mut changed = transcript.clone();
    changed.offer.expires_at_ms += 1;
    assert!(matches!(
        admit(&mut registry, &changed, token, fixture.peer(), 0),
        Err(PairingApproverAdmissionError::Registry(
            PairingSessionRegistryError::TranscriptOfferMismatch
        ))
    ));

    let mut registry = local_registry(transcript.offer.clone());
    let token = reserved_token(
        registry
            .reserve_claim(session_id(), wrong_peer.endpoint_id(), 0, 0)
            .unwrap(),
    );
    assert!(matches!(
        admit(&mut registry, &transcript, token, fixture.peer(), 0),
        Err(PairingApproverAdmissionError::Registry(
            PairingSessionRegistryError::ClaimTokenMismatch
        ))
    ));
}

#[test]
fn admission_rejects_bad_root_signature_and_incomplete_manifest_proof() {
    let fixture = ApproverFixture::new();
    let mut forged = fixture.proof.clone();
    let mut operations = forged.governance_operations.into_inner();
    let mut signature = operations[0].signature.into_bytes();
    signature[0] ^= 1;
    operations[0].signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
    forged.governance_operations = GovernanceProofOperations::new(operations).unwrap();
    let transcript = fixture.transcript(&forged);
    let (mut registry, token) = reserved(&fixture, transcript.offer.clone());
    assert!(matches!(
        admit(&mut registry, &transcript, token, fixture.peer(), 0),
        Err(PairingApproverAdmissionError::ManifestDoesNotMatchCompleteProof)
    ));

    // The binding can only commit to the manifest's exact closure, so a proof that carries
    // governance past its manifest no longer matches the committed authority. The transcript
    // shape check already recomputes the inline proof's commitment against the signed binding,
    // so this fails closed as an invalid transcript before any root signature is verified.
    let mut noncurrent = fixture.proof.clone();
    fixture.add_newer_authorization(&mut noncurrent);
    let mut transcript = fixture.transcript(&fixture.proof);
    transcript
        .challenge
        .manifest_authority
        .inline_manifest_proof = Some(proof_bytes(&noncurrent));
    let (mut registry, token) = reserved(&fixture, transcript.offer.clone());
    assert!(matches!(
        admit(&mut registry, &transcript, token, fixture.peer(), 0),
        Err(PairingApproverAdmissionError::InvalidTranscript)
    ));
}

#[test]
fn invalid_proofs_consume_attempt_budget_and_close_session() {
    let fixture = ApproverFixture::new();
    let mut forged = fixture.proof.clone();
    let mut operations = forged.governance_operations.into_inner();
    let mut signature = operations[0].signature.into_bytes();
    signature[0] ^= 1;
    operations[0].signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
    forged.governance_operations = GovernanceProofOperations::new(operations).unwrap();
    let transcript = fixture.transcript(&forged);
    let mut registry = local_registry(transcript.offer.clone());
    for attempt in 0..MAX_PAIRING_ATTEMPTS {
        let token = reserved_token(
            registry
                .reserve_claim(session_id(), fixture.endpoint, 0, u64::from(attempt))
                .unwrap(),
        );
        assert!(matches!(
            admit(
                &mut registry,
                &transcript,
                token,
                fixture.peer(),
                u64::from(attempt)
            ),
            Err(PairingApproverAdmissionError::ManifestDoesNotMatchCompleteProof)
        ));
    }
    assert_eq!(
        registry.reserve_claim(session_id(), fixture.endpoint, 0, 10),
        Err(PairingSessionRegistryError::TerminalReplay)
    );
}

fn reserved(
    fixture: &ApproverFixture,
    offer: PairingSessionOffer,
) -> (PairingSessionRegistry, PairingClaimToken) {
    let mut registry = local_registry(offer);
    let token = reserved_token(
        registry
            .reserve_claim(session_id(), fixture.endpoint, 0, 0)
            .unwrap(),
    );
    (registry, token)
}

fn local_registry(offer: PairingSessionOffer) -> PairingSessionRegistry {
    let mut registry = PairingSessionRegistry::new();
    registry
        .create_local(
            PairingQrPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                offer,
                session_secret: PairingSessionSecret::from_bytes([45; 32]),
            },
            0,
            0,
        )
        .unwrap();
    registry
}

fn offer() -> PairingSessionOffer {
    PairingSessionOffer {
        version: WireVersion::new(),
        mode: PairingMode::QR,
        session_id: session_id(),
        expires_at_ms: 300_000,
        initiator_endpoint_id: IrohEndpointId::from_bytes([40; 32]),
        initiator_device_id: DeviceId::from_bytes([41; 32]),
        proposed_device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes([42; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([43; 32]),
        direct_addresses: PairingDirectAddresses::new(vec![
            BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".to_owned()).unwrap(),
        ])
        .unwrap(),
        relay_urls: PairingRelayUrls::new(vec![
            BoundedString::<RELAY_URL_BYTES>::new("https://relay.example/".to_owned()).unwrap(),
        ])
        .unwrap(),
        initiator_nonce: PairingNonce::from_bytes([44; 32]),
    }
}

fn session_id() -> PairingSessionId {
    PairingSessionId::from_bytes([39; 16])
}

fn proof_bytes(proof: &ManifestGovernanceProof) -> ManifestProofBytes {
    ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap()
}

fn reserved_token(reservation: PairingClaimReservation) -> PairingClaimToken {
    match reservation {
        PairingClaimReservation::Reserved(token) => token,
        PairingClaimReservation::Busy => panic!("pairing claim unexpectedly busy"),
    }
}
