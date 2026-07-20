#![cfg(windows)]

use std::{
    io::Write,
    process::{Command, Stdio},
};

use hub_app::HubApp;
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::EndpointMode;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const RESOLVER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publish_then_show_reuses_cli_friend_code() {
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
    import_account(account_directory.path(), MNEMONIC);
    let address = mailbox.endpoint_addr();
    let config_path = account_directory.path().join("mailbox-client.json");
    std::fs::write(
        &config_path,
        serde_json::to_vec(&serde_json::json!({
            "endpoint_id": data_encoding::HEXLOWER.encode(address.id.as_bytes()),
            "direct_addresses": address.ip_addrs().map(|value| value.to_string()).collect::<Vec<_>>(),
            "relay_urls": address.relay_urls().map(|value| value.to_string()).collect::<Vec<_>>(),
        }))
        .unwrap(),
    )
    .unwrap();

    let published = command(account_directory.path())
        .args(["--json", "hub-key", "publish", "--mailbox-config"])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&published);
    let published: serde_json::Value = serde_json::from_slice(&published.stdout).unwrap();
    assert_eq!(published["published_now"], true);
    assert_eq!(published["rotation_epoch"], 1);
    let friend_code = published["friend_code"].as_str().unwrap();
    assert!(friend_code.starts_with("hub1-"));
    let published_account = published["account_id"].as_str().unwrap();

    let resolver_directory = tempfile::tempdir().unwrap();
    import_account(resolver_directory.path(), RESOLVER_MNEMONIC);
    let resolved = command(resolver_directory.path())
        .args([
            "--json",
            "friend",
            "resolve",
            friend_code,
            "--mailbox-config",
        ])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&resolved);
    let resolved_stdout = String::from_utf8(resolved.stdout.clone()).unwrap();
    assert!(!resolved_stdout.contains(friend_code));
    let resolved: serde_json::Value = serde_json::from_slice(&resolved.stdout).unwrap();
    assert_eq!(resolved["account_id"], published_account);
    assert_eq!(resolved["import_outcome"], "inserted");

    let requested = command(resolver_directory.path())
        .args([
            "--json",
            "friend",
            "request",
            friend_code,
            "--display-name",
            "Resolver User",
            "--mailbox-config",
        ])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&requested);
    let requested_stdout = String::from_utf8(requested.stdout.clone()).unwrap();
    assert!(!requested_stdout.contains(friend_code));
    let requested: serde_json::Value = serde_json::from_slice(&requested.stdout).unwrap();
    assert_eq!(requested["peer_account_id"], published_account);
    assert_eq!(requested["delivery_path"], "mailbox_submitted");
    assert_eq!(requested["receipt_verified"], false);
    assert_eq!(requested["outbox_pending"], true);

    let recipient_poll = command(account_directory.path())
        .args(["--json", "friend", "poll", "--mailbox-config"])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&recipient_poll);
    let recipient_poll: serde_json::Value = serde_json::from_slice(&recipient_poll.stdout).unwrap();
    assert_eq!(recipient_poll["fetched"], 1);
    assert_eq!(recipient_poll["packets_admitted"], 1);
    assert_eq!(recipient_poll["receipt_returns_acknowledged"], 1);
    assert_eq!(recipient_poll["lease_items_acknowledged"], 1);

    let pending = command(account_directory.path())
        .args(["--json", "friend", "pending"])
        .output()
        .unwrap();
    assert_success(&pending);
    let pending: serde_json::Value = serde_json::from_slice(&pending.stdout).unwrap();
    assert_eq!(pending["pending_count"], 1);
    assert_eq!(pending["requests"].as_array().unwrap().len(), 1);
    let request_id = pending["requests"][0]["request_id"].as_str().unwrap();

    let sender_poll = command(resolver_directory.path())
        .args(["--json", "friend", "poll", "--mailbox-config"])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&sender_poll);
    let sender_poll: serde_json::Value = serde_json::from_slice(&sender_poll.stdout).unwrap();
    assert_eq!(sender_poll["fetched"], 1);
    assert_eq!(sender_poll["receipts_applied"], 1);
    assert_eq!(sender_poll["lease_items_acknowledged"], 1);
    let reopened_sender = HubApp::open(Some(resolver_directory.path())).unwrap();
    assert!(
        reopened_sender
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );
    drop(reopened_sender);

    let accepted = command(account_directory.path())
        .args(["--json", "friend", "accept", request_id, "--mailbox-config"])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&accepted);
    let accepted: serde_json::Value = serde_json::from_slice(&accepted.stdout).unwrap();
    assert_eq!(accepted["request_id"], request_id);
    assert_eq!(accepted["delivery_path"], "mailbox_submitted");
    assert_eq!(accepted["receipt_verified"], false);
    assert_eq!(accepted["outbox_pending"], true);
    assert_single_contact_accepted(account_directory.path());

    let decision_poll = command(resolver_directory.path())
        .args(["--json", "friend", "poll", "--mailbox-config"])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&decision_poll);
    let decision_poll: serde_json::Value = serde_json::from_slice(&decision_poll.stdout).unwrap();
    assert_eq!(decision_poll["fetched"], 1);
    assert_eq!(decision_poll["packets_admitted"], 1);
    assert_eq!(decision_poll["receipt_returns_acknowledged"], 1);
    assert_eq!(decision_poll["lease_items_acknowledged"], 1);
    assert_single_contact_accepted(resolver_directory.path());

    let decision_receipt_poll = command(account_directory.path())
        .args(["--json", "friend", "poll", "--mailbox-config"])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&decision_receipt_poll);
    let decision_receipt_poll: serde_json::Value =
        serde_json::from_slice(&decision_receipt_poll.stdout).unwrap();
    assert_eq!(decision_receipt_poll["fetched"], 1);
    assert_eq!(decision_receipt_poll["receipts_applied"], 1);
    assert_eq!(decision_receipt_poll["lease_items_acknowledged"], 1);
    let reopened_recipient = HubApp::open(Some(account_directory.path())).unwrap();
    assert!(
        reopened_recipient
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );
    drop(reopened_recipient);

    let payload = b"generic cli packet bytes";
    let payload_base64 = data_encoding::BASE64URL_NOPAD.encode(payload);
    let mut packet = command(resolver_directory.path())
        .args([
            "--json",
            "friend",
            "send",
            published_account,
            "--mailbox-config",
        ])
        .arg(&config_path)
        .arg("--local-only")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    packet
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{payload_base64}\n").as_bytes())
        .unwrap();
    let packet = packet.wait_with_output().unwrap();
    assert_success(&packet);
    let packet: serde_json::Value = serde_json::from_slice(&packet.stdout).unwrap();
    assert_eq!(packet["payload_bytes"], payload.len());
    assert_eq!(packet["delivery_path"], "mailbox_submitted");
    assert_eq!(packet["receipt_verified"], false);
    assert_eq!(packet["outbox_pending"], true);

    let outbox = command(resolver_directory.path())
        .args(["--json", "friend", "outbox"])
        .output()
        .unwrap();
    assert_success(&outbox);
    let outbox: serde_json::Value = serde_json::from_slice(&outbox.stdout).unwrap();
    assert_eq!(outbox["pending_count"], 1);
    assert_eq!(outbox["deliveries"][0]["kind"], "generic");
    assert_eq!(
        outbox["deliveries"][0]["mailbox_submission_acknowledged"],
        true
    );

    let retried = command(resolver_directory.path())
        .args([
            "--json",
            "friend",
            "retry",
            published_account,
            "--mailbox-config",
        ])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&retried);
    let retried: serde_json::Value = serde_json::from_slice(&retried.stdout).unwrap();
    assert_eq!(retried["attempted"], 1);
    assert_eq!(retried["deferred"], 1);

    let packet_poll = command(account_directory.path())
        .args(["--json", "friend", "poll", "--mailbox-config"])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&packet_poll);
    let packet_poll: serde_json::Value = serde_json::from_slice(&packet_poll.stdout).unwrap();
    assert_eq!(packet_poll["fetched"], 1);
    assert_eq!(packet_poll["packets_admitted"], 1);
    assert_eq!(packet_poll["receipt_returns_acknowledged"], 1);
    assert_eq!(packet_poll["lease_items_acknowledged"], 1);

    let packet_receipt_poll = command(resolver_directory.path())
        .args(["--json", "friend", "poll", "--mailbox-config"])
        .arg(&config_path)
        .arg("--local-only")
        .output()
        .unwrap();
    assert_success(&packet_receipt_poll);
    let packet_receipt_poll: serde_json::Value =
        serde_json::from_slice(&packet_receipt_poll.stdout).unwrap();
    assert_eq!(packet_receipt_poll["fetched"], 1);
    assert_eq!(packet_receipt_poll["receipts_applied"], 1);
    assert_eq!(packet_receipt_poll["lease_items_acknowledged"], 1);

    let cleared_outbox = command(resolver_directory.path())
        .args(["--json", "friend", "outbox"])
        .output()
        .unwrap();
    assert_success(&cleared_outbox);
    let cleared_outbox: serde_json::Value = serde_json::from_slice(&cleared_outbox.stdout).unwrap();
    assert_eq!(cleared_outbox["pending_count"], 0);

    let shown = command(account_directory.path())
        .args(["--json", "hub-key", "show"])
        .output()
        .unwrap();
    assert_success(&shown);
    let shown: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(shown["friend_code"], friend_code);
    assert_eq!(shown["published_now"], false);
    assert!(shown["rotation_epoch"].as_u64().unwrap() >= 1);

    mailbox.shutdown().await.unwrap();
}

fn assert_single_contact_accepted(data_dir: &std::path::Path) {
    let app = HubApp::open(Some(data_dir)).unwrap();
    let account = app.activate_local_account().unwrap().unwrap();
    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(account.account_id())
        .unwrap()
        .unwrap();
    let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].state, hub_core::wire::ContactState::ACCEPTED);
}

fn import_account(data_dir: &std::path::Path, mnemonic: &str) {
    let mut child = command(data_dir)
        .args(["--json", "account", "import"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{mnemonic}\n").as_bytes())
        .unwrap();
    assert_success(&child.wait_with_output().unwrap());
}

fn command(data_dir: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dev-cli"));
    command.env("HUB_DATA_DIR", data_dir);
    command
}

fn assert_success(output: &std::process::Output) {
    assert!(
        output.status.success(),
        "command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
