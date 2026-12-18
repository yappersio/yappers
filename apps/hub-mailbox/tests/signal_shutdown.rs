//! SIGTERM closes the current service and both databases cleanly, including during startup.
#![cfg(unix)]
use hub_core::mailbox::ids::StoreId;
use hub_mailbox::hosting::{HostIdentity, LEDGER_FILE, MESSAGE_FILE};
use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
const STORE: StoreId = StoreId::from_bytes([17; 16]);
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn assert_clean(directory: &Path) {
    for name in [MESSAGE_FILE, LEDGER_FILE] {
        let path = directory.join(name);
        if !path.exists() {
            continue;
        }
        let repaired = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&repaired);
        let mut builder = redb::Database::builder();
        builder.set_repair_callback(move |_| {
            observed.store(true, Ordering::SeqCst);
        });
        drop(builder.open(path).unwrap());
        assert!(
            !repaired.load(Ordering::SeqCst),
            "SIGTERM closed {name} without repair"
        );
    }
    let identity = Arc::new(HostIdentity::open(directory, STORE).unwrap());
    let mut config = identity
        .service_config(hub_mailbox::system_clock())
        .unwrap()
        .store_config(STORE);
    config.cache_bytes = 8 * 1024 * 1024;
    let store = hub_mailbox_store::Store::open(
        directory.join(MESSAGE_FILE),
        directory.join(LEDGER_FILE),
        config,
        hub_mailbox_store::ClockSample {
            wall_ms: hub_core::time::unix_now_ms_saturating(),
            monotonic_ms: 0,
        },
        [31; 16],
    )
    .unwrap();
    assert_eq!(store.statistics().unwrap().resident_items, 0);
}
fn run_and_terminate(data_dir: &Path, serving: bool) {
    let mut child = Process(
        Command::new(env!("CARGO_BIN_EXE_hub-mailbox"))
            .args([
                "--local-only",
                "--no-push",
                "--cache-mib",
                "8",
                "--store-id",
                "11111111111111111111111111111111",
                "--data-dir",
            ])
            .arg(data_dir)
            .env_remove("HUB_MAILBOX_BIND_PORT")
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (ready, observed) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if line.unwrap().starts_with("mailbox_describe_reply=") {
                let _ = ready.send(());
                break;
            }
        }
    });
    if serving {
        observed
            .recv_timeout(Duration::from_secs(35))
            .expect("current CLI reached actual serving readiness");
    } else {
        // HostIdentity takes this fresh directory's lock only after the
        // CLI installs its signal handlers and before opening either DB.
        let started = Instant::now();
        while !data_dir.join(".hub-mailbox.lock").exists() {
            assert!(child.0.try_wait().unwrap().is_none(), "startup exited");
            assert!(started.elapsed() < Duration::from_secs(35), "startup lock");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "current CLI must still be running before SIGTERM"
    );
    let pid = libc::pid_t::try_from(child.0.id()).unwrap();
    // SAFETY: this PID belongs to the child retained above until wait completes.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    let began = Instant::now();
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            began.elapsed() < Duration::from_secs(13),
            "shutdown stays inside systemd's stop allowance"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "SIGTERM exits cleanly: {status:?}");
    reader.join().unwrap();
    if serving {
        for name in [MESSAGE_FILE, LEDGER_FILE] {
            assert!(data_dir.join(name).is_file(), "serving never opened {name}");
        }
    }
    assert_clean(data_dir);
}
#[test]
fn sigterm_during_startup_and_while_serving_leaves_both_current_images_clean() {
    let directory = tempfile::tempdir().unwrap();
    run_and_terminate(directory.path(), false);
    run_and_terminate(directory.path(), true);
}
