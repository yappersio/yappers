use super::*;

fn sidecar(boot: &str, failures: u8) -> Sidecar {
    Sidecar {
        version: SIDECAR_VERSION,
        account: [1; 32],
        binding: [2; 32],
        wrap: BiometricWrap {
            nonce: [3; 12],
            ciphertext: vec![4; 48],
        },
        password_boot: boot.to_owned(),
        failures,
    }
}

#[test]
fn ios_boot_time_changes_and_invalid_values_require_the_password() {
    let boot = ios_boot_stamp(1_800_000_000, 123_456).unwrap();
    let on = sidecar(&boot, 0);
    assert_eq!(
        offer(Some(&on), &[1; 32], &[2; 32], Some(&boot), true),
        BiometricOffer::Offered
    );
    // Even a subsecond change is not rounded away: reboot or clock adjustment fails closed.
    for current in [
        ios_boot_stamp(1_800_000_001, 123_456),
        ios_boot_stamp(1_800_000_000, 123_457),
        ios_boot_stamp(0, 0),
        ios_boot_stamp(-1, 0),
        ios_boot_stamp(1, -1),
        ios_boot_stamp(1, 1_000_000),
    ] {
        assert_eq!(
            offer(Some(&on), &[1; 32], &[2; 32], current.as_deref(), true),
            BiometricOffer::PasswordRequired
        );
    }
}

#[test]
fn the_unlock_is_offered_only_this_boot_below_the_failure_limit_and_on_the_same_vault() {
    let on = sidecar("boot-a", 0);
    let offered = |sidecar: Option<&Sidecar>, boot: Option<&str>, password_set: bool| {
        offer(sidecar, &[1; 32], &[2; 32], boot, password_set)
    };
    assert_eq!(
        offered(Some(&on), Some("boot-a"), true),
        BiometricOffer::Offered
    );
    // Never turned on, or no app password: nothing to offer.
    assert_eq!(offered(None, Some("boot-a"), true), BiometricOffer::Off);
    assert_eq!(
        offered(Some(&on), Some("boot-a"), false),
        BiometricOffer::Off
    );
    // After a reboot, or where no boot is known, the password comes first.
    assert_eq!(
        offered(Some(&on), Some("boot-b"), true),
        BiometricOffer::PasswordRequired
    );
    assert_eq!(
        offered(Some(&on), None, true),
        BiometricOffer::PasswordRequired
    );
    // Five failures since the password require it again; four do not.
    let four = sidecar("boot-a", MAX_BIOMETRIC_FAILURES - 1);
    assert_eq!(
        offered(Some(&four), Some("boot-a"), true),
        BiometricOffer::Offered
    );
    let five = sidecar("boot-a", MAX_BIOMETRIC_FAILURES);
    assert_eq!(
        offered(Some(&five), Some("boot-a"), true),
        BiometricOffer::PasswordRequired
    );
    // A re-sealed vault or another account makes the wrap stale.
    assert_eq!(
        offer(Some(&on), &[1; 32], &[9; 32], Some("boot-a"), true),
        BiometricOffer::Off
    );
    assert_eq!(
        offer(Some(&on), &[7; 32], &[2; 32], Some("boot-a"), true),
        BiometricOffer::Off
    );
}

#[test]
fn the_wrap_is_bound_to_account_and_record() {
    assert_ne!(wrap_aad(&[1; 32], &[2; 32]), wrap_aad(&[1; 32], &[3; 32]));
    assert_ne!(wrap_aad(&[1; 32], &[2; 32]), wrap_aad(&[4; 32], &[2; 32]));
    assert_eq!(wrap_aad(&[1; 32], &[2; 32]), wrap_aad(&[1; 32], &[2; 32]));
}

#[test]
fn the_sidecar_round_trips_and_a_broken_one_reads_as_absent() {
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(read_sidecar(directory.path()), None);
    let written = sidecar("boot-a", 2);
    write_sidecar(directory.path(), &written).unwrap();
    assert_eq!(read_sidecar(directory.path()), Some(written));
    std::fs::write(directory.path().join(SIDECAR_FILE), b"\xff\xff").unwrap();
    assert_eq!(read_sidecar(directory.path()), None);
    remove_sidecar(directory.path());
    assert!(!directory.path().join(SIDECAR_FILE).exists());
}

fn password_account(directory: &std::path::Path, value: &str) -> HubApp {
    {
        let app = HubApp::open(Some(directory)).unwrap();
        app.create_account(crate::InitialVaultProtector::Password(&VaultPassword::new(
            value,
        )))
        .unwrap();
    }
    HubApp::open(Some(directory)).unwrap()
}

#[tokio::test]
async fn lock_changes_need_the_app_password_and_calls_ask_for_unlock_by_default() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "right password");
    assert!(app.lock_calls_require_unlock());

    // A wrong password changes nothing.
    assert!(matches!(
        app.set_lock_calls_require_unlock(false, VaultPassword::new("wrong"), 1_000)
            .await,
        Err(AppPasswordError::Wrong { .. })
    ));
    assert!(app.lock_calls_require_unlock());

    // The right one, once the backoff passed, changes it; it survives a restart.
    app.set_lock_calls_require_unlock(false, VaultPassword::new("right password"), 10_000_000)
        .await
        .unwrap();
    assert!(!app.lock_calls_require_unlock());
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert!(!reopened.lock_calls_require_unlock());
}

#[tokio::test]
async fn the_biometric_unlock_needs_the_password_to_turn_on_and_off_and_a_new_password_ends_it() {
    let directory = tempfile::tempdir().unwrap();
    let app = password_account(directory.path(), "right password");
    assert_eq!(app.biometric_unlock_offer().unwrap(), BiometricOffer::Off);
    assert!(matches!(
        app.begin_biometric_unlock(VaultPassword::new("wrong"), 1_000)
            .await,
        Err(AppPasswordError::Wrong { .. })
    ));
    let (dek, aad) = app
        .begin_biometric_unlock(VaultPassword::new("right password"), 10_000_000)
        .await
        .unwrap();
    assert_eq!(dek.len(), 32);

    // A wrap for the current record: still not offered where no boot is known (this host).
    let identity = app.app_password_identity().unwrap();
    let (binding, _) = app.biometric_binding(identity).unwrap();
    assert_eq!(aad, wrap_aad(identity.account_id().as_bytes(), &binding));
    let on = Sidecar {
        version: SIDECAR_VERSION,
        account: *identity.account_id().as_bytes(),
        binding,
        wrap: BiometricWrap {
            nonce: [1; 12],
            ciphertext: vec![2; 48],
        },
        password_boot: "boot".to_owned(),
        failures: 0,
    };
    write_sidecar(directory.path(), &on).unwrap();
    assert_eq!(
        app.biometric_unlock_offer().unwrap(),
        BiometricOffer::PasswordRequired
    );
    assert!(matches!(
        app.unlock_app_with_biometric(dek, 10_000_001).await,
        Err(AppPasswordError::CurrentRequired)
    ));

    // Turning it off needs the password too.
    assert!(matches!(
        app.disable_biometric_unlock_with_password(VaultPassword::new("wrong"), 10_000_002)
            .await,
        Err(AppPasswordError::Wrong { .. })
    ));
    assert!(read_sidecar(directory.path()).is_some());

    // A new app password re-seals the vault and ends the wrap.
    app.set_app_password(
        Some(VaultPassword::new("right password")),
        VaultPassword::new("new password"),
        20_000_000,
    )
    .await
    .unwrap();
    assert!(read_sidecar(directory.path()).is_none());
    assert_eq!(app.biometric_unlock_offer().unwrap(), BiometricOffer::Off);
}
