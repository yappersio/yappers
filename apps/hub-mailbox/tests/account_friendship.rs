#![cfg(windows)]

use std::{sync::Arc, time::SystemTime};

use hub_app::{
    AccountContactState, AccountNetworkSupervisor, FriendDeliveryPath, HubApp,
    InitialVaultProtector, NetworkActivityState,
};
use hub_core::{
    friend::FriendDisplayName,
    wire::{ActivityDirection, ContentType},
};
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::EndpointMode;

const ACCOUNT_A_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const ACCOUNT_B_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

#[tokio::test]
async fn account_supervisors_publish_request_accept_and_packet_over_existing_endpoints() {
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = MailboxService::start(
            MailboxServiceConfig::load_or_create(
                Some(mailbox_directory.path()),
                EndpointMode::LocalOnly,
            )
            .unwrap(),
        )
        .await
        .unwrap();
        let route =
            hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();

        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let app_a = Arc::new(HubApp::open(Some(directory_a.path())).unwrap());
        let app_b = Arc::new(HubApp::open(Some(directory_b.path())).unwrap());
        let account_a = app_a
            .import_account(ACCOUNT_A_MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap()
            .account()
            .identity()
            .account_id();
        let account_b = app_b
            .import_account(ACCOUNT_B_MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap()
            .account()
            .identity()
            .account_id();
        let mut network_a = AccountNetworkSupervisor::start(
            Arc::clone(&app_a),
            EndpointMode::LocalOnly,
            route.clone(),
        )
        .await
        .unwrap();
        let mut network_b =
            AccountNetworkSupervisor::start(Arc::clone(&app_b), EndpointMode::LocalOnly, route)
                .await
                .unwrap();
        let endpoint_a = network_a.endpoint_addr().unwrap().id;
        let endpoint_b = network_b.endpoint_addr().unwrap().id;
        let now_ms = current_time_ms();

        network_a.publish_friend_code(now_ms).await.unwrap();
        let code_b = network_b
            .publish_friend_code(now_ms)
            .await
            .unwrap()
            .friend_code;
        let requested = network_a
            .request_friend(
                code_b,
                FriendDisplayName::new("Account A".to_owned()).unwrap(),
                now_ms + 1,
            )
            .await
            .unwrap();
        assert_eq!(requested.delivery.path, FriendDeliveryPath::DirectReceipt);
        assert_eq!(requested.delivery.peer_account, account_b);
        assert!(requested.local_friend_code_published);
        assert!(!requested.delivery.delivery_state_degraded);
        assert!(requested.network_refresh.is_some());

        let pending_b = app_b.project_account(account_b, now_ms + 2).unwrap();
        assert_eq!(pending_b.contacts.len(), 1);
        assert_eq!(pending_b.contacts[0].account_id, account_a);
        assert_eq!(pending_b.contacts[0].state, AccountContactState::Pending);
        mailbox.shutdown().await.unwrap();
        let accepted = network_b
            .accept_friend(requested.delivery.request_id, now_ms + 3)
            .await
            .unwrap();
        assert_eq!(accepted.delivery.path, FriendDeliveryPath::DirectReceipt);
        assert!(!accepted.local_friend_code_published);
        assert!(!accepted.delivery.delivery_state_degraded);
        assert!(accepted.network_refresh.is_some());
        network_a.refresh_after_mutation().await.unwrap();

        let accepted_a = app_a.project_account(account_a, now_ms + 4).unwrap();
        let accepted_b = app_b.project_account(account_b, now_ms + 4).unwrap();
        assert_eq!(accepted_a.contacts[0].state, AccountContactState::Accepted);
        assert_eq!(accepted_b.contacts[0].state, AccountContactState::Accepted);
        assert_eq!(network_a.endpoint_addr().unwrap().id, endpoint_a);
        assert_eq!(network_b.endpoint_addr().unwrap().id, endpoint_b);

        let packet = network_a
            .send_packet(
                account_b,
                ContentType::new("text/plain; charset=utf-8".to_owned()).unwrap(),
                b"hello from account A",
                now_ms + 5,
            )
            .await
            .unwrap();
        assert_eq!(packet.path, FriendDeliveryPath::DirectReceipt);
        assert!(!packet.delivery_state_degraded);
        let outgoing = app_a
            .activity()
            .recent(account_a, 50)
            .unwrap()
            .into_iter()
            .find(|item| item.delivery_id == packet.delivery_id)
            .unwrap();
        assert_eq!(outgoing.direction, ActivityDirection::SENT);
        assert_eq!(outgoing.state, NetworkActivityState::Received);
        let incoming = app_b
            .activity()
            .recent(account_b, 50)
            .unwrap()
            .into_iter()
            .find(|item| item.delivery_id == packet.delivery_id)
            .unwrap();
        assert_eq!(incoming.direction, ActivityDirection::RECEIVED);
        assert_eq!(incoming.state, NetworkActivityState::Received);

        network_a.shutdown().await.unwrap();
        network_b.shutdown().await.unwrap();
    })
    .await
    .expect("account friendship flow must not hang");
}

fn current_time_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}
