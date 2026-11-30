//! A provider update never grants an account that is not a live contact.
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
