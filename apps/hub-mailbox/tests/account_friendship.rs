#![cfg(windows)]

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use hub_app::{
    AccountContactState, AccountNetworkRuntimeConfig, AccountNetworkSupervisor,
    DeliveryRetryRuntimeConfig, FriendDeliveryPath, HubApp, InitialVaultProtector,
    MailboxPollRuntimeConfig, NetworkActivityState, RetryPolicy,
};
use hub_core::{
    friend::FriendDisplayName,
    wire::{ActivityDirection, ContentType, ReceiptStatus},
};
use hub_crypto::{OsEntropy, VaultRecordKind, verify_receipt_for_manifest};
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::EndpointMode;
use hub_store::{OutboxState, VaultKey};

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
        assert!(requested.network_refresh.failure().is_none());

        let pending_b = app_b.project_account(account_b, now_ms + 2).unwrap();
        assert_eq!(pending_b.contacts.len(), 1);
        assert_eq!(pending_b.contacts[0].account_id, account_a);
        assert_eq!(pending_b.contacts[0].state, AccountContactState::Pending);
        let peer_governance = app_a
            .store()
            .peer_governance()
            .snapshot(account_a, account_b)
            .unwrap()
            .expect("inline friend-code import must persist peer governance");
        assert_eq!(peer_governance.frontier.local_account, account_a);
        assert_eq!(peer_governance.frontier.peer_account, account_b);
        assert!(!peer_governance.frontier.refresh_required);
        assert!(!peer_governance.operations.is_empty());
        mailbox.shutdown().await.unwrap();
        let accepted = network_b
            .accept_friend(requested.delivery.request_id, now_ms + 3)
            .await
            .unwrap();
        assert_eq!(accepted.delivery.path, FriendDeliveryPath::DirectReceipt);
        assert!(!accepted.local_friend_code_published);
        assert!(!accepted.delivery.delivery_state_degraded);
        assert!(accepted.network_refresh.failure().is_none());
        network_a.refresh_after_mutation().await.unwrap();

        let accepted_a = app_a.project_account(account_a, now_ms + 4).unwrap();
        let accepted_b = app_b.project_account(account_b, now_ms + 4).unwrap();
        assert_eq!(accepted_a.contacts[0].state, AccountContactState::Accepted);
        assert_eq!(accepted_b.contacts[0].state, AccountContactState::Accepted);
        assert_eq!(network_a.endpoint_addr().unwrap().id, endpoint_a);
        assert_eq!(network_b.endpoint_addr().unwrap().id, endpoint_b);

        let vault = app_a
            .store()
            .vault()
            .unlock_device_platform_user(VaultKey::new(account_a, VaultRecordKind::Device))
            .await
            .unwrap();
        let (device, endpoint_secret) = vault.into_parts();
        drop(endpoint_secret);
        let packet = app_a
            .friend_packet_authoring()
            .enqueue(
                Arc::new(device),
                app_a.current_manifest_authority(account_a).unwrap(),
                account_b,
                ContentType::new("text/plain; charset=utf-8".to_owned()).unwrap(),
                b"hello from account A",
                now_ms + 5,
                &mut OsEntropy,
            )
            .unwrap();
        let delivery_id = packet.envelope.delivery_id;
        let sent = network_a
            .retry_delivery(account_b, delivery_id, now_ms + 5)
            .await
            .unwrap();
        assert_eq!(sent.delivered, 1);
        assert_eq!(sent.mailbox_acknowledged, 0);
        assert_eq!(sent.failed_routes, 0);
        assert_eq!(
            app_a
                .store()
                .outbox()
                .status(delivery_id)
                .unwrap()
                .unwrap()
                .state,
            OutboxState::Delivered
        );
        let outgoing = app_a
            .activity()
            .recent(account_a, 50)
            .unwrap()
            .into_iter()
            .find(|item| item.delivery_id == delivery_id)
            .unwrap();
        assert_eq!(outgoing.direction, ActivityDirection::SENT);
        assert_eq!(outgoing.state, NetworkActivityState::Received);
        let incoming = app_b
            .activity()
            .recent(account_b, 50)
            .unwrap()
            .into_iter()
            .find(|item| item.delivery_id == delivery_id)
            .unwrap();
        assert_eq!(incoming.direction, ActivityDirection::RECEIVED);
        assert_eq!(incoming.state, NetworkActivityState::Received);

        network_a.shutdown().await.unwrap();
        network_b.shutdown().await.unwrap();
    })
    .await
    .expect("account friendship flow must not hang");
}

