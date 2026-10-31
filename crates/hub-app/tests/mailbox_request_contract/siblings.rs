//! A real paired sibling accepts R from document sync without a cached peer card.
#![deny(missing_docs, warnings)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use hub_app::{
    HubApp,
    sync::{DeviceSyncClient, DeviceSyncHandler, DeviceSyncRuntimeConfig, DeviceSyncTarget},
};
use hub_core::{document::RelationshipDocumentIdBody, wire::WireVersion};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{EndpointMode, HubProtocol, HubRouterBuilder};

#[tokio::test]
async fn paired_sibling_accepts_the_document_request_and_all_three_devices_agree() {
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let alice = Account::new(ALICE, 191);
        let bob = Account::new(BOB, 201);
        alice.knows(&bob);
        bob.knows(&alice);
        let now = hub_core::time::unix_now_ms_saturating();
        let requested = alice
            .app
            .friend_authoring()
            .request(
                alice.device.as_ref(),
                alice.app.current_manifest_authority(alice.id).unwrap(),
                &alice.card,
                &bob.card,
                FriendDisplayName::new("Alice".into()).unwrap(),
                now,
                &mut Entropy(211),
            )
            .unwrap();
        admission::admit(
            Arc::clone(&bob.app),
            &bob.device,
            &requested.request,
            &alice.operations,
            now + 10,
        )
        .await
        .unwrap();
        let password = VaultPassword::new("current-first-contact-fixture");
        let (_directory, sibling, device) = paired::join(&bob.app, &password).await;
        assert_eq!(
            state(&sibling, bob.id, alice.id),
            Some(ContactState::PENDING)
        );
        assert!(
            sibling
                .store()
                .relationships()
                .requested_node(bob.id, alice.id, requested.node)
                .unwrap()
                .is_some()
        );
        assert!(
            sibling
                .store()
                .mailbox()
                .load_ticket(bob.id, alice.id)
                .unwrap()
                .is_none()
        );

        // The foreground accept owner obtains a fresh complete sender snapshot before signing.
        let latest =
            hub_viewbase::ValidatedMailboxAuthority::validate(alice.id, alice.operations.clone())
                .unwrap();
        let prepared = sibling
            .store()
            .mailbox()
            .prepare_control_authority(bob.id, latest)
            .unwrap();
        sibling
            .store()
            .mailbox()
            .install_control_authority(prepared)
            .unwrap();
        sibling
            .store()
            .hub_cards()
            .remove_account(alice.id)
            .unwrap();
        assert!(
            sibling
                .store()
                .hub_cards()
                .current(alice.id)
                .unwrap()
                .is_none()
        );
        let node = sibling
            .unlock_local_device_platform_user()
            .await
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let now = hub_core::time::unix_now_ms_saturating();
        let card = node.prepare_local_hub_card(&sibling, now).unwrap();
        let accepted = sibling
            .friend_authoring()
            .accept(
                device.as_ref(),
                sibling.current_manifest_authority(bob.id).unwrap(),
                card.card(),
                alice.id,
                requested.request_id,
                now,
                &mut Entropy(231),
            )
            .unwrap();
        assert_eq!(
            state(&sibling, bob.id, alice.id),
            Some(ContactState::ACCEPTED)
        );
        assert!(
            sibling
                .store()
                .mailbox()
                .load_ticket(bob.id, alice.id)
                .unwrap()
                .is_some()
        );
        assert_eq!(bob.state(alice.id), Some(ContactState::PENDING));
        sync_relationship(&bob, &sibling, &device, &node, alice.id, &password).await;
        assert_eq!(bob.state(alice.id), Some(ContactState::ACCEPTED));
        let evidence = finalize(&accepted);
        FriendRequestIngress::new_with_authority(
            Arc::clone(&alice.app),
            Arc::clone(&alice.device),
            alice.app.current_manifest_authority(alice.id).unwrap(),
        )
        .unwrap()
        .receive_from_mailbox_with_finalized_authority(
            FriendControlBody::decision(accepted.decision),
            &evidence,
        )
        .unwrap();
        assert_eq!(alice.state(bob.id), Some(ContactState::ACCEPTED));
        node.shutdown().await;
    })
    .await
    .expect("paired pending consent and decision sync stay bounded");
}

fn state(
    app: &HubApp,
    account: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
) -> Option<ContactState> {
    app.rebuild_account_view(account)
        .unwrap()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .map(|contact| contact.state)
}

pub(super) async fn sync_relationship(
    owner: &Account,
    sibling: &Arc<HubApp>,
    device: &Arc<DeviceKeyBundle>,
    node: &hub_app::LocalDeviceNode,
    peer: hub_core::ids::AccountId,
    password: &VaultPassword,
) {
    let router = HubRouterBuilder::new(node.endpoint().clone())
        .accept_handler(
            HubProtocol::DeviceSync,
            DeviceSyncHandler::new(
                Arc::clone(sibling),
                Arc::clone(device),
                DeviceSyncRuntimeConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let root_node = owner
        .app
        .unlock_local_device_password(password, hub_core::time::unix_now_ms_saturating())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let document = hub_store::RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: owner.id,
        peer_account: peer,
        generation: 1,
    })
    .unwrap();
    for attempt in 0..4 {
        let result = DeviceSyncClient::new(DeviceSyncRuntimeConfig::production())
            .sync_relationship_document(
                &owner.app,
                root_node.endpoint(),
                DeviceSyncTarget::new(
                    device.device_id(),
                    device.generation(),
                    router.endpoint().addr(),
                )
                .unwrap(),
                &owner.device,
                document.clone(),
            )
            .await;
        let raced = matches!(&result,
            Err(hub_app::sync::DeviceSyncNetworkError::RelationshipSession(error))
                if matches!(error.as_ref(), hub_app::sync::RelationshipSyncSessionError::Registry(error)
                    if matches!(error.as_ref(),
                        hub_app::sync::RelationshipDocumentRegistryError::RelationshipStore(
                            hub_store::RelationshipStoreError::RetirementCasConflict))));
        if !raced || attempt == 3 {
            result.unwrap();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        owner.app.rebuild_account_view(owner.id).unwrap();
        sibling.rebuild_account_view(owner.id).unwrap();
    }
    router.shutdown().await.unwrap();
    root_node.shutdown().await;
}
