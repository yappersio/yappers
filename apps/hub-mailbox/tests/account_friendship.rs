#![cfg(windows)]

#[path = "../../../crates/hub-app/tests/support/seeded_fresh_account.rs"]
mod seeded_fresh_account;
use seeded_fresh_account::SeededFreshAccountFixture;

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use hub_app::{
    AccountContact, AccountContactState, AccountNetworkRuntimeConfig, AccountNetworkSupervisor,
    DefaultMailboxRoute, DeliveryRetryRuntimeConfig, FriendDeliveryPath, HubApp,
    InitialVaultProtector, MailboxPollRuntimeConfig, NetworkActivityState, ProfileAvatarUpdate,
    ProfileUpdate, ResolvedShortCode, RetryPolicy, ScopedInviteTicket,
};
use hub_core::{
    codec::encode_canonical_body,
    domain::ProfileDisplayName,
    friend::FriendDisplayName,
    ids::{AccountId, DeliveryId},
    limits::QR_HUB_CARD_PAYLOAD_BYTES,
    wire::{ActivityDirection, ContentType, ReceiptStatus},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, VaultRecordKind, verify_receipt_for_manifest};
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::{
    EndpointMode,
    short_code_registry::{MemoryShortCodeRegistry, ShortCodeRegistry},
};
use hub_store::{OutboxState, VaultKey};

