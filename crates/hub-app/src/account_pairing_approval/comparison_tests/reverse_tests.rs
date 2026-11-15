//! #79 reverse pairing against the real local network: the thief, the photographed code, a
//! second scanner and the code's terminal answers.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hub_core::limits::PAIRING_COMPARISON_TTL_MS;

use super::*;

/// One approver with a freshly opened `hubjoin:` code.
async fn open_reverse(secret: u8) -> (Approver, crate::OpenPairingInvitation) {
    let mut approver = Approver::start(secret).await;
    let opened = approver.supervisor.open_pairing_invitation().await.unwrap();
    (approver, opened)
}

/// A new device that starts the join from `opened`'s code, with its own app and endpoint.
async fn start_phone(
    opened: &crate::OpenPairingInvitation,
) -> (tempfile::TempDir, Arc<HubApp>, PendingDevicePairing) {
    start_phone_from_code(opened.code()).await
}

async fn start_phone_from_code(
    code: &str,
) -> (tempfile::TempDir, Arc<HubApp>, PendingDevicePairing) {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let invitation = hub_core::pairing_code::decode_pairing_invitation(code).unwrap();
    let pending = PendingDevicePairing::start_from_invitation(
        Arc::clone(&app),
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
        invitation,
    )
    .await
    .unwrap();
    (directory, app, pending)
}

fn own(handle: crate::PairingInvitationHandle) -> crate::PairingOrigin {
    crate::PairingOrigin::OwnInvitation(handle)
}

/// A payload from another invitation cannot start this code's approval.
#[tokio::test]
async fn begin_refuses_an_offer_for_another_invitation() {
    let (mut approver, first) = open_reverse(0x67).await;
    let (_first_directory, _first_app, first_pending) = start_phone(&first).await;
    let _first_run = JoinerRun::start(first_pending);
    let first_claim = first.handle.claimed().await.unwrap();

    let second = approver.supervisor.open_pairing_invitation().await.unwrap();
    let (_second_directory, _second_app, second_pending) = start_phone(&second).await;
    let _second_run = JoinerRun::start(second_pending);
    let second_claim = second.handle.claimed().await.unwrap();

    let refused = approver
        .supervisor
        .begin_pairing_approval(
            second_claim.qr(),
            crate::PairingOrigin::OwnInvitation(first.handle.clone()),
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(AccountPairingApprovalError::PairingRuntime(
                crate::PairingRuntimeError::InvitationSessionMismatch
            ))
        ),
        "an offer for another invitation must be refused"
    );
    assert!(first_claim.qr().offer.session_id != second_claim.qr().offer.session_id);
    approver.supervisor.shutdown().await.unwrap();
}

/// G-J1, G-J2 and G-A1 in reverse mode: neither side authorizes before both people answer.
#[tokio::test]
async fn reverse_pairing_refuses_before_either_person_confirms() {
    let (mut approver, opened) = open_reverse(0x60).await;
    let account_id = approver.account_id();
    let (_directory, joiner_app, pending) = start_phone(&opened).await;
    let mut run = JoinerRun::start(pending);
    let claimed = opened.handle.claimed().await.unwrap();
    let device = claimed.qr().offer.initiator_device_id;
    let begun = approver
        .supervisor
        .begin_pairing_approval(claimed.qr(), own(opened.handle.clone()))
        .await
        .unwrap();
    let session = begun.prompt().session_id;
    let joiner_words = run.words().await;
    assert_eq!(begun.prompt().words, joiner_words.words);
    let confirming = tokio::spawn(async move {
        begun
            .finish_comparison(Some(PairingComparisonDecision::Match))
            .await
    });
    // The approver's person answered; the joiner's person has not. The joiner withholds its
    // tag (G-J2), so no authorization request is sent and the root is never unlocked (G-A1).
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        crate::pairing_service::authorization_proposals_recorded_for_test(session),
        0,
        "no authorization request may reach the joiner before its own person confirms"
    );
    assert_eq!(
        crate::pairing_comparison::root_unlocks_recorded_for_test(session),
        0,
        "the root must stay closed until both people confirmed"
    );
    assert!(!account_has_device(&approver.app, account_id, device));
    assert!(
        joiner_app
            .store()
            .pending_paired_identity()
            .unwrap()
            .is_none(),
        "the joiner must stage no identity before its own person confirms"
    );
    run.answer(PairingComparisonDecision::Match);
    let confirmed = confirming.await.unwrap().unwrap();
    let report = approver
        .supervisor
        .finish_pairing_approval(confirmed)
        .await
        .unwrap();
    assert_eq!(report.bootstrap.device_id, device);
    let joined = run.finish().await.unwrap();
    assert_eq!(joined.identity.account_id(), account_id);
    assert!(account_has_device(&approver.app, account_id, device));
    approver.supervisor.shutdown().await.unwrap();
}

