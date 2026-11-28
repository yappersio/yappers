//! Headless access to the desktop core for the bot swarm test harness
//! (`apps/yappers-swarm`). Compiled only with the `swarm-hooks` feature,
//! which no product build turns on; nothing here changes how the app behaves.
//!
//! A bot drives [`DesktopState`] exactly as the Tauri commands do, only
//! without a window:
//!
//! - [`open`] opens the state the way `startup_recovery` does, on the
//!   blocking pool through `DesktopState::open_runtime`;
//!   [`open_relay_only`] the same on the relay-only transport.
//! - [`start_services`] starts what `start_services` in `lib.rs` starts for a
//!   running app: the invalidation loop with its network refresh actor (the
//!   same batching, through `invalidation.rs`'s own batch type), the network
//!   start, the content storage start, the content GC loop, the backup
//!   production, the rebind once the last resort comes in and the heap trim
//!   (`heap_trim.rs`). What only feeds the webview stays off: event emits (the
//!   invalidation events come back on a channel instead), the typing and DM
//!   history status forwarders, voice, DM call, relay and screen share events,
//!   the metered-network probe (its conditions stay unknown, which the
//!   default settings allow) and the deadhand timer (off unless configured).
//! - [`spawn_network_start`] is `lib.rs`'s `spawn_network_start`, which the
//!   create, import and pairing commands run once an account is ready.
//! - [`start_device_pairing`] is `commands::start_device_pairing` with its
//!   `spawn_joiner_pairing`.
//! - [`export_dm_attachment`] and [`export_scoped_attachment`] save a
//!   received file the way the export commands do after their folder picker,
//!   without the picker's reviewed context (as the tests call them).
//! - [`SyntheticVoice`] stands in for the audio devices: voice media opens
//!   on a backend that submits synthetic frames into the real capture path
//!   and drains the real playback mix (`synthetic_voice.rs`).
//! - [`install_soundboard_log`] appends every soundboard play the device
//!   sends or hears, with the call's counters, to `soundboard.jsonl`;
//!   [`soundboard_counters`] reads those counters (`soundboard_log.rs`).
//! - [`faults`] sets the fault schedule's switches (AS-2): a partition, duplicated
//!   and delayed sends, a full disk, a corrupted backup offer; all off until a
//!   bot sets them. It also drives the backup buddy calls without a webview.
//! - [`modified_client`] is hub-app's `swarm_hooks`: the client-side
//!   refusals a spammer bot skips to stand for a modified client
//!   (P-SPAM-DEFENSE-2), all off until a bot turns them on.
//! - [`table_sizes`] lists the database's tables with their entries and
//!   bytes, for the bloat scenario's disk breakdown; [`database_space`]
//!   measures the file against the pages redb holds (hub-store's
//!   `swarm_hooks`).
//! - [`cpu_paths`], [`catch_up`] and [`write_churn`] read out what this
//!   process measured, for the bloat report: hub-app's hot-path timers and
//!   the history it received and the members a presence tick walks, and
//!   what the process wrote to its database by call site, with the file's
//!   length over time; [`memory_components`] the entries of the app's big
//!   in-memory tables and the main database's page cache, [`heap_trim_stats`]
//!   the Windows heap trims the services started (as the app's do).
//! - [`attachment_stats`] is how the device answered the Space file permits
//!   it served -- no copy held apart from a full permit book -- and what its
//!   downloads waiting for a holder did.
//! - [`mirror_spaces`] and [`set_mirror_space`] are the mirror settings'
//!   `scoped_mirror_spaces` and `scoped_set_mirror_space`, bound to the
//!   device's current session as the settings switch binds them;
//!   [`is_mirrored`] reads hub-app's mirror switch, and
//!   [`spawn_mirror_revocations`] is `spawn_revocation_events` without a
//!   window, for the mirror scenario.
//! - [`strip_photo_metadata`] is what a send does to a photo first
//!   (`state/outgoing_photos.rs`), so the bloat scenario expects the bytes
//!   the app sends.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use tokio::sync::{broadcast::error::RecvError, mpsc, watch};

pub mod app_live;
pub mod coverage;
pub mod faults;
mod soundboard_log;
mod synthetic_voice;
pub use hub_app::swarm_hooks as modified_client;
pub use hub_app::{PhotoStrip, strip_photo_metadata};
pub use soundboard_log::{install_soundboard_log, soundboard_counters};
pub use synthetic_voice::{LOUD_RMS, PERIOD_FRAMES, SyntheticVoice, VOICED_FRAMES};

