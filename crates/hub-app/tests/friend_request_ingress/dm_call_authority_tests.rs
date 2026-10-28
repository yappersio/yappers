//! Real ring handshakes and real signed local friendship decisions.
use super::*;
use hub_app::DmCallEndReason;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[tokio::test]
async fn dm_call_outgoing_ring_stops_on_local_block_and_releases_media_and_call_slot() {
    let pair = dm_call_pair().await;
    let (media, io) = live_audio_media_channel();
    let started = pair
        .caller
        .app
        .dm_calls()
        .start(pair.callee_account, io, false)
        .unwrap();
    dm_call_until(&pair.callee, |view| view.is_some()).await;
    pair.caller
        .app
        .friend_private_decisions()
        .block(&pair.caller_device, pair.callee_account, now())
        .unwrap();
    let records = timeout(Duration::from_secs(2), dm_call_records(&pair.caller, 1))
        .await
        .unwrap();
    assert_eq!(records[0].end_reason, Some(DmCallEndReason::BlockedLocally));
    assert_eq!(records[0].owner, started.owner);
    assert!(media.is_stopped());
    dm_call_until(&pair.caller, |view| view.is_none()).await;
    dm_call_until(&pair.callee, |view| view.is_none()).await;
    assert!(pair.caller.app.dm_calls().join_space_voice(|| ()).is_ok());
    pair.caller
        .app
        .friend_private_decisions()
        .unblock(&pair.caller_device, pair.callee_account, now() + 1)
        .unwrap();
    // Unblocking ends the private restriction, not the closed friendship.
    // The released slot is usable above, but this peer needs a new acceptance.
    let (again, io) = live_audio_media_channel();
    assert_eq!(
        pair.caller
            .app
            .dm_calls()
            .start(pair.callee_account, io, false),
        Err(DmCallError::NotAContact)
    );
    assert!(again.is_stopped());
    assert!(pair.caller.app.dm_calls().current().is_none());
    assert!(pair.callee.app.dm_calls().current().is_none());
    assert_eq!(pair.caller.records.borrow().len(), 1);
    pair.caller.router.shutdown().await.unwrap();
    pair.callee.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn dm_call_incoming_ring_stops_on_real_unfriend_without_inventing_a_remote_block() {
    let pair = dm_call_pair().await;
    let (_media, io) = live_audio_media_channel();
    pair.caller
        .app
        .dm_calls()
        .start(pair.callee_account, io, false)
        .unwrap();
    dm_call_until(&pair.callee, |view| view.is_some()).await;
    pair.callee
        .app
        .friend_private_decisions()
        .remove_friend(&pair.callee_device, pair.caller_account, now())
        .unwrap();
    let records = timeout(Duration::from_secs(2), dm_call_records(&pair.callee, 1))
        .await
        .unwrap();
    assert_eq!(records[0].end_reason, Some(DmCallEndReason::ContactEnded));
    assert!(pair.callee.app.dm_calls().join_space_voice(|| ()).is_ok());
    assert_ne!(
        dm_call_records(&pair.caller, 1).await[0].end_reason,
        Some(DmCallEndReason::BlockedLocally)
    );
    pair.caller.router.shutdown().await.unwrap();
    pair.callee.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn dm_call_queued_accept_cannot_start_media_after_a_local_block() {
    let pair = dm_call_pair().await;
    let (_caller_media, io) = live_audio_media_channel();
    let started = pair
        .caller
        .app
        .dm_calls()
        .start(pair.callee_account, io, false)
        .unwrap();
    dm_call_until(&pair.callee, |view| view.is_some()).await;
    let (media, io) = live_audio_media_channel();
    assert_eq!(
        pair.callee
            .app
            .dm_calls()
            .accept(started.call_id, io)
            .unwrap()
            .phase,
        DmCallPhase::Connecting
    );
    // Both are synchronous: the current-thread runtime cannot consume Accept
    // before the authority change and invalidation have happened.
    pair.callee
        .app
        .friend_private_decisions()
        .block(&pair.callee_device, pair.caller_account, now())
        .unwrap();
    let records = timeout(Duration::from_secs(2), dm_call_records(&pair.callee, 1))
        .await
        .unwrap();
    assert_eq!(records[0].end_reason, Some(DmCallEndReason::BlockedLocally));
    assert_eq!(records[0].connected_at_ms, None);
    assert!(media.is_stopped());
    assert!(pair.callee.app.dm_calls().join_space_voice(|| ()).is_ok());
    pair.caller.router.shutdown().await.unwrap();
    pair.callee.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn dm_call_connected_media_stops_promptly_for_block_and_unfriend() {
    for blocked in [true, false] {
        let pair = dm_call_pair().await;
        let (caller_media, io) = live_audio_media_channel();
        let started = pair
            .caller
            .app
            .dm_calls()
            .start(pair.callee_account, io, false)
            .unwrap();
        dm_call_until(&pair.callee, |view| view.is_some()).await;
        let (callee_media, io) = live_audio_media_channel();
        pair.callee
            .app
            .dm_calls()
            .accept(started.call_id, io)
            .unwrap();
        dm_call_until(&pair.caller, dm_call_in_progress).await;
        dm_call_until(&pair.callee, dm_call_in_progress).await;
        if blocked {
            pair.caller
                .app
                .friend_private_decisions()
                .block(&pair.caller_device, pair.callee_account, now())
                .unwrap();
        } else {
            pair.caller
                .app
                .friend_private_decisions()
                .remove_friend(&pair.caller_device, pair.callee_account, now())
                .unwrap();
        }
        let records = timeout(Duration::from_secs(2), dm_call_records(&pair.caller, 1))
            .await
            .unwrap();
        assert_eq!(
            records[0].end_reason,
            Some(if blocked {
                DmCallEndReason::BlockedLocally
            } else {
                DmCallEndReason::ContactEnded
            })
        );
        assert!(records[0].connected_at_ms.is_some());
        assert!(caller_media.is_stopped());
        timeout(Duration::from_secs(2), callee_media.stopped())
            .await
            .unwrap();
        assert!(pair.caller.app.dm_calls().join_space_voice(|| ()).is_ok());
        pair.caller.router.shutdown().await.unwrap();
        pair.callee.router.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn dm_call_current_winner_device_revoke_wakes_the_call_without_waiting_for_media_polling() {
    let pair = dm_call_pair().await;
    let (caller_media, io) = live_audio_media_channel();
    let started = pair
        .caller
        .app
        .dm_calls()
        .start(pair.callee_account, io, false)
        .unwrap();
    dm_call_until(&pair.callee, |view| view.is_some()).await;
    let (_callee_media, io) = live_audio_media_channel();
    pair.callee
        .app
        .dm_calls()
        .accept(started.call_id, io)
        .unwrap();
    dm_call_until(&pair.caller, dm_call_in_progress).await;
    let original = AccountFixture::new(RECEIVER_MNEMONIC, 151);
    assert_eq!(original.device.device_id(), pair.callee_device.device_id());
    let sibling = DeviceKeyBundle::generate(1, &mut PatternEntropy(221)).unwrap();
    let endpoint = SecretKey::from_bytes(&[222; 32]);
    let initial = original.proof.governance_operations.as_slice()[0].clone();
    let authorize = original
        .root
        .authorize_device(
            &sibling,
            IrohEndpointId::from_bytes(*endpoint.public().as_bytes()),
            original.proof.manifest.id_body.mailbox_inbox_id,
            GovernanceRefs::new(vec![initial.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let revoke = original
        .root
        .revoke_device(
            original.device.device_id(),
            original.device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![authorize.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut operations = vec![initial, authorize, revoke];
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let manifest = validate_complete_governance(pair.callee_account, &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest,
        governance_operations: GovernanceProofOperations::new(operations).unwrap(),
        checkpoint: None,
    };
    let card = card_for(&original.root, &sibling, &proof, 2);
    pair.caller.app.import_hub_card(&card).unwrap();
    let records = timeout(Duration::from_secs(2), dm_call_records(&pair.caller, 1))
        .await
        .expect("peer authority broadcast wakes the active call before five-second polling");
    // The revoke freezes the winner device's lanes at 0, so the rebuilt view no longer holds the
    // friendship that device signed: the call ends as a contact that ended.
    assert_eq!(records[0].end_reason, Some(DmCallEndReason::ContactEnded));
    assert!(caller_media.is_stopped());
    assert!(pair.caller.app.dm_calls().join_space_voice(|| ()).is_ok());
    pair.caller.router.shutdown().await.unwrap();
    pair.callee.router.shutdown().await.unwrap();
}