/// A photographed code adds nothing on a Mismatch, and nothing when the approver's person never
/// answers: G-A1 stays the only way to `device.authorized`.
#[tokio::test]
async fn photographed_code_cannot_add_a_device_without_the_approvers_match() {
    let mut approver = Approver::start_root_closed(0x61).await;
    let opened = approver.supervisor.open_pairing_invitation().await.unwrap();
    let account_id = approver.account_id();
    let (_directory, _app, pending) = start_phone(&opened).await;
    let mut thief = JoinerRun::start(pending);
    let claimed = opened.handle.claimed().await.unwrap();
    let thief_device = claimed.qr().offer.initiator_device_id;
    let begun = approver
        .supervisor
        .begin_pairing_approval(claimed.qr(), own(opened.handle.clone()))
        .await
        .unwrap();
    let _ = thief.words().await;
    let session = begun.prompt().session_id;
    let result = begun
        .finish_comparison(Some(PairingComparisonDecision::Mismatch))
        .await;
    match result {
        Err(error) => assert!(comparison_mismatch(error)),
        Ok(_) => panic!("a mismatch must not confirm the comparison"),
    }
    assert!(thief.finish().await.is_err());
    assert!(!account_has_device(&approver.app, account_id, thief_device));
    assert_eq!(
        crate::pairing_comparison::root_unlocks_recorded_for_test(session),
        0
    );
    assert!(
        approver
            .app
            .unlock_local_root_platform_user()
            .await
            .is_err(),
        "the root must never be unlocked by a photographed code"
    );

    // A second run: the approver's person never answers, so the comparison times out.
    let second = approver.supervisor.open_pairing_invitation().await.unwrap();
    let (_directory, _app, pending) = start_phone(&second).await;
    let mut thief = JoinerRun::start(pending);
    let claimed = second.handle.claimed().await.unwrap();
    let thief_device = claimed.qr().offer.initiator_device_id;
    let begun = approver
        .supervisor
        .begin_pairing_approval(claimed.qr(), own(second.handle.clone()))
        .await
        .unwrap();
    let _ = thief.words().await;
    let session = begun.prompt().session_id;
    tokio::time::pause();
    let finishing = tokio::spawn(async move { begun.finish_comparison(None).await });
    tokio::time::advance(Duration::from_millis(PAIRING_COMPARISON_TTL_MS + 1)).await;
    let result = finishing.await.unwrap();
    match result {
        Err(error) => assert!(comparison_timed_out(error)),
        Ok(_) => panic!("the words must time out"),
    }
    assert!(
        matches!(
            thief.finish().await,
            Err(DevicePairingError::ComparisonTimedOut | DevicePairingError::ComparisonRejected)
        ),
        "the thief's device must stop at the timed-out words"
    );
    assert!(!account_has_device(&approver.app, account_id, thief_device));
    assert_eq!(
        crate::pairing_comparison::root_unlocks_recorded_for_test(session),
        0
    );
    approver.supervisor.shutdown().await.unwrap();
}

