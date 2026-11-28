use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_contact_fails_over_from_an_offline_card_device_to_its_online_sibling() {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(180), async {
        let mailbox = Mailbox::start().await;
        let (mailbox, [mut d1, mut d2, mut d3, mut requester]) =
            three_siblings_and_a_stranger_on_task(mailbox).await;
        let account = d1.account();
        let sender = requester.account();
        let invite = d1
            .network()
            .prepare_friend_invite(now_ms())
            .await
            .unwrap()
            .friend_invite;
        assert!(invite.discovery().unwrap().ext.mailbox.is_some());
        // Resolve the same mailbox discovery used by Send. Its canonical signer
        // is chosen by publication, not by which local device opened the invite UI.
        let endpoint = requester.network().mailbox_endpoint().unwrap();
        let lookup = iroh::address_lookup::memory::MemoryLookup::new();
        for device in [&mut d1, &mut d2, &mut d3] {
            lookup.add_endpoint_info(device.network().endpoint_addr().unwrap());
        }
        endpoint.address_lookup().unwrap().add(lookup);
        let resolved =
            hub_app::import_friend_invite_on_endpoint(&requester.app, &endpoint, sender, &invite)
                .await
                .unwrap();
        // The requester restarts below on the same port: release this endpoint handle first.
        drop(endpoint);
        let offline_device = resolved.imported().card().unsigned.signer_device_id;
        assert_eq!(requester.contact(account), None);
        let mut recipients = vec![d1, d2, d3];
        let canonical = recipients
            .iter()
            .position(|device| device.keys().device_id() == offline_device)
            .unwrap();
        let mut offline = recipients.remove(canonical);
        let mut online = recipients.remove(0);
        let mut spare = recipients.remove(0);
        online.stop().await;
        requester.stop().await;
        let (local_blobs, _local_signal) = start_content(&mut online, &mailbox).await;
        hub_net::swarm_hooks::set_endpoint_hints(vec![
            mailbox.service.as_ref().unwrap().endpoint_addr(),
            offline.network().endpoint_addr().unwrap(),
            online.network().endpoint_addr().unwrap(),
            spare.network().endpoint_addr().unwrap(),
        ])
        .unwrap();
        let (peer_blobs, _peer_signal) = start_content(&mut requester, &mailbox).await;
        hub_net::swarm_hooks::set_endpoint_hints(vec![
            mailbox.service.as_ref().unwrap().endpoint_addr(),
        ])
        .unwrap();
        offline.stop().await;
        spare.stop().await;
        let completions = LIVE_REQUEST_COMPLETIONS.load(Ordering::SeqCst);
        let report = requester
            .network()
            .request_friend_invite(
                invite,
                FriendDisplayName::new("Live sibling".to_owned()).unwrap(),
                None,
                now_ms(),
            )
            .await
            .unwrap();
        let preferred = requester
            .app
            .store()
            .peer_destinations()
            .prepare_current(sender, account, None)
            .unwrap()
            .selector();
        assert_eq!(
            preferred.device_id, offline_device,
            "the canonical card device is offline"
        );
        until(
            &mut [&mut online, &mut requester],
            sender,
            "live first contact at the sibling",
            SIBLING_BOUND,
            |devices| {
                devices[0].pending_request(sender) == Some(report.delivery.request_id)
                    && LIVE_REQUEST_COMPLETIONS.load(Ordering::SeqCst) > completions
            },
        )
        .await;
        online
            .network()
            .accept_friend(report.delivery.request_id, now_ms())
            .await
            .unwrap();
        until(
            &mut [&mut online, &mut requester],
            sender,
            "sibling accepts first contact",
            SIBLING_BOUND,
            |devices| {
                devices[0].contact(sender) == Some(ContactState::ACCEPTED)
                    && devices[1].contact(account) == Some(ContactState::ACCEPTED)
            },
        )
        .await;
        let (file_dm, attachment) = send_file(&requester, &peer_blobs, account).await;
        let answer = online.send_text(sender, "the sibling accepted");
        until(
            &mut [&mut online, &mut requester],
            sender,
            "DMs after sibling acceptance",
            SIBLING_BOUND,
            |devices| devices[0].holds(file_dm) && devices[1].holds(answer),
        )
        .await;
        download_file(&mut online, &local_blobs, sender, file_dm, &attachment).await;
        shut_down([offline, online, spare, requester], mailbox).await;
    })
    .await
    .unwrap();
}
