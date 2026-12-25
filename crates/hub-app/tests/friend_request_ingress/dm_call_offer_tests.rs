//! The offer that wakes a callee's closed phone, beside the real rings of the call.
use super::*;
use hub_store::OutboxState;
use std::sync::atomic::{AtomicBool, Ordering};

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn queued_offers(side: &DmCallSide) -> Vec<hub_store::OutboxDelivery> {
    side.app
        .store()
        .outbox()
        .pending_due(u64::MAX, 100)
        .unwrap()
        .into_iter()
        .filter(|delivery| {
            delivery.envelope.content_type.as_str() == hub_core::audio::AUDIO_OFFER_CONTENT_TYPE
        })
        .collect()
}

async fn queued_offer(side: &DmCallSide) -> hub_store::OutboxDelivery {
    timeout(Duration::from_secs(5), async {
        loop {
            if let Some(offer) = queued_offers(side).pop() {
                return offer;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the call queues its offer")
}

async fn offer_ends(side: &DmCallSide, offer: &hub_store::OutboxDelivery) {
    timeout(Duration::from_secs(5), async {
        loop {
            let state = side
                .app
                .store()
                .outbox()
                .status(offer.envelope.delivery_id)
                .unwrap()
                .unwrap()
                .state;
            if state == OutboxState::Cancelled {
                return;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the offer is withdrawn");
}

/// The caller's dials find the callee only while the returned switch is on.
fn gated_dials(pair: &DmCallPair) -> (Arc<AtomicBool>, DmCallNetwork) {
    let reachable = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&reachable);
    let address = pair.callee.router.endpoint().addr();
    let network = pair.caller.app.dm_calls().attach_network(
        pair.caller.router.endpoint().clone(),
        pair.caller_account,
        Arc::clone(&pair.caller_device),
        Arc::new(move |_: IrohEndpointId| gate.load(Ordering::SeqCst).then(|| address.clone())),
    );
    (reachable, network)
}

fn callee_ingress(pair: &DmCallPair) -> FriendPacketIngress {
    FriendPacketIngress::new(
        Arc::clone(&pair.callee.app),
        Arc::clone(&pair.callee_device),
        AccountFixture::new(RECEIVER_MNEMONIC, 151).proof_bytes(),
    )
    .unwrap()
}

#[tokio::test]
async fn a_call_to_an_unreached_callee_queues_exactly_one_offer_until_it_ends() {
    let pair = dm_call_pair().await;
    let (_reachable, _network) = gated_dials(&pair);
    let (_media, io) = live_audio_media_channel();
    let call = pair
        .caller
        .app
        .dm_calls()
        .start(pair.callee_account, io)
        .unwrap();
    let offer = queued_offer(&pair.caller).await;
    assert_eq!(offer.envelope.to_account, pair.callee_account);
    assert_eq!(offer.envelope.payload_class, PayloadClass::SESSION_CONTROL);
    assert_eq!(
        offer.envelope.expires_at_ms.unwrap() - offer.envelope.created_at_ms,
        35_000,
        "it lives as long as the callee may ring"
    );
    assert!(
        pair.caller
            .app
            .store()
            .audio_sessions()
            .get(pair.caller_account, call.call_id)
            .unwrap()
            .is_none(),
        "the offer never carries the call's id"
    );
    // Redials queue no other one.
    sleep(Duration::from_secs(4)).await;
    let offers = queued_offers(&pair.caller);
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].envelope.delivery_id, offer.envelope.delivery_id);

    pair.caller.app.dm_calls().hang_up();
    offer_ends(&pair.caller, &offer).await;
    assert!(queued_offers(&pair.caller).is_empty());
    pair.caller.router.shutdown().await.unwrap();
    pair.callee.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_answered_call_withdraws_its_offer_while_it_runs() {
    let pair = dm_call_pair().await;
    let (_caller_media, io) = live_audio_media_channel();
    let call = pair
        .caller
        .app
        .dm_calls()
        .start(pair.callee_account, io)
        .unwrap();
    let offer = queued_offer(&pair.caller).await;
    dm_call_until(&pair.callee, |view| view.is_some()).await;
    let (_callee_media, io) = live_audio_media_channel();
    pair.callee.app.dm_calls().accept(call.call_id, io).unwrap();
    dm_call_until(&pair.caller, dm_call_in_progress).await;
    offer_ends(&pair.caller, &offer).await;
    assert!(dm_call_in_progress(pair.caller.app.dm_calls().current()));
    pair.caller.app.dm_calls().hang_up();
    pair.caller.router.shutdown().await.unwrap();
    pair.callee.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_blocked_or_removed_contact_gets_no_offer() {
    for blocked in [true, false] {
        let pair = dm_call_pair().await;
        let decisions = pair.caller.app.friend_private_decisions();
        if blocked {
            decisions
                .block(&pair.caller_device, pair.callee_account, now())
                .unwrap();
        } else {
            decisions
                .remove_friend(&pair.caller_device, pair.callee_account, now())
                .unwrap();
        }
        let (_media, io) = live_audio_media_channel();
        assert_eq!(
            pair.caller.app.dm_calls().start(pair.callee_account, io),
            Err(DmCallError::NotAContact)
        );
        sleep(Duration::from_millis(300)).await;
        assert!(queued_offers(&pair.caller).is_empty());
        pair.caller.router.shutdown().await.unwrap();
        pair.callee.router.shutdown().await.unwrap();
    }
}

/// The phone that its push woke takes in the caller's own offer and then its ring. Releases up to
/// 0.0.3 take a ring only while no session is stored under its id, which holds here.
#[tokio::test]
async fn a_callee_that_stored_the_calls_offer_first_still_rings() {
    let pair = dm_call_pair().await;
    let (reachable, _network) = gated_dials(&pair);
    let (_media, io) = live_audio_media_channel();
    let call = pair
        .caller
        .app
        .dm_calls()
        .start(pair.callee_account, io)
        .unwrap();
    let offer = queued_offer(&pair.caller)
        .await
        .prepare_for_test(&pair.caller.app, &pair.caller_device);
    let activity = |side: &DmCallSide, account| {
        (
            side.app.store().packet_activity().count(account).unwrap(),
            side.app.activity().recent(account, 50).unwrap().len(),
        )
    };
    let before = activity(&pair.callee, pair.callee_account);
    callee_ingress(&pair)
        .receive_from_mailbox_test(offer.packet)
        .unwrap();
    let after = activity(&pair.callee, pair.callee_account);
    assert_eq!(after, (before.0 + 1, before.1), "stored, and never listed");
    assert!(
        pair.caller
            .app
            .activity()
            .recent(pair.caller_account, 50)
            .unwrap()
            .iter()
            .all(|item| item.delivery_id != offer.delivery.envelope.delivery_id)
    );
    assert!(
        pair.callee
            .app
            .store()
            .audio_sessions()
            .get(pair.callee_account, call.call_id)
            .unwrap()
            .is_none(),
        "what the released check asks"
    );
    reachable.store(true, Ordering::SeqCst);
    let ring = dm_call_until(&pair.callee, |view| view.is_some())
        .await
        .unwrap();
    assert_eq!(ring.call_id, call.call_id);
    pair.caller.app.dm_calls().hang_up();
    pair.caller.router.shutdown().await.unwrap();
    pair.callee.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_offer_with_the_calls_own_id_does_not_stop_its_ring() {
    let pair = dm_call_pair().await;
    let (reachable, _network) = gated_dials(&pair);
    let (_media, io) = live_audio_media_channel();
    let call = pair
        .caller
        .app
        .dm_calls()
        .start(pair.callee_account, io)
        .unwrap();
    let caller = AccountFixture::new(SENDER_MNEMONIC, 141);
    let callee = AccountFixture::new(RECEIVER_MNEMONIC, 151);
    let created_at_ms = now();
    let offer = AudioOffer {
        ext: Default::default(),
        version: WireVersion::new(),
        context: AudioSessionContext {
            session_id: call.call_id,
            offerer: participant(
                pair.caller_account,
                &pair.caller_device,
                &caller.proof.manifest.decode().unwrap(),
            ),
            answerer: participant(
                pair.callee_account,
                &pair.callee_device,
                &callee.proof.manifest.decode().unwrap(),
            ),
            scope: AudioScope {
                kind: AudioScopeKind::DIRECT,
                room_id: None,
                room_authority: None,
            },
            codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
            channels: AUDIO_CHANNELS,
            sample_rate_hz: AUDIO_SAMPLE_RATE_HZ,
            frame_duration_ms: AUDIO_FRAME_DURATION_MS,
            min_bitrate_bps: AUDIO_MIN_BITRATE_BPS,
            max_bitrate_bps: AUDIO_MAX_BITRATE_BPS,
            max_duration_ms: 24 * 60 * 60 * 1_000,
        },
        created_at_ms,
        expires_at_ms: created_at_ms + 60_000,
    };
    let authored = pair
        .caller
        .app
        .audio_control_authoring()
        .offer(
            Arc::clone(&pair.caller_device),
            caller.proof_bytes(),
            offer,
            &mut PatternEntropy(211),
        )
        .unwrap()
        .prepare_for_test(&pair.caller.app, &pair.caller_device);
    callee_ingress(&pair)
        .receive_from_mailbox_test(authored.packet)
        .unwrap();
    reachable.store(true, Ordering::SeqCst);
    let ring = dm_call_until(&pair.callee, |view| view.is_some())
        .await
        .unwrap();
    assert_eq!(ring.call_id, call.call_id);
    pair.caller.app.dm_calls().hang_up();
    pair.caller.router.shutdown().await.unwrap();
    pair.callee.router.shutdown().await.unwrap();
}
