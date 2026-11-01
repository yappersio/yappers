//! The running account router stages R across authority replacement before empty completion.
use super::*;
use hub_app::{AccountNetworkRefresh, AccountNetworkSupervisor};
use hub_core::wire::ContactState;
use hub_net::{EndpointMode, FriendRequestClient};
use std::{sync::Arc, time::Duration};
#[path = "../support/device_authorization.rs"]
mod device_authorization;

#[tokio::test]
async fn running_account_stages_requests_before_and_after_authority_replacement() {
    if let Ok(filter) = std::env::var("MAILBOX_REQUEST_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .try_init();
    }
    tokio::time::timeout(Duration::from_secs(60), async {
        let case = Case::at(hub_core::time::unix_now_ms_saturating());
        let bob = &case._bob;
        bob.app
            .unlock_app_password(
                hub_crypto::VaultPassword::new("current-first-contact-fixture"),
                hub_core::time::unix_now_ms_saturating(),
            )
            .await
            .unwrap();
        let mut supervisor =
            AccountNetworkSupervisor::start(Arc::clone(&bob.app), EndpointMode::LocalOnly)
                .await
                .unwrap();
        let endpoint_before = supervisor.endpoint_addr().unwrap().id;
        let alice_node = case
            .alice
            .app
            .unlock_local_device_password(
                &hub_crypto::VaultPassword::new("current-first-contact-fixture"),
                hub_core::time::unix_now_ms_saturating(),
            )
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let client = FriendRequestClient::new();
        client
            .send_request(
                alice_node.endpoint(),
                supervisor.endpoint_addr().unwrap(),
                &case.first.request,
            )
            .await
            .unwrap();
        let event = bob
            .app
            .store()
            .mailbox()
            .live_request_event(bob.id, case.first.node)
            .unwrap()
            .expect("clean EOF follows durable staging in the running router");

        let sibling = hub_crypto::DeviceKeyBundle::generate(1, &mut Entropy(231)).unwrap();
        let authority = device_authorization::authorize_retained_device(
            &bob.app,
            &bob.mnemonic.derive_root_signing_key().unwrap(),
            &sibling,
        );
        assert!(matches!(
            supervisor.refresh_after_mutation().await.unwrap(),
            AccountNetworkRefresh::AuthorityApplied { .. }
        ));
        assert_eq!(
            supervisor.authority_manifest_id(),
            Some(authority.manifest().manifest_id)
        );
        assert_eq!(supervisor.endpoint_addr().unwrap().id, endpoint_before);
        assert_eq!(supervisor.restart_count(), 0);
        for _ in 0..20 {
            client
                .send_request(
                    alice_node.endpoint(),
                    supervisor.endpoint_addr().unwrap(),
                    &case.first.request,
                )
                .await
                .unwrap();
        }
        assert!(
            bob.app
                .store()
                .mailbox()
                .live_request_event(bob.id, case.first.node)
                .unwrap()
                == Some(event)
        );
        assert_eq!(case.alice.state(bob.id), Some(ContactState::PENDING));
        assert!(
            bob.app
                .store()
                .mailbox()
                .load_ticket(bob.id, case.alice.id)
                .unwrap()
                .is_none()
        );
        assert!(
            case.alice
                .app
                .store()
                .mailbox()
                .load_ticket(case.alice.id, bob.id)
                .unwrap()
                .is_none()
        );
        assert!(
            case.alice
                .app
                .store()
                .outbox()
                .pending_account_page(case.alice.id, None, 64)
                .unwrap()
                .0
                .is_empty()
        );
        assert!(
            case.alice
                .app
                .store()
                .mailbox()
                .request_intent(case.alice.id, *case.first.request_id.as_bytes())
                .unwrap()
                .unwrap()
                == case.first.intent
        );
        supervisor.shutdown().await.unwrap();
        alice_node.shutdown().await;
    })
    .await
    .expect("account request staging and authority replacement stay bounded");
}
