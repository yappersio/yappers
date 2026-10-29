//! Current desktop configuration persists exact sources without manufacturing account readiness.
use super::*;
use catalog_tests::source;

#[tokio::test]
async fn missing_catalog_keeps_configuration_empty_without_an_embedded_service() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let settings = state.mailbox_settings().await.unwrap();
    assert_eq!(settings.choice, "operator");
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
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let catalog = state.app.mailbox_catalog().unwrap();
    let held = catalog.get(item.store_id).unwrap();
    assert_eq!(held.pin().service_key(), item.service_key);
    assert_eq!(held.exact().as_bytes(), item.catalog_entry.as_bytes());
    assert!(state.app.store().local_identity().unwrap().is_none());
}

#[tokio::test]
async fn future_source_is_retained_and_isolated_and_operator_selection_replaces_configuration() {
    let directory = tempfile::tempdir().unwrap();
    let mut future = source(45);
    future.catalog_entry = serde_json::from_value(serde_json::json!([0])).unwrap();
    let healthy = source(46);
    let mut state = DesktopState::open(Some(directory.path())).unwrap();
    state.mailbox_settings = DesktopMailboxSettings::open(
        directory.path(),
        CatalogSources::new(vec![source(47)]).unwrap(),
    );
    let settings = state
        .set_mailbox_settings(MailboxSetting::Custom {
            sources: CatalogSources::new(vec![future.clone(), healthy.clone()]).unwrap(),
        })
        .await
        .unwrap();
    assert_eq!(
        settings.configured_stores,
        vec![encode_id(healthy.store_id.as_bytes())]
    );
    assert_eq!(
        settings.unavailable_stores,
        vec![encode_id(future.store_id.as_bytes())]
    );
    let saved = read_setting(&directory.path().join(SETTINGS_FILE)).unwrap();
    assert!(
        state
            .mailbox_settings
            .sources(&saved)
            .first()
            .unwrap()
            .catalog_entry
            == future.catalog_entry
    );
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
