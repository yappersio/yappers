use hub_core::ids::AccountId;
use hub_net::DialClass;
use std::num::NonZeroU16;

use super::super::mailbox::{MailboxResumeReport, MailboxTurn};
use super::super::{
    DeliveryRetryRuntimeReport, DeliveryRetryRuntimeSnapshot, DeliveryRetryTrigger,
    ExactDeliveryRetryDiagnostics,
};
use super::{
    MAX_CANDIDATES_PER_CLASS_QUANTUM, MailboxSchedule, PEER_DIRECT_RETRY_CAP,
    PEER_DIRECT_RETRY_FIRST, PeerDirectBackoffs, PeerOwnerQueue, SweepClock, asks_friend_recovery,
    merge_report, observe_peer_flush, publish_snapshot, run_cancellable_peer_work, skips_direct,
};

fn mailbox_report(
    more: bool,
    cleanup: Option<bool>,
    retry_in: Option<std::time::Duration>,
) -> MailboxResumeReport {
    MailboxResumeReport {
        more,
        cleanup,
        retry_in,
        issue: None,
    }
}

#[test]
fn cleanup_turns_run_alone_and_a_request_starts_a_cycle_before_the_next_page() {
    let mut schedule = MailboxSchedule::default();
    assert_eq!(schedule.next(), None);
    schedule.completed(&mailbox_report(false, Some(true), None));
    assert_eq!(schedule.next(), Some(MailboxTurn::Cleanup));
    schedule.completed(&mailbox_report(false, Some(true), None));
    assert_eq!(schedule.next(), Some(MailboxTurn::Cleanup));
    schedule.completed(&mailbox_report(false, Some(false), None));
    assert_eq!(schedule.next(), None);

    let mut schedule = MailboxSchedule::default();
    schedule.completed(&mailbox_report(false, Some(true), None));
    assert_eq!(schedule.next(), Some(MailboxTurn::Cleanup));
    schedule.request();
    schedule.completed(&mailbox_report(false, Some(true), None));
    assert_eq!(schedule.next(), Some(MailboxTurn::Cycle));
    schedule.completed(&mailbox_report(
        true,
        None,
        Some(std::time::Duration::from_secs(5)),
    ));
    assert_eq!(schedule.next(), Some(MailboxTurn::Cycle));
    schedule.completed(&mailbox_report(true, None, None));
    assert_eq!(schedule.next(), Some(MailboxTurn::Cycle));
    schedule.completed(&mailbox_report(false, Some(true), None));
    assert_eq!(schedule.next(), Some(MailboxTurn::Cleanup));

    let mut schedule = MailboxSchedule::default();
    schedule.completed(&mailbox_report(false, Some(true), None));
    schedule.request();
    assert_eq!(schedule.next(), Some(MailboxTurn::Cycle));
}

#[tokio::test(start_paused = true)]
async fn cleanup_turns_keep_the_earliest_mailbox_deadline() {
    let now = tokio::time::Instant::now();
    let mut sweeps = SweepClock::new(std::time::Duration::from_secs(300));
    sweeps.at = now + std::time::Duration::from_secs(60);
    sweeps.mailbox_deadline(Some(std::time::Duration::from_secs(120)));
    assert_eq!(sweeps.at, now + std::time::Duration::from_secs(60));
    sweeps.mailbox_deadline(Some(std::time::Duration::from_secs(5)));
    let held = now + std::time::Duration::from_secs(5);
    assert_eq!(sweeps.at, held);
    sweeps.mailbox_deadline(None);
    assert_eq!(sweeps.at, held, "a cleanup turn does not move the deadline");
    sweeps.mailbox_deadline(Some(std::time::Duration::from_secs(30)));
    assert_eq!(sweeps.at, held, "a later deadline does not postpone it");
    sweeps.at = now + std::time::Duration::from_secs(300);
    sweeps.mailbox_deadline(Some(std::time::Duration::ZERO));
    assert_eq!(
        sweeps.at,
        now + std::time::Duration::from_millis(250),
        "a past deadline keeps the short floor"
    );
}