pub use crate::commands::CommandError;
pub use crate::state::attachment_safety::{
    ReceivedAttachmentExpectedMetadata, ReceivedAttachmentFetchPurpose,
};
pub use crate::state::{
    AppSnapshot, DesktopShutdownOutcome, DesktopState, DesktopStateError, DmAttachmentSelectionRef,
    DmExportAttachmentResponse, FriendRequestSourcesDto, GifInput, ProfileAvatarInput,
    ProfileBannerInput, PublishStickerInput, RelaySetting, ScopedAttachmentSelectionRef,
    ScopedChannelAccessChoice, ScopedChannelGranteeInput, ScopedExportAttachmentResponse,
    ScopedForumTagsDto, ScopedPermissionTargetInput, ScopedWordFilterEntryInput,
    ScopedWordFilterPresetInput, SoundRefDto, SoundboardSettings, StickerPackSourceInput,
    StickerSendInput,
};

use crate::invalidation::{
    AppInvalidatedEvent, INVALIDATION_BATCH_WINDOW, InvalidationBatch, InvalidationScope,
    MAX_INVALIDATION_BATCH_EVENTS, run_network_refresh,
};
use crate::state::{
    DesktopStartupFailure, JoinerPairingAction, JoinerPairingAttemptError, NetworkRefreshBinding,
    StartedJoinerPairing, encode_id, mirror_spaces::MirrorSpacesResponse,
};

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

