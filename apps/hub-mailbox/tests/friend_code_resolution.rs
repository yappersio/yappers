#[path = "../../../crates/hub-app/tests/support/seeded_fresh_account.rs"]
mod seeded_fresh_account;
use seeded_fresh_account::SeededFreshAccountFixture;

use std::time::{SystemTime, UNIX_EPOCH};

use hub_app::{
    DefaultMailboxRoute, FriendCodeResolutionError, HubApp, InitialVaultProtector,
    resolve_friend_code,
};
use hub_core::{friend_code::FriendCode, wire::FriendSubmissionSecret};
use hub_crypto::VaultPassword;
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::EndpointMode;

const ACCOUNT_A_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const ACCOUNT_B_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

#[tokio::test]
async fn resolver_code_is_capability_checked_then_imported_durably() {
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
    let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
    let directory_a = tempfile::tempdir().unwrap();
    let directory_b = tempfile::tempdir().unwrap();
    let app_a = HubApp::open(Some(directory_a.path())).unwrap();
    let app_b = HubApp::open(Some(directory_b.path())).unwrap();
    let password_a = VaultPassword::new("friend-code-a");
    let password_b = VaultPassword::new("friend-code-b");
    app_a
        .create_seeded_account_fixture(
            ACCOUNT_A_MNEMONIC,
            InitialVaultProtector::Password(&password_a),
        )
        .unwrap();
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
    let card_b = node_b
        .prepare_local_hub_card(&app_b, &route, now_ms)
        .unwrap();
    node_b
        .publish_local_hub_card(&app_b, &route, &card_b, now_ms)
        .await
        .unwrap();
    let self_code = resolve_friend_code(&app_b, &node_b, &route, card_b.friend_code())
        .await
        .unwrap_err();
    assert!(matches!(self_code, FriendCodeResolutionError::SelfCode));

    let missing = resolve_friend_code(
        &app_a,
        &node_a,
        &route,
        FriendCode::new(FriendSubmissionSecret::from_bytes([99; 16])),
    )
    .await
    .unwrap_err();
    assert!(matches!(missing, FriendCodeResolutionError::NotFound));

    let resolved = resolve_friend_code(&app_a, &node_a, &route, card_b.friend_code())
        .await
        .unwrap();
    assert_eq!(resolved.imported().account_id(), account_b);
    assert_eq!(resolved.imported().card(), card_b.card());
    assert_eq!(
        app_a
            .store()
            .hub_cards()
            .current(account_b)
            .unwrap()
            .unwrap()
            .rotation_epoch(),
        1
    );

    node_a.shutdown().await;
    node_b.shutdown().await;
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