#[test]
fn only_new_work_and_a_manual_retry_use_the_interactive_lane() {
    assert_eq!(
        DeliveryRetryTrigger::NewWork.dial_class(),
        DialClass::Interactive
    );
    assert_eq!(
        DeliveryRetryTrigger::Manual.dial_class(),
        DialClass::Interactive
    );
    for trigger in [
        DeliveryRetryTrigger::Startup,
        DeliveryRetryTrigger::Interval,
        DeliveryRetryTrigger::EndpointAddressChanged,
        DeliveryRetryTrigger::RecoveryCoalesced,
        DeliveryRetryTrigger::Continue,
    ] {
        assert_eq!(trigger.dial_class(), DialClass::Background);
    }
}

#[test]
fn idle_pending_selection_is_flat_from_64_to_512_real_routes() {
    use super::super::DeliveryRetryRoute;
    use super::{PendingRouteSelector, initial_route_map};
    use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
    use std::sync::Arc;
    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            self.0 += 1;
            Ok(())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let app = crate::HubApp::open(Some(dir.path())).unwrap();
    let local = AccountId::from_bytes([1; 32]);
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut Entropy(10)).unwrap());
    let mut costs = Vec::new();
    for count in [64, 512] {
        let routes = (0..count)
            .map(|index| {
                let mut peer = [0; 32];
                peer[..8].copy_from_slice(&(index as u64).to_be_bytes());
                DeliveryRetryRoute {
                    local_device: Arc::clone(&device),
                    local_account: local,
                    peer_account: AccountId::from_bytes(peer),
                    destination: hub_net::IrohEndpointAddr::new(
                        hub_net::IrohSecretKey::from_bytes(&[30; 32]).public(),
                    ),
                    mailbox: None,
                    manifest_refresh: None,
                    removal_delivery: None,
                    mailbox_only: false,
                }
            })
            .collect();
        let routes = initial_route_map(routes).unwrap();
        assert_eq!(routes.len(), count);
        let mut selector = PendingRouteSelector::default();
        for key in routes.keys().copied() {
            selector.add(key);
        }
        assert_eq!(selector.locals[&local], count);
        let mut owners = PeerOwnerQueue::default();
        for _ in 0..3 {
            owners.queue(
                selector.due(&app, u64::MAX).unwrap(),
                DeliveryRetryTrigger::Interval,
            );
        }
        for trigger in [
            DeliveryRetryTrigger::EndpointAddressChanged,
            DeliveryRetryTrigger::RecoveryCoalesced,
        ] {
            selector.recover_all(trigger);
            while !selector.recovery.is_empty() {
                let (keys, trigger) = selector.recovery_page(&app).unwrap();
                owners.queue(keys, trigger);
            }
        }
        let selected = owners.take_available(8, |key| routes.get(key).cloned());
        assert!(selected.is_empty());
        assert!(owners.pending.is_empty());
        costs.push((selector.examined_rows, selected.len()));
    }
    assert_eq!(costs, [(0, 0), (0, 0)]);
}

#[test]
fn pending_selector_removes_last_sender_and_coalesces_one_trailing_recovery() {
    use super::PendingRouteSelector;
    let dir = tempfile::tempdir().unwrap();
    let app = crate::HubApp::open(Some(dir.path())).unwrap();
    let key = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let mut selector = PendingRouteSelector::default();
    selector.add(key);
    selector.add((key.0, AccountId::from_bytes([3; 32])));
    selector.recover_local(key.0, DeliveryRetryTrigger::RecoveryCoalesced);
    for _ in 0..20 {
        selector.recover_local(key.0, DeliveryRetryTrigger::EndpointAddressChanged);
    }
    assert_eq!(selector.recovery.len(), 1);
    assert_eq!(
        selector.recovery_page(&app).unwrap().1,
        DeliveryRetryTrigger::EndpointAddressChanged
    );
    assert_eq!(selector.recovery.len(), 1);
    assert!(!selector.recovery[&key.0].rerun);
    assert!(selector.recovery_page(&app).unwrap().0.is_empty());
    assert!(selector.recovery.is_empty());
    selector.remove(key);
    assert_eq!(selector.locals[&key.0], 1);
    selector.recover_all(DeliveryRetryTrigger::RecoveryCoalesced);
    selector.remove((key.0, AccountId::from_bytes([3; 32])));
    assert!(selector.locals.is_empty());
    assert!(selector.recovery.is_empty());
    assert!(selector.due(&app, 0).unwrap().is_empty());
}

use crate::{
    DeliveryRetryReport, ExactDeliveryBackoff, ExactDeliveryDeadlineBucket, ExactDeliveryFailure,
    ExactDeliveryFailureStage, ExactDeliveryLane, ExactDeliveryRetryOutcome,
};

