//! Replaced and abandoned advisory contexts cannot permanently fill enrollment capacity.
use super::*;
use crate::mailbox::test_support::owner_service;

fn propose(f: &Fixture, target: &ClientPendingEnrollment) -> SlotProposalBatch {
    f.local
        .device
        .mailbox_enrollment_signer()
        .propose(f.local.account(), &target.certificate.decode().unwrap())
        .unwrap()
}

#[test]
fn a_pending_siblings_proof_does_not_hide_an_approved_devices_response() {
    let f = Fixture::new();
    install_governance(&f);
    let account = f.local.account();
    let repo = f.store.mailbox();
    let mut replacement = pending(&f);
    let own = propose(&f, &replacement);
    let proof = own.proposals.as_slice().first().unwrap().decode().unwrap();
    let mut image = crate::mailbox::test_support::owner_publication_image(&f, 1, 1, 1);
    let mut rosters = image.rosters.into_inner();
    let mut roster = rosters.first().unwrap().decode().unwrap();
    let mut slot = roster.slots.as_slice().first().unwrap().decode().unwrap();
    slot.slot = proof.slot;
    slot.slot_key = proof.slot_key;
    roster.slots = BoundedVec::new(vec![CanonicalBytes::from_value(&slot).unwrap()]).unwrap();
    let roster = f
        .local
        .mnemonic
        .derive_mailbox_root(roster.store_id)
        .unwrap()
        .recovery_signing()
        .sign_root_slot_roster(owner_service().public_key(), roster)
        .unwrap();
    *rosters.first_mut().unwrap() = CanonicalBytes::from_value(&roster).unwrap();
    image.rosters = BoundedVec::new(rosters).unwrap();
    let prepared = repo
        .prepare_control_image(account, image, |_| Some(owner_service().public_key()))
        .unwrap();
    repo.install_control_image(prepared).unwrap();
    let sibling = f
        .sibling
        .mailbox_enrollment_signer()
        .respond(&own, f.local.manifest())
        .unwrap();
    repo.record_enrollment_proposal(account, sibling.clone())
        .unwrap();
    repo.record_enrollment_proposal(account, own.clone())
        .unwrap();
    let advisory = repo.enrollment_proposals(account).unwrap();
    let approved = repo.approved_slot_proposals(account).unwrap();
    assert_eq!(advisory.first().unwrap().proposals.len(), 1);
    assert_eq!(approved.first().unwrap().proposals.len(), 1);
    let outgoing = repo.sync_slot_proposals(account).unwrap();
    let proposals = &outgoing.first().unwrap().proposals;
    assert!(
        proposals
            .as_slice()
            .contains(&CanonicalBytes::from_value(&own).unwrap())
    );
    assert!(
        proposals
            .as_slice()
            .contains(&CanonicalBytes::from_value(&sibling).unwrap())
    );

    let mut certificate = replacement.certificate.decode().unwrap();
    certificate.certificate_id = [219; 16];
    replacement.certificate = CanonicalBytes::from_value(
        &owner_service()
            .sign_allocation_certificate(owner_service().public_key(), certificate)
            .unwrap(),
    )
    .unwrap();
    let new = propose(&f, &replacement);
    repo.begin_store_enrollment(replacement, new.clone())
        .unwrap();
    let outgoing = repo.sync_slot_proposals(account).unwrap();
    let row = outgoing.first().unwrap();
    assert_eq!(row.context, new.context);
    assert_eq!(
        row.proposals.len(),
        1,
        "a replacement cannot borrow the old certificate's proofs"
    );
}
#[test]
fn attended_begin_replaces_an_old_certificate_but_old_sibling_proofs_cannot_follow_it() {
    let f = Fixture::new();
    install_governance(&f);
    let account = f.local.account();
    let mut target = pending(&f);
    let old = propose(&f, &target);
    f.store
        .mailbox()
        .begin_store_enrollment(target.clone(), old.clone())
        .unwrap();
    let response = f
        .sibling
        .mailbox_enrollment_signer()
        .respond(&old, f.local.manifest())
        .unwrap();
    f.store
        .mailbox()
        .record_enrollment_proposal(account, response.clone())
        .unwrap();
    let mut certificate = target.certificate.decode().unwrap();
    certificate.certificate_id = [219; 16];
    target.certificate = CanonicalBytes::from_value(
        &owner_service()
            .sign_allocation_certificate(owner_service().public_key(), certificate)
            .unwrap(),
    )
    .unwrap();
    let new = propose(&f, &target);
    f.store
        .mailbox()
        .begin_store_enrollment(target.clone(), new.clone())
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .record_enrollment_proposal(account, response)
            .is_err()
    );
    let row = f
        .store
        .mailbox()
        .store_enrollment_readiness(account, target.store)
        .unwrap();
    assert!(row.certificate == target.certificate);
    assert_eq!(row.missing.as_slice(), &[f.sibling.device_id()]);
    let proofs = f.store.mailbox().enrollment_proposals(account).unwrap();
    assert_eq!(proofs.first().unwrap().context, new.context);
    assert_eq!(proofs.first().unwrap().proposals.len(), 1);
}
#[test]
fn refreshed_metadata_keeps_current_certificate_proofs_until_explicit_source_removal() {
    let f = Fixture::new();
    install_governance(&f);
    let account = f.local.account();
    let mut target = pending(&f);
    let old = propose(&f, &target);
    f.store
        .mailbox()
        .begin_store_enrollment(target.clone(), old.clone())
        .unwrap();
    let response = f
        .sibling
        .mailbox_enrollment_signer()
        .respond(&old, f.local.manifest())
        .unwrap();
    f.store
        .mailbox()
        .record_enrollment_proposal(account, response)
        .unwrap();
    let expired = target.descriptor.decode().unwrap().expires_at;
    assert_eq!(
        f.store
            .mailbox()
            .cleanup_store_enrollments(account, |_| true)
            .unwrap(),
        0
    );
    assert_eq!(
        f.store
            .mailbox()
            .pending_store_enrollments(account)
            .unwrap()
            .len(),
        1
    );
    let (descriptor, introduction) = crate::mailbox::test_support::owner_description(
        &target.introduction.decode().unwrap(),
        target.certificate.decode().unwrap().plan,
        expired + 1,
    );
    target.descriptor = CanonicalBytes::from_value(&descriptor).unwrap();
    target.introduction = CanonicalBytes::from_value(&introduction).unwrap();
    f.store
        .mailbox()
        .begin_store_enrollment(target.clone(), old)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .store_enrollment_readiness(account, target.store)
            .unwrap()
            .missing
            .is_empty()
    );
    assert_eq!(
        f.store
            .mailbox()
            .cleanup_store_enrollments(account, |_| false)
            .unwrap(),
        1
    );
    assert!(
        f.store
            .mailbox()
            .pending_store_enrollments(account)
            .unwrap()
            .is_empty()
    );
    assert!(
        f.store
            .mailbox()
            .enrollment_proposals(account)
            .unwrap()
            .is_empty()
    );
}
