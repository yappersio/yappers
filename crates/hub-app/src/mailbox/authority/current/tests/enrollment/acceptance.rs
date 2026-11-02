//! A request's frozen discovery must survive adding a healthy second mailbox.
use super::*;

#[tokio::test]
async fn discovery_issued_before_second_store_enrollment_reads_current_authority() {
    let host = Host::pair().await;
    let (_sender_dir, sender, node, root) = single_source_account(&host).await;
    let (_reader_dir, reader, reader_node) = host.account().await;
    let invite = sender
        .current_friend_invite(node.signing_device(), "sender")
        .unwrap();
    let read = || {
        crate::friend_code_resolution::import_friend_invite_on_endpoint(
            &reader,
            reader_node.endpoint(),
            reader_node.identity().account_id(),
            &invite,
        )
    };
    read().await.unwrap();
    let before = sender
        .store()
        .mailbox()
        .current_sync_state(node.identity().account_id())
        .unwrap()
        .unwrap();
    enroll_source(&host, &sender, &node, &root).await;
    settle(&sender, &node).await;
    let after = sender
        .store()
        .mailbox()
        .current_sync_state(node.identity().account_id())
        .unwrap()
        .unwrap();
    assert_eq!(after.authority_epoch, before.authority_epoch + 1);
    assert_eq!(
        after.ext.key_epoch(after.authority_epoch),
        before.ext.key_epoch(before.authority_epoch)
    );
    let catalog = sender.mailbox_catalog().unwrap();
    let stale = sender
        .store()
        .mailbox()
        .prepare_control_image(before.account, before, |id| {
            catalog.pin(id).map(|pin| pin.service_key())
        })
        .unwrap();
    sender
        .store()
        .mailbox()
        .install_control_image(stale)
        .unwrap();
    assert!(locator(&sender) == after.own_authority);
    let result = read().await;
    sender.mailbox_resources.close_from(node.endpoint().id());
    reader
        .mailbox_resources
        .close_from(reader_node.endpoint().id());
    node.shutdown().await;
    reader_node.shutdown().await;
    host.shutdown().await;
    assert!(
        result.is_ok(),
        "frozen discovery cannot open latest authority: {result:?}"
    );
}

async fn enroll_source(
    host: &Host,
    sender: &HubApp,
    node: &LocalDeviceNode,
    root: &hub_crypto::RootVaultSession,
) {
    host.configure(sender);
    let new_store = sender
        .mailbox_catalog()
        .unwrap()
        .stores()
        .map(|store| store.pin().store_id())
        .find(|store| *store != host.service.store_id())
        .unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    let pending = crate::mailbox::enrollment::begin_store_enrollment(
        sender,
        root,
        node.endpoint(),
        node.signing_device(),
        new_store,
        now,
    )
    .await
    .unwrap();
    assert!(pending.missing.is_empty());
    assert!(
        crate::mailbox::enrollment::complete_store_enrollment(sender, root, new_store, now,)
            .unwrap()
    );
}

#[tokio::test]
async fn pending_request_is_accepted_after_second_store_enrollment() {
    let host = Host::pair().await;
    let (_sender_dir, sender, node, root) = single_source_account(&host).await;
    let (_reader_dir, reader, reader_node) = host.account().await;
    let sender_router = crate::service_test_support::serve_requests(&sender, &node);
    let reader_router = crate::service_test_support::serve_requests(&reader, &reader_node);
    host.configure(&sender);
    let request = pending_request(&sender, &node, &reader, &reader_node).await;
    enroll_source(&host, &sender, &node, &root).await;
    settle(&sender, &node).await;
    let result = crate::send_friend_accept(
        &reader,
        &reader_node,
        request,
        hub_core::time::unix_now_ms_saturating(),
    )
    .await;
    if result.is_ok() {
        assert_contact(
            &reader,
            node.identity().account_id(),
            hub_core::wire::ContactState::ACCEPTED,
        );
    }
    sender.mailbox_resources.close_from(node.endpoint().id());
    reader
        .mailbox_resources
        .close_from(reader_node.endpoint().id());
    sender_router.shutdown().await.unwrap();
    reader_router.shutdown().await.unwrap();
    node.shutdown().await;
    reader_node.shutdown().await;
    host.shutdown().await;
    assert!(
        result.is_ok(),
        "pending request acceptance failed: {result:?}"
    );
}

