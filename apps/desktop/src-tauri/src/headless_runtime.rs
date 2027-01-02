//! The desktop's background runtime without a webview: what the bot swarm (`swarm_hooks`) and
//! the headless server (`server`) run. No synthetic hook lives here.
use crate::invalidation::{
    AppInvalidatedEvent, INVALIDATION_BATCH_WINDOW, InvalidationBatch, InvalidationScope,
    MAX_INVALIDATION_BATCH_EVENTS, run_network_refresh,
};
use crate::state::{DesktopStartupFailure, DesktopState, NetworkRefreshBinding, encode_id};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::{broadcast::error::RecvError, mpsc, watch};
use tokio::task::JoinSet;

/// Opens the desktop state over `data_dir` as the app's startup does; the
/// error is the startup failure's stable code with the open error's detail.
pub async fn open(
    data_dir: PathBuf,
    resource_dir: Option<PathBuf>,
) -> Result<Arc<DesktopState>, String> {
    let opened = tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Handle::current();
        runtime
            .block_on(DesktopState::open_runtime(
                Some(data_dir.as_path()),
                resource_dir.as_deref(),
            ))
            .map_err(|error| {
                format!(
                    "{}: {error:?}",
                    DesktopStartupFailure::from_open_error(&error).code()
                )
            })
    })
    .await
    .map_err(|error| format!("store_open_failed: the open did not finish: {error}"))??;
    Ok(Arc::new(opened))
}

/// Starts the app's background services for `state` (see the module doc)
/// and returns the invalidation events the webview would receive, as JSON in
/// the `app-state-changed` event's own shape.
#[cfg(feature = "swarm-hooks")]
pub fn start_services(state: &Arc<DesktopState>) -> mpsc::UnboundedReceiver<serde_json::Value> {
    // The swarm owns one account for the lifetime of its process.
    let mut tasks = JoinSet::new();
    let events = start_services_in(state, &mut tasks);
    tasks.detach_all();
    events
}

/// A bot has a shorter lifetime than the app. Its owner must be able to
/// stop every worker, including the refresh worker behind invalidations.
pub(super) fn start_services_in(
    state: &Arc<DesktopState>,
    tasks: &mut JoinSet<()>,
) -> mpsc::UnboundedReceiver<serde_json::Value> {
    let (sink, events) = mpsc::unbounded_channel();
    spawn_invalidations(Arc::clone(state), sink, tasks);
    tasks.spawn(keep_starting_network(Arc::clone(state)));
    tasks.spawn(open_content_storage(Arc::clone(state)));
    tasks.spawn(content_gc(Arc::clone(state)));
    spawn_backup_production(Arc::clone(state), tasks);
    tasks.spawn(Arc::clone(state).run_yapp_outgoing(|_, code| {
        tracing::warn!(code, "a Yapp update was given up");
    }));
    let state = Arc::clone(state);
    tasks.spawn(async move { state.run_last_resort_rebind(|_| {}).await });
    crate::heap_trim::start();
    events
}

/// `lib.rs`'s `spawn_network_start`: starts the account network and
/// publishes the friend invite once it runs.
#[cfg(feature = "swarm-hooks")]
pub fn spawn_network_start(state: Arc<DesktopState>) {
    tokio::spawn(keep_starting_network(state));
}

async fn keep_starting_network(state: Arc<DesktopState>) {
    state.keep_starting_network(|_| {}).await;
}

/// One awaited startup for fixture actions; background services retain the retry owner.
pub async fn network_start(state: &DesktopState) -> Option<u64> {
    let started = state.start_network().await;
    let _ = state.prepare_friend_invite_if_network_running().await;
    started
}