/// The thief claimed first, so the real phone is refused as a used code and never sees words;
/// the thief's session keeps running until the approver's own answer ends it.
#[tokio::test]
async fn photographed_code_leaves_the_real_phone_refused_and_without_words() {
    let (mut approver, opened) = open_reverse(0x62).await;
    let (_thief_directory, _thief_app, pending) = start_phone(&opened).await;
    let mut thief = JoinerRun::start(pending);
    let claimed = opened.handle.claimed().await.unwrap();
    let begun = approver
        .supervisor
        .begin_pairing_approval(claimed.qr(), own(opened.handle.clone()))
        .await
        .unwrap();
    let _ = thief.words().await;
    let _ = begun.prompt();

    // The person's own phone arrives second.
    let (_phone_directory, _phone_app, phone) = start_phone(&opened).await;
    let saw_words = Arc::new(AtomicBool::new(false));
    let word_flag = Arc::clone(&saw_words);
    let refused = tokio::time::timeout(
        Duration::from_secs(20),
        phone.complete_until(std::future::pending::<()>(), move |progress| {
            if matches!(progress, DevicePairingProgress::ComparingWords(_)) {
                word_flag.store(true, Ordering::SeqCst);
            }
        }),
    )
    .await
    .expect("the used code must answer the phone at once");
    assert!(
        matches!(refused, Err(DevicePairingError::InvitationEnded)),
        "the real phone must be told the code no longer works: {refused:?}"
    );
    assert!(
        !saw_words.load(Ordering::SeqCst),
        "the real phone must never show comparison words for another device's claim"
    );

    // The thief's session was not touched by the second scanner; the approver ends it.
    let result = begun
        .finish_comparison(Some(PairingComparisonDecision::Mismatch))
        .await;
    match result {
        Err(error) => assert!(comparison_mismatch(error)),
        Ok(_) => panic!("the thief's comparison must not match"),
    }
    assert!(thief.finish().await.is_err());
    approver.supervisor.shutdown().await.unwrap();
}

/// A thief with the code cannot take a session the real new device already claimed.
#[tokio::test]
async fn thief_cannot_claim_the_real_joiners_session() {
    let (mut approver, opened) = open_reverse(0x63).await;
    let account_id = approver.account_id();
    let (_directory, joiner_app, pending) = start_phone(&opened).await;
    let mut run = JoinerRun::start(pending);
    let claimed = opened.handle.claimed().await.unwrap();
    let real_device = claimed.qr().offer.initiator_device_id;
    let begun = approver
        .supervisor
        .begin_pairing_approval(claimed.qr(), own(opened.handle.clone()))
        .await
        .unwrap();
    let _ = run.words().await;
    let _ = begun.prompt();

    let (_thief_directory, thief_app, thief) = start_phone(&opened).await;
    let refused = tokio::time::timeout(Duration::from_secs(20), thief.complete())
        .await
        .expect("the second scanner must be answered at once");
    assert!(
        matches!(refused, Err(DevicePairingError::InvitationEnded)),
        "the thief must not claim the claimed session: {refused:?}"
    );
    assert!(
        thief_app
            .store()
            .current_pairing_attempt()
            .unwrap()
            .is_none()
    );

    // The real joiner still completes with the approver's match.
    let confirming = tokio::spawn(async move {
        begun
            .finish_comparison(Some(PairingComparisonDecision::Match))
            .await
    });
    run.answer(PairingComparisonDecision::Match);
    let confirmed = confirming.await.unwrap().unwrap();
    let report = approver
        .supervisor
        .finish_pairing_approval(confirmed)
        .await
        .unwrap();
    let joined = run.finish().await.unwrap();
    assert_eq!(joined.identity.device_id(), real_device);
    assert_eq!(report.bootstrap.device_id, real_device);
    assert!(account_has_device(&approver.app, account_id, real_device));
    assert!(
        joiner_app.store().local_identity().unwrap().is_some(),
        "the real device installed its identity"
    );
    approver.supervisor.shutdown().await.unwrap();
}

/// Real two-node D4: a second scanner during the words is refused and neither of the first
/// pairing's devices is told; the first pairing completes.
#[tokio::test]
async fn second_scanner_is_refused_while_words_are_shown_and_neither_device_is_told() {
    let (mut approver, opened) = open_reverse(0x64).await;
    let account_id = approver.account_id();
    let (_directory, _app, pending) = start_phone(&opened).await;
    let mut run = JoinerRun::start(pending);
    let claimed = opened.handle.claimed().await.unwrap();
    let device = claimed.qr().offer.initiator_device_id;
    let begun = approver
        .supervisor
        .begin_pairing_approval(claimed.qr(), own(opened.handle.clone()))
        .await
        .unwrap();
    let _ = run.words().await;
    let words = begun.prompt().words;

    let (_second_directory, _second_app, second) = start_phone(&opened).await;
    let refused = tokio::time::timeout(Duration::from_secs(20), second.complete())
        .await
        .expect("the second scanner must be answered at once");
    assert!(matches!(refused, Err(DevicePairingError::InvitationEnded)));
    assert_eq!(
        begun.prompt().words,
        words,
        "the second scanner must not change the first pairing's words"
    );
    assert!(opened.handle.end_reason().is_none());

    let confirming = tokio::spawn(async move {
        begun
            .finish_comparison(Some(PairingComparisonDecision::Match))
            .await
    });
    run.answer(PairingComparisonDecision::Match);
    let confirmed = confirming.await.unwrap().unwrap();
    let report = approver
        .supervisor
        .finish_pairing_approval(confirmed)
        .await
        .unwrap();
    let joined = run.finish().await.unwrap();
    assert_eq!(joined.identity.device_id(), device);
    assert_eq!(report.bootstrap.device_id, device);
    assert!(account_has_device(&approver.app, account_id, device));
    approver.supervisor.shutdown().await.unwrap();
}

