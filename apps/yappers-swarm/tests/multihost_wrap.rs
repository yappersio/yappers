//! A tiny swarm through a fake `ssh`: two accounts on three devices, one
//! host local and one wrapping the same bot in another process. It proves the
//! protocol crosses the wrapped process, a device restarts on its host, and
//! the host's log is gathered under `hosts/<name>/`.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::json;
use tempfile::TempDir;

fn slash(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fn rustc() -> PathBuf {
    if let Some(path) = std::env::var_os("RUSTC") {
        return PathBuf::from(path);
    }
    if let Some(cargo) = std::env::var_os("CARGO") {
        let cargo = PathBuf::from(cargo);
        if let Some(parent) = cargo.parent() {
            let candidate = parent.join(if cfg!(windows) { "rustc.exe" } else { "rustc" });
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from("rustc")
}

fn compile_fake_ssh(directory: &Path) -> PathBuf {
    let source = directory.join("fake_ssh.rs");
    std::fs::write(&source, include_str!("fixtures/fake_ssh.rs")).unwrap();
    let exe = directory.join(if cfg!(windows) {
        "fake-ssh.exe"
    } else {
        "fake-ssh"
    });
    let status = Command::new(rustc())
        .arg("--edition=2021")
        .arg("-O")
        .arg("-o")
        .arg(&exe)
        .arg(&source)
        .status()
        .expect("run rustc for the fake ssh");
    assert!(status.success(), "rustc failed for the fake ssh");
    exe
}

#[test]
fn a_tiny_swarm_runs_through_a_wrapped_host_and_collects_its_logs() {
    let temp = TempDir::new().unwrap();
    let fake_ssh = compile_fake_ssh(temp.path());
    let bot = PathBuf::from(env!("CARGO_BIN_EXE_yappers-bot"));
    let swarm = PathBuf::from(env!("CARGO_BIN_EXE_yappers-swarm"));
    let remote_root = temp.path().join("remote").join("linux");
    let out = temp.path().join("out");

    let config = json!({
        "host_pins": {"a00-d1": "linux"},
        "people": {"multi_device": 1, "devices_per_multi": 2, "two_accounts": 0, "single": 1},
        "friends": {"per_account": 0.0, "declines": 0, "block_unblock": false, "late_share": 0.0},
        "dms": {"messages": 0},
        "spaces": {"count": 0, "messages": 0, "role_changes": 0, "kicks": 0, "leaves": 0, "pins_per_space": 0},
        "activity": {"duration_s": 20, "max_concurrent_actions": 2, "spawn_parallelism": 2},
        "churn": {"enabled": true, "device_share": 1.0, "cycles": 1, "min_offline_s": 1, "max_offline_s": 1, "kill_share": 0.0},
        "voice": {"enabled": false},
        "moderation": {"enabled": false},
        "mirror": {"enabled": false},
        "convergence": {"timeout_s": 30, "poll_s": 2, "settle_s": 1},
        "timeouts": {"startup_s": 90, "pairing_s": 150, "command_s": 60},
        "network": {"mode": "local_only", "mailbox": "local", "pkarr": "local"},
    });
    let hosts = json!([
        {"name": "pc", "kind": "local", "weight": 1},
        {
            "name": "linux",
            "kind": "ssh",
            "ssh": "cs@fake",
            "exe": slash(&bot),
            "data_root": slash(&remote_root),
            "weight": 1,
            "loopback": true,
            "ssh_program": slash(&fake_ssh),
        },
    ]);
    let config_path = temp.path().join("scenario.json");
    let hosts_path = temp.path().join("hosts.json");
    std::fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
    std::fs::write(&hosts_path, serde_json::to_vec_pretty(&hosts).unwrap()).unwrap();

    let output = Command::new(&swarm)
        .arg("--smoke")
        .arg("--config")
        .arg(&config_path)
        .arg("--hosts")
        .arg(&hosts_path)
        .arg("--network")
        .arg("local_only")
        .arg("--mailbox")
        .arg("local")
        .arg("--out")
        .arg(&out)
        .arg("--seed")
        .arg("5")
        .env("RUST_MIN_STACK", "33554432")
        .output()
        .expect("run the orchestrator");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let run_dir = std::fs::read_dir(&out)
        .unwrap()
        .next()
        .expect("one run directory")
        .unwrap()
        .path();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(run_dir.join("report.json")).unwrap()).unwrap();
    assert_eq!(
        report["summary"]["verdict"],
        "PASS",
        "orchestrator exited {:?}\n{stderr}\n{stdout}\nfindings: {}",
        output.status,
        serde_json::to_string_pretty(&report["findings"]).unwrap()
    );
    let hosts = report["hosts"]["hosts"].as_array().expect("hosts report");
    assert_eq!(hosts.len(), 2);
    let linux = hosts
        .iter()
        .find(|host| host["name"] == "linux")
        .expect("the wrapped host");
    let devices = linux["devices"].as_array().unwrap();
    assert!(devices.contains(&json!("a00-d1")), "the pin placed a00-d1");
    assert!(linux["clockOffsetMs"].is_number());
    assert!(linux.get("collectionError").is_none(), "{linux}");

    let collected = run_dir
        .join("hosts")
        .join("linux")
        .join("a00-d1")
        .join("bot.log");
    assert!(collected.is_file(), "{}", collected.display());
    assert!(
        std::fs::metadata(&collected).unwrap().len() > 0,
        "the collected log is empty"
    );
    assert!(
        run_dir
            .join("hosts")
            .join("linux")
            .join("a00-d1")
            .join("work")
            .is_dir(),
        "the work evidence was gathered"
    );
    let churn = report["churn"].as_array().unwrap();
    let restarted = churn
        .iter()
        .find(|record| record["device"] == "a00-d1")
        .expect("the wrapped device was churned");
    assert!(restarted["restartAt"].is_number(), "{restarted}");
    assert!(restarted["readyAt"].is_number(), "{restarted}");
}
