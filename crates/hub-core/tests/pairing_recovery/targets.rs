//! Full target/proposal regions fit the approved recovery cap; membership is shared.
use super::*;
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    mailbox_next::{
        bootstrap::{PairingSlotTarget, SlotProposal, SlotProposalBatch, SlotProposalPurpose},
        ids::{AllocationId, SlotId, StoreId},
    },
    pairing::{PairingSlotProposals, PairingSlotTargets, derive_pairing_transcript_digest},
};

fn varint(mut value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    while value >= 128 {
        bytes.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    bytes.push(value as u8);
    bytes
}
fn fill_region<T: serde::Serialize + serde::de::DeserializeOwned>(
    region: &T,
    field: u8,
    maximum: usize,
) -> T {
    let entries: Vec<u8> = postcard::from_bytes(&postcard::to_allocvec(region).unwrap()).unwrap();
    for count in 0..maximum {
        let encoded = postcard::to_allocvec(
            &[entries.clone(), vec![field], varint(count), vec![7; count]].concat(),
        )
        .unwrap();
        if encoded.len() == maximum {
            return postcard::from_bytes(&encoded).unwrap();
        }
    }
    panic!("region size is representable")
}
fn request_with_targets() -> PairingRecoveryRequest {
    let mut request = request();
    let targets = (1..=3)
        .map(|id| {
            CanonicalBytes::from_value(&PairingSlotTarget {
                store_id: StoreId::from_bytes([id; 16]),
                allocation: AllocationId::from_bytes([id + 20; 32]),
                ext: fill_region(&Default::default(), 2, 64),
            })
            .unwrap()
        })
        .collect::<Vec<_>>();
    request.unsigned.transcript.challenge.ext.slot_targets =
        Some(PairingSlotTargets::from_targets(targets.clone()).unwrap());
    request.unsigned.transcript.challenge.ext =
        fill_region(&request.unsigned.transcript.challenge.ext, 4, 512);
    let digest = derive_pairing_transcript_digest(&request.unsigned.transcript).unwrap();
    let proposal = &mut request.unsigned.authorization_proposal;
    proposal.transcript_digest = digest;
    proposal.stable_device_proof.unsigned.transcript_digest = digest;
    let batch = SlotProposalBatch {
        account: proposal.requested_account_id,
        device: proposal.initiator_device_id,
        generation: proposal.proposed_device_generation,
        purpose: SlotProposalPurpose::PAIRING,
        context: *digest.as_bytes(),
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
                        ext: fill_region(&Default::default(), 2, 64),
                    })
                    .unwrap()
                })
                .collect(),
        )
        .unwrap(),
        device_signature: Ed25519Signature::from_bytes([20; 64]),
        ext: fill_region(&Default::default(), 2, 64),
    };
    proposal.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&batch).unwrap());
    proposal.ext = fill_region(&proposal.ext, 4, 1024);
    request.unsigned.ext = fill_region(&request.unsigned.ext, 2, 256);
    request
}
#[test]
fn three_full_targets_and_proposals_fit_the_approved_recovery_caps() {
    let request = request_with_targets();
    request.validate_shape().unwrap();
    assert_eq!(
        postcard::to_allocvec(&request.unsigned.transcript.challenge.ext)
            .unwrap()
            .len(),
        512
    );
    assert_eq!(
        postcard::to_allocvec(&request.unsigned.authorization_proposal.ext)
            .unwrap()
            .len(),
        1024
    );
    let batch = request
        .unsigned
        .authorization_proposal
        .ext
        .slot_proposals
        .as_ref()
        .unwrap()
        .decode()
        .unwrap();
    assert_eq!(batch.proposals.len(), 3);
    for exact in batch.proposals.as_slice() {
        assert_eq!(exact.as_bytes().len(), 224);
    }
    let unsigned = encode_canonical_body(&request.unsigned).unwrap();
    let signed = encode_canonical_body(&request).unwrap();
    assert!(unsigned.len() <= hub_core::limits::PAIRING_RECOVERY_REQUEST_UNSIGNED_BYTES);
    assert!(signed.len() <= hub_core::limits::PAIRING_RECOVERY_REQUEST_BYTES);
    assert_eq!(
        decode_canonical_body::<PairingRecoveryRequest>(&signed).unwrap(),
        request
    );
}
#[test]
fn recovery_uses_exact_known_target_membership_in_its_unsigned_shape() {
    let valid = request_with_targets();
    for change in 0..4 {
        let mut request = valid.clone();
        let proposal = &mut request.unsigned.authorization_proposal;
        let mut batch = proposal
            .ext
            .slot_proposals
            .as_ref()
            .unwrap()
            .decode()
            .unwrap();
        let mut entries = batch.proposals.into_inner();
        if change == 0 {
            entries.pop();
        } else {
            let mut slot = entries.last().unwrap().decode().unwrap();
            if change == 1 {
                slot.allocation = AllocationId::from_bytes([99; 32]);
            }
            if change == 2 {
                slot.store_id = StoreId::from_bytes([99; 16]);
            }
            *entries.last_mut().unwrap() = CanonicalBytes::from_value(&slot).unwrap();
        }
        batch.proposals = BoundedVec::new(entries).unwrap();
        proposal.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&batch).unwrap());
        if change == 3 {
            request.unsigned.transcript.challenge.ext = Default::default();
            let digest = derive_pairing_transcript_digest(&request.unsigned.transcript).unwrap();
            proposal.transcript_digest = digest;
            proposal.stable_device_proof.unsigned.transcript_digest = digest;
            batch.context = *digest.as_bytes();
            proposal.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&batch).unwrap());
        }
        assert!(
            request.unsigned.validate_shape().is_err(),
            "membership case {change}"
        );
    }
}