#[test]
fn class_quantum_is_exactly_one_candidate() {
    assert_eq!(MAX_CANDIDATES_PER_CLASS_QUANTUM, 1);
}

#[test]
fn peer_owner_queue_deduplicates_pending_and_active_follow_up() {
    let first = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let second = (
        AccountId::from_bytes([3; 32]),
        AccountId::from_bytes([4; 32]),
    );
    let mut owners = PeerOwnerQueue::default();
    owners.queue(
        [first, second, first],
        DeliveryRetryTrigger::RecoveryCoalesced,
    );
    let selected = owners.take_available(8, |key| Some(*key));
    assert_eq!(
        selected.iter().map(|(key, _, _)| *key).collect::<Vec<_>>(),
        vec![first, second]
    );
    owners.queue([first, first], DeliveryRetryTrigger::Interval);
    assert_eq!(owners.pending.len(), 1);
    assert_eq!(owners.queue, std::collections::VecDeque::from([first]));
    assert!(owners.take_available(8, |key| Some(*key)).is_empty());
    owners.complete(first);
    let follow_up = owners.take_available(8, |key| Some(*key));
    assert_eq!(follow_up.len(), 1);
    assert_eq!(follow_up[0].0, first);
    assert_eq!(follow_up[0].1, DeliveryRetryTrigger::Interval);
}

#[test]
fn completing_one_owner_refills_its_slot_without_waiting_for_others() {
    let keys = (0_u8..10)
        .map(|index| {
            (
                AccountId::from_bytes([index + 1; 32]),
                AccountId::from_bytes([index + 21; 32]),
            )
        })
        .collect::<Vec<_>>();
    let mut owners = PeerOwnerQueue::default();
    owners.queue(keys.iter().copied(), DeliveryRetryTrigger::Startup);
    let first = owners.take_available(8, |key| Some(*key));
    assert_eq!(first.len(), 8);
    assert_eq!(owners.active.len(), 8);
    owners.complete(keys[3]);
    let refill = owners.take_available(8, |key| Some(*key));
    assert_eq!(refill.len(), 1);
    assert_eq!(refill[0].0, keys[8]);
    assert_eq!(owners.active.len(), 8);
    assert!(owners.active.contains(&keys[0]));
}

