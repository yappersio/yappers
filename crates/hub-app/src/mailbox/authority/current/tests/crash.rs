//! Real activation with a lost reply is resolved from exact store evidence after reopening.
use super::scripted::{Fault, Host};
use super::*;

pub(super) async fn reopen(
    app: Arc<HubApp>,
    node: LocalDeviceNode,
    path: &std::path::Path,
    host: &Host,
) -> (Arc<HubApp>, LocalDeviceNode) {
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    let weak = Arc::downgrade(&app);
    drop(app);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while weak.strong_count() > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let app = Arc::new(HubApp::open(Some(path)).unwrap());
    host.configure(&app);
    let node = app
        .unlock_local_device_password(
            &VaultPassword::new(ACCOUNT_PASSWORD),
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(node.endpoint());
    (app, node)
}

#[tokio::test]
async fn lost_activation_reply_reopens_the_same_record_without_a_replacement_put() {
    let host = Host::new().await;
    let (directory, app, node) = host.account().await;
    let (_paired, sibling, _) =
        crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    drop(sibling);
    {
        let mut script = host.script.lock().unwrap();
        script.puts.clear();
        script.fault = Fault::AfterPut;
    }
    let report = turn(&app, &node).await;
    assert_eq!(report.published, 0);
    let exact = host.script.lock().unwrap().puts.first().unwrap().clone();
    let record = exact.head.decode().unwrap().record_id;
    let (app, node) = reopen(app, node, directory.path(), &host).await;
    let report = turn(&app, &node).await;
    assert_eq!(report.published, 1);
    assert_eq!(report.authority_pages, 0);
    assert_eq!(host.script.lock().unwrap().puts.len(), 1);
    assert_eq!(
        locator(&app)
            .decode()
            .unwrap()
            .routes
            .as_slice()
            .first()
            .unwrap()
            .decode()
            .unwrap()
            .record_id,
        record
    );
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn uncertain_refusal_with_an_unchanged_pointer_retries_the_exact_candidate_bytes() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let (_paired, sibling, _) =
        crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    drop(sibling);
    {
        let mut script = host.script.lock().unwrap();
        script.puts.clear();
        script.fault = Fault::BeforePut;
    }
    assert_eq!(turn(&app, &node).await.published, 0);
    assert_eq!(turn(&app, &node).await.published, 1);
    {
        let script = host.script.lock().unwrap();
        assert_eq!(script.puts.len(), 2);
        let first = hub_core::codec::encode_canonical_body(&script.puts[0]).unwrap();
        let second = hub_core::codec::encode_canonical_body(&script.puts[1]).unwrap();
        assert!(first == second);
    }
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_lying_not_found_selector_cannot_move_authority_or_replace_on_conflict() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let before = host.current(&app, &node).await;
    let selected = locator(&app);
    {
        let mut script = host.script.lock().unwrap();
        script.puts.clear();
        script.fault = Fault::Current(None);
    }
    for _ in 0..3 {
        assert_eq!(turn(&app, &node).await.published, 0);
    }
    {
        let mut script = host.script.lock().unwrap();
        assert_eq!(script.puts.len(), 3);
        let first = hub_core::codec::encode_canonical_body(&script.puts[0]).unwrap();
        for retry in &script.puts[1..] {
            assert!(hub_core::codec::encode_canonical_body(retry).unwrap() == first);
        }
        script.fault = Fault::Pass;
    }
    assert!(locator(&app) == selected);
    assert!(host.current(&app, &node).await.head == before.head);
    let recovered = turn(&app, &node).await;
    assert_eq!(recovered.published, 1);
    assert_eq!(recovered.authority_pages, 0);
    assert!(locator(&app) == selected);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn corrupted_selector_ciphertext_never_causes_a_superseding_put_or_authority_change() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let account = node.identity().account_id();
    let before = app
        .store()
        .mailbox()
        .load_control_authority(account, account)
        .unwrap()
        .unwrap()
        .fingerprint();
    let selected = locator(&app);
    let mut corrupted = host.current(&app, &node).await;
    let mut page = corrupted.page.as_slice().to_vec();
    page[0] ^= 1;
    corrupted.page = hub_core::bounded::BoundedBytes::new(page).unwrap();
    {
        let mut script = host.script.lock().unwrap();
        script.puts.clear();
        script.fault = Fault::Current(Some(corrupted));
    }
    let report = turn(&app, &node).await;
    assert_eq!(report.published, 0);
    assert!(!report.authority_changed);
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert!(locator(&app) == selected);
    assert_eq!(
        app.store()
            .mailbox()
            .load_control_authority(account, account)
            .unwrap()
            .unwrap()
            .fingerprint(),
        before
    );
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn an_unconfirmed_locator_then_authorize_activate_does_not_strand_the_cas() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let account = node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let device = node.shared_signing_device();
    let card = node.prepare_local_hub_card(&app, now).unwrap();
    let snapshot = materialize::fresh(app.store(), &device, card.card()).unwrap();
    let target = materialize::targets(app.store(), &device, card.card(), now)
        .unwrap()
        .remove(0);
    let current = host.current(&app, &node).await;
    let pending = target
        .persist(
            app.store(),
            &device,
            &snapshot,
            Some(&current.head.decode().unwrap()),
            now,
        )
        .unwrap();
    assert!(!pending.published());
    let mut image = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    let mut unconfirmed = image.own_authority.decode().unwrap();
    let mut route = unconfirmed.routes.as_slice()[0].decode().unwrap();
    route.record_id = pending.head().decode().unwrap().record_id;
    unconfirmed.routes =
        hub_core::bounded::BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()])
            .unwrap();
    image.own_authority = CanonicalBytes::from_value(&unconfirmed).unwrap();
    image.publisher_revision += 1;
    let catalog = app.mailbox_catalog().unwrap();
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_image(account, image, |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })
        .unwrap();
    app.store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
    let (_paired, sibling, _) =
        crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    drop(sibling);
    let mut complete = false;
    for _ in 0..8 {
        let now = hub_core::time::unix_now_ms_saturating();
        let card = node.prepare_local_hub_card(&app, now).unwrap();
        if let Ok(report) = app
            .publish_prepared_authority(node.identity(), node.endpoint(), &device, &card, now)
            .await
            && report.published == 1
        {
            complete = true;
            break;
        }
    }
    assert!(complete);
    assert_ne!(
        locator(&app).decode().unwrap().routes.as_slice()[0]
            .decode()
            .unwrap()
            .record_id,
        pending.head().decode().unwrap().record_id
    );
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn max_selector_counter_is_route_local_and_the_other_store_completes() {
    let host = Host::pair().await;
    let (_directory, app, node) = host.account().await;
    let mut older = host.current(&app, &node).await;
    let (_paired, sibling, _) =
        crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    drop(sibling);
    let mut head = older.head.decode().unwrap();
    head.revision = u64::MAX;
    older.head = CanonicalBytes::from_value(&head).unwrap();
    {
        let mut script = host.script.lock().unwrap();
        script.puts.clear();
        script.fault = Fault::Current(Some(older));
    }
    let report = turn(&app, &node).await;
    assert_eq!(report.stores, 2);
    assert_eq!(report.published, 1);
    assert!(!report.authority_changed);
    assert!(host.script.lock().unwrap().puts.is_empty());
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
