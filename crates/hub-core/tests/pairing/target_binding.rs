//! One pure membership rule binds proposals to exactly the understood challenge targets.
use super::{
    authorization_proposal,
    target_vectors::{target, with_targets},
    transcript,
};
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    mailbox_next::{
        bootstrap::{PairingSlotTarget, SlotProposal, SlotProposalBatch, SlotProposalPurpose},
        ids::SlotId,
    },
    pairing::{
        PairingAuthorizationProposal, PairingPreAuthorizationTranscript, PairingSlotProposals,
        derive_pairing_transcript_digest,
    },
    wire::Ed25519Signature,
};

fn proposal(
    value: &PairingPreAuthorizationTranscript,
    targets: &[CanonicalBytes<PairingSlotTarget, 112>],
) -> PairingAuthorizationProposal {
    let mut proposal = authorization_proposal();
    proposal.transcript_digest = derive_pairing_transcript_digest(value).unwrap();
    proposal.stable_device_proof.unsigned.transcript_digest = proposal.transcript_digest;
    let batch = SlotProposalBatch {
        account: proposal.requested_account_id,
        device: proposal.initiator_device_id,
        generation: proposal.proposed_device_generation,
        purpose: SlotProposalPurpose::PAIRING,
        context: *proposal.transcript_digest.as_bytes(),
        proposals: BoundedVec::new(
            targets
                .iter()
                .map(|target| {
                    let target = target.decode().unwrap();
                    CanonicalBytes::from_value(&SlotProposal {
                        store_id: target.store_id,
                        allocation: target.allocation,
                        slot: SlotId::from_bytes([17; 16]),
                        slot_key: [18; 32],
                        slot_signature: Ed25519Signature::from_bytes([19; 64]),
                        ext: Default::default(),
                    })
                    .unwrap()
                })
                .collect(),
        )
        .unwrap(),
        device_signature: Ed25519Signature::from_bytes([20; 64]),
        ext: Default::default(),
    };
    proposal.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&batch).unwrap());
    proposal
}

#[test]
fn exact_coverage_is_valid_and_absence_preserves_ignorable_field_semantics() {
    let value = with_targets(3);
    let entries = value
        .challenge
        .ext
        .slot_targets
        .as_ref()
        .unwrap()
        .as_slice();
    let mut exact = proposal(&value, entries);
    exact.validate_for_transcript(&value).unwrap();
    exact.ext.slot_proposals = None;
    exact.validate_for_transcript(&value).unwrap();
}

#[test]
fn extra_missing_foreign_allocation_or_targetless_batches_are_refused() {
    let one = with_targets(1);
    assert!(
        proposal(&one, &[target(1, 21), target(2, 22)])
            .validate_for_transcript(&one)
            .is_err()
    );
    assert!(
        proposal(&one, &[target(1, 99)])
            .validate_for_transcript(&one)
            .is_err()
    );
    let three = with_targets(3);
    assert!(
        proposal(&three, &[target(1, 21), target(2, 22)])
            .validate_for_transcript(&three)
            .is_err()
    );
    let empty = transcript();
    assert!(
        proposal(&empty, &[target(1, 21)])
            .validate_for_transcript(&empty)
            .is_err()
    );
}

#[test]
fn changing_a_target_or_fresh_nonce_changes_digest_and_refuses_the_frozen_batch() {
    let value = with_targets(1);
    let frozen = proposal(&value, &[target(1, 21)]);
    let digest = derive_pairing_transcript_digest(&value).unwrap();
    let mut changed = value.clone();
    changed.challenge.ext.slot_targets =
        Some(hub_core::pairing::PairingSlotTargets::from_targets(vec![target(1, 22)]).unwrap());
    assert_ne!(derive_pairing_transcript_digest(&changed).unwrap(), digest);
    assert!(frozen.validate_for_transcript(&changed).is_err());
    let mut next = value;
    next.offer.initiator_nonce = hub_core::wire::PairingNonce::from_bytes([99; 32]);
    assert_ne!(derive_pairing_transcript_digest(&next).unwrap(), digest);
    assert!(frozen.validate_for_transcript(&next).is_err());
}
