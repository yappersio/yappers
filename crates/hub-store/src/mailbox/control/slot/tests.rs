//! Current slot possession, exact source fencing and root-free typed-operation attacks.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::mailbox::test_support::{Fixture, owner_image, owner_service};
use hub_core::{bounded::BoundedVec, mailbox::provisioning::RosterSlot};
use hub_crypto::mailbox::verify_command;
mod own;

pub(super) fn install(f: &Fixture, with_slot: bool, revision: u64) {
    let delta = f
        .store
        .governance()
        .prepare_full_closure(
            f.local.authority.operations(),
            f.local.authority.governance_heads(),
        )
        .unwrap();
    f.store.governance().apply_prepared(&delta).unwrap();
    let mut image = owner_image(f, 1, 1, 1);
    let mut rosters = Vec::new();
    for bytes in image.rosters.as_slice() {
        let mut roster = bytes.decode().unwrap();
        if with_slot {
            let key = f
                .local
                .device
                .derive_mailbox_slot(roster.store_id, roster.allocation)
                .unwrap();
            roster.slots = BoundedVec::new(vec![
                CanonicalBytes::from_value(&RosterSlot {
                    slot: slot_id(key.public_key(), roster.store_id).unwrap(),
                    slot_key: key.public_key().into_bytes(),
                    pending: false,
                    activation_rule: None,
                    ext: Default::default(),
                })
                .unwrap(),
            ])
            .unwrap();
        }
        roster.revision = revision;
        let root = f
            .local
            .mnemonic
            .derive_mailbox_root(roster.store_id)
            .unwrap();
        roster = root
            .recovery_signing()
            .sign_root_slot_roster(owner_service().public_key(), roster)
            .unwrap();
        rosters.push(CanonicalBytes::from_value(&roster).unwrap());
    }
    image.rosters = BoundedVec::new(rosters).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), image, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
}
pub(super) fn prepare(f: &Fixture) -> MailboxResult<PreparedSlot> {
    f.store.mailbox().prepare_slot(
        f.local.account(),
        &f.local.device,
        Fixture::stores()[0],
        owner_service().public_key(),
        None,
    )
}

#[test]
fn auth_and_roster_repush_use_the_actual_device_slot_and_exact_exporter() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let key = f
        .local
        .device
        .derive_mailbox_slot(prepared.store_id(), prepared.allocation())
        .unwrap();
    let exporter = [17; 32];
    let id = [18; 16];
    let auth = prepared
        .authenticate(&f.store, &f.local.device, &exporter, id)
        .unwrap();
    verify_command(
        key.public_key(),
        &exporter,
        &id,
        FrameKind::AUTH.code(),
        &auth.unsigned_bytes().unwrap(),
        auth.signature,
    )
    .unwrap();
    assert!(
        verify_command(
            key.public_key(),
            &[19; 32],
            &id,
            FrameKind::AUTH.code(),
            &auth.unsigned_bytes().unwrap(),
            auth.signature
        )
        .is_err()
    );
    for kind in [FrameKind::ALLOCATE, FrameKind::SLOT_SET] {
        let request = prepared
            .roster_request(&f.store, &f.local.device, &exporter, id, kind)
            .unwrap();
        verify_command(
            key.public_key(),
            &exporter,
            &id,
            kind.code(),
            &request.unsigned_bytes().unwrap(),
            request.signature,
        )
        .unwrap();
    }
    assert!(
        prepared
            .roster_request(&f.store, &f.local.device, &exporter, id, FrameKind::RESET)
            .is_err()
    );
    assert!(
        prepared
            .authenticate(&f.store, &f.local.device, &exporter, [0; 16])
            .is_err()
    );
}

#[test]
fn absent_included_slot_or_wrong_configured_pin_cannot_authenticate() {
    let f = Fixture::new();
    install(&f, false, 1);
    assert!(matches!(prepare(&f), Err(MailboxError::PendingAuthority)));
    install(&f, true, 2);
    let wrong = MailboxSigningKey::from_seed([23; 32].into()).public_key();
    assert!(
        f.store
            .mailbox()
            .prepare_slot(
                f.local.account(),
                &f.local.device,
                Fixture::stores()[0],
                wrong,
                None,
            )
            .is_err()
    );
    assert!(prepare(&f).is_ok());
}

#[test]
fn a_roster_change_after_preparation_fences_both_auth_and_control_proofs() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    install(&f, true, 2);
    assert!(matches!(
        prepared.authenticate(&f.store, &f.local.device, &[17; 32], [18; 16]),
        Err(MailboxError::StateChanged)
    ));
    assert!(matches!(
        prepared.roster_request(
            &f.store,
            &f.local.device,
            &[17; 32],
            [18; 16],
            FrameKind::SLOT_SET
        ),
        Err(MailboxError::StateChanged)
    ));
}

#[test]
fn another_device_cannot_reuse_a_prepared_local_slot() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    assert!(matches!(
        prepared.authenticate(&f.store, &f.sibling, &[17; 32], [18; 16]),
        Err(MailboxError::StateChanged)
    ));
}

#[test]
fn changed_live_governance_cannot_use_a_stale_mailbox_authority_cache() {
    use crate::mailbox::test_support::{Entropy, authorize};
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let extra = DeviceKeyBundle::generate(1, &mut Entropy(121)).unwrap();
    let operation = authorize(
        &f.local.root,
        &extra,
        hub_crypto::IrohEndpointSecret::from_bytes([122; 32]).endpoint_id(),
        f.local.authority.governance_heads().to_vec(),
        2,
    );
    let delta = f
        .store
        .governance()
        .prepare_append(&operation, f.local.authority.governance_heads())
        .unwrap();
    f.store.governance().apply_prepared(&delta).unwrap();
    assert!(matches!(
        prepared.authenticate(&f.store, &f.local.device, &[17; 32], [18; 16]),
        Err(MailboxError::PendingAuthority)
    ));
    assert!(matches!(prepare(&f), Err(MailboxError::PendingAuthority)));
}

#[test]
fn pending_roster_never_silently_authenticates_without_accepted_activation() {
    use hub_core::mailbox::provisioning::ActivationRule;
    let f = Fixture::new();
    install(&f, true, 1);
    let mut image = owner_image(&f, 1, 1, 1);
    let mut rosters = Vec::new();
    for exact in image.rosters.as_slice() {
        let mut roster = exact.decode().unwrap();
        let key = f
            .local
            .device
            .derive_mailbox_slot(roster.store_id, roster.allocation)
            .unwrap();
        roster.slots = BoundedVec::new(vec![
            CanonicalBytes::from_value(&RosterSlot {
                slot: slot_id(key.public_key(), roster.store_id).unwrap(),
                slot_key: key.public_key().into_bytes(),
                pending: true,
                activation_rule: Some(
                    CanonicalBytes::from_value(&ActivationRule {
                        account: f.local.account(),
                        device: f.local.device.device_id(),
                        generation: f.local.device.generation(),
                        signing_key: f.local.device.signing_key().public_key().into_bytes(),
                        authorization_id: f.local.certificate.authorization_id,
                        ext: Default::default(),
                    })
                    .unwrap(),
                ),
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap();
        roster.revision = 2;
        roster = f
            .local
            .mnemonic
            .derive_mailbox_root(roster.store_id)
            .unwrap()
            .recovery_signing()
            .sign_root_slot_roster(owner_service().public_key(), roster)
            .unwrap();
        rosters.push(CanonicalBytes::from_value(&roster).unwrap());
    }
    image.rosters = BoundedVec::new(rosters).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), image, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    assert!(matches!(prepare(&f), Err(MailboxError::PendingAuthority)));
}
