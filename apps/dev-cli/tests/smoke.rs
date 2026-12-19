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
fn store_status_opens_the_platform_default_without_hub_data_dir() {
    let temp = tempfile::tempdir().expect("temp platform root");
    let output = Command::new(env!("CARGO_BIN_EXE_dev-cli"))
        .args(["store", "status"])
        .env_remove("HUB_DATA_DIR")
        .env("LOCALAPPDATA", temp.path())
        .env("HOME", temp.path())
        .env("XDG_DATA_HOME", temp.path().join("xdg"))
        .output()
        .expect("dev-cli must run");

    #[cfg(windows)]
    let expected = temp.path().join("io.yappers.app").join("store");
    #[cfg(target_os = "macos")]
    let expected = temp
        .path()
        .join("Library/Application Support/io.yappers.app");
    #[cfg(not(any(windows, target_os = "macos")))]
    let expected = temp.path().join("xdg/yappers");

    // The workspace builds the child with hub-store/test-support via
    // feature unification. That build must refuse *any* implicit open.
    // cargo test -p dev-cli --test smoke runs the ordinary CLI contract.
    if hub_store::DataDir::DEFAULT_FORBIDDEN {
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("test storage refuses the platform default data directory")
        );
        assert!(!expected.exists());
        return;
    }
    assert!(
        output.status.success(),
        "store status failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("stdout must be UTF-8");
    assert!(stdout.lines().any(|line| line == "store_open=true"));
    assert!(!stdout.contains("test storage refuses"));
    assert!(expected.join("hub.redb").is_file());
    let expected = expected.canonicalize().unwrap();
    assert!(stdout.lines().any(|line| {
        line.strip_prefix("data_dir=")
            .is_some_and(|path| path == expected.to_string_lossy())
    }));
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
    // The byte-stream spike was retired with that protocol. Check every
    // success marker still emitted by the friendship and packet spike.
    for status in [
        "friend_request_durable_custody=true",
        "friend_decision_receipt_verified=true",
        "generic_packet_receipt_verified=true",
        "routers_shutdown=true",
    ] {
        assert!(
            stdout.lines().any(|line| line == status),
            "missing {status}"
        );
    }
}