const ACCOUNT_A_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const ACCOUNT_B_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const ACCOUNT_C_MNEMONIC: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong";
/// How long a test waits for a contact to reach a state: a retry of a peer
/// that just came back, or a mailbox poll, lands well within it.
const CONTACT_WAIT: Duration = Duration::from_secs(90);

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
            .create_seeded_account_fixture(ACCOUNT_A_MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap()
            .account_id();
        let account_b = app_b
            .create_seeded_account_fixture(ACCOUNT_B_MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap()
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
            .create_seeded_account_fixture(ACCOUNT_A_MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap()
            .account_id();
        let account_b = app_b
            .create_seeded_account_fixture(ACCOUNT_B_MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap()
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

/// Test round 1, T33: without an always-on mailbox a device's mailbox goes
/// down with it, so a request to an offline recipient waits in the sender's
/// outbox, `Deferred`, and survives the sender's restart; the sender's retry
/// delivers it once the recipient is back. The acceptance goes the same way
/// to a requester that went offline in turn.
#[tokio::test]
async fn friend_request_and_accept_reach_a_peer_that_was_offline() {
    tokio::time::timeout(Duration::from_secs(360), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = start_mailbox(mailbox_directory.path()).await;
        let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let (app_a, account_a) = import_account(directory_a.path(), ACCOUNT_A_MNEMONIC);
        let (app_b, account_b) = import_account(directory_b.path(), ACCOUNT_B_MNEMONIC);
        let mut network_a = start_network(&app_a, &route, prompt_config()).await;
        let mut network_b = start_network(&app_b, &route, prompt_config()).await;
        let invite_b = network_b
            .prepare_friend_invite(current_time_ms())
            .await
            .unwrap()
            .friend_invite;
        network_b.shutdown().await.unwrap();
        mailbox.shutdown().await.unwrap();

        let requested = network_a
            .request_friend_invite(invite_b, display_name("Account A"), None, current_time_ms())
            .await
            .unwrap();
        assert_eq!(requested.delivery.path, FriendDeliveryPath::Deferred);
        assert!(!requested.local_friend_code_published);
        let request_delivery = requested.delivery.delivery_id;

        // The sender restarts with the request still queued, then the
        // recipient comes back.
        network_a.shutdown().await.unwrap();
        drop(app_a);
        let app_a = reopen(directory_a.path(), account_a);
        assert_eq!(
            app_a
                .store()
                .outbox()
                .status(request_delivery)
                .unwrap()
                .unwrap()
                .state,
            OutboxState::Pending
        );
        let network_a = start_network(&app_a, &route, prompt_config()).await;
        let mut network_b = start_network(&app_b, &route, prompt_config()).await;
        let pending =
            wait_for_contact(&app_b, account_b, account_a, AccountContactState::Pending).await;
        assert_eq!(pending.request_id, Some(requested.delivery.request_id));
        assert!(pending.can_accept);
        wait_for_delivered(&app_a, request_delivery).await;

        // The mirror: the requester is offline as the recipient accepts.
        network_a.shutdown().await.unwrap();
        let accepted = network_b
            .accept_friend(requested.delivery.request_id, current_time_ms())
            .await
            .unwrap();
        assert_eq!(accepted.delivery.path, FriendDeliveryPath::Deferred);
        let accept_delivery = accepted.delivery.delivery_id;
        network_b.shutdown().await.unwrap();
        drop(app_b);
        let app_b = reopen(directory_b.path(), account_b);
        let network_b = start_network(&app_b, &route, prompt_config()).await;
        let network_a = start_network(&app_a, &route, prompt_config()).await;
        wait_for_contact(&app_a, account_a, account_b, AccountContactState::Accepted).await;
        wait_for_delivered(&app_b, accept_delivery).await;
        wait_for_contact(&app_b, account_b, account_a, AccountContactState::Accepted).await;

        network_a.shutdown().await.unwrap();
        network_b.shutdown().await.unwrap();
    })
    .await
    .expect("the offline friendship flow must not hang");
}

/// Test round 1, T33: with an always-on mailbox neither side needs the other
/// online. Requests from two accounts to an offline recipient are
/// `MailboxSubmitted` and both reach it, as it comes back, while their
/// senders are offline too; the acceptance returns the same way.
#[tokio::test]
async fn friend_request_and_accept_reach_offline_peers_through_the_always_on_mailbox() {
    tokio::time::timeout(Duration::from_secs(240), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = start_mailbox(mailbox_directory.path()).await;
        let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let directory_c = tempfile::tempdir().unwrap();
        let (app_a, account_a) = import_account(directory_a.path(), ACCOUNT_A_MNEMONIC);
        let (app_b, account_b) = import_account(directory_b.path(), ACCOUNT_B_MNEMONIC);
        let (app_c, account_c) = import_account(directory_c.path(), ACCOUNT_C_MNEMONIC);
        let mut network_a = start_network(&app_a, &route, prompt_config()).await;
        let mut network_b = start_network(&app_b, &route, prompt_config()).await;
        let mut network_c = start_network(&app_c, &route, prompt_config()).await;
        let invite_b = network_b
            .prepare_friend_invite(current_time_ms())
            .await
            .unwrap()
            .friend_invite;
        network_b.shutdown().await.unwrap();

        let requested = network_a
            .request_friend_invite(
                invite_b.clone(),
                display_name("Account A"),
                None,
                current_time_ms(),
            )
            .await
            .unwrap();
        assert_eq!(
            requested.delivery.path,
            FriendDeliveryPath::MailboxSubmitted
        );
        network_a.shutdown().await.unwrap();
        let requested_c = network_c
            .request_friend_invite(invite_b, display_name("Account C"), None, current_time_ms())
            .await
            .unwrap();
        assert_eq!(
            requested_c.delivery.path,
            FriendDeliveryPath::MailboxSubmitted
        );
        network_c.shutdown().await.unwrap();

        let mut network_b = start_network(&app_b, &route, prompt_config()).await;
        let pending =
            wait_for_contact(&app_b, account_b, account_a, AccountContactState::Pending).await;
        assert_eq!(pending.request_id, Some(requested.delivery.request_id));
        let pending_c =
            wait_for_contact(&app_b, account_b, account_c, AccountContactState::Pending).await;
        assert_eq!(pending_c.request_id, Some(requested_c.delivery.request_id));
        let accepted = network_b
            .accept_friend(requested.delivery.request_id, current_time_ms())
            .await
            .unwrap();
        assert_eq!(accepted.delivery.path, FriendDeliveryPath::MailboxSubmitted);
        network_b.shutdown().await.unwrap();

        let network_a = start_network(&app_a, &route, prompt_config()).await;
        wait_for_contact(&app_a, account_a, account_b, AccountContactState::Accepted).await;

        network_a.shutdown().await.unwrap();
        mailbox.shutdown().await.unwrap();
    })
    .await
    .expect("the always-on mailbox friendship flow must not hang");
}

/// Test round 1, T33: a request by a personal short code reaches a
/// recipient that went offline after sharing the code: the code resolves
/// from the registry alone, the always-on mailbox takes the request, and
/// the recipient finds it there when it comes back.
#[tokio::test]
async fn a_short_code_request_reaches_an_offline_recipient() {
    tokio::time::timeout(Duration::from_secs(180), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = start_mailbox(mailbox_directory.path()).await;
        let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let (app_a, account_a) = import_account(directory_a.path(), ACCOUNT_A_MNEMONIC);
        let (app_b, account_b) = import_account(directory_b.path(), ACCOUNT_B_MNEMONIC);
        let registry: Arc<dyn ShortCodeRegistry> = Arc::new(MemoryShortCodeRegistry::default());
        app_a.short_codes().use_registry(Arc::clone(&registry));
        app_b.short_codes().use_registry(registry);
        let mut network_a = start_network(&app_a, &route, prompt_config()).await;
        let mut network_b = start_network(&app_b, &route, prompt_config()).await;
        let code = network_b
            .friend_short_code(current_time_ms())
            .await
            .unwrap();
        network_b.shutdown().await.unwrap();

        let resolved = network_a
            .resolve_short_code(&code.display(), current_time_ms())
            .await
            .unwrap();
        let ResolvedShortCode::FriendInvite { invite, .. } = resolved else {
            panic!("a friend code stands for a friend invite");
        };
        assert_eq!(invite.card().unsigned.account_id, account_b);
        assert!(invite.card().unsigned.inline_manifest_proof.is_some());
        let requested = network_a
            .request_friend_invite(invite, display_name("Account A"), None, current_time_ms())
            .await
            .unwrap();
        assert_eq!(
            requested.delivery.path,
            FriendDeliveryPath::MailboxSubmitted
        );
        network_a.shutdown().await.unwrap();

        let network_b = start_network(&app_b, &route, prompt_config()).await;
        let pending =
            wait_for_contact(&app_b, account_b, account_a, AccountContactState::Pending).await;
        assert_eq!(pending.request_id, Some(requested.delivery.request_id));

        network_b.shutdown().await.unwrap();
        mailbox.shutdown().await.unwrap();
    })
    .await
    .expect("the short-code friendship flow must not hang");
}

/// Test round 1, T33: a request to a Space member by the friend invite its
/// device handed out over the Space session (R-FRIEND-1) -- what the
/// desktop's `request_friend_from_space` sends -- reaches the member that
/// went offline with no always-on mailbox. The request waits in the
/// sender's outbox under a backoff of two minutes and more; the Space
/// session the member opens as it comes back shows the sender that it is
/// reachable, and the request goes at once.
#[tokio::test]
async fn a_space_member_request_reaches_a_member_that_was_offline() {
    tokio::time::timeout(Duration::from_secs(300), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = start_mailbox(mailbox_directory.path()).await;
        let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let (app_a, account_a) = import_account(directory_a.path(), ACCOUNT_A_MNEMONIC);
        let (app_b, account_b) = import_account(directory_b.path(), ACCOUNT_B_MNEMONIC);
        let registry: Arc<dyn ShortCodeRegistry> = Arc::new(MemoryShortCodeRegistry::default());
        app_a.short_codes().use_registry(Arc::clone(&registry));
        app_b.short_codes().use_registry(registry);
        let mut network_a = start_network(&app_a, &route, patient_config()).await;
        let mut network_b = start_network(&app_b, &route, patient_config()).await;
        let device_a = unlock_device(&app_a, account_a).await;
        let device_b = unlock_device(&app_b, account_b).await;
        app_b
            .profile_authoring()
            .set(
                &device_b,
                ProfileUpdate {
                    display_name: ProfileDisplayName::new("Account B".to_owned()).unwrap(),
                    about: None,
                    status: None,
                    avatar: ProfileAvatarUpdate::Keep,
                    banner: hub_app::ProfileBannerUpdate::Keep,
                },
                current_time_ms(),
            )
            .unwrap();
        let room_id = app_a
            .scoped_rooms()
            .create_space(&device_a, "Space", current_time_ms())
            .unwrap()
            .room_id;
        let ticket = app_a
            .scoped_rooms()
            .invite(&device_a, room_id, account_b, current_time_ms())
            .unwrap();
        let hint = network_a.scoped_endpoint_hint().unwrap().unwrap();
        let joined = network_b
            .redeem_scoped_invite(ScopedInviteTicket {
                issuer_endpoint_hint: Some(hint),
                ..ticket
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(joined, room_id);
        // The member holds a current card, and its device hands the invite
        // out over the Space session while it is online.
        network_b
            .prepare_friend_invite(current_time_ms())
            .await
            .unwrap();
        let member = network_a
            .member_friend_invite(room_id, account_b, current_time_ms())
            .await
            .unwrap();
        assert_eq!(member.invite.card().unsigned.account_id, account_b);
        assert_eq!(member.request_work_bits, 0);
        let invite = member.invite;
        network_b.shutdown().await.unwrap();
        mailbox.shutdown().await.unwrap();

        let requested = network_a
            .request_friend_invite(invite, display_name("Account A"), None, current_time_ms())
            .await
            .unwrap();
        assert_eq!(requested.delivery.path, FriendDeliveryPath::Deferred);
        let backoff_until = wait_for_backoff(&app_a, requested.delivery.delivery_id).await;

        let network_b = start_network(&app_b, &route, patient_config()).await;
        let pending =
            wait_for_contact(&app_b, account_b, account_a, AccountContactState::Pending).await;
        assert_eq!(pending.request_id, Some(requested.delivery.request_id));
        assert!(
            current_time_ms() < backoff_until,
            "the request must go when the member comes back, not after its backoff"
        );

        network_a.shutdown().await.unwrap();
        network_b.shutdown().await.unwrap();
    })
    .await
    .expect("the Space member friendship flow must not hang");
}

/// Test round 1, T33 part 1: friend requests by short code reach an account
/// whose card is past the 2 KB a friend invite holds -- one with several
/// devices, a photo or long relay URLs -- while it is online, and while it
/// is offline behind an always-on mailbox. Its code stands for an invite
/// without the card's inline proof, and a sender takes the full card from
/// the mailbox the invite names, so the request is authored and goes, or
/// waits at the mailbox. Before, the missing proof sent a sender to the
/// device for the account's governance, which fails while it is offline,
/// and the request itself then insisted on the proof: it always failed.
#[tokio::test]
async fn friend_requests_by_code_reach_an_account_whose_card_is_past_two_kilobytes() {
    tokio::time::timeout(Duration::from_secs(240), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = start_mailbox(mailbox_directory.path()).await;
        let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
        let padded = padded_route(&mailbox);
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let directory_c = tempfile::tempdir().unwrap();
        let (app_a, account_a) = import_account(directory_a.path(), ACCOUNT_A_MNEMONIC);
        let (app_b, account_b) = import_account(directory_b.path(), ACCOUNT_B_MNEMONIC);
        let (app_c, account_c) = import_account(directory_c.path(), ACCOUNT_C_MNEMONIC);
        let registry: Arc<dyn ShortCodeRegistry> = Arc::new(MemoryShortCodeRegistry::default());
        app_a.short_codes().use_registry(Arc::clone(&registry));
        app_b.short_codes().use_registry(Arc::clone(&registry));
        app_c.short_codes().use_registry(registry);
        let mut network_a = start_network(&app_a, &route, prompt_config()).await;
        let mut network_b = start_network(&app_b, &padded, prompt_config()).await;
        let mut network_c = start_network(&app_c, &route, prompt_config()).await;
        let code = network_b
            .friend_short_code(current_time_ms())
            .await
            .unwrap();
        let card_b = app_b
            .prepared_local_hub_card(current_time_ms())
            .unwrap()
            .unwrap();
        let card_bytes = encode_canonical_body(card_b.card()).unwrap().len();
        assert!(
            card_bytes > QR_HUB_CARD_PAYLOAD_BYTES,
            "B's card must be past the invite limit, not {card_bytes} bytes"
        );
        assert!(card_b.card().unsigned.inline_manifest_proof.is_some());

        // The recipient is online.
        let resolved = network_c
            .resolve_short_code(&code.display(), current_time_ms())
            .await
            .unwrap();
        let ResolvedShortCode::FriendInvite { invite, .. } = resolved else {
            panic!("a friend code stands for a friend invite");
        };
        assert!(invite.card().unsigned.inline_manifest_proof.is_none());
        let requested_c = network_c
            .request_friend_invite(invite, display_name("Account C"), None, current_time_ms())
            .await
            .unwrap();
        assert_eq!(requested_c.delivery.path, FriendDeliveryPath::DirectReceipt);
        let pending_c =
            wait_for_contact(&app_b, account_b, account_c, AccountContactState::Pending).await;
        assert_eq!(pending_c.request_id, Some(requested_c.delivery.request_id));

        // The recipient is offline behind the always-on mailbox.
        network_b.shutdown().await.unwrap();
        let resolved = network_a
            .resolve_short_code(&code.display(), current_time_ms())
            .await
            .unwrap();
        let ResolvedShortCode::FriendInvite { invite, .. } = resolved else {
            panic!("a friend code stands for a friend invite");
        };
        let requested = network_a
            .request_friend_invite(invite, display_name("Account A"), None, current_time_ms())
            .await
            .unwrap();
        assert_eq!(
            requested.delivery.path,
            FriendDeliveryPath::MailboxSubmitted
        );
        assert!(
            app_a
                .store()
                .peer_governance()
                .snapshot(account_a, account_b)
                .unwrap()
                .is_some(),
            "the sender holds B's governance from the card the mailbox kept"
        );

        let network_b = start_network(&app_b, &padded, prompt_config()).await;
        let pending =
            wait_for_contact(&app_b, account_b, account_a, AccountContactState::Pending).await;
        assert_eq!(pending.request_id, Some(requested.delivery.request_id));

        network_a.shutdown().await.unwrap();
        network_b.shutdown().await.unwrap();
        network_c.shutdown().await.unwrap();
        mailbox.shutdown().await.unwrap();
    })
    .await
    .expect("the large-card friendship flow must not hang");
}

/// Test round 1, T33 part 3: a returning recipient is retried at once. A
/// queues a request to B while B is offline and no mailbox answers, and its
/// backoff then holds the next try two minutes and more away. B comes back
/// and sends A its own request directly, crossing A's; that shows A that B
/// is reachable, so A's request goes at once instead of after the backoff.
/// Both then show the one pending request the crossing leaves, and the side
/// that received it accepts.
#[tokio::test]
async fn a_crossing_request_wakes_the_pending_one_at_once() {
    tokio::time::timeout(Duration::from_secs(300), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = start_mailbox(mailbox_directory.path()).await;
        let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let (app_a, account_a) = import_account(directory_a.path(), ACCOUNT_A_MNEMONIC);
        let (app_b, account_b) = import_account(directory_b.path(), ACCOUNT_B_MNEMONIC);
        let mut network_a = start_network(&app_a, &route, patient_config()).await;
        let mut network_b = start_network(&app_b, &route, patient_config()).await;
        let invite_a = network_a
            .prepare_friend_invite(current_time_ms())
            .await
            .unwrap()
            .friend_invite;
        let invite_b = network_b
            .prepare_friend_invite(current_time_ms())
            .await
            .unwrap()
            .friend_invite;
        network_b.shutdown().await.unwrap();
        mailbox.shutdown().await.unwrap();

        let requested_a = network_a
            .request_friend_invite(invite_b, display_name("Account A"), None, current_time_ms())
            .await
            .unwrap();
        assert_eq!(requested_a.delivery.path, FriendDeliveryPath::Deferred);
        let delivery_a = requested_a.delivery.delivery_id;
        let backoff_until = wait_for_backoff(&app_a, delivery_a).await;

        let mut network_b = start_network(&app_b, &route, patient_config()).await;
        let requested_b = network_b
            .request_friend_invite(invite_a, display_name("Account B"), None, current_time_ms())
            .await
            .unwrap();
        assert_eq!(requested_b.delivery.path, FriendDeliveryPath::DirectReceipt);
        wait_for_delivered(&app_a, delivery_a).await;
        assert!(
            current_time_ms() < backoff_until,
            "the request must go when its recipient shows up, not after its backoff"
        );

        let contact_a =
            wait_for_contact(&app_a, account_a, account_b, AccountContactState::Pending).await;
        let contact_b =
            wait_for_contact(&app_b, account_b, account_a, AccountContactState::Pending).await;
        assert_eq!(contact_a.request_id, contact_b.request_id);
        let request_id = contact_a.request_id.unwrap();
        assert!(
            contact_a.can_accept != contact_b.can_accept,
            "exactly one side receives the request the crossing leaves"
        );
        if contact_a.can_accept {
            network_a
                .accept_friend(request_id, current_time_ms())
                .await
                .unwrap();
        } else {
            network_b
                .accept_friend(request_id, current_time_ms())
                .await
                .unwrap();
        }
        wait_for_contact(&app_a, account_a, account_b, AccountContactState::Accepted).await;
        wait_for_contact(&app_b, account_b, account_a, AccountContactState::Accepted).await;

        network_a.shutdown().await.unwrap();
        network_b.shutdown().await.unwrap();
    })
    .await
    .expect("the crossing friendship flow must not hang");
}

