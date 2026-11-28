//! Verified mailbox placement remains available while live-card sync is pending.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_current_peer_without_a_live_card_keeps_its_mailbox_delivery_route() {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(180), async {
        let mailbox = Mailbox::start().await;
        let (mailbox, [mut d1, mut d2, mut d3, mut friend]) =
            three_siblings_and_a_friend_on_task(mailbox).await;
        let account = d1.account();
        let peer = friend.account();
        until(
            &mut [&mut d1, &mut d2, &mut d3, &mut friend],
            peer,
            "the sender's verified contact ticket",
            Duration::from_secs(60),
            |devices| {
                devices[0]
                    .app
                    .store()
                    .mailbox()
                    .load_ticket(account, peer)
                    .unwrap()
                    .is_some()
            },
        )
        .await;
        for device in [&mut d1, &mut d2, &mut d3, &mut friend] {
            device.stop().await;
        }
        d1.app.store().hub_cards().remove_account(peer).unwrap();
        let (authority, _) = d1
            .app
            .store()
            .peer_governance()
            .snapshot_with_guard(account, peer)
            .unwrap();
        assert!(!authority.unwrap().frontier.refresh_required);
        assert!(d1.app.store().hub_cards().current(peer).unwrap().is_none());
        d1.start(&mailbox).await;
        assert_eq!(
            d1.network().route_report().unwrap().delivery_routes,
            1,
            "verified mailbox authority must supply a route while the live card is absent"
        );
        let delivery = d1.send_text(peer, "mailbox without a live card");
        until(
            &mut [&mut d1],
            peer,
            "mailbox custody without a live card",
            Duration::from_secs(30),
            |devices| {
                devices[0]
                    .app
                    .store()
                    .mailbox()
                    .send_observation(hub_store::mailbox::send_intent::SendKey {
                        account,
                        logical_id: delivery,
                        revision: 0,
                        kind: hub_core::mailbox::copy::InnerKind::PACKET,
                    })
                    .unwrap()
                    .is_some_and(|row| row.ever_committed)
            },
        )
        .await;
        friend.start(&mailbox).await;
        until(
            &mut [&mut d1, &mut friend],
            peer,
            "the cardless mailbox DM at its recipient",
            SIBLING_BOUND,
            |devices| devices[1].holds(delivery),
        )
        .await;
        let reply = friend.send_text(account, "current-root peer without a live card");
        until(
            &mut [&mut d1, &mut friend],
            peer,
            "the accepted peer's inbound DM without its live card",
            SIBLING_BOUND,
            |devices| devices[0].holds(reply),
        )
        .await;
        shut_down([d1, d2, d3, friend], mailbox).await;
    })
    .await
    .expect("cardless mailbox delivery stays bounded");
}
