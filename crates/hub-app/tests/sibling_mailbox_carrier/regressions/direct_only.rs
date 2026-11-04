use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fresh_accounts_use_direct_contact_during_signup_outage_and_then_mailbox_delivery() {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(240), async {
        let mut mailbox = Mailbox::start().await;
        let address = mailbox.service.as_ref().unwrap().endpoint_addr();
        let port = address.ip_addrs().next().unwrap().port();
        mailbox.service.take().unwrap().shutdown().await.unwrap();
        let mut inviter = Device::open("direct inviter");
        let mut requester = Device::open("direct requester");
        for device in [&mut inviter, &mut requester] {
            device
                .app
                .create_account(InitialVaultProtector::WindowsUser)
                .unwrap();
            device.start(&mailbox).await;
            device.unlock();
        }
        let account = inviter.account();
        let peer = requester.account();
        let invite = tokio::time::timeout(
            Duration::from_secs(3),
            inviter.network().prepare_friend_invite(now_ms()),
        )
        .await
        .unwrap()
        .unwrap()
        .friend_invite;
        assert!(invite.discovery().unwrap().ext.direct_card.is_some());
        assert!(invite.discovery().unwrap().ext.mailbox.is_none());
        assert!(
            inviter
                .app
                .store()
                .mailbox()
                .current_control_image(account)
                .unwrap()
                .is_none()
        );
        assert!(
            requester
                .app
                .store()
                .mailbox()
                .current_control_image(peer)
                .unwrap()
                .is_none()
        );

        inviter.stop().await;
        let report = requester
            .network()
            .request_friend_invite(
                invite,
                FriendDisplayName::new("Direct friend".to_owned()).unwrap(),
                None,
                now_ms(),
            )
            .await
            .unwrap();
        assert_eq!(
            report.delivery.path,
            hub_app::FriendDeliveryPath::DirectOnly
        );
        assert_eq!(requester.contact(account), Some(ContactState::PENDING));
        let intent = requester
            .app
            .store()
            .mailbox()
            .request_intent(peer, report.delivery.request_id.into_bytes())
            .unwrap()
            .unwrap();
        assert!(intent.destinations.is_empty());
        assert!(intent.request.decode().unwrap().ext.mailbox.is_none());

        inviter.start(&mailbox).await;
        until(
            &mut [&mut inviter, &mut requester],
            peer,
            "direct request retry after inviter returns",
            Duration::from_secs(45),
            |devices| devices[0].pending_request(peer) == Some(report.delivery.request_id),
        )
        .await;
        inviter
            .network()
            .accept_friend(report.delivery.request_id, now_ms())
            .await
            .unwrap();
        until(
            &mut [&mut inviter, &mut requester],
            peer,
            "direct-only mutual friendship",
            SIBLING_BOUND,
            |devices| {
                devices[0].contact(peer) == Some(ContactState::ACCEPTED)
                    && devices[1].contact(account) == Some(ContactState::ACCEPTED)
                    && devices[1].app.store().mailbox().request_intent(peer, report.delivery.request_id.into_bytes())
                        .unwrap().is_some_and(|row| row.phase == hub_core::mailbox::storage_types::client_request::RequestIntentPhase::COMPLETE)
            },
        )
        .await;
        let dm = requester.send_text(account, "No mailbox needed while online");
        until(
            &mut [&mut inviter, &mut requester],
            peer,
            "direct DM without signup",
            SIBLING_BOUND,
            |devices| devices[0].holds(dm),
        )
        .await;

        let store_id = mailbox.catalog.stores().next().unwrap().pin().store_id();
        let identity =
            hub_mailbox::hosting::HostIdentity::open(mailbox._directory.path(), store_id).unwrap();
        let service = hub_mailbox::hosting::HostedService::start(
            Arc::new(identity),
            hub_mailbox::hosting::ServeOptions {
                mode: EndpointMode::LocalOnly,
                bind_port: std::num::NonZeroU16::new(port),
                cache_bytes: 8 * 1024 * 1024,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(service.endpoint_addr(), address);
        mailbox.service = Some(service);
        for device in [&mut inviter, &mut requester] {
            device.app.set_mailbox_foreground(false);
            device.app.set_mailbox_foreground(true);
        }
        until(
            &mut [&mut inviter, &mut requester],
            peer,
            "mailbox publication after signup resumes",
            Duration::from_secs(45),
            |devices| devices.iter().all(|device| device.authority_ready()),
        )
        .await;
        until(
            &mut [&mut inviter, &mut requester],
            peer,
            "automatic friend mailbox access",
            Duration::from_secs(90),
            |devices| {
                devices.iter().all(|device| device.authority_ready())
                    && devices[0].receive_keys_ready(peer)
                    && devices[1].receive_keys_ready(account)
                    && devices[0].app.store().mailbox().load_ticket(account, peer)
                        .unwrap().is_some()
                    && devices[1].app.store().mailbox().load_ticket(peer, account)
                        .unwrap().is_some()
                    && devices.iter().all(|device| {
                        let pin = mailbox.catalog.stores().next().unwrap().pin();
                        let repo = device.app.store().mailbox();
                        let snapshot = repo
                            .prepare_slot(
                                device.account(),
                                device.keys(),
                                pin.store_id(),
                                pin.service_key(),
                                None,
                            )
                            .unwrap()
                            .own_grant_snapshot(device.app.store(), device.keys())
                            .unwrap();
                        // Local tickets alone do not prove the store installed their grants.
                        repo.store_control(device.account(), pin.store_id())
                            .unwrap()
                            .is_some_and(|row| row.ready && row.grant_digest == snapshot.digest())
                    })
            },
        )
        .await;
        let full = inviter
            .network()
            .prepare_friend_invite(now_ms())
            .await
            .unwrap()
            .friend_invite;
        assert!(full.discovery().unwrap().ext.mailbox.is_some());
        assert!(full.discovery().unwrap().ext.direct_card.is_none());
        inviter.stop().await;
        let offline = requester.send_text(account, "Mailbox starts working without a new invite");
        // Custody must be observed before taking the sender away.
        until(
            &mut [&mut requester],
            account,
            "offline DM custody",
            Duration::from_secs(30),
            |devices| super::offline::custodied(devices[0], &[offline]),
        )
        .await;
        requester.stop().await;
        inviter.start(&mailbox).await;
        until(
            &mut [&mut inviter],
            peer,
            "offline mailbox DM after direct friendship",
            SIBLING_BOUND,
            |devices| devices[0].holds(offline),
        )
        .await;
        shut_down([inviter, requester], mailbox).await;
    })
    .await
    .unwrap();
}
