use std::process::Command;
#[cfg(windows)]
use std::{io::Write, process::Stdio};

#[cfg(windows)]
#[path = "support/data_folder.rs"]
mod data_folder;

#[cfg(windows)]
const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[test]
fn account_status_json_reports_uninitialized_store_without_secrets() {
    let directory = tempfile::tempdir().unwrap();
    let output = command(directory.path())
        .args(["--json", "account", "status"])
        .output()
        .unwrap();
    assert_success(&output);
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value, serde_json::json!({ "account_initialized": false }));
}

#[cfg(windows)]
#[test]
fn account_import_reads_stdin_and_json_never_echoes_mnemonic() {
    let directory = data_folder::sealed();
    let mut child = command(directory.path())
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
        .write_all(format!("{MNEMONIC}\n").as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_success(&output);
    let stdout = String::from_utf8(output.stdout.clone()).unwrap();
    let stderr = String::from_utf8(output.stderr.clone()).unwrap();
    assert!(!stdout.contains(MNEMONIC));
    assert!(!stderr.contains(MNEMONIC));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    // Import stages sealed credentials; it cannot invent a second governance
    // root or claim readiness before authenticated history is recovered.
    assert_eq!(value["account_initialized"], false);
    assert_eq!(value["account_ready"], false);
    assert_eq!(value["restore_phase"], "pending");
    assert_eq!(value["restore_retrying"], false);
    for field in [
        "account_admin",
        "manifest_id",
        "root_protector",
        "device_protector",
    ] {
        assert!(!value.as_object().unwrap().contains_key(field));
    }
    for field in ["account_id", "device_id", "iroh_endpoint_id"] {
        assert_eq!(value[field].as_str().unwrap().len(), 64);
    }

    let status = command(directory.path())
        .args(["account", "status", "--json"])
        .output()
        .unwrap();
    assert_success(&status);
    let after_restart: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(after_restart["account_id"], value["account_id"]);
    assert_eq!(after_restart["iroh_endpoint_id"], value["iroh_endpoint_id"]);
    assert_eq!(after_restart["account_initialized"], false);
    assert_eq!(after_restart["account_ready"], false);
    assert_eq!(after_restart["restore_phase"], "pending");
    let app = hub_app::HubApp::open(Some(directory.path())).unwrap();
    let pending = app.store().pending_restore_material().unwrap().unwrap();
    assert!(app.store().local_identity().unwrap().is_none());
    assert_eq!(
        pending.root_vault().protector_kind(),
        hub_crypto::VaultProtectorKind::WindowsUserDpapi
    );
    assert_eq!(
        pending.device_vault().protector_kind(),
        hub_crypto::VaultProtectorKind::WindowsUserDpapi
    );
    assert!(
        app.store()
            .governance()
            .load_page(pending.status().account_id, None, 1)
            .unwrap()
            .operations
            .is_empty()
    );
}

#[cfg(windows)]
#[test]
fn account_create_human_output_shows_one_redacted_result_backup() {
    let directory = tempfile::tempdir().unwrap();
    let output = command(directory.path())
        .args(["account", "create"])
        .output()
        .unwrap();
    assert_success(&output);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.lines().any(|line| line == "account_ready=true"));
    assert!(stdout.lines().any(|line| line == "backup_words_shown=true"));
    let backup = stdout
        .lines()
        .find_map(|line| line.strip_prefix("backup_words="))
        .unwrap();
    assert_eq!(backup.split_whitespace().count(), 12);
    assert_eq!(
        stdout
            .lines()
            .filter(|line| line.starts_with("backup_words="))
            .count(),
        1
    );
}

#[test]
fn json_create_is_rejected_before_store_initialization() {
    let directory = tempfile::tempdir().unwrap();
    let output = command(directory.path())
        .args(["account", "create", "--json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains(
        "account create does not support --json because backup words must be shown once"
    ));
    assert!(!directory.path().join("hub.redb").exists());
    assert!(!directory.path().join("identity.current").exists());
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
