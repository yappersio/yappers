//! Hunt lane (pairing, 2026-11-21): end-to-end approver cases on the real local stack.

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

/// A new device that shows its `hubpair:` code and runs its pairing in the background.
async fn waiting_joiner() -> (tempfile::TempDir, Arc<DesktopState>, String) {
    let directory = tempfile::tempdir().unwrap();
    let joiner = Arc::new(
        DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap(),
    );
    let started = joiner.prepare_joiner_pairing().await.unwrap();
    let AccountSnapshot::Uninitialized {
        pairing: Some(JoinerPairingSnapshot::Waiting { pairing_code, .. }),
    } = &started.snapshot.account
    else {
        panic!("the joiner shows its pairing code");
    };
    let pairing_code = pairing_code.to_string();
    let attempt_id = started.attempt_id;
    let task_joiner = Arc::clone(&joiner);
    let progress_joiner = Arc::clone(&joiner);
    let (done, completed) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let result = started
            .attempt
            .complete(started.cancel, move |progress| {
                progress_joiner.update_joiner_pairing_progress(attempt_id, progress);
            })
            .await;
        task_joiner.finish_joiner_pairing(attempt_id, result).await;
        let _ = done.send(());
    });
    started.task_registration.send(completed).unwrap();
    (directory, joiner, pairing_code)
}

fn shown_session(state: &DesktopState) -> Option<hub_core::ids::PairingSessionId> {
    state
        .approver_comparison
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|active| active.session_id)
}

/// Item 8, two new devices at once: while one approval shows its words, a second approval on
/// the same device must be refused as `PairingInProgress`. Before the fix it ran, replaced
/// the first approval's words (whose answer channel then dropped as a mismatch), and the first
/// approval's end cleared the second's words in turn.
#[cfg(windows)]
#[tokio::test]
async fn two_new_devices_at_once_the_second_approval_is_refused_while_the_first_shows_words() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let (_owner_directory, owner) = ready_state().await;
        let (_first_directory, first, first_code) = waiting_joiner().await;
        let (_second_directory, second, second_code) = waiting_joiner().await;

        let approving = Arc::clone(&owner);
        let first_approval =
            tokio::spawn(async move { approving.approve_pairing(first_code, None).await });
        let first_session = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                if let Some(session) = shown_session(&owner) {
                    break session;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the first approval shows its words");

        let second_result = tokio::time::timeout(
            Duration::from_secs(20),
            owner.approve_pairing(second_code, None),
        )
        .await;
        assert!(
            matches!(second_result, Ok(Err(DesktopStateError::PairingInProgress))),
            "a second approval must be refused while the first shows its words"
        );
        assert_eq!(
            shown_session(&owner),
            Some(first_session),
            "the first approval keeps its words"
        );

        owner.cancel_pairing_approval().unwrap();
        let first_result = tokio::time::timeout(Duration::from_secs(30), first_approval)
            .await
            .expect("the cancelled approval ends")
            .unwrap();
        assert!(matches!(
            first_result,
            Err(DesktopStateError::PairingWordsMismatch)
        ));
        let _ = first.shutdown_network().await;
        let _ = second.shutdown_network().await;
        let _ = owner.shutdown_network().await;
    })
    .await
    .expect("the two-device case finishes");
}

/// UX-4: an approval that cannot reach its new device is cancelled while it connects, and
/// ends as `PairingCancelled` at once instead of waiting out the transport.
#[cfg(windows)]
#[tokio::test]
async fn an_approval_is_cancelled_while_it_connects() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let (_owner_directory, owner) = ready_state().await;
        let (_joiner_directory, joiner, code) = waiting_joiner().await;
        // The new device goes away: the approval can only wait for it.
        let _ = joiner.shutdown_network().await;
        let approving = Arc::clone(&owner);
        let approval = tokio::spawn(async move { approving.approve_pairing(code, None).await });
        tokio::time::sleep(Duration::from_millis(500)).await;
        owner.cancel_pairing_approval().unwrap();
        let result = tokio::time::timeout(Duration::from_secs(10), approval)
            .await
            .expect("a cancelled approval ends at once")
            .unwrap();
        assert!(
            matches!(result, Err(DesktopStateError::PairingCancelled)),
            "got {result:?}"
        );
        assert!(shown_session(&owner).is_none());
        let _ = owner.shutdown_network().await;
    })
    .await
    .expect("the cancel case finishes");
}

/// Item 8, corrupted state during pairing: a pairing attempt journal that a crash or a bad
/// disk left unreadable never stops the app. The open fails as a store or journal failure
/// whose startup screen offers Start fresh, so the device is never stuck in a crash loop.
#[test]
fn a_corrupted_pairing_attempt_journal_opens_on_start_fresh() {
    for garbage in [&b"\x00\x01garbage"[..], &[0xff; 64][..], &b""[..]] {
        let directory = tempfile::tempdir().unwrap();
        drop(DesktopState::open(Some(directory.path())).unwrap());
        std::fs::write(directory.path().join("pairing-attempt.current"), garbage).unwrap();
        let error = match DesktopState::open(Some(directory.path())) {
            Ok(_) => panic!("an unreadable pairing journal must not open as a usable state"),
            Err(error) => error,
        };
        let failure = DesktopStartupFailure::from_open_error(&error);
        assert!(
            matches!(
                failure,
                DesktopStartupFailure::PairingJournal | DesktopStartupFailure::StoreCorrupt
            ),
            "{error:?} -> {failure:?}"
        );
        assert!(failure.allows_fresh_start());
    }
}

/// Item 8, an account left with one device: after the approver removes its only other device,
/// it is the account's one active device, still creates and owns Spaces, and can pair a new
/// device again with a fresh code.
#[cfg(windows)]
#[tokio::test]
async fn the_last_device_after_removing_its_only_sibling_still_owns_spaces_and_pairs_again() {
    tokio::time::timeout(Duration::from_secs(240), async {
        let (_owner_directory, owner) = ready_state().await;
        let (_joiner_directory, joiner, code) = waiting_joiner().await;
        let approved = super::approve_pairing_on_both(&owner, &joiner, code)
            .await
            .expect("the second device pairs");
        owner
            .scoped_create_space_with_default_channels(
                "before removal".to_owned(),
                "approval".to_owned(),
            )
            .await
            .expect("a Space is created with two devices");

        owner
            .revoke_device(
                approved.paired_device_id.clone(),
                approved.paired_device_generation,
                None,
            )
            .await
            .expect("the only other device is removed");
        let list = owner.app.devices().list().unwrap();
        let active: Vec<_> = list
            .devices
            .iter()
            .filter(|device| device.status == hub_app::DeviceAuthorityStatus::Active)
            .collect();
        assert_eq!(active.len(), 1, "one active device is left");
        assert!(active[0].is_local, "the one left is this device");

        owner
            .scoped_create_space_with_default_channels(
                "after removal".to_owned(),
                "approval".to_owned(),
            )
            .await
            .expect("the last device still creates Spaces");
        let (_snapshot, handle, session_id) = owner
            .begin_pairing_invitation()
            .await
            .expect("the last device can show a new pairing code");
        drop(handle);
        owner.cancel_pairing_invitation(session_id).unwrap();
        let _ = joiner.shutdown_network().await;
        let _ = owner.shutdown_network().await;
    })
    .await
    .expect("the one-device case finishes");
}