/// A code stays single-use after both a completed and a failed approval.
#[tokio::test]
async fn a_used_code_is_refused_after_a_completed_and_after_a_failed_pairing() {
    let (mut approver, opened) = open_reverse(0x65).await;
    let completed_code = opened.code().to_owned();
    let (_directory, _app, pending) = start_phone(&opened).await;
    let mut run = JoinerRun::start(pending);
    let claimed = opened.handle.claimed().await.unwrap();
    let begun = approver
        .supervisor
        .begin_pairing_approval(claimed.qr(), own(opened.handle.clone()))
        .await
        .unwrap();
    let _ = run.words().await;
    let _ = begun.prompt();
    let confirming = tokio::spawn(async move {
        begun
            .finish_comparison(Some(PairingComparisonDecision::Match))
            .await
    });
    run.answer(PairingComparisonDecision::Match);
    let confirmed = confirming.await.unwrap().unwrap();
    approver
        .supervisor
        .finish_pairing_approval(confirmed)
        .await
        .unwrap();
    let _ = run.finish().await.unwrap();

    let (_reuse_directory, _reuse_app, reuse) = start_phone_from_code(&completed_code).await;
    let refused = tokio::time::timeout(Duration::from_secs(20), reuse.complete())
        .await
        .expect("a used code must answer X0 at once");
    assert!(
        matches!(refused, Err(DevicePairingError::InvitationEnded)),
        "a completed code must stay used: {refused:?}"
    );

    let failed = approver.supervisor.open_pairing_invitation().await.unwrap();
    let failed_code = failed.code().to_owned();
    let (_directory, _app, pending) = start_phone(&failed).await;
    let mut run = JoinerRun::start(pending);
    let claimed = failed.handle.claimed().await.unwrap();
    let begun = approver
        .supervisor
        .begin_pairing_approval(claimed.qr(), own(failed.handle.clone()))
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
    let _ = run.finish().await;

    let (_reuse_directory, _reuse_app, reuse) = start_phone_from_code(&failed_code).await;
    let refused = tokio::time::timeout(Duration::from_secs(20), reuse.complete())
        .await
        .expect("a failed code must answer X0 at once");
    assert!(
        matches!(refused, Err(DevicePairingError::InvitationEnded)),
        "a failed code must stay used: {refused:?}"
    );
    approver.supervisor.shutdown().await.unwrap();
}

/// A cancel during the words counts as "They don't match": the joiner gets close code 3.
#[tokio::test]
async fn a_cancelled_code_during_the_words_ends_the_joiner_with_the_comparison_ended_close() {
    let (mut approver, opened) = open_reverse(0x66).await;
    let (_directory, _app, pending) = start_phone(&opened).await;
    let mut run = JoinerRun::start(pending);
    let claimed = opened.handle.claimed().await.unwrap();
    let begun = approver
        .supervisor
        .begin_pairing_approval(claimed.qr(), own(opened.handle.clone()))
        .await
        .unwrap();
    let _ = run.words().await;
    let finishing = tokio::spawn(async move { begun.finish_comparison(None).await });
    opened.handle.cancel();
    let result = finishing.await.unwrap();
    assert!(
        matches!(
            result,
            Err(AccountPairingApprovalError::Invitation(
                crate::PairingInvitationEnd::Cancelled
            ))
        ),
        "a cancel during the words must end the approval"
    );
    let joined = tokio::time::timeout(Duration::from_secs(10), run.finish())
        .await
        .expect("the joiner must learn of the cancel before its control window");
    assert!(
        matches!(
            joined,
            Err(DevicePairingError::ComparisonRejected | DevicePairingError::ComparisonMismatch)
        ),
        "the joiner must end on the comparison-ended close: {joined:?}"
    );
    approver.supervisor.shutdown().await.unwrap();
}
