//! The T49 comparison tests named in the spec, against the real pairing service.

use hub_core::limits::PAIRING_COMPARISON_TTL_MS;

use super::*;

/// #79: the existing device shows the code; the new device scans it and both people match.
#[tokio::test]
async fn reverse_pairing_with_matching_words_completes() {
    let Approver {
        _directory,
        app,
        mut supervisor,
        _mailbox,
    } = Approver::start(0x50).await;
    let account_id = app.store().local_identity().unwrap().unwrap().account_id();
    let opened = supervisor.open_pairing_invitation().await.unwrap();
    let invitation = hub_core::pairing_code::decode_pairing_invitation(opened.code()).unwrap();
    let invitation_session = invitation.session_id;
    let joiner_directory = tempfile::tempdir().unwrap();
    let joiner = Arc::new(crate::HubApp::open(Some(joiner_directory.path())).unwrap());
    let pending = PendingDevicePairing::start_from_invitation(
        Arc::clone(&joiner),
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
        invitation,
    )
    .await
    .unwrap();
    assert_eq!(pending.session_id(), invitation_session);
    let joiner_task = tokio::spawn(pending.complete_with_match_for_test());
    let claimed = opened.handle.claimed().await.unwrap();
    assert_eq!(claimed.qr().offer.session_id, invitation_session);
    let begun = supervisor
        .begin_pairing_approval(
            claimed.qr(),
            crate::PairingOrigin::OwnInvitation(opened.handle.clone()),
        )
        .await
        .unwrap();
    let _ = begun.prompt();
    let confirmed = begun
        .finish_comparison(Some(PairingComparisonDecision::Match))
        .await
        .unwrap();
    let report = supervisor.finish_pairing_approval(confirmed).await.unwrap();
    assert_eq!(report.bootstrap.account_id, account_id);
    let joined = tokio::time::timeout(Duration::from_secs(30), joiner_task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(joined.identity.account_id(), account_id);
    assert_eq!(joined.identity.device_id(), report.bootstrap.device_id);
    supervisor.shutdown().await.unwrap();
}

/// #79: a reverse approval that fails ends the code, so the session id is terminal on the
/// approver whatever the outcome. A later X0 for it is a used code (close code 5).
#[tokio::test]
async fn a_failed_reverse_approval_ends_the_code() {
    use hub_core::{
        bounded::BoundedString,
        pairing::{PairingDirectAddresses, PairingRelayUrls, PairingSessionOffer},
        wire::{PairingMode, PairingNonce, WireVersion},
    };

    let Approver {
        _directory,
        app: _approver_app,
        mut supervisor,
        _mailbox,
    } = Approver::start(0x51).await;
    let opened = supervisor.open_pairing_invitation().await.unwrap();
    let invitation = hub_core::pairing_code::decode_pairing_invitation(opened.code()).unwrap();
    let session_id = invitation.session_id;
    let approver_endpoint = invitation.approver_endpoint_id;
    let approver_direct = invitation.direct_addresses.clone();
    let approver_relays = invitation.relay_urls.clone();
    let joiner_directory = tempfile::tempdir().unwrap();
    let joiner = Arc::new(crate::HubApp::open(Some(joiner_directory.path())).unwrap());
    let pending = PendingDevicePairing::start_from_invitation(
        Arc::clone(&joiner),
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
        invitation,
    )
    .await
    .unwrap();
    let mut run = JoinerRun::start(pending);
    let claimed = opened.handle.claimed().await.unwrap();
    let begun = supervisor
        .begin_pairing_approval(
            claimed.qr(),
            crate::PairingOrigin::OwnInvitation(opened.handle.clone()),
        )
        .await
        .unwrap();
    let _ = run.words().await;
    let _ = begun.prompt();
    let result = begun
        .finish_comparison(Some(PairingComparisonDecision::Mismatch))
        .await;
    match result {
        Err(error) => assert!(comparison_mismatch(error)),
        Ok(_) => panic!("a mismatch must not confirm the comparison"),
    }
    assert_eq!(
        opened.handle.end_reason(),
        Some(crate::PairingInvitationEnd::Rejected),
        "a failed approval must end the code"
    );
    assert!(matches!(
        run.finish().await,
        Err(DevicePairingError::ComparisonMismatch | DevicePairingError::ComparisonRejected)
    ));

    let second = EndpointConfig::new(SecretKey::from_bytes(&[0x52; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let device = hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
    let direct = second
        .bound_sockets()
        .first()
        .map(|address| BoundedString::new(address.to_string()).unwrap())
        .into_iter()
        .collect();
    let offer = PairingSessionOffer {
        version: WireVersion::new(),
        mode: PairingMode::INVITATION,
        session_id,
        expires_at_ms: opened.expires_at_ms,
        initiator_endpoint_id: IrohEndpointId::from_bytes(*second.id().as_bytes()),
        initiator_device_id: device.device_id(),
        proposed_device_generation: 1,
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        direct_addresses: PairingDirectAddresses::new(direct).unwrap(),
        relay_urls: PairingRelayUrls::new(vec![]).unwrap(),
        initiator_nonce: PairingNonce::from_bytes([0x53; 32]),
    };
    let destination =
        hub_net::endpoint_addr_from_hints(approver_endpoint, &approver_direct, &approver_relays)
            .unwrap();
    let result = hub_net::PairingClient::new()
        .deliver_invitation_offer(&second, destination, &offer)
        .await;
    assert!(
        matches!(result, Err(hub_net::PairingClientError::InvitationEnded)),
        "the ended session id must answer X0 with close code 5: {result:?}"
    );
    second.close().await;
    supervisor.shutdown().await.unwrap();
}

/// #79 item 7: a code cancelled during C1 reaches the joiner through the comparison-ended
/// close before any handoff, instead of waiting out the 300 second session control window.
#[tokio::test]
async fn joiner_from_a_code_ends_on_the_pinned_approvers_end_close_before_a_handoff() {
    let Approver {
        _directory,
        app: _approver_app,
        mut supervisor,
        _mailbox,
    } = Approver::start(0x53).await;
    let opened = supervisor.open_pairing_invitation().await.unwrap();
    let invitation = hub_core::pairing_code::decode_pairing_invitation(opened.code()).unwrap();
    let joiner_directory = tempfile::tempdir().unwrap();
    let joiner = Arc::new(crate::HubApp::open(Some(joiner_directory.path())).unwrap());
    let pending = PendingDevicePairing::start_from_invitation(
        Arc::clone(&joiner),
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
        invitation,
    )
    .await
    .unwrap();
    let run = JoinerRun::start(pending);
    let claimed = opened.handle.claimed().await.unwrap();
    let handle = opened.handle.clone();
    let beginning = tokio::spawn(async move {
        let result = supervisor
            .begin_pairing_approval(
                claimed.qr(),
                crate::PairingOrigin::OwnInvitation(handle.clone()),
            )
            .await;
        (result, supervisor)
    });
    tokio::task::yield_now().await;
    opened.handle.cancel();
    let (result, supervisor) = beginning.await.unwrap();
    assert!(
        matches!(
            result,
            Err(AccountPairingApprovalError::Invitation(
                crate::PairingInvitationEnd::Cancelled
            ))
        ),
        "the cancelled code must end the approval"
    );
    let joined = tokio::time::timeout(Duration::from_secs(10), run.finish())
        .await
        .expect("the joiner must learn of the end close before its control window");
    assert!(matches!(
        joined,
        Err(DevicePairingError::ComparisonRejected | DevicePairingError::ComparisonMismatch)
    ));
    supervisor.shutdown().await.unwrap();
}

/// #79: close code 5 over a real connection makes the joiner discard its attempt.
#[tokio::test]
async fn joiner_discards_the_attempt_when_the_code_was_ended() {
    let Approver {
        _directory,
        app: _approver_app,
        mut supervisor,
        _mailbox,
    } = Approver::start(0x54).await;
    let opened = supervisor.open_pairing_invitation().await.unwrap();
    let invitation = hub_core::pairing_code::decode_pairing_invitation(opened.code()).unwrap();
    opened.handle.cancel();
    let joiner_directory = tempfile::tempdir().unwrap();
    let joiner = Arc::new(crate::HubApp::open(Some(joiner_directory.path())).unwrap());
    let pending = PendingDevicePairing::start_from_invitation(
        Arc::clone(&joiner),
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
        invitation,
    )
    .await
    .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(20), pending.complete())
        .await
        .expect("the ended code must answer X0 at once");
    assert!(
        matches!(result, Err(DevicePairingError::InvitationEnded)),
        "close code 5 must map to InvitationEnded: {result:?}"
    );
    assert!(
        joiner.store().current_pairing_attempt().unwrap().is_none(),
        "the discarded attempt must leave no pairing record"
    );
    supervisor.shutdown().await.unwrap();
}

/// #79: an approver that never answers X0 spends the delivery window, then discards.
#[tokio::test(start_paused = true)]
async fn joiner_discards_the_attempt_when_the_approver_is_unreachable() {
    use hub_core::{
        bounded::BoundedString,
        pairing::{
            PairingDirectAddresses, PairingInvitation, PairingRelayUrls, PairingSessionSecret,
        },
        wire::{PairingMode, WireVersion},
    };

    let directory = tempfile::tempdir().unwrap();
    let joiner = Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let invitation = PairingInvitation {
        version: WireVersion::new(),
        mode: PairingMode::INVITATION,
        session_id: PairingSessionId::from_bytes([0x54; 16]),
        expires_at_ms: now + 300_000,
        approver_endpoint_id: IrohEndpointId::from_bytes(
            *iroh::SecretKey::from_bytes(&[0x55; 32]).public().as_bytes(),
        ),
        direct_addresses: PairingDirectAddresses::new(vec![
            BoundedString::new("127.0.0.1:1".to_owned()).unwrap(),
        ])
        .unwrap(),
        relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
        session_secret: PairingSessionSecret::from_bytes([0x56; 32]),
        ext: Default::default(),
    };
    let pending = PendingDevicePairing::start_from_invitation(
        Arc::clone(&joiner),
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
        invitation,
    )
    .await
    .unwrap();
    let result = pending.complete().await;
    assert!(
        matches!(result, Err(DevicePairingError::InvitationUnreachable)),
        "an unanswered X0 must end as unreachable: {result:?}"
    );
    assert!(joiner.store().current_pairing_attempt().unwrap().is_none());
}

#[tokio::test]
async fn matching_words_on_both_devices_complete_the_pairing() {
    let Approver {
        _directory,
        app,
        supervisor,
        _mailbox,
    } = Approver::start(0x21).await;
    let account_id = app.store().local_identity().unwrap().unwrap().account_id();
    let joiner = Joiner::start().await;
    let qr = joiner.qr();
    let joined_device = qr.offer.initiator_device_id;
    let (gate, answer) = ChannelGate::new();
    let mut run = JoinerRun::start(joiner.pending);
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let joiner_words = run.words().await;
    let approver_words = gate.prompt().await;
    assert_eq!(
        approver_words.words, joiner_words.words,
        "both devices must show the same four words"
    );
    answer.send(PairingComparisonDecision::Match).unwrap();
    run.answer(PairingComparisonDecision::Match);
    let (result, supervisor) = approval.await.unwrap();
    let report = result.unwrap();
    let joined = run.finish().await.unwrap();
    assert_eq!(joined.identity.device_id(), joined_device);
    assert_eq!(joined.identity.account_id(), report.bootstrap.account_id);
    assert!(account_has_device(&app, account_id, joined_device));
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn unrelated_account_holding_the_code_cannot_add_the_device() {
    let Approver {
        _directory,
        app,
        supervisor,
        _mailbox,
    } = Approver::start_root_closed(0x22).await;
    let account_id = app.store().local_identity().unwrap().unwrap().account_id();
    let second = Joiner::start().await;
    let second_qr = second.qr();
    let second_device = second_qr.offer.initiator_device_id;
    let (gate, answer) = ChannelGate::new();
    let mut second_run = JoinerRun::start(second.pending);
    let approval = spawn_approval(supervisor, second_qr, gate.clone());
    let _ = second_run.words().await;
    let _ = gate.prompt().await;
    answer.send(PairingComparisonDecision::Match).unwrap();
    second_run.answer(PairingComparisonDecision::Mismatch);
    let (result, supervisor) = approval.await.unwrap();
    assert!(
        matches!(
            result,
            Err(AccountPairingApprovalError::Comparison(
                PairingComparisonError::Mismatch
                    | PairingComparisonError::Rejected
                    | PairingComparisonError::TimedOut
            ))
        ),
        "the unrelated approver must end at its own person's answer"
    );
    assert!(
        matches!(
            second_run.finish().await,
            Err(DevicePairingError::ComparisonMismatch)
        ),
        "the new device must see the mismatch"
    );
    assert!(
        !account_has_device(&app, account_id, second_device),
        "the unrelated account must hold no authorization for the new device"
    );
    assert!(
        app.unlock_local_root_platform_user().await.is_err(),
        "the root must never be unlocked by a comparison that did not match"
    );
    assert!(
        second
            .app
            .store()
            .pending_paired_identity()
            .unwrap()
            .is_none(),
        "the new device must stage no identity"
    );
    assert!(second.app.store().local_identity().unwrap().is_none());
    assert!(
        PendingDevicePairing::start(
            Arc::clone(&second.app),
            EndpointMode::LocalOnly,
            &RelayChoice::Default,
        )
        .await
        .is_ok(),
        "the new device must be able to start a fresh code"
    );

    // Second run: the new device's person never answers, so the comparison times out.
    let third = Joiner::start().await;
    let third_qr = third.qr();
    let third_device = third_qr.offer.initiator_device_id;
    let mut third_run = JoinerRun::start(third.pending);
    let approval = spawn_approval(supervisor, third_qr, NoAnswerGate);
    let _ = third_run.words().await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_millis(PAIRING_COMPARISON_TTL_MS + 1)).await;
    let (result, supervisor) = approval.await.unwrap();
    assert!(comparison_timed_out(result.unwrap_err()));
    assert!(matches!(
        third_run.finish().await,
        Err(DevicePairingError::ComparisonTimedOut) | Err(DevicePairingError::ComparisonRejected)
    ));
    assert!(!account_has_device(&app, account_id, third_device));
    assert!(
        third
            .app
            .store()
            .pending_paired_identity()
            .unwrap()
            .is_none()
    );
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn approver_sends_no_authorization_request_before_the_joiner_confirms() {
    let Approver {
        _directory,
        app: _approver_app,
        supervisor,
        _mailbox,
    } = Approver::start(0x23).await;
    let joiner = Joiner::start().await;
    let session_id = joiner.session_id();
    let qr = joiner.qr();
    let (gate, answer) = ChannelGate::new();
    let mut run = JoinerRun::start(joiner.pending);
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let _ = run.words().await;
    let _ = gate.prompt().await;
    answer.send(PairingComparisonDecision::Match).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        crate::pairing_service::authorization_proposals_recorded_for_test(session_id),
        0,
        "no authorization request may reach the joiner before its own person confirms"
    );
    assert!(
        joiner
            .app
            .store()
            .pending_paired_identity()
            .unwrap()
            .is_none(),
        "the joiner must stage nothing before its own person confirms"
    );
    run.answer(PairingComparisonDecision::Match);
    let (result, supervisor) = approval.await.unwrap();
    assert!(
        result.is_ok(),
        "a full matching run must pair: {:?}",
        result.err()
    );
    assert_eq!(
        crate::pairing_service::authorization_proposals_recorded_for_test(session_id),
        1,
        "the authorization request must reach the joiner once both people confirmed"
    );
    let _ = run.finish().await.unwrap();
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn approver_does_not_unlock_the_root_before_both_confirmed() {
    let Approver {
        _directory,
        app,
        supervisor,
        _mailbox,
    } = Approver::start(0x24).await;
    let account_id = app.store().local_identity().unwrap().unwrap().account_id();
    let joiner = Joiner::start().await;
    let session_id = joiner.session_id();
    let qr = joiner.qr();
    let device = qr.offer.initiator_device_id;
    let (gate, answer) = ChannelGate::new();
    let mut run = JoinerRun::start(joiner.pending);
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let _ = run.words().await;
    let _ = gate.prompt().await;
    answer.send(PairingComparisonDecision::Match).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        crate::pairing_comparison::root_unlocks_recorded_for_test(session_id),
        0,
        "the root must stay closed until both people confirmed"
    );
    run.answer(PairingComparisonDecision::Match);
    let (result, supervisor) = approval.await.unwrap();
    assert!(
        result.is_ok(),
        "a full matching run must pair: {:?}",
        result.err()
    );
    assert_eq!(
        crate::pairing_comparison::root_unlocks_recorded_for_test(session_id),
        1,
        "the root is unlocked exactly once after both people confirmed"
    );
    assert!(account_has_device(&app, account_id, device));
    let _ = run.finish().await.unwrap();
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn relay_in_the_middle_shows_different_words() {
    // The attacker runs both ends it can: a fake new device the victim approves, and an
    // approver of its own against the real new device. A relay may forward frames, but each
    // leg derives its words from its own transcript and exporter.
    let victims = Approver::start(0x25).await;
    let attackers = Approver::start(0x26).await;
    let fake_joiner = Joiner::start().await;
    let real_joiner = Joiner::start().await;
    let fake_qr = fake_joiner.qr();
    let real_qr = real_joiner.qr();
    let (victim_gate, victim_answer) = ChannelGate::new();
    let (attacker_gate, attacker_answer) = ChannelGate::new();
    let mut fake_run = JoinerRun::start(fake_joiner.pending);
    let mut real_run = JoinerRun::start(real_joiner.pending);
    let victim_approval = spawn_approval(victims.supervisor, fake_qr, victim_gate.clone());
    let attacker_approval = spawn_approval(attackers.supervisor, real_qr, attacker_gate.clone());
    let fake_words = fake_run.words().await;
    let real_words = real_run.words().await;
    let victim_words = victim_gate.prompt().await;
    let attacker_words = attacker_gate.prompt().await;
    assert_ne!(
        victim_words.words, attacker_words.words,
        "a relay cannot make the two legs show the same words"
    );
    assert_ne!(
        victim_words.words, real_words.words,
        "the victim approver must not show the real new device's words"
    );
    assert_eq!(
        fake_words.words, victim_words.words,
        "the attacker's fake new device shows the victim approver's words"
    );
    victim_answer
        .send(PairingComparisonDecision::Match)
        .unwrap();
    attacker_answer
        .send(PairingComparisonDecision::Match)
        .unwrap();
    fake_run.answer(PairingComparisonDecision::Mismatch);
    real_run.answer(PairingComparisonDecision::Mismatch);
    let (victim_result, victim_supervisor) = victim_approval.await.unwrap();
    let (attacker_result, attacker_supervisor) = attacker_approval.await.unwrap();
    assert!(
        matches!(
            victim_result,
            Err(AccountPairingApprovalError::Comparison(
                PairingComparisonError::Mismatch
                    | PairingComparisonError::Rejected
                    | PairingComparisonError::TimedOut
            ))
        ),
        "neither leg may reach authorization"
    );
    assert!(
        matches!(
            attacker_result,
            Err(AccountPairingApprovalError::Comparison(
                PairingComparisonError::Mismatch
                    | PairingComparisonError::Rejected
                    | PairingComparisonError::TimedOut
            ))
        ),
        "neither leg may reach authorization"
    );
    assert!(fake_run.finish().await.is_err());
    assert!(real_run.finish().await.is_err());
    assert!(
        fake_joiner
            .app
            .store()
            .pending_paired_identity()
            .unwrap()
            .is_none()
    );
    assert!(
        real_joiner
            .app
            .store()
            .pending_paired_identity()
            .unwrap()
            .is_none()
    );
    victim_supervisor.shutdown().await.unwrap();
    attacker_supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn approver_mismatch_ends_the_session_and_the_joiner_learns_it() {
    let Approver {
        _directory,
        app,
        supervisor,
        _mailbox,
    } = Approver::start(0x27).await;
    let account_id = app.store().local_identity().unwrap().unwrap().account_id();
    let joiner = Joiner::start().await;
    let qr = joiner.qr();
    let device = qr.offer.initiator_device_id;
    let (gate, answer) = ChannelGate::new();
    let mut run = JoinerRun::start(joiner.pending);
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let _ = run.words().await;
    let _ = gate.prompt().await;
    answer.send(PairingComparisonDecision::Mismatch).unwrap();
    run.answer(PairingComparisonDecision::Match);
    let (result, supervisor) = approval.await.unwrap();
    assert!(comparison_mismatch(result.unwrap_err()));
    assert!(
        matches!(
            run.finish().await,
            Err(DevicePairingError::ComparisonRejected)
        ),
        "the joining device must learn that the comparison ended"
    );
    assert!(!account_has_device(&app, account_id, device));
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_dropped_decision_counts_as_a_mismatch() {
    let Approver {
        _directory,
        app,
        supervisor,
        _mailbox,
    } = Approver::start(0x2a).await;
    let account_id = app.store().local_identity().unwrap().unwrap().account_id();
    let joiner = Joiner::start().await;
    let qr = joiner.qr();
    let device = qr.offer.initiator_device_id;
    let gate = DroppedSenderGate {
        sender: Arc::default(),
    };
    let mut run = JoinerRun::start(joiner.pending);
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let _ = run.words().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Dropping the person's sender is the host's cancellation path; it reads as Mismatch.
    drop(
        gate.sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take(),
    );
    let (result, supervisor) = approval.await.unwrap();
    assert!(comparison_mismatch(result.unwrap_err()));
    assert!(matches!(
        run.finish().await,
        Err(DevicePairingError::ComparisonRejected)
    ));
    assert!(!account_has_device(&app, account_id, device));
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_wrong_joiner_tag_ends_the_session_on_the_joiner() {
    let Approver {
        _directory,
        app,
        supervisor,
        _mailbox,
    } = Approver::start(0x31).await;
    let account_id = app.store().local_identity().unwrap().unwrap().account_id();
    let approver_endpoint =
        IrohEndpointId::from_bytes(*supervisor.endpoint_addr().unwrap().id.as_bytes());
    let joiner = Joiner::start().await;
    let joiner_service = joiner.pending.comparison_service_for_test();
    let qr = joiner.qr();
    let device = qr.offer.initiator_device_id;
    let (gate, answer) = ChannelGate::new();
    let mut run = JoinerRun::start(joiner.pending);
    // The joiner's next own tag is wrong; the approver must reject it and end the session.
    joiner_service.answer_wrong_comparison_tag_for_test();
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let _ = run.words().await;
    let _ = gate.prompt().await;
    answer.send(PairingComparisonDecision::Match).unwrap();
    run.answer(PairingComparisonDecision::Match);
    let (result, supervisor) = approval.await.unwrap();
    assert!(comparison_rejected(result.unwrap_err()));
    assert!(
        yield_until_peer_end(approver_endpoint).await,
        "the approver must close the joiner with the comparison-ended code"
    );
    assert!(matches!(
        run.finish().await,
        Err(DevicePairingError::ComparisonRejected)
    ));
    assert!(!account_has_device(&app, account_id, device));
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_root_that_cannot_be_unlocked_after_both_confirmed_ends_the_joiner() {
    let Approver {
        _directory,
        app,
        supervisor,
        _mailbox,
    } = Approver::start_root_closed(0x32).await;
    let account_id = app.store().local_identity().unwrap().unwrap().account_id();
    let joiner = Joiner::start().await;
    let qr = joiner.qr();
    let device = qr.offer.initiator_device_id;
    let (gate, answer) = ChannelGate::new();
    let mut run = JoinerRun::start(joiner.pending);
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let _ = run.words().await;
    let _ = gate.prompt().await;
    answer.send(PairingComparisonDecision::Match).unwrap();
    run.answer(PairingComparisonDecision::Match);
    let (result, supervisor) = approval.await.unwrap();
    assert!(
        matches!(result, Err(AccountPairingApprovalError::RootUnlock(_))),
        "a closed root cannot be unlocked by the approval"
    );
    assert!(
        matches!(
            run.finish().await,
            Err(DevicePairingError::ComparisonRejected)
        ),
        "the joiner must learn the session ended, not wait out its control window"
    );
    assert!(!account_has_device(&app, account_id, device));
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_reused_code_is_still_refused_after_a_failed_comparison() {
    let Approver {
        _directory,
        app: _approver_app,
        supervisor,
        _mailbox,
    } = Approver::start(0x2b).await;
    let joiner = Joiner::start().await;
    let pairing_code = joiner
        .pending
        .pairing_code()
        .expect("forward pairing code")
        .to_owned();
    joiner.pending.manual_comparison_for_test();
    let qr = joiner.qr();
    let (gate, answer) = ChannelGate::new();
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let _ = gate.prompt().await;
    answer.send(PairingComparisonDecision::Mismatch).unwrap();
    let (result, mut supervisor) = approval.await.unwrap();
    assert!(comparison_mismatch(result.unwrap_err()));
    // The joiner's router stays up and has consumed the session; give it the close code.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let (second_gate, _second_answer) = ChannelGate::new();
    let second_qr = hub_core::pairing_code::decode_pairing_qr(&pairing_code).unwrap();
    let second = supervisor.approve_pairing(&second_qr, &second_gate).await;
    assert!(
        matches!(
            &second,
            Err(AccountPairingApprovalError::Approval(error))
                if matches!(**error, crate::PairingApprovalError::CodeAlreadyUsed)
        ),
        "a terminal session must refuse the same code again: {second:?}"
    );
    supervisor.shutdown().await.unwrap();
}

/// D2: the comparison waits outside any lock the caller holds. This in-process test drives
/// the split directly: a second approval runs to completion while the first waits.

#[tokio::test]
async fn joiner_comparison_times_out_and_discards_the_attempt() {
    let mut approver = Approver::start(0x2e).await;
    let joiner = Joiner::start().await;
    let qr = joiner.qr();
    let mut run = JoinerRun::start(joiner.pending);
    let begun = approver
        .supervisor
        .begin_pairing_approval(&qr, crate::PairingOrigin::ScannedOffer)
        .await
        .unwrap();
    let _ = run.words().await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_millis(PAIRING_COMPARISON_TTL_MS + 1)).await;
    assert!(
        matches!(
            run.finish().await,
            Err(DevicePairingError::ComparisonTimedOut)
        ),
        "the comparison must end at its own deadline"
    );
    assert!(joiner.app.store().local_identity().unwrap().is_none());
    assert!(
        joiner
            .app
            .store()
            .pending_paired_identity()
            .unwrap()
            .is_none()
    );
    begun.abandon().await;
    approver.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn joiner_can_start_a_fresh_code_after_a_failed_comparison() {
    let Approver {
        _directory,
        app: _approver_app,
        supervisor,
        _mailbox,
    } = Approver::start(0x2f).await;
    let joiner = Joiner::start().await;
    let first_session = joiner.session_id();
    let qr = joiner.qr();
    let (gate, answer) = ChannelGate::new();
    let mut run = JoinerRun::start(joiner.pending);
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let _ = run.words().await;
    let _ = gate.prompt().await;
    answer.send(PairingComparisonDecision::Mismatch).unwrap();
    run.answer(PairingComparisonDecision::Match);
    let (result, supervisor) = approval.await.unwrap();
    assert!(comparison_mismatch(result.unwrap_err()));
    let _ = run.finish().await;
    let fresh = PendingDevicePairing::start(
        Arc::clone(&joiner.app),
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
    )
    .await
    .expect("a failed comparison must allow a fresh code");
    assert_ne!(fresh.session_id(), first_session);
    supervisor.shutdown().await.unwrap();
}
