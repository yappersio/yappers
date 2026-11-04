use super::*;
use crate::friend_test_support::account::Account;
use hub_core::friend::FriendDisplayName;
use hub_core::{
    manifest_refresh::ManifestRefreshRequestUnsigned, wire::ManifestRefreshRequestNonce,
};
use hub_store::mailbox::test_support::Entropy;

#[test]
fn issuing_a_first_mailbox_ticket_wakes_the_issuers_publication_owner() {
    let alice = Account::new(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        21,
    );
    let bob = Account::new(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
        41,
    );
    alice.knows(&bob);
    bob.knows(&alice);
    let requested = alice
        .app
        .friend_authoring()
        .request(
            &*alice.device,
            alice.app.current_manifest_authority(alice.id).unwrap(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".into()).unwrap(),
            1000,
            &mut Entropy(61),
        )
        .unwrap();
    assert!(
        requested
            .request
            .request
            .decode()
            .unwrap()
            .ext
            .mailbox
            .is_none()
    );
    crate::friend_test_support::admit_request(
        &bob.app,
        &bob.device,
        &requested.request,
        &alice.operations,
        1001,
    );
    bob.app
        .friend_authoring()
        .accept(
            &*bob.device,
            bob.app.current_manifest_authority(bob.id).unwrap(),
            &bob.card,
            alice.id,
            requested.request_id,
            1002,
            &mut Entropy(71),
        )
        .unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    let route = bob
        .device
        .sign_device_route(hub_core::manifest::DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id: bob.id,
            device_id: bob.device.device_id(),
            device_generation: bob.device.generation(),
            route_generation: 1,
            issued_at_ms: now,
            expires_at_ms: now + 600_000,
            hint_mode: hub_core::manifest::DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            relay_urls: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
    let card = bob
        .device
        .sign_hub_card(HubCardUnsigned {
            rotation_epoch: 2,
            route: Some(route),
            ..bob.card.unsigned.clone()
        })
        .unwrap();
    bob.app.install_local_hub_card(&card, now).unwrap();
    crate::friend_test_support::publish_own_discovery(bob.app.store(), &bob.device, &card, now);
    bob.app.rebuild_account_view(bob.id).unwrap();
    let before = bob
        .app
        .store()
        .mailbox()
        .own_control_revision(bob.id)
        .unwrap();
    let mut changes = bob.app.subscribe_state_invalidations();
    let request = alice
        .device
        .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
            version: WireVersion::new(),
            requester_account: alice.id,
            requester_device_id: alice.device.device_id(),
            requester_device_generation: alice.device.generation(),
            requester_manifest_id: alice.card.unsigned.manifest_id,
            initiator_endpoint_id: alice.card.unsigned.iroh_endpoint_id,
            responder_account: bob.id,
            responder_device_id: bob.device.device_id(),
            responder_device_generation: bob.device.generation(),
            responder_endpoint_id: bob.card.unsigned.iroh_endpoint_id,
            request_nonce: ManifestRefreshRequestNonce::from_bytes([81; 32]),
            limit: 512,
            ext: Default::default(),
        })
        .unwrap();
    let ingress = ManifestRefreshIngress::new(
        Arc::clone(&bob.app),
        Arc::clone(&bob.device),
        ManifestRefreshRoute::new(2),
    );
    ingress
        .prepare(
            AuthenticatedTransportPeer::from_endpoint_id(alice.card.unsigned.iroh_endpoint_id),
            &request,
        )
        .unwrap();
    assert!(
        bob.app
            .store()
            .mailbox()
            .own_control_revision(bob.id)
            .unwrap()
            > before
    );
    assert!(
        std::iter::from_fn(|| changes.try_recv().ok()).any(|change| change.account_id == bob.id
            && change
                .scopes
                .as_slice()
                .contains(&crate::StateInvalidationScope::NetworkRoutes))
    );
}
