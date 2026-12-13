use super::*;
use crate::scoped_room::writer::*;
mod reporting_tests {
    use super::*;

    use hub_core::{
        bounded::{BoundedString, BoundedVec},
        codec::CanonicalBytes,
        ids::{DeviceId, RoomId},
        wire::Ed25519Signature,
    };
    pub(super) fn report(reporter: AccountId) -> ReportBytes {
        let statement = CanonicalBytes::from_value(&ReportStatement {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([7; 32]),
            reporter,
            device_id: DeviceId::from_bytes([8; 32]),
            device_generation: 1,
            author_manifest_id: hub_core::ids::ManifestId::from_bytes([8; 32]),
            nonce: [1; 16],
            created_at_ms: 1000,
            target_kind: 2,
            target_account: Some(AccountId::from_bytes([9; 32])),
            channel_id: None,
            message_id: None,
            reason: 1,
            note: BoundedString::new(String::new()).unwrap(),
            evidence: BoundedVec::new(vec![]).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
        let report = SignedReport {
            report_id: report_id(statement.as_bytes()),
            statement,
            signature: Ed25519Signature::from_bytes([1; 64]),
        };
        ReportBytes::from_value(&report).unwrap()
    }
    pub(super) const TOPIC: RoomScopeId = RoomScopeId::from_bytes([7; 32]);
    #[test]
    fn reporting_queue_revokes_waiting_frames_and_refuses_ordinary_recipients() {
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([3; 32]);
        let reporter = AccountId::from_bytes([2; 32]);
        let queue = WriterQueue::new();
        assert!(!queue.send_report(TOPIC, report(reporter), 0));
        queue.set_report_access(local, peer, true, true, true);
        assert!(queue.send_report(TOPIC, report(reporter), 0));
        queue.set_report_access(local, peer, true, true, false);
        assert!(queue.drain_queued_for_test().is_empty());
        assert!(!queue.send_report(TOPIC, report(reporter), 0));
        queue.set_report_access(local, peer, true, false, true);
        assert!(!queue.send_report(TOPIC, report(reporter), 0));
        assert!(queue.send_report(TOPIC, report(local), 0));
        queue.withhold_topics(&[TOPIC]);
        assert!(queue.drain_queued_for_test().is_empty());
    }
    #[test]
    fn reporting_queued_or_unanswered_bodies_are_not_enqueued_twice() {
        let (local, peer) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([3; 32]),
        );
        let due = u64::from(RETRY_MIN_MS);
        let queue = WriterQueue::new();
        queue.set_report_access(local, peer, true, true, true);
        assert!(queue.send_report(TOPIC, report(local), 0));
        queue.reports().tick(due, tokio::time::Instant::now());
        assert!(queue.send_report(TOPIC, report(local), due));
        assert_eq!(
            queue.drain_queued_for_test().len(),
            1,
            "a queued body is kept once"
        );
        assert!(queue.send_report(TOPIC, report(local), due));
        assert!(
            queue.drain_queued_for_test().is_empty(),
            "an unanswered body waits"
        );
    }
}

#[cfg(test)]
mod reporting_exchange_gate_tests {
    use super::*;
    use hub_core::reporting::{ReportId, ReportOffer};
    #[test]
    fn reporting_metadata_and_wants_require_the_receiving_and_requesting_moderator() {
        let queue = WriterQueue::new();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let topic = RoomScopeId::from_bytes([3; 32]);
        let offer = ReportOffer {
            id: ReportId::from_bytes([4; 32]),
            reporter: local,
            target: None,
            status: None,
        };
        let sent = || queue.drain_queued_for_test().len();
        for (local_mod, peer_mod) in [(true, false), (false, true)] {
            queue.set_report_access(local, peer, true, local_mod, peer_mod);
            queue.exchange(topic, vec![offer.clone()], 0);
            assert_eq!(
                sent(),
                usize::from(peer_mod),
                "offers need a moderator peer"
            );
            queue.reports().request(offer.id, None);
            queue.exchange(topic, vec![], 0);
            assert_eq!(
                sent(),
                usize::from(local_mod),
                "wants need a moderator here"
            );
        }
    }
    #[test]
    fn reporting_receipt_cache_evicts_the_oldest_arrival_not_the_smallest_id() {
        let queue = WriterQueue::new();
        let old = ReportId::from_bytes([255; 32]);
        queue.reports().received(old);
        for n in 0u64..hub_store::reporting::MAX_ROOM_ENTRIES as u64 {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&n.to_be_bytes());
            queue.reports().received(ReportId::from_bytes(id));
        }
        assert!(!queue.reports().has_report(old));
    }
    #[test]
    fn reporting_changes_are_session_local_and_coalesce_without_room_broadcast_loss() {
        let (queue, other) = (WriterQueue::new(), WriterQueue::new());
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        queue.set_report_access(local, peer, true, true, true);
        for n in 0u64..300 {
            let mut id = [3; 32];
            id[..8].copy_from_slice(&n.to_be_bytes());
            queue.reports().changed(Some(ReportId::from_bytes(id)));
            queue.reports().changed(Some(ReportId::from_bytes(id)));
        }
        assert_eq!(queue.reports().take_changes().unwrap().len(), 300);
        assert!(other.reports().take_changes().unwrap().is_empty());
        assert!(queue.reports().begin_refresh(false));
        for n in 0u64..10_000 {
            let mut id = [3; 32];
            id[..8].copy_from_slice(&n.to_be_bytes());
            queue.reports().changed(Some(ReportId::from_bytes(id)));
            assert!(!queue.reports().begin_refresh(false));
        }
        assert!(queue.reports().state().dirty.len() <= hub_store::reporting::MAX_ROOM_ENTRIES);
        queue.reports().changed(None);
        assert!(queue.reports().take_changes().is_none());
    }
    #[test]
    fn reporting_full_request_cache_accepts_a_new_version_of_an_existing_id() {
        let queue = WriterQueue::new();
        let id = |n: u64| {
            let mut bytes = [5; 32];
            bytes[..8].copy_from_slice(&n.to_be_bytes());
            ReportId::from_bytes(bytes)
        };
        for n in 0..hub_store::reporting::MAX_ROOM_ENTRIES as u64 {
            assert!(queue.reports().request(id(n), None));
        }
        assert!(queue.reports().request(id(0), Some(id(5000))));
        assert!(!queue.reports().request(id(0), Some(id(5000))));
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reporting_worker_runs_jobs_in_one_serial_fifo() {
        let queue = WriterQueue::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (finish, done) = tokio::sync::oneshot::channel();
        for n in 0..32 {
            let seen = seen.clone();
            queue
                .reports()
                .work(move || seen.lock().unwrap().push(n))
                .await;
        }
        queue
            .reports()
            .work(move || {
                let _ = finish.send(());
            })
            .await;
        tokio::time::timeout(std::time::Duration::from_secs(5), done)
            .await
            .unwrap()
            .unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(*seen, (0..32).collect::<Vec<_>>());
    }
    #[test]
    fn reporting_worker_backpressures_and_drops_queued_captures_on_session_end() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        for writer_error in [false, true] {
            runtime.block_on(reporting_worker_teardown(writer_error));
        }
    }
    async fn reporting_worker_teardown(writer_error: bool) {
        let queue = WriterQueue::new();
        let observer = queue.downgrade().upgrade().unwrap();
        let (started, start) = tokio::sync::oneshot::channel();
        let (release, gate) = std::sync::mpsc::channel();
        let blocker = tokio::task::spawn_blocking(move || {
            let _ = started.send(());
            gate.recv().unwrap();
        });
        start.await.unwrap();
        let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut captures = Vec::new();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        for n in 0..=REPORT_WORK_BACKLOG {
            queue.set_report_access(local, peer, true, n.is_multiple_of(2), true);
            let payload = Arc::new(());
            captures.push(Arc::downgrade(&payload));
            let ran = ran.clone();
            queue
                .reports()
                .work(move || {
                    ran.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    drop(payload);
                })
                .await;
        }
        let mut waiting = Box::pin(queue.reports().work(|| {}));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut waiting)
                .await
                .is_err()
        );
        drop(waiting);
        if writer_error {
            fail_reporting_writer(&queue).await;
        }
        drop(queue);
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while captures.iter().any(|p| p.upgrade().is_some()) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(ran.load(std::sync::atomic::Ordering::SeqCst), 0);
        release.send(()).unwrap();
        blocker.await.unwrap();
        drop(observer);
    }

    async fn fail_reporting_writer(queue: &WriterQueue) {
        let (send, peer) = tokio::io::duplex(1);
        let (failed, mut failure) = mpsc::unbounded_channel();
        drop(peer); // Only the stream fails; no session/link cancellation is delivered.
        queue
            .enqueue_required(RoomScopedFrame {
                version: hub_core::wire::WireVersion::new(),
                kind: RoomScopedFrameKind::HeadsDigest {
                    topic: RoomScopeId::from_bytes([1; 32]),
                    digest: hub_core::room_scoped_session::RoomScopedHeadsDigest::from_bytes(
                        [1; 32],
                    ),
                    request: false,
                },
            })
            .unwrap();
        let writer = queue.start(Box::pin(send), failed);
        assert!(
            !tokio::time::timeout(
                std::time::Duration::from_secs(5),
                queue.reports().work(|| {})
            )
            .await
            .unwrap()
        );
        assert!(failure.recv().await.is_some());
        writer.await.unwrap();
    }

    #[test]
    fn reporting_bounded_version_caches_keep_new_ids_after_capacity() {
        let queue = WriterQueue::new();
        let id = |n: u64| {
            let mut b = [1; 32];
            b[..8].copy_from_slice(&n.to_be_bytes());
            ReportId::from_bytes(b)
        };
        for n in 0..9000 {
            queue.reports().received(id(n));
            assert!(queue.reports().request(id(n), None));
        }
        let state = queue.reports().state();
        assert!(state.view.get(&id(0)).is_none());
        let v = state.view.get(&id(8999)).unwrap();
        assert!(v.received && v.requested.is_some());
        assert!(state.wants.len() <= hub_store::reporting::MAX_ROOM_ENTRIES);
    }
    #[test]
    fn reporting_idle_workers_leave_the_blocking_pool_available() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let queues: Vec<_> = (0..8).map(|_| WriterQueue::new()).collect();
            for queue in &queues {
                let (sent, received) = tokio::sync::oneshot::channel();
                queue
                    .reports()
                    .work(move || {
                        let _ = sent.send(());
                    })
                    .await;
                tokio::time::timeout(std::time::Duration::from_secs(5), received)
                    .await
                    .unwrap()
                    .unwrap();
            }
        });
    }
}

