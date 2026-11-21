use super::*;
use crate::ScopedSyncError;

const MAX_RETIRING: usize = 256;
type Retired = (Option<SessionKey>, bool);

#[derive(Default)]
pub(super) struct SessionRetirements {
    tasks: Mutex<JoinSet<(tokio::task::Id, Retired)>>,
    visits: Mutex<BTreeMap<tokio::task::Id, SessionKey>>,
}

impl SessionRetirements {
    pub(super) fn len(&self) -> usize {
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
    pub(super) fn full(&self) -> bool {
        self.len() >= MAX_RETIRING
    }
    pub(super) fn retire(
        &self,
        handle: ScopedSyncHandle,
        revoked: bool,
        visit: Option<SessionKey>,
    ) -> bool {
        handle.begin_stop(revoked);
        let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        if tasks.len() >= MAX_RETIRING {
            // Bulk revocation must still cut every writer immediately. Already accepted
            // sessions beyond the close budget are aborted rather than detached.
            handle.abort();
            tracing::info!(
                reason = "close_budget",
                "scoped session runtime: close budget exhausted; session aborted"
            );
            return false;
        }
        let completion = handle.opening_completion_guard();
        let task = tasks.spawn(async move {
            let result = handle.stop().await;
            if let Err(error) = &result {
                tracing::debug!(?error, "scoped session retirement failed");
            }
            (
                tokio::task::id(),
                (visit, result.is_ok() && completion.exchanged()),
            )
        });
        if let Some(key) = visit {
            self.visits
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(task.id(), key);
        }
        true
    }
    pub(super) fn visiting(&self) -> BTreeSet<SessionKey> {
        self.visits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .copied()
            .collect()
    }
    pub(super) async fn completed(&self) -> Option<Retired> {
        let result = std::future::poll_fn(|cx| {
            self.tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .poll_join_next(cx)
        })
        .await?;
        match result {
            Ok((id, outcome)) => {
                self.visits
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                Some(outcome)
            }
            Err(error) => {
                tracing::warn!(?error, "session retirement task failed");
                Some((
                    self.visits
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&error.id()),
                    false,
                ))
            }
        }
    }
}

pub(super) struct RuntimeSession {
    pub(super) inner: ScopedSyncHandle,
    retirements: Arc<SessionRetirements>,
}
impl RuntimeSession {
    pub(super) fn new(inner: ScopedSyncHandle, retirements: &Arc<SessionRetirements>) -> Self {
        Self {
            inner,
            retirements: Arc::clone(retirements),
        }
    }
    pub(super) fn retire(self, revoked: bool, visit: Option<SessionKey>) -> bool {
        self.retirements.retire(self.inner, revoked, visit)
    }
    /// Retires the session of a peer removed from the Space: `last`, the
    /// denials that removed it, is the last thing written before its close.
    pub(super) fn retire_removed(self, last: Vec<RoomScopedFrame>) -> bool {
        self.inner.cut_for_removal(last);
        self.retirements.retire(self.inner, false, None)
    }
    pub(super) async fn stop(self) -> Result<(), ScopedSyncError> {
        self.inner.stop().await
    }
}
impl std::ops::Deref for RuntimeSession {
    type Target = ScopedSyncHandle;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn retirement_budget_is_bounded_and_completions_free_capacity() {
        let jobs = SessionRetirements::default();
        for _ in 0..MAX_RETIRING {
            jobs.tasks
                .lock()
                .unwrap()
                .spawn(async { (tokio::task::id(), (None, true)) });
        }
        assert!(jobs.full());
        assert_eq!(jobs.completed().await, Some((None, true)));
        assert!(!jobs.full());
        while jobs.len() > 0 {
            jobs.completed().await;
        }
        assert_eq!(jobs.len(), 0);
    }
    #[tokio::test]
    async fn stalled_retirements_do_not_hold_the_async_caller() {
        let jobs = SessionRetirements::default();
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        for _ in 0..8 {
            let gate = Arc::clone(&gate);
            jobs.tasks.lock().unwrap().spawn(async move {
                let permit = gate.acquire().await.unwrap();
                permit.forget();
                (tokio::task::id(), (None, true))
            });
        }
        let independent = tokio::spawn(async {
            tokio::task::yield_now().await;
            7
        });
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), independent)
                .await
                .unwrap()
                .unwrap(),
            7
        );
        assert_eq!(jobs.len(), 8);
        gate.add_permits(8);
        while jobs.len() > 0 {
            assert_eq!(jobs.completed().await, Some((None, true)));
        }
    }

    #[test]
    fn recent_history_is_bounded_per_room_and_keeps_the_newest() {
        let room = RoomId::from_bytes([1; 32]);
        let other = RoomId::from_bytes([2; 32]);
        let now = Instant::now();
        let mut recent = BTreeMap::new();
        for value in 0..5000u32 {
            let mut id = [0; 32];
            id[..4].copy_from_slice(&value.to_be_bytes());
            recent.insert(
                (room, SessionPeer::Member(AccountId::from_bytes(id))),
                now + Duration::from_millis(value.into()),
            );
        }
        let kept = (other, SessionPeer::Member(AccountId::from_bytes([9; 32])));
        recent.insert(kept, now);
        prune_recent_room(&mut recent, room, 8, &BTreeMap::new());
        assert_eq!(recent.len(), 9);
        assert!(recent.contains_key(&kept));
        assert!(
            recent
                .iter()
                .filter(|(key, _)| key.0 == room)
                .all(|(_, time)| *time >= now + Duration::from_millis(4992))
        );
    }

    #[tokio::test]
    async fn reaping_one_device_keeps_a_surviving_pairs_recent_and_retry_state() {
        crate::scoped_room::session_runtime_tests::with_private_reader_sessions(
            |app, room, handles| async move {
                let retirements = Arc::new(SessionRetirements::default());
                let mut handles = handles.into_iter();
                let (peer, first) = handles.next().unwrap();
                let (_, survivor) = handles.next().unwrap();
                let key = (room, SessionPeer::Member(peer));
                first.begin_stop(false);
                tokio::time::timeout(Duration::from_secs(2), async {
                    while !first.is_finished() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
                let mut sessions = BTreeMap::new();
                for (value, handle) in [(1, first), (2, survivor)] {
                    sessions.insert(
                        (room, key.1, DeviceId::from_bytes([value; 32])),
                        SessionEntry {
                            handle: RuntimeSession::new(handle, &retirements),
                            outbound: true,
                            established: Instant::now(),
                            visit: false,
                            joined: false,
                        },
                    );
                }
                let mut recent = BTreeMap::from([(key, Instant::now())]);
                let mut retries = BTreeMap::new();
                reap_finished_sessions(
                    8,
                    &mut PriorityRuntime::new(2),
                    app.scoped_rooms().local_account_id().unwrap(),
                    DeviceId::from_bytes([7; 32]),
                    &mut sessions,
                    &mut retries,
                    &mut recent,
                    &mut BTreeSet::new(),
                )
                .await;
                assert_eq!(sessions.len(), 1);
                assert!(recent.contains_key(&key));
                assert!(!retries.contains_key(&key));
                for (_, entry) in sessions {
                    entry.handle.stop().await.unwrap();
                }
                for (_, handle) in handles {
                    handle.stop().await.unwrap();
                }
            },
        )
        .await;
    }
}
