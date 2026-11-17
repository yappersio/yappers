//! A real unchanged route still publishes newly issued exact grant decisions.
use super::*;
use crate::service_test_support::CurrentService;

#[tokio::test]
async fn a_new_grant_reconciles_even_when_the_signed_route_does_not_change() {
    let service = CurrentService::new(None).await;
    let (_directory, app, node) = service.account().await;
    let identity = node.identity();
    let device = node.shared_signing_device();
    let mut runtime = RoutePublicationRuntime::spawn(
        app.clone(),
        node.endpoint().clone(),
        identity,
        device.clone(),
    )
    .unwrap();
    let mut snapshots = runtime.subscribe();
    runtime.wait_startup().await.unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if snapshots
                .borrow()
                .is_some_and(|snapshot| snapshot.report.authority_published)
            {
                break;
            }
            snapshots.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let before = app
        .prepared_local_hub_card(hub_core::time::unix_now_ms_saturating())
        .unwrap()
        .unwrap();
    let before_revision = app
        .store()
        .mailbox()
        .own_control_revision(identity.account_id())
        .unwrap();
    let catalog = app.mailbox_catalog().unwrap();
    crate::mailbox::tickets::prepare_reply_grants(
        true,
        app.store(),
        identity.account_id(),
        hub_core::ids::AccountId::from_bytes([81; 32]),
        &device,
        |store| catalog.pin(store).map(|pin| pin.service_key()),
    )
    .unwrap();
    assert!(
        app.store()
            .mailbox()
            .own_control_revision(identity.account_id())
            .unwrap()
            > before_revision
    );
    runtime.wake().unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if snapshots.borrow().is_some_and(|snapshot| {
                snapshot.trigger == RoutePublicationTrigger::RouteReconcile
                    && snapshot.report.authority_published
                    && !snapshot.report.already_current
            }) {
                break;
            }
            snapshots.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let after = app
        .prepared_local_hub_card(hub_core::time::unix_now_ms_saturating())
        .unwrap()
        .unwrap();
    assert_eq!(before.card().unsigned.route, after.card().unsigned.route);
    runtime.shutdown().await.unwrap();
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    service.shutdown().await;
}