#[tokio::test]
async fn cancelling_owned_peer_work_drops_parked_operation() {
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    let (report_tx, report_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(run_cancellable_peer_work(
        Box::pin(async move {
            let _ = entered_tx.send(());
            let _ = release_rx.await;
            let _ = report_tx.send(DeliveryRetryRuntimeReport {
                attempted: 1,
                ..DeliveryRetryRuntimeReport::default()
            });
        }),
        report_rx,
        cancel_rx,
    ));

    entered_rx.await.expect("parked work must start");
    cancel_tx.send(()).expect("owner must still receive cancel");
    let (report, cancelled, rest) = task.await.expect("owned work must join cleanly");

    assert!(cancelled);
    assert!(rest.is_none(), "cancelled work is not handed back");
    assert_eq!(report, DeliveryRetryRuntimeReport::default());
    assert!(release_tx.send(()).is_err(), "parked work must be dropped");
}

/// Report A: a flush that reported hands its route on at once and comes back to finish the
/// tails of its delivered fan-outs; one that ended reports what it sent.
#[tokio::test]
async fn reported_peer_work_hands_back_its_tails_and_finished_work_reports() {
    let (report_tx, report_rx) = tokio::sync::oneshot::channel();
    let (_cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let reported = DeliveryRetryRuntimeReport {
        delivered: 1,
        ..DeliveryRetryRuntimeReport::default()
    };
    let (report, cancelled, rest) = run_cancellable_peer_work(
        Box::pin(async move {
            let _ = report_tx.send(reported);
            let _ = release_rx.await;
        }),
        report_rx,
        cancel_rx,
    )
    .await;
    assert_eq!(report, reported);
    assert!(!cancelled);
    let rest = rest.expect("the tails come back to run");
    release_tx.send(()).expect("the tails still run");
    rest.await;

    let (report_tx, report_rx) = tokio::sync::oneshot::channel();
    let (_cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    let (report, cancelled, rest) = run_cancellable_peer_work(
        Box::pin(async move {
            let _ = report_tx.send(reported);
        }),
        report_rx,
        cancel_rx,
    )
    .await;
    assert_eq!(report, reported);
    assert!(!cancelled);
    assert!(rest.is_none(), "finished work has nothing left to run");
}

#[test]
fn removed_active_owner_holds_slot_until_completion() {
    let first = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let second = (
        AccountId::from_bytes([3; 32]),
        AccountId::from_bytes([4; 32]),
    );
    let mut owners = PeerOwnerQueue::default();
    owners.queue([first, second], DeliveryRetryTrigger::Startup);
    assert_eq!(owners.take_available(1, |key| Some(*key))[0].0, first);

    owners.remove(&first);
    assert!(owners.take_available(1, |key| Some(*key)).is_empty());
    owners.complete(first);

    assert_eq!(owners.take_available(1, |key| Some(*key))[0].0, second);
}

#[test]
fn stale_pending_prefix_cannot_hide_valid_tail() {
    let keys = (0_u8..10)
        .map(|index| {
            (
                AccountId::from_bytes([index + 1; 32]),
                AccountId::from_bytes([index + 21; 32]),
            )
        })
        .collect::<Vec<_>>();
    let valid = [keys[8], keys[9]]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    let mut owners = PeerOwnerQueue::default();
    owners.queue(keys, DeliveryRetryTrigger::RecoveryCoalesced);
    let selected = owners.take_available(8, |key| valid.contains(key).then_some(*key));
    assert_eq!(
        selected.iter().map(|(key, _, _)| *key).collect::<Vec<_>>(),
        valid.into_iter().collect::<Vec<_>>()
    );
    assert!(owners.queue.is_empty());
}

#[test]
fn peer_owner_queue_is_bounded_and_removed_routes_are_purged() {
    let mut owners = PeerOwnerQueue::default();
    let keys = (0..super::super::MAX_DELIVERY_RETRY_ROUTES + 32).map(|index| {
        let bytes = (index as u64).to_le_bytes();
        let mut local = [0_u8; 32];
        local[..8].copy_from_slice(&bytes);
        let mut peer = [1_u8; 32];
        peer[..8].copy_from_slice(&bytes);
        (AccountId::from_bytes(local), AccountId::from_bytes(peer))
    });
    owners.queue(keys, DeliveryRetryTrigger::RecoveryCoalesced);
    assert_eq!(
        owners.pending.len(),
        super::super::MAX_DELIVERY_RETRY_ROUTES
    );
    let removed = *owners.pending.keys().next().unwrap();
    owners.remove(&removed);
    assert!(!owners.pending.contains_key(&removed));
    assert!(!owners.queue.contains(&removed));
}

#[test]
fn batched_reports_saturatingly_accumulate_every_route() {
    let mut total = DeliveryRetryRuntimeReport {
        routes_considered: 8,
        attempted: u32::MAX,
        ..DeliveryRetryRuntimeReport::default()
    };
    merge_report(
        &mut total,
        DeliveryRetryRuntimeReport {
            routes_considered: 9,
            attempted: 1,
            failed_routes: 2,
            mailbox_acknowledged: 4,
            mailbox_failed: 5,
            ..DeliveryRetryRuntimeReport::default()
        },
    );
    assert_eq!(total.routes_considered, 17);
    assert_eq!(total.attempted, u32::MAX);
    assert_eq!(total.failed_routes, 2);
    assert_eq!(total.mailbox_acknowledged, 4);
    assert_eq!(total.mailbox_failed, 5);
}

#[test]
fn interval_keeps_backoff_while_recovery_triggers_reset_it() {
    assert!(!DeliveryRetryTrigger::Interval.resets_backoff());
    for trigger in [
        DeliveryRetryTrigger::Startup,
        DeliveryRetryTrigger::EndpointAddressChanged,
        DeliveryRetryTrigger::RecoveryCoalesced,
        DeliveryRetryTrigger::Manual,
    ] {
        assert!(trigger.resets_backoff());
    }
}

fn runtime_report(outcome: ExactDeliveryRetryOutcome) -> DeliveryRetryRuntimeReport {
    let mut exact = ExactDeliveryRetryDiagnostics::default();
    exact.absorb_report(DeliveryRetryReport {
        exact_outcome: Some(outcome),
        ..DeliveryRetryReport::default()
    });
    DeliveryRetryRuntimeReport {
        exact,
        ..DeliveryRetryRuntimeReport::default()
    }
}

#[test]
fn failure_free_snapshots_preserve_historical_failure_representative() {
    let (snapshots, _) = tokio::sync::watch::channel::<Option<DeliveryRetryRuntimeSnapshot>>(None);
    let failure = ExactDeliveryFailure {
        lane: ExactDeliveryLane::Generic,
        stage: ExactDeliveryFailureStage::Timeout,
        code: NonZeroU16::new(41).unwrap(),
    };
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::RecoveryCoalesced,
        runtime_report(ExactDeliveryRetryOutcome::Failed(failure)),
    );
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::Interval,
        runtime_report(ExactDeliveryRetryOutcome::BackoffWaiting(
            ExactDeliveryBackoff {
                lane: ExactDeliveryLane::Generic,
                attempt_count: 3,
                deadline_bucket: ExactDeliveryDeadlineBucket::WithinFiveMinutes,
            },
        )),
    );
    assert_eq!(
        snapshots.borrow().as_ref().unwrap().retained_exact_failure,
        Some(failure)
    );
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::Interval,
        DeliveryRetryRuntimeReport::default(),
    );
    assert_eq!(
        snapshots.borrow().as_ref().unwrap().retained_exact_failure,
        Some(failure)
    );
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::RecoveryCoalesced,
        runtime_report(ExactDeliveryRetryOutcome::DeliveryChanged),
    );
    assert_eq!(
        snapshots.borrow().as_ref().unwrap().retained_exact_failure,
        Some(failure)
    );
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::RecoveryCoalesced,
        runtime_report(ExactDeliveryRetryOutcome::Attempted),
    );
    assert_eq!(
        snapshots.borrow().as_ref().unwrap().retained_exact_failure,
        Some(failure)
    );
}

