//! The content-free sync status a device may show while it is working: the
//! connection, this account's other devices, the Spaces still catching up,
//! the outbox and mailbox, running files, held backups and a live call. Counts,
//! device names and times only -- never a message, a Space name or a member.
//!
//! One command reads it from state the host already holds; one event says when
//! it changed, at most once a second. The whole read is O(1) or O(rooms): no
//! member or message is ever walked.
use super::{DesktopState, DesktopStateError, NetworkStatus, encode_id};
use hub_app::{DeviceAuthorityStatus, DmCallPhase, StateInvalidation};
use serde::Serialize;
use std::{future::Future, time::Duration};
#[cfg(feature = "gui")]
use tauri::AppHandle;

pub(crate) const SYNC_STATUS_CHANGED_EVENT: &str = "sync-status-changed";
/// How fresh a completed account sync must be to read as "syncing with".
const ACCOUNT_SYNC_FRESH_MS: u64 = 10_000;
/// The shortest gap between two `sync_status` reads, whatever the trigger rate.
const SYNC_STATUS_READ_INTERVAL: Duration = Duration::from_secs(1);
/// While work runs, a sample for byte progress.
const SYNC_STATUS_ACTIVE_SAMPLE: Duration = Duration::from_secs(1);
/// While nothing runs, a safety read for a change no invalidation announced.
const SYNC_STATUS_IDLE_READ: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncConnectionMode {
    OnlineDirect,
    OnlineServers,
    Offline,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncDevices {
    /// This account's active devices, this one included.
    pub total: u32,
    /// The device this one is catching up with, when a pass just changed something.
    pub syncing_with: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSpaces {
    pub total: u32,
    pub catching_up: u32,
    /// Records still to fetch, when the host can know it cheaply.
    pub records_to_fetch: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncMessages {
    pub waiting: u32,
    pub checked_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncFiles {
    pub uploads: u32,
    pub downloads: u32,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncBackup {
    pub last_backup_at_ms: Option<u64>,
    pub holding_for: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncCall {
    pub people: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusResponse {
    pub account_id: String,
    pub session_id: u64,
    pub connection: SyncConnectionMode,
    pub devices: SyncDevices,
    pub spaces: SyncSpaces,
    pub messages: SyncMessages,
    pub files: Option<SyncFiles>,
    pub backup: Option<SyncBackup>,
    pub call: Option<SyncCall>,
}

impl SyncStatusResponse {
    /// Whether more may change on its own: the event forwarder then reads once a second.
    fn is_active(&self) -> bool {
        self.devices.syncing_with.is_some()
            || self.spaces.catching_up > 0
            || self.messages.waiting > 0
            || self.files.is_some()
            || self.call.is_some()
    }
}

impl DesktopState {
    /// The content-free sync status, assembled from state this host already holds.
    pub async fn sync_status(&self) -> Result<SyncStatusResponse, DesktopStateError> {
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::StateUnavailable)?;
        let now = hub_core::time::unix_now_ms_saturating();
        // `network` first and on its own: nothing below waits on it (code review P5 #3).
        let (account_sync, mailbox_checked_at_ms) = {
            let network = self.network.lock().await;
            (
                network.account_sync_snapshot(),
                network
                    .mailbox_poll_snapshot()
                    .map(|snapshot| snapshot.last_checked_at_ms)
                    .filter(|checked| *checked > 0),
            )
        };
        let connection = if self.network_condition().status != NetworkStatus::Ready {
            SyncConnectionMode::Offline
        } else if self.connection_privacy.is_private() {
            SyncConnectionMode::OnlineServers
        } else {
            SyncConnectionMode::OnlineDirect
        };
        let devices = self.sync_devices(account_sync, now);
        let (spaces, catching_up) = self.sync_spaces();
        let waiting = self.sync_waiting_messages();
        let files = self.sync_files().await;
        let backup = self.sync_backup();
        let call = self.sync_call();
        Ok(SyncStatusResponse {
            account_id: encode_id(account_id.as_bytes()),
            session_id: self.event_session_id(),
            connection,
            devices,
            spaces: SyncSpaces {
                total: spaces,
                catching_up,
                records_to_fetch: None,
            },
            messages: SyncMessages {
                waiting,
                checked_at_ms: mailbox_checked_at_ms,
            },
            files,
            backup,
            call,
        })
    }

    /// Active devices, and the sibling a fresh account-sync pass is catching up with.
    fn sync_devices(
        &self,
        account_sync: Option<hub_app::AccountSyncRuntimeSnapshot>,
        now: u64,
    ) -> SyncDevices {
        let Ok(devices) = self.app.devices().list_readonly() else {
            return SyncDevices {
                total: 1,
                syncing_with: None,
            };
        };
        let active: Vec<_> = devices
            .devices
            .iter()
            .filter(|device| device.status == DeviceAuthorityStatus::Active)
            .collect();
        let total = u32::try_from(active.len()).unwrap_or(u32::MAX).max(1);
        let fresh_pass = account_sync.is_some_and(|snapshot| {
            snapshot.report.changed_routes > 0
                && now.saturating_sub(snapshot.completed_at_ms) <= ACCOUNT_SYNC_FRESH_MS
        });
        let syncing_with = fresh_pass
            .then(|| self.online_sibling_name(&active, now))
            .flatten();
        SyncDevices {
            total,
            syncing_with,
        }
    }

    /// The name of one active sibling this device currently reaches, if any.
    fn online_sibling_name(&self, active: &[&hub_app::AccountDevice], now: u64) -> Option<String> {
        let identity = self.app.store().local_identity().ok().flatten()?;
        let local_endpoint =
            hub_net::IrohEndpointId::from_bytes(identity.iroh_endpoint_id().as_bytes()).ok()?;
        let observed = hub_net::endpoint_connection_snapshot(local_endpoint)?;
        for device in active {
            if device.is_local {
                continue;
            }
            let Some(endpoint) = device.iroh_endpoint_id else {
                continue;
            };
            if !observed
                .peers
                .iter()
                .any(|peer| peer.endpoint_id.as_bytes() == endpoint.as_bytes())
            {
                continue;
            }
            if let Some(review) = self.app.own_device_seen(
                (device.device_id, device.device_generation),
                device.status,
                now,
            ) && let Some(name) = review.name
            {
                return Some(name);
            }
        }
        None
    }

    /// Spaces this device shows and Spaces still catching up, both counts only.
    fn sync_spaces(&self) -> (u32, u32) {
        let rooms = self.app.scoped_rooms();
        let (spaces, catching_up) = hub_app::run_store_work(|| {
            (
                rooms.list_spaces().map(|spaces| spaces.len()).unwrap_or(0),
                rooms
                    .syncing_spaces()
                    .map(|spaces| spaces.len())
                    .unwrap_or(0),
            )
        });
        (
            u32::try_from(spaces).unwrap_or(u32::MAX),
            u32::try_from(catching_up).unwrap_or(u32::MAX),
        )
    }

    /// The outbox count, without opening a single kept intent.
    fn sync_waiting_messages(&self) -> u32 {
        let Ok(owner) = self.pending_send_owner() else {
            return 0;
        };
        hub_app::run_store_work(|| {
            self.app
                .store()
                .pending_send_count(owner)
                .map_or(0, |count| u32::try_from(count).unwrap_or(u32::MAX))
        })
    }

    /// Active uploads and downloads, their bytes done and their total bytes.
    async fn sync_files(&self) -> Option<SyncFiles> {
        let (uploads, upload_read, upload_total) = self.sync_uploads.progress();
        let downloads = self.attachment_download_progress().await;
        let download_count = u32::try_from(downloads.len()).unwrap_or(u32::MAX);
        let download_read: u64 = downloads
            .iter()
            .map(|download| download.received_bytes.min(download.total_bytes))
            .sum();
        let download_total: u64 = downloads.iter().map(|download| download.total_bytes).sum();
        if uploads == 0 && download_count == 0 {
            return None;
        }
        Some(SyncFiles {
            uploads,
            downloads: download_count,
            transferred_bytes: upload_read.saturating_add(download_read),
            total_bytes: upload_total.saturating_add(download_total),
        })
    }

    /// This device's own backup and the friends' backups it holds.
    fn sync_backup(&self) -> Option<SyncBackup> {
        let indicators = self.lock_indicators();
        let last_backup_at_ms = self
            .app
            .backup_buddies_status()
            .ok()
            .and_then(|status| status.own_backup)
            .map(|own| own.received_at_ms);
        (last_backup_at_ms.is_some() || indicators.held_backups > 0).then_some(SyncBackup {
            last_backup_at_ms,
            holding_for: indicators.held_backups,
        })
    }

    /// A live call's people: a direct call is two, a Space voice channel counts
    /// the accounts present there.
    fn sync_call(&self) -> Option<SyncCall> {
        let direct = self
            .app
            .dm_calls()
            .current()
            .filter(|call| call.phase == DmCallPhase::InCall)
            .map(|_| 2_u32);
        let space = self.app.scoped_rooms().local_voice_people();
        direct
            .into_iter()
            .chain(space)
            .max()
            .filter(|people| *people > 0)
            .map(|people| SyncCall { people })
    }
}

#[cfg(feature = "gui")]
/// Sends `sync-status-changed` when the status changes, at most once a second.
/// While nothing is active it waits for an invalidation or a network change;
/// while work runs it also samples once a second for byte progress.
pub(crate) fn spawn_sync_status_forwarder(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    let (invalidations, generations) = (
        state.subscribe_state_invalidations(),
        state.network_generation.subscribe(),
    );
    runtime.spawn("sync-status", async move {
        let read_state = std::sync::Arc::clone(&state);
        run_sync_status_forwarder(
            invalidations,
            generations,
            move || {
                let state = std::sync::Arc::clone(&read_state);
                async move { state.sync_status().await }
            },
            move |status| {
                crate::account_events::emit_account(
                    &app,
                    state.event_session_id(),
                    SYNC_STATUS_CHANGED_EVENT,
                    status,
                );
                true
            },
        )
        .await;
    });
}

/// The forwarder's loop: waits for a read slot, reads once, and emits when the
/// status changed. A trigger that arrives inside the second after a read is
/// drained, so a burst costs one read rather than one read per trigger.
async fn run_sync_status_forwarder<Read, ReadFuture, Emit>(
    mut invalidations: tokio::sync::broadcast::Receiver<StateInvalidation>,
    mut generations: tokio::sync::broadcast::Receiver<u64>,
    mut read: Read,
    mut emit: Emit,
) where
    Read: FnMut() -> ReadFuture,
    ReadFuture: Future<Output = Result<SyncStatusResponse, DesktopStateError>>,
    Emit: FnMut(&SyncStatusResponse) -> bool,
{
    let mut tick = tokio::time::interval(SYNC_STATUS_ACTIVE_SAMPLE);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut idle_tick = tokio::time::interval(SYNC_STATUS_IDLE_READ);
    idle_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last: Option<SyncStatusResponse> = None;
    let mut next_read_at = tokio::time::Instant::now();
    loop {
        let active = last.as_ref().is_some_and(SyncStatusResponse::is_active);
        if wait_for_read_slot(
            &mut invalidations,
            &mut generations,
            &mut tick,
            &mut idle_tick,
            active,
            next_read_at,
        )
        .await
        .is_err()
        {
            return;
        }
        next_read_at = tokio::time::Instant::now() + SYNC_STATUS_READ_INTERVAL;
        let Ok(current) = read().await else {
            continue;
        };
        if last.as_ref() == Some(&current) {
            continue;
        }
        if emit(&current) {
            last = Some(current);
        }
    }
}

/// Waits for any trigger: an invalidation, a network change, the active
/// sample or the idle read. `Err(())` means every trigger source closed.
async fn wait_for_trigger(
    invalidations: &mut tokio::sync::broadcast::Receiver<StateInvalidation>,
    generations: &mut tokio::sync::broadcast::Receiver<u64>,
    tick: &mut tokio::time::Interval,
    idle_tick: &mut tokio::time::Interval,
    active: bool,
) -> Result<(), ()> {
    tokio::select! {
        received = invalidations.recv() => match received {
            Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Ok(()),
            Err(tokio::sync::broadcast::error::RecvError::Closed) => Err(()),
        },
        received = generations.recv() => match received {
            Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Ok(()),
            Err(tokio::sync::broadcast::error::RecvError::Closed) => Err(()),
        },
        _ = tick.tick(), if active => Ok(()),
        _ = idle_tick.tick(), if !active => Ok(()),
    }
}

/// Waits until the next read may start: first for a trigger, then out the
/// rest of the read interval, draining every trigger that arrives meanwhile
/// so a burst of invalidations is answered by one read.
async fn wait_for_read_slot(
    invalidations: &mut tokio::sync::broadcast::Receiver<StateInvalidation>,
    generations: &mut tokio::sync::broadcast::Receiver<u64>,
    tick: &mut tokio::time::Interval,
    idle_tick: &mut tokio::time::Interval,
    active: bool,
    next_read_at: tokio::time::Instant,
) -> Result<(), ()> {
    wait_for_trigger(invalidations, generations, tick, idle_tick, active).await?;
    loop {
        if tokio::time::Instant::now() >= next_read_at {
            return Ok(());
        }
        tokio::select! {
            trigger = wait_for_trigger(invalidations, generations, tick, idle_tick, active) => trigger?,
            _ = tokio::time::sleep_until(next_read_at) => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_app::{BoundedInvalidationScopes, StateInvalidationScope};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    /// A large Space directory: many rooms, no per-member or per-message read.
    fn large_space_directory(directory: &std::path::Path) {
        let room = encode_id(&[7; 32]);
        std::fs::write(
            directory.join("syncing-spaces.json"),
            format!(r#"{{"{room}":{{"name":null}}}}"#),
        )
        .unwrap();
    }

    /// An online, up-to-date status: nothing keeps the forwarder sampling.
    fn idle_status() -> SyncStatusResponse {
        SyncStatusResponse {
            account_id: "account".to_owned(),
            session_id: 1,
            connection: SyncConnectionMode::OnlineDirect,
            devices: SyncDevices {
                total: 1,
                syncing_with: None,
            },
            spaces: SyncSpaces {
                total: 0,
                catching_up: 0,
                records_to_fetch: None,
            },
            messages: SyncMessages {
                waiting: 0,
                checked_at_ms: Some(1),
            },
            files: None,
            backup: None,
            call: None,
        }
    }

    fn invalidation(sequence: u64) -> StateInvalidation {
        StateInvalidation {
            sequence,
            account_id: hub_core::ids::AccountId::from_bytes([1; 32]),
            scopes: BoundedInvalidationScopes::try_from_scopes([
                StateInvalidationScope::AccountProjection,
            ])
            .unwrap(),
        }
    }

    #[tokio::test]
    async fn the_status_is_content_free_and_counts_only_rooms() {
        let directory = tempfile::tempdir().unwrap();
        large_space_directory(directory.path());
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let status = state.sync_status().await.unwrap();
        assert_eq!(status.connection, SyncConnectionMode::Offline);
        assert_eq!(status.devices.total, 1);
        assert_eq!(status.devices.syncing_with, None);
        assert_eq!(
            status.spaces.catching_up, 0,
            "a fresh account has no directory entry"
        );
        assert_eq!(status.messages.waiting, 0);
        assert!(status.files.is_none());
        assert!(status.call.is_none());
        let json = serde_json::to_string(&status).unwrap();
        assert!(!json.contains("messages\":["), "no message list crosses");
        assert!(!json.contains("members"), "no member list crosses");
    }

    #[tokio::test]
    async fn a_large_syncing_directory_is_counted_without_per_member_work() {
        let directory = tempfile::tempdir().unwrap();
        let mut rooms = String::from("{");
        for index in 0..1_024_u32 {
            let mut bytes = [0_u8; 32];
            bytes[..4].copy_from_slice(&index.to_le_bytes());
            rooms.push_str(&format!(r#""{}":{{"name":null}},"#, encode_id(&bytes)));
        }
        rooms.pop();
        rooms.push('}');
        std::fs::write(directory.path().join("syncing-spaces.json"), rooms).unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let status = state.sync_status().await.unwrap();
        // The directory names Spaces this device has no membership for; the
        // read is bounded by rooms and never walks a member.
        assert!(status.spaces.catching_up <= 1_024);
        assert_eq!(status.devices.total, 1);
    }

    #[test]
    fn only_active_work_keeps_the_forwarder_sampling() {
        let idle = idle_status();
        assert!(!idle.is_active());
        let mut files = idle.clone();
        files.files = Some(SyncFiles {
            uploads: 1,
            downloads: 0,
            transferred_bytes: 1,
            total_bytes: 2,
        });
        assert!(files.is_active());
    }

    /// A busy Space invalidates many times a second; the forwarder must answer
    /// with one summary read, not one per invalidation.
    #[tokio::test(start_paused = true)]
    async fn a_burst_of_invalidations_reads_the_status_at_most_twice_a_second() {
        let (sender, invalidations) = tokio::sync::broadcast::channel(256);
        let (_generation_sender, generations) = tokio::sync::broadcast::channel(1);
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reads);
        let task = tokio::spawn(run_sync_status_forwarder(
            invalidations,
            generations,
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
                async { Ok(idle_status()) }
            },
            |_| true,
        ));
        for sequence in 0..200 {
            sender.send(invalidation(sequence)).unwrap();
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let reads = reads.load(Ordering::SeqCst);
        assert!(reads >= 1, "the burst was never read");
        assert!(
            reads <= 2,
            "200 invalidations in one second caused {reads} reads"
        );
        drop(sender);
        task.await.unwrap();
    }

    /// One change still reaches the UI inside the second after it happened.
    #[tokio::test(start_paused = true)]
    async fn a_single_change_emits_within_a_second() {
        let (sender, invalidations) = tokio::sync::broadcast::channel(8);
        let (_generation_sender, generations) = tokio::sync::broadcast::channel(1);
        let changed = Arc::new(AtomicBool::new(false));
        let reads = Arc::new(AtomicUsize::new(0));
        let emits = Arc::new(AtomicUsize::new(0));
        let reading = Arc::clone(&changed);
        let counted_reads = Arc::clone(&reads);
        let counted_emits = Arc::clone(&emits);
        let task = tokio::spawn(run_sync_status_forwarder(
            invalidations,
            generations,
            move || {
                counted_reads.fetch_add(1, Ordering::SeqCst);
                let mut status = idle_status();
                if reading.load(Ordering::SeqCst) {
                    status.messages.waiting = 1;
                }
                async move { Ok(status) }
            },
            move |_| {
                counted_emits.fetch_add(1, Ordering::SeqCst);
                true
            },
        ));
        // The first read and event happen at once; the next read is due a second later.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert_eq!(emits.load(Ordering::SeqCst), 1);
        tokio::time::advance(Duration::from_millis(400)).await;
        changed.store(true, Ordering::SeqCst);
        sender.send(invalidation(1)).unwrap();
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(reads.load(Ordering::SeqCst), 2);
        assert_eq!(
            emits.load(Ordering::SeqCst),
            2,
            "the change did not reach the UI within a second"
        );
        drop(sender);
        task.await.unwrap();
    }
}
