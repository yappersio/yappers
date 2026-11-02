//! Stable identities, directory ownership and malformed-key refusal use only local fixtures.
#![allow(clippy::unwrap_used)]

use super::*;
use std::sync::Arc;

fn store() -> StoreId {
    StoreId::from_bytes([17; 16])
}

#[test]
fn clean_restart_keeps_both_independent_keys() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(HostIdentity::open(dir.path(), store()).unwrap());
    let endpoint = host.endpoint_key().public();
    let config = host.service_config(crate::system_clock()).unwrap();
    let first = config.store_config(store());
    assert_ne!(first.service_key, first.endpoint_key);
    assert_eq!(first.endpoint_key.as_bytes(), endpoint.as_bytes());
    let first_keys = (first.service_key, first.endpoint_key);
    drop(first);
    drop(config);
    drop(host);
    let next = Arc::new(HostIdentity::open(dir.path(), store()).unwrap());
    let after = next
        .service_config(crate::system_clock())
        .unwrap()
        .store_config(store());
    assert_eq!(first_keys.0, after.service_key);
    assert_eq!(first_keys.1, after.endpoint_key);
}

#[test]
fn process_ownership_outlives_the_host_configuration_handle() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(HostIdentity::open(dir.path(), store()).unwrap());
    assert!(matches!(
        HostIdentity::open(dir.path(), store()),
        Err(HostError::Locked(_))
    ));
    let config = host.service_config(crate::system_clock()).unwrap();
    drop(host);
    assert!(matches!(
        HostIdentity::open(dir.path(), store()),
        Err(HostError::Locked(_))
    ));
    drop(config);
    assert!(HostIdentity::open(dir.path(), store()).is_ok());
}

#[test]
fn store_only_jobs_keep_exclusive_ownership_after_service_config_drops() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(HostIdentity::open(dir.path(), store()).unwrap());
    let config = host.service_config(crate::system_clock()).unwrap();
    let store_config = config.store_config(store());
    drop(config);
    drop(host);
    assert!(matches!(
        HostIdentity::open(dir.path(), store()),
        Err(HostError::Locked(_))
    ));
    drop(store_config);
    assert!(HostIdentity::open(dir.path(), store()).is_ok());
}

#[test]
fn missing_key_beside_either_data_image_never_creates_an_identity() {
    for name in [MESSAGE_FILE, LEDGER_FILE] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(name), b"existing image").unwrap();
        assert!(matches!(
            HostIdentity::open(dir.path(), store()),
            Err(HostError::MissingIdentity(_))
        ));
        assert!(!dir.path().join("service.key").exists());
        assert!(!dir.path().join("endpoint.key").exists());
        assert_eq!(fs::read(dir.path().join(name)).unwrap(), b"existing image");
    }
}

#[test]
fn invalid_key_is_unchanged_and_never_replaced() {
    for bytes in [vec![], vec![1; 31], vec![2; 33], vec![3; 4096]] {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("service.key");
        fs::write(&key, &bytes).unwrap();
        assert!(matches!(
            HostIdentity::open(dir.path(), store()),
            Err(HostError::InvalidIdentity(_))
        ));
        assert_eq!(fs::read(&key).unwrap(), bytes);
        assert!(!dir.path().join("endpoint.key").exists());
    }
}

#[test]
fn durable_pending_key_is_published_without_regenerating_its_seed() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".service.key.pending"), [23; 32]).unwrap();
    let host = Arc::new(HostIdentity::open(dir.path(), store()).unwrap());
    let config = host
        .service_config(crate::system_clock())
        .unwrap()
        .store_config(store());
    let expected = MailboxSigningKey::from_seed([23; 32].into()).public_key();
    assert_eq!(config.service_key, expected);
    assert_eq!(fs::read(dir.path().join("service.key")).unwrap(), [23; 32]);
}

#[test]
fn nonregular_identity_is_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("service.key")).unwrap();
    assert!(matches!(
        HostIdentity::open(dir.path(), store()),
        Err(HostError::InvalidIdentity(_))
    ));
}

#[cfg(unix)]
#[test]
fn new_private_files_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let _host = HostIdentity::open(dir.path(), store()).unwrap();
    for name in ["service.key", "endpoint.key"] {
        assert_eq!(
            fs::metadata(dir.path().join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[test]
fn a_short_unpublished_key_retries_only_before_any_custody_image_exists() {
    for bytes in [vec![], vec![4; 31]] {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join(".service.key.pending");
        fs::write(&pending, &bytes).unwrap();
        drop(HostIdentity::open(dir.path(), store()).unwrap());
        assert_eq!(
            fs::metadata(dir.path().join("service.key")).unwrap().len(),
            32
        );
        assert!(!pending.exists());
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(MESSAGE_FILE), b"custody").unwrap();
        let pending = dir.path().join(".service.key.pending");
        fs::write(&pending, &bytes).unwrap();
        assert!(matches!(
            HostIdentity::open(dir.path(), store()),
            Err(HostError::MissingIdentity(_))
        ));
        assert_eq!(fs::read(pending).unwrap(), bytes);
    }
}

#[test]
fn a_published_key_reopen_removes_the_pending_hard_link_without_changing_identity() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(HostIdentity::open(dir.path(), store()).unwrap());
    let before = host
        .service_config(crate::system_clock())
        .unwrap()
        .store_config(store())
        .service_key;
    drop(host);
    let pending = dir.path().join(".service.key.pending");
    fs::hard_link(dir.path().join("service.key"), &pending).unwrap();
    let host = Arc::new(HostIdentity::open(dir.path(), store()).unwrap());
    assert_eq!(
        host.service_config(crate::system_clock())
            .unwrap()
            .store_config(store())
            .service_key,
        before
    );
    assert!(!pending.exists());
}

#[cfg(unix)]
#[test]
fn a_new_host_directory_is_private_outside_systemd() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host");
    drop(HostIdentity::open(&path, store()).unwrap());
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o700
    );
}