#[test]
fn failure_representative_is_deterministic_and_new_sweep_replaces_retained_one() {
    let first = ExactDeliveryFailure {
        lane: ExactDeliveryLane::Generic,
        stage: ExactDeliveryFailureStage::Frame,
        code: NonZeroU16::new(30).unwrap(),
    };
    let second = ExactDeliveryFailure {
        lane: ExactDeliveryLane::Generic,
        stage: ExactDeliveryFailureStage::Connect,
        code: NonZeroU16::new(10).unwrap(),
    };
    let mut left = runtime_report(ExactDeliveryRetryOutcome::Failed(first));
    left.exact
        .merge(runtime_report(ExactDeliveryRetryOutcome::Failed(second)).exact);
    let mut right = runtime_report(ExactDeliveryRetryOutcome::Failed(second));
    right
        .exact
        .merge(runtime_report(ExactDeliveryRetryOutcome::Failed(first)).exact);
    assert_eq!(left.exact, right.exact);
    assert_eq!(left.exact.representative_failure, Some(second));

    let (snapshots, _) = tokio::sync::watch::channel::<Option<DeliveryRetryRuntimeSnapshot>>(None);
    publish_snapshot(&snapshots, DeliveryRetryTrigger::Startup, left);
    let replacement = ExactDeliveryFailure {
        lane: ExactDeliveryLane::Generic,
        stage: ExactDeliveryFailureStage::Resource,
        code: NonZeroU16::new(40).unwrap(),
    };
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::Interval,
        runtime_report(ExactDeliveryRetryOutcome::Failed(replacement)),
    );
    assert_eq!(
        snapshots.borrow().as_ref().unwrap().retained_exact_failure,
        Some(replacement)
    );
}

#[test]
fn backoff_representative_prefers_earliest_deadline() {
    let later = ExactDeliveryBackoff {
        lane: ExactDeliveryLane::Generic,
        attempt_count: 1,
        deadline_bucket: ExactDeliveryDeadlineBucket::Later,
    };
    let urgent = ExactDeliveryBackoff {
        lane: ExactDeliveryLane::Generic,
        attempt_count: 9,
        deadline_bucket: ExactDeliveryDeadlineBucket::WithinThirtySeconds,
    };
    let mut left = runtime_report(ExactDeliveryRetryOutcome::BackoffWaiting(later));
    left.exact
        .merge(runtime_report(ExactDeliveryRetryOutcome::BackoffWaiting(urgent)).exact);
    let mut right = runtime_report(ExactDeliveryRetryOutcome::BackoffWaiting(urgent));
    right
        .exact
        .merge(runtime_report(ExactDeliveryRetryOutcome::BackoffWaiting(later)).exact);

    assert_eq!(left.exact, right.exact);
    assert_eq!(left.exact.backoff_waiting, 2);
    assert_eq!(left.exact.representative_backoff, Some(urgent));
}

