//! net-room-mailbox #1: SIGTERM, which systemd sends by default, stops the
//! service cleanly at any moment: the next open of its store needs no repair.
#![cfg(unix)]

use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use hub_mailbox::MailboxStore;

const NOW_MS: u64 = 2_000_000_000_000;

fn run_and_terminate(data_dir: &std::path::Path, after: Duration) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_hub-mailbox"))
        .args(["--local-only", "--health-bind", "127.0.0.1:0", "--data-dir"])
        .arg(data_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(after);
    let pid = libc::pid_t::try_from(child.id()).unwrap();
    // SAFETY: `pid` is this test's own child, still running or a zombie.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(
            started.elapsed() < Duration::from_secs(13),
            "shutdown stays within systemd's stop timeout"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "a SIGTERM stop exits cleanly: {status:?}");
    let store = MailboxStore::open(data_dir).unwrap();
    let report = store.run_deferred_audit(NOW_MS, &|| false).unwrap();
    assert!(!report.file_repaired, "the store closed cleanly");
}

#[test]
fn sigterm_during_startup_and_while_serving_leaves_a_clean_store() {
    let directory = tempfile::tempdir().unwrap();
    run_and_terminate(directory.path(), Duration::from_millis(200));
    run_and_terminate(directory.path(), Duration::from_millis(1_500));
}