#[test]
fn reporting_rates_refill_on_tick_and_refusals_back_off_without_reconnect() {
    let queue = WriterQueue::new();
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let id = ReportId::from_bytes([3; 32]);
    let retry_at = || queue.reports().state().view.get(&id).unwrap().retry_at;
    let base = tokio::time::Instant::now();
    let tick = |at: u64| {
        queue
            .reports()
            .tick(at, base + std::time::Duration::from_millis(at))
    };
    queue.set_report_access(local, peer, true, true, false);
    let mut at = 1;
    for round in 0..70 {
        for _ in 0..REPORTER_FRAMES {
            assert!(queue.reports().charge(1));
        }
        assert!(!queue.reports().charge(1));
        queue.set_report_access(local, peer, true, round % 2 == 0, false);
        assert!(
            !queue.reports().charge(1),
            "access changes must not reset rates"
        );
        let delay = u64::from(queue.reports().refused(id, at, RETRY_MIN_MS));
        assert_eq!(
            delay,
            u64::from(
                RETRY_MIN_MS
                    .saturating_mul(1 << round.min(6))
                    .min(RETRY_MAX_MS)
            )
        );
        tick(at + delay - 1);
        assert_eq!(retry_at(), at + delay);
        at += delay;
        tick(at);
        assert!(retry_at() > at, "a due retry backs off further");
    }
    assert!(
        !queue.reports().charge(REPORTER_BYTES + 1),
        "a reporter's refill is capped"
    );
    queue.set_report_access(local, peer, true, true, true);
    assert!(queue.reports().charge(REPORTER_BYTES + 1));
    queue.reports().state().outbound = SESSION_BYTES;
    let report = reporting_tests::report(local);
    assert!(!queue.send_report(reporting_tests::TOPIC, report.clone(), at));
    tick(at + 1);
    assert!(!queue.send_report(reporting_tests::TOPIC, report.clone(), at + 1));
    tick(at + 30_000);
    assert!(
        queue.send_report(reporting_tests::TOPIC, report, at + 30_000),
        "outbound rate refills once per sync interval"
    );
}
