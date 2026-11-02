//! A root-approved access change re-seals the same signed stream once per route.
use super::scripted::Host;
use super::*;
pub(super) fn rotate(app: &HubApp, root: &hub_crypto::RootVaultSession) {
    let account = root.root().account_id();
    let mut state = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    let sources = state
        .own_authority
        .decode()
        .unwrap()
        .routes
        .as_slice()
        .iter()
        .map(|route| {
            let route = route.decode().unwrap();
            crate::mailbox::discovery_binding::DiscoverySource {
                introduction: route.store,
                ext: route.ext,
            }
        })
        .collect();
    state.ext.key_epoch = Some(state.ext.key_epoch(state.authority_epoch) + 1);
    state.authority_epoch += 1;
    state.request_epoch += 1;
    state.publisher_revision += 1;
    let secret = hub_crypto::mailbox::MailboxSecret::from_bytes(state.mrs.into());
    let binding = crate::mailbox::discovery_binding::compose(
        &secret,
        &secret,
        state.authority_epoch,
        state.ext.key_epoch(state.authority_epoch),
        state.request_epoch,
        state.rosters.as_slice(),
        sources,
        state.grants.as_slice().to_vec(),
    )
    .unwrap();
    state.own_authority = CanonicalBytes::from_value(&binding.authority).unwrap();
    state.root_bootstrap = CanonicalBytes::from_value(
        &root
            .root()
            .sign_mailbox_request_bootstrap(binding.bootstrap)
            .unwrap(),
    )
    .unwrap();
    state.grants = binding.grants;
    let catalog = app.mailbox_catalog().unwrap();
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_image(account, state, |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })
        .unwrap();
    app.store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
}
#[tokio::test]
async fn changed_access_reseals_canonical_bytes_once_and_keeps_support_and_restart_quiet() {
    let host = Host::pair().await;
    let (directory, app, node) = host.account().await;
    let account = node.identity().account_id();
    let before = locator(&app).decode().unwrap();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(ACCOUNT_PASSWORD),
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap();
    rotate(&app, &root);
    host.script.lock().unwrap().puts.clear();
    settle(&app, &node).await;
    let after = locator(&app).decode().unwrap();
    assert_ne!(before.seal_key, after.seal_key);
    assert_eq!(before.plaintext_hash, after.plaintext_hash);
    assert_eq!(before.manifest_id, after.manifest_id);
    for (before, after) in before.routes.as_slice().iter().zip(after.routes.as_slice()) {
        assert_ne!(
            before.decode().unwrap().record_id,
            after.decode().unwrap().record_id
        );
    }
    assert_eq!(host.script.lock().unwrap().puts.len(), 1);
    for _ in 0..10 {
        let report = turn(&app, &node).await;
        assert_eq!(report.authority_pages, 0);
        assert_eq!(
            report.recovered, 2,
            "selection does not skip recovery support"
        );
    }
    let proof = crate::mailbox::send::materialize::authority_template(
        app.store(),
        &node.shared_signing_device(),
        account,
        hub_core::ids::ManifestId::from_bytes(after.manifest_id),
        |store| {
            app.mailbox_catalog()
                .unwrap()
                .pin(store)
                .map(|pin| pin.service_key())
        },
    )
    .unwrap();
    assert!(proof.account.decode().unwrap() == after);
    let (app, node) = super::crash::reopen(app, node, directory.path(), &host).await;
    assert_eq!(turn(&app, &node).await.authority_pages, 0);
    assert_eq!(host.script.lock().unwrap().puts.len(), 1);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn stale_epoch_never_puts_and_learning_access_unions_before_adoption() {
    let host = Host::pair().await;
    let (_directory, app, node) = host.account().await;
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    let (_sibling_directory, sibling, _) =
        crate::paired_account_test_support::join(&app, &password).await;
    settle(&app, &node).await;
    host.configure(&sibling);
    let sibling_node = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(sibling_node.endpoint());
    settle(&sibling, &sibling_node).await;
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
    let extra = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let operation = root
        .root()
        .authorize_device(
            &extra,
            hub_core::ids::IrohEndpointId::from_bytes([244; 32]),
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
    super::union::install(&app, account, operation.clone());
    rotate(&app, &root);
    settle(&app, &node).await;
    let current = super::union::hashes(&app, &node).await;
    host.script.lock().unwrap().puts.clear();
    for _ in 0..3 {
        let report = turn(&sibling, &sibling_node).await;
        assert_eq!(report.published, 0);
        assert!(!report.authority_changed);
        assert!(report.owner_sync_needed);
        assert!(host.script.lock().unwrap().puts.is_empty());
        assert_eq!(super::union::hashes(&app, &node).await, current);
    }
    let catalog = sibling.mailbox_catalog().unwrap();
    let prepared = sibling
        .store()
        .mailbox()
        .prepare_control_image(
            account,
            app.store()
                .mailbox()
                .current_sync_state(account)
                .unwrap()
                .unwrap(),
            |store| catalog.pin(store).map(|pin| pin.service_key()),
        )
        .unwrap();
    sibling
        .store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
    let report = turn(&sibling, &sibling_node).await;
    assert!(report.authority_changed);
    assert_eq!(report.authority_pages, 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert_eq!(super::union::hashes(&app, &node).await, current);
    assert!(
        sibling
            .current_manifest_authority(account)
            .unwrap()
            .operations()
            .contains(&operation)
    );
    assert!(
        sibling
            .store()
            .mailbox()
            .load_control_authority(account, account)
            .unwrap()
            .unwrap()
            .operations()
            .contains(&operation)
    );
    let report = turn(&sibling, &sibling_node).await;
    assert_eq!(report.published, 2);
    assert_eq!(report.authority_pages, 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert!(locator(&app) == locator(&sibling));
    app.mailbox_resources.close_from(node.endpoint().id());
    sibling
        .mailbox_resources
        .close_from(sibling_node.endpoint().id());
    node.shutdown().await;
    sibling_node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_newer_roster_does_not_block_local_adoption_of_fully_validated_current_authority() {
    let host = Host::pair().await;
    let (_directory, root, root_node) = host.account().await;
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    let (_sibling_directory, sibling, _) =
        crate::paired_account_test_support::join(&root, &password).await;
    settle(&root, &root_node).await;
    host.configure(&sibling);
    let node = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(node.endpoint());
    settle(&sibling, &node).await;
    let (_third_directory, third, _) =
        crate::paired_account_test_support::join(&root, &password).await;
    drop(third);
    settle(&root, &root_node).await;
    let selected = locator(&root);
    root.mailbox_resources.close_from(root_node.endpoint().id());
    root_node.shutdown().await;
    host.script.lock().unwrap().puts.clear();
    let union = turn(&sibling, &node).await;
    assert!(union.authority_changed);
    assert!(
        sibling
            .cached_current_authority(node.identity().account_id())
            .unwrap()
            .is_some()
    );
    let root_identity = root.store().local_identity().unwrap().unwrap();
    sibling
        .authorize_sync_peer(
            root_identity.account_id(),
            root_identity.device_id(),
            root_identity.device_generation(),
            root_identity.iroh_endpoint_id(),
        )
        .unwrap();
    assert_eq!(union.published, 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    let adopted = turn(&sibling, &node).await;
    assert!(adopted.owner_sync_needed);
    assert_eq!(adopted.published, 2);
    assert_eq!(adopted.authority_pages, 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert!(locator(&sibling) == selected);
    sibling.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

pub(super) async fn assert_rotated_page(
    host: &Host,
    app: &HubApp,
    node: &LocalDeviceNode,
    old_key: [u8; 32],
) {
    let response = host.current(app, node).await;
    let head = response.head.decode().unwrap();
    let context = hub_crypto::mailbox::RecordPageContext {
        store: host.service.store_id(),
        record_id: &head.record_id,
        index: 0,
        count: head.page_count,
        plaintext_hash: &head.plaintext_hash,
    };
    let new_key = locator(app).decode().unwrap().seal_key;
    assert!(
        hub_crypto::mailbox::open_authority_page(&new_key, &context, response.page.as_slice())
            .is_ok()
    );
    assert!(matches!(
        hub_crypto::mailbox::open_authority_page(&old_key, &context, response.page.as_slice()),
        Err(hub_crypto::CryptoError::MailboxOpenFailed)
    ));
    let mut tampered = response.page.as_slice().to_vec();
    tampered[24] ^= 1;
    assert!(matches!(
        hub_crypto::mailbox::open_authority_page(&new_key, &context, &tampered),
        Err(hub_crypto::CryptoError::MailboxOpenFailed)
    ));
}
