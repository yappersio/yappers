//! Current desktop configuration persists exact sources without manufacturing account readiness.
use super::*;
use catalog_tests::source;

#[test]
fn retained_pins_do_not_hide_duplicate_selected_catalog_entries() {
    let directory = tempfile::tempdir().unwrap();
    let owner = DesktopMailboxSettings::open(directory.path(), CatalogSources::default());
    let app = hub_app::HubApp::open(Some(directory.path())).unwrap();
    let entry = source(44);
    *owner.trusted.lock().unwrap() = CatalogSources::new(vec![entry.clone()]).unwrap();
    let setting = MailboxSetting::Custom {
        sources: CatalogSources::new(vec![entry.clone(), entry.clone()]).unwrap(),
    };
    let load = catalog::compile(&owner.trusted_sources(&app, &setting).unwrap()).unwrap();
    assert!(load.catalog.pin(entry.store_id).is_none());
    assert_eq!(load.issues.len(), 1);
}

#[cfg(windows)]
#[tokio::test]
async fn legacy_settings_cannot_select_a_new_provider_without_checks_and_typed_confirmation() {
    let mailbox = super::super::mailbox_test_support::Mailbox::new().await;
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(crate::network::DesktopNetworkConfig::local()),
    )
    .unwrap();
    state.create_account().await.unwrap();
    mailbox.configure(&state).await;
    state.start_network().await.unwrap();
    state.prepare_friend_invite().await.unwrap();
    mailbox.wait_published(&state).await;
    let old = state
        .app
        .mailbox_catalog()
        .unwrap()
        .stores()
        .map(|s| s.pin().store_id())
        .collect::<Vec<_>>();
    let custom = source(44);
    let before = state.mailbox_settings().await.unwrap();
    let result = state
        .set_mailbox_settings(MailboxSetting::Custom {
            sources: CatalogSources::new(vec![custom.clone()]).unwrap(),
        })
        .await;
    assert!(matches!(
        result,
        Err(DesktopStateError::MailboxSettingsInUse)
    ));
    assert_eq!(
        state.mailbox_settings().await.unwrap().configured_stores,
        before.configured_stores
    );
    let catalog = state.app.mailbox_catalog().unwrap();
    assert!(old.iter().all(|store| catalog.pin(*store).is_some()));
    let reopened = DesktopMailboxSettings::open(directory.path(), CatalogSources::default());
    let saved = catalog::compile(
        &reopened
            .trusted_sources(&state.app, &reopened.choice())
            .unwrap(),
    )
    .unwrap();
    assert!(old.iter().all(|store| saved.catalog.pin(*store).is_some()));
    assert!(
        reopened
            .selected(&reopened.choice())
            .iter()
            .all(|source| old.contains(&source.store_id))
    );
    state.shutdown_network().await;
    mailbox.shutdown().await;
}

#[cfg(windows)]
#[tokio::test]
async fn settings_refuse_removing_a_root_bound_store_and_keep_its_saved_pin() {
    let mailbox = super::super::mailbox_test_support::Mailbox::new().await;
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(crate::network::DesktopNetworkConfig::local()),
    )
    .unwrap();
    state.create_account().await.unwrap();
    mailbox.configure(&state).await;
    state.start_network().await.unwrap();
    state.prepare_friend_invite().await.unwrap();
    mailbox.wait_published(&state).await;
    let before = state.mailbox_settings().await.unwrap();
    assert!(!before.configured_stores.is_empty());
    let account = state
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    assert!(
        !state
            .app
            .store()
            .mailbox()
            .owned_store_headers(account)
            .unwrap()
            .stores
            .is_empty()
    );
    assert!(matches!(
        state.set_mailbox_settings(MailboxSetting::Operator).await,
        Err(DesktopStateError::MailboxSettingsInUse)
    ));
    assert_eq!(
        state.mailbox_settings().await.unwrap().configured_stores,
        before.configured_stores
    );
    assert!(matches!(
        read_setting(&directory.path().join(SETTINGS_FILE)).unwrap(),
        MailboxSetting::Custom { .. }
    ));
    state.shutdown_network().await;
    mailbox.shutdown().await;
}

