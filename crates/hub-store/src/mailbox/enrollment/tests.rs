//! Offline devices remain explicit pending state; signed proof collection survives reopen.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::test_support::{Fixture, owner_image};

fn pending(f: &Fixture) -> ClientPendingEnrollment {
    let image = owner_image(f, 1, 1, 1);
    let roster = image.rosters.as_slice().first().unwrap().decode().unwrap();
    let route = image
        .own_authority
        .decode()
        .unwrap()
        .routes
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap();
    let (descriptor, introduction) = crate::mailbox::test_support::owner_description(
        &route.store.decode().unwrap(),
        roster.plan.clone(),
        1000,
    );
    ClientPendingEnrollment {
        account: f.local.account(),
        store: roster.store_id,
        certificate: roster.certificate,
        descriptor: CanonicalBytes::from_value(&descriptor).unwrap(),
        introduction: CanonicalBytes::from_value(&introduction).unwrap(),
        missing: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    }
}
fn install_governance(f: &Fixture) {
    let delta = f
        .store
        .governance()
        .prepare_full_closure(
            f.local.authority.operations(),
            f.local.authority.governance_heads(),
        )
        .unwrap();
    f.store.governance().apply_prepared(&delta).unwrap();
}
#[test]
fn enrollment_waits_for_every_current_device_and_retains_exact_proofs_after_restart() {
    let f = Fixture::new();
    install_governance(&f);
    let account = f.local.account();
    let target = pending(&f);
    let store = target.store;
    let own = f
        .local
        .device
        .mailbox_enrollment_signer()
        .propose(account, &target.certificate.decode().unwrap())
        .unwrap();
    f.store
        .mailbox()
        .begin_store_enrollment(target.clone(), own.clone())
        .unwrap();
    let waiting = f
        .store
        .mailbox()
        .store_enrollment_readiness(account, store)
        .unwrap();
    assert_eq!(waiting.missing.as_slice(), &[f.sibling.device_id()]);
    assert!(
        f.store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
    let response = f
        .sibling
        .mailbox_enrollment_signer()
        .respond(&own, f.local.manifest())
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .record_enrollment_proposal(account, response.clone())
            .unwrap()
    );
    assert!(
        !f.store
            .mailbox()
            .record_enrollment_proposal(account, response.clone())
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .store_enrollment_readiness(account, store)
            .unwrap()
            .missing
            .is_empty()
    );
    drop(f.store);
    let reopened = crate::Store::open(Some(f.directory.path())).unwrap();
    let rows = reopened.mailbox().enrollment_proposals(account).unwrap();
    assert!(
        rows.first()
            .unwrap()
            .proposals
            .as_slice()
            .contains(&CanonicalBytes::from_value(&response).unwrap())
    );
    assert_eq!(
        reopened
            .mailbox()
            .pending_store_enrollments(account)
            .unwrap()
            .len(),
        1
    );
    assert!(
        reopened
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
}

#[test]
fn another_certificate_or_governance_race_cannot_replace_the_pending_context() {
    let f = Fixture::new();
    install_governance(&f);
    let account = f.local.account();
    let target = pending(&f);
    let own = f
        .local
        .device
        .mailbox_enrollment_signer()
        .propose(account, &target.certificate.decode().unwrap())
        .unwrap();
    f.store
        .mailbox()
        .begin_store_enrollment(target.clone(), own.clone())
        .unwrap();
    let mut changed = target.certificate.decode().unwrap();
    changed.certificate_id = [99; 16];
    let conflicting = f
        .sibling
        .mailbox_enrollment_signer()
        .propose(account, &changed)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .record_enrollment_proposal(account, conflicting)
            .is_err()
    );
    let device =
        hub_crypto::DeviceKeyBundle::generate(1, &mut crate::mailbox::test_support::Entropy(99))
            .unwrap();
    let operation = crate::mailbox::test_support::authorize(
        &f.local.root,
        &device,
        hub_core::ids::IrohEndpointId::from_bytes([99; 32]),
        f.local.authority.governance_heads().to_vec(),
        2,
    );
    let mut operations = f.local.authority.operations().to_vec();
    operations.push(operation.clone());
    let delta = f
        .store
        .governance()
        .prepare_full_closure(&operations, &[operation.unsigned.governance_op_id])
        .unwrap();
    f.store.governance().apply_prepared(&delta).unwrap();
    let response = f
        .sibling
        .mailbox_enrollment_signer()
        .respond(&own, f.local.manifest())
        .unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .record_enrollment_proposal(account, response),
        Err(MailboxError::StateChanged)
    ));
    assert_eq!(
        f.store
            .mailbox()
            .enrollment_proposals(account)
            .unwrap()
            .first()
            .unwrap()
            .proposals
            .len(),
        1
    );
}

#[test]
fn a_full_pair_refuses_an_outside_target_before_creating_pending_work() {
    let f = Fixture::new();
    install_governance(&f);
    let image = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), owner_image(&f, 1, 1, 1), |_| {
            Some(crate::mailbox::test_support::owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(image).unwrap();
    let mut target = pending(&f);
    let own = f
        .local
        .device
        .mailbox_enrollment_signer()
        .propose(f.local.account(), &target.certificate.decode().unwrap())
        .unwrap();
    target.store = StoreId::from_bytes([93; 16]);
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(matches!(
        f.store.mailbox().begin_store_enrollment(target, own),
        Err(MailboxError::StoreLimit)
    ));
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
    assert!(
        f.store
            .mailbox()
            .pending_store_enrollments(f.local.account())
            .unwrap()
            .is_empty()
    );
    assert!(
        f.store
            .mailbox()
            .enrollment_proposals(f.local.account())
            .unwrap()
            .is_empty()
    );
}

mod retention;
