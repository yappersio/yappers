//! Current live card signatures, source binding and large proof budgets.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::{
    codec::decode_canonical_body,
    manifest::{DeviceRouteHintMode, DeviceRouteUnsigned},
};
use hub_store::mailbox::test_support::{Entropy, Fixture};

fn route(f: &Fixture, generation: u64) -> DeviceRouteEnvelope {
    f.local
        .device
        .sign_device_route(DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id: f.local.account(),
            device_id: f.local.device.device_id(),
            device_generation: f.local.device.generation(),
            route_generation: generation,
            issued_at_ms: generation,
            expires_at_ms: generation + 1000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            relay_urls: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        })
        .unwrap()
}

#[test]
fn route_renewal_preserves_rotation_and_future_ignorable_card_fields() {
    let f = Fixture::new();
    let identity = f.store.local_identity().unwrap().unwrap();
    let first = build(
        identity,
        &f.local.device,
        None,
        route(&f, 1),
        f.local.manifest(),
        f.local.authority.operations(),
    )
    .unwrap();
    let mut exact = encode_canonical_body(&first.unsigned).unwrap();
    exact.extend_from_slice(&[3, 2, 1, 17]);
    let future: HubCardUnsigned = decode_canonical_body(&exact).unwrap();
    let future = f.local.device.sign_hub_card(future).unwrap();
    let second = build(
        identity,
        &f.local.device,
        Some(&future),
        route(&f, 2),
        f.local.manifest(),
        f.local.authority.operations(),
    )
    .unwrap();
    assert_eq!(
        second.unsigned.rotation_epoch,
        first.unsigned.rotation_epoch
    );
    assert_eq!(second.unsigned.ext, future.unsigned.ext);
    assert_ne!(second.device_signature, future.device_signature);
    assert!(second.unsigned.inline_manifest_proof.is_some());
    hub_crypto::verify_hub_card(
        &second,
        &hub_crypto::TestValidatedManifest(f.local.manifest()),
    )
    .unwrap();
    let repeat = build(
        identity,
        &f.local.device,
        Some(&future),
        route(&f, 2),
        f.local.manifest(),
        f.local.authority.operations(),
    )
    .unwrap();
    assert_eq!(second, repeat);
}

#[test]
fn different_device_or_account_cannot_compose_the_local_live_card() {
    let f = Fixture::new();
    let identity = f.store.local_identity().unwrap().unwrap();
    assert!(matches!(
        build(
            identity,
            &f.peer.device,
            None,
            route(&f, 1),
            f.local.manifest(),
            f.local.authority.operations()
        ),
        Err(CardBuildError::Binding)
    ));
    assert!(matches!(
        build(
            identity,
            &f.local.device,
            None,
            route(&f, 1),
            f.peer.manifest(),
            f.peer.authority.operations()
        ),
        Err(CardBuildError::Binding)
    ));
    let mut other = route(&f, 1).unsigned;
    other.account_id = f.peer.account();
    let other = f.local.device.sign_device_route(other).unwrap();
    assert!(matches!(
        build(
            identity,
            &f.local.device,
            None,
            other,
            f.local.manifest(),
            f.local.authority.operations()
        ),
        Err(CardBuildError::Binding)
    ));
}

#[test]
fn a_large_valid_governance_closure_uses_public_pages_and_keeps_a_small_card() {
    let f = Fixture::new();
    let identity = f.store.local_identity().unwrap().unwrap();
    let mut operations = f.local.authority.operations().to_vec();
    let mut heads = f.local.authority.governance_heads().to_vec();
    let mut height = 1;
    let lanes = hub_core::relationship_smt::RelationshipLaneMap::from_heads(&[]).unwrap();
    for generation in 1..=260 {
        let device = DeviceKeyBundle::generate(generation, &mut Entropy(120)).unwrap();
        let authorization = f
            .local
            .root
            .authorize_device(
                &device,
                f.peer.endpoint.endpoint_id(),
                hub_core::governance::GovernanceRefs::new(heads).unwrap(),
                height + 1,
            )
            .unwrap();
        let revoked = f
            .local
            .root
            .revoke_device_with_lanes(
                device.device_id(),
                generation,
                0,
                None,
                lanes.root(),
                None,
                hub_core::governance::GovernanceRefs::new(vec![
                    authorization.unsigned.governance_op_id,
                ])
                .unwrap(),
                height + 2,
                1,
            )
            .unwrap();
        heads = vec![revoked.unsigned.governance_op_id];
        height += 2;
        operations.extend([authorization, revoked]);
        if generation == 80 {
            let medium = hub_viewbase::ValidatedMailboxAuthority::validate(
                f.local.account(),
                operations.clone(),
            )
            .unwrap();
            assert!(medium.operations().len() < MANIFEST_PROOF_OPERATIONS);
            let card = build(
                identity,
                &f.local.device,
                None,
                route(&f, 1),
                medium.manifest().unwrap(),
                medium.operations(),
            )
            .unwrap();
            assert!(card.unsigned.inline_manifest_proof.is_none());
            assert!(encode_canonical_body(&card).unwrap().len() < 2048);
        }
    }
    let complete =
        hub_viewbase::ValidatedMailboxAuthority::validate(f.local.account(), operations).unwrap();
    assert!(complete.operations().len() > MANIFEST_PROOF_OPERATIONS);
    let card = build(
        identity,
        &f.local.device,
        None,
        route(&f, 1),
        complete.manifest().unwrap(),
        complete.operations(),
    )
    .unwrap();
    assert!(card.unsigned.inline_manifest_proof.is_none());
    assert!(encode_canonical_body(&card).unwrap().len() < 2048);
    hub_crypto::verify_hub_card(
        &card,
        &hub_crypto::TestValidatedManifest(complete.manifest().unwrap()),
    )
    .unwrap();
}
