//! A late slot's attended re-approval changes neither discovery epochs nor kind-2 records.
use super::scripted::Host;
use super::*;
#[tokio::test]
async fn reapproving_a_named_store_for_a_late_active_device_keeps_the_pair_and_selection() {
    let host = Host::pair().await;
    let (_directory, app, node) = host.account().await;
    let account = node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(ACCOUNT_PASSWORD),
            now,
        )
        .unwrap();
    let late = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let current = app.current_manifest_authority(account).unwrap();
    let authorization = root
        .root()
        .authorize_device(
            &late,
            hub_core::ids::IrohEndpointId::from_bytes([244; 32]),
            hub_core::governance::GovernanceRefs::new(
                current
                    .manifest()
                    .id_body
                    .governance_heads
                    .clone()
                    .into_inner(),
            )
            .unwrap(),
            1,
        )
        .unwrap();
    super::union::install(&app, account, authorization);
    settle(&app, &node).await;
    let selected = locator(&app);
    let before = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    let pending = crate::mailbox::enrollment::begin_store_enrollment(
        &app,
        &root,
        node.endpoint(),
        &node.shared_signing_device(),
        host.service.store_id(),
        now,
    )
    .await
    .unwrap();
    assert!(pending.missing.as_slice().contains(&late.device_id()));
    let proof = late
        .mailbox_enrollment_signer()
        .propose(account, &pending.certificate.decode().unwrap())
        .unwrap();
    app.store()
        .mailbox()
        .record_enrollment_proposal(account, proof)
        .unwrap();
    assert!(
        crate::mailbox::enrollment::complete_store_enrollment(
            &app,
            &root,
            host.service.store_id(),
            now
        )
        .unwrap()
    );
    let after = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    assert_eq!(before.authority_epoch, after.authority_epoch);
    assert_eq!(before.request_epoch, after.request_epoch);
    assert!(before.root_bootstrap == after.root_bootstrap);
    assert!(locator(&app) == selected);
    host.script.lock().unwrap().puts.clear();
    let report = turn(&app, &node).await;
    assert_eq!(report.published, 2);
    assert_eq!(report.authority_pages, 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert!(locator(&app) == selected);
    let roster = app
        .store()
        .mailbox()
        .store_control(account, host.service.store_id())
        .unwrap()
        .unwrap()
        .roster
        .decode()
        .unwrap();
    let key = late
        .derive_mailbox_slot(roster.store_id, roster.allocation)
        .unwrap()
        .public_key()
        .into_bytes();
    assert!(
        roster
            .slots
            .as_slice()
            .iter()
            .any(|slot| slot.decode().unwrap().slot_key == key)
    );
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