#[tokio::test]
async fn missing_catalog_keeps_configuration_empty_without_an_embedded_service() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let settings = state.mailbox_settings().await.unwrap();
    assert_eq!(settings.choice, "operator");
    assert_eq!(settings.status, MailboxConfigurationStatus::MissingCatalog);
    assert!(!settings.operator_available);
    assert!(settings.configured_stores.is_empty());
    assert_eq!(state.app.mailbox_catalog().unwrap().stores().count(), 0);
    assert!(!directory.path().join("embedded-mailbox").exists());
}

#[tokio::test]
async fn explicit_catalog_persists_and_reopens_with_identical_pins_and_signed_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let item = source(44);
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let settings = state
        .set_mailbox_settings(MailboxSetting::Custom {
            sources: CatalogSources::new(vec![item.clone()]).unwrap(),
        })
        .await
        .unwrap();
    assert_eq!(
        settings.configured_stores,
        vec![encode_id(item.store_id.as_bytes())]
    );
    assert!(settings.unavailable_stores.is_empty());
    drop(state);
    let state = reopen(directory.path(), CatalogSources::default()).await;
    let catalog = state.app.mailbox_catalog().unwrap();
    let held = catalog.get(item.store_id).unwrap();
    assert_eq!(held.pin().service_key(), item.service_key);
    assert_eq!(held.exact().as_bytes(), item.catalog_entry.as_bytes());
    assert!(state.app.store().local_identity().unwrap().is_none());
}

#[tokio::test]
async fn malformed_or_multiple_custom_sources_cannot_partially_select_a_provider() {
    let directory = tempfile::tempdir().unwrap();
    let mut future = source(45);
    future.catalog_entry = serde_json::from_value(serde_json::json!([0])).unwrap();
    let healthy = source(46);
    let mut state = DesktopState::open(Some(directory.path())).unwrap();
    state.mailbox_settings = DesktopMailboxSettings::open(
        directory.path(),
        CatalogSources::new(vec![source(47)]).unwrap(),
    );
    let result = state
        .set_mailbox_settings(MailboxSetting::Custom {
            sources: CatalogSources::new(vec![future.clone(), healthy.clone()]).unwrap(),
        })
        .await;
    assert!(matches!(
        result,
        Err(DesktopStateError::MailboxSettingsUnavailable)
    ));
    assert!(matches!(
        state.mailbox_settings.choice(),
        MailboxSetting::Operator
    ));
    let settings = state
        .set_mailbox_settings(MailboxSetting::Operator)
        .await
        .unwrap();
    assert!(settings.operator_available);
    assert_eq!(
        settings.configured_stores,
        vec![encode_id(source(47).store_id.as_bytes())]
    );
    assert!(
        state
            .app
            .mailbox_catalog()
            .unwrap()
            .pin(healthy.store_id)
            .is_none()
    );
    assert_eq!(
        state.app.mailbox_providers().unwrap(),
        vec![source(47).store_id]
    );
}

#[test]
fn bundled_catalog_decodes_and_operator_pins_win_a_custom_duplicate() {
    let bundled = bundled_catalog();
    let compiled = catalog::compile(bundled.as_slice()).unwrap();
    assert!(compiled.issues.is_empty());
    assert_eq!(
        BUNDLED_CATALOG,
        include_bytes!("../../../operator/mailbox-catalog.json")
    );
    let directory = tempfile::tempdir().unwrap();
    let operator = source(51);
    let settings = DesktopMailboxSettings::open(
        directory.path(),
        CatalogSources::new(vec![operator.clone()]).unwrap(),
    );
    let mut changed = operator.clone();
    changed.service_key = source(52).service_key;
    let sources = settings.sources(&MailboxSetting::Custom {
        sources: CatalogSources::new(vec![changed]).unwrap(),
    });
    assert_eq!(sources, vec![operator]);
    assert!(catalog::compile(&sources).unwrap().issues.is_empty());
}