/// Swarm spam run 3: direct delivery to a peer is retried on one backoff per
/// peer. A flush whose dials reach no device of the peer starts or grows it
/// and asks for the next flush at once, which fills the peer's mailbox; a
/// full mailbox batch asks for the next; a delivered packet ends the backoff
/// and asks for a flush of everything pending, whose receipts settle what
/// the mailbox holds; a flush that found nothing due, or met a refusal,
/// asks for nothing.
#[tokio::test(start_paused = true)]
async fn the_peer_backoff_follows_what_each_flush_saw() {
    let key = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let mut backoffs = PeerDirectBackoffs::new();
    let unreachable = DeliveryRetryRuntimeReport {
        attempted: 1,
        deferred: 1,
        direct_unreachable: 1,
        more_due: true,
        ..DeliveryRetryRuntimeReport::default()
    };
    // The only due delivery found the peer unreachable: nothing follows.
    assert_eq!(
        observe_peer_flush(
            &mut PeerDirectBackoffs::new(),
            key,
            false,
            &DeliveryRetryRuntimeReport {
                more_due: false,
                ..unreachable
            }
        ),
        None
    );

    let next = Some(DeliveryRetryTrigger::Continue);
    assert_eq!(
        observe_peer_flush(&mut backoffs, key, false, &unreachable),
        next
    );
    let first = backoffs[&key];
    assert_eq!(first.failures, 1);
    let wait = first.retry_at - tokio::time::Instant::now();
    assert!(wait >= PEER_DIRECT_RETRY_FIRST / 2 && wait <= PEER_DIRECT_RETRY_FIRST);
    assert!(skips_direct(&backoffs, &key));

    let mailboxed = DeliveryRetryRuntimeReport {
        deferred: 16,
        mailbox_acknowledged: 16,
        more_due: true,
        ..DeliveryRetryRuntimeReport::default()
    };
    assert_eq!(
        observe_peer_flush(&mut backoffs, key, true, &mailboxed),
        next
    );
    assert_eq!(backoffs[&key].failures, 1, "a mailbox batch dials nothing");
    assert_eq!(
        observe_peer_flush(
            &mut backoffs,
            key,
            true,
            &DeliveryRetryRuntimeReport {
                more_due: false,
                ..mailboxed
            }
        ),
        None,
        "the last batch asks for no other"
    );
    assert_eq!(
        observe_peer_flush(
            &mut backoffs,
            key,
            true,
            &DeliveryRetryRuntimeReport {
                deferred: 3,
                mailbox_failed: 1,
                more_due: true,
                ..DeliveryRetryRuntimeReport::default()
            }
        ),
        None
    );

    // The backoff ends; the next dial fails again and doubles it, up to its cap.
    tokio::time::advance(PEER_DIRECT_RETRY_FIRST).await;
    assert!(!skips_direct(&backoffs, &key));
    assert_eq!(
        observe_peer_flush(&mut backoffs, key, false, &unreachable),
        next
    );
    let second = backoffs[&key];
    assert_eq!(second.failures, 2);
    let wait = second.retry_at - tokio::time::Instant::now();
    assert!(
        wait >= PEER_DIRECT_RETRY_FIRST / 2 && wait <= PEER_DIRECT_RETRY_FIRST,
        "the first six failed dials keep the first wait"
    );
    for _ in 0..20 {
        observe_peer_flush(&mut backoffs, key, false, &unreachable);
    }
    assert!(backoffs[&key].retry_at - tokio::time::Instant::now() <= PEER_DIRECT_RETRY_CAP);

    // A delivered packet shows the peer reachable.
    assert_eq!(
        observe_peer_flush(
            &mut backoffs,
            key,
            false,
            &DeliveryRetryRuntimeReport {
                attempted: 1,
                delivered: 1,
                ..DeliveryRetryRuntimeReport::default()
            }
        ),
        Some(DeliveryRetryTrigger::RecoveryCoalesced)
    );
    assert!(backoffs.is_empty());
    assert!(!skips_direct(&backoffs, &key));
}

