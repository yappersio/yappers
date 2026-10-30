//! Real governance changes and split reconciliation keep publication rows and download staging bounded.
use super::scripted::Host;
use super::*;
#[tokio::test]
async fn ten_governance_changes_and_three_splits_leave_at_most_eight_confirmations_and_one_candidate()
 {
    let host = Host::pair().await;
    let (_directory, app, node) = host.account().await;
    let account = node.identity().account_id();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(ACCOUNT_PASSWORD),
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap();
    let extra = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    for _ in 0..10 {
        let current = app.current_manifest_authority(account).unwrap();
        let operation = root
            .root()
            .authorize_device(
                &extra,
                hub_core::ids::IrohEndpointId::from_bytes([248; 32]),
                hub_core::governance::GovernanceRefs::new(
                    current
                        .manifest()
                        .id_body
                        .governance_heads
                        .clone()
                        .into_inner(),
                )
                .unwrap(),
                current
                    .operations()
                    .iter()
                    .map(|op| op.unsigned.id_body.logical_height)
                    .max()
                    .unwrap()
                    + 1,
            )
            .unwrap();
        super::union::install(&app, account, operation);
        assert_eq!(turn(&app, &node).await.published, 2);
    }
    for _ in 0..3 {
        split(&app, &node).await;
    }
    for route in locator(&app).decode().unwrap().routes.as_slice() {
        let service = route.decode().unwrap().store.decode().unwrap().store_id;
        let (confirmed, live, downloads) = hub_store::mailbox::test_support::publication_census(
            app.store(),
            account,
            node.identity().device_id(),
            node.identity().device_generation(),
            service,
        )
        .unwrap();
        assert!(confirmed <= 8);
        assert!(live <= 1);
        assert_eq!(downloads, 0);
    }
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
