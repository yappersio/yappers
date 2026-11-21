#![cfg(windows)]

use std::{sync::Arc, time::Duration};

use tokio::time::timeout;

use super::{
    AccountSnapshot, ApprovedPairingResponse, DesktopNetworkConfig, DesktopState,
    DesktopStateError, NetworkOperationTestGate, NetworkOperationTestGates, encode_id,
    friend_control_tests::{
        COMMAND_WAIT, FriendPair, SHORT_WAIT, assert_contact_state, assert_ignored_listed,
        assert_operations_queries_progress,
    },
};

/// A delivery id that never exists in the outbox. A real queued packet cannot
/// stay pending deterministically once the peer is reachable (background
/// delivery may resolve it first), so these lock tests use a missing delivery:
/// the network action and the local cancel fallback both fail with a stable
/// typed error, while staleness is decided before either result is mapped.
fn unknown_delivery_id() -> String {
    "00".repeat(16)
}

/// Queries that take `operations` without depending on a peer conversation.
async fn assert_account_queries_progress(state: &DesktopState) {
    timeout(SHORT_WAIT, state.recent_activity())
        .await
        .expect("recent activity must not wait for network work")
        .unwrap();
    timeout(SHORT_WAIT, state.activity_page(None))
        .await
        .expect("activity page must not wait for network work")
        .unwrap();
}

#[tokio::test]
async fn delivery_retry_and_cancel_release_operations_during_network_work() {
    let pair = FriendPair::open().await;
    timeout(Duration::from_secs(60), async {
        let retry_gate = NetworkOperationTestGate::default();
        *pair.state_a.delivery_action_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(retry_gate.clone()),
            before_commit: None,
        };
        let retry_state = Arc::clone(&pair.state_a);
        let peer = pair.account_b_id.clone();
        let retry = tokio::spawn(async move {
            retry_state
                .retry_delivery(peer, unknown_delivery_id())
                .await
        });
        timeout(SHORT_WAIT, retry_gate.wait_until_entered())
            .await
            .expect("delivery retry must reach its network gate");
        assert_operations_queries_progress(&pair.state_a, &pair.account_b_id).await;
        assert!(!retry.is_finished());
        retry_gate.release();
        assert!(matches!(
            timeout(COMMAND_WAIT, retry)
                .await
                .expect("delivery retry must finish after gate release")
                .unwrap(),
            Err(DesktopStateError::DeliveryAction)
        ));

        let cancel_gate = NetworkOperationTestGate::default();
        *pair.state_a.delivery_action_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(cancel_gate.clone()),
            before_commit: None,
        };
        let cancel_state = Arc::clone(&pair.state_a);
        let peer = pair.account_b_id.clone();
        let cancel = tokio::spawn(async move {
            cancel_state
                .cancel_delivery(peer, unknown_delivery_id())
                .await
        });
        timeout(SHORT_WAIT, cancel_gate.wait_until_entered())
            .await
            .expect("delivery cancel must reach its network gate");
        assert_operations_queries_progress(&pair.state_a, &pair.account_b_id).await;
        assert!(!cancel.is_finished());
        cancel_gate.release();
        // The failed network cancel falls back to the local cancel, which misses too.
        assert!(matches!(
            timeout(COMMAND_WAIT, cancel)
                .await
                .expect("delivery cancel must finish after gate release")
                .unwrap(),
            Err(DesktopStateError::DeliveryAction)
        ));

        *pair.state_a.delivery_action_gates.lock().await = NetworkOperationTestGates::default();
        pair.shutdown().await;
    })
    .await
    .expect("delivery lock extraction test must not hang");
}

#[tokio::test]
async fn stale_delivery_retry_and_cancel_results_do_not_publish_state() {
    let pair = FriendPair::open().await;
    timeout(Duration::from_secs(60), async {
        let retry_gate = NetworkOperationTestGate::default();
        *pair.state_a.delivery_action_gates.lock().await = NetworkOperationTestGates {
            before_network: None,
            before_commit: Some(retry_gate.clone()),
        };
        let retry_state = Arc::clone(&pair.state_a);
        let peer = pair.account_b_id.clone();
        let retry = tokio::spawn(async move {
            retry_state
                .retry_delivery(peer, unknown_delivery_id())
                .await
        });
        timeout(COMMAND_WAIT, retry_gate.wait_until_entered())
            .await
            .expect("delivery retry must reach its commit gate");
        let retry_operation = pair.state_a.operations.write().await;
        pair.state_a.begin_network_generation();
        let retry_revision = pair.state_a.revision();
        let retry_condition = pair.state_a.network_diagnostic_condition();
        retry_gate.release();
        assert!(!retry.is_finished());
        drop(retry_operation);
        // A current result would map to `DeliveryAction` and bump the revision.
        assert!(matches!(
            timeout(COMMAND_WAIT, retry)
                .await
                .expect("stale delivery retry must finish")
                .unwrap(),
            Err(DesktopStateError::PacketNetworkUnavailable)
        ));
        assert_eq!(pair.state_a.revision(), retry_revision);
        assert_eq!(pair.state_a.network_diagnostic_condition(), retry_condition);

        let cancel_gate = NetworkOperationTestGate::default();
        *pair.state_a.delivery_action_gates.lock().await = NetworkOperationTestGates {
            before_network: None,
            before_commit: Some(cancel_gate.clone()),
        };
        let cancel_state = Arc::clone(&pair.state_a);
        let peer = pair.account_b_id.clone();
        let cancel = tokio::spawn(async move {
            cancel_state
                .cancel_delivery(peer, unknown_delivery_id())
                .await
        });
        timeout(COMMAND_WAIT, cancel_gate.wait_until_entered())
            .await
            .expect("delivery cancel must reach its commit gate");
        let cancel_operation = pair.state_a.operations.write().await;
        pair.state_a.begin_network_generation();
        let cancel_revision = pair.state_a.revision();
        let cancel_condition = pair.state_a.network_diagnostic_condition();
        cancel_gate.release();
        assert!(!cancel.is_finished());
        drop(cancel_operation);
        // The network cancel failed; a local fallback that ran would surface
        // `DeliveryAction` instead of the stale rejection.
        assert!(matches!(
            timeout(COMMAND_WAIT, cancel)
                .await
                .expect("stale delivery cancel must finish")
                .unwrap(),
            Err(DesktopStateError::PacketNetworkUnavailable)
        ));
        assert_eq!(pair.state_a.revision(), cancel_revision);
        assert_eq!(
            pair.state_a.network_diagnostic_condition(),
            cancel_condition
        );

        *pair.state_a.delivery_action_gates.lock().await = NetworkOperationTestGates::default();
        pair.shutdown().await;
    })
    .await
    .expect("delivery stale-result test must not hang");
}

