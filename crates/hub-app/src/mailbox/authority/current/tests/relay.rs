//! A sibling fills an empty second store using the offline publisher's exact signed stream.
use super::scripted::Host;
use super::*;
#[tokio::test]
async fn sibling_relays_exact_first_store_plaintext_to_an_empty_second_store() {
    let host = Host::pair().await;
    let (_directory, app, node, root) = crate::service_test_support::fresh_account().await;
    host.configure(&app);
    host.lookup(node.endpoint());
    let now = hub_core::time::unix_now_ms_saturating();
    crate::mailbox::initial_setup::initialize(&app, &root, &node, now)
        .await
        .unwrap();
    let (_sibling_directory, sibling, _) =
        crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    let device = node.shared_signing_device();
    let card = node.prepare_local_hub_card(&app, now).unwrap();
    let snapshot = Arc::new(materialize::fresh(app.store(), &device, card.card()).unwrap());
    let bytes = hub_core::codec::encode_canonical_body(snapshot.start()).unwrap();
    let hash = snapshot.plaintext_hash().unwrap();
    let resources = app
        .mailbox_resources
        .get(node.identity().account_id())
        .unwrap();
    let mut opportunity = resources.fetch.begin().unwrap();
    let (_, routes, _, _) = routes::gather(
        &app.shared_store(),
        &app.mailbox_catalog().unwrap(),
        &resources,
        node.endpoint(),
        &device,
        materialize::targets(app.store(), &device, card.card(), now).unwrap(),
        &mut opportunity,
        now,
    )
    .await
    .unwrap();
    assert_eq!(routes.len(), 2);
    assert!(routes.iter().all(|route| route.current.is_none()));
    let mut routes = routes.into_iter();
    let first = reconcile::publish_route(
        &app.shared_store(),
        &resources,
        &mut opportunity,
        &device,
        routes.next().unwrap(),
        Arc::clone(&snapshot),
        now,
    )
    .await
    .unwrap();
    assert!(first.0.is_some());
    drop(routes);
    drop(opportunity);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.configure(&sibling);
    let sibling_node = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(sibling_node.endpoint());
    let report = turn(&sibling, &sibling_node).await;
    assert_eq!(report.published, 2);
    assert_eq!(report.authority_pages, 1);
    let selected = locator(&sibling).decode().unwrap();
    assert_eq!(selected.plaintext_hash, hash);
    for route in selected.routes.as_slice() {
        let route = route.decode().unwrap();
        let service = route.store.decode().unwrap().store_id;
        let anchor = hub_store::mailbox::restore::publication_job(
            sibling_node.identity().account_id(),
            sibling_node.identity().device_id(),
            sibling_node.identity().device_generation(),
            service,
            hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
        );
        let row = sibling
            .store()
            .mailbox()
            .publication_for_record(
                sibling_node.identity().account_id(),
                anchor,
                route.record_id,
            )
            .unwrap()
            .unwrap();
        let copied = crate::mailbox::authority::frozen::read(sibling.store(), &row).unwrap();
        assert_eq!(
            hub_core::codec::encode_canonical_body(copied.start()).unwrap(),
            bytes
        );
    }
    for _ in 0..10 {
        assert_eq!(turn(&sibling, &sibling_node).await.authority_pages, 0);
    }
    sibling
        .mailbox_resources
        .close_from(sibling_node.endpoint().id());
    sibling_node.shutdown().await;
    host.shutdown().await;
}
