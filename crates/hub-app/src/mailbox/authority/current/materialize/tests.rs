//! Real local P/S freezing retains one snapshot across live route renewal and restart.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use hub_core::{
    bounded::BoundedVec,
    hub_card::HubCardUnsigned,
    mailbox::provisioning::RosterSlot,
    manifest::{DeviceRouteHintMode, DeviceRouteUnsigned},
    wire::WireVersion,
};
use hub_store::mailbox::test_support::{Fixture, owner_publication_image, owner_service};
mod own_history;
mod packet_send;

#[test]
fn a_missing_slot_on_one_store_does_not_hide_the_other_authority_source() {
    let f = Fixture::new();
    setup(&f);
    let account = f.local.account();
    let mut image = f
        .store
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    let mut rosters = image.rosters.as_slice().to_vec();
    let mut roster = rosters[1].decode().unwrap();
    let other = f
        .peer
        .device
        .derive_mailbox_slot(roster.store_id, roster.allocation)
        .unwrap();
    roster.slots = BoundedVec::new(vec![
        CanonicalBytes::from_value(&RosterSlot {
            slot: slot_id(other.public_key(), roster.store_id).unwrap(),
            slot_key: other.public_key().into_bytes(),
            pending: false,
            activation_rule: None,
            ext: Default::default(),
        })
        .unwrap(),
    ])
    .unwrap();
    roster.revision += 1;
    let roster = f
        .local
        .mnemonic
        .derive_mailbox_root(roster.store_id)
        .unwrap()
        .recovery_signing()
        .sign_root_slot_roster(owner_service().public_key(), roster)
        .unwrap();
    rosters[1] = CanonicalBytes::from_value(&roster).unwrap();
    image.rosters = BoundedVec::new(rosters).unwrap();
    image.publisher_revision += 1;
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(account, image, |_| Some(owner_service().public_key()))
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    let prepared = targets(&f.store, &f.local.device, &card(&f, 1), 1).unwrap();
    assert_eq!(prepared.len(), 1);
    assert_eq!(prepared[0].service, Fixture::stores()[0]);
}

fn setup(f: &Fixture) {
    let mut image = owner_publication_image(f, 1, 1, 1);
    let mut rosters = Vec::new();
    for exact in image.rosters.as_slice() {
        let mut roster = exact.decode().unwrap();
        let signer = f
            .local
            .device
            .derive_mailbox_slot(roster.store_id, roster.allocation)
            .unwrap();
        roster.slots = BoundedVec::new(vec![
            CanonicalBytes::from_value(&RosterSlot {
                slot: slot_id(signer.public_key(), roster.store_id).unwrap(),
                slot_key: signer.public_key().into_bytes(),
                pending: false,
                activation_rule: None,
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap();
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
    let mut locator = image.own_authority.decode().unwrap();
    locator.manifest_id = [0; 32];
    locator.revision = 0;
    locator.plaintext_hash = [0; 32];
    locator.routes = BoundedVec::new(
        locator
            .routes
            .as_slice()
            .iter()
            .map(|value| {
                let mut route = value.decode().unwrap();
                route.record_id = [0; 32];
                CanonicalBytes::from_value(&route).unwrap()
            })
            .collect(),
    )
    .unwrap();
    image.own_authority = CanonicalBytes::from_value(&locator).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), image, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
}
fn card(f: &Fixture, generation: u64) -> HubCard {
    let route = f
        .local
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
            direct_addresses: BoundedVec::new(Vec::new()).unwrap(),
            relay_urls: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
    f.local
        .device
        .sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: f.local.account(),
            rotation_epoch: 1,
            signer_device_id: f.local.device.device_id(),
            signer_device_generation: f.local.device.generation(),
            signer_public_key: f.local.device.signing_key().public_key(),
            iroh_endpoint_id: f.local.endpoint.endpoint_id(),
            route: Some(route),
            manifest_id: f.local.manifest().manifest_id,
            manifest_generation: f.local.manifest().id_body.generation,
            inline_manifest_proof: None,
            ext: Default::default(),
        })
        .unwrap()
}

#[test]
fn current_authority_materialization_freezes_both_stores_and_reuses_the_original_card() {
    let f = Fixture::new();
    setup(&f);
    let account = f.local.account();
    let first = prepare(&f.store, &f.local.device, &card(&f, 1), 100).unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!(
        first[0].head().decode().unwrap().plaintext_hash,
        first[1].head().decode().unwrap().plaintext_hash
    );
    assert!(first.iter().all(|publication| !publication.published()));
    let owner = f
        .store
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap();
    let locator = owner.row().own_authority.decode().unwrap();
    assert!(locator.is_latest());
    let after = prepare(&f.store, &f.local.device, &card(&f, 2), 200).unwrap();
    let latest = f
        .store
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap();
    assert_eq!(owner.fingerprint(), latest.fingerprint());
    for (before, after) in first.iter().zip(&after) {
        assert!(before.head() == after.head());
        let frozen = frozen::read(&f.store, after).unwrap();
        let retained: HubCard = decode_canonical_body(frozen.start().card.as_slice()).unwrap();
        assert_eq!(
            retained.unsigned.route.unwrap().unsigned.route_generation,
            1
        );
    }
}

#[test]
fn a_card_for_another_current_manifest_cannot_select_or_replace_a_frozen_snapshot() {
    let f = Fixture::new();
    setup(&f);
    let original = card(&f, 1);
    let mut other = original.unsigned;
    other.manifest_id = f.peer.manifest().manifest_id;
    let other = f.local.device.sign_hub_card(other).unwrap();
    let before = f
        .store
        .mailbox()
        .current_control_image(f.local.account())
        .unwrap()
        .unwrap()
        .fingerprint();
    assert!(prepare(&f.store, &f.local.device, &other, 100).is_err());
    assert_eq!(
        before,
        f.store
            .mailbox()
            .current_control_image(f.local.account())
            .unwrap()
            .unwrap()
            .fingerprint()
    );
}
