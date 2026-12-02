use super::*;
use crate::{push_registration::PushNetwork, scoped_room::ScopedRoomSessionClient};
use hub_viewbase::domain::DecodedDomainBody;
use std::{collections::BTreeSet, sync::Arc};

pub(crate) struct SiblingWakeRuntime(tokio::task::JoinHandle<()>);
impl Drop for SiblingWakeRuntime {
    fn drop(&mut self) {
        self.0.abort();
    }
}
impl SiblingWakeRuntime {
    pub(crate) async fn shutdown(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }

    pub(crate) fn spawn(network: PushNetwork, sessions: ScopedRoomSessionClient) -> Self {
        Self(tokio::spawn(run(network, sessions)))
    }
}
#[derive(Default)]
struct Snapshot {
    interests: BTreeMap<Device, SiblingWakeState>,
    reads: ReadPositions,
    /// Whether the manifest lists another active device than this one.
    siblings: bool,
}
fn states(network: &PushNetwork) -> Snapshot {
    let Ok(authority) = network.app.current_manifest_authority(network.account_id) else {
        return Snapshot::default();
    };
    let Ok(reduction) = crate::account_view_publication::prepare_account_reduction_for_reading(
        network.app.store(),
        network.account_id,
        Some(&authority),
    ) else {
        return Snapshot::default();
    };
    // A removed device leaves the manifest: it is no longer a reason to sign a read record.
    let siblings = crate::dm_history::has_other_active_device(
        authority.manifest(),
        network.device.device_id(),
        network.device.generation(),
    );
    let mut latest = BTreeMap::<Device, (u64, SiblingWakeState)>::new();
    for op in &reduction.domain().decoded {
        let DecodedDomainBody::SiblingWakeState(state) = op.body() else {
            continue;
        };
        let body = &op.operation().unsigned.id_body;
        let key = (body.author_device_id, body.author_device_generation);
        if !authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|d| (d.device_id, d.device_generation) == key)
        {
            continue;
        }
        if latest
            .get(&key)
            .is_none_or(|(seq, _)| *seq < body.source_seq)
        {
            latest.insert(key, (body.source_seq, state.clone()));
        }
    }
    Snapshot {
        interests: latest
            .into_iter()
            .map(|(key, (_, state))| (key, state))
            .collect(),
        reads: observed_reads(&prepared.base.domain().decoded),
        siblings,
    }
}
/// Adopts every read position of `snapshot` newer than the one `adopted` last settled, and
/// records what settled. Only changed channels reach the store, so an account sync that
/// brings one read record costs one point read per channel it names. Returns whether some
/// position is left for a later pass (its Space's evidence moved, or the store failed).
fn adopt_reads(app: &Arc<HubApp>, snapshot: &Snapshot, adopted: &mut ReadPositions) -> bool {
    let fresh: ReadPositions = snapshot
        .reads
        .iter()
        .filter(|(key, position)| adopted.get(key).is_none_or(|seen| seen < position))
        .map(|(key, position)| (*key, *position))
        .collect();
    if fresh.is_empty() {
        return false;
    }
    match crate::run_store_work(|| crate::scoped_room::adopt_sibling_reads(app, &fresh)) {
        Ok(settled) => {
            let left = fresh.len() > settled.len();
            for key in settled {
                adopted.insert(key, fresh[&key]);
            }
            left
        }
        Err(error) => {
            tracing::debug!(?error, "sibling read adoption deferred");
            true
        }
    }
}
/// The account-core fold, reused while the account view's evidence revision stays the same.
#[derive(Default)]
struct SnapshotCache {
    revision: Option<u64>,
    snapshot: Snapshot,
}
impl SnapshotCache {
    /// Refolds when the evidence revision moved; returns whether it did.
    fn refresh(&mut self, network: &PushNetwork) -> bool {
        let revision = network
            .app
            .store()
            .account_views()
            .evidence_revision(network.account_id)
            .ok();
        if revision.is_none() || revision != self.revision {
            self.snapshot = states(network);
            self.revision = revision;
            return true;
        }
        false
    }
}
/// Only another active device's enabled interests make any per-event work worthwhile.
fn sibling_interests(snapshot: &Snapshot, own: DeviceId) -> BTreeMap<Device, &SiblingWakeState> {
    snapshot
        .interests
        .iter()
        .filter(|(device, state)| device.0 != own && state.enabled)
        .map(|(device, state)| (*device, state))
        .collect()
}
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// A send's own timeout plus the margin its result needs to come back.
const SEND_WINDOW: Duration = Duration::from_secs(6);
async fn run(network: PushNetwork, sessions: ScopedRoomSessionClient) {
    let app = Arc::clone(&network.app);
    let own = (network.device.device_id(), network.device.generation());
    let mut pending = Pending::default();
    let mut sends = tokio::task::JoinSet::new();
    let mut in_flight = BTreeMap::<Device, Instant>::new();
    let mut cache = SnapshotCache::default();
    let mut read_gate = ReadPublication::default();
    let mut read_wait = None;
    let mut adopted = ReadPositions::new();
    crate::run_store_work(|| cache.refresh(&network));
    app.sibling_wake
        .set_sibling_interests(!sibling_interests(&cache.snapshot, own.0).is_empty());
    app.sibling_wake.set_siblings(cache.snapshot.siblings);
    let mut adoption_left = adopt_reads(&app, &cache.snapshot, &mut adopted);
    // The last own interests this device signed, compared in memory instead of refolding.
    let mut published = cache.snapshot.interests.get(&own).cloned();
    if let Some(state) = &published {
        app.sibling_wake
            .local
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| (network.account_id, state.clone()));
    }
    // Replay unsynced durable markers after a restart, once a sibling exists; this hint
    // contains no private IDs.
    app.sibling_wake
        .reads_dirty
        .store(true, std::sync::atomic::Ordering::Release);
    app.sibling_wake.changed.notify_one();
    loop {
        let deadline = pending.deadline().into_iter().chain(read_wait).min();
        tokio::select! {
            joined = sends.join_next(), if !sends.is_empty() => {
                if let Some(Ok((device, started, sent))) = joined {
                    in_flight.remove(&device);
                    if sent {
                        pending.woke(device, started);
                    }
                }
                continue;
            }
            _ = app.sibling_wake.changed.notified() => {},
            _ = async { match deadline { Some(at) => tokio::time::sleep_until(at).await, None => std::future::pending().await } } => {},
        }
        if let Some(local) = app
            .sibling_wake
            .local(network.account_id)
            .filter(|local| published.as_ref() != Some(local))
        {
            match crate::run_store_work(|| {
                app.account_checkpoints().publish_sibling_wake_state(
                    &network.device,
                    &local,
                    crate::push_registration::transport::wall_ms(),
                )
            }) {
                Ok(_) => published = Some(local),
                Err(error) => tracing::debug!(
                    ?error,
                    "sibling wake state publication deferred until next event"
                ),
            }
        }
        let refolded = crate::run_store_work(|| cache.refresh(&network));
        let siblings = sibling_interests(&cache.snapshot, own.0);
        app.sibling_wake.set_sibling_interests(!siblings.is_empty());
        app.sibling_wake.set_siblings(cache.snapshot.siblings);
        // A sibling's read record arrives by account sync, whose AccountProjection wakes this
        // loop and moves the evidence revision; a message admission refolds nothing.
        if refolded || adoption_left {
            adoption_left = adopt_reads(&app, &cache.snapshot, &mut adopted);
        }
        read_wait = None;
        if cache.snapshot.siblings
            && app
                .sibling_wake
                .reads_dirty
                .load(std::sync::atomic::Ordering::Acquire)
        {
            match read_gate.take(Instant::now()) {
                Err(at) => read_wait = Some(at),
                Ok(next) => {
                    app.sibling_wake
                        .reads_dirty
                        .store(false, std::sync::atomic::Ordering::Release);
                    let published_reads = crate::run_store_work(|| {
                        let now = crate::push_registration::transport::wall_ms();
                        let more = app
                            .account_checkpoints()
                            .publish_sibling_wake_reads(&network.device, now)?;
                        // The same newest positions ride the DM history log, whose carrier
                        // reaches a sibling that is never online with this one: one
                        // latest-state row and intent per account, replaced by the next.
                        if let Err(error) = app.store().message_archive().note_space_reads(
                            network.account_id,
                            crate::dm_history::carries_to_siblings(&app, network.account_id),
                            now,
                        ) {
                            tracing::debug!(?error, "Space reads carrier note deferred");
                        }
                        Ok::<_, crate::account_checkpoint::AccountCheckpointError>(more)
                    });
                    // Remaining work or a failure waits for the next chunk's turn, not a poll.
                    if !matches!(published_reads, Ok(false)) {
                        if let Err(error) = published_reads {
                            tracing::debug!(?error, "wake read publication deferred");
                        }
                        app.sibling_wake
                            .reads_dirty
                            .store(true, std::sync::atomic::Ordering::Release);
                        read_wait = Some(next);
                    }
                }
            }
        }
        let admitted = std::mem::take(
            &mut *app
                .sibling_wake
                .admitted
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for ((account, message), (arrived, arrived_ms, created)) in admitted {
            if account != network.account_id {
                continue;
            }
            // Cheap selector checks only; a message is decrypted at most once, when due.
            for (&device, state) in &siblings {
                if could_match(state, message) {
                    pending.insert(device, message, created, (arrived, arrived_ms));
                }
            }
        }
        if pending.deadline().is_none_or(|at| at > Instant::now()) {
            continue;
        }
        // Liveness is decided only for due candidates: one bounded session query per due
        // pass, never one await per member/message. A timeout keeps them pending. Space
        // presence is never liveness: a suspended phone stays "online" there until expiry.
        let active =
            tokio::time::timeout(Duration::from_secs(1), sessions.active_sibling_devices())
                .await
                .ok()
                .map(|devices| devices.into_iter().collect::<BTreeSet<_>>());
        let reads = &cache.snapshot.reads;
        let now = Instant::now();
        let now_ms = crate::push_registration::transport::wall_ms();
        let mut facts = BTreeMap::new();
        for (device, candidates) in pending.due(now) {
            // One wake per device at a time; its result decides what it covered.
            if let Some(&started) = in_flight
                .get(&device)
                .filter(|started| now < **started + SEND_WINDOW)
            {
                for candidate in candidates {
                    pending.postpone(device, candidate, started + SEND_WINDOW);
                }
                continue;
            }
            let Some(state) = siblings.get(&device) else {
                continue;
            };
            let session = active.as_ref().map(|active| active.contains(&device.0));
            let contact = app.last_successful_device_contact_at(
                network.account_id,
                own.0,
                own.1,
                device.0,
                device.1,
            );
            let mut wake = false;
            for candidate in candidates {
                if wake {
                    pending.postpone(device, candidate, now + SEND_WINDOW);
                    continue;
                }
                if now.saturating_duration_since(candidate.arrived) > MAX_CANDIDATE_AGE
                    || !could_match(state, candidate.message)
                {
                    continue;
                }
                match liveness(session, contact, candidate.arrived_ms, now_ms) {
                    Liveness::Live => continue,
                    Liveness::Retry(after) => {
                        pending.postpone(device, candidate, now + after);
                        continue;
                    }
                    Liveness::Asleep => {}
                }
                if read(reads, &candidate) {
                    tracing::debug!(
                        ?device,
                        "sibling wake suppressed by a synchronized read marker"
                    );
                    continue;
                }
                let local_read = crate::run_store_work(|| {
                    app.scoped_rooms()
                        .channel_read_marker(candidate.message.0, candidate.message.1)
                })
                .map_or(true, |marker| {
                    marker.is_some_and(|marker| {
                        (marker.created_at_ms(), marker.operation_id())
                            >= (candidate.created_at_ms, candidate.message.2)
                    })
                });
                if local_read {
                    continue;
                }
                let mention = *facts.entry(candidate.message).or_insert_with(|| {
                    crate::run_store_work(|| {
                        app.scoped_rooms()
                            .sibling_wake_message(&network.device, candidate.message)
                    })
                    .map(|(_, mention)| mention)
                });
                wake = mention.is_some_and(|mention| matches(state, candidate.message, mention));
            }
            if wake && sends.len() < hub_core::limits::ACTIVE_DEVICES {
                // A lost push is harmless. Do not retry a message's wake indefinitely.
                // Bounded I/O cannot block the one deadline or a new read/admission event.
                in_flight.insert(device, now);
                let network = network.clone();
                sends.spawn(async move {
                    let sent = matches!(
                        tokio::time::timeout(SEND_TIMEOUT, network.wake_sibling(device)).await,
                        Ok(Ok(()))
                    );
                    (device, now, sent)
                });
            }
        }
    }
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_releases_a_stalled_wakes_endpoint_before_returning() {
        let endpoint = hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[0x7c; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let held = endpoint.clone();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (lifetime, mut released) = tokio::sync::oneshot::channel::<()>();
        let task = SiblingWakeRuntime(tokio::spawn(async move {
            // Reverse local drop order closes this channel after the endpoint clone drops.
            let _lifetime = lifetime;
            let _held = held;
            started.send(()).unwrap();
            std::future::pending::<()>().await;
        }));
        ready.await.unwrap();
        endpoint.close().await;
        drop(endpoint);
        assert_eq!(
            released.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        );
        task.shutdown().await;
        assert_eq!(
            released.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        );
    }
}
