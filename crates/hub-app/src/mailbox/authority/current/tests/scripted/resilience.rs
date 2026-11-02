//! Real authenticated setup/publication keeps healthy sources usable beside a silent service.
use super::*;
use std::time::Duration;

#[tokio::test]
async fn a_silent_signup_does_not_hold_account_network_startup() {
    let host = Host::new().await;
    host.script.lock().unwrap().fault = Fault::Silent;
    let (_directory, app, node, root) = crate::service_test_support::fresh_account().await;
    let account = node.identity().account_id();
    root.lock();
    node.shutdown().await;
    app.unlock_app_password(
        hub_crypto::VaultPassword::new(crate::service_test_support::ACCOUNT_PASSWORD),
        hub_core::time::unix_now_ms_saturating(),
    )
    .await
    .unwrap();
    host.configure(&app);
    let runtime = tokio::time::timeout(
        Duration::from_secs(3),
        crate::AccountNetworkRuntime::start(Arc::clone(&app), EndpointMode::LocalOnly),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        !app.store()
            .mailbox()
            .initial_setup(account)
            .unwrap()
            .unwrap()
            .completed
    );
    runtime.shutdown().await.unwrap();
    host.shutdown().await;
}

#[tokio::test]
async fn a_silent_second_signup_cannot_discard_the_first_stores_admission() {
    let mut host = Host::new().await;
    host.add_store(72).await;
    host.script.lock().unwrap().fault = Fault::Silent;
    let (_directory, app, node, root) = crate::service_test_support::fresh_account().await;
    host.configure(&app);
    host.lookup(node.endpoint());
    tokio::time::timeout(
        Duration::from_secs(8),
        crate::mailbox::initial_setup::initialize(
            &app,
            &root,
            &node,
            hub_core::time::unix_now_ms_saturating(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let account = node.identity().account_id();
    let headers = app.store().mailbox().owned_store_headers(account).unwrap();
    assert_eq!(headers.stores, vec![StoreId::from_bytes([72; 16])]);
    assert!(
        app.store()
            .mailbox()
            .initial_setup(account)
            .unwrap()
            .unwrap()
            .completed
    );
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_silent_second_source_leaves_time_to_confirm_a_healthy_publication() {
    let mut host = Host::new().await;
    host.add_store(72).await;
    let (_directory, app, node) = host.account().await;
    host.script.lock().unwrap().fault = Fault::Silent;
    let report = tokio::time::timeout(Duration::from_secs(8), super::super::turn(&app, &node))
        .await
        .unwrap();
    assert!(report.published > 0);
    assert_eq!(report.stores, 2);
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_silent_first_endpoint_cannot_starve_the_configured_healthy_endpoint() {
    let mut host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let endpoint = EndpointConfig::new(
        iroh::SecretKey::from_bytes(&[211; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let silent_addr = endpoint.addr();
    let silent = HubRouterBuilder::new(endpoint)
        .accept_handler(
            HubProtocol::Mailbox,
            MailboxHandler::new(Wrapped {
                service: Arc::clone(&host.service),
                script: Arc::new(Mutex::new(Script {
                    fault: Fault::Silent,
                    puts: Vec::new(),
                    reads: 0,
                })),
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let mut entry = host.service.catalog_entry().unwrap();
    let primary = entry.endpoints.as_slice()[0];
    entry.endpoints =
        hub_core::bounded::BoundedVec::new(vec![*silent_addr.id.as_bytes(), primary]).unwrap();
    let seed: [u8; 32] = std::fs::read(host._directory.path().join("service.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let signer = hub_crypto::mailbox::MailboxSigningKey::from_seed(seed.into());
    entry.signature = signer
        .sign_persistent(
            hub_crypto::mailbox::PersistentDomain::Catalog,
            &[],
            &entry.unsigned_bytes().unwrap(),
        )
        .unwrap();
    host.catalog = MailboxCatalog::from_configuration(vec![(
        StorePin::configured(entry.store_id, host.service.service_key()),
        CanonicalBytes::from_value(&entry).unwrap(),
    )])
    .unwrap()
    .catalog;
    assert!(
        host.catalog.get(entry.store_id).is_some(),
        "the test catalog is authenticated"
    );
    host.configure(&app);
    let lookup = iroh::address_lookup::memory::MemoryLookup::new();
    lookup.add_endpoint_info(silent_addr);
    node.endpoint().address_lookup().unwrap().add(lookup);
    let account = node.identity().account_id();
    let resources = app.mailbox_resources.get(account).unwrap();
    let connections = AccountMailboxConnections::with_account_resources(
        account,
        app.shared_store(),
        node.shared_signing_device(),
        Arc::new(host.catalog.clone()),
        &resources,
        false,
    );
    let mut opportunity = resources.fetch.begin().unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    let result = tokio::time::timeout_at(
        deadline,
        connections.connect_configured_slot(
            deadline,
            &mut opportunity,
            node.endpoint(),
            entry.store_id,
            None,
            hub_core::time::unix_now_ms_saturating(),
            &mut OsEntropy,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    drop(result);
    drop(opportunity);
    silent.shutdown().await.unwrap();
    node.shutdown().await;
    host.shutdown().await;
}
