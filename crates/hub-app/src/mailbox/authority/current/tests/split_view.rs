//! Device-specific genuine split views keep sending available and each publication turn finite.
use super::{
    scripted::{Fault, Host},
    *,
};

#[tokio::test]
async fn split_views_preserve_each_valid_snapshot_until_the_complete_union_arrives() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    let (_paired, sibling, _) = crate::paired_account_test_support::join(&app, &password).await;
    host.configure(&sibling);
    let other = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(other.endpoint());
    assert_eq!(turn(&app, &node).await.published, 1);
    assert_eq!(turn(&sibling, &other).await.published, 1);
    let account = node.identity().account_id();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &password,
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap();
    let base = app.current_manifest_authority(account).unwrap();
    for (target, marker) in [(&app, 241), (&sibling, 242)] {
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let operation = root
            .root()
            .authorize_device(
                &device,
                hub_core::ids::IrohEndpointId::from_bytes([marker; 32]),
                hub_core::governance::GovernanceRefs::new(
                    base.manifest()
                        .id_body
                        .governance_heads
                        .clone()
                        .into_inner(),
                )
                .unwrap(),
                base.operations()
                    .iter()
                    .map(|op| op.unsigned.id_body.logical_height)
                    .max()
                    .unwrap()
                    + 1,
            )
            .unwrap();
        super::union::install(target, account, operation);
    }
    assert_eq!(turn(&app, &node).await.published, 1);
    let first = host.current(&app, &node).await;
    let stream = super::classification::stream(&sibling, &other, false, false);
    super::classification::install_stream(&host, &sibling, &other, None, &stream).await;
    let second = host.current(&sibling, &other).await;
    host.script.lock().unwrap().fault = Fault::PerDevice(vec![
        (*node.endpoint().id().as_bytes(), first),
        (*other.endpoint().id().as_bytes(), second),
    ]);
    for (target, device, marker) in [(&app, &node, 243), (&sibling, &other, 244)] {
        assert_eq!(turn(target, device).await.published, 1);
        let before = locator(target);
        let (_, key, stores) = super::packets::freeze_packet(target, device, marker);
        for _ in 0..4 {
            let (reads, puts) = {
                let script = host.script.lock().unwrap();
                (script.reads, script.puts.len())
            };
            let report = turn(target, device).await;
            assert!(!report.authority_changed);
            assert_eq!(report.published, 1);
            assert!(locator(target) == before);
            let script = host.script.lock().unwrap();
            assert!(script.reads - reads <= 8);
            assert!(script.puts.len() - puts <= 1);
        }
        for store in stores {
            target
                .store()
                .mailbox()
                .sealed_send_copy(key, store.store_id)
                .unwrap();
        }
    }
    host.script.lock().unwrap().fault = Fault::Pass;
    let merged = turn(&app, &node).await;
    assert!(merged.authority_changed);
    assert_eq!(merged.authority_pages, 0);
    app.mailbox_resources.close_from(node.endpoint().id());
    sibling.mailbox_resources.close_from(other.endpoint().id());
    node.shutdown().await;
    other.shutdown().await;
    host.shutdown().await;
}