/// A direct flush takes one delivery. When it reached the peer but got no receipt -- the
/// peer turned that packet down, as a device that does not hold the sender as a contact yet
/// turns down its profile card ask -- the next due delivery goes at once: the deferred one is
/// no longer due, so a friend's acceptance queued behind it is not held until the refused
/// packet is due again and taken first once more.
#[test]
fn a_reached_peer_that_refused_one_delivery_gets_the_next_due_one_at_once() {
    let key = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let refused = DeliveryRetryRuntimeReport {
        attempted: 1,
        deferred: 1,
        mailbox_failed: 1,
        more_due: true,
        ..DeliveryRetryRuntimeReport::default()
    };
    let mut backoffs = PeerDirectBackoffs::new();
    assert_eq!(
        observe_peer_flush(&mut backoffs, key, false, &refused),
        Some(DeliveryRetryTrigger::Continue)
    );
    assert!(
        backoffs.is_empty(),
        "a reached peer starts no direct backoff"
    );
    for (report, why) in [
        (
            DeliveryRetryRuntimeReport {
                more_due: false,
                ..refused
            },
            "nothing else is due",
        ),
        (
            DeliveryRetryRuntimeReport {
                deferred: 0,
                ..refused
            },
            "nothing left the due set",
        ),
        (
            DeliveryRetryRuntimeReport {
                failed_routes: 1,
                ..refused
            },
            "the route failed",
        ),
    ] {
        assert_eq!(
            observe_peer_flush(&mut backoffs, key, false, &report),
            None,
            "{why}"
        );
    }
}

#[test]
fn new_work_and_continuations_take_only_due_deliveries() {
    for trigger in [
        DeliveryRetryTrigger::NewWork,
        DeliveryRetryTrigger::Continue,
    ] {
        assert!(!trigger.resets_backoff(), "{trigger:?}");
    }
    assert!(DeliveryRetryTrigger::RecoveryCoalesced.resets_backoff());
}

/// Code review P1 #9: an idle runtime's due sweeps space out to five minutes; a deferred
/// delivery's retry time and found work bring the next sweep back.
#[tokio::test(start_paused = true)]
async fn idle_sweeps_double_to_the_cap_and_a_known_retry_wakes_them_sooner() {
    use super::{IDLE_SWEEP_CAP, SweepClock};
    use std::time::Duration;
    let base = Duration::from_secs(5);
    let mut clock = SweepClock::new(base);
    let mut waits = Vec::new();
    for _ in 0..10 {
        let start = tokio::time::Instant::now();
        clock.swept(false);
        waits.push((clock.at - start).as_secs());
    }
    assert_eq!(waits, [10, 20, 40, 80, 160, 300, 300, 300, 300, 300]);
    assert_eq!(IDLE_SWEEP_CAP, Duration::from_secs(300));

    let now = tokio::time::Instant::now();
    clock.flushed(&DeliveryRetryRuntimeReport {
        next_retry_at_ms: Some(hub_core::time::unix_now_ms_saturating() + 20_000),
        ..DeliveryRetryRuntimeReport::default()
    });
    let wait = clock.at - now;
    assert!(
        wait >= Duration::from_secs(19) && wait <= Duration::from_secs(21),
        "the deferred delivery's retry is the next sweep: {wait:?}"
    );

    clock.swept(false);
    clock.flushed(&DeliveryRetryRuntimeReport {
        attempted: 1,
        ..DeliveryRetryRuntimeReport::default()
    });
    assert_eq!(clock.at - tokio::time::Instant::now(), base);
    clock.swept(false);
    assert_eq!(
        clock.at - tokio::time::Instant::now(),
        base * 2,
        "found work starts the idle doubling over"
    );
}

