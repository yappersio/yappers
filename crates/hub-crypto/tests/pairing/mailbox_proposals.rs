//! Current pairing verifies field-3 slot possession and signatures before root approval.

use super::*;
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    mailbox_next::{
        bootstrap::{PairingSlotTarget, SlotProposal, SlotProposalBatch},
        ids::{AllocationId, StoreId},
    },
    pairing::{PairingAuthorizationProposal, PairingSlotProposals, PairingSlotTargets},
    wire::Ed25519Signature,
};
use hub_crypto::{
    CryptoError, create_pairing_authorization_proposal_with_slot_proposals,
    mailbox_next::{SlotProposalContext, slot_id},
};

pub(super) fn fixture() -> Fixture {
    let mut fixture = Fixture::new();
    fixture.transcript.challenge.ext.slot_targets = Some(
        PairingSlotTargets::from_targets(vec![
            CanonicalBytes::from_value(&PairingSlotTarget {
                store_id: StoreId::from_bytes([71; 16]),
                allocation: AllocationId::from_bytes([72; 32]),
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
    );
    fixture
}

pub(super) fn proposal(fixture: &Fixture) -> PairingAuthorizationProposal {
    let account = fixture.transcript.challenge.requested_account_id;
    let digest = hub_core::pairing::derive_pairing_transcript_digest(&fixture.transcript).unwrap();
    let context = SlotProposalContext::pairing(*digest.as_bytes());
    let store = StoreId::from_bytes([71; 16]);
    let allocation = AllocationId::from_bytes([72; 32]);
    let key = fixture
        .initiator
        .derive_mailbox_slot(store, allocation)
        .unwrap();
    let slot = key
        .sign_slot_proposal(
            account,
            fixture.initiator.device_id(),
            fixture.initiator.generation(),
            &context,
            SlotProposal {
                store_id: store,
                allocation,
                slot: slot_id(key.public_key(), store).unwrap(),
                slot_key: key.public_key().into_bytes(),
                slot_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    let batch = fixture
        .initiator
        .sign_mailbox_slot_proposals(
            &context,
            SlotProposalBatch {
                account,
                device: fixture.initiator.device_id(),
                generation: fixture.initiator.generation(),
                purpose: context.purpose(),
                context: *context.digest(),
                proposals: BoundedVec::new(vec![CanonicalBytes::from_value(&slot).unwrap()])
                    .unwrap(),
                device_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    create_pairing_authorization_proposal_with_slot_proposals(
        &fixture.initiator,
        &fixture.transcript,
        None,
        &batch,
    )
    .unwrap()
}

#[test]
fn current_pairing_proposal_accepts_exact_device_held_slot_proofs() {
    let fixture = fixture();
    let proposal = proposal(&fixture);
    let verified = verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap();
    assert_eq!(verified.proposal(), &proposal);
    assert!(verified.proposal().ext.slot_proposals.is_some());
}

#[test]
fn valid_stable_device_proof_cannot_hide_a_bad_slot_batch_signature() {
    let fixture = fixture();
    let mut proposal = proposal(&fixture);
    let mut batch = proposal
        .ext
        .slot_proposals
        .as_ref()
        .unwrap()
        .decode()
        .unwrap();
    batch.device_signature = Ed25519Signature::from_bytes([9; 64]);
    proposal.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&batch).unwrap());
    hub_crypto::verify_pairing_stable_device_proof(
        proposal.signing_public_key,
        &proposal.stable_device_proof,
    )
    .unwrap();
    assert_eq!(
        verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn valid_stable_device_proof_cannot_hide_a_bad_individual_slot_signature() {
    let fixture = fixture();
    let mut proposal = proposal(&fixture);
    let mut batch = proposal
        .ext
        .slot_proposals
        .as_ref()
        .unwrap()
        .decode()
        .unwrap();
    let mut slots = batch.proposals.into_inner();
    let mut slot = slots.first().unwrap().decode().unwrap();
    slot.slot_signature = Ed25519Signature::from_bytes([9; 64]);
    *slots.first_mut().unwrap() = CanonicalBytes::from_value(&slot).unwrap();
    batch.proposals = BoundedVec::new(slots).unwrap();
    proposal.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&batch).unwrap());
    assert_eq!(
        verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn unknown_critical_proposal_fields_never_return_verified_authority() {
    let fixture = Fixture::new();
    let mut proposal =
        create_pairing_authorization_proposal(&fixture.initiator, &fixture.transcript, None)
            .unwrap();
    proposal.ext = postcard::from_bytes(&[3, 1, 1, 0xa5]).unwrap();
    assert_eq!(
        verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap_err(),
        CryptoError::UnsupportedMailboxBody
    );
}
