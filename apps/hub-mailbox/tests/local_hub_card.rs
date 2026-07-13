use std::time::{SystemTime, UNIX_EPOCH};

use hub_app::{HubApp, InitialVaultProtector};
use hub_core::{
    ids::MailboxRequestId,
    mailbox::MailboxResolveRequest,
    wire::{MailboxOutcome, WireVersion},
};
use hub_crypto::VaultPassword;
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::{EndpointMode, MailboxClient};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[tokio::test]
async fn local_account_publishes_and_reuses_resolvable_hub_card() {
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
    let account_directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(account_directory.path())).unwrap();
    let password = VaultPassword::new("published-hub-card-test");
    app.import_account(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let route = hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
    let now_ms = current_time_ms();
    let prepared = node.prepare_local_hub_card(&app, &route, now_ms).unwrap();
    let published = node
        .publish_local_hub_card(&app, &route, &prepared, now_ms)
        .await
        .unwrap();
    assert_eq!(published.prepared().card(), prepared.card());

    let retry = node
        .prepare_local_hub_card(&app, &route, now_ms + 1)
        .unwrap();
    assert_eq!(retry.card(), prepared.card());
    node.publish_local_hub_card(&app, &route, &retry, now_ms + 1)
        .await
        .unwrap();

    let resolved = MailboxClient::new()
        .resolve(
            node.endpoint(),
            route.destination(),
            MailboxRequestId::from_bytes([61; 16]),
            &MailboxResolveRequest {
                version: WireVersion::new(),
                friend_submission_secret: prepared.friend_code().secret(),
            },
        )
        .await
        .unwrap();
    assert_eq!(resolved.response.outcome, MailboxOutcome::FOUND);
    assert_eq!(resolved.card.as_deref(), Some(prepared.card()));

    node.shutdown().await;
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
