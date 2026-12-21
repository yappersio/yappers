#![cfg(windows)]
//! Headless command reads preserve current signed discovery and explicit service pin policy.
#[path = "support/data_folder.rs"]
mod data_folder;
#[path = "../../../crates/hub-app/src/service_test_support.rs"]
mod service;
use hub_app::mailbox::configuration::catalog::MailboxCatalogSource;
use service::CurrentService;
use std::{path::Path, process::Command};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn show_reuses_current_signed_discovery_without_network_or_a_new_mailbox_secret() {
    let service = CurrentService::new(None).await;
    let (directory, app, node) = service.account_in(data_folder::sealed()).await;
    let account = node.identity().account_id();
    let invite = app
        .current_friend_invite(node.shared_signing_device().as_ref(), "")
        .unwrap()
        .encode();
    let image = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    let catalog = app.mailbox_catalog().unwrap();
    let sources = catalog
        .source_entries()
        .iter()
        .map(|(pin, entry)| MailboxCatalogSource {
            store_id: pin.store_id(),
            service_key: pin.service_key(),
            catalog_entry: entry.clone(),
        })
        .collect::<Vec<_>>();
    let config = directory.path().join("catalog.json");
    std::fs::write(&config, serde_json::to_vec(&sources).unwrap()).unwrap();
    node.shutdown().await;
    service.shutdown().await;
    drop(catalog);
    drop(app);
    let shown = command(directory.path(), &config)
        .args(["--json", "hub-key", "show"])
        .output()
        .unwrap();
    assert!(
        shown.status.success(),
        "{}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let shown: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert!(shown["friend_invite"] == invite);
    assert_eq!(shown["published_now"], false);
    assert_eq!(shown["transport"], "mailbox");
    let reopened = hub_app::HubApp::open(Some(directory.path())).unwrap();
    let retained = reopened
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    assert!(
        hub_core::codec::encode_canonical_body(&retained).unwrap()
            == hub_core::codec::encode_canonical_body(&image).unwrap()
    );
    drop(reopened);
    std::fs::write(&config, b"[]").unwrap();
    let unpinned = command(directory.path(), &config)
        .args(["--json", "hub-key", "show"])
        .output()
        .unwrap();
    assert!(
        unpinned.status.success(),
        "{}",
        String::from_utf8_lossy(&unpinned.stderr)
    );
    let direct: serde_json::Value = serde_json::from_slice(&unpinned.stdout).unwrap();
    assert_eq!(direct["published_now"], false);
    assert_eq!(direct["transport"], "direct");
    let code =
        hub_core::friend_invite::FriendInvite::parse(direct["friend_invite"].as_str().unwrap())
            .unwrap();
    let discovery = code.discovery().unwrap();
    assert_eq!(discovery.account_id, account);
    assert!(
        discovery.ext.mailbox.is_none(),
        "unconfigured mailbox capabilities must not be advertised"
    );
    let card: hub_core::hub_card::HubCard =
        hub_core::codec::decode_canonical_body(discovery.ext.direct_card.unwrap().as_slice())
            .unwrap();
    hub_crypto::verify_hub_card_signature(&card).unwrap();
    assert_eq!(card.unsigned.account_id, account);
    let reopened = hub_app::HubApp::open(Some(directory.path())).unwrap();
    let retained = reopened
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    assert_eq!(
        hub_core::codec::encode_canonical_body(&retained).unwrap(),
        hub_core::codec::encode_canonical_body(&image).unwrap()
    );
}

#[test]
fn malformed_catalog_fails_before_unlock_or_network() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("catalog.json");
    std::fs::write(&config, br#"{"endpoint_id":"untrusted"}"#).unwrap();
    let output = command(directory.path(), &config)
        .args(["--json", "hub-key", "publish", "--local-only"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("catalog configuration is invalid"));
    assert!(output.stdout.is_empty());
}

#[tokio::test]
async fn show_uses_the_cached_signed_live_card_before_any_mailbox_allocation() {
    let (directory, app, node, root) = service::fresh_account_in(data_folder::sealed()).await;
    let account = node.identity().account_id();
    let card = node
        .prepare_local_hub_card(&app, hub_core::time::unix_now_ms_saturating())
        .unwrap();
    assert!(
        app.store()
            .mailbox()
            .current_sync_state(account)
            .unwrap()
            .is_none()
    );
    node.shutdown().await;
    drop(root);
    drop(app);
    let config = directory.path().join("empty-catalog.json");
    std::fs::write(&config, b"[]").unwrap();
    let output = command(directory.path(), &config)
        .args(["--json", "hub-key", "show"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["transport"], "direct");
    assert_eq!(output["published_now"], false);
    let invite =
        hub_core::friend_invite::FriendInvite::parse(output["friend_invite"].as_str().unwrap())
            .unwrap();
    let discovery = invite.discovery().unwrap();
    assert!(discovery.ext.mailbox.is_none());
    let retained: hub_core::hub_card::HubCard =
        hub_core::codec::decode_canonical_body(discovery.ext.direct_card.unwrap().as_slice())
            .unwrap();
    assert_eq!(&retained, card.card());
    hub_crypto::verify_hub_card_signature(&retained).unwrap();
    let reopened = hub_app::HubApp::open(Some(directory.path())).unwrap();
    assert!(
        reopened
            .store()
            .mailbox()
            .current_sync_state(account)
            .unwrap()
            .is_none()
    );
}

fn command(directory: &Path, catalog: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dev-cli"));
    command
        .env("HUB_DATA_DIR", directory)
        .env("HUB_MAILBOX_CATALOG", catalog);
    command
}