/// `invalidation::spawn`'s loop, with the event sent to `sink`.
fn spawn_invalidations(
    state: Arc<DesktopState>,
    sink: mpsc::UnboundedSender<serde_json::Value>,
    tasks: &mut JoinSet<()>,
) {
    let mut invalidations = state.subscribe_state_invalidations();
    let network_refresh = spawn_network_refresh(Arc::clone(&state), sink.clone(), tasks);
    tasks.spawn(async move {
        let mut last_sequence = None;
        let mut pending_full = false;
        loop {
            let first = match invalidations.recv().await {
                Ok(invalidation) => invalidation,
                Err(RecvError::Lagged(_)) => {
                    pending_full = true;
                    continue;
                }
                Err(RecvError::Closed) => return,
            };
            let mut batch = InvalidationBatch::new(pending_full);
            pending_full = false;
            batch.push(first, &mut last_sequence);
            let deadline = tokio::time::sleep(INVALIDATION_BATCH_WINDOW);
            tokio::pin!(deadline);
            while batch.event_count < MAX_INVALIDATION_BATCH_EVENTS {
                tokio::select! {
                    () = &mut deadline => break,
                    received = invalidations.recv() => match received {
                        Ok(invalidation) => batch.push(invalidation, &mut last_sequence),
                        Err(RecvError::Lagged(_)) => batch.full = true,
                        Err(RecvError::Closed) => break,
                    },
                }
            }
            let Some(account_id) = state.event_account_id() else {
                continue;
            };
            let Some(prepared) = batch.prepare_for(account_id) else {
                continue;
            };
            if prepared.refresh_network
                && let Some(binding) = state.network_refresh_binding(account_id)
            {
                network_refresh.send_replace(Some(binding));
            }
            if prepared.full_cause.is_none() && prepared.scopes.is_empty() {
                continue;
            }
            let Some(revision) = state
                .apply_state_invalidation(account_id, prepared.serialize)
                .await
            else {
                continue;
            };
            emit(
                &sink,
                &AppInvalidatedEvent {
                    revision,
                    account_id: Some(encode_id(account_id.as_bytes())),
                    session_id: state.event_session_id(),
                    full: prepared.full_cause.is_some(),
                    full_cause: prepared.full_cause,
                    scopes: prepared.scopes,
                },
            );
        }
    });
}

/// `invalidation::spawn_network_refresh`, with the event sent to `sink`.
fn spawn_network_refresh(
    state: Arc<DesktopState>,
    sink: mpsc::UnboundedSender<serde_json::Value>,
    tasks: &mut JoinSet<()>,
) -> watch::Sender<Option<NetworkRefreshBinding>> {
    let (sender, receiver) = watch::channel::<Option<NetworkRefreshBinding>>(None);
    tasks.spawn(async move {
        run_network_refresh(receiver, |binding| {
            let state = Arc::clone(&state);
            let sink = sink.clone();
            async move {
                let account_id = binding.account_id();
                let Some(revision) = state
                    .refresh_network_after_invalidation_for_binding(binding)
                    .await
                else {
                    return;
                };
                if !state.network_refresh_binding_is_current(binding) {
                    return;
                }
                emit(
                    &sink,
                    &AppInvalidatedEvent {
                        revision,
                        account_id: Some(encode_id(account_id.as_bytes())),
                        session_id: binding.session_id(),
                        full: false,
                        full_cause: None,
                        scopes: vec![InvalidationScope::Account],
                    },
                );
            }
        })
        .await;
    });
    sender
}

fn emit(sink: &mpsc::UnboundedSender<serde_json::Value>, event: &AppInvalidatedEvent) {
    if let Ok(value) = serde_json::to_value(event) {
        let _ = sink.send(value);
    }
}

/// `lib.rs`'s `spawn_content_storage_start`.
async fn open_content_storage(state: Arc<DesktopState>) {
    state.keep_opening_content_storage(|_| {}).await;
}

/// `lib.rs`'s `spawn_content_gc`: maintenance every 15 minutes.
async fn content_gc(state: Arc<DesktopState>) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(15 * 60));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    crate::content_gc_loop(interval, crate::CONTENT_GC_TIMING, |run| {
        let state = Arc::clone(&state);
        async move {
            match run {
                crate::ContentGcRun::Maintenance => state.run_content_gc_maintenance().await,
                crate::ContentGcRun::Retry => state.retry_content_gc_collection().await,
            }
        }
    })
    .await;
}

/// `lib.rs`'s `spawn_backup_production`, with its quiet period and gap.
fn spawn_backup_production(state: Arc<DesktopState>, tasks: &mut JoinSet<()>) {
    const QUIET: std::time::Duration = std::time::Duration::from_secs(30);
    const MIN_GAP: std::time::Duration = std::time::Duration::from_secs(10 * 60);
    let mut invalidations = state.subscribe_state_invalidations();
    let wake = state.backup_production_wake();
    tasks.spawn(async move {
        let mut daily = tokio::time::interval(crate::state::BACKUP_PRODUCTION_INTERVAL);
        daily.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last: Option<tokio::time::Instant> = None;
        loop {
            tokio::select! {
                _ = daily.tick() => {}
                () = wake.notified() => {}
                received = invalidations.recv() => match received {
                    Ok(invalidation) if !invalidation.scopes.as_slice().iter().any(|scope| matches!(
                        scope,
                        hub_app::StateInvalidationScope::AccountProjection
                            | hub_app::StateInvalidationScope::SpaceList
                    )) => continue,
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                },
            }
            let quiet_until = tokio::time::Instant::now() + QUIET;
            let not_before = last.map_or(quiet_until, |last| (last + MIN_GAP).max(quiet_until));
            tokio::time::sleep_until(not_before).await;
            while invalidations.try_recv().is_ok() {}
            if state.produce_backup_for_buddies().await {
                last = Some(tokio::time::Instant::now());
            }
        }
    });
}
