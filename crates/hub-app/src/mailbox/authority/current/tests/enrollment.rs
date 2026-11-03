//! Additive enrollment preserves access; provider rollover rotates it.
use super::scripted::Host;
use super::*;

#[tokio::test]
async fn selecting_a_custom_store_rolls_over_a_full_pair_and_fetches_from_it() {
    let host = Host::triple().await;
    let (_directory, app, node) = host.account().await;
    let account = node.identity().account_id();
    let custom = host.extra.last().unwrap().0.service().store_id();
    assert_eq!(locator(&app).decode().unwrap().routes.len(), 2);
    let before = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    let catalog = app.mailbox_catalog().unwrap().as_ref().clone();
    app.configure_mailbox_providers(catalog, vec![custom])
        .unwrap();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(ACCOUNT_PASSWORD),
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap();
    app.replace_app_password_open_root(Some(root));
    crate::mailbox::enrollment::resume_foreground(
        &app,
        node.endpoint(),
        account,
        &node.shared_signing_device(),
    )
    .await
    .unwrap();
    let mut confirmed = false;
    for _ in 0..8 {
        if turn(&app, &node).await.complete() {
            confirmed = true;
            break;
        }
    }
    assert!(confirmed);
    let routes = locator(&app)
        .decode()
        .unwrap()
        .routes
        .into_inner()
        .iter()
        .map(|r| r.decode().unwrap().store.decode().unwrap().store_id)
        .collect::<Vec<_>>();
    assert_eq!(routes, vec![custom]);
    let after = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    assert!(after.authority_epoch > before.authority_epoch);
    assert_eq!(
        after.ext.key_epoch(after.authority_epoch),
        after.authority_epoch
    );
    assert_ne!(
        after.own_authority.decode().unwrap().seal_key,
        before.own_authority.decode().unwrap().seal_key
    );
    assert_eq!(
        app.mailbox_catalog().unwrap().stores().count(),
        3,
        "old pins support frozen work"
    );
    let mut fetch = crate::mailbox::account_fetch::AccountMailboxFetch::new(
        app.clone(),
        account,
        node.shared_signing_device(),
    );
    let mut visited = false;
    for _ in 0..3 {
        let report = fetch.opportunity(node.endpoint(), true).await.unwrap();
        assert_eq!(report.connected, report.selected.len());
        assert!(report.fetch.is_some());
        visited |= report.selected.contains(&custom);
    }
    assert!(
        visited,
        "receive must authenticate and scan the custom store"
    );
    assert!(matches!(
        app.check_mailbox_provider_change(&[hub_core::mailbox::ids::StoreId::from_bytes(
            [255; 16]
        )]),
        Err(MailboxError::StoreLimit)
    ));
    assert_eq!(app.mailbox_providers().unwrap(), vec![custom]);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
mod acceptance;
#[tokio::test]
async fn enrollment_preserves_existing_access_and_publishes_only_the_added_route() {
    let host = Host::pair().await;
    let (_directory, app, node, root) = single_source_account(&host).await;
    let now = hub_core::time::unix_now_ms_saturating();
    let push = crate::push_registration::PushNetwork {
        app: Arc::clone(&app),
        endpoint: node.endpoint().clone(),
        device: node.shared_signing_device(),
        account_id: node.identity().account_id(),
        poll: None,
    };
    let initial_selection = push.registration_selection().await.unwrap();
    let before = locator(&app).decode().unwrap();
    assert_eq!(before.routes.len(), 1);
    let (packet, old_key, old_tickets) = super::packets::freeze_packet(&app, &node, 231);
    let original_inner = app
        .store()
        .mailbox()
        .load_send(old_key)
        .unwrap()
        .unwrap()
        .inner
        .unwrap();
    let old_copy = app
        .store()
        .mailbox()
        .sealed_send_copy(old_key, old_tickets[0].store_id)
        .unwrap();
    let operations = app
        .current_manifest_authority(node.identity().account_id())
        .unwrap()
        .operations()
        .to_vec();
    host.configure(&app);
    let catalog = app.mailbox_catalog().unwrap();
    let new = catalog
        .stores()
        .map(|store| store.pin().store_id())
        .find(|store| *store != host.service.store_id())
        .unwrap();
    let pending = crate::mailbox::enrollment::begin_store_enrollment(
        &app,
        &root,
        node.endpoint(),
        &node.shared_signing_device(),
        new,
        now,
    )
    .await
    .unwrap();
    assert!(pending.missing.is_empty());
    assert!(crate::mailbox::enrollment::complete_store_enrollment(&app, &root, new, now).unwrap());
    host.script.lock().unwrap().puts.clear();
    settle(&app, &node).await;
    let after = locator(&app).decode().unwrap();
    let enrolled_selection = push.registration_selection().await.unwrap();
    assert_ne!(
        initial_selection, enrolled_selection,
        "enrollment re-arms native registration"
    );
    assert_eq!(after.routes.len(), 2);
    assert_eq!(before.plaintext_hash, after.plaintext_hash);
    assert_eq!(before.manifest_id, after.manifest_id);
    assert_eq!(before.seal_key, after.seal_key);
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert!(
        app.current_manifest_authority(node.identity().account_id())
            .unwrap()
            .operations()
            == operations
    );
    let (_, new_key, _) = super::packets::freeze_packet(&app, &node, 232);
    let new_inner = app
        .store()
        .mailbox()
        .load_send(new_key)
        .unwrap()
        .unwrap()
        .inner
        .unwrap();
    let new_inner: hub_core::mailbox::copy::Inner =
        hub_core::codec::decode_canonical_body(&new_inner).unwrap();
    assert!(
        new_inner
            .authority
            .unwrap()
            .decode()
            .unwrap()
            .account
            .decode()
            .unwrap()
            == after
    );
    crate::mailbox::send::materialize::packet(
        app.store(),
        &node.shared_signing_device(),
        &packet,
        |_| None,
        now + 1000,
        hub_core::mailbox::copy::Wake::NONE,
    )
    .unwrap();
    let opened = hub_crypto::mailbox::open_outer(
        &hub_crypto::mailbox::MailboxRecipientKey::from_ikm([223; 32].into()),
        old_tickets[0].store_id,
        old_copy.header.as_bytes(),
        &hub_crypto::mailbox::SealedOuter {
            enc: old_copy.enc,
            ciphertext: old_copy.ciphertext.as_slice().to_vec(),
        },
    )
    .unwrap();
    assert!(opened.exact_bytes() == original_inner);
    let evidence = opened.authority().unwrap().decode().unwrap();
    assert!(matches!(
        hub_crypto::mailbox::verify_packet_artifact(
            &evidence,
            opened.artifact(),
            packet.from_account,
            packet.to_account,
            |_, _| false
        )
        .unwrap(),
        hub_crypto::mailbox::AuthenticatedArtifact::Known(_)
    ));
    assert!(
        app.store()
            .mailbox()
            .load_send(old_key)
            .unwrap()
            .unwrap()
            .inner
            .unwrap()
            == original_inner
    );
    let proof = crate::mailbox::send::materialize::authority_template(
        app.store(),
        &node.shared_signing_device(),
        node.identity().account_id(),
        hub_core::ids::ManifestId::from_bytes(after.manifest_id),
        |store| catalog.pin(store).map(|pin| pin.service_key()),
    )
    .unwrap();
    assert!(proof.account.decode().unwrap() == after);
    for _ in 0..10 {
        let report = turn(&app, &node).await;
        assert_eq!(report.published, 2);
        assert_eq!(report.authority_pages, 0);
        assert_eq!(report.recovered, 2);
        assert_eq!(
            push.registration_selection().await.unwrap(),
            enrolled_selection,
            "publication bookkeeping must not keep rearming push"
        );
    }
    assert!(host.script.lock().unwrap().puts.is_empty());
    drop(push);
    let (app, node) = super::crash::reopen(app, node, _directory.path(), &host).await;
    assert_eq!(turn(&app, &node).await.authority_pages, 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn full_pair_refuses_an_outside_configured_store_before_signup_or_roster_signing() {
    let host = Host::triple().await;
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
    let third = host.extra.last().unwrap().0.service();
    assert_eq!(third.statistics().unwrap().store.allocations, 0);
    let before = app.store().persisted_rows_fingerprint().unwrap();
    let selected = locator(&app);
    host.script.lock().unwrap().puts.clear();
    let result = crate::mailbox::enrollment::begin_store_enrollment(
        &app,
        &root,
        node.endpoint(),
        &node.shared_signing_device(),
        third.store_id(),
        hub_core::time::unix_now_ms_saturating(),
    )
    .await;
    assert!(
        matches!(result, Err(crate::mailbox::initial_setup::InitialSetupError::Repository(error))
        if matches!(error.as_ref(), MailboxError::StoreLimit))
    );
    let result = crate::mailbox::enrollment::complete_store_enrollment(
        &app,
        &root,
        third.store_id(),
        hub_core::time::unix_now_ms_saturating(),
    );
    assert!(
        matches!(result, Err(crate::mailbox::initial_setup::InitialSetupError::Repository(error))
        if matches!(error.as_ref(), MailboxError::StoreLimit))
    );
    assert_eq!(app.store().persisted_rows_fingerprint().unwrap(), before);
    assert_eq!(third.statistics().unwrap().store.allocations, 0);
    assert!(
        app.store()
            .mailbox()
            .pending_store_enrollments(account)
            .unwrap()
            .is_empty()
    );
    assert!(
        app.store()
            .mailbox()
            .store_control(account, third.store_id())
            .unwrap()
            .is_none()
    );
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert!(locator(&app) == selected);
    assert_eq!(turn(&app, &node).await.published, 2);
    assert_eq!(turn(&app, &node).await.authority_pages, 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

async fn single_source_account(
    host: &Host,
) -> (
    tempfile::TempDir,
    Arc<HubApp>,
    LocalDeviceNode,
    hub_crypto::RootVaultSession,
) {
    let (directory, app, node, root) = crate::service_test_support::fresh_account().await;
    host.configure(&app);
    host.lookup(node.endpoint());
    let entry = host.service.catalog_entry().unwrap();
    let single = hub_net::mailbox_catalog::MailboxCatalog::from_configuration(vec![(
        hub_net::mailbox_probe::StorePin::configured(entry.store_id, host.service.service_key()),
        CanonicalBytes::from_value(&entry).unwrap(),
    )])
    .unwrap()
    .catalog;
    app.configure_mailbox_catalog(single).unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    crate::mailbox::initial_setup::initialize(&app, &root, &node, now)
        .await
        .unwrap();
    let mut complete = false;
    for _ in 0..8 {
        if turn(&app, &node).await.complete() {
            complete = true;
            break;
        }
    }
    assert!(complete);
    (directory, app, node, root)
}
#[tokio::test]
async fn removing_an_unready_source_from_configuration_abandons_only_its_advisory_context() {
    let host = Host::pair().await;
    let (_directory, app, node, root) = single_source_account(&host).await;
    let single = app.mailbox_catalog().unwrap().as_ref().clone();
    let selected = locator(&app);
    let account = node.identity().account_id();
    host.configure(&app);
    let other = app
        .mailbox_catalog()
        .unwrap()
        .stores()
        .map(|source| source.pin().store_id())
        .find(|store| *store != host.service.store_id())
        .unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    crate::mailbox::enrollment::begin_store_enrollment(
        &app,
        &root,
        node.endpoint(),
        node.signing_device(),
        other,
        now,
    )
    .await
    .unwrap();
    assert_eq!(
        app.store()
            .mailbox()
            .pending_store_enrollments(account)
            .unwrap()
            .len(),
        1
    );
    app.check_mailbox_catalog_change(&single).unwrap();
    app.configure_mailbox_catalog(single).unwrap();
    assert!(
        app.store()
            .mailbox()
            .pending_store_enrollments(account)
            .unwrap()
            .is_empty()
    );
    assert!(
        app.store()
            .mailbox()
            .enrollment_proposals(account)
            .unwrap()
            .is_empty()
    );
    assert!(
        crate::mailbox::enrollment::complete_store_enrollment(&app, &root, other, now).is_err()
    );
    assert!(locator(&app) == selected);
    assert_eq!(
        app.store()
            .mailbox()
            .owned_store_headers(account)
            .unwrap()
            .stores
            .len(),
        1
    );
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
