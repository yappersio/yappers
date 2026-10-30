//! Simultaneous current devices converge using only a bounded canonicalisation.
use super::*;
use hub_core::mailbox::{ids::StoreId, records::RecordKind};

async fn heads(app: &HubApp, node: &LocalDeviceNode) -> Vec<(StoreId, u64)> {
    let account = node.identity().account_id();
    let resources = app.mailbox_resources.get(account).unwrap();
    let connections = AccountMailboxConnections::with_account_resources(
        account,
        app.shared_store(),
        node.shared_signing_device(),
        app.mailbox_catalog().unwrap(),
        &resources,
        false,
    );
    let mut opportunity = resources.fetch.begin().unwrap();
    let mut heads = Vec::new();
    for route in locator(app).decode().unwrap().routes.as_slice() {
        let service = route.decode().unwrap().store.decode().unwrap().store_id;
        let connection = connections
            .connect_configured_slot(
                &mut opportunity,
                node.endpoint(),
                service,
                None,
                hub_core::time::unix_now_ms_saturating(),
                &mut OsEntropy,
            )
            .await
            .unwrap();
        let head = connection
            .owned_record(&mut opportunity, RecordKind::ACCOUNT_AUTHORITY, None, 0)
            .await
            .unwrap()
            .head
            .decode()
            .unwrap();
        heads.push((service, head.revision));
    }
    heads
}

#[tokio::test]
async fn simultaneous_publishers_converge_and_ten_further_turns_make_no_authority_puts() {
    let service = CurrentService::pair().await;
    let (_root_dir, root, root_node) = service.account().await;
    let (_sibling_dir, sibling, _) =
        crate::paired_account_test_support::join(&root, &VaultPassword::new(ACCOUNT_PASSWORD))
            .await;
    service.configure(&sibling);
    let node = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.lookup(node.endpoint());
    let before = heads(&root, &root_node).await;
    let mut now = hub_core::time::unix_now_ms_saturating();
    let mut puts = 0;
    let mut converged = false;
    for _ in 0..6 {
        let (a, b) = tokio::join!(
            turn_at(&root, &root_node, now),
            turn_at(&sibling, &node, now)
        );
        assert!(!a.authority_changed && !b.authority_changed);
        puts += a.authority_pages + b.authority_pages;
        if a.published == 2 && b.published == 2 && locator(&root) == locator(&sibling) {
            converged = true;
            break;
        }
        // Distinct unverified snapshot hashes retain the automatic minute throttle.
        now += 61_000;
    }
    assert!(converged);
    assert!(puts <= 3);
    let after = heads(&root, &root_node).await;
    let mut activated = 0;
    for ((store, before), (other, after)) in before.into_iter().zip(after) {
        assert_eq!(store, other);
        assert!(after <= before + 2);
        activated += after - before;
    }
    assert!(activated <= 3);
    for _ in 0..10 {
        let (a, b) = tokio::join!(
            turn_at(&root, &root_node, now),
            turn_at(&sibling, &node, now)
        );
        assert_eq!(a.published, 2);
        assert_eq!(b.published, 2);
        assert_eq!(a.authority_pages + b.authority_pages, 0);
        assert!(locator(&root) == locator(&sibling));
    }
    root.mailbox_resources.close_from(root_node.endpoint().id());
    sibling.mailbox_resources.close_from(node.endpoint().id());
    root_node.shutdown().await;
    node.shutdown().await;
    service.shutdown().await;
}
