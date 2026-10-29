//! The existing identity transcript fixture, copied locally for mailbox slot lifecycle tests.
use super::*;
use hub_core::{
    bounded::BoundedString,
    governance::GovernanceRefs,
    ids::{IrohEndpointId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingRelayUrls, PairingSessionOffer,
    },
    wire::{PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle};
use hub_viewbase::validate_complete_governance;
const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

/// Builds the existing deterministic root-approved challenge for this synthetic device.
pub(super) fn transcript(
    initiator: &DeviceKeyBundle,
    session_id: PairingSessionId,
) -> PairingPreAuthorizationTranscript {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account_id = root.account_id();
    let approver = DeviceKeyBundle::generate(1, &mut Entropy(20)).unwrap();
    let approver_endpoint_id = IrohEndpointId::from_bytes([31; 32]);
    let authorization = root
        .authorize_device(
            &approver,
            approver_endpoint_id,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let governance_operations = vec![authorization];
    let manifest = validate_complete_governance(account_id, &governance_operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(&manifest).unwrap(),
        governance_operations: GovernanceProofOperations::new(governance_operations).unwrap(),
        checkpoint: None,
    };
    let proof_bytes = ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap();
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
    let manifest_authority = ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding,
        inline_manifest_proof: Some(proof_bytes),
    };
    PairingPreAuthorizationTranscript {
        version: WireVersion::new(),
        offer: PairingSessionOffer {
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
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([42; 32]),
        },
        challenge: PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: account_id,
            approver_endpoint_id,
            approver_device_id: approver.device_id(),
            approver_device_generation: approver.generation(),
            approver_manifest_id: manifest.manifest_id,
            approver_encryption_public_key: approver.encryption_key().public_key(),
            approver_route: None,
            approver_nonce: PairingNonce::from_bytes([43; 32]),
            manifest_authority,

            ext: Default::default(),
        },
    }
}