/// Owner + joiner fixture for `approve_pairing`, mirroring
/// `created_account_can_approve_real_local_pairing` in `state/tests.rs`.
struct PairingFixture {
    mailbox: super::mailbox_test_support::Mailbox,
    _owner_directory: tempfile::TempDir,
    owner: Arc<DesktopState>,
    _joiner_directory: tempfile::TempDir,
    joiner: Arc<DesktopState>,
    pairing_code: String,
}

/// Answers "they match" on both devices as soon as the approver shows the words.
fn spawn_word_answers(
    approver: &Arc<DesktopState>,
    joiner: &Arc<DesktopState>,
) -> tokio::task::JoinHandle<()> {
    let approver = Arc::clone(approver);
    let joiner = Arc::clone(joiner);
    tokio::spawn(async move {
        loop {
            let session = approver
                .approver_comparison
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .map(|active| active.session_id);
            if let Some(session) = session {
                let session = encode_id(session.as_bytes());
                let _ = joiner.answer_pairing_words(
                    session.clone(),
                    true,
                    joiner.right_picked_words_for_test(),
                );
                let _ = approver.answer_pairing_words(
                    session,
                    true,
                    approver.right_picked_words_for_test(),
                );
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
}

impl PairingFixture {
    async fn open() -> Self {
        Self::open_with(true).await
    }

    async fn approve_pairing_with_words(
        &self,
    ) -> Result<ApprovedPairingResponse, DesktopStateError> {
        let answers = spawn_word_answers(&self.owner, &self.joiner);
        let result = self
            .owner
            .approve_pairing(self.pairing_code.clone(), None)
            .await;
        answers.abort();
        result
    }

    /// `start_owner_network: false` leaves the owner as an app start leaves it before its
    /// spawned network start ran: no network and no content storage yet.
    async fn open_with(start_owner_network: bool) -> Self {
        let mailbox = super::mailbox_test_support::Mailbox::new().await;
        let owner_directory = tempfile::tempdir().unwrap();
        let owner = Arc::new(
            DesktopState::open_with_network(
                Some(owner_directory.path()),
                Some(DesktopNetworkConfig::local()),
            )
            .unwrap(),
        );
        mailbox.configure(&owner).await;
        let created = owner.create_account().await.unwrap();
        let phrase = created
            .backup_words
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let verification = hub_app::BACKUP_VERIFICATION_POSITIONS
            .map(|position| phrase[position].clone())
            .to_vec();
        owner.confirm_account_backup(verification).await.unwrap();
        if start_owner_network {
            owner.start_network().await.unwrap();
        }

        let joiner_directory = tempfile::tempdir().unwrap();
        let joiner = Arc::new(
            DesktopState::open_with_network(
                Some(joiner_directory.path()),
                Some(DesktopNetworkConfig::local()),
            )
            .unwrap(),
        );
        mailbox.configure(&joiner).await;
        let started = joiner.prepare_joiner_pairing().await.unwrap();
        let AccountSnapshot::Uninitialized {
            pairing: Some(super::JoinerPairingSnapshot::Waiting { pairing_code, .. }),
        } = &started.snapshot.account
        else {
            panic!("joiner should expose pairing code");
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

        Self {
            mailbox,
            _owner_directory: owner_directory,
            owner,
            _joiner_directory: joiner_directory,
            joiner,
            pairing_code,
        }
    }

    async fn wait_for_joiner_ready(&self) -> super::ReadyAccountSnapshot {
        timeout(Duration::from_secs(20), async {
            loop {
                let snapshot = self.joiner.snapshot().unwrap();
                if let AccountSnapshot::Ready(account) = snapshot.account {
                    break account;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("joiner must reach ready state")
    }

    async fn shutdown(self) {
        self.joiner.shutdown_network().await;
        assert!(self.owner.shutdown_network().await.is_clean());
        self.mailbox.shutdown().await;
    }
}

#[tokio::test]
async fn pairing_approval_waits_through_same_device_network_start() {
    let fixture = PairingFixture::open().await;
    timeout(Duration::from_secs(60), async {
        let gate = NetworkOperationTestGate::default();
        *fixture.owner.pairing_approval_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(gate.clone()),
            before_commit: None,
        };
        let answers = spawn_word_answers(&fixture.owner, &fixture.joiner);
        let owner = Arc::clone(&fixture.owner);
        let code = fixture.pairing_code.clone();
        let approval = tokio::spawn(async move { owner.approve_pairing(code, None).await });
        gate.wait_until_entered().await;
        let mut generations = fixture.owner.network_generation.subscribe();
        let owner = Arc::clone(&fixture.owner);
        let startup = tokio::spawn(async move { owner.start_network().await });
        generations.recv().await.unwrap();
        gate.release();
        assert!(
            approval.await.unwrap().is_ok(),
            "same-device startup must not reject the QR"
        );
        answers.abort();
        startup.await.unwrap();
        fixture.wait_for_joiner_ready().await;
        fixture.shutdown().await;
    })
    .await
    .unwrap();
}

/// SW-17: right after a restart the approval can come before the app's own network start
/// opened the content storage. It starts the network itself, never fails as stopped.
#[tokio::test]
async fn pairing_approval_before_the_network_start_starts_the_network() {
    let fixture = PairingFixture::open_with(false).await;
    timeout(Duration::from_secs(60), async {
        let initial_code = fixture
            .owner
            .app
            .short_codes()
            .current_permanent_friend_code()
            .unwrap()
            .map(|code| code.encode());

        let approved = fixture.approve_pairing_with_words().await;
        assert!(
            approved.is_ok(),
            "an approval before the network start: {:?}",
            approved.err()
        );
        let approved = approved.unwrap();
        let identity = fixture.owner.app.store().local_identity().unwrap().unwrap();
        let authority = fixture
            .owner
            .app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let qr = hub_core::pairing_code::decode_pairing_qr(&fixture.pairing_code).unwrap();
        let generation = authority
            .governance()
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == qr.offer.initiator_device_id)
            .unwrap()
            .generations
            .last()
            .unwrap();
        assert!(generation.active);
        assert!(!generation.pending);
        assert!(generation.activation_id.is_some());
        let card = fixture
            .owner
            .app
            .prepared_local_hub_card(super::now_ms().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(
            card.card().unsigned.manifest_id,
            authority.manifest().manifest_id
        );
        assert_eq!(
            fixture.owner.network.lock().await.authority_checkpoint(),
            Some((authority.manifest().manifest_id, 0))
        );
        let projection = fixture
            .owner
            .app
            .project_ready_account(identity.account_id(), super::now_ms().unwrap())
            .unwrap();
        assert_eq!(
            projection.account.manifest_id,
            Some(authority.manifest().manifest_id)
        );
        assert_eq!(projection.account.friend_code, initial_code);
        assert!(matches!(
            approved.snapshot.account,
            AccountSnapshot::Ready(_)
        ));
        fixture.wait_for_joiner_ready().await;

        fixture.shutdown().await;
    })
    .await
    .expect("an approval before the network start must not hang");
}

/// SW-17: every command that starts the network lazily -- here a friend invite -- can come
/// right after a start, before the app's own network start opened the content storage. It
/// starts the network itself, never fails as stopped.
#[tokio::test]
async fn a_friend_invite_before_the_network_start_starts_the_network() {
    let fixture = PairingFixture::open_with(false).await;
    timeout(Duration::from_secs(60), async {
        let invite = fixture.owner.prepare_friend_invite().await;
        assert!(
            invite.is_ok(),
            "a friend invite before the network start: {:?}",
            invite.err()
        );
        assert_eq!(
            fixture.owner.network.lock().await.owner_kind(),
            Some("full")
        );

        fixture.shutdown().await;
    })
    .await
    .expect("a friend invite before the network start must not hang");
}

/// D2: the approval releases `network` and `network_owner_transition` before the human wait,
/// so another network command runs to completion while the words are shown.
#[tokio::test]
async fn pairing_approval_releases_the_network_lock_while_the_words_are_shown() {
    let fixture = PairingFixture::open().await;
    timeout(Duration::from_secs(60), async {
        let owner = Arc::clone(&fixture.owner);
        let pairing_code = fixture.pairing_code.clone();
        let approval = tokio::spawn(async move { owner.approve_pairing(pairing_code, None).await });
        let session = timeout(Duration::from_secs(20), async {
            loop {
                if let Some(active) = fixture
                    .owner
                    .approver_comparison
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                {
                    break active.session_id;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the approval must show the words");
        assert!(!approval.is_finished());
        // A command that needs the exclusive network lock finishes while the person reads.
        timeout(SHORT_WAIT, fixture.owner.prepare_friend_invite())
            .await
            .expect("a network command must not wait for the words")
            .expect("the friend invite must be prepared");
        assert!(!approval.is_finished());
        fixture
            .joiner
            .answer_pairing_words(
                encode_id(session.as_bytes()),
                true,
                fixture.joiner.right_picked_words_for_test(),
            )
            .unwrap();
        fixture
            .owner
            .answer_pairing_words(
                encode_id(session.as_bytes()),
                true,
                fixture.owner.right_picked_words_for_test(),
            )
            .unwrap();
        let approved = timeout(COMMAND_WAIT, approval)
            .await
            .expect("the approval must finish after the answer")
            .unwrap()
            .unwrap();
        let joined = fixture.wait_for_joiner_ready().await;
        assert_eq!(approved.paired_device_id, joined.device_id);
        fixture.shutdown().await;
    })
    .await
    .expect("the network lock release test must not hang");
}

/// D2: the approving person's answer releases the locks too. The approval polls X2 while the
/// joining person has not answered, and a network command still completes.
#[tokio::test]
async fn pairing_approval_holds_no_network_lock_while_the_joiner_has_not_answered() {
    let fixture = PairingFixture::open().await;
    timeout(Duration::from_secs(60), async {
        let owner = Arc::clone(&fixture.owner);
        let pairing_code = fixture.pairing_code.clone();
        let approval = tokio::spawn(async move { owner.approve_pairing(pairing_code, None).await });
        let session = timeout(Duration::from_secs(20), async {
            loop {
                if let Some(active) = fixture
                    .owner
                    .approver_comparison
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                {
                    break active.session_id;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the approval must show the words");
        let session = encode_id(session.as_bytes());
        fixture
            .owner
            .answer_pairing_words(
                session.clone(),
                true,
                fixture.owner.right_picked_words_for_test(),
            )
            .unwrap();
        timeout(Duration::from_secs(20), async {
            loop {
                let confirmed = fixture
                    .owner
                    .approver_comparison
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .is_some_and(|active| active.confirmed);
                if confirmed {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect(
            "the approval must keep the confirmed words while the joining person has not answered",
        );
        let snapshot = fixture.owner.snapshot().unwrap();
        let AccountSnapshot::Ready(ready) = snapshot.account else {
            panic!("the approving account must stay ready during the wait");
        };
        let shown = ready
            .pairing_approval
            .expect("the confirmed words must stay in the snapshot during the wait");
        assert!(
            shown.confirmed,
            "the approving person's answer must be shown"
        );
        assert_eq!(shown.session_id, session);
        assert_eq!(shown.words.as_ref().map(|words| words.len()), Some(4));
        // The approving device is now polling X2; its own person has answered.
        tokio::time::sleep(Duration::from_millis(100)).await;
        timeout(SHORT_WAIT, fixture.owner.prepare_friend_invite())
            .await
            .expect("a network command must not wait for the joining person")
            .expect("the friend invite must be prepared");
        assert!(!approval.is_finished());
        fixture
            .joiner
            .answer_pairing_words(session, true, fixture.joiner.right_picked_words_for_test())
            .unwrap();
        let approved = timeout(COMMAND_WAIT, approval)
            .await
            .expect("the approval must finish after the joining person answers")
            .unwrap()
            .unwrap();
        let joined = fixture.wait_for_joiner_ready().await;
        assert_eq!(approved.paired_device_id, joined.device_id);
        fixture.shutdown().await;
    })
    .await
    .expect("the joiner-wait lock release test must not hang");
}

#[tokio::test]
async fn pairing_approval_releases_operations_during_network_work() {
    let fixture = PairingFixture::open().await;
    timeout(Duration::from_secs(60), async {
        let gate = NetworkOperationTestGate::default();
        *fixture.owner.pairing_approval_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(gate.clone()),
            before_commit: None,
        };
        let answers = spawn_word_answers(&fixture.owner, &fixture.joiner);
        let owner = Arc::clone(&fixture.owner);
        let pairing_code = fixture.pairing_code.clone();
        let approve = tokio::spawn(async move { owner.approve_pairing(pairing_code, None).await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("pairing approval must reach its network gate");
        assert_account_queries_progress(&fixture.owner).await;
        assert!(!approve.is_finished());
        gate.release();
        let approved = timeout(COMMAND_WAIT, approve)
            .await
            .expect("pairing approval must finish after gate release")
            .unwrap()
            .unwrap();
        answers.abort();
        let joined = fixture.wait_for_joiner_ready().await;
        assert_eq!(approved.paired_device_id, joined.device_id);
        assert_eq!(approved.paired_device_generation, joined.device_generation);

        *fixture.owner.pairing_approval_gates.lock().await = NetworkOperationTestGates::default();
        fixture.shutdown().await;
    })
    .await
    .expect("pairing approval lock extraction test must not hang");
}

#[tokio::test]
async fn stale_pairing_approval_result_does_not_publish_state() {
    let fixture = PairingFixture::open().await;
    timeout(Duration::from_secs(60), async {
        *fixture.owner.friend_invite.lock().unwrap() = Some("stale-invite".to_owned());

        let gate = NetworkOperationTestGate::default();
        *fixture.owner.pairing_approval_gates.lock().await = NetworkOperationTestGates {
            before_network: None,
            before_commit: Some(gate.clone()),
        };
        let answers = spawn_word_answers(&fixture.owner, &fixture.joiner);
        let owner = Arc::clone(&fixture.owner);
        let pairing_code = fixture.pairing_code.clone();
        let approve = tokio::spawn(async move { owner.approve_pairing(pairing_code, None).await });
        timeout(COMMAND_WAIT, gate.wait_until_entered())
            .await
            .expect("pairing approval must reach its commit gate");
        let operation = fixture.owner.operations.write().await;
        fixture.owner.begin_network_generation();
        let revision = fixture.owner.revision();
        let condition = fixture.owner.network_diagnostic_condition();
        gate.release();
        assert!(!approve.is_finished());
        drop(operation);
        assert!(matches!(
            timeout(COMMAND_WAIT, approve)
                .await
                .expect("stale pairing approval must finish")
                .unwrap(),
            Err(DesktopStateError::PairingUnavailable)
        ));
        answers.abort();
        assert_eq!(fixture.owner.revision(), revision);
        assert_eq!(fixture.owner.network_diagnostic_condition(), condition);
        assert_eq!(
            *fixture.owner.friend_invite.lock().unwrap(),
            Some("stale-invite".to_owned())
        );

        // The durable network effect stands even though this call reports the
        // stale rejection, matching the friendship command contract.
        let joined = fixture.wait_for_joiner_ready().await;
        assert!(!joined.device_id.is_empty());

        *fixture.owner.pairing_approval_gates.lock().await = NetworkOperationTestGates::default();
        fixture.shutdown().await;
    })
    .await
    .expect("stale pairing approval test must not hang");
}

#[tokio::test]
async fn contact_ignore_and_block_release_operations_during_network_refresh() {
    let pair = FriendPair::open().await;
    timeout(Duration::from_secs(60), async {
        let requested = pair
            .state_a
            .request_friend(pair.friend_invite_b.clone(), "Account A".to_owned())
            .await
            .unwrap();
        assert_eq!(
            super::mailbox_test_support::wait_pending_request(&pair.state_b).await,
            requested.request_id
        );
        assert_contact_state(&pair.state_b, "pending");

        let ignore_gate = NetworkOperationTestGate::default();
        *pair.state_b.contact_mutation_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(ignore_gate.clone()),
            before_commit: None,
        };
        let ignore_state = Arc::clone(&pair.state_b);
        let request_id = requested.request_id.clone();
        let peer = pair.account_a_id.clone();
        let ignore =
            tokio::spawn(async move { ignore_state.ignore_contact(peer, request_id).await });
        timeout(SHORT_WAIT, ignore_gate.wait_until_entered())
            .await
            .expect("contact ignore must reach its network gate");
        assert_account_queries_progress(&pair.state_b).await;
        assert!(!ignore.is_finished());
        ignore_gate.release();
        timeout(COMMAND_WAIT, ignore)
            .await
            .expect("contact ignore must finish after gate release")
            .unwrap()
            .unwrap();
        assert_ignored_listed(&pair.state_b, &pair.account_a_id, &requested.request_id).await;

        // `block` accepts a transition out of `ignored`, so the same peer
        // (no fresh request) exercises the block command's lock extraction
        // without needing a second friend request.
        let block_gate = NetworkOperationTestGate::default();
        *pair.state_b.contact_mutation_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(block_gate.clone()),
            before_commit: None,
        };
        let block_state = Arc::clone(&pair.state_b);
        let peer = pair.account_a_id.clone();
        let block = tokio::spawn(async move { block_state.block_contact(peer).await });
        timeout(SHORT_WAIT, block_gate.wait_until_entered())
            .await
            .expect("contact block must reach its network gate");
        assert_account_queries_progress(&pair.state_b).await;
        assert!(!block.is_finished());
        block_gate.release();
        timeout(COMMAND_WAIT, block)
            .await
            .expect("contact block must finish after gate release")
            .unwrap()
            .unwrap();
        assert_contact_state(&pair.state_b, "blocked");

        *pair.state_b.contact_mutation_gates.lock().await = NetworkOperationTestGates::default();
        pair.shutdown().await;
    })
    .await
    .expect("contact mutation lock extraction test must not hang");
}

#[tokio::test]
async fn stale_contact_mutation_result_does_not_publish_state() {
    let pair = FriendPair::open().await;
    timeout(Duration::from_secs(60), async {
        let requested = pair
            .state_a
            .request_friend(pair.friend_invite_b.clone(), "Account A".to_owned())
            .await
            .unwrap();
        assert_eq!(
            super::mailbox_test_support::wait_pending_request(&pair.state_b).await,
            requested.request_id
        );

        let ignore_gate = NetworkOperationTestGate::default();
        *pair.state_b.contact_mutation_gates.lock().await = NetworkOperationTestGates {
            before_network: None,
            before_commit: Some(ignore_gate.clone()),
        };
        let ignore_state = Arc::clone(&pair.state_b);
        let request_id = requested.request_id.clone();
        let peer = pair.account_a_id.clone();
        let ignore =
            tokio::spawn(async move { ignore_state.ignore_contact(peer, request_id).await });
        timeout(COMMAND_WAIT, ignore_gate.wait_until_entered())
            .await
            .expect("contact ignore must reach its commit gate");
        let ignore_operation = pair.state_b.operations.write().await;
        pair.state_b.begin_network_generation();
        let ignore_revision = pair.state_b.revision();
        let ignore_condition = pair.state_b.network_diagnostic_condition();
        ignore_gate.release();
        assert!(!ignore.is_finished());
        drop(ignore_operation);
        assert!(matches!(
            timeout(COMMAND_WAIT, ignore)
                .await
                .expect("stale contact ignore must finish")
                .unwrap(),
            Err(DesktopStateError::FriendNetworkUnavailable)
        ));
        assert_eq!(pair.state_b.revision(), ignore_revision);
        assert_eq!(
            pair.state_b.network_diagnostic_condition(),
            ignore_condition
        );
        // The durable local decision already stands even though this call
        // reported the stale rejection, matching the friendship/delivery/
        // pairing command contract.
        assert_ignored_listed(&pair.state_b, &pair.account_a_id, &requested.request_id).await;

        let block_gate = NetworkOperationTestGate::default();
        *pair.state_b.contact_mutation_gates.lock().await = NetworkOperationTestGates {
            before_network: None,
            before_commit: Some(block_gate.clone()),
        };
        let block_state = Arc::clone(&pair.state_b);
        let peer = pair.account_a_id.clone();
        let block = tokio::spawn(async move { block_state.block_contact(peer).await });
        timeout(COMMAND_WAIT, block_gate.wait_until_entered())
            .await
            .expect("contact block must reach its commit gate");
        let block_operation = pair.state_b.operations.write().await;
        pair.state_b.begin_network_generation();
        let block_revision = pair.state_b.revision();
        let block_condition = pair.state_b.network_diagnostic_condition();
        block_gate.release();
        assert!(!block.is_finished());
        drop(block_operation);
        assert!(matches!(
            timeout(COMMAND_WAIT, block)
                .await
                .expect("stale contact block must finish")
                .unwrap(),
            Err(DesktopStateError::FriendNetworkUnavailable)
        ));
        assert_eq!(pair.state_b.revision(), block_revision);
        assert_eq!(pair.state_b.network_diagnostic_condition(), block_condition);
        assert_contact_state(&pair.state_b, "blocked");

        *pair.state_b.contact_mutation_gates.lock().await = NetworkOperationTestGates::default();
        pair.shutdown().await;
    })
    .await
    .expect("contact mutation stale-result test must not hang");
}

#[tokio::test]
async fn device_revoke_releases_operations_during_network_refresh() {
    let fixture = PairingFixture::open().await;
    timeout(Duration::from_secs(60), async {
        let approved = fixture.approve_pairing_with_words().await.unwrap();
        let joined = fixture.wait_for_joiner_ready().await;
        assert_eq!(approved.paired_device_id, joined.device_id);

        let gate = NetworkOperationTestGate::default();
        *fixture.owner.device_revoke_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(gate.clone()),
            before_commit: None,
        };
        let owner = Arc::clone(&fixture.owner);
        let device_id = approved.paired_device_id.clone();
        let device_generation = approved.paired_device_generation;
        let revoke = tokio::spawn(async move {
            owner
                .revoke_device(device_id, device_generation, None)
                .await
        });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("device revoke must reach its network gate");
        assert_account_queries_progress(&fixture.owner).await;
        assert!(!revoke.is_finished());
        gate.release();
        let revoked = timeout(COMMAND_WAIT, revoke)
            .await
            .expect("device revoke must finish after gate release")
            .unwrap()
            .unwrap();
        let revoked_value = serde_json::to_value(&revoked).unwrap();
        assert_eq!(revoked_value["deviceId"], approved.paired_device_id);
        assert!(
            revoked_value["snapshot"]["account"]["devices"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|device| {
                    device["deviceId"] == approved.paired_device_id && device["status"] == "revoked"
                })
        );

        *fixture.owner.device_revoke_gates.lock().await = NetworkOperationTestGates::default();
        fixture.shutdown().await;
    })
    .await
    .expect("device revoke lock extraction test must not hang");
}

/// #180/DEV-09: a pending removal is written before `remove_devices` answers, so quitting inside
/// the friends' re-sync wait cannot make the lost device look active again: the next start shows
/// the removal failed, with Retry where the person has admin access.
#[tokio::test]
async fn a_pending_removal_shows_failed_after_the_app_quits_and_reopens() {
    let fixture = PairingFixture::open().await;
    timeout(Duration::from_secs(120), async {
        let approved = fixture.approve_pairing_with_words().await.unwrap();
        fixture.wait_for_joiner_ready().await;
        fixture.joiner.shutdown_network().await;
        let device = |value: &serde_json::Value| {
            value["account"]["devices"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|device| device["deviceId"] == approved.paired_device_id)
                .cloned()
                .unwrap()
        };
        *fixture.owner.removal_resync_override.lock().unwrap() =
            Some(vec![hub_core::ids::AccountId::from_bytes([7; 32])]);
        let (response, follow_up) = fixture
            .owner
            .remove_devices(
                vec![(
                    approved.paired_device_id.clone(),
                    approved.paired_device_generation,
                )],
                None,
            )
            .await
            .unwrap();
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(value["pending"], 1);
        assert_eq!(device(&value["snapshot"])["removal"], "removing");
        // The quit: the background follow-up never runs.
        drop(follow_up);
        fixture.owner.shutdown_network().await;
        fixture.mailbox.shutdown().await;
        let PairingFixture {
            _owner_directory: owner_directory,
            owner,
            _joiner_directory,
            joiner,
            ..
        } = fixture;
        drop(joiner);
        drop(owner);

        let reopened = DesktopState::open_with_network(
            Some(owner_directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap();
        let snapshot = serde_json::to_value(reopened.snapshot().unwrap()).unwrap();
        assert_eq!(
            device(&snapshot)["status"],
            "active",
            "the removal never signed"
        );
        assert_eq!(device(&snapshot)["removal"], "failed");
        reopened.shutdown_network().await;
    })
    .await
    .expect("a pending removal must survive a quit as failed");
}

/// #180: "Remove unused devices" returns once the signed removal is durable here. It waits
/// neither on the removed device, which is gone for good, nor on the account network, held
/// here for the whole call; the device list shows the publication still going out, and the
/// background part finishes it once the network is free.
#[tokio::test]
async fn removing_an_unreachable_device_returns_before_the_network_part() {
    let fixture = PairingFixture::open().await;
    timeout(Duration::from_secs(90), async {
        let approved = fixture.approve_pairing_with_words().await.unwrap();
        fixture.wait_for_joiner_ready().await;
        fixture.joiner.shutdown_network().await;
        let device = |value: &serde_json::Value| {
            value["account"]["devices"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|device| device["deviceId"] == approved.paired_device_id)
                .cloned()
                .unwrap()
        };

        let network = fixture.owner.network.lock().await;
        let (response, follow_up) = timeout(
            SHORT_WAIT,
            fixture.owner.remove_devices(
                vec![(
                    approved.paired_device_id.clone(),
                    approved.paired_device_generation,
                )],
                None,
            ),
        )
        .await
        .expect("the removal must not wait on the network")
        .unwrap();
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(value["removed"], 1);
        assert_eq!(value["pending"], 0);
        assert_eq!(value["incomplete"], false);
        let removed = device(&value["snapshot"]);
        assert_eq!(
            removed["status"], "revoked",
            "durable before the call returned"
        );
        assert_eq!(removed["removal"], "publishing");
        drop(network);

        let revision = timeout(COMMAND_WAIT, fixture.owner.finish_device_removal(follow_up))
            .await
            .expect("the background part finishes once the network is free");
        assert!(revision > response.revision());
        let snapshot = serde_json::to_value(fixture.owner.snapshot().unwrap()).unwrap();
        let removed = device(&snapshot);
        assert_eq!(removed["status"], "revoked");
        assert!(removed["removal"].is_null());
        fixture.shutdown().await;
    })
    .await
    .expect("a device removal must not hang");
}

/// #180: when friends must re-sync before the removal is signed, the call still returns at once
/// with the removal pending, but the root opens before it returns, while the person acts, never
/// later in the background. A follow-up dropped without running locks it again and signs
/// nothing; one that runs signs with it and locks it.
#[tokio::test]
async fn a_pending_removal_unlocks_the_root_up_front_and_locks_it_on_every_exit() {
    use std::sync::atomic::Ordering;
    let fixture = PairingFixture::open().await;
    timeout(Duration::from_secs(120), async {
        let approved = fixture.approve_pairing_with_words().await.unwrap();
        fixture.wait_for_joiner_ready().await;
        fixture.joiner.shutdown_network().await;
        let target = vec![(
            approved.paired_device_id.clone(),
            approved.paired_device_generation,
        )];
        let device = |value: &serde_json::Value| {
            value["account"]["devices"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|device| device["deviceId"] == approved.paired_device_id)
                .cloned()
                .unwrap()
        };
        // A friendship that rests on the removed device: its re-sync comes first.
        *fixture.owner.removal_resync_override.lock().unwrap() =
            Some(vec![hub_core::ids::AccountId::from_bytes([7; 32])]);

        let (response, follow_up) = timeout(
            SHORT_WAIT,
            fixture.owner.remove_devices(target.clone(), None),
        )
        .await
        .expect("a pending removal returns at once")
        .unwrap();
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(value["removed"], 0);
        assert_eq!(value["pending"], 1);
        assert_eq!(device(&value["snapshot"])["removal"], "removing");
        let locked = follow_up
            .held_root()
            .expect("the root is unlocked before the call returns");
        assert!(!locked.load(Ordering::Acquire));
        drop(follow_up);
        assert!(
            locked.load(Ordering::Acquire),
            "a dropped follow-up locks the root"
        );
        let snapshot = serde_json::to_value(fixture.owner.snapshot().unwrap()).unwrap();
        assert_eq!(device(&snapshot)["status"], "active", "nothing was signed");

        let (_, follow_up) = fixture.owner.remove_devices(target, None).await.unwrap();
        let locked = follow_up.held_root().unwrap();
        timeout(COMMAND_WAIT, fixture.owner.finish_device_removal(follow_up))
            .await
            .expect("the background removal finishes");
        assert!(locked.load(Ordering::Acquire), "signing locks the root");
        let snapshot = serde_json::to_value(fixture.owner.snapshot().unwrap()).unwrap();
        assert_eq!(device(&snapshot)["status"], "revoked");
        assert!(device(&snapshot)["removal"].is_null());
        *fixture.owner.removal_resync_override.lock().unwrap() = None;
        fixture.shutdown().await;
    })
    .await
    .expect("a pending device removal must not hang");
}

#[tokio::test]
async fn stale_device_revoke_result_does_not_publish_state() {
    let fixture = PairingFixture::open().await;
    timeout(Duration::from_secs(60), async {
        let approved = fixture.approve_pairing_with_words().await.unwrap();
        let joined = fixture.wait_for_joiner_ready().await;
        assert_eq!(approved.paired_device_id, joined.device_id);

        let gate = NetworkOperationTestGate::default();
        *fixture.owner.device_revoke_gates.lock().await = NetworkOperationTestGates {
            before_network: None,
            before_commit: Some(gate.clone()),
        };
        let owner = Arc::clone(&fixture.owner);
        let device_id = approved.paired_device_id.clone();
        let device_generation = approved.paired_device_generation;
        let revoke = tokio::spawn(async move {
            owner
                .revoke_device(device_id, device_generation, None)
                .await
        });
        timeout(COMMAND_WAIT, gate.wait_until_entered())
            .await
            .expect("device revoke must reach its commit gate");
        let operation = fixture.owner.operations.write().await;
        fixture.owner.begin_network_generation();
        let revision = fixture.owner.revision();
        let condition = fixture.owner.network_diagnostic_condition();
        gate.release();
        assert!(!revoke.is_finished());
        drop(operation);
        assert!(matches!(
            timeout(COMMAND_WAIT, revoke)
                .await
                .expect("stale device revoke must finish")
                .unwrap(),
            Err(DesktopStateError::DeviceAdminUnavailable)
        ));
        assert_eq!(fixture.owner.revision(), revision);
        assert_eq!(fixture.owner.network_diagnostic_condition(), condition);

        // The durable revoke already stands even though this call reported
        // the stale rejection.
        let snapshot = fixture.owner.snapshot().unwrap();
        let AccountSnapshot::Ready(account) = snapshot.account else {
            panic!("owner account should remain ready");
        };
        let account = serde_json::to_value(account).unwrap();
        assert!(
            account["devices"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|device| {
                    device["deviceId"] == approved.paired_device_id && device["status"] == "revoked"
                })
        );

        *fixture.owner.device_revoke_gates.lock().await = NetworkOperationTestGates::default();
        fixture.shutdown().await;
    })
    .await
    .expect("stale device revoke test must not hang");
}

/// M09: `shutdown_network_with_content_deadline` releases `self.operations`
/// before running network/mailbox/content teardown (it is only held briefly,
/// up front, to publish `shutting_down` and bump the network generation).
/// This exercises the three invariants that release depends on: operations-
/// only queries are never stuck behind teardown, a command that starts after
/// the flag flips still rejects itself and commits nothing, and repeated
/// `shutdown_network` calls keep returning the same cached terminal outcome.
#[tokio::test]
async fn shutdown_teardown_does_not_block_queries_or_admit_late_commands() {
    timeout(Duration::from_secs(60), async {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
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

        let gate = NetworkOperationTestGate::default();
        *state.shutdown_teardown_gate.lock().await = Some(gate.clone());
        let shutdown_state = Arc::clone(&state);
        let shutdown = tokio::spawn(async move { shutdown_state.shutdown_network().await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("shutdown must reach the teardown gate");

        // (a) An operations-only query completes while shutdown is parked
        // inside teardown, past the point where it releases `self.operations`.
        timeout(SHORT_WAIT, state.recent_activity())
            .await
            .expect("recent activity must not wait behind teardown")
            .unwrap();
        timeout(SHORT_WAIT, state.activity_page(None))
            .await
            .expect("activity page must not wait behind teardown")
            .unwrap();

        // (b) A command started after the flag flip still fails with its
        // existing shutdown error and commits nothing, even though
        // `self.operations` is free to acquire during this window.
        let revision_before = state.revision();
        let condition_before = state.network_diagnostic_condition();
        let peer_account_id = "00".repeat(32);
        assert!(matches!(
            timeout(
                SHORT_WAIT,
                state.retry_delivery(peer_account_id, unknown_delivery_id())
            )
            .await
            .expect("retry_delivery must not wait behind teardown")
            .unwrap_err(),
            DesktopStateError::PacketNetworkUnavailable
        ));
        assert_eq!(state.revision(), revision_before);
        assert_eq!(state.network_diagnostic_condition(), condition_before);

        gate.release();
        let outcome = timeout(COMMAND_WAIT, shutdown)
            .await
            .expect("shutdown must finish after gate release")
            .unwrap();

        // (c) A repeated `shutdown_network` returns the same terminal outcome.
        assert_eq!(state.shutdown_network().await, outcome);

        *state.shutdown_teardown_gate.lock().await = None;
    })
    .await
    .expect("shutdown teardown lock-narrowing test must not hang");
}

/// Code review P5 #3: a typing notice or a DM history status read that waits on `network` -- held
/// by a network start or refresh across network I/O -- holds no `operations` meanwhile, so every
/// other command runs on.
#[tokio::test]
async fn typing_and_history_status_never_hold_operations_while_waiting_on_the_network() {
    let pair = FriendPair::open().await;
    timeout(Duration::from_secs(60), async {
        let refresh = pair.state_a.network.lock().await;
        let typing_state = Arc::clone(&pair.state_a);
        let peer = pair.account_b_id.clone();
        let typing = tokio::spawn(async move { typing_state.send_dm_typing(peer, true).await });
        let status_state = Arc::clone(&pair.state_a);
        let status = tokio::spawn(async move { status_state.get_dm_history_sync_status().await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_account_queries_progress(&pair.state_a).await;
        assert!(!typing.is_finished() && !status.is_finished());
        drop(refresh);
        timeout(COMMAND_WAIT, typing)
            .await
            .expect("typing ends once the network is free")
            .unwrap()
            .ok();
        timeout(COMMAND_WAIT, status)
            .await
            .expect("the status read ends once the network is free")
            .unwrap()
            .unwrap();
        pair.shutdown().await;
    })
    .await
    .expect("the test finishes");
}
