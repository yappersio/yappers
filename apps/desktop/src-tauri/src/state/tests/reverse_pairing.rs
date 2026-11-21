//! #79: the shown `hubjoin:` code in the desktop snapshot and its host lifecycle.

use std::sync::Arc;
use std::time::Duration;

use super::*;

/// A ready account with its local network running.
async fn ready_state() -> (tempfile::TempDir, Arc<DesktopState>) {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(
        DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    let created = state.create_account().await.unwrap();
    let phrase = created
        .backup_words
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let verification = hub_app::BACKUP_VERIFICATION_POSITIONS
        .map(|position| phrase[position].clone())
        .to_vec();
    state.confirm_account_backup(verification).await.unwrap();
    state.start_network().await.unwrap();
    (directory, state)
}

/// A new device with its local network ready and no identity.
async fn uninitialized_state() -> (tempfile::TempDir, Arc<DesktopState>) {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(
        DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    (directory, state)
}

fn shown_code(snapshot: &AppSnapshot) -> Option<&super::super::PairingInvitationSnapshot> {
    match &snapshot.account {
        AccountSnapshot::Ready(account) => account.pairing_invitation.as_ref(),
        _ => None,
    }
}

fn approver_words(
    snapshot: &AppSnapshot,
) -> Option<&crate::projection::ApproverComparisonSnapshot> {
    match &snapshot.account {
        AccountSnapshot::Ready(account) => account.pairing_approval.as_ref(),
        _ => None,
    }
}

/// Polls the snapshot until `matches` accepts it.
async fn wait_for(
    state: &DesktopState,
    mut matches: impl FnMut(&AppSnapshot) -> bool,
) -> AppSnapshot {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Ok(snapshot) = state.snapshot()
                && matches(&snapshot)
            {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the snapshot never reached the expected state")
}

fn drive(
    state: &Arc<DesktopState>,
    handle: hub_app::PairingInvitationHandle,
    session_id: hub_core::ids::PairingSessionId,
) -> tokio::task::JoinHandle<Result<ApprovedPairingResponse, DesktopStateError>> {
    let state = Arc::clone(state);
    tokio::spawn(async move {
        state
            .drive_pairing_invitation(handle, session_id, |_| {})
            .await
    })
}

fn spawn_joiner_attempt(
    joiner: &Arc<DesktopState>,
    started: crate::state::joiner_pairing::StartedJoinerPairing,
) {
    let attempt_id = started.attempt_id;
    let attempt = started.attempt;
    let cancel = started.cancel;
    let task_joiner = Arc::clone(joiner);
    let progress_joiner = Arc::clone(joiner);
    let (done, completed) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let result = attempt
            .complete(cancel, move |progress| {
                progress_joiner.update_joiner_pairing_progress(attempt_id, progress);
            })
            .await;
        task_joiner.finish_joiner_pairing(attempt_id, result).await;
        let _ = done.send(());
    });
    started.task_registration.send(completed).unwrap();
}

async fn join_from_code(joiner: &Arc<DesktopState>, code: &str) {
    let started = joiner
        .start_device_pairing_from_code(code.to_owned())
        .await
        .unwrap();
    spawn_joiner_attempt(joiner, started);
}

async fn shutdown(approver: &Arc<DesktopState>, joiner: &Arc<DesktopState>) {
    let _ = joiner.shutdown_network().await;
    let _ = approver.shutdown_network().await;
}

/// D4: the snapshot carries the `hubjoin:` code while it is shown, drops it on the claim,
/// and the approver's own approval carries seven shuffled candidates (D2).
#[tokio::test]
async fn show_pairing_code_puts_the_code_in_the_snapshot_and_drops_it_on_claim() {
    let (_directory, approver) = ready_state().await;
    let (_joiner_directory, joiner) = uninitialized_state().await;
    let (snapshot, handle, session_id) = approver.begin_pairing_invitation().await.unwrap();
    let shown = shown_code(&snapshot).expect("the ready snapshot shows the invitation");
    assert_eq!(shown.state, "shown");
    assert_eq!(shown.session_id, encode_id(session_id.as_bytes()));
    let code = shown
        .pairing_code
        .clone()
        .expect("a shown code has its text");
    assert!(code.starts_with("hubjoin:"));

    let driver = drive(&approver, handle.clone(), session_id);
    join_from_code(&joiner, &code).await;
    let claimed = wait_for(&approver, |snapshot| {
        shown_code(snapshot).is_some_and(|shown| shown.state == "connecting")
    })
    .await;
    let connecting = shown_code(&claimed).unwrap();
    assert!(
        connecting.pairing_code.is_none(),
        "the claim drops the code from the snapshot"
    );

    let words = wait_for(&approver, |snapshot| approver_words(snapshot).is_some()).await;
    let approval = approver_words(&words).unwrap();
    assert!(
        approval.words.is_none(),
        "a code this device showed never sends the right set to the picker"
    );
    let candidates = approval
        .candidates
        .as_ref()
        .expect("a code this device showed has D2 candidates");
    let mut distinct = candidates.to_vec();
    distinct.sort();
    distinct.dedup();
    assert!(distinct.len() >= 6, "four words and three distinct decoys");

    let _ = approver.cancel_pairing_invitation(session_id);
    assert!(
        tokio::time::timeout(Duration::from_secs(10), driver)
            .await
            .is_ok()
    );
    shutdown(&approver, &joiner).await;
}

/// Item 4: a cancel during the words clears the approver's comparison at once and abandons
/// the approval; the code is no longer shown.
#[tokio::test]
async fn cancel_pairing_code_ends_the_code_and_an_approval_in_flight() {
    let (_directory, approver) = ready_state().await;
    let (_joiner_directory, joiner) = uninitialized_state().await;
    let (_snapshot, handle, session_id) = approver.begin_pairing_invitation().await.unwrap();
    let code = shown_code(&_snapshot)
        .and_then(|shown| shown.pairing_code.clone())
        .unwrap();
    let driver = drive(&approver, handle.clone(), session_id);
    join_from_code(&joiner, &code).await;
    let _ = wait_for(&approver, |snapshot| approver_words(snapshot).is_some()).await;

    approver.cancel_pairing_invitation(session_id).unwrap();
    assert_eq!(
        handle.end_reason(),
        Some(hub_app::PairingInvitationEnd::Cancelled)
    );
    let cleared = wait_for(&approver, |snapshot| approver_words(snapshot).is_none()).await;
    assert!(
        shown_code(&cleared).is_none(),
        "a cancelled code is no longer in the snapshot"
    );
    let result = tokio::time::timeout(Duration::from_secs(10), driver)
        .await
        .expect("the approval must stop on the cancel");
    assert!(result.unwrap().is_err());
    shutdown(&approver, &joiner).await;
}

/// App lock ends the source of the capture protection and the shipped code.
#[tokio::test]
async fn shown_code_ends_when_the_app_locks() {
    let (_directory, approver) = ready_state().await;
    approver
        .app_password_set(None, "pairing-code-lock".to_owned())
        .await
        .unwrap();
    let (_snapshot, handle, _session_id, _root_opened) = approver
        .begin_pairing_invitation_with_password(Some("pairing-code-lock".to_owned()))
        .await
        .unwrap();
    assert!(approver.pairing_invitation_snapshot().is_some());
    approver.app_lock().unwrap();
    assert_eq!(
        handle.end_reason(),
        Some(hub_app::PairingInvitationEnd::Cancelled)
    );
    assert!(approver.pairing_invitation_snapshot().is_none());
    let _ = approver.shutdown_network().await;
}

/// Feeding a `hubpair:` code to this device ends the code it was showing first.
#[tokio::test]
async fn approve_pairing_cancels_a_shown_code_first() {
    let (_directory, approver) = ready_state().await;
    let (_joiner_directory, joiner) = uninitialized_state().await;
    let (_snapshot, handle, _session_id) = approver.begin_pairing_invitation().await.unwrap();
    assert!(approver.pairing_invitation_snapshot().is_some());

    let started = joiner.prepare_joiner_pairing().await.unwrap();
    let AccountSnapshot::Uninitialized {
        pairing: Some(JoinerPairingSnapshot::Waiting { pairing_code, .. }),
    } = &started.snapshot.account
    else {
        panic!("the joiner shows a forward code");
    };
    let pairing_code = pairing_code.to_string();
    spawn_joiner_attempt(&joiner, started);
    let approved = tokio::time::timeout(
        Duration::from_secs(30),
        approve_pairing_on_both(&approver, &joiner, pairing_code),
    )
    .await
    .expect("the forward approval must finish")
    .unwrap();
    assert!(!approved.paired_device_id.is_empty());
    assert_eq!(
        handle.end_reason(),
        Some(hub_app::PairingInvitationEnd::Cancelled),
        "the shown code ends before the scanned one is approved"
    );
    assert!(approver.pairing_invitation_snapshot().is_none());
    shutdown(&approver, &joiner).await;
}

/// D2/D4: no network lock is held while the code waits for its scan or while the words wait
/// for both people.
#[tokio::test]
async fn pairing_approval_holds_no_network_lock_while_a_shown_code_waits_for_its_scan() {
    let (_directory, approver) = ready_state().await;
    let (_joiner_directory, joiner) = uninitialized_state().await;
    let (snapshot, handle, session_id) = approver.begin_pairing_invitation().await.unwrap();
    let code = shown_code(&snapshot)
        .and_then(|shown| shown.pairing_code.clone())
        .unwrap();

    tokio::time::timeout(Duration::from_secs(10), approver.prepare_friend_invite())
        .await
        .expect("a network command must run while the code waits for its scan")
        .unwrap();

    let driver = drive(&approver, handle, session_id);
    join_from_code(&joiner, &code).await;
    let _ = wait_for(&approver, |snapshot| approver_words(snapshot).is_some()).await;
    tokio::time::timeout(Duration::from_secs(10), approver.prepare_friend_invite())
        .await
        .expect("a network command must run while the words wait")
        .unwrap();

    let _ = approver.cancel_pairing_invitation(session_id);
    let _ = tokio::time::timeout(Duration::from_secs(10), driver).await;
    shutdown(&approver, &joiner).await;
}
