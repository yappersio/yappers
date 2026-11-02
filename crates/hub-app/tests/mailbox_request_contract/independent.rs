//! Independent paired creators converge through actual signed requests and document sync.
#![deny(missing_docs, warnings)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use hub_app::{AuthoredFriendRequest, HubApp};
use hub_core::{ids::AccountId, view::ContactView};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::EndpointMode;

fn contact(app: &HubApp, local: AccountId, peer: AccountId) -> ContactView {
    app.rebuild_account_view(local)
        .unwrap()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .unwrap()
        .clone()
}
fn request(
    app: &HubApp,
    device: &DeviceKeyBundle,
    card: &hub_core::hub_card::HubCard,
    peer: &hub_core::hub_card::HubCard,
    now: u64,
    marker: u8,
) -> AuthoredFriendRequest {
    app.friend_authoring()
        .request(
            device,
            app.current_manifest_authority(card.unsigned.account_id)
                .unwrap(),
            card,
            peer,
            FriendDisplayName::new("Alice".into()).unwrap(),
            now,
            &mut Entropy(marker),
        )
        .unwrap()
}

#[tokio::test]
async fn independent_paired_requests_and_reverse_delivery_converge_without_request_receipts() {
    tokio::time::timeout(std::time::Duration::from_secs(90), async {
        let alice = Account::new(ALICE, 61);
        let bob = Account::new(BOB, 71);
        alice.knows(&bob);
        bob.knows(&alice);
        let password = VaultPassword::new("current-first-contact-fixture");
        let (_alice_dir, alice_sibling, alice_device) = paired::join(&alice.app, &password).await;
        let (_bob_dir, bob_sibling, bob_device) = paired::join(&bob.app, &password).await;
        let now = hub_core::time::unix_now_ms_saturating();
        let bob_node = bob
            .app
            .unlock_local_device_password(&password, now)
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let bob_card = bob_node.prepare_local_hub_card(&bob.app, now).unwrap();
        let bob_authority = bob.app.current_manifest_authority(bob.id).unwrap();
        for app in [&alice.app, &alice_sibling] {
            current_account::setup::install_peer(
                app,
                &bob.mnemonic,
                &bob.device,
                bob_authority.operations(),
            );
            current_account::setup::install_peer_card(
                app,
                bob_card.card(),
                bob_authority.operations(),
            );
        }
        bob_node.shutdown().await;
        let alice_node = alice
            .app
            .unlock_local_device_password(&password, hub_core::time::unix_now_ms_saturating())
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let sibling_node = alice_sibling
            .unlock_local_device_platform_user()
            .await
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let alice_card = alice_node.prepare_local_hub_card(&alice.app, now).unwrap();
        let sibling_card = sibling_node
            .prepare_local_hub_card(&alice_sibling, now)
            .unwrap();
        let first = request(
            &alice.app,
            &alice.device,
            alice_card.card(),
            bob_card.card(),
            now,
            81,
        );
        let second = request(
            &alice_sibling,
            &alice_device,
            sibling_card.card(),
            bob_card.card(),
            now,
            91,
        );
        assert_ne!(first.request_id, second.request_id);
        assert_ne!(first.node, second.node);
        alice_node.shutdown().await;
        // Both exact requests wait while pairing makes the second author's anchor historical.
        let (_advance_dir, _, _) = paired::join(&alice.app, &password).await;
        let anchor = hub_core::ids::ManifestId::from_bytes(
            second
                .request
                .request
                .decode()
                .unwrap()
                .ext
                .author_manifest_id
                .unwrap(),
        );
        for app in [&bob.app, &bob_sibling] {
            assert!(
                app.store()
                    .manifests()
                    .get_trusted(alice.id, anchor)
                    .unwrap()
                    .is_none()
            );
        }
        let operations = alice
            .app
            .current_manifest_authority(alice.id)
            .unwrap()
            .operations()
            .to_vec();
        let complete =
            hub_viewbase::ValidatedGovernanceClosure::validate(alice.id, operations.clone())
                .unwrap();
        let authority =
            hub_viewbase::ValidatedMailboxAuthority::validate(alice.id, operations.clone())
                .unwrap();
        let prepared = alice_sibling
            .store()
            .mailbox()
            .prepare_control_authority(alice.id, authority)
            .unwrap();
        alice_sibling
            .store()
            .merge_pairing_governance(complete.validated_manifest(), prepared)
            .unwrap();
        alice_sibling.rebuild_account(alice.id, &[]).unwrap();
        for (app, device, requests) in [
            (&bob.app, &bob.device, [&first, &second]),
            (&bob_sibling, &bob_device, [&second, &first]),
        ] {
            for authored in requests {
                assert!(
                    admission::admit(
                        Arc::clone(app),
                        device,
                        &authored.request,
                        &operations,
                        now + 1
                    )
                    .await
                    .unwrap()
                    .is_some()
                );
            }
        }
        let pending_node = bob_sibling
            .unlock_local_device_platform_user()
            .await
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        // Each recipient admits one pending request; exchange those admitted nodes before comparing.
        siblings::sync_relationship(
            &bob,
            &bob_sibling,
            &bob_device,
            &pending_node,
            alice.id,
            &password,
        )
        .await;
        pending_node.shutdown().await;
        let selected = contact(&bob.app, bob.id, alice.id);
        assert_eq!(selected.state, ContactState::PENDING);
        assert_eq!(selected, contact(&bob_sibling, bob.id, alice.id));
        siblings::sync_relationship(
            &alice,
            &alice_sibling,
            &alice_device,
            &sibling_node,
            bob.id,
            &password,
        )
        .await;
        let accepted = bob
            .app
            .friend_authoring()
            .accept(
                bob.device.as_ref(),
                bob.app.current_manifest_authority(bob.id).unwrap(),
                bob_card.card(),
                alice.id,
                selected.request_id.unwrap(),
                now + 2,
                &mut Entropy(101),
            )
            .unwrap();
        let bob_sibling_node = bob_sibling
            .unlock_local_device_platform_user()
            .await
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        siblings::sync_relationship(
            &bob,
            &bob_sibling,
            &bob_device,
            &bob_sibling_node,
            alice.id,
            &password,
        )
        .await;
        let evidence = finalize(&accepted);
        for (app, device) in [(&alice.app, &alice.device), (&alice_sibling, &alice_device)] {
            FriendRequestIngress::new_with_authority(
                Arc::clone(app),
                Arc::clone(device),
                app.current_manifest_authority(alice.id).unwrap(),
            )
            .unwrap()
            .receive_from_mailbox_with_finalized_authority(
                FriendControlBody::decision(accepted.decision.clone()),
                &evidence,
            )
            .unwrap();
            let current = contact(app, alice.id, bob.id);
            assert_eq!(current.state, ContactState::ACCEPTED);
            assert_eq!(current.request_id, selected.request_id);
        }
        for (app, device) in [(&bob.app, &bob.device), (&bob_sibling, &bob_device)] {
            for authored in [&first, &second] {
                assert!(
                    admission::admit(
                        Arc::clone(app),
                        device,
                        &authored.request,
                        &operations,
                        now + 3
                    )
                    .await
                    .unwrap()
                    .is_none()
                );
            }
            let current = contact(app, bob.id, alice.id);
            assert_eq!(current.state, ContactState::ACCEPTED);
            assert_eq!(current.request_id, selected.request_id);
        }
        sibling_node.shutdown().await;
        bob_sibling_node.shutdown().await;
    })
    .await
    .expect("paired request convergence stays bounded");
}
