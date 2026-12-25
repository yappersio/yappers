use super::*;
use crate::InitialVaultProtector;
use hub_crypto::VaultPassword;

#[tokio::test]
async fn subscription_precedes_authority_change_and_lagged_rechecks_but_unrelated_events_do_not() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let password = VaultPassword::new("dm-call-authority-race");
    let initialized = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let identity = initialized.account().identity();
    let device = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .into_shared_signing_device();
    let peer = AccountId::from_bytes([0x67; 32]);
    let receiver = app.subscribe_state_invalidations();
    let view = DmCallView {
        owner: DmCallOwner {
            account_id: identity.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            attachment: 1,
        },
        call_id: fresh_call_id().unwrap(),
        peer_account_id: peer,
        video: false,
        direction: DmCallDirection::Outgoing,
        phase: DmCallPhase::Ringing,
        started_at_ms: wall_ms(),
        connected_at_ms: None,
        peer_ringing: false,
    };
    let mut call = Call::new(
        &app,
        view,
        None,
        Some((identity.account_id(), Arc::clone(&device))),
        receiver,
        app.subscribe_peer_authority_changes(),
    );
    app.friend_private_decisions()
        .block(&device, peer, wall_ms())
        .unwrap();
    let queued = call
        .invalidations
        .try_recv()
        .expect("decision was subscribed before authority check");
    let unrelated = StateInvalidation {
        account_id: identity.account_id(),
        scopes: crate::state_invalidation::BoundedInvalidationScopes::try_from_scopes([
            StateInvalidationScope::Activity,
        ])
        .unwrap(),
        ..queued.clone()
    };
    assert!(call.invalidated(Ok(unrelated)).is_ok());
    let other = StateInvalidation {
        account_id: AccountId::from_bytes([0x68; 32]),
        ..queued.clone()
    };
    assert!(call.invalidated(Ok(other)).is_ok());
    assert_eq!(call.end_reason, None);
    assert!(
        call.invalidated(Err(broadcast::error::RecvError::Lagged(1)))
            .is_err()
    );
    assert_eq!(call.end_reason, Some(DmCallEndReason::BlockedLocally));
    call.end_reason = None;
    assert!(call.invalidated(Ok(queued)).is_err());
    assert_eq!(call.end_reason, Some(DmCallEndReason::BlockedLocally));
    assert!(
        call.invalidated(Err(broadcast::error::RecvError::Closed))
            .is_ok()
    );
    assert!(!call.invalidations_open);
}

#[tokio::test]
async fn retiring_one_invalid_ring_keeps_a_queued_other_device_result_and_late_events_cannot_end_its_media()
 {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let view = DmCallView {
        owner: DmCallOwner {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
            attachment: 1,
        },
        call_id: fresh_call_id().unwrap(),
        peer_account_id: AccountId::from_bytes([3; 32]),
        video: false,
        direction: DmCallDirection::Outgoing,
        phase: DmCallPhase::Ringing,
        started_at_ms: wall_ms(),
        connected_at_ms: None,
        peer_ringing: true,
    };
    let (media, io) = crate::live_audio_media_channel();
    let mut call = Call::new(
        &app,
        view,
        Some(io),
        None,
        app.subscribe_state_invalidations(),
        app.subscribe_peer_authority_changes(),
    );
    let (first, first_peer) = memory::MemoryRing::pair();
    let old_link = call.add_link(RingSession::Memory(first));
    // The second dial may be complete already, but its queued result still counts.
    call.pending_dials = 1;
    let (second, second_peer) = memory::MemoryRing::pair();
    call.retire_ring_links(&[old_link]);
    assert!(call.recheck(None).is_ok());
    assert_eq!(call.end_reason, None);
    call.dial_finished(Dialed {
        target: RingTarget::Memory(hub_core::ids::DeviceId::from_bytes([2; 32])),
        started: Instant::now(),
        session: Ok(RingSession::Memory(second)),
    });
    assert_eq!(call.pending_dials, 0);
    let next_link = *call.links.keys().next().unwrap();
    assert!(
        call.outgoing_event(next_link, LinkEvent::Signal(CallSignal::Accept))
            .is_none()
    );
    assert_eq!(call.view.phase, DmCallPhase::InCall);
    assert!(call.outgoing_event(old_link, LinkEvent::Closed).is_none());
    assert_eq!(call.view.phase, DmCallPhase::InCall);
    call.finish(DmCallOutcome::Completed);
    assert!(media.is_stopped());
    drop((first_peer, second_peer));
}
