//! Real current account keys produce deterministic target-bound proposals without root use.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    ids::PairingSessionId,
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingRelayUrls, PairingSessionOffer,
    },
    wire::{PairingMode, PairingNonce, WireVersion},
};
use hub_store::mailbox::test_support::{Fixture, owner_image, owner_service};

pub(super) fn transcript(f: &Fixture) -> PairingPreAuthorizationTranscript {
    let session_id = PairingSessionId::from_bytes([77; 16]);
    let proof = ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: CanonicalBytes::from_value(f.local.manifest()).unwrap(),
        governance_operations: GovernanceProofOperations::new(
            f.local.authority.operations().to_vec(),
        )
        .unwrap(),
        checkpoint: None,
        ext: Default::default(),
    };
    let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
        f.local.manifest(),
        f.local.authority.operations(),
    )
    .unwrap();
    let binding = f
        .local
        .device
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::Pairing(session_id),
            signer_device_id: f.local.device.device_id(),
            signer_device_generation: f.local.device.generation(),
            commitment,
            ext: Default::default(),
        })
        .unwrap();
    PairingPreAuthorizationTranscript {
        version: WireVersion::new(),
        offer: PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            expires_at_ms: 10_000,
            initiator_endpoint_id: f.peer.endpoint.endpoint_id(),
            initiator_device_id: f.peer.device.device_id(),
            proposed_device_generation: f.peer.device.generation(),
            signing_public_key: f.peer.device.signing_key().public_key(),
            encryption_public_key: f.peer.device.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::new("127.0.0.1:4040".to_owned()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([78; 32]),
        },
        challenge: PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: f.local.account(),
            approver_endpoint_id: f.local.endpoint.endpoint_id(),
            approver_device_id: f.local.device.device_id(),
            approver_device_generation: f.local.device.generation(),
            approver_manifest_id: f.local.manifest().manifest_id,
            approver_encryption_public_key: f.local.device.encryption_key().public_key(),
            approver_route: None,
            approver_nonce: PairingNonce::from_bytes([79; 32]),
            manifest_authority: ManifestAuthorityCarrier {
                version: WireVersion::new(),
                binding,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                ),
            },
            ext: Default::default(),
        },
    }
}

pub(super) fn install(f: &Fixture) {
    let image = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), owner_image(f, 1, 1, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(image).unwrap();
}

#[test]
fn known_targets_produce_exact_complete_and_repeatable_device_held_proofs() {
    let f = Fixture::new();
    install(&f);
    let mut transcript = transcript(&f);
    transcript.challenge.ext = challenge_extensions(&f.store, f.local.account(), |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    let first = authorization_proposal_for_targets(&f.peer.device, &transcript, None).unwrap();
    let second = authorization_proposal_for_targets(&f.peer.device, &transcript, None).unwrap();
    assert_eq!(
        encode_canonical_body(&first).unwrap(),
        encode_canonical_body(&second).unwrap()
    );
    hub_crypto::verify_pairing_authorization_proposal(&first, &transcript).unwrap();
    let batch = first.ext.slot_proposals.as_ref().unwrap().decode().unwrap();
    let targets = transcript.challenge.known_slot_targets().unwrap();
    assert_eq!(batch.proposals.len(), targets.len());
    for (target, exact) in targets.iter().zip(batch.proposals.as_slice()) {
        let proposed = exact.decode().unwrap();
        let key = f
            .peer
            .device
            .derive_mailbox_slot(target.store_id, target.allocation)
            .unwrap();
        assert_eq!(proposed.store_id, target.store_id);
        assert_eq!(proposed.allocation, target.allocation);
        assert_eq!(proposed.slot_key, key.public_key().into_bytes());
    }
}

#[test]
fn no_targets_has_no_batch_and_critical_children_get_no_proposal() {
    let f = Fixture::new();
    let mut transcript = transcript(&f);
    let empty = authorization_proposal_for_targets(&f.peer.device, &transcript, None).unwrap();
    assert!(empty.ext.slot_proposals.is_none());
    install(&f);
    let ext = challenge_extensions(&f.store, f.local.account(), |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    let mut targets = ext.slot_targets.unwrap().as_slice().to_vec();
    let mut raw = targets.first().unwrap().as_bytes().to_vec();
    raw.extend_from_slice(&[3, 3, 1, 9]);
    *targets.first_mut().unwrap() = CanonicalBytes::from_bytes_preserving_unknown(raw).unwrap();
    transcript.challenge.ext.slot_targets =
        Some(PairingSlotTargets::from_targets(targets).unwrap());
    let known = transcript.challenge.known_slot_targets().unwrap();
    let proposal = authorization_proposal_for_targets(&f.peer.device, &transcript, None).unwrap();
    assert_eq!(
        proposal
            .ext
            .slot_proposals
            .unwrap()
            .decode()
            .unwrap()
            .proposals
            .len(),
        known.len()
    );
    transcript.challenge.ext = postcard::from_bytes(&[3, 3, 1, 9]).unwrap();
    assert_eq!(
        authorization_proposal_for_targets(&f.peer.device, &transcript, None).unwrap_err(),
        CryptoError::UnsupportedMailboxBody
    );
}
