//! A pending provider update owns its send timer and wakes grant reconciliation, and never
//! grants an account that is not a live contact.
use super::*;

#[tokio::test]
async fn a_switch_update_for_an_unrelated_account_creates_no_grant_and_leaves_the_queue() {
    let service = CurrentService::pair().await;
    let (_directory, app, node, root) = crate::service_test_support::fresh_account().await;
    service.bootstrap(&app, &node, &root).await;
    let account = node.identity().account_id();
    let catalog = app.mailbox_catalog().unwrap();
    let providers = app.mailbox_providers().unwrap();
    for provider in &providers {
        let checked = crate::mailbox::switching::check_mailbox(
            &app,
            &root,
            node.endpoint(),
            node.signing_device(),
            Arc::clone(&catalog),
            &providers,
            *provider,
            hub_core::time::unix_now_ms_saturating(),
        )
        .await;
        assert_eq!(checked.reason, None);
    }
    let now = hub_core::time::unix_now_ms_saturating();
    crate::mailbox::switching::confirm_mailbox_change(
        &app,
        &root,
        node.signing_device(),
        &catalog,
        &providers,
        crate::mailbox::switching::CONFIRM_EN,
        "en",
        now,
    )
    .unwrap();
    for provider in &providers {
        let mut checked = app
            .store()
            .mailbox()
            .mailbox_check(account, *provider)
            .unwrap()
            .unwrap();
        checked.started_at = now.saturating_sub(60_001);
        app.store().mailbox().save_mailbox_check(&checked).unwrap();
    }
    crate::mailbox::switching::resume(&app, &root, node.endpoint(), node.signing_device(), now)
        .await
        .unwrap();
    let generation = app
        .store()
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap()
        .row()
        .authority_epoch;
    let authority = app
        .store()
        .mailbox()
        .load_control_authority(account, account)
        .unwrap()
        .unwrap();
    let authority = app
        .store()
        .mailbox()
        .prepare_control_authority(account, authority)
        .unwrap();
    let mut image = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    image.publisher_revision += 1;
    let image = app
        .store()
        .mailbox()
        .prepare_control_image(account, image, |provider| {
            catalog.pin(provider).map(|pin| pin.service_key())
        })
        .unwrap();
    // A durable job for an account the view does not list as a contact. Lifetime caps review
    // (L12): a revoked grant's row leaves the ledger once applied, so a former friend whose
    // retirement left the view looks exactly like this account; the update must not grant it.
    let job = hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate {
        account,
        peer: AccountId::from_bytes([93; 32]),
        generation,
        logical: hub_core::ids::DeliveryId::from_bytes([94; 16]),
        seed: [95; 32],
        created_at: now,
        staged: false,
        ext: Default::default(),
    };
    app.store()
        .install_mailbox_with_updates(authority, Some(image), &[job])
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let now = hub_core::time::unix_now_ms_saturating();
            let card = node.prepare_local_hub_card(&app, now).unwrap();
            node.publish_local_hub_card(&app, &card, now).await.unwrap();
            if app
                .store()
                .mailbox()
                .discovery_publication_confirmed(account)
                .unwrap()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let inbox = Arc::new(MailboxInbox::new(
        Arc::clone(&app),
        account,
        node.shared_signing_device(),
    ));
    // Phones have no periodic backstop to accidentally rescue the missing wake.
    let mut receive = crate::MailboxPollRuntime::spawn(
        inbox,
        node.endpoint().clone(),
        crate::MailboxPollRuntimeConfig {
            schedule: crate::MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    let mut completions = receive.subscribe_completions();
    receive.wait_startup().await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(30), completions.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        app.store()
            .mailbox()
            .discovery_publication_confirmed(account)
            .unwrap()
    );
    let peer = AccountId::from_bytes([93; 32]);
    let retry = app
        .complete_mailbox_sends(node.endpoint(), account, node.shared_signing_device())
        .await
        .unwrap();
    assert!(
        retry.is_none(),
        "the refused update leaves nothing to continue: {retry:?}"
    );
    assert!(
        app.store()
            .mailbox()
            .next_mailbox_update(account)
            .unwrap()
            .is_none(),
        "the update left the queue"
    );
    let current = app
        .store()
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap();
    let secret = hub_crypto::mailbox::MailboxSecret::from_bytes(current.row().mrs.into());
    for provider in &providers {
        let allocation = app
            .store()
            .mailbox()
            .store_control(account, *provider)
            .unwrap()
            .unwrap()
            .roster
            .decode()
            .unwrap()
            .allocation;
        let id = secret.grant_id(*provider, allocation, peer).unwrap();
        assert!(
            app.store()
                .mailbox()
                .own_grant_decision(
                    account,
                    *provider,
                    hub_core::mailbox::grants::GrantKind::WRITE,
                    id
                )
                .unwrap()
                .is_none(),
            "no grant was created for the unrelated account"
        );
    }
    receive.shutdown().await.unwrap();
    node.shutdown().await;
    service.shutdown().await;
}

#[tokio::test]
/// A provider update for a real accepted friend owns its send timer: while its new grants wait
/// for reconciliation it keeps a bounded continuation, and the grant change wakes receive.
async fn an_unfinished_friend_update_keeps_a_bounded_send_continuation_and_wakes_receive() {
    let service = CurrentService::pair().await;
    let (_directory, app, node, root) = crate::service_test_support::fresh_account().await;
    service.bootstrap(&app, &node, &root).await;
    let account = node.identity().account_id();
    let (_friend_dir, friend, friend_node) = service.account().await;
    let _friend_router = befriend(&app, &node, &friend, &friend_node).await;
    let peer = friend_node.identity().account_id();
    // The acceptance's follow-up sends finish first, so only the provider update below is left
    // unfinished when the fetch is held.
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            match app
                .complete_mailbox_sends(node.endpoint(), account, node.shared_signing_device())
                .await
                .unwrap()
            {
                None => break,
                Some(delay) => {
                    tokio::time::sleep(delay.min(std::time::Duration::from_millis(250))).await
                }
            }
        }
    })
    .await
    .unwrap();
    let catalog = app.mailbox_catalog().unwrap();
    let providers = app.mailbox_providers().unwrap();
    for provider in &providers {
        let checked = crate::mailbox::switching::check_mailbox(
            &app,
            &root,
            node.endpoint(),
            node.signing_device(),
            Arc::clone(&catalog),
            &providers,
            *provider,
            hub_core::time::unix_now_ms_saturating(),
        )
        .await;
        assert_eq!(checked.reason, None);
    }
    let now = hub_core::time::unix_now_ms_saturating();
    crate::mailbox::switching::confirm_mailbox_change(
        &app,
        &root,
        node.signing_device(),
        &catalog,
        &providers,
        crate::mailbox::switching::CONFIRM_EN,
        "en",
        now,
    )
    .unwrap();
    for provider in &providers {
        let mut checked = app
            .store()
            .mailbox()
            .mailbox_check(account, *provider)
            .unwrap()
            .unwrap();
        checked.started_at = now.saturating_sub(60_001);
        app.store().mailbox().save_mailbox_check(&checked).unwrap();
    }
    crate::mailbox::switching::resume(&app, &root, node.endpoint(), node.signing_device(), now)
        .await
        .unwrap();
    let generation = app
        .store()
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap()
        .row()
        .authority_epoch;
    let authority = app
        .store()
        .mailbox()
        .load_control_authority(account, account)
        .unwrap()
        .unwrap();
    let authority = app
        .store()
        .mailbox()
        .prepare_control_authority(account, authority)
        .unwrap();
    let mut image = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    image.publisher_revision += 1;
    let image = app
        .store()
        .mailbox()
        .prepare_control_image(account, image, |provider| {
            catalog.pin(provider).map(|pin| pin.service_key())
        })
        .unwrap();
    // A durable pending job for the accepted friend exercises grant preparation. No friend
    // ticket is installed, so this turn cannot send a fabricated update.
    let job = hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate {
        account,
        peer,
        generation,
        logical: hub_core::ids::DeliveryId::from_bytes([94; 16]),
        seed: [95; 32],
        created_at: now,
        staged: false,
        ext: Default::default(),
    };
    app.store()
        .install_mailbox_with_updates(authority, Some(image), &[job])
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let now = hub_core::time::unix_now_ms_saturating();
            let card = node.prepare_local_hub_card(&app, now).unwrap();
            node.publish_local_hub_card(&app, &card, now).await.unwrap();
            if app
                .store()
                .mailbox()
                .discovery_publication_confirmed(account)
                .unwrap()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let inbox = Arc::new(MailboxInbox::new(
        Arc::clone(&app),
        account,
        node.shared_signing_device(),
    ));
    // Phones have no periodic backstop to accidentally rescue the missing wake.
    let mut receive = crate::MailboxPollRuntime::spawn(
        inbox,
        node.endpoint().clone(),
        crate::MailboxPollRuntimeConfig {
            schedule: crate::MailboxFetchSchedule::Phone,
        },
    )
    .unwrap();
    let mut completions = receive.subscribe_completions();
    receive.wait_startup().await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(30), completions.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        app.store()
            .mailbox()
            .discovery_publication_confirmed(account)
            .unwrap()
    );
    // The friend's grants change and wait for reconciliation (a key rotation here, as a provider
    // switch's new grants would): the update must wait for the stores, not send under stale
    // grants.
    for provider in &providers {
        app.store()
            .mailbox()
            .prepare_own_grant(
                node.signing_device(),
                account,
                peer,
                *provider,
                hub_store::mailbox::control::OwnGrantChange::Rotate,
            )
            .unwrap();
    }
    let resources = app.mailbox_resources.get(account).unwrap();
    let held = resources.fetch.begin().unwrap();
    let retry = app
        .complete_mailbox_sends(node.endpoint(), account, node.shared_signing_device())
        .await
        .unwrap();
    assert!(
        retry.is_some_and(|delay| !delay.is_zero() && delay <= std::time::Duration::from_secs(30)),
        "unfinished provider updates must keep an explicit bounded continuation: {retry:?}"
    );
    assert!(providers.iter().all(|provider| {
        !app.store()
            .mailbox()
            .store_control(account, *provider)
            .unwrap()
            .unwrap()
            .ready
    }));
    drop(held);
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if completions.recv().await.unwrap().trigger
                == crate::MailboxPollTrigger::ConfigurationChanged
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    receive.shutdown().await.unwrap();
    node.shutdown().await;
    friend_node.shutdown().await;
    service.shutdown().await;
}

