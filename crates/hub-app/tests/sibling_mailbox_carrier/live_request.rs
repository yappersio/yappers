use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_contact_fails_over_from_an_offline_card_device_to_its_online_sibling() {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(180), async {
        let mailbox = Mailbox::start().await;
        let [mut d1, mut d2, mut d3, mut requester] = three_siblings_and_a_stranger(&mailbox).await;
        d2.stop().await;
        requester.stop().await;
        let (local_blobs, _local_signal) = start_content(&mut d2, &mailbox).await;
        // Model endpoint lookup locally without a public pkarr or relay.
        hub_net::swarm_hooks::set_endpoint_hints(vec![
            mailbox.service.as_ref().unwrap().endpoint_addr(),
            d1.network().endpoint_addr().unwrap(),
            d2.network().endpoint_addr().unwrap(),
            d3.network().endpoint_addr().unwrap(),
        ])
        .unwrap();
        let (peer_blobs, _peer_signal) = start_content(&mut requester, &mailbox).await;
        hub_net::swarm_hooks::set_endpoint_hints(vec![
            mailbox.service.as_ref().unwrap().endpoint_addr(),
        ])
        .unwrap();
        let account = d1.account();
        let sender = requester.account();
        let offline_device = d1.keys().device_id();
        let (mut offline, mut online) = (d1, d2);
        let invite = online
            .network()
            .prepare_friend_invite(now_ms())
            .await
            .unwrap()
            .friend_invite;
        offline.stop().await;
        d3.stop().await;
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
        assert!(
            LIVE_REQUEST_COMPLETIONS.load(Ordering::SeqCst) > completions,
            "the online sibling completed the live request exchange"
        );
        until(
            &mut [&mut online, &mut requester],
            sender,
            "live first contact at the sibling",
            SIBLING_BOUND,
            |devices| devices[0].contact(sender) == Some(ContactState::PENDING),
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
        shut_down([offline, online, d3, requester], mailbox).await;
    })
    .await
    .unwrap();
}
