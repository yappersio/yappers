//! Target bytes are inside the existing confirmation and proposal transcripts.
use super::mailbox_proposals::{fixture, proposal};
use super::*;
use hub_core::{
    codec::CanonicalBytes,
    mailbox_next::{
        bootstrap::PairingSlotTarget,
        ids::{AllocationId, StoreId},
    },
    pairing::PairingSlotTargets,
};

#[test]
fn changing_target_allocation_or_extension_refuses_confirmation_and_proposal() {
    let fixture = fixture();
    let proposal = proposal(&fixture);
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
    for extension in [false, true] {
        let mut changed = fixture.transcript.clone();
        let target = PairingSlotTarget {
            store_id: StoreId::from_bytes([71; 16]),
            allocation: AllocationId::from_bytes([if extension { 72 } else { 99 }; 32]),
            ext: Default::default(),
        };
        let mut bytes = hub_core::codec::encode_canonical_body(&target).unwrap();
        if extension {
            bytes.extend_from_slice(&[3, 2, 1, 9]);
        }
        changed.challenge.ext.slot_targets = Some(
            PairingSlotTargets::from_targets(vec![CanonicalBytes::from_bytes(bytes).unwrap()])
                .unwrap(),
        );
        assert!(verify_pairing_authorization_proposal(&proposal, &changed).is_err());
        assert!(
            open_pairing_confirmation(
                fixture.initiator.encryption_key(),
                &secret,
                &exporter,
                &changed,
                PairingConfirmationRole::APPROVER,
                &confirmation
            )
            .is_err()
        );
    }
}

#[test]
fn valid_batch_and_device_signatures_do_not_bypass_target_membership() {
    let fixture = fixture();
    let mut proposal = proposal(&fixture);
    let mut batch = proposal
        .ext
        .slot_proposals
        .as_ref()
        .unwrap()
        .decode()
        .unwrap();
    let mut slot = batch
        .proposals
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap();
    slot.allocation = AllocationId::from_bytes([99; 32]);
    let key = fixture
        .initiator
        .derive_mailbox_slot(slot.store_id, slot.allocation)
        .unwrap();
    slot.slot_key = key.public_key().into_bytes();
    slot.slot = hub_crypto::mailbox_next::slot_id(key.public_key(), slot.store_id).unwrap();
    let context = hub_crypto::mailbox_next::SlotProposalContext::pairing(
        *proposal.transcript_digest.as_bytes(),
    );
    slot = key
        .sign_slot_proposal(
            batch.account,
            batch.device,
            batch.generation,
            &context,
            slot,
        )
        .unwrap();
    batch.proposals =
        hub_core::bounded::BoundedVec::new(vec![CanonicalBytes::from_value(&slot).unwrap()])
            .unwrap();
    batch = fixture
        .initiator
        .sign_mailbox_slot_proposals(&context, batch)
        .unwrap();
    hub_crypto::mailbox_next::verify_pairing_slot_proposals(&batch, &fixture.transcript).unwrap();
    proposal.ext.slot_proposals =
        Some(hub_core::pairing::PairingSlotProposals::from_batch(&batch).unwrap());
    hub_crypto::verify_pairing_stable_device_proof(
        proposal.signing_public_key,
        &proposal.stable_device_proof,
    )
    .unwrap();
    assert_eq!(
        verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap_err(),
        hub_crypto::CryptoError::InvalidProtocolBody
    );
}