/// Makes `friend` an accepted contact of `local` under the same current owner service: the
/// friend imports `local`'s invite and sends a real signed request, `local` stages and admits it
/// through its live-control path, accepts, and delivers the decision to the friend directly.
/// Keep the returned router (the friend's request ingress) alive for the test.
async fn befriend(
    local: &Arc<HubApp>,
    local_node: &crate::LocalDeviceNode,
    friend: &Arc<HubApp>,
    friend_node: &crate::LocalDeviceNode,
) -> hub_net::HubRouter {
    use hub_core::friend::FriendDisplayName;
    let router = crate::service_test_support::serve_requests(friend, friend_node);
    let account = local_node.identity().account_id();
    let peer = friend_node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let invite = local
        .current_friend_invite(local_node.signing_device(), "Local")
        .unwrap();
    crate::import_friend_invite_on_endpoint(friend, friend_node.endpoint(), peer, &invite)
        .await
        .unwrap();
    let requested = friend
        .friend_authoring()
        .request(
            friend_node.signing_device(),
            friend.current_manifest_authority(peer).unwrap(),
            friend.prepared_local_hub_card(now).unwrap().unwrap().card(),
            local.prepared_local_hub_card(now).unwrap().unwrap().card(),
            FriendDisplayName::new("Friend".into()).unwrap(),
            now,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    let card = friend_node.prepare_local_hub_card(friend, now).unwrap();
    friend_node
        .publish_local_hub_card(friend, &card, now)
        .await
        .unwrap();
    let plain = requested.request.request.decode().unwrap();
    let staged = local
        .store()
        .mailbox()
        .prepare_live_request(account, local_node.signing_device(), &plain, now)
        .unwrap();
    local
        .store()
        .mailbox()
        .stage_live_request(staged, true)
        .unwrap();
    assert_eq!(
        local
            .complete_incoming_controls(
                local_node.endpoint(),
                account,
                local_node.shared_signing_device(),
            )
            .await
            .unwrap()
            .published,
        1
    );
    let accepted = local
        .friend_authoring()
        .accept(
            local_node.signing_device(),
            local.current_manifest_authority(account).unwrap(),
            local.prepared_local_hub_card(now).unwrap().unwrap().card(),
            peer,
            requested.request_id,
            now + 1,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    // Deliver the decision directly and settle its receipt, so no first-contact send is left
    // waiting on the friend.
    let receipt = hub_net::FriendRequestClient::new()
        .send(
            local_node.endpoint(),
            friend_node.endpoint().addr(),
            &hub_net::FriendControlBody::decision(accepted.decision),
            &accepted.authority_plan,
        )
        .await
        .unwrap();
    local
        .deliveries()
        .apply_receipt_exchange(&receipt, hub_core::time::unix_now_ms_saturating())
        .unwrap();
    router
}
