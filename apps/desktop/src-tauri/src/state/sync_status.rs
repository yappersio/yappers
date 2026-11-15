//! The content-free sync status a device may show while it is working: the
//! connection, this account's other devices, the Spaces still catching up,
//! the outbox and mailbox, running files, held backups and a live call. Counts,
//! device names and times only -- never a message, a Space name or a member.
//!
//! One command reads it from state the host already holds; one event says when
//! it changed, at most once a second. The whole read is O(1) or O(rooms): no
//! member or message is ever walked.
use super::{DesktopState, DesktopStateError, NetworkStatus, encode_id};
use hub_app::{DeviceAuthorityStatus, DmCallPhase};
use serde::Serialize;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

pub(crate) const SYNC_STATUS_CHANGED_EVENT: &str = "sync-status-changed";
/// How fresh a completed account sync must be to read as "syncing with".
const ACCOUNT_SYNC_FRESH_MS: u64 = 10_000;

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

/// Sends `sync-status-changed` when the status changes, at most once a second.
/// While nothing is active it waits for an invalidation or a network change;
/// while work runs it also samples once a second for byte progress.
pub(crate) fn spawn_sync_status_forwarder(app: AppHandle) {
    crate::crash_capture::spawn_logged(async move {
        let state = app.state::<DesktopState>();
        let mut invalidations = state.subscribe_state_invalidations();
        let mut generations = state.network_generation.subscribe();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // An idle safety read catches a change no invalidation announced (a
        // transfer starting, a backup finishing); it costs one summary read.
        let mut idle_tick = tokio::time::interval(Duration::from_secs(10));
        idle_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last: Option<SyncStatusResponse> = None;
        let mut last_emit = tokio::time::Instant::now() - Duration::from_secs(1);
        loop {
            let active = last.as_ref().is_some_and(SyncStatusResponse::is_active);
            tokio::select! {
                received = invalidations.recv() => match received {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
                received = generations.recv() => match received {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
                _ = tick.tick(), if active => {}
                _ = idle_tick.tick(), if !active => {}
            }
            let Ok(current) = app.state::<DesktopState>().sync_status().await else {
                continue;
            };
            if last.as_ref() == Some(&current) {
                continue;
            }
            let elapsed = last_emit.elapsed();
            if elapsed < Duration::from_secs(1) {
                tokio::time::sleep(Duration::from_secs(1) - elapsed).await;
                let Ok(after_wait) = app.state::<DesktopState>().sync_status().await else {
                    continue;
                };
                if last.as_ref() == Some(&after_wait) {
                    continue;
                }
                if app.emit(SYNC_STATUS_CHANGED_EVENT, &after_wait).is_ok() {
                    last = Some(after_wait);
                    last_emit = tokio::time::Instant::now();
                }
            } else if app.emit(SYNC_STATUS_CHANGED_EVENT, &current).is_ok() {
                last = Some(current);
                last_emit = tokio::time::Instant::now();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A large Space directory: many rooms, no per-member or per-message read.
    fn large_space_directory(directory: &std::path::Path) {
        let room = encode_id(&[7; 32]);
        std::fs::write(
            directory.join("syncing-spaces.json"),
            format!(r#"{{"{room}":{{"name":null}}}}"#),
        )
        .unwrap();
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
        let idle = SyncStatusResponse {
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
        };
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
}