#[tokio::test]
async fn changed_route_cancels_old_flush_and_requeues_without_overlapping_owners() {
    let key = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let mut owners = PeerOwnerQueue::default();
    owners.queue([key], DeliveryRetryTrigger::Startup);
    assert_eq!(owners.take_available(1, |_| Some("old"))[0].2, "old");
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    let mut cancellations = std::collections::BTreeMap::from([(key, cancel)]);
    super::replace_active_route(key, &mut cancellations, &mut owners);
    cancelled
        .await
        .expect("the obsolete flush must be cancelled");
    assert!(
        owners.take_available(2, |_| Some("new")).is_empty(),
        "the replacement must wait for the cancelled future to drop"
    );
    assert!(
        owners.active.contains(&key),
        "retirement must still join the cancelled owner"
    );
    owners.complete(key);
    let replacement = owners.take_available(1, |_| Some("new"));
    assert_eq!(replacement.len(), 1);
    assert_eq!(replacement[0].1, DeliveryRetryTrigger::NewWork);
    assert_eq!(replacement[0].2, "new");
    // Replacing an idle route must not invent another delivery opportunity.
    super::replace_active_route(key, &mut cancellations, &mut owners);
    assert!(owners.pending.is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_first_six_failed_dials_keep_the_first_direct_wait() {
    let key = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let mut backoffs = PeerDirectBackoffs::new();
    let unreachable = DeliveryRetryRuntimeReport {
        attempted: 1,
        deferred: 1,
        direct_unreachable: 1,
        ..DeliveryRetryRuntimeReport::default()
    };
    for _ in 1..=crate::delivery_retry::unreachable_devices::DIRECT_RETRY_FLAT_ATTEMPTS {
        observe_peer_flush(&mut backoffs, key, false, &unreachable);
        let wait = backoffs[&key].retry_at - tokio::time::Instant::now();
        assert!(
            wait >= PEER_DIRECT_RETRY_FIRST / 2 && wait <= PEER_DIRECT_RETRY_FIRST,
            "a peer that just came online is reached within about a minute"
        );
    }
    observe_peer_flush(&mut backoffs, key, false, &unreachable);
    let seventh = backoffs[&key].retry_at - tokio::time::Instant::now();
    assert!(
        seventh >= PEER_DIRECT_RETRY_FIRST && seventh <= PEER_DIRECT_RETRY_FIRST * 2,
        "the seventh failed dial doubles the wait"
    );
    for _ in 0..40 {
        observe_peer_flush(&mut backoffs, key, false, &unreachable);
    }
    assert!(
        backoffs[&key].retry_at - tokio::time::Instant::now() <= PEER_DIRECT_RETRY_CAP,
        "the wait never passes the cap"
    );
}

/// Real-network rank 35: a direct send the peer's devices never answered asks for the friend's
/// restore locator, as a failed route does; a delivered flush, a flush the mailbox alone took,
/// or one that found nothing due asks for nothing.
#[test]
fn an_unanswered_direct_send_asks_for_the_friends_restore_locator() {
    let unreachable = DeliveryRetryRuntimeReport {
        attempted: 1,
        deferred: 1,
        direct_unreachable: 1,
        mailbox_acknowledged: 1,
        ..DeliveryRetryRuntimeReport::default()
    };
    assert!(asks_friend_recovery(&unreachable));
    assert!(asks_friend_recovery(&DeliveryRetryRuntimeReport {
        failed_routes: 1,
        ..DeliveryRetryRuntimeReport::default()
    }));
    assert!(!asks_friend_recovery(&DeliveryRetryRuntimeReport {
        attempted: 1,
        delivered: 1,
        ..DeliveryRetryRuntimeReport::default()
    }));
    assert!(!asks_friend_recovery(&DeliveryRetryRuntimeReport {
        mailbox_acknowledged: 1,
        ..DeliveryRetryRuntimeReport::default()
    }));
    assert!(!asks_friend_recovery(&DeliveryRetryRuntimeReport::default()));
}

/// Decision 2026-11-29: a full friend list with a full window of strangers' pending requests --
/// the strangers queued first -- still queues a retry for every friend.
#[test]
fn pending_strangers_never_push_a_friend_out_of_the_retry_queue() {
    let key = |index: usize, stranger: bool| {
        let bytes = (index as u64).to_le_bytes();
        let local = AccountId::from_bytes([7; 32]);
        let mut peer = [u8::from(stranger) + 1; 32];
        peer[..8].copy_from_slice(&bytes);
        (local, AccountId::from_bytes(peer))
    };
    let strangers =
        (0..hub_core::limits::MAX_PENDING_INBOUND_REQUESTS).map(|index| key(index, true));
    let friends = (0..hub_core::limits::MAX_RELATIONSHIP_PEERS)
        .map(|index| key(index, false))
        .collect::<Vec<_>>();
    let mut owners = PeerOwnerQueue::default();
    owners.queue(strangers, DeliveryRetryTrigger::RecoveryCoalesced);
    owners.queue(
        friends.iter().copied(),
        DeliveryRetryTrigger::RecoveryCoalesced,
    );
    assert!(
        friends
            .iter()
            .all(|friend| owners.pending.contains_key(friend)),
        "every friend keeps its retry"
    );
}
