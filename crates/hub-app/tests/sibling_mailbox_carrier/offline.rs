use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_returning_friend_gets_a_paired_senders_offline_dm_edit_and_reaction() {
    offline_peer_catchup(1, &[3]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn returning_recipient_siblings_get_every_dm_edit_and_reaction_after_the_sender_stops() {
    offline_peer_catchup(3, &[1, 2]).await;
}

async fn offline_peer_catchup(sender: usize, returning: &[usize]) {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(180), async {
        let mailbox = Mailbox::start().await;
        let (mailbox, mut devices) = three_siblings_and_a_friend_on_task(mailbox).await;
        let account = devices[sender].account();
        let peer = devices[returning[0]].account();
        for index in returning {
            devices[*index].stop().await;
        }
        let packets = offline_changes(&devices[sender], peer);
        until(
            &mut devices.iter_mut().collect::<Vec<_>>(),
            peer,
            "every offline packet has mailbox custody",
            Duration::from_secs(60),
            |devices| custodied(devices[sender], &packets),
        )
        .await;
        for device in &mut devices {
            device.stop().await;
        }
        for index in returning {
            devices[*index].start(&mailbox).await;
            until(
                &mut [&mut devices[*index]],
                account,
                "offline DMs and changes",
                SIBLING_BOUND,
                |devices| shows_changes(devices[0], account, &packets),
            )
            .await;
            devices[*index].stop().await;
        }
        assert!(
            devices[sender].network.is_none(),
            "the sender is still offline"
        );
        shut_down(devices, mailbox).await;
    })
    .await
    .unwrap();
}

fn offline_changes(sender: &Device, peer: AccountId) -> [DeliveryId; 4] {
    let account = sender.account();
    let dm = sender.send_text(peer, "first offline DM");
    let second = sender.send_text(peer, "second offline DM");
    let edit = sender
        .app
        .message_history()
        .edit_draft(sender.keys(), account, peer, dm, "offline edit")
        .unwrap();
    let edit_id = sender.send(peer, edit);
    let reaction = sender
        .app
        .message_history()
        .reaction_draft(sender.keys(), account, peer, dm, EMOJI, true)
        .unwrap();
    [dm, second, edit_id, sender.send(peer, reaction)]
}

pub(super) fn custodied(sender: &Device, packets: &[DeliveryId]) -> bool {
    packets.iter().all(|id| {
        let revision = sender
            .app
            .store()
            .outbox()
            .get(*id)
            .unwrap()
            .map_or(0, |delivery| delivery.envelope.delivery_revision);
        sender
            .app
            .store()
            .mailbox()
            .send_observation(hub_store::mailbox::send_intent::SendKey {
                account: sender.account(),
                logical_id: *id,
                revision,
                kind: hub_core::mailbox::copy::InnerKind::PACKET,
            })
            .unwrap()
            .is_some_and(|row| row.ever_committed)
    })
}

fn shows_changes(device: &Device, peer: AccountId, packets: &[DeliveryId; 4]) -> bool {
    device.conversation(peer).is_some_and(|page| {
        page.messages.iter().any(|m| {
            m.delivery_id == packets[0]
                && m.text == "offline edit"
                && m.reactions.len() == 1
                && m.reactions[0].emoji == EMOJI
        }) && page
            .messages
            .iter()
            .any(|m| m.delivery_id == packets[1] && m.text == "second offline DM")
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_future_stamped_dm_gets_mailbox_custody_on_its_first_wake() {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(Duration::from_secs(180), async {
        let mailbox = Mailbox::start().await;
        let (mailbox, [mut d1, mut d2, mut d3, mut friend]) =
            three_siblings_and_a_friend_on_task(mailbox).await;
        let peer = friend.account();
        d1.network().prepare_friend_invite(now_ms()).await.unwrap();
        assert!(
            d1.app
                .store()
                .mailbox()
                .load_ticket(d1.account(), peer)
                .unwrap()
                .is_some()
        );
        friend.stop().await;
        let future = now_ms() + 150_000;
        let draft = d1
            .app
            .message_history()
            .direct_message(d1.account(), peer, "ahead of the clock", None)
            .unwrap();
        let sent = enqueue_friend_packet_for_retry(
            &d1.app,
            d1.keys(),
            d1.account(),
            peer,
            draft.content_type,
            &draft.payload,
            future,
        )
        .unwrap();
        let envelope = d1
            .app
            .store()
            .outbox()
            .get(sent.delivery_id)
            .unwrap()
            .unwrap()
            .envelope;
        assert!(envelope.created_at_ms >= future);
        until(
            &mut [&mut d1, &mut d2, &mut d3],
            peer,
            "future-stamped first wake custody",
            Duration::from_secs(8),
            |devices| custodied(devices[0], &[sent.delivery_id]),
        )
        .await;
        shut_down([d1, d2, d3, friend], mailbox).await;
    })
    .await
    .unwrap();
}
