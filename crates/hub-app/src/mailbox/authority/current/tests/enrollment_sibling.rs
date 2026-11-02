//! An offline sibling keeps existing access and learns the added source through kind-5 sync.
use super::scripted::Host;
use super::*;
#[tokio::test]
async fn offline_sibling_adopts_both_enrolled_routes_after_authenticated_kind_five_sync() {
    let host = Host::pair().await;
    let (_directory, app, node, root) = crate::service_test_support::fresh_account().await;
    host.configure(&app);
    host.lookup(node.endpoint());
    let entry = host.service.catalog_entry().unwrap();
    let catalog = hub_net::mailbox_catalog::MailboxCatalog::from_configuration(vec![(
        hub_net::mailbox_probe::StorePin::configured(entry.store_id, host.service.service_key()),
        CanonicalBytes::from_value(&entry).unwrap(),
    )])
    .unwrap()
    .catalog;
    app.configure_mailbox_catalog(catalog).unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    crate::mailbox::initial_setup::initialize(&app, &root, &node, now)
        .await
        .unwrap();
    let (_sibling_directory, sibling, sibling_keys) =
        crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    assert_eq!(turn(&app, &node).await.published, 1);
    host.configure(&sibling);
    let sibling_node = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(sibling_node.endpoint());
    assert_eq!(turn(&sibling, &sibling_node).await.published, 1);
    host.configure(&app);
    let new = app
        .mailbox_catalog()
        .unwrap()
        .stores()
        .map(|store| store.pin().store_id())
        .find(|store| *store != host.service.store_id())
        .unwrap();
    let pending = crate::mailbox::enrollment::begin_store_enrollment(
        &app,
        &root,
        node.endpoint(),
        &node.shared_signing_device(),
        new,
        now,
    )
    .await
    .unwrap();
    let batch = sibling_keys
        .mailbox_enrollment_signer()
        .propose(
            node.identity().account_id(),
            &pending.certificate.decode().unwrap(),
        )
        .unwrap();
    app.store()
        .mailbox()
        .record_enrollment_proposal(node.identity().account_id(), batch)
        .unwrap();
    sibling
        .mailbox_resources
        .close_from(sibling_node.endpoint().id());
    sibling_node.shutdown().await;
    assert!(crate::mailbox::enrollment::complete_store_enrollment(&app, &root, new, now).unwrap());
    settle(&app, &node).await;
    let expected = locator(&app);
    let sibling_node = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(sibling_node.endpoint());
    host.script.lock().unwrap().puts.clear();
    let report = turn(&sibling, &sibling_node).await;
    assert_eq!(report.stores, 1);
    assert_eq!(report.published, 1);
    assert_eq!(report.authority_pages, 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    let router = hub_net::HubRouterBuilder::new(node.endpoint().clone())
        .accept_handler(
            hub_net::HubProtocol::DeviceSync,
            crate::sync::DeviceSyncHandler::new(
                Arc::clone(&app),
                node.shared_signing_device(),
                crate::sync::DeviceSyncRuntimeConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let account = node.identity().account_id();
    let descriptor = crate::sync::AccountDocumentDescriptor::new(
        account,
        hub_core::governance::DocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            scope_id: hub_core::governance::derive_scope_id(
                &hub_core::governance::ScopeIdBody::account(account),
            )
            .unwrap(),
            document_kind: hub_core::wire::DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: app.account_core_target_generation(account).unwrap(),
        },
    )
    .unwrap();
    crate::sync::DeviceSyncClient::new(crate::sync::DeviceSyncRuntimeConfig::production())
        .sync_document(
            &sibling,
            sibling_node.endpoint(),
            crate::sync::DeviceSyncTarget::new(
                node.identity().device_id(),
                node.identity().device_generation(),
                router.endpoint().addr(),
            )
            .unwrap(),
            &sibling_keys,
            descriptor,
        )
        .await
        .unwrap();
    assert!(locator(&sibling) == expected);
    let report = turn(&sibling, &sibling_node).await;
    assert_eq!(report.published, 2);
    assert_eq!(report.authority_pages, 0);
    assert!(locator(&sibling) == expected);
    assert!(host.script.lock().unwrap().puts.is_empty());
    router.shutdown().await.unwrap();
    app.mailbox_resources.close_from(node.endpoint().id());
    sibling
        .mailbox_resources
        .close_from(sibling_node.endpoint().id());
    node.shutdown().await;
    sibling_node.shutdown().await;
    host.shutdown().await;
}
