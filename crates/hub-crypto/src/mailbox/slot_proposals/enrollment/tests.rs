//! A device responds only with its own proof; certificate approval remains at root.
#![allow(clippy::unwrap_used)]
use super::super::tests::{batch, certificate, current, device};
use super::*;

#[test]
fn authenticated_offer_collects_independent_device_proofs_for_the_exact_certificate() {
    let first = device(1);
    let second = device(2);
    let manifest = current(&[&first, &second]);
    let certificate = certificate();
    let context = SlotProposalContext::enrollment(&certificate).unwrap();
    let offered = first
        .mailbox_enrollment_signer()
        .propose(manifest.id_body.account_id, &certificate)
        .unwrap();
    let response = second
        .mailbox_enrollment_signer()
        .respond(&offered, &manifest)
        .unwrap();
    let proofs = [&offered, &response]
        .into_iter()
        .map(|value| verify_slot_proposal_batch(value, &context, &manifest).unwrap())
        .collect::<Vec<_>>();
    assert!(
        crate::mailbox::enrollment_readiness(&manifest, &context, &proofs)
            .unwrap()
            .is_ready()
    );
    let proposal = response
        .proposals
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap();
    assert_eq!(
        proposal.slot_key,
        second
            .derive_mailbox_slot(certificate.store_id, certificate.allocation)
            .unwrap()
            .public_key()
            .into_bytes()
    );
    assert_ne!(
        proposal.slot_key,
        first
            .derive_mailbox_slot(certificate.store_id, certificate.allocation)
            .unwrap()
            .public_key()
            .into_bytes()
    );
    let mut changed = certificate.clone();
    changed.certificate_id = [99; 16];
    assert!(
        verify_slot_proposal_batch(
            &response,
            &SlotProposalContext::enrollment(&changed).unwrap(),
            &manifest
        )
        .is_err()
    );
}

#[test]
fn forged_removed_and_pairing_offers_cannot_obtain_an_enrollment_response() {
    let first = device(1);
    let second = device(2);
    let manifest = current(&[&first, &second]);
    let certificate = certificate();
    let signer = second.mailbox_enrollment_signer();
    let offered = first
        .mailbox_enrollment_signer()
        .propose(manifest.id_body.account_id, &certificate)
        .unwrap();
    let mut forged = offered.clone();
    forged.context = [55; 32];
    assert!(signer.respond(&forged, &manifest).is_err());
    assert!(signer.respond(&offered, &current(&[&second])).is_err());
    assert!(signer.respond(&offered, &current(&[&first])).is_err());
    let pairing = batch(&first, &SlotProposalContext::pairing([8; 32]), &certificate);
    assert!(signer.respond(&pairing, &manifest).is_err());
    assert!(!format!("{signer:?}").contains("seed"));
}
