//! HUNT-sync probes (2026-11-21): damaged local data must never crash the open.

use std::panic::{AssertUnwindSafe, catch_unwind};

use hub_crypto::VaultPassword;

use crate::{HubApp, InitialVaultProtector};

/// A deterministic byte stream for the damage, so a failure replays.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
}

/// HUNT-sync-5: a `hub.redb` with a few damaged bytes (a bad sector, a torn page) either
/// refuses to open with an error the startup screen turns into Start fresh -- a panic in redb
/// included, as `StoreError::Corrupt` -- or opens and runs its open checks, deferred audits and
/// identity read without a panic.
#[test]
fn hunt_sync_damaged_hub_redb_never_panics_the_open() {
    let source = tempfile::tempdir().unwrap();
    {
        let app = HubApp::open(Some(source.path())).unwrap();
        let password = VaultPassword::new("hunt-sync-password");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
    }
    let pristine = std::fs::read(source.path().join("hub.redb")).unwrap();
    let previous_hook = std::panic::take_hook();
    let location = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let hook_location = std::sync::Arc::clone(&location);
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let ours: Vec<&str> = backtrace
            .lines()
            .filter(|line| line.contains("crates\\hub-") || line.contains("crates/hub-"))
            .take(6)
            .collect();
        *hook_location.lock().unwrap() = format!(
            "{} via {}",
            info.location().map(ToString::to_string).unwrap_or_default(),
            ours.join(" <- ")
        );
    }));
    let mut panics = Vec::new();
    for seed in 0..48_u64 {
        let mut random = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut damaged = pristine.clone();
        for _ in 0..(1 + seed % 8) {
            let offset = usize::try_from(random.next()).unwrap() % damaged.len();
            damaged[offset] ^= u8::try_from(random.next() % 255 + 1).unwrap();
        }
        let directory = tempfile::tempdir().unwrap();
        for entry in std::fs::read_dir(source.path()).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() && entry.file_name() != "hub.redb" {
                std::fs::copy(entry.path(), directory.path().join(entry.file_name())).unwrap();
            }
        }
        std::fs::write(directory.path().join("hub.redb"), &damaged).unwrap();
        let phase = std::cell::Cell::new("open");
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            match HubApp::open(Some(directory.path())) {
                Ok(app) => {
                    phase.set("local_identity");
                    let _ = app.store().local_identity();
                    phase.set("run_deferred_audits");
                    let _ = app.store().run_deferred_audits();
                }
                // A damaged file is never a Retry-only failure: its data is not good.
                Err(error) => assert!(
                    !matches!(
                        error.failure_kind(),
                        hub_store::StoreFailureKind::Busy | hub_store::StoreFailureKind::DiskFull
                    ),
                    "seed {seed}: damage reported as {:?}: {error}",
                    error.failure_kind()
                ),
            }
        }));
        if let Err(payload) = outcome {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default();
            panics.push(format!(
                "seed {seed} in {}: {message} at {}",
                phase.get(),
                location.lock().unwrap()
            ));
        }
    }
    std::panic::set_hook(previous_hook);
    assert!(
        panics.is_empty(),
        "a damaged hub.redb panicked the open: {panics:#?}"
    );
}
