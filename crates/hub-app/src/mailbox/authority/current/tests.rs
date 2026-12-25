//! Actual two-store publication turns converge without requiring the original signer online.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    HubApp, LocalDeviceNode,
    service_test_support::{ACCOUNT_PASSWORD, CurrentService},
};
use hub_core::{codec::CanonicalBytes, mailbox::authority::AuthorityLocator};
use hub_crypto::VaultPassword;
use hub_net::EndpointMode;
mod discovery;

fn locator(app: &HubApp) -> CanonicalBytes<AuthorityLocator, 1419> {
    let account = app.store().local_identity().unwrap().unwrap().account_id();
    app.store()
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap()
        .row()
        .own_authority
        .clone()
}
async fn turn(app: &HubApp, node: &LocalDeviceNode) -> AuthorityPublishReport {
    turn_at(app, node, hub_core::time::unix_now_ms_saturating()).await
}
async fn turn_at(app: &HubApp, node: &LocalDeviceNode, now: u64) -> AuthorityPublishReport {
    let card = node.prepare_local_hub_card(app, now).unwrap();
    app.publish_prepared_authority(
        node.identity(),
        node.endpoint(),
        &node.shared_signing_device(),
        &card,
        now,
    )
    .await
    .unwrap()
}
async fn settle(app: &HubApp, node: &LocalDeviceNode) {
    let expected = locator(app).decode().unwrap().routes.len();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let report = turn(app, node).await;
            assert!(!report.authority_changed);
            if report.published == expected {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("all authority routes confirmed");
}

/// Only a route this device did not hold before wakes account sync; the same sibling card read
/// again is `AlreadyCurrent` and must leave it asleep.
#[test]
fn only_an_inserted_or_updated_sibling_route_wakes_account_sync() {
    for (outcome, expected) in [
        (DeviceRouteInstallOutcome::Inserted, true),
        (DeviceRouteInstallOutcome::Updated, true),
        (DeviceRouteInstallOutcome::AlreadyCurrent, false),
        (DeviceRouteInstallOutcome::Expired, false),
        (DeviceRouteInstallOutcome::Conflicted, false),
    ] {
        assert_eq!(route_install_is_new(outcome), expected, "{outcome:?}");
    }
}

#[tokio::test]
async fn sibling_adopts_both_routes_and_pins_the_original_records_without_the_signer() {
    let service = CurrentService::pair().await;
    let (_root_dir, root, root_node) = service.account().await;
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    let (_sibling_dir, sibling, _) =
        crate::paired_account_test_support::join(&root, &password).await;
    // Pairing changed the complete authority; publish it once on the approving device.
    settle(&root, &root_node).await;
    let original = locator(&root);
    root.mailbox_resources.close_from(root_node.endpoint().id());
    root_node.shutdown().await;
    service.configure(&sibling);
    let node = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.lookup(node.endpoint());
    let wakes = sibling.subscribe_account_sync_wakes();
    let before_wake = *wakes.borrow();
    let report = turn(&sibling, &node).await;
    assert_eq!(report.published, 2);
    assert_eq!(report.authority_pages, 0);
    assert!(!report.authority_changed);
    assert!(
        *wakes.borrow() != before_wake,
        "adopting the sibling's route must wake account sync"
    );
    // The same sibling card read again admits nothing new, so the sync stays asleep.
    let after_adoption = *wakes.borrow();
    let report = turn(&sibling, &node).await;
    assert_eq!(report.published, 2);
    assert_eq!(report.authority_pages, 0);
    assert!(!report.authority_changed);
    assert_eq!(
        *wakes.borrow(),
        after_adoption,
        "an unchanged sibling route must not wake account sync"
    );
    assert!(locator(&sibling) == original);
    let account = node.identity().account_id();
    let proof = crate::mailbox::send::materialize::authority_template(
        sibling.store(),
        &node.shared_signing_device(),
        account,
        sibling
            .current_manifest_authority(account)
            .unwrap()
            .manifest()
            .manifest_id,
        |store| {
            sibling
                .mailbox_catalog()
                .unwrap()
                .pin(store)
                .map(|pin| pin.service_key())
        },
    )
    .unwrap();
    assert!(proof.account == original);
    for _ in 0..10 {
        let report = turn(&sibling, &node).await;
        assert_eq!(report.published, 2);
        assert_eq!(report.authority_pages, 0);
        assert!(!report.authority_changed);
    }
    sibling.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    let root_node = root
        .unlock_local_device_password(&password, hub_core::time::unix_now_ms_saturating())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.lookup(root_node.endpoint());
    let report = turn(&root, &root_node).await;
    assert_eq!(report.published, 2);
    assert_eq!(report.authority_pages, 0);
    assert!(!report.authority_changed);
    assert!(locator(&root) == original);
    root.mailbox_resources.close_from(root_node.endpoint().id());
    root_node.shutdown().await;
    service.shutdown().await;
}

#[tokio::test]
async fn split_signed_prefixes_canonicalise_once_and_keep_the_selected_start_bytes() {
    let service = CurrentService::pair().await;
    let (_directory, app, node) = service.account().await;
    split(&app, &node).await;
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    service.shutdown().await;
}
async fn split(app: &HubApp, node: &LocalDeviceNode) {
    let now = hub_core::time::unix_now_ms_saturating();
    let device = node.shared_signing_device();
    let prepared = node.prepare_local_hub_card(app, now).unwrap();
    let first = materialize::fresh(app.store(), &device, prepared.card()).unwrap();
    let mut card = prepared.card().unsigned.clone();
    card.rotation_epoch += 1;
    let card = device.sign_hub_card(card).unwrap();
    let second = materialize::fresh(app.store(), &device, &card).unwrap();
    let expected = if first.plaintext_hash().unwrap() < second.plaintext_hash().unwrap() {
        &first
    } else {
        &second
    };
    let expected_hash = expected.plaintext_hash().unwrap();
    let expected_start = hub_core::codec::encode_canonical_body(expected.start()).unwrap();
    let resources = app
        .mailbox_resources
        .get(node.identity().account_id())
        .unwrap();
    let catalog = app.mailbox_catalog().unwrap();
    let store = app.shared_store();
    let connections = AccountMailboxConnections::with_account_resources(
        node.identity().account_id(),
        Arc::clone(&store),
        Arc::clone(&device),
        catalog,
        &resources,
        false,
    );
    let mut opportunity = resources.fetch.begin().unwrap();
    let targets = materialize::targets(app.store(), &device, prepared.card(), now).unwrap();
    for (target, snapshot) in targets.into_iter().zip([first, second]) {
        let connection = connections
            .connect_configured_slot(
                opportunity.deadline(),
                &mut opportunity,
                node.endpoint(),
                target.service,
                None,
                now,
                &mut OsEntropy,
            )
            .await
            .unwrap();
        let current = connection
            .owned_record(
                &mut opportunity,
                hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
                None,
                0,
            )
            .await
            .unwrap();
        let candidate = target
            .persist(
                app.store(),
                &device,
                &snapshot,
                Some(&current.head.decode().unwrap()),
                now,
            )
            .unwrap();
        assert!(
            super::upload::turn(&store, &resources, &mut opportunity, &connection, candidate)
                .await
                .unwrap()
                .0
        );
    }
    drop(opportunity);
    let report = turn(app, node).await;
    assert_eq!(report.published, 2);
    assert_eq!(report.authority_pages, 1);
    assert!(!report.authority_changed);
    let selected = locator(app).decode().unwrap();
    assert_eq!(selected.plaintext_hash, expected_hash);
    for route in selected.routes.as_slice() {
        let route = route.decode().unwrap();
        let service = route.store.decode().unwrap().store_id;
        let anchor = hub_store::mailbox::restore::publication_job(
            node.identity().account_id(),
            device.device_id(),
            device.generation(),
            service,
            hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
        );
        let publication = app
            .store()
            .mailbox()
            .publication_for_record(node.identity().account_id(), anchor, route.record_id)
            .unwrap()
            .unwrap();
        let copied = crate::mailbox::authority::frozen::read(app.store(), &publication).unwrap();
        assert_eq!(
            hub_core::codec::encode_canonical_body(copied.start()).unwrap(),
            expected_start
        );
    }
    for _ in 0..10 {
        let report = turn(app, node).await;
        assert_eq!(report.published, 2);
        assert_eq!(report.authority_pages, 0);
    }
}

mod concurrent;

mod concurrent_signup;

mod crash;
mod scripted;

mod classification;

mod union;

mod access;

mod removal;

mod relay;

mod abandonment;

mod replay;

mod interrupted;

mod packets;

mod retention;

mod enrollment;

mod enrollment_sibling;
mod enrollment_slots;

mod split_view;

mod readers;

mod park;

mod sibling_grants;
