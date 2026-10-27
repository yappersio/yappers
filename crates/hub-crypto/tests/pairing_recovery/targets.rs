//! Authenticated recovery preserves exact target membership and frozen proposal bytes.
use super::*;
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    mailbox_next::{
        bootstrap::{PairingSlotTarget, SlotProposal, SlotProposalBatch},
        ids::{AllocationId, StoreId},
    },
    pairing::{PairingSlotProposals, PairingSlotTargets},
    wire::Ed25519Signature,
};
use hub_crypto::mailbox_next::{SlotProposalContext, slot_id};

fn batch(f: &Fixture, targets: &[(u8, u8)]) -> SlotProposalBatch {
    let context = SlotProposalContext::pairing(
        *derive_pairing_transcript_digest(&f.transcript)
            .unwrap()
            .as_bytes(),
    );
    let account = f.root.account_id();
    let proposals = targets
        .iter()
        .map(|(store, allocation)| {
            let store = StoreId::from_bytes([*store; 16]);
            let allocation = AllocationId::from_bytes([*allocation; 32]);
            let key = f.requester.derive_mailbox_slot(store, allocation).unwrap();
            CanonicalBytes::from_value(
                &key.sign_slot_proposal(
                    account,
                    f.requester.device_id(),
                    f.requester.generation(),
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
                .unwrap(),
            )
            .unwrap()
        })
        .collect();
    f.requester
        .sign_mailbox_slot_proposals(
            &context,
            SlotProposalBatch {
                account,
                device: f.requester.device_id(),
                generation: f.requester.generation(),
                purpose: context.purpose(),
                context: *context.digest(),
                proposals: BoundedVec::new(proposals).unwrap(),
                device_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap()
}
fn fixture(targets: &[(u8, u8)]) -> Fixture {
    let mut f = Fixture::new();
    f.transcript.challenge.ext.slot_targets = Some(
        PairingSlotTargets::from_targets(
            targets
                .iter()
                .map(|(store, allocation)| {
                    CanonicalBytes::from_value(&PairingSlotTarget {
                        store_id: StoreId::from_bytes([*store; 16]),
                        allocation: AllocationId::from_bytes([*allocation; 32]),
                        ext: Default::default(),
                    })
                    .unwrap()
                })
                .collect(),
        )
        .unwrap(),
    );
    f.proposal = hub_crypto::create_pairing_authorization_proposal_with_slot_proposals(
        &f.requester,
        &f.transcript,
        f.proposal.initial_route.clone(),
        &batch(&f, targets),
    )
    .unwrap();
    f.bundle.transcript_digest = derive_pairing_transcript_digest(&f.transcript).unwrap();
    f
}

#[test]
fn three_target_proposal_is_identical_through_authenticated_recovery() {
    let f = fixture(&[(1, 21), (2, 22), (3, 23)]);
    let expected = encode_canonical_body(&f.proposal).unwrap();
    let (request, exporter) = f.request(80);
    assert_eq!(
        encode_canonical_body(&request.unsigned.authorization_proposal).unwrap(),
        expected
    );
    let verified = f.verify_request(&request, &exporter);
    let bootstrap = seal_pairing_recovery_bootstrap(
        &f.source,
        &verified,
        &f.bundle,
        &exporter,
        &mut PatternEntropy(90),
    )
    .unwrap();
    let opened = open_pairing_recovery_bootstrap(
        f.requester.encryption_key(),
        &request,
        f.source.signing_key().public_key(),
        &exporter,
        &bootstrap,
    )
    .unwrap();
    assert_eq!(
        opened.bundle().transcript_digest,
        f.bundle.transcript_digest
    );
    assert_eq!(
        request
            .unsigned
            .authorization_proposal
            .ext
            .slot_proposals
            .as_ref()
            .unwrap()
            .decode()
            .unwrap()
            .proposals
            .len(),
        3
    );
}

#[test]
fn recovery_preparation_and_verification_refuse_signed_nonmember_batches() {
    for targets in [
        vec![(1, 21)],
        vec![(1, 99), (2, 22)],
        vec![(1, 21), (2, 22), (3, 23)],
        vec![],
    ] {
        let mut f = fixture(&[(1, 21), (2, 22)]);
        let (mut request, exporter) = f.request(80);
        let named = if targets.is_empty() {
            f.transcript.challenge.ext = Default::default();
            f.proposal =
                create_pairing_authorization_proposal(&f.requester, &f.transcript, None).unwrap();
            vec![(1, 21)]
        } else {
            targets
        };
        let invalid = batch(&f, &named);
        hub_crypto::mailbox_next::verify_pairing_slot_proposals(&invalid, &f.transcript).unwrap();
        f.proposal.ext.slot_proposals = Some(PairingSlotProposals::from_batch(&invalid).unwrap());
        hub_crypto::verify_pairing_stable_device_proof(
            f.proposal.signing_public_key,
            &f.proposal.stable_device_proof,
        )
        .unwrap();
        assert!(
            prepare_pairing_recovery_request(
                &f.requester,
                &f.transcript,
                &f.proposal,
                f.source_selector(),
                f.source_endpoint,
                &mut PatternEntropy(99)
            )
            .is_err()
        );
        request.unsigned.transcript = f.transcript.clone();
        request.unsigned.authorization_proposal = f.proposal.clone();
        assert!(
            verify_pairing_recovery_request(
                &request,
                f.source_selector(),
                f.source_endpoint,
                &exporter
            )
            .is_err()
        );
    }
}
