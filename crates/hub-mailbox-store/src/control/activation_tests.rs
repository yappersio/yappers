//! A pending slot activates under the root-attested predicate without another root session.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::Fixture;
use hub_core::{
    bounded::BoundedVec,
    governance::{DeviceActivatedPayload, GovernanceRefs},
    ids::GovernanceOpId,
    mailbox_next::{
        provisioning::ActivationRule,
        requests::{Auth, AuthRole},
    },
    pairing_bootstrap::PairingBootstrapHash,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, seed::AccountMnemonic};

struct Fixed;
impl EntropySource for Fixed {
    fn fill(&mut self, bytes: &mut [u8]) -> std::result::Result<(), EntropyError> {
        bytes.fill(7);
        Ok(())
    }
}

#[test]
fn pending_slot_stays_gated_until_its_exact_activation_commits() {
    let f = Fixture::new(2);
    let root = AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap().derive_root_signing_key().unwrap();
    let device = DeviceKeyBundle::generate(1, &mut Fixed).unwrap();
    let rule = ActivationRule {
        account: root.account_id(),
        device: device.device_id(),
        generation: device.generation(),
        signing_key: device.signing_key().public_key().into_bytes(),
        authorization_id: [4; 32],
        ext: Default::default(),
    };
    let activation = device
        .signing_key()
        .activate_device(
            DeviceActivatedPayload {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                authorization_op_id: GovernanceOpId::from_bytes([4; 32]),
                bootstrap_hash: PairingBootstrapHash::from_bytes([5; 32]),
                ext: Default::default(),
            },
            GovernanceRefs::new(vec![GovernanceOpId::from_bytes([4; 32])]).unwrap(),
            1,
        )
        .unwrap();
    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.slots = BoundedVec::new(
        roster
            .slots
            .as_slice()
            .iter()
            .map(|bytes| {
                let mut slot = bytes.decode().unwrap();
                if slot.slot == f.slots[0] {
                    slot.pending = true;
                    slot.activation_rule = Some(CanonicalBytes::from_value(&rule).unwrap());
                }
                CanonicalBytes::from_value(&slot).unwrap()
            })
            .collect(),
    )
    .unwrap();
    let request = super::tests::signed_mutation(&f, roster, 1, FrameKind::SLOT_SET);
    f.store
        .slot_set(&f.context(1, 30), &request, f.clock)
        .unwrap()
        .into_outcome();
    assert!(matches!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[0], &f.context(0, 31))),
        Err(StoreError::Auth)
    ));
    let context = f.context(0, 40);
    let mut auth = Auth {
        role: AuthRole::SLOT,
        allocation: f.allocation,
        slot: f.slots[0],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    auth.signature = f.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::AUTH.code(),
            &auth.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert!(matches!(
        f.store.authenticate(&context, &auth, f.clock),
        Err(StoreError::Auth)
    ));
    let mut forged = activation.clone();
    forged.signature = Ed25519Signature::from_bytes([0; 64]);
    auth.activation = Some(CanonicalBytes::from_value(&forged).unwrap());
    auth.signature = f.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::AUTH.code(),
            &auth.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert!(matches!(
        f.store.authenticate(&context, &auth, f.clock),
        Err(StoreError::Auth)
    ));
    assert!(
        f.store
            .read(|tx| tables::raw_get(
                tx,
                schema::ACTIVATIONS,
                &schema::slot_key(f.allocation, f.slots[0])
            ))
            .unwrap()
            .is_none()
    );
    auth.activation = Some(CanonicalBytes::from_value(&activation).unwrap());
    auth.signature = f.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::AUTH.code(),
            &auth.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let (actor, _) = f.store.authenticate(&context, &auth, f.clock).unwrap();
    assert!(
        f.store
            .read(|tx| f.store.current_slot(tx, &actor, &context))
            .is_ok()
    );
    let f = f.reopen();
    assert!(
        f.store
            .read(|tx| f.store.current_slot(tx, &actor, &context))
            .is_ok()
    );
}
