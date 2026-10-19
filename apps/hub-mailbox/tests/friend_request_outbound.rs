#[path = "../../../crates/hub-app/tests/support/seeded_fresh_account.rs"]
mod seeded_fresh_account;
use seeded_fresh_account::SeededFreshAccountFixture;

use std::time::{SystemTime, UNIX_EPOCH};

use hub_app::{
    DefaultMailboxRoute, FriendDeliveryPath, HubApp, InitialVaultProtector, resolve_friend_code,
    send_friend_request,
};
use hub_core::friend::FriendDisplayName;
use hub_crypto::VaultPassword;
use hub_mailbox::{
    AdaptiveProofOfWorkPolicy, MailboxAbusePolicy, MailboxService, MailboxServiceConfig,
};
use hub_net::EndpointMode;

const ACCOUNT_A_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const ACCOUNT_B_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

#[tokio::test]
async fn offline_friend_request_stays_in_outbox_after_mailbox_ack() {
    offline_friend_request_through(MailboxAbusePolicy::default()).await;
}

/// Backlog item 7h: a mailbox that asks work of every first contact answers
/// the friend request's first submission with the work it owes; the client
/// solves it and submits again, and the request is taken as before.
#[tokio::test]
async fn a_first_contact_friend_request_solves_the_work_its_mailbox_asks() {
    offline_friend_request_through(
        MailboxAbusePolicy::new(
            60_000,
            120,
            120,
            240,
            120,
            AdaptiveProofOfWorkPolicy::enabled(1, 2, 3).unwrap(),
        )
        .unwrap(),
    )
    .await;
}

async fn offline_friend_request_through(policy: MailboxAbusePolicy) {
    let mailbox_directory = tempfile::tempdir().unwrap();
    let mailbox = MailboxService::start(
        MailboxServiceConfig::load_or_create(
            Some(mailbox_directory.path()),
            EndpointMode::LocalOnly,
        )
        .unwrap()
        .with_abuse_policy(policy),
    )
    .await
    .unwrap();
    let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
    let directory_a = tempfile::tempdir().unwrap();
    let directory_b = tempfile::tempdir().unwrap();
    let app_a = HubApp::open(Some(directory_a.path())).unwrap();
    let app_b = HubApp::open(Some(directory_b.path())).unwrap();
    let password_a = VaultPassword::new("friend-request-a");
    let password_b = VaultPassword::new("friend-request-b");
    let account_a = app_a
        .create_seeded_account_fixture(
            ACCOUNT_A_MNEMONIC,
            InitialVaultProtector::Password(&password_a),
        )
        .unwrap()
        .account_id();
    let account_b = app_b
        .create_seeded_account_fixture(
            ACCOUNT_B_MNEMONIC,
            InitialVaultProtector::Password(&password_b),
        )
        .unwrap()
        .account_id();
    let node_a = app_a
        .unlock_local_device_password(&password_a, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let node_b = app_b
        .unlock_local_device_password(&password_b, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let now_ms = current_time_ms();
    let card_a = node_a
        .prepare_local_hub_card(&app_a, &route, now_ms)
        .unwrap();
    node_a
        .publish_local_hub_card(&app_a, &route, &card_a, now_ms)
        .await
        .unwrap();
    let card_b = node_b
        .prepare_local_hub_card(&app_b, &route, now_ms)
        .unwrap();
    node_b
        .publish_local_hub_card(&app_b, &route, &card_b, now_ms)
        .await
        .unwrap();
    let peer = resolve_friend_code(&app_a, &node_a, &route, card_b.friend_code())
        .await
        .unwrap();
    node_b.shutdown().await;

    let delivery = send_friend_request(
        &app_a,
        &node_a,
        peer.imported().card(),
        FriendDisplayName::new("Account A".to_owned()).unwrap(),
        None,
        now_ms + 1,
    )
    .await
    .unwrap();
    assert_eq!(delivery.peer_account, account_b);
    assert_eq!(delivery.path, FriendDeliveryPath::MailboxSubmitted);
    let stored = app_a
        .store()
        .outbox()
        .get(delivery.delivery_id)
        .unwrap()
        .unwrap();
    assert!(stored.mailbox_copy.is_some());
    assert_eq!(stored.envelope.from_account, account_a);
    assert_eq!(stored.envelope.to_account, account_b);
    assert_eq!(
        app_a
            .store()
            .outbox()
            .pending_due_for_route(u64::MAX, account_a, account_b, 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(mailbox.store().health_snapshot().unwrap().queue_count, 1);

    node_a.shutdown().await;
    mailbox.shutdown().await.unwrap();
}

fn current_time_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}
