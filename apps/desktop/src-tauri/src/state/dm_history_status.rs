//! Read-only MD5 status and its own watch-driven event, separate from source-log nudges.

use hub_app::DmHistoryRuntimeSnapshot;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

use super::{DesktopState, DesktopStateError, encode_id};

pub(crate) const DM_HISTORY_SYNC_CHANGED_EVENT: &str = "dm-history-sync-changed";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmHistoryPeerSyncStatus {
    pub device_id: String,
    pub device_generation: u32,
    pub cursor: String,
    pub head: String,
    pub syncing: bool,
    pub error: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmHistorySyncStatusResponse {
    pub account_id: Option<String>,
    pub session_id: u64,
    pub running: bool,
    pub peers: Vec<DmHistoryPeerSyncStatus>,
    pub route_error: Option<&'static str>,
}

impl DmHistorySyncStatusResponse {
    fn from_snapshot(
        account_id: Option<String>,
        session_id: u64,
        snapshot: Option<DmHistoryRuntimeSnapshot>,
    ) -> Self {
        let running = snapshot.is_some();
        let snapshot = snapshot.unwrap_or_default();
        Self {
            account_id,
            session_id,
            running,
            peers: snapshot
                .peers
                .into_iter()
                .map(|peer| DmHistoryPeerSyncStatus {
                    device_id: encode_id(peer.device_id.as_bytes()),
                    device_generation: peer.device_generation,
                    cursor: peer.cursor.to_string(),
                    head: peer.head.to_string(),
                    syncing: peer.syncing,
                    error: peer.error,
                })
                .collect(),
            route_error: snapshot.route_error,
        }
    }
}

fn channel_is_live(receiver: &watch::Receiver<DmHistoryRuntimeSnapshot>) -> bool {
    receiver.has_changed().is_ok()
}

fn same_binding(
    old: &Option<watch::Receiver<DmHistoryRuntimeSnapshot>>,
    new: &Option<watch::Receiver<DmHistoryRuntimeSnapshot>>,
) -> bool {
    match (old, new) {
        (Some(old), Some(new)) => old.same_channel(new),
        (None, None) => true,
        _ => false,
    }
}

impl DesktopState {
    /// Neither this query nor its status event refreshes the network or nudges history.
    pub async fn get_dm_history_sync_status(
        &self,
    ) -> Result<DmHistorySyncStatusResponse, DesktopStateError> {
        // Code review P5 #3: `network` is read on its own, never waited on under `operations`.
        let (running, snapshot) = {
            let network = self.network.lock().await;
            let live = network
                .subscribe_dm_history()
                .filter(channel_is_live)
                .is_some();
            (
                network
                    .running_identity()
                    .map(|identity| identity.account_id()),
                live.then(|| network.dm_history_snapshot()).flatten(),
            )
        };
        let _operation = self.operations.write().await;
        let account = self.event_account_id();
        let snapshot = snapshot.filter(|_| account.is_some() && running == account);
        Ok(DmHistorySyncStatusResponse::from_snapshot(
            account.map(|account| encode_id(account.as_bytes())),
            self.event_session_id(),
            snapshot,
        ))
    }
}

/// Owner and account lifecycle events bind replacement channels; snapshots use watch.
/// No network/operation lock spans the event wait.
pub(crate) fn spawn_status_forwarder(app: AppHandle) {
    crate::crash_capture::spawn_logged(async move {
        let state = crate::account_host::required(app.app_handle());
        let mut lifecycle = state.network.lock().await.subscribe_dm_history_lifecycle();
        let mut generations = state.network_generation.subscribe();
        let mut receiver = None::<watch::Receiver<DmHistoryRuntimeSnapshot>>;
        let mut last = None::<DmHistorySyncStatusResponse>;
        loop {
            {
                let state = crate::account_host::required(app.app_handle());
                // Match account/lifecycle mutation order. Emission is synchronous metadata-only.
                // `network` first and on its own (code review P5 #3).
                let (running, live) = {
                    let network = state.network.lock().await;
                    (
                        network
                            .running_identity()
                            .map(|identity| identity.account_id()),
                        network.subscribe_dm_history().filter(channel_is_live),
                    )
                };
                let _operation = state.operations.write().await;
                let account = state.event_account_id();
                let session = state.event_session_id();
                let binding = live.filter(|_| account.is_some() && running == account);
                if !same_binding(&receiver, &binding) {
                    receiver = binding;
                }
                let snapshot = receiver
                    .as_mut()
                    .map(|receiver| receiver.borrow_and_update().clone());
                let response = DmHistorySyncStatusResponse::from_snapshot(
                    account.map(|account| encode_id(account.as_bytes())),
                    session,
                    snapshot,
                );
                if last.as_ref() != Some(&response)
                    && crate::account_host::required(app.app_handle()).event_account_id() == account
                    && crate::account_host::required(app.app_handle()).event_session_id() == session
                {
                    if let Err(error) = app.emit(DM_HISTORY_SYNC_CHANGED_EVENT, &response) {
                        tracing::debug!(?error, "DM history status event was not delivered");
                    }
                    last = Some(response);
                }
            }
            match wait_for_status_change(receiver.as_mut(), &mut lifecycle, &mut generations).await
            {
                Ok(true) => receiver = None,
                Ok(false) => {}
                Err(()) => break,
            }
        }
    });
}

async fn wait_for_status_change(
    receiver: Option<&mut watch::Receiver<DmHistoryRuntimeSnapshot>>,
    lifecycle: &mut watch::Receiver<()>,
    generations: &mut tokio::sync::broadcast::Receiver<u64>,
) -> Result<bool, ()> {
    match receiver {
        Some(receiver) => tokio::select! {
            changed = receiver.changed() => Ok(changed.is_err()),
            changed = lifecycle.changed() => changed.map(|_| false).map_err(|_| ()),
            changed = generations.recv() => generation_event(changed),
        },
        None => tokio::select! {
            changed = lifecycle.changed() => changed.map(|_| false).map_err(|_| ()),
            changed = generations.recv() => generation_event(changed),
        },
    }
}

fn generation_event(
    event: Result<u64, tokio::sync::broadcast::error::RecvError>,
) -> Result<bool, ()> {
    match event {
        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Ok(false),
        Err(tokio::sync::broadcast::error::RecvError::Closed) => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn forwarder_stays_asleep_until_a_snapshot_or_lifecycle_event() {
        let (owner, mut lifecycle) = watch::channel(());
        let (generation, mut generations) = tokio::sync::broadcast::channel(4);
        let (snapshots, mut receiver) = watch::channel(DmHistoryRuntimeSnapshot::default());
        let mut waiting = Box::pin(wait_for_status_change(
            Some(&mut receiver),
            &mut lifecycle,
            &mut generations,
        ));
        tokio::select! {
            _ = &mut waiting => panic!("idle forwarder woke without an event"),
            _ = tokio::time::sleep(std::time::Duration::from_secs(3600)) => {},
        }
        snapshots.send_replace(DmHistoryRuntimeSnapshot::default());
        assert_eq!(waiting.await, Ok(false));
        owner.send_replace(());
        assert_eq!(
            wait_for_status_change(None, &mut lifecycle, &mut generations).await,
            Ok(false)
        );
        generation.send(2).unwrap();
        assert_eq!(
            wait_for_status_change(None, &mut lifecycle, &mut generations).await,
            Ok(false)
        );
        drop(snapshots);
        assert_eq!(
            wait_for_status_change(Some(&mut receiver), &mut lifecycle, &mut generations).await,
            Ok(true)
        );
        drop(owner);
        assert_eq!(
            wait_for_status_change(None, &mut lifecycle, &mut generations).await,
            Err(())
        );
    }

    #[test]
    fn status_sequences_preserve_full_u64_precision_in_json() {
        let snapshot = DmHistoryRuntimeSnapshot {
            peers: vec![hub_app::DmHistoryPeerStatus {
                device_id: hub_core::ids::DeviceId::from_bytes([17; 32]),
                device_generation: 2,
                cursor: u64::MAX - 1,
                head: u64::MAX,
                syncing: true,
                error: Some("peer_busy"),
            }],
            route_error: None,
        };
        let response = DmHistorySyncStatusResponse::from_snapshot(
            Some("account".to_owned()),
            7,
            Some(snapshot),
        );
        let json = serde_json::to_value(response).unwrap();
        assert_eq!(json["peers"][0]["cursor"], (u64::MAX - 1).to_string());
        assert_eq!(json["peers"][0]["head"], u64::MAX.to_string());
        assert_eq!(json["sessionId"], 7);
        assert_eq!(json["running"], true);
    }

    #[test]
    fn replacement_watch_rebinds_but_clones_do_not_and_closed_channels_stop() {
        let (sender, first) = watch::channel(DmHistoryRuntimeSnapshot::default());
        let clone = first.clone();
        assert!(same_binding(&Some(first.clone()), &Some(clone)));
        let (_replacement_sender, replacement) =
            watch::channel(DmHistoryRuntimeSnapshot::default());
        assert!(!same_binding(&Some(first.clone()), &Some(replacement)));
        assert!(channel_is_live(&first));
        drop(sender);
        assert!(!channel_is_live(&first));
        let stopped =
            DmHistorySyncStatusResponse::from_snapshot(Some("account".to_owned()), 8, None);
        let repeated =
            DmHistorySyncStatusResponse::from_snapshot(Some("account".to_owned()), 8, None);
        assert_eq!(stopped, repeated);
        assert!(!stopped.running);
        assert!(stopped.peers.is_empty());
        assert_eq!(stopped.route_error, None);
    }
}
