#![cfg(windows)]

use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[test]
fn two_process_cli_pairs_and_persists_a_non_admin_device() {
    let approver_dir = tempfile::tempdir().unwrap();
    let joiner_dir = tempfile::tempdir().unwrap();
    import_root_account(approver_dir.path());

    let mut joiner = ChildGuard::spawn(
        command(joiner_dir.path())
            .args(["device", "pair-listen", "--local"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    let mut joiner_stdout = BufReader::new(joiner.stdout());
    let mut first_line = String::new();
    joiner_stdout.read_line(&mut first_line).unwrap();
    let pairing_code = first_line
        .trim_end()
        .strip_prefix("pairing_code=")
        .expect("joiner must print one explicit pairing code")
        .to_owned();
    assert!(pairing_code.starts_with("hubpair:"));

    let mut approver = ChildGuard::spawn(
        command(approver_dir.path())
            .args(["device", "pair-approve", "--local"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    approver
        .stdin()
        .write_all(format!("{pairing_code}\n").as_bytes())
        .unwrap();
    drop(approver.take_stdin());
    let mut approver_stdout = BufReader::new(approver.stdout());
    let mut approver_lines = String::new();
    loop {
        let mut line = String::new();
        assert_ne!(approver_stdout.read_line(&mut line).unwrap(), 0);
        approver_lines.push_str(&line);
        if line.trim_end() == "serving_catch_up=true" {
            break;
        }
    }
    assert!(approver_lines.contains("authorized=true"));
    assert!(!approver_lines.contains(&pairing_code));

    let joiner_status = joiner.wait_timeout(Duration::from_secs(30));
    assert!(
        joiner_status.success(),
        "joiner failed: {}",
        joiner.stderr()
    );
    let mut remaining_joiner_stdout = String::new();
    joiner_stdout
        .read_to_string(&mut remaining_joiner_stdout)
        .unwrap();
    assert!(remaining_joiner_stdout.contains("paired=true"));
    assert!(!remaining_joiner_stdout.contains(&pairing_code));
    approver.kill_and_wait();

    let status = command(joiner_dir.path())
        .args(["--json", "account", "status"])
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "paired status failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(value["account_initialized"], true);
    assert_eq!(value["account_ready"], true);
    assert_eq!(value["account_admin"], false);
    assert!(value["root_protector"].is_null());
    assert_eq!(value["device_protector"], "windows_user_dpapi");

    let joiner_devices = json_command(joiner_dir.path(), &["device", "list"]);
    let approver_device = joiner_devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["is_local"] == false)
        .unwrap();
    let approver_device_id = approver_device["device_id"].as_str().unwrap();
    let approver_generation = approver_device["device_generation"]
        .as_u64()
        .unwrap()
        .to_string();
    let mut sync_server = ChildGuard::spawn(
        command(approver_dir.path())
            .args(["device", "sync-listen", "--local"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    let mut sync_server_stdout = BufReader::new(sync_server.stdout());
    let mut sync_server_lines = String::new();
    let sync_server_direct_address = loop {
        let mut line = String::new();
        assert_ne!(sync_server_stdout.read_line(&mut line).unwrap(), 0);
        sync_server_lines.push_str(&line);
        if let Some(address) = line.trim_end().strip_prefix("direct_address=") {
            break address.to_owned();
        }
    };
    assert!(sync_server_lines.contains("sync_listening=true"));
    let synced = json_command(
        joiner_dir.path(),
        &[
            "device",
            "sync",
            approver_device_id,
            &approver_generation,
            "--local",
            "--direct-address",
            &sync_server_direct_address,
        ],
    );
    assert_eq!(synced["synced"], true);
    assert_eq!(synced["peer_device_id"], approver_device_id);
    assert_eq!(synced["manifest_refreshed"], false);
    let sync_status = json_command(joiner_dir.path(), &["device", "sync-status"]);
    assert_eq!(sync_status["peers"].as_array().unwrap().len(), 1);
    sync_server.kill_and_wait();

    let device_id = value["device_id"].as_str().unwrap();
    let generation = value["device_generation"].as_u64().unwrap().to_string();
    let before = json_command(approver_dir.path(), &["device", "list"]);
    assert_eq!(before["devices"].as_array().unwrap().len(), 2);
    assert!(
        before["devices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|device| { device["device_id"] == device_id && device["status"] == "active" })
    );

    let revoked = json_command(
        approver_dir.path(),
        &["device", "revoke", device_id, &generation],
    );
    assert_eq!(revoked["revoked"], true);
    assert_eq!(revoked["device_id"], device_id);
    assert_eq!(revoked["frozen_seq"], 0);
    assert!(revoked["frozen_head"].is_null());
    let after = json_command(approver_dir.path(), &["device", "list"]);
    assert!(
        after["devices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|device| { device["device_id"] == device_id && device["status"] == "revoked" })
    );
}

fn json_command(data_dir: &Path, args: &[&str]) -> serde_json::Value {
    let output = command(data_dir).arg("--json").args(args).output().unwrap();
    assert!(
        output.status.success(),
        "command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn import_root_account(data_dir: &Path) {
    let mut child = command(data_dir)
        .args(["account", "import"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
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
    assert!(
        output.status.success(),
        "account import failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn command(data_dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dev-cli"));
    command.env("HUB_DATA_DIR", data_dir);
    command
}

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn spawn(command: &mut Command) -> Self {
        Self(Some(command.spawn().unwrap()))
    }

    fn child(&mut self) -> &mut Child {
        self.0.as_mut().expect("child remains owned")
    }

    fn stdout(&mut self) -> std::process::ChildStdout {
        self.child().stdout.take().expect("stdout is piped")
    }

    fn stdin(&mut self) -> &mut std::process::ChildStdin {
        self.child().stdin.as_mut().expect("stdin is piped")
    }

    fn take_stdin(&mut self) -> std::process::ChildStdin {
        self.child().stdin.take().expect("stdin remains open")
    }

    fn stderr(&mut self) -> String {
        let mut stderr = String::new();
        if let Some(mut pipe) = self.child().stderr.take() {
            pipe.read_to_string(&mut stderr).unwrap();
        }
        stderr
    }

    fn wait_timeout(&mut self, timeout: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child().try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "child process timed out");
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn kill_and_wait(&mut self) {
        if self.child().try_wait().unwrap().is_none() {
            self.child().kill().unwrap();
        }
        self.child().wait().unwrap();
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            if child.try_wait().ok().flatten().is_none() {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
    }
}
