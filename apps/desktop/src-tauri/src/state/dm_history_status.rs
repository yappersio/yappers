//! Read-only MD5 status and its own watch-driven event, separate from source-log nudges.

use std::time::Duration;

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
        let _operation = self.operations.lock().await;
        let account = self.event_account_id();
        let network = self.network.lock().await;
        let ready = account.is_some_and(|account| {
            network
                .running_identity()
                .is_some_and(|identity| identity.account_id() == account)
        });
        let receiver = network.subscribe_dm_history().filter(channel_is_live);
        let snapshot = if ready && receiver.is_some() {
            network.dm_history_snapshot()
        } else {
            None
        };
        Ok(DmHistorySyncStatusResponse::from_snapshot(
            account.map(|account| encode_id(account.as_bytes())),
            self.event_session_id(),
            snapshot,
        ))
    }
}

/// A one-second lifecycle check binds replacement watch channels. Data changes use watch;
/// the timer does not read the archive or trigger a sync, and no lock spans `changed()`.
pub(crate) fn spawn_status_forwarder(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut lifecycle = tokio::time::interval(Duration::from_secs(1));
        lifecycle.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut receiver = None::<watch::Receiver<DmHistoryRuntimeSnapshot>>;
        let mut last = None::<DmHistorySyncStatusResponse>;
        loop {
            {
                let state = app.state::<DesktopState>();
                // Match account/lifecycle mutation order. Emission is synchronous metadata-only.
                let _operation = state.operations.lock().await;
                let account = state.event_account_id();
                let session = state.event_session_id();
                let network = state.network.lock().await;
                let ready = account.is_some_and(|account| {
                    network
                        .running_identity()
                        .is_some_and(|identity| identity.account_id() == account)
                });
                let binding = if ready {
                    network.subscribe_dm_history().filter(channel_is_live)
                } else {
                    None
                };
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
                    && app.state::<DesktopState>().event_account_id() == account
                    && app.state::<DesktopState>().event_session_id() == session
                {
                    if let Err(error) = app.emit(DM_HISTORY_SYNC_CHANGED_EVENT, &response) {
                        tracing::debug!(?error, "DM history status event was not delivered");
                    }
                    last = Some(response);
                }
            }
            let closed = match receiver.as_mut() {
                Some(receiver) => tokio::select! {
                    _ = lifecycle.tick() => false,
                    changed = receiver.changed() => changed.is_err(),
                },
                None => {
                    lifecycle.tick().await;
                    false
                }
            };
            if closed {
                receiver = None;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
