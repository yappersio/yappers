use std::process::Command;

#[test]
fn store_status_opens_effective_data_dir_and_reports_schema() {
    let temp = tempfile::tempdir().expect("temp data dir");
    let output = Command::new(env!("CARGO_BIN_EXE_dev-cli"))
        .args(["store", "status"])
        .env("HUB_DATA_DIR", temp.path())
        .output()
        .expect("dev-cli must run");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout must be UTF-8");
    let schema_version = hub_store::CURRENT_SCHEMA_VERSION;
    assert!(stdout.lines().any(|line| line == "store_open=true"));
    assert!(
        stdout
            .lines()
            .any(|line| line == format!("schema_version={schema_version}"))
    );
    assert!(
        stdout
            .lines()
            .any(|line| line == format!("supported_schema_version={schema_version}"))
    );
    assert!(stdout.lines().any(|line| {
        line.strip_prefix("data_dir=")
            .is_some_and(|path| path == temp.path().canonicalize().unwrap().to_string_lossy())
    }));
    assert!(temp.path().join("hub.redb").is_file());
}

#[test]
fn alpns_command_lists_mailbox_protocol() {
    let output = Command::new(env!("CARGO_BIN_EXE_dev-cli"))
        .arg("alpns")
        .output()
        .expect("dev-cli must run");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout must be UTF-8");
    assert!(stdout.contains("mailbox /hub/mailbox/1"));
}

#[test]
fn direct_friend_packet() {
    let temp = tempfile::tempdir().expect("temp data root");
    let output = Command::new(env!("CARGO_BIN_EXE_dev-cli"))
        .args(["direct-spike", "--data-root"])
        .arg(temp.path())
        .output()
        .expect("direct spike must run");

    assert!(
        output.status.success(),
        "direct spike failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("stdout must be UTF-8");
    for status in [
        "friend_request_received=true",
        "friend_request_receipt_verified=true",
        "friend_decision_accepted=true",
        "friend_decision_receipt_verified=true",
        "generic_packet_delivered=true",
        "generic_packet_receipt_verified=true",
        "mailbox_packet_queued=true",
        "mailbox_poll_started=true",
        "mailbox_packet_delivered=true",
        "mailbox_receipt_verified=true",
        "node_a_contact=accepted",
        "node_b_contact=accepted",
        "node_a_pending_outbox=0",
        "node_b_pending_outbox=0",
        "routers_shutdown=true",
    ] {
        assert!(
            stdout.lines().any(|line| line == status),
            "missing {status}"
        );
    }
    assert!(stdout.lines().any(|line| {
        line.strip_prefix("node_a_account=")
            .is_some_and(|id| id.len() == 64)
    }));
    assert!(stdout.lines().any(|line| {
        line.strip_prefix("node_b_account=")
            .is_some_and(|id| id.len() == 64)
    }));
}