async fn pending_request(
    sender: &HubApp,
    node: &LocalDeviceNode,
    reader: &Arc<HubApp>,
    reader_node: &LocalDeviceNode,
) -> hub_core::ids::FriendRequestId {
    let invite = reader
        .current_friend_invite(reader_node.signing_device(), "reader")
        .unwrap();
    crate::friend_code_resolution::import_friend_invite_on_endpoint(
        sender,
        node.endpoint(),
        node.identity().account_id(),
        &invite,
    )
    .await
    .unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    let own_card = sender.prepared_local_hub_card(now).unwrap().unwrap();
    let peer_card = reader.prepared_local_hub_card(now).unwrap().unwrap();
    let authored = sender
        .friend_authoring()
        .request(
            node.signing_device(),
            sender
                .current_manifest_authority(node.identity().account_id())
                .unwrap(),
            own_card.card(),
            peer_card.card(),
            hub_core::friend::FriendDisplayName::new("sender".into()).unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    settle(sender, node).await;
    hub_net::FriendRequestClient::new()
        .send_request(
            node.endpoint(),
            reader_node.endpoint().addr(),
            &authored.request,
        )
        .await
        .unwrap();
    reader.set_mailbox_foreground(true);
    reader
        .complete_incoming_controls(
            reader_node.endpoint(),
            reader_node.identity().account_id(),
            reader_node.shared_signing_device(),
        )
        .await
        .unwrap();
    assert_contact(
        reader,
        node.identity().account_id(),
        hub_core::wire::ContactState::PENDING,
    );
    authored.request_id
}

fn assert_contact(
    app: &HubApp,
    peer: hub_core::ids::AccountId,
    expected: hub_core::wire::ContactState,
) {
    let owner = app.store().local_identity().unwrap().unwrap().account_id();
    let view =
        crate::account_view_publication::retry_view_publication(|| app.rebuild_account_view(owner))
            .unwrap();
    assert!(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| contact.peer_account == peer && contact.state == expected)
    );
}

#[tokio::test]
async fn explicit_rotation_after_additive_enrollment_invalidates_preserved_key() {
    let host = Host::pair().await;
    let (_directory, app, node, root) = single_source_account(&host).await;
    let old_key = locator(&app).decode().unwrap().seal_key;
    enroll_source(&host, &app, &node, &root).await;
    settle(&app, &node).await;
    super::super::access::rotate(&app, &root);
    settle(&app, &node).await;
    super::super::access::assert_rotated_page(&host, &app, &node, old_key).await;
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn pairing_after_additive_enrollment_retains_the_access_generation() {
    let host = Host::pair().await;
    let (_directory, app, node, root) = single_source_account(&host).await;
    enroll_source(&host, &app, &node, &root).await;
    settle(&app, &node).await;
    let (_paired_directory, sibling, _) =
        crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    let account = node.identity().account_id();
    let state = sibling
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    assert_eq!(state.authority_epoch, 2);
    assert_eq!(state.ext.key_epoch(state.authority_epoch), 1);
    assert_eq!(
        state.own_authority.decode().unwrap().seal_key,
        locator(&app).decode().unwrap().seal_key
    );
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn enrollment_composition_preserves_the_independent_authority_secret() {
    let host = Host::pair().await;
    let (_directory, app, node, root) = single_source_account(&host).await;
    let account = node.identity().account_id();
    let old_key = locator(&app).decode().unwrap().seal_key;
    let mut state = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    // Packet-secret rotation does not itself withdraw root-approved authority access.
    state.retained = hub_core::bounded::BoundedVec::new(vec![
        CanonicalBytes::from_value(&hub_core::mailbox::sync_types::RetainedSecret {
            mrs: state.mrs,
            epoch: state.epoch,
            last_not_after: hub_core::time::unix_now_ms_saturating() + 3_600_000,
            ext: Default::default(),
        })
        .unwrap(),
    ])
    .unwrap();
    state.epoch += 1;
    state.mrs = [201; 32];
    let catalog = app.mailbox_catalog().unwrap();
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_image(account, state, |id| {
            catalog.pin(id).map(|pin| pin.service_key())
        })
        .unwrap();
    app.store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
    enroll_source(&host, &app, &node, &root).await;
    assert_eq!(locator(&app).decode().unwrap().seal_key, old_key);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