#[tokio::test]
async fn failed_save_leaves_the_installed_catalog_and_choice_intact() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    std::fs::create_dir(directory.path().join(SETTINGS_FILE)).unwrap();
    assert!(matches!(
        state
            .set_mailbox_settings(MailboxSetting::Custom {
                sources: CatalogSources::new(vec![source(48)]).unwrap(),
            })
            .await,
        Err(DesktopStateError::MailboxSettingsUnavailable)
    ));
    assert!(matches!(
        state.mailbox_settings.choice(),
        MailboxSetting::Operator
    ));
    assert_eq!(state.app.mailbox_catalog().unwrap().stores().count(), 0);
}

#[cfg(windows)]
#[tokio::test]
async fn configured_sources_report_unfinished_account_setup_until_publication_confirms() {
    let mailbox = super::super::mailbox_test_support::Mailbox::new().await;
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(crate::network::DesktopNetworkConfig::local()),
    )
    .unwrap();
    state.create_account().await.unwrap();
    mailbox.configure(&state).await;
    assert_eq!(
        state.mailbox_settings().await.unwrap().status,
        MailboxConfigurationStatus::SetupPending
    );
    state.start_network().await.unwrap();
    state.prepare_friend_invite().await.unwrap();
    mailbox.wait_published(&state).await;
    assert_eq!(
        state.mailbox_settings().await.unwrap().status,
        MailboxConfigurationStatus::Configured
    );
    state.shutdown_network().await;
    mailbox.shutdown().await;
}

#[tokio::test]
async fn probes_are_single_flight_and_use_the_saved_mode_before_network_start() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(crate::network::DesktopNetworkConfig::local()),
    )
    .unwrap();
    let hold = state.mailbox_settings.probe.lock().await;
    assert_eq!(
        state.test_mailbox(source(41)).await.error,
        Some("unavailable")
    );
    drop(hold);
    assert_eq!(state.connection_privacy.mode(), EndpointMode::LocalOnly);
    assert_eq!(
        state.test_mailbox(source(41)).await.error,
        Some("unavailable")
    );
}

#[cfg(windows)]
#[tokio::test]
async fn a_locked_app_cannot_replace_pins_apply_a_server_link_or_start_a_probe() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(crate::network::DesktopNetworkConfig::local()),
    )
    .unwrap();
    state
        .create_account_with_password(Some("mailbox lock test".into()))
        .await
        .unwrap();
    state.app_lock().unwrap();
    assert!(matches!(
        state.set_mailbox_settings(MailboxSetting::Operator).await,
        Err(DesktopStateError::AppLock(
            super::super::app_lock::AppLockErrorKind::Locked
        ))
    ));
    assert!(matches!(
        state.apply_server_link("invalid").await,
        Err(DesktopStateError::AppLock(
            super::super::app_lock::AppLockErrorKind::Locked
        ))
    ));
    assert_eq!(
        state.test_mailbox(source(41)).await.error,
        Some("unavailable")
    );
    assert!(!state.mailbox_settings.path.exists());
    assert_eq!(state.app.mailbox_catalog().unwrap().stores().count(), 0);
}

/// Opens the way a real start does: the installed operator catalog, then the saved choice.
async fn reopen(directory: &std::path::Path, operator: CatalogSources) -> DesktopState {
    DesktopState::open_runtime_with_options(
        Some(directory),
        true,
        EndpointMode::LocalOnly,
        operator,
    )
    .await
    .expect("a saved mailbox choice never blocks the start")
}

fn ids(sources: &[MailboxCatalogSource]) -> Vec<String> {
    let mut ids = sources
        .iter()
        .map(|source| encode_id(source.store_id.as_bytes()))
        .collect::<Vec<_>>();
    ids.sort();
    ids
}