/// [`open`] on the app's relay-only transport (`EndpointMode::RelayOnly`,
/// what screen share reports as privacy mode): the endpoint has no IP
/// transports, so every connection goes through a relay, and the operator
/// mailbox is named for that transport. Only the swarm's relay-only devices
/// open this way.
#[cfg(feature = "swarm-hooks")]
pub async fn open_relay_only(
    data_dir: PathBuf,
    resource_dir: Option<PathBuf>,
) -> Result<Arc<DesktopState>, String> {
    let opened = tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Handle::current();
        let mode = hub_net::EndpointMode::RelayOnly;
        let disabled = std::env::var_os(crate::network::HUB_NETWORK_DISABLED_ENV)
            .is_some_and(|value| value == "1");
        let operator = crate::state::mailbox_settings::installed_catalog(resource_dir.as_deref());
        runtime
            .block_on(DesktopState::open_runtime_with_options(
                Some(data_dir.as_path()),
                disabled,
                mode,
                operator,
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
pub fn start_services(state: &Arc<DesktopState>) -> mpsc::UnboundedReceiver<serde_json::Value> {
    let (sink, events) = mpsc::unbounded_channel();
    spawn_invalidations(Arc::clone(state), sink);
    spawn_network_start(Arc::clone(state));
    spawn_content_storage_start(Arc::clone(state));
    spawn_content_gc(Arc::clone(state));
    spawn_backup_production(Arc::clone(state));
    spawn_last_resort_rebind(Arc::clone(state));
    crate::heap_trim::start();
    events
}

/// `relay_commands::spawn_last_resort_rebind`, without its events.
fn spawn_last_resort_rebind(state: Arc<DesktopState>) {
    tokio::spawn(async move { state.run_last_resort_rebind(|_| {}).await });
}

/// `lib.rs`'s `spawn_network_start`: starts the account network and
/// publishes the friend invite once it runs.
pub fn spawn_network_start(state: Arc<DesktopState>) {
    tokio::spawn(async move {
        state.keep_starting_network(|_| {}).await;
    });
}

/// The voice join commands' sound prefetch (`scoped_voice_join`, `scoped_join_group_call`):
/// once joined, the Space's playable clips this device holds or lacks are fetched and decoded
/// in the background, so a bot that joins a call plays and hears as the app does.
pub fn prefetch_space_sounds(state: &Arc<DesktopState>, space_id: &str) {
    state.prefetch_space_sounds(space_id);
}

/// One awaited startup for fixture actions; background services retain the retry owner.
pub async fn network_start(state: &DesktopState) -> Option<u64> {
    let started = state.start_network().await;
    let _ = state.prepare_friend_invite_if_network_running().await;
    started
}

/// `commands::start_device_pairing`: starts a joiner pairing and runs it in
/// the background; the snapshot it answers carries the pairing code while it
/// waits. A pairing that installs the account starts the network, as
/// `spawn_joiner_pairing` does.
pub async fn start_device_pairing(
    state: &Arc<DesktopState>,
) -> Result<AppSnapshot, DesktopStateError> {
    let started = state.prepare_joiner_pairing().await?;
    Ok(spawn_joiner_pairing(state, started))
}

/// #79: opens this device's `hubjoin:` code and drives the claimed approval.
pub async fn show_pairing_code(
    state: &Arc<DesktopState>,
) -> Result<AppSnapshot, DesktopStateError> {
    let (snapshot, handle, session_id) = state.begin_pairing_invitation().await?;
    let driving = Arc::clone(state);
    tokio::spawn(async move {
        let _ = driving
            .drive_pairing_invitation(handle, session_id, |_| {})
            .await;
    });
    Ok(snapshot)
}

/// #79: `commands::cancel_pairing_code`, ending a shown `hubjoin:` code.
pub fn cancel_pairing_code(
    state: &DesktopState,
    session_id: &str,
) -> Result<AppSnapshot, DesktopStateError> {
    let session_id = crate::state::parse_pairing_session_id(session_id)?;
    state.cancel_pairing_invitation(session_id)
}

/// #79: starts the join from another device's `hubjoin:` code.
pub async fn start_device_pairing_from_code(
    state: &Arc<DesktopState>,
    code: &str,
) -> Result<AppSnapshot, DesktopStateError> {
    let started = state
        .start_device_pairing_from_code(code.to_owned())
        .await?;
    Ok(spawn_joiner_pairing(state, started))
}

/// `commands::resume_device_pairing`: resumes the pairing a restart
/// interrupted (`session_id` as the snapshot's pairing names it), running it
/// as `start_device_pairing` does.
pub async fn resume_device_pairing(
    state: &Arc<DesktopState>,
    session_id: &str,
) -> Result<AppSnapshot, DesktopStateError> {
    let action = state.prepare_pairing_recovery(session_id).await?;
    Ok(finish_pairing_action(state, action))
}

/// `commands::cancel_device_pairing`: discards the pairing a restart
/// interrupted, so a fresh one may start.
pub async fn cancel_device_pairing(
    state: &Arc<DesktopState>,
    session_id: &str,
) -> Result<AppSnapshot, DesktopStateError> {
    let action = state.cancel_joiner_pairing(session_id).await?;
    Ok(finish_pairing_action(state, action))
}

/// `commands::finish_pairing_action`, without a window.
fn finish_pairing_action(state: &Arc<DesktopState>, action: JoinerPairingAction) -> AppSnapshot {
    match action {
        JoinerPairingAction::Started(started) => spawn_joiner_pairing(state, started),
        JoinerPairingAction::Snapshot {
            snapshot,
            account_ready,
        } => {
            if account_ready {
                spawn_network_start(Arc::clone(state));
            }
            snapshot
        }
    }
}

/// `commands::spawn_joiner_pairing`, without a window.
fn spawn_joiner_pairing(state: &Arc<DesktopState>, started: StartedJoinerPairing) -> AppSnapshot {
    let StartedJoinerPairing {
        attempt_id,
        attempt,
        cancel,
        task_registration,
        snapshot,
    } = started;
    let progress_state = Arc::clone(state);
    let pairing_task = tokio::spawn(async move {
        attempt
            .complete(cancel, move |progress| {
                let _ = progress_state.update_joiner_pairing_progress(attempt_id, progress);
            })
            .await
    });
    let task_state = Arc::clone(state);
    let (done, done_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let result = match pairing_task.await {
            Ok(result) => result,
            Err(_) => Err(JoinerPairingAttemptError::TaskFailed),
        };
        if let Some(completion) = task_state.finish_joiner_pairing(attempt_id, result).await
            && completion.account_ready
        {
            spawn_network_start(Arc::clone(&task_state));
        }
        let _ = done.send(());
    });
    if task_registration.send(done_rx).is_err() {
        task.abort();
    }
    snapshot
}

/// Saves a downloaded DM file into `destination_parent`, as
/// `dm_export_attachment` does once its folder picker answered.
pub async fn export_dm_attachment(
    state: &DesktopState,
    peer_account_id: String,
    delivery_id: String,
    content_id: String,
    destination_parent: &Path,
) -> Result<DmExportAttachmentResponse, DesktopStateError> {
    state
        .dm_export_attachment_with_context(
            peer_account_id,
            delivery_id,
            content_id,
            destination_parent.to_path_buf(),
            None,
        )
        .await
}

pub use hub_app::swarm_hooks::{
    CatchUp, JoinProbe, PathTotals, catch_up, cpu_paths, join_probe, presence_members,
    reset_join_probe,
};
pub use hub_store::swarm_hooks::{
    CacheStats, DatabaseSpace, FILE_SAMPLE_INTERVAL_MS, FileSample, PAGE_BYTES, TableSize,
    WriteChurn, WriteCounters, WriteSite, write_churn,
};

/// The entries of the app's big in-memory tables by name, and the main
/// database's page cache, for the bloat scenario's memory breakdown.
pub fn memory_components(state: &DesktopState) -> (Vec<(&'static str, u64)>, CacheStats) {
    state.swarm_memory_components()
}

/// The Windows heap trims done since the process started and the last one's duration in
/// microseconds (`heap_trim.rs`); zeros elsewhere or with `YAPPERS_HEAP_TRIM=0`.
pub fn heap_trim_stats() -> (u64, u64) {
    crate::heap_trim::stats()
}

/// Every table of the device's database with its entries and bytes, for the
/// bloat scenario's disk breakdown.
pub fn table_sizes(state: &DesktopState) -> Result<Vec<TableSize>, String> {
    state.swarm_table_sizes()
}

/// The device's database file against the pages redb holds in it, kept for
/// [`write_churn`]'s `space_samples`. It walks every table while holding the
/// writer, so a caller runs it on the blocking pool at an interval of its own.
pub fn database_space(state: &DesktopState) -> Result<DatabaseSpace, String> {
    state.swarm_database_space()
}

pub use hub_app::swarm_hooks::{
    DmTransferPath, SwarmSample, dm_transfer_path, reset_dm_transfer_path, start_swarm_trace,
    swarm_trace,
};
pub use hub_app::{ScopedAttachmentRetryStats, ScopedAttachmentServeStats};

/// How the device answered the Space file permits it served, and what its
/// downloads waiting for a holder did, since its app started.
pub fn attachment_stats(
    state: &DesktopState,
) -> (ScopedAttachmentServeStats, ScopedAttachmentRetryStats) {
    state.swarm_attachment_stats()
}

/// One attachment download running now, for the speed probe's first-byte and
/// progress samples (`DesktopState::attachment_download_progress`).
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub kind: String,
    pub id: String,
    pub received_bytes: u64,
    pub total_bytes: u64,
}

/// The attachment downloads running now and how far each got.
pub async fn attachment_download_progress(state: &DesktopState) -> Vec<DownloadProgress> {
    state
        .attachment_download_progress()
        .await
        .into_iter()
        .map(|progress| DownloadProgress {
            kind: progress.kind.to_owned(),
            id: progress.id,
            received_bytes: progress.received_bytes,
            total_bytes: progress.total_bytes,
        })
        .collect()
}

/// Saves a downloaded Space file into `destination_parent`, as
/// `scoped_export_attachment` does once its folder picker answered.
pub async fn export_scoped_attachment(
    state: &DesktopState,
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    origin_operation_id: String,
    destination_parent: &Path,
) -> Result<ScopedExportAttachmentResponse, DesktopStateError> {
    state
        .scoped_export_attachment_with_context(
            space_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
            destination_parent.to_path_buf(),
            None,
        )
        .await
}

/// Webxdc S5: send `bundle` into a group or Space text channel as a mini app message, as
/// `webxdc_send_channel_instance` does without its bundle check (the probe's bundle is a
/// stand-in the runner never opens). Answers what that command answers: the message's ids.
pub async fn webxdc_send_channel_app(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
    bundle: Vec<u8>,
) -> Result<serde_json::Value, DesktopStateError> {
    let bundle_hash = hub_core::webxdc::app_bundle_hash(&bundle);
    state
        .scoped_send_app(
            space_id,
            channel_id,
            "probe.xdc".to_owned(),
            bundle,
            Some(("Probe".to_owned(), None, bundle_hash)),
        )
        .await
        .and_then(|sent| {
            serde_json::to_value(sent).map_err(|_| DesktopStateError::Webxdc("webxdc_unavailable"))
        })
}

/// Webxdc S5: the payloads the channel app of message `operation_id` holds on this device.
pub async fn webxdc_channel_payloads(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
    operation_id: &str,
) -> Result<Option<Vec<String>>, DesktopStateError> {
    state
        .webxdc_channel_payloads(space_id, channel_id, operation_id)
        .await
}

/// Webxdc S5: write one update into the channel app of message `operation_id`.
pub async fn webxdc_channel_update(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
    operation_id: &str,
    payload: &str,
) -> Result<(), DesktopStateError> {
    state
        .webxdc_channel_update_for_probe(space_id, channel_id, operation_id, payload)
        .await
}

/// Webxdc S6: create an open app room named `name` in `space_id`; answers its channel id.
pub async fn webxdc_create_app_room(
    state: &DesktopState,
    space_id: &str,
    name: &str,
) -> Result<String, DesktopStateError> {
    state
        .scoped_create_app_channel(
            space_id.to_owned(),
            name.to_owned(),
            crate::state::ScopedChannelAccessChoice::Open,
            None,
        )
        .await
        .map(|created| created.channel_id)
}

/// Webxdc S6: set the app room's app to `bundle`, as `webxdc_set_channel_app` does without
/// its bundle check (the probe's bundle is a stand-in the runner never opens).
pub async fn webxdc_set_room_app(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
    bundle: Vec<u8>,
    reset_state: bool,
) -> Result<String, DesktopStateError> {
    state
        .webxdc_set_channel_app(crate::state::webxdc::ChannelAppChange {
            room_id: space_id,
            channel_id,
            file_name: "probe-room.xdc".to_owned(),
            bundle,
            name: "Probe room".to_owned(),
            icon_hash: None,
            reset_state,
        })
        .await
}

/// Webxdc S6: the app room's state epoch and payloads on this device, after materializing
/// what reached the room; `None` while the room runs no app here yet.
pub async fn webxdc_room_payloads(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
) -> Result<Option<(u32, Vec<String>)>, DesktopStateError> {
    state.webxdc_room_payloads(space_id, channel_id).await
}

/// Yapps compaction (rank 61): the owner compacts the app room to `state`, as the pane's
/// compaction does with the page's `exportState()`.
pub async fn webxdc_room_compact(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
    carried: &str,
) -> Result<String, DesktopStateError> {
    state
        .webxdc_compact_room_by_ids(space_id, channel_id, carried.as_bytes().to_vec())
        .await
}

/// Webxdc S6: write one update into the app room's app.
pub async fn webxdc_room_update(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
    payload: &str,
) -> Result<(), DesktopStateError> {
    state
        .webxdc_room_update_for_probe(space_id, channel_id, payload)
        .await
}

/// Webxdc S7r2: one bot's joined app room live session: the channel still delivering, and
/// every frame it delivered so far.
type ProbeSession = (tokio::sync::mpsc::Receiver<Vec<u8>>, Vec<String>);
type ProbeSessions = std::collections::BTreeMap<hub_core::ids::AccountId, ProbeSession>;

/// The app room live sessions bots joined, by account.
static ROOM_REALTIME: std::sync::Mutex<ProbeSessions> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn room_realtime() -> std::sync::MutexGuard<'static, ProbeSessions> {
    ROOM_REALTIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The app room's instance on this device, and the account it belongs to.
async fn room_instance(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
) -> Result<(hub_core::ids::AccountId, hub_core::webxdc::WebxdcInstanceId), DesktopStateError> {
    let record = state
        .webxdc_app_room(space_id, channel_id)
        .await?
        .instance
        .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
    Ok((record.account, record.instance))
}

/// Webxdc S7r2: join the app room's live session as the runner does; answers `"busy"`,
/// `"full"` or `"joined"`.
pub async fn webxdc_room_realtime_join(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
) -> Result<&'static str, DesktopStateError> {
    let (account, instance) = room_instance(state, space_id, channel_id).await?;
    match state.webxdc_realtime_join(account, instance).await {
        Ok(joined) => {
            room_realtime().insert(account, (joined.frames, Vec::new()));
            Ok("joined")
        }
        Err(crate::state::webxdc::RealtimeRefusal::Busy) => Ok("busy"),
        Err(crate::state::webxdc::RealtimeRefusal::Full) => Ok("full"),
        Err(crate::state::webxdc::RealtimeRefusal::Unavailable) => {
            Err(DesktopStateError::Webxdc("webxdc_unavailable"))
        }
    }
}

/// Webxdc S7r2: send one frame in the joined app room live session.
pub async fn webxdc_room_realtime_send(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
    payload: &str,
) -> Result<(), DesktopStateError> {
    let (account, instance) = room_instance(state, space_id, channel_id).await?;
    state.webxdc_room_realtime_send(account, instance, payload.as_bytes().to_vec())
}

/// Webxdc S7r2: every frame the joined live session received so far, as text.
pub fn webxdc_room_realtime_received(state: &DesktopState) -> Vec<String> {
    let Some(account) = state.event_account_id() else {
        return Vec::new();
    };
    let mut sessions = room_realtime();
    let Some((frames, received)) = sessions.get_mut(&account) else {
        return Vec::new();
    };
    while let Ok(frame) = frames.try_recv() {
        received.push(String::from_utf8_lossy(&frame).into_owned());
    }
    received.clone()
}

/// Webxdc S7r2: leave the app room live session; nothing of it stays.
pub async fn webxdc_room_realtime_leave(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
) -> Result<(), DesktopStateError> {
    let (account, instance) = room_instance(state, space_id, channel_id).await?;
    room_realtime().remove(&account);
    state.webxdc_realtime_leave(
        account,
        instance,
        crate::state::webxdc::RealtimeCarrier::AppRoom,
    );
    Ok(())
}

/// What `scoped_mirror_spaces` answers: the Spaces this device mirrors, with
/// what each holds.
pub async fn mirror_spaces(
    state: &DesktopState,
) -> Result<MirrorSpacesResponse, DesktopStateError> {
    state.swarm_mirror_spaces().await
}

/// Declares this bot's account automated (a bot) or a person: every member and contact then
/// sees, or stops seeing, a BOT badge by its name.
pub async fn set_automated_account(
    state: &DesktopState,
    automated: bool,
) -> Result<(), DesktopStateError> {
    state.swarm_set_automated_account(automated).await
}

/// Publishes this bot's slash commands (docs/design/bot-accounts.md), as the bot runtime does
/// through `hub_app::ProfileAuthoring::set_bot_commands`; `None` withdraws them.
pub async fn set_bot_commands(
    state: &DesktopState,
    commands: Option<hub_core::bot_commands::BotCommandList>,
) -> Result<(), DesktopStateError> {
    state.swarm_set_bot_commands(commands).await
}

/// Runs the slash command `name` of `bot_account_id` in `channel_id` of `space_id`, as the
/// composer's command form sends it.
#[allow(clippy::too_many_arguments)]
pub async fn send_bot_command(
    state: &DesktopState,
    space_id: String,
    channel_id: String,
    bot_account_id: String,
    name: String,
    options: Vec<crate::state::ScopedBotOptionInput>,
    text: String,
) -> Result<(), DesktopStateError> {
    state
        .scoped_send_bot_command(
            space_id,
            channel_id,
            None,
            bot_account_id,
            name,
            options,
            text,
        )
        .await
        .map(|_| ())
}

/// Sends a bot's message with embeds and components (docs/design/bot-accounts.md, "Embeds and
/// components"); returns the message's create operation id.
pub async fn send_bot_message(
    state: &DesktopState,
    space_id: String,
    channel_id: String,
    text: String,
    rich: hub_app::ScopedBotRich,
) -> Result<String, DesktopStateError> {
    state
        .swarm_send_bot_message(space_id, channel_id, text, rich)
        .await
}

/// Presses a bot message's button or chooses from its menu, as the timeline does, and returns
/// the bot's answer.
pub async fn press_bot_component(
    state: &DesktopState,
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    custom_id: String,
    values: Vec<String>,
) -> Result<crate::state::ScopedBotInteractionResponse, DesktopStateError> {
    state
        .scoped_press_bot_component(space_id, channel_id, create_operation_id, custom_id, values)
        .await
}

/// The scoped use cases a swarm bot declares its surface through
/// (`declare_bot_host`), reads its interactions from (`bot_interaction_events`) and answers
/// them with (`reply_bot_interaction`).
pub fn bot_use_cases(state: &DesktopState) -> hub_app::ScopedRoomUseCases {
    state.swarm_bot_use_cases()
}

/// `scoped_set_mirror_space` for `space_id`, as the settings switch sends it.
pub async fn set_mirror_space(
    state: &DesktopState,
    space_id: String,
    enabled: bool,
) -> Result<MirrorSpacesResponse, DesktopStateError> {
    state.swarm_set_mirror_space(space_id, enabled).await
}

/// Whether hub-app mirrors `space_id` now: chosen, and the account may
/// mirror it.
pub fn is_mirrored(state: &DesktopState, space_id: &str) -> Result<bool, DesktopStateError> {
    state.swarm_is_mirrored(space_id)
}

/// `mirror_spaces::spawn_revocation_events`, without a window: drops the
/// saved consent of each mirror hub-app revokes and sends its Space's id to
/// `revoked`, once, instead of the event.
pub fn spawn_mirror_revocations(state: Arc<DesktopState>, revoked: mpsc::UnboundedSender<String>) {
    let mut revocations = state.swarm_subscribe_mirror_revocations();
    tokio::spawn(async move {
        loop {
            for event in state.take_mirror_revocations().await {
                if let Some(space_id) = serde_json::to_value(&event)
                    .ok()
                    .and_then(|event| event["spaceId"].as_str().map(str::to_owned))
                {
                    let _ = revoked.send(space_id);
                }
            }
            if revocations.changed().await.is_err() {
                return;
            }
        }
    });
}

/// `invalidation::spawn`'s loop, with the event sent to `sink`.
fn spawn_invalidations(state: Arc<DesktopState>, sink: mpsc::UnboundedSender<serde_json::Value>) {
    let mut invalidations = state.subscribe_state_invalidations();
    let network_refresh = spawn_network_refresh(Arc::clone(&state), sink.clone());
    tokio::spawn(async move {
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
) -> watch::Sender<Option<NetworkRefreshBinding>> {
    let (sender, receiver) = watch::channel::<Option<NetworkRefreshBinding>>(None);
    tokio::spawn(async move {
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
fn spawn_content_storage_start(state: Arc<DesktopState>) {
    tokio::spawn(async move {
        state.keep_opening_content_storage(|_| {}).await;
    });
}

/// `lib.rs`'s `spawn_content_gc`: maintenance every 15 minutes.
fn spawn_content_gc(state: Arc<DesktopState>) {
    tokio::spawn(async move {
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
    });
}

/// `lib.rs`'s `spawn_backup_production`, with its quiet period and gap.
fn spawn_backup_production(state: Arc<DesktopState>) {
    const QUIET: std::time::Duration = std::time::Duration::from_secs(30);
    const MIN_GAP: std::time::Duration = std::time::Duration::from_secs(10 * 60);
    let mut invalidations = state.subscribe_state_invalidations();
    let wake = state.backup_production_wake();
    tokio::spawn(async move {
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

/// Coverage adapters exist only in the gated state module.
pub use crate::state::swarm_coverage::receipt_preference;

pub use crate::state::ConnectionPrivacy;
pub use crate::state::swarm_coverage::{
    backdated_record, directory_left_fixture, export_channel_records, relay_operations,
};
pub use crate::state::swarm_coverage::{
    create_closed_account, effective_space_relays, ensure_space_session, history_evidence,
    owed_rotation_due, own_operation_count, peer_devices, relationship_lane_evidence,
    space_message_time, space_object_budget, word_filter_position,
};

/// Multi-account Seeder: an inactive slot's seeder a bot hosts beside its own account, started
/// through the real inactive-runtime start ([`crate::light_runtime::InactiveRuntime`]) on the
/// shared low-priority pool, with no notices shown.
pub struct HostedSeeder(crate::light_runtime::InactiveRuntime);

/// The budget every seeder a bot hosts shares, with the device's content conditions unknown (as
/// the bots' own are).
#[must_use]
pub fn seeder_budget() -> Arc<hub_app::SeederBudget> {
    let (_, signals) = watch::channel(hub_app::ContentResourceSignals::unknown());
    Arc::new(hub_app::SeederBudget::new(signals))
}

/// Starts the seeder of the closed account in `data_dir` within `budget`, bound as the product's
/// inactive start binds (`HUB_NETWORK_LOCAL_ONLY=1` keeps it on loopback, as the bot itself).
pub async fn start_seeder(
    data_dir: PathBuf,
    budget: Arc<hub_app::SeederBudget>,
) -> Result<HostedSeeder, String> {
    struct Silent;
    impl crate::light_runtime::LightNoticeSink for Silent {
        fn title(&self, _slot: &crate::account_slots::SlotId) -> String {
            String::new()
        }
        fn content_hidden(&self) -> bool {
            true
        }
        fn show(&self, _title: &str, _body: &str) {}
        fn activity(&self, _slot: &crate::account_slots::SlotId, _count: u32) {}
    }
    let (_, signals) = watch::channel(hub_app::ContentResourceSignals::unknown());
    // The slot id only names the runtime in its logs: an FNV-1a of the directory.
    let named = data_dir
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let slot = crate::account_slots::SlotId::parse(&format!("{named:016x}"))
        .map_err(|error| error.to_string())?;
    crate::light_runtime::InactiveRuntime::start_with_sink(
        slot,
        &data_dir,
        None,
        std::env::var_os(crate::network::HUB_NETWORK_LOCAL_ONLY_ENV)
            .is_some_and(|value| value == "1")
            .then_some(hub_net::EndpointMode::LocalOnly),
        hub_core::time::unix_now_ms_saturating(),
        Arc::new(Silent),
        Some(crate::light_runtime::SeederStart { budget, signals }),
    )
    .await
    .map(HostedSeeder)
    .map_err(|error| error.to_string())
}

impl HostedSeeder {
    /// The seeder's own store, for the probe's reads (presence, own operations, files held).
    #[must_use]
    pub fn state(&self) -> &Arc<DesktopState> {
        self.0.state()
    }

    /// Stops it as the host does before a full open of its slot: offline, sessions, content,
    /// endpoint, blob store, then the store.
    pub async fn stop(self) {
        self.0.stop().await;
    }
}

pub use crate::state::swarm_coverage::{push_test_register, push_test_wake};

pub use crate::state::swarm_coverage::{
    backup_export, recovery_published, restore_file, restore_finish,
};

/// The recovery journal, or the moved-aside source the startup screen would offer.
pub fn salvage_status(state: &DesktopState) -> Result<serde_json::Value, String> {
    serde_json::to_value(state.salvage_status()).map_err(|error| error.to_string())
}

/// Scans the moved-aside source and writes the first journal.
pub fn salvage_scan(state: &DesktopState) -> Result<serde_json::Value, String> {
    let status = state
        .salvage_scan()
        .map_err(|error| error.code().to_owned())?;
    serde_json::to_value(status).map_err(|error| error.to_string())
}

/// Starts the headless import; progress is read through [`salvage_status`].
pub fn salvage_import(
    state: &Arc<DesktopState>,
    categories: Vec<String>,
    password: Option<String>,
) -> Result<serde_json::Value, String> {
    let status = state
        .start_salvage_import_headless(categories, password)
        .map_err(|error| error.code().to_owned())?;
    serde_json::to_value(status).map_err(|error| error.to_string())
}

/// Marks the job skipped for good.
pub fn salvage_skip(state: &DesktopState) -> Result<serde_json::Value, String> {
    let status = state
        .salvage_skip()
        .map_err(|error| error.code().to_owned())?;
    serde_json::to_value(status).map_err(|error| error.to_string())
}

/// Feature-gated product log capture, without installing a second global subscriber.
pub fn log_writer() -> impl std::io::Write + Send {
    crate::log_capture::swarm_writer()
}
/// Build and inspect the product ZIP, bypassing only the save picker.
/// Remote control (coverage rank 68): the hub-app grant state machine with the fake injector,
/// asking, granting, injecting a batch and revoking. Compiled only under the swarm hooks.
pub fn remote_control_probe() -> Result<serde_json::Value, String> {
    hub_app::remote_control_swarm_probe()
}

pub fn log_export_probe(message_canary: &str) -> Result<serde_json::Value, String> {
    use std::io::{Cursor, Read};
    let secret = "3f2a91bc".repeat(8);
    let words =
        "abandon ability able about above absent absorb abstract absurd abuse access accident";
    tracing::info!("coverage-export-control key={secret} recovery={words}");
    let logs = crate::log_capture::export_snapshot().map_err(|e| e.to_string())?;
    let input = serde_json::from_value(serde_json::json!({"look":"sky-dark","locale":"en"}))
        .map_err(|e| e.to_string())?;
    let mut output = Cursor::new(Vec::new());
    crate::log_archive::write_archive(&mut output, &input, &logs, None)
        .map_err(|e| e.to_string())?;
    if output.get_ref().len() > 3 * crate::log_capture::LOG_CAPTURE_MAX_BYTES + 4096 {
        return Err("log archive exceeds bound".into());
    }
    let mut zip =
        zip::ZipArchive::new(Cursor::new(output.into_inner())).map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    let mut control = false;
    let mut about = false;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?.into_owned();
        if !["about.txt", "app.log", "app.1.log", "app.2.log"].contains(&name.as_str())
            || names.contains(&name)
        {
            return Err("unexpected or duplicate archive entry".into());
        }
        let mut text = String::new();
        entry.read_to_string(&mut text).map_err(|e| e.to_string())?;
        if text.contains(message_canary) || text.contains(&secret) || text.contains(words) {
            return Err("message text or secret leaked into log ZIP".into());
        }
        control |= text.contains("coverage-export-control");
        about |= name == "about.txt"
            && text.contains("App version:")
            && text.contains("Build hash:")
            && text.contains("OS:");
        names.push(name);
    }
    if !control || !about {
        return Err("empty capture or missing typed app facts".into());
    }
    Ok(serde_json::json!({"entries":names,"redacted":true}))
}

pub use crate::state::swarm_mailbox::{
    expired_request, foreground_mailbox, mailbox_state, network_change, network_start_fault,
    sibling_wake_fixture,
};

/// A joiner's background owner has ended and requires another user action.
#[must_use]
pub fn pairing_attempt_stopped(state: &DesktopState) -> bool {
    state.pairing_attempt_stopped()
}