/// Test round 1, T33: a request to an account that blocked the sender goes
/// out as any other -- the sender learns of no block -- and reaches it
/// through the always-on mailbox while it is offline, but the block stands:
/// the recipient shows the sender blocked, never pending.
#[tokio::test]
async fn a_request_to_an_account_that_blocked_the_sender_stays_blocked() {
    tokio::time::timeout(Duration::from_secs(180), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = start_mailbox(mailbox_directory.path()).await;
        let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let (app_a, account_a) = import_account(directory_a.path(), ACCOUNT_A_MNEMONIC);
        let (app_b, account_b) = import_account(directory_b.path(), ACCOUNT_B_MNEMONIC);
        let mut network_a = start_network(&app_a, &route, prompt_config()).await;
        let mut network_b = start_network(&app_b, &route, prompt_config()).await;
        let device_b = unlock_device(&app_b, account_b).await;
        app_b
            .friend_private_decisions()
            .block(&device_b, account_a, current_time_ms())
            .unwrap();
        wait_for_contact(&app_b, account_b, account_a, AccountContactState::Blocked).await;
        let invite_b = network_b
            .prepare_friend_invite(current_time_ms())
            .await
            .unwrap()
            .friend_invite;
        network_b.shutdown().await.unwrap();

        let requested = network_a
            .request_friend_invite(invite_b, display_name("Account A"), None, current_time_ms())
            .await
            .unwrap();
        assert_eq!(
            requested.delivery.path,
            FriendDeliveryPath::MailboxSubmitted
        );
        let network_b = start_network(&app_b, &route, prompt_config()).await;
        tokio::time::timeout(CONTACT_WAIT, async {
            loop {
                let observed = app_b
                    .store()
                    .local_diagnostics()
                    .recent_for_protocol(
                        account_b,
                        hub_app::LocalDiagnosticProtocol::FriendRequest,
                        1,
                    )
                    .unwrap();
                if observed.iter().any(|record| {
                    record.observation.direction == hub_app::LocalDiagnosticDirection::Inbound
                        && record.observation.outcome
                            == hub_app::LocalDiagnosticOutcome::RateLimited
                        && record.observation.byte_count > 0
                }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the blocked sender's actual mailbox request must reach refusal admission");
        assert!(
            app_b
                .store()
                .inbox()
                .lookup_receipt(requested.delivery.packet_id)
                .unwrap()
                .is_none(),
            "refused requests leave no permanent replay receipt"
        );
        let contacts = app_b
            .project_account(account_b, current_time_ms())
            .unwrap()
            .contacts;
        let shown = contacts
            .iter()
            .find(|contact| contact.account_id == account_a)
            .unwrap();
        assert_eq!(shown.state, AccountContactState::Blocked);
        assert!(!shown.can_accept);
        let sender_side =
            wait_for_contact(&app_a, account_a, account_b, AccountContactState::Pending).await;
        assert!(!sender_side.can_accept);

        network_a.shutdown().await.unwrap();
        network_b.shutdown().await.unwrap();
        mailbox.shutdown().await.unwrap();
    })
    .await
    .expect("the blocked friendship flow must not hang");
}

/// An always-on mailbox, as the operator runs one, keeping its state in
/// `directory`.
/// Swarm spam run 3: a burst of DMs to a friend that went offline reached
/// its mailbox one at a time -- a direct dial, a manifest refresh dial, then
/// the mailbox, and the next sweep dialed again what the mailbox already
/// held -- so 0 to 4 of 80 got there while the friend was away, and nothing
/// once the sender went offline too. Now the first failed dial marks the
/// friend unreachable, the rest go to its mailbox in batches without a dial,
/// and the friend, back while the sender is gone, finds every one there,
/// each once.
#[tokio::test]
async fn a_burst_to_an_offline_friend_reaches_its_mailbox_while_the_sender_is_gone() {
    const BURST: usize = 24;
    // One unreachable dial (about 30 s to a closed local endpoint) and then
    // the mailbox batches; one dial per delivery took far longer.
    const MAILBOX_WAIT: Duration = Duration::from_secs(120);

    tokio::time::timeout(Duration::from_secs(300), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = start_mailbox(mailbox_directory.path()).await;
        let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let (app_a, account_a) = import_account(directory_a.path(), ACCOUNT_A_MNEMONIC);
        let (app_b, account_b) = import_account(directory_b.path(), ACCOUNT_B_MNEMONIC);
        // The sender runs the production retry settings: a five-second sweep
        // and the default per-delivery backoff.
        let mut network_a =
            start_network(&app_a, &route, AccountNetworkRuntimeConfig::default()).await;
        let mut network_b = start_network(&app_b, &route, prompt_config()).await;

        let invite_b = network_b
            .prepare_friend_invite(current_time_ms())
            .await
            .unwrap()
            .friend_invite;
        let requested = network_a
            .request_friend_invite(invite_b, display_name("Account A"), None, current_time_ms())
            .await
            .unwrap();
        wait_for_contact(&app_b, account_b, account_a, AccountContactState::Pending).await;
        network_b
            .accept_friend(requested.delivery.request_id, current_time_ms())
            .await
            .unwrap();
        wait_for_contact(&app_a, account_a, account_b, AccountContactState::Accepted).await;
        network_a.refresh_after_mutation().await.unwrap();
        assert_eq!(network_a.route_report().unwrap().delivery_routes, 1);

        network_b.shutdown().await.unwrap();
        let device_a = unlock_device(&app_a, account_a).await;
        let content_type = ContentType::new("text/plain; charset=utf-8".to_owned()).unwrap();
        let sent_at = std::time::Instant::now();
        let mut deliveries = Vec::with_capacity(BURST);
        for index in 0..BURST {
            let payload = format!("burst {index} to an offline friend");
            let queued = hub_app::enqueue_friend_packet_for_retry(
                &app_a,
                &device_a,
                account_a,
                account_b,
                content_type.clone(),
                payload.as_bytes(),
                current_time_ms(),
            )
            .unwrap();
            deliveries.push((queued.delivery_id, queued.packet_id));
        }

        let mut mailboxed = 0;
        let reached = tokio::time::timeout(MAILBOX_WAIT, async {
            loop {
                mailboxed = deliveries
                    .iter()
                    .filter(|(delivery_id, _)| {
                        app_a
                            .store()
                            .outbox()
                            .get(*delivery_id)
                            .unwrap()
                            .is_some_and(|delivery| delivery.mailbox_copy.is_some())
                    })
                    .count();
                if mailboxed == BURST {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        eprintln!(
            "burst_to_offline_friend mailboxed={mailboxed} of {BURST} elapsed_ms={}",
            sent_at.elapsed().as_millis()
        );
        assert!(
            reached.is_ok(),
            "every DM of the burst must reach the mailbox within {MAILBOX_WAIT:?}"
        );

        // The sender goes offline before the friend comes back.
        network_a.shutdown().await.unwrap();
        let network_b = start_network(&app_b, &route, prompt_config()).await;
        tokio::time::timeout(CONTACT_WAIT, async {
            loop {
                let received = deliveries
                    .iter()
                    .filter(|(_, packet_id)| {
                        app_b
                            .store()
                            .inbox()
                            .lookup_receipt(*packet_id)
                            .unwrap()
                            .is_some()
                    })
                    .count();
                if received == BURST {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("the friend must find every DM of the burst in its mailbox");

        // Each DM arrived once.
        let incoming = app_b
            .activity()
            .recent(account_b, 50)
            .unwrap()
            .into_iter()
            .filter(|item| item.direction == ActivityDirection::RECEIVED)
            .map(|item| item.delivery_id)
            .collect::<Vec<_>>();
        let mut expected = deliveries
            .iter()
            .map(|(delivery_id, _)| *delivery_id)
            .collect::<Vec<_>>();
        expected.sort_unstable();
        let mut unique = incoming.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), incoming.len(), "a DM arrived twice");
        let burst_incoming = unique
            .into_iter()
            .filter(|delivery_id| expected.binary_search(delivery_id).is_ok())
            .collect::<Vec<_>>();
        assert_eq!(burst_incoming, expected);

        network_b.shutdown().await.unwrap();
        mailbox.shutdown().await.unwrap();
    })
    .await
    .expect("the burst to an offline friend must not hang");
}

/// Owner 2026-10-13 (the mailbox's budget): an inbox whose owner stayed away
/// past the mailbox's inactivity loses its record once it holds nothing. The
/// returning client's network start publishes its route and registers the
/// inbox again, by itself; a friend request sent while it is away once more
/// then reaches it through the mailbox.
#[tokio::test]
async fn an_expired_inbox_registers_again_when_its_owner_returns() {
    const PAST_INACTIVITY_MS: u64 = 31 * 86_400_000;
    tokio::time::timeout(Duration::from_secs(240), async {
        let mailbox_directory = tempfile::tempdir().unwrap();
        let mailbox = start_mailbox(mailbox_directory.path()).await;
        let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let (app_a, account_a) = import_account(directory_a.path(), ACCOUNT_A_MNEMONIC);
        let (app_b, account_b) = import_account(directory_b.path(), ACCOUNT_B_MNEMONIC);
        let mut network_b = start_network(&app_b, &route, prompt_config()).await;
        let invite_b = network_b
            .prepare_friend_invite(current_time_ms())
            .await
            .unwrap()
            .friend_invite;
        network_b.shutdown().await.unwrap();
        assert_eq!(mailbox.store().health_snapshot().unwrap().resolver_count, 1);

        // B stays away past the inactivity: the sweep removes its record.
        while !mailbox
            .store()
            .expire_idle_resolvers(current_time_ms() + PAST_INACTIVITY_MS)
            .unwrap()
        {}
        let expired = mailbox.store().health_snapshot().unwrap();
        assert_eq!(expired.resolver_count, 0);
        assert_eq!(expired.budget.expired_inboxes, 1);

        // B comes back: its network start registers the inbox again.
        let network_b = start_network(&app_b, &route, prompt_config()).await;
        tokio::time::timeout(CONTACT_WAIT, async {
            while mailbox.store().health_snapshot().unwrap().resolver_count == 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the returning client publishes its route at network start");
        network_b.shutdown().await.unwrap();

        // A friend request sent while B is away again reaches it.
        let mut network_a = start_network(&app_a, &route, prompt_config()).await;
        let requested = network_a
            .request_friend_invite(invite_b, display_name("Account A"), None, current_time_ms())
            .await
            .unwrap();
        assert_eq!(
            requested.delivery.path,
            FriendDeliveryPath::MailboxSubmitted
        );
        network_a.shutdown().await.unwrap();
        let network_b = start_network(&app_b, &route, prompt_config()).await;
        let pending =
            wait_for_contact(&app_b, account_b, account_a, AccountContactState::Pending).await;
        assert_eq!(pending.request_id, Some(requested.delivery.request_id));

        network_b.shutdown().await.unwrap();
        mailbox.shutdown().await.unwrap();
    })
    .await
    .expect("the returning inbox flow must not hang");
}

async fn start_mailbox(directory: &std::path::Path) -> MailboxService {
    MailboxService::start(
        MailboxServiceConfig::load_or_create(Some(directory), EndpointMode::LocalOnly).unwrap(),
    )
    .await
    .unwrap()
}

/// The mailbox's route with three long relay URLs no relay answers -- local
/// endpoints dial the mailbox's own address alone -- which take a HubCard
/// naming it past the 2 KB a friend invite holds with the card's inline
/// proof, but leave it within them without the proof and the route.
fn padded_route(mailbox: &MailboxService) -> DefaultMailboxRoute {
    let mut address = mailbox.endpoint_addr();
    for index in 0..3 {
        let url = format!("https://relay{index}.example.invalid/{}", "a".repeat(370));
        address = address.with_relay_url(url.parse().unwrap());
    }
    DefaultMailboxRoute::from_endpoint_addr(address).unwrap()
}

/// A new app in `directory` holding the account `mnemonic` restores.
fn import_account(directory: &std::path::Path, mnemonic: &str) -> (Arc<HubApp>, AccountId) {
    let app = Arc::new(HubApp::open(Some(directory)).unwrap());
    let account_id = app
        .create_seeded_account_fixture(mnemonic, InitialVaultProtector::WindowsUser)
        .unwrap()
        .account_id();
    (app, account_id)
}

/// The app in `directory` opened again, as after a restart.
fn reopen(directory: &std::path::Path, account_id: AccountId) -> Arc<HubApp> {
    let app = Arc::new(HubApp::open(Some(directory)).unwrap());
    assert_eq!(
        app.activate_local_account().unwrap().unwrap().account_id(),
        account_id
    );
    app
}

async fn start_network(
    app: &Arc<HubApp>,
    route: &DefaultMailboxRoute,
    config: AccountNetworkRuntimeConfig,
) -> AccountNetworkSupervisor {
    AccountNetworkSupervisor::start_with_config(
        Arc::clone(app),
        EndpointMode::LocalOnly,
        route.clone(),
        config,
    )
    .await
    .unwrap()
}

/// Retries a failed delivery within 25 ms and polls the mailbox as often.
fn prompt_config() -> AccountNetworkRuntimeConfig {
    AccountNetworkRuntimeConfig {
        delivery_retry: DeliveryRetryRuntimeConfig::new(
            Duration::from_millis(25),
            10,
            RetryPolicy::new(1, 25).unwrap(),
        )
        .unwrap(),
        mailbox_poll: MailboxPollRuntimeConfig::new(Duration::from_millis(25), 8).unwrap(),
        ..AccountNetworkRuntimeConfig::default()
    }
}

/// Retries a failed delivery no sooner than 96 seconds on, sweeping hourly:
/// a delivery that goes sooner went because something woke it.
fn patient_config() -> AccountNetworkRuntimeConfig {
    AccountNetworkRuntimeConfig {
        delivery_retry: DeliveryRetryRuntimeConfig::new(
            Duration::from_secs(3_600),
            10,
            RetryPolicy::new(120_000, 300_000).unwrap(),
        )
        .unwrap(),
        ..AccountNetworkRuntimeConfig::default()
    }
}

fn display_name(name: &str) -> FriendDisplayName {
    FriendDisplayName::new(name.to_owned()).unwrap()
}

async fn unlock_device(app: &HubApp, account_id: AccountId) -> DeviceKeyBundle {
    let (device, endpoint_secret) = app
        .store()
        .vault()
        .unlock_device_platform_user(VaultKey::new(account_id, VaultRecordKind::Device))
        .await
        .unwrap()
        .into_parts();
    drop(endpoint_secret);
    device
}

/// `account_id`'s contact with `peer` in `app`, once it is in `state`.
async fn wait_for_contact(
    app: &HubApp,
    account_id: AccountId,
    peer: AccountId,
    state: AccountContactState,
) -> AccountContact {
    tokio::time::timeout(CONTACT_WAIT, async {
        loop {
            let contact = app
                .project_account(account_id, current_time_ms())
                .unwrap()
                .contacts
                .into_iter()
                .find(|contact| contact.account_id == peer && contact.state == state);
            if let Some(contact) = contact {
                return contact;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the contact never became {state:?}"))
}

/// Waits until `delivery_id` in `app`'s outbox is delivered.
async fn wait_for_delivered(app: &HubApp, delivery_id: DeliveryId) {
    tokio::time::timeout(CONTACT_WAIT, async {
        loop {
            let status = app.store().outbox().status(delivery_id).unwrap().unwrap();
            if status.state == OutboxState::Delivered {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the delivery must be delivered");
}

/// Waits until a failed retry of `delivery_id` put its next try a minute and
/// more away, as [`patient_config`] does; returns when that try is due.
async fn wait_for_backoff(app: &HubApp, delivery_id: DeliveryId) -> u64 {
    tokio::time::timeout(CONTACT_WAIT, async {
        loop {
            let status = app.store().outbox().status(delivery_id).unwrap().unwrap();
            assert_eq!(status.state, OutboxState::Pending);
            if status.next_retry_at_ms > current_time_ms() + 60_000 {
                return status.next_retry_at_ms;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("a failed retry must back off")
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
