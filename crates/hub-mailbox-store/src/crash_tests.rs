//! Unconditional child-process termination at real file and durable reply boundaries.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod worker;

use crate::{ClockSample, Store, StoreConfig, StoreError, counters, data, schema, tables};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body},
    mailbox_next::{
        ids::{CopyId, StoreId},
        ops::FrameKind,
        provisioning::RootSlotRoster,
        requests::ControlMutation,
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox_next::MailboxSigningKey;
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn open(path: &Path) -> Store {
    let service = MailboxSigningKey::from_seed([80; 32].into());
    let endpoint = MailboxSigningKey::from_seed([81; 32].into());
    let mut config = StoreConfig::reference(
        StoreId::from_bytes([1; 16]),
        service.public_key(),
        endpoint.public_key(),
    );
    config.cache_bytes = 8 * 1024 * 1024;
    config.capacity_probe = Some(Arc::new(|_| Ok(64 * 1024 * 1024 * 1024)));
    Store::open(
        path.join("messages.redb"),
        path.join("ledger.redb"),
        config,
        clock(),
        [99; 16],
    )
    .unwrap()
}

fn clock() -> ClockSample {
    ClockSample {
        wall_ms: 1_800_000_000_000,
        monotonic_ms: 1000,
    }
}

#[test]
fn killed_store_never_loses_a_reported_commit_or_exposes_partial_custody() {
    for case in [
        "before",
        "sync-before",
        "sync-after",
        "after",
        "response",
        "floor",
        "floor-before",
        "floor-sync-before",
        "floor-sync-after",
        "compact-before",
        "compact-sync",
        "compact-after",
    ] {
        let directory = tempfile::TempDir::new().unwrap();
        let log = directory.path().join("child.log");
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "crash_tests::worker::run",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("MAILBOX_CRASH_ROOT", directory.path())
            .env("MAILBOX_CRASH_CASE", case)
            .stdout(Stdio::from(std::fs::File::create(&log).unwrap()))
            .stderr(Stdio::from(
                std::fs::OpenOptions::new().append(true).open(&log).unwrap(),
            ));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW.
        }
        let mut child = ChildGuard(command.spawn().unwrap());
        let deadline = Instant::now() + Duration::from_secs(30);
        while !directory.path().join("ready").exists() {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "{case}: {}",
                std::fs::read_to_string(&log).unwrap()
            );
            assert!(
                Instant::now() < deadline,
                "{case}: child did not reach synchronization point"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        // Child::kill is SIGKILL on Unix and unconditional TerminateProcess on Windows.
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        let path = std::path::PathBuf::from(
            std::fs::read_to_string(directory.path().join("image-path")).unwrap(),
        );
        assert!(path.starts_with(directory.path()));
        let store = open(&path);
        if case.starts_with("floor") {
            check_floor_replay(&store, directory.path(), case);
            continue;
        }
        let accepted = directory.path().join("response").exists();
        let retained = store
            .read(|tx| data::retained(tx, CopyId::from_bytes([71; 32]), clock().wall_ms))
            .unwrap();
        if accepted || case == "after" {
            assert!(retained, "{case}: lost a durable accepted copy");
        }
        if case == "before" {
            assert!(!retained);
        }
        store
            .read(|tx| {
                let global = counters::global(tx)?;
                assert_eq!(global.terminal_entries, u64::from(retained), "{case}");
                let body = tables::raw_get(tx, schema::COPY_BODIES, &[71; 32])?;
                assert_eq!(body.is_some(), retained, "{case}");
                if let Some(body) = body {
                    assert_eq!(body, std::fs::read(directory.path().join("copy")).unwrap());
                }
                Ok(())
            })
            .unwrap();
    }
}

fn check_floor_replay(store: &Store, directory: &Path, case: &str) {
    let roster: RootSlotRoster =
        decode_canonical_body(&std::fs::read(directory.join("roster")).unwrap()).unwrap();
    let current = store.read(|tx| store.current_allocation(tx, roster.allocation));
    if case == "floor" {
        assert!(matches!(current, Err(StoreError::Rebuild)));
    } else if case == "floor-before" {
        assert_eq!(current.unwrap().roster.decode().unwrap().revision, 1);
    } else {
        assert!(current.is_ok() || matches!(current, Err(StoreError::Rebuild)));
    }
    let slot = MailboxSigningKey::from_seed([20; 32].into());
    let context = crate::RequestContext {
        exporter: [50; 32],
        request_id: [8; 16],
        remote_endpoint: [100; 32],
    };
    let mut request = ControlMutation {
        roster: CanonicalBytes::from_value(&roster).unwrap(),
        actor_slot: hub_crypto::mailbox_next::slot_id(slot.public_key(), roster.store_id).unwrap(),
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = slot
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::ALLOCATE.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    store
        .allocate(&context, &request, clock())
        .unwrap()
        .into_outcome();
    assert_eq!(
        store
            .read(|tx| Ok(store
                .current_allocation(tx, roster.allocation)?
                .roster
                .decode()?
                .revision))
            .unwrap(),
        2
    );
}