/// H7: each choice saves and the next start opens with the same providers.
#[tokio::test]
async fn every_mailbox_choice_survives_a_restart() {
    let operator = CatalogSources::new(vec![source(47)]).unwrap();
    let custom = CatalogSources::new(vec![source(44)]).unwrap();
    let cases = [
        ("operator", MailboxSetting::Operator, ids(&[source(47)])),
        (
            "custom",
            MailboxSetting::Custom {
                sources: custom.clone(),
            },
            ids(&[source(44)]),
        ),
        (
            "mixed",
            MailboxSetting::Mixed {
                sources: custom.clone(),
            },
            ids(&[source(44), source(47)]),
        ),
    ];
    for (code, setting, expected) in cases {
        let directory = tempfile::tempdir().unwrap();
        let state = reopen(directory.path(), operator.clone()).await;
        let saved = state.set_mailbox_settings(setting).await.unwrap();
        assert_eq!(saved.configured_stores, expected, "{code}");
        drop(state);
        for _ in 0..2 {
            let state = reopen(directory.path(), operator.clone()).await;
            let settings = state.mailbox_settings().await.unwrap();
            assert_eq!(settings.choice, code);
            assert_eq!(settings.configured_stores, expected, "{code}");
            assert_ne!(settings.status, MailboxConfigurationStatus::Unavailable);
        }
    }
}

/// H7 "off": no operator catalog and the default choice start with no mailbox, not a failure.
#[tokio::test]
async fn no_mailbox_survives_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let state = reopen(directory.path(), CatalogSources::default()).await;
    state
        .set_mailbox_settings(MailboxSetting::Operator)
        .await
        .unwrap();
    drop(state);
    let state = reopen(directory.path(), CatalogSources::default()).await;
    let settings = state.mailbox_settings().await.unwrap();
    assert_eq!(settings.choice, "operator");
    assert_eq!(settings.status, MailboxConfigurationStatus::MissingCatalog);
    assert!(settings.configured_stores.is_empty());
}

/// H7: a saved Mixed choice whose operator half is gone opens with the mailbox unavailable, and
/// saving a working choice clears it.
#[tokio::test]
async fn mixed_without_an_operator_catalog_starts_with_the_mailbox_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let operator = CatalogSources::new(vec![source(47)]).unwrap();
    let custom = CatalogSources::new(vec![source(44)]).unwrap();
    let state = reopen(directory.path(), operator).await;
    state
        .set_mailbox_settings(MailboxSetting::Mixed {
            sources: custom.clone(),
        })
        .await
        .unwrap();
    drop(state);
    let state = reopen(directory.path(), CatalogSources::default()).await;
    let settings = state.mailbox_settings().await.unwrap();
    assert_eq!(settings.choice, "mixed");
    assert_eq!(settings.status, MailboxConfigurationStatus::Unavailable);
    assert_eq!(
        settings.delivery_health,
        hub_app::DeliveryHealth::Unavailable
    );
    let settings = state
        .set_mailbox_settings(MailboxSetting::Custom { sources: custom })
        .await
        .unwrap();
    assert_ne!(settings.status, MailboxConfigurationStatus::Unavailable);
    assert_eq!(settings.configured_stores, ids(&[source(44)]));
}

/// D04 (never-brick): an operator catalog with more than two stores, or with one entry that
/// does not validate, must not leave the default mailbox unavailable for every user. The
/// default choice takes the first two usable operator stores in catalog order.
#[tokio::test]
async fn a_larger_or_partly_broken_operator_catalog_keeps_the_default_mailbox() {
    let mut broken = source(46);
    broken.service_key =
        hub_crypto::mailbox::MailboxSigningKey::from_seed([99; 32].into()).public_key();
    let operator = CatalogSources::new(vec![broken, source(47), source(48), source(49)]).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let state = reopen(directory.path(), operator.clone()).await;
    let settings = state.mailbox_settings().await.unwrap();
    assert_eq!(settings.choice, "operator");
    assert_ne!(settings.status, MailboxConfigurationStatus::Unavailable);
    let mut providers = state.app.mailbox_providers().unwrap();
    providers.sort();
    let mut expected = vec![source(47).store_id, source(48).store_id];
    expected.sort();
    assert_eq!(providers, expected);
    // Saving the default again works too.
    state
        .set_mailbox_settings(MailboxSetting::Operator)
        .await
        .unwrap();
}