#[tokio::test]
async fn account_network_runtime_retries_pending_packet_after_restart_and_reconnect() {
    let started = std::time::Instant::now();
    let stage = |label: &'static str| {
        eprintln!(
            "restart_retry stage={label} elapsed_ms={}",
            started.elapsed().as_millis()
        );
    };
    // Includes an intentional 30-second offline dial plus startup and shutdown
    // of both runtimes. The tighter observation deadlines below stay separate.
    tokio::time::timeout(Duration::from_secs(120), async {
        stage("setup_begin");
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
        let friendship_config = AccountNetworkRuntimeConfig {
            mailbox_poll: MailboxPollRuntimeConfig::new(Duration::from_millis(25), 8).unwrap(),
            ..AccountNetworkRuntimeConfig::default()
        };
        let mut sender_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&app_a),
            EndpointMode::LocalOnly,
            route.clone(),
            friendship_config.clone(),
        )
        .await
        .unwrap();
        let mut receiver_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&app_b),
            EndpointMode::LocalOnly,
            route.clone(),
            friendship_config,
        )
        .await
        .unwrap();
        let now_ms = current_time_ms();

        sender_network.publish_friend_code(now_ms).await.unwrap();
        let code_b = receiver_network
            .publish_friend_code(now_ms)
            .await
            .unwrap()
            .friend_code;
        let requested = sender_network
            .request_friend(
                code_b,
                FriendDisplayName::new("Account A".to_owned()).unwrap(),
                now_ms + 1,
            )
            .await
            .unwrap();
        let pending_b = app_b.project_account(account_b, now_ms + 2).unwrap();
        assert_eq!(pending_b.contacts.len(), 1);
        assert_eq!(pending_b.contacts[0].account_id, account_a);
        assert_eq!(pending_b.contacts[0].state, AccountContactState::Pending);
        receiver_network
            .accept_friend(requested.delivery.request_id, now_ms + 3)
            .await
            .unwrap();
        let accepted_b = app_b.project_account(account_b, now_ms + 4).unwrap();
        assert_eq!(accepted_b.contacts[0].state, AccountContactState::Accepted);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let projected = app_a.project_account(account_a, now_ms + 4).unwrap();
                if projected.contacts.iter().any(|contact| {
                    contact.account_id == account_b
                        && contact.state == AccountContactState::Accepted
                }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("sender must durably observe accepted friendship");
        stage("accepted_friendship_refresh_begin");
        sender_network.refresh_after_mutation().await.unwrap();
        stage("accepted_friendship_refresh_end");
        assert_eq!(sender_network.route_report().unwrap().delivery_routes, 1);

        stage("mailbox_shutdown_begin");
        mailbox.shutdown().await.unwrap();
        stage("mailbox_shutdown_end");
        stage("receiver_shutdown_begin");
        receiver_network.shutdown().await.unwrap();
        stage("receiver_shutdown_end");

        stage("device_unlock_enqueue_begin");
        let vault = app_a
            .store()
            .vault()
            .unlock_device_platform_user(VaultKey::new(account_a, VaultRecordKind::Device))
            .await
            .unwrap();
        let (device, endpoint_secret) = vault.into_parts();
        drop(endpoint_secret);
        let pending = app_a
            .friend_packet_authoring()
            .enqueue(
                Arc::new(device),
                app_a.current_manifest_authority(account_a).unwrap(),
                account_b,
                ContentType::new("text/plain; charset=utf-8".to_owned()).unwrap(),
                b"retry after production runtime restart",
                now_ms + 5,
                &mut OsEntropy,
            )
            .unwrap();
        let delivery_id = pending.envelope.delivery_id;
        let packet_id = pending.envelope.packet_id;
        stage("device_unlock_enqueue_end");
        stage("offline_retry_begin");
        let retried = sender_network
            .retry_delivery(account_b, delivery_id, now_ms + 5)
            .await
            .unwrap();
        stage("offline_retry_end");
        assert_eq!(
            retried.delivered, 0,
            "offline direct/mailbox routes must not claim delivery"
        );
        assert_eq!(
            retried.failed_routes, 0,
            "ordinary route unavailability must defer without a runtime route error"
        );
        let pending_delivery = app_a.store().outbox().get(delivery_id).unwrap().unwrap();
        let delivery_revision = pending_delivery.envelope.delivery_revision;
        assert_eq!(pending_delivery.state, OutboxState::Pending);
        assert_eq!(pending_delivery.envelope.packet_id, packet_id);
        let pending_status = app_a.store().outbox().status(delivery_id).unwrap().unwrap();
        assert_eq!(pending_status.state, OutboxState::Pending);
        assert!(pending_status.attempt_count >= 1);
        assert!(pending_status.last_attempt_at_ms.is_some());

        stage("sender_shutdown_begin");
        sender_network.shutdown().await.unwrap();
        stage("sender_shutdown_end");
        drop(app_a);
        drop(app_b);
        stage("reopen_begin");

        let app_a = Arc::new(HubApp::open(Some(directory_a.path())).unwrap());
        let app_b = Arc::new(HubApp::open(Some(directory_b.path())).unwrap());
        assert_eq!(
            app_a
                .activate_local_account()
                .unwrap()
                .unwrap()
                .account_id(),
            account_a
        );
        assert_eq!(
            app_b
                .activate_local_account()
                .unwrap()
                .unwrap()
                .account_id(),
            account_b
        );
        stage("reopen_end");
        let runtime_config = AccountNetworkRuntimeConfig {
            delivery_retry: DeliveryRetryRuntimeConfig::new(
                Duration::from_millis(25),
                10,
                RetryPolicy::new(1, 25).unwrap(),
            )
            .unwrap(),
            ..AccountNetworkRuntimeConfig::default()
        };
        stage("receiver_restart_begin");
        let receiver_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&app_b),
            EndpointMode::LocalOnly,
            route.clone(),
            runtime_config.clone(),
        )
        .await
        .unwrap();
        stage("receiver_restart_end");
        stage("sender_restart_begin");
        let sender_network = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&app_a),
            EndpointMode::LocalOnly,
            route,
            runtime_config,
        )
        .await
        .unwrap();

        stage("sender_restart_end");
        stage("automatic_delivery_begin");
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let status = app_a.store().outbox().status(delivery_id).unwrap().unwrap();
                if status.state == OutboxState::Delivered {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("startup and interval retry must deliver without a manual trigger");

        stage("automatic_delivery_observed");
        let receipt = app_b
            .store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .expect("receiver must persist the exact packet receipt");
        assert_eq!(receipt.unsigned.status, ReceiptStatus::RECEIVED);
        assert_eq!(receipt.unsigned.delivery_id, delivery_id);
        assert_eq!(receipt.unsigned.delivery_revision, delivery_revision);
        assert_eq!(receipt.unsigned.packet_id, packet_id);
        assert_eq!(receipt.unsigned.sender_account, account_a);
        assert_eq!(receipt.unsigned.receiver_account, account_b);
        let receiver_manifest = app_b.current_manifest_authority(account_b).unwrap();
        verify_receipt_for_manifest(&receipt, receiver_manifest.manifest()).unwrap();
        let received_identity = app_a
            .store()
            .outbox()
            .archived_received_receipt_identity(delivery_id)
            .unwrap()
            .unwrap();
        assert_eq!(received_identity.delivery_revision, delivery_revision);
        assert_eq!(received_identity.packet_id, packet_id);

        let outgoing = app_a
            .activity()
            .recent(account_a, 50)
            .unwrap()
            .into_iter()
            .find(|item| item.delivery_id == delivery_id)
            .unwrap();
        assert_eq!(outgoing.direction, ActivityDirection::SENT);
        assert_eq!(outgoing.state, NetworkActivityState::Received);
        assert_eq!(outgoing.packet_id, packet_id);
        assert_eq!(outgoing.delivery_revision, delivery_revision);
        let incoming = app_b
            .activity()
            .recent(account_b, 50)
            .unwrap()
            .into_iter()
            .find(|item| item.delivery_id == delivery_id)
            .expect("receiver must project the incoming packet activity");
        assert_eq!(incoming.direction, ActivityDirection::RECEIVED);
        assert_eq!(incoming.state, NetworkActivityState::Received);
        assert_eq!(incoming.packet_id, packet_id);
        assert_eq!(incoming.delivery_revision, delivery_revision);

        stage("final_sender_shutdown_begin");
        sender_network.shutdown().await.unwrap();
        stage("final_sender_shutdown_end");
        stage("final_receiver_shutdown_begin");
        receiver_network.shutdown().await.unwrap();
        stage("final_receiver_shutdown_end");
    })
    .await
    .expect("production runtime restart and retry flow must not hang");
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
