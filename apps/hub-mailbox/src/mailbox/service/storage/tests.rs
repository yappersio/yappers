//! A backend failure crosses the real signup path and the service-owned handle replacement.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::{ServiceConfig, protocol::Operation};
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{ids::StoreId, ops::FrameKind, provisioning::SignupRequest, requests::Describe},
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{MailboxRootSecrets, MailboxSigningKey};
use hub_mailbox_store::{ClockSample, RequestContext};
use std::sync::atomic::{AtomicUsize, Ordering};

#[tokio::test]
async fn signup_recovers_after_backend_io_and_failed_reopen_stops_the_service() {
    for fail_reopen in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let clock = ClockSample {
            wall_ms: 1_800_000_000_000,
            monotonic_ms: 1000,
        };
        let config = ServiceConfig::new(
            MailboxSigningKey::from_seed([72; 32].into()),
            MailboxSigningKey::from_seed([73; 32].into()),
            Arc::new(move || Some(clock)),
        )
        .unwrap();
        let store_id = StoreId::from_bytes([72; 16]);
        let mut policy = config.store_config(store_id);
        policy.cache_bytes = 8 * 1024 * 1024;
        policy.signup_min_bits = 0;
        let fault = Arc::new(AtomicUsize::new(0));
        let injected = Arc::clone(&fault);
        policy.capacity_probe = Some(Arc::new(move |path| {
            if path.file_name().is_some_and(|name| name == "ledger")
                && injected
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .ok()
                    == Some(1)
            {
                Err(std::io::Error::other("injected backend failure"))
            } else {
                Ok(u64::MAX)
            }
        }));
        let message = directory.path().join("messages");
        let ledger = directory.path().join("ledger");
        let store = Store::open(&message, &ledger, policy, clock, [72; 16]).unwrap();
        let service = Service::new(Arc::new(store), config).unwrap();
        let context = RequestContext {
            exporter: [74; 32],
            request_id: [75; 16],
            remote_endpoint: [76; 32],
        };
        let root = MailboxRootSecrets::derive(&[77; 64], store_id).unwrap();
        let request = root
            .recovery_signing()
            .sign_signup_describe(
                Describe {
                    signup: Some(
                        CanonicalBytes::from_value(&SignupRequest {
                            allocation: root.allocation(),
                            recovery_key: root.recovery_signing().public_key().into_bytes(),
                            recovery_encryption_key: root
                                .recovery_encryption()
                                .public_key()
                                .into_bytes(),
                            requested_plan: None,
                            work: None,
                            signature: Ed25519Signature::from_bytes([0; 64]),
                            ext: Default::default(),
                        })
                        .unwrap(),
                    ),
                    ext: Default::default(),
                },
                &context.exporter,
                &context.request_id,
            )
            .unwrap();
        let prepare = || {
            service
                .shared
                .prepare(
                    &Operation::Describe(request.clone()),
                    &context,
                    FrameKind::DESCRIBE,
                    crate::mailbox::scheduler::Source::Relayed,
                )
                .unwrap()
        };
        let prepared = prepare();
        let mut permissions = std::fs::metadata(&ledger).unwrap().permissions();
        if fail_reopen {
            permissions.set_readonly(true);
            std::fs::set_permissions(&ledger, permissions.clone()).unwrap();
        }
        fault.store(2, Ordering::SeqCst); // Preflight succeeds; the subsequent physical write fails.
        assert!(
            service
                .shared
                .describe(&context, &request, clock, prepared)
                .is_err()
        );
        let reopened = service.shared.store();
        if fail_reopen {
            assert!(reopened.is_err());
            tokio::time::timeout(Duration::from_secs(1), service.storage_failed())
                .await
                .unwrap();
            assert!(service.shared.store().is_err());
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            std::fs::set_permissions(&ledger, permissions).unwrap();
        } else {
            assert!(!reopened.unwrap().needs_reopen());
            assert!(
                service
                    .shared
                    .describe(&context, &request, clock, prepare())
                    .unwrap()
                    .certificate
                    .is_some()
            );
        }
        service.shutdown().await.unwrap();
    }
}

/// SRV-11: a lock poisoned by a panic stops the service, so systemd restarts
/// it, instead of leaving a live process that refuses every write.
#[tokio::test]
#[allow(clippy::panic)]
async fn a_poisoned_lock_stops_the_service_for_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let clock = ClockSample {
        wall_ms: 1_800_000_000_000,
        monotonic_ms: 1000,
    };
    let config = ServiceConfig::new(
        MailboxSigningKey::from_seed([82; 32].into()),
        MailboxSigningKey::from_seed([83; 32].into()),
        Arc::new(move || Some(clock)),
    )
    .unwrap();
    let mut policy = config.store_config(StoreId::from_bytes([82; 16]));
    policy.cache_bytes = 8 * 1024 * 1024;
    policy.capacity_probe = Some(Arc::new(|_| Ok(u64::MAX)));
    let store = Store::open(
        directory.path().join("messages"),
        directory.path().join("ledger"),
        policy,
        clock,
        [82; 16],
    )
    .unwrap();
    let service = Service::new(Arc::new(store), config).unwrap();
    assert!(service.shared.store().is_ok());
    let shared = Arc::clone(&service.shared);
    let _ = std::thread::spawn(move || {
        let _cursor = shared.maintenance.lock().unwrap();
        panic!("dependency panic while the maintenance cursor is held");
    })
    .join();
    // The next maintenance turn meets the poisoned lock and stops the service.
    assert!(!service.shared.maintain());
    assert!(matches!(service.shared.store(), Err(StoreError::Poisoned)));
    tokio::time::timeout(Duration::from_secs(1), service.storage_failed())
        .await
        .unwrap();
    service.shutdown().await.unwrap();
}
