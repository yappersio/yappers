//! A durable activated pairing can set up slots without finalizing its global identity.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::test_support::{Entropy, Fixture, owner_service};
mod activation_index;
mod fixture;
mod transcript;
use fixture::Pending;

#[test]
fn activated_installed_pairing_prepares_both_slots_before_catalog_ready() {
    let p = Pending::new();
    assert!(p.store.local_identity().unwrap().is_none());
    assert!(matches!(
        p.store.mailbox().prepare_slot(
            p.account,
            &p.device,
            Fixture::stores()[0],
            owner_service().public_key(),
            Some(p.activation.clone())
        ),
        Err(MailboxError::PendingAuthority)
    ));
    for target in Fixture::stores() {
        let slot = p
            .store
            .mailbox()
            .prepare_pairing_slot(
                p.account,
                &p.device,
                target,
                owner_service().public_key(),
                p.activation.clone(),
            )
            .unwrap();
        assert!(slot.activation() == Some(&p.activation));
        slot.authenticate(&p.store, &p.device, &[21; 32], [22; 16])
            .unwrap();
        slot.roster_request(
            &p.store,
            &p.device,
            &[21; 32],
            [23; 16],
            FrameKind::ALLOCATE,
        )
        .unwrap();
        let digest = slot.own_grant_snapshot(&p.store, &p.device).unwrap();
        let row = p
            .store
            .mailbox()
            .store_control(p.account, target)
            .unwrap()
            .unwrap();
        let roster = row.roster.decode().unwrap();
        let reply = hub_core::mailbox::replies::AuthReply {
            incarnation: [1; 16],
            grant_digest: digest.digest(),
            roster_hash: *blake3::hash(row.roster.as_bytes()).as_bytes(),
            control_revision: roster.revision,
            plan: roster.plan,
            state: hub_core::mailbox::replies::AuthState::READY,
            server_time_ms: None,
            ext: Default::default(),
        };
        assert_eq!(
            slot.observe_auth(&p.store, &p.device, &digest, &reply)
                .unwrap(),
            OwnerReconciliation::Ready
        );
        slot.roster_request(
            &p.store,
            &p.device,
            &[21; 32],
            [24; 16],
            FrameKind::SLOT_SET,
        )
        .unwrap();
    }
    // Slot setup is not an application history-writer/global identity handoff.
    assert!(
        p.store
            .mailbox()
            .local_receive_witness(p.account, &p.device)
            .is_err()
    );
    assert!(p.store.local_identity().unwrap().is_none());
}

#[test]
fn pairing_slot_refuses_uninstalled_activation_wrong_keys_and_changed_bundle_hash() {
    let before = Pending::before_activation();
    assert!(
        before
            .store
            .mailbox()
            .prepare_pairing_slot(
                before.account,
                &before.device,
                Fixture::stores()[0],
                owner_service().public_key(),
                before.activation.clone()
            )
            .is_err()
    );
    let p = Pending::new();
    let target = Fixture::stores()[0];
    let foreign = hub_crypto::DeviceKeyBundle::generate(1, &mut Entropy(197)).unwrap();
    assert!(
        p.store
            .mailbox()
            .prepare_pairing_slot(
                p.account,
                &foreign,
                target,
                owner_service().public_key(),
                p.activation.clone()
            )
            .is_err()
    );
    let mut payload = decode_canonical_body::<hub_core::governance::DeviceActivatedPayload>(
        p.activation
            .decode()
            .unwrap()
            .unsigned
            .id_body
            .action_payload
            .as_slice(),
    )
    .unwrap();
    payload.bootstrap_hash =
        hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([99; 32]);
    let wrong = p
        .device
        .signing_key()
        .activate_device(
            payload,
            hub_core::governance::GovernanceRefs::new(vec![p.authorization]).unwrap(),
            2,
        )
        .unwrap();
    assert!(
        p.store
            .mailbox()
            .prepare_pairing_slot(
                p.account,
                &p.device,
                target,
                owner_service().public_key(),
                CanonicalBytes::from_value(&wrong).unwrap()
            )
            .is_err()
    );
}

#[test]
fn discard_fences_a_prepared_pairing_slot_before_any_new_signature() {
    let p = Pending::new();
    let prepared = p
        .store
        .mailbox()
        .prepare_pairing_slot(
            p.account,
            &p.device,
            Fixture::stores()[0],
            owner_service().public_key(),
            p.activation.clone(),
        )
        .unwrap();
    p.store.request_pairing_discard(p.session).unwrap();
    assert!(
        prepared
            .authenticate(&p.store, &p.device, &[21; 32], [25; 16])
            .is_err()
    );
    assert!(
        prepared
            .roster_request(
                &p.store,
                &p.device,
                &[21; 32],
                [26; 16],
                FrameKind::SLOT_SET
            )
            .is_err()
    );
    assert!(p.store.local_identity().unwrap().is_none());
}
