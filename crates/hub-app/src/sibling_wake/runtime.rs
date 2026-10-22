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
    pub(crate) fn spawn(network: PushNetwork, sessions: ScopedRoomSessionClient) -> Self {
        Self(tokio::spawn(run(network, sessions)))
    }
}
#[derive(Default)]
struct Snapshot {
    interests: BTreeMap<Device, SiblingWakeState>,
    reads: ReadPositions,
}
fn states(network: &PushNetwork) -> Snapshot {
    let Ok(authority) = network.app.current_manifest_authority(network.account_id) else {
        return Snapshot::default();
    };
    let Ok(prepared) = crate::account_view_publication::prepare_account_view_for_reading(
        network.app.store(),
        network.account_id,
        Some(&authority),
    ) else {
        return Snapshot::default();
    };
    let mut latest = BTreeMap::<Device, (u64, SiblingWakeState)>::new();
    for op in &prepared.base.domain().decoded {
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
    }
}
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// A send's own timeout plus the margin its result needs to come back.
const SEND_WINDOW: Duration = Duration::from_secs(6);
async fn run(network: PushNetwork, sessions: ScopedRoomSessionClient) {
    let app = Arc::clone(&network.app);
    let mut pending = Pending::default();
    let mut sends = tokio::task::JoinSet::new();
    let mut in_flight = BTreeMap::<Device, Instant>::new();
    if let Some(own) = states(&network)
        .interests
        .get(&(network.device.device_id(), network.device.generation()))
    {
        app.sibling_wake
            .local
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| (network.account_id, own.clone()));
    }
    // Replay unsynced durable markers after a restart; this hint contains no private IDs.
    app.sibling_wake
        .reads_dirty
        .store(true, std::sync::atomic::Ordering::Release);
    app.sibling_wake.changed.notify_one();
    loop {
        let deadline = pending.deadline();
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
        if let Some(local) = app.sibling_wake.local(network.account_id) {
            if let Err(error) = crate::run_store_work(|| {
                app.account_checkpoints().publish_sibling_wake_state(
                    &network.device,
                    &local,
                    crate::push_registration::transport::wall_ms(),
                )
            }) {
                tracing::debug!(
                    ?error,
                    "sibling wake state publication deferred until next event"
                );
            }
        }
        if app
            .sibling_wake
            .reads_dirty
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            match crate::run_store_work(|| {
                app.account_checkpoints().publish_sibling_wake_reads(
                    &network.device,
                    crate::push_registration::transport::wall_ms(),
                )
            }) {
                Ok(true) => app.sibling_wake.read_changed(), // Known remaining work, not a poll.
                Ok(false) => {}
                Err(error) => {
                    app.sibling_wake
                        .reads_dirty
                        .store(true, std::sync::atomic::Ordering::Release);
                    tracing::debug!(?error, "wake read publication deferred until another event");
                }
            }
        }
        let snapshot = crate::run_store_work(|| states(&network));
        let declared = snapshot.interests;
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
            let facts = crate::run_store_work(|| {
                app.scoped_rooms()
                    .sibling_wake_message(&network.device, message)
            });
            // A create may precede its detached key/ciphertext. Keep only its bounded hint;
            // the due check requires a decrypted, policy-admitted message before any wake.
            let mention = facts.map_or(true, |(_, mention)| mention);
            for (&device, state) in &declared {
                if device.0 == network.device.device_id() || !matches(state, message, mention) {
                    continue;
                }
                pending.insert(device, message, created, (arrived, arrived_ms));
            }
        }
        if pending.deadline().is_none_or(|at| at > Instant::now()) {
            continue;
        }
        // Liveness is decided only for due candidates: one bounded session query per due
        // pass, never one await per member/message. A timeout keeps them pending.
        let mut active =
            tokio::time::timeout(Duration::from_secs(1), sessions.active_sibling_devices())
                .await
                .ok()
                .map(|devices| devices.into_iter().collect::<BTreeSet<_>>());
        if let Some(active) = &mut active {
            active.extend(app.scoped_rooms().sibling_wake_active_presence(
                network.account_id,
                crate::push_registration::transport::wall_ms(),
            ));
        }
        let now = Instant::now();
        let now_ms = crate::push_registration::transport::wall_ms();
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
            let session = active.as_ref().map(|active| active.contains(&device.0));
            let contact = app.last_successful_device_contact_at(
                network.account_id,
                network.device.device_id(),
                network.device.generation(),
                device.0,
                device.1,
            );
            let mut wake = false;
            for candidate in candidates {
                if wake {
                    pending.postpone(device, candidate, now + SEND_WINDOW);
                    continue;
                }
                if now.saturating_duration_since(candidate.arrived) > MAX_CANDIDATE_AGE {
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
                if read(&snapshot.reads, &candidate) {
                    continue;
                }
                let facts = crate::run_store_work(|| {
                    app.scoped_rooms()
                        .sibling_wake_message(&network.device, candidate.message)
                });
                wake = facts.is_some_and(|(_, mention)| {
                    declared
                        .get(&device)
                        .is_some_and(|state| matches(state, candidate.message, mention))
                });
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
