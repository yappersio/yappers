use super::*;
mod live_request;
mod offline;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_blocked_friend_can_be_accepted_again_and_exchange_dms() {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(180), async {
        let mailbox = Mailbox::start().await;
        let mut d1 = Device::open("blocker");
        let mut friend = Device::open("blocked");
        for device in [&mut d1, &mut friend] {
            device
                .app
                .create_account(InitialVaultProtector::WindowsUser)
                .unwrap();
        }
        let (local_blobs, _local_signals) = start_content(&mut d1, &mailbox).await;
        let (peer_blobs, _peer_signals) = start_content(&mut friend, &mailbox).await;
        befriend(&mut [&mut d1, &mut friend]).await;
        d1.unlock();
        friend.unlock();
        let account = d1.account();
        let peer = friend.account();
        let (file_dm, attachment) = send_file(&friend, &peer_blobs, account).await;
        until(
            &mut [&mut d1, &mut friend],
            peer,
            "file DM before the block",
            SIBLING_BOUND,
            |devices| devices[0].holds(file_dm),
        )
        .await;
        d1.app
            .friend_private_decisions()
            .block_ending_friendship(d1.keys(), peer, now_ms())
            .unwrap();
        drive_for(&mut [&mut d1, &mut friend], Duration::from_secs(30)).await;
        d1.app
            .friend_private_decisions()
            .unblock(d1.keys(), peer, now_ms())
            .unwrap();
        until(
            &mut [&mut d1, &mut friend],
            peer,
            "removal at the peer",
            SIBLING_BOUND,
            |devices| devices[1].contact(account) != Some(ContactState::ACCEPTED),
        )
        .await;
        let current = d1.app.prepared_local_hub_card(now_ms()).unwrap().unwrap();
        let mut route = current
            .card()
            .unsigned
            .route
            .as_ref()
            .unwrap()
            .unsigned
            .clone();
        route.route_generation += 1;
        let mut card = current.card().unsigned.clone();
        card.route = Some(d1.keys().sign_device_route(route).unwrap());
        let renewed = d1.keys().sign_hub_card(card).unwrap();
        let authority = d1.app.current_manifest_authority(account).unwrap();
        let verified = hub_crypto::verify_hub_card(&renewed, authority.manifest()).unwrap();
        friend
            .app
            .store()
            .hub_cards()
            .put_bootstrap_contact_validated(
                peer,
                &hub_viewbase::ValidatedGovernanceClosure::validate(
                    account,
                    authority.operations().iter().cloned(),
                )
                .unwrap(),
                &verified,
            )
            .unwrap();
        let invite = friend
            .network()
            .prepare_friend_invite(now_ms())
            .await
            .unwrap()
            .friend_invite;
        d1.network()
            .request_friend_invite(
                invite,
                FriendDisplayName::new("Again".to_owned()).unwrap(),
                None,
                now_ms(),
            )
            .await
            .unwrap();
        until(
            &mut [&mut d1, &mut friend],
            peer,
            "new request at the peer",
            SIBLING_BOUND,
            |devices| devices[1].contact(account) == Some(ContactState::PENDING),
        )
        .await;
        let request = friend
            .app
            .store()
            .account_views()
            .load_current_checkpoint(peer)
            .unwrap()
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|c| c.peer_account == account)
            .and_then(|c| c.request_id)
            .unwrap();
        friend
            .network()
            .accept_friend(request, now_ms())
            .await
            .unwrap();
        until(
            &mut [&mut d1, &mut friend],
            peer,
            "new friendship",
            SIBLING_BOUND,
            |devices| {
                devices[0].contact(peer) == Some(ContactState::ACCEPTED)
                    && devices[1].contact(account) == Some(ContactState::ACCEPTED)
            },
        )
        .await;
        let dm = friend.send_text(account, "after refriending");
        until(
            &mut [&mut d1, &mut friend],
            peer,
            "DM after refriending",
            SIBLING_BOUND,
            |devices| devices[0].holds(dm),
        )
        .await;
        download_file(&mut d1, &local_blobs, peer, file_dm, &attachment).await;
        d1.stop().await;
        friend.stop().await;
        mailbox.service.unwrap().shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

async fn download_file(
    device: &mut Device,
    blobs: &hub_net::FilesystemBlobStore,
    peer: AccountId,
    file_dm: DeliveryId,
    attachment: &hub_core::direct_message::DirectMessageAttachment,
) {
    let intent = hub_app::AttachmentFetchIntent::manual(hub_app::AttachmentFetchMetadata {
        file_name: attachment.file_name.as_str().to_owned(),
        media_type: attachment.media_type.as_str().to_owned(),
        plaintext_bytes: attachment.plaintext_bytes,
    });
    let fetched = device
        .network()
        .attachment_fetcher()
        .unwrap()
        .fetch_direct_message_attachment(peer, file_dm, attachment.content_id, &intent)
        .await
        .unwrap();
    assert!(fetched.provider_endpoint_id.is_some());
    let exported = device._directory.path().join("downloaded.bin");
    hub_app::export_direct_message_attachment(
        &device.app,
        device.keys(),
        blobs,
        device.account(),
        peer,
        file_dm,
        attachment.content_id,
        &exported,
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read(exported).unwrap(),
        b"attachment before the block"
    );
}

async fn start_content(
    device: &mut Device,
    mailbox: &Mailbox,
) -> (
    hub_net::FilesystemBlobStore,
    tokio::sync::watch::Sender<hub_app::ContentResourceSignals>,
) {
    let blobs = hub_net::FilesystemBlobStore::load(device._directory.path().join("blobs"))
        .await
        .unwrap();
    let (signals, receiver) = tokio::sync::watch::channel(hub_app::ContentResourceSignals {
        network: hub_app::ContentResourceCondition::Allowed,
        battery: hub_app::ContentResourceCondition::Allowed,
    });
    device
        .app
        .configure_mailbox_catalog(mailbox.catalog.clone())
        .unwrap();
    device.network = Some(
        AccountNetworkSupervisor::start_with_content(
            Arc::clone(&device.app),
            EndpointMode::LocalOnly,
            Default::default(),
            hub_app::AccountContentRuntimeConfig::new(blobs.clone(), receiver),
        )
        .await
        .unwrap(),
    );
    (blobs, signals)
}

async fn send_file(
    device: &Device,
    blobs: &hub_net::FilesystemBlobStore,
    peer: AccountId,
) -> (
    DeliveryId,
    hub_core::direct_message::DirectMessageAttachment,
) {
    let source_path = device._directory.path().join("original.bin");
    std::fs::write(&source_path, b"attachment before the block").unwrap();
    let attachments = hub_app::stage_direct_message_attachments(
        &device.app,
        blobs,
        device.keys(),
        device.account(),
        peer,
        vec![hub_app::DirectMessageOutgoingAttachment {
            source_path,
            file_name: hub_core::content::ContentFileName::new("before.bin".to_owned()).unwrap(),
            media_type: hub_core::wire::ContentType::new("application/octet-stream".to_owned())
                .unwrap(),
        }],
        device._directory.path(),
        now_ms(),
    )
    .await
    .unwrap();
    let draft = device
        .app
        .message_history()
        .direct_message_with_attachments(
            device.account(),
            peer,
            "an attachment",
            None,
            attachments.clone(),
        )
        .unwrap();
    (
        device.send(peer, draft),
        attachments.into_iter().next().unwrap(),
    )
}
