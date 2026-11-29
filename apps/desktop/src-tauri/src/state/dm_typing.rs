//! Account-owned live-only event bridge. No revisions or durable invalidations.
use super::{DesktopState, DesktopStateError, encode_id, parse_account_id};
use hub_app::{DmTypingEvent, DmTypingSendOutcome};
use serde::Serialize;
use std::sync::atomic::Ordering;
#[cfg(feature = "gui")]
use tauri::AppHandle;
use tokio::sync::broadcast;
const EVENT: &str = "dm-typing-changed";
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmTypingResponse {
    account_id: String,
    session_id: String,
    network_generation: String,
    outcome: &'static str,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmTypingChangedResponse {
    account_id: Option<String>,
    session_id: String,
    network_generation: String,
    typing_generation: Option<String>,
    peer_account_id: Option<String>,
    active: bool,
    reset: bool,
}
impl DesktopState {
    pub async fn send_dm_typing(
        &self,
        peer: String,
        active: bool,
    ) -> Result<DmTypingResponse, DesktopStateError> {
        let peer = parse_account_id(&peer)?;
        // Code review P5 #3: `network` is read on its own, never waited on under `operations`
        // (a network start or refresh holds it across network I/O); the short `operations`
        // check after it refuses a read that a lock or account change made stale.
        let (sender, running) = {
            let network = self.network.lock().await;
            let sender = network
                .dm_typing_sender()
                .ok_or(DesktopStateError::FriendNetworkUnavailable)?;
            (sender, network.running_identity().map(|i| i.account_id()))
        };
        let (account, session, generation) = {
            let _operation = self.operations.write().await;
            self.require_app_unlocked()?;
            let account = self
                .event_account_id()
                .ok_or(DesktopStateError::FriendNetworkUnavailable)?;
            if running != Some(account) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            (
                account,
                self.event_session_id(),
                self.network_generation_value.load(Ordering::Acquire),
            )
        };
        // No operation/network mutex spans I/O. The opaque weak owner is
        // cancelled immediately by lock/shutdown even if this command waits.
        let outcome = sender
            .send(peer, active)
            .await
            .map_err(|_| DesktopStateError::FriendNetworkUnavailable)?;
        let _operation = self.operations.write().await;
        self.require_app_unlocked()?;
        if self.event_account_id() != Some(account)
            || self.event_session_id() != session
            || !self.network_generation_is_current(generation)
        {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        Ok(DmTypingResponse {
            account_id: encode_id(account.as_bytes()),
            session_id: session.to_string(),
            network_generation: generation.to_string(),
            outcome: match outcome {
                DmTypingSendOutcome::Written => "written",
                DmTypingSendOutcome::Coalesced => "coalesced",
                DmTypingSendOutcome::NoLiveConnection => "no_live_connection",
            },
        })
    }
}
#[cfg(feature = "gui")]
/// Whether a friend's typing change reaches the UI: a chat-locked DM's
/// "typing" never does while the Locked chats session is closed, as its row
/// is hidden; a "stopped" still does, so no stale typing outlives the lock.
pub(crate) fn typing_reaches_ui(
    state: &DesktopState,
    peer: hub_core::ids::AccountId,
    active: bool,
) -> bool {
    !active || !state.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer))
}

#[cfg(feature = "gui")]
pub(crate) fn spawn_typing_forwarder(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("dm-typing", async move {
        let mut lifecycle = state.network.lock().await.subscribe_dm_history_lifecycle();
        let mut generations = state.network_generation.subscribe();
        let mut receiver = None::<broadcast::Receiver<DmTypingEvent>>;
        let mut binding = None;
        loop {
            {
                // `network` first and on its own (code review P5 #3).
                let running = state
                    .network
                    .lock()
                    .await
                    .running_identity()
                    .map(|i| i.account_id());
                let _operation = state.operations.write().await;
                let account = state.event_account_id();
                let session = state.event_session_id();
                let generation = state.network_generation_value.load(Ordering::Acquire);
                let ready =
                    state.app_locked() != Some(true) && account.is_some_and(|a| running == Some(a));
                let epoch = if ready {
                    account.and_then(|a| state.app.dm_typing_generation(a))
                } else {
                    None
                };
                let next = (account, session, generation, epoch);
                if binding != Some(next) {
                    receiver =
                        if let (Some(a), Some(_)) = (account, epoch) {
                            state.app.subscribe_dm_typing(a).ok()
                        } else {
                            None
                        };
                    binding = Some(next);
                    let response = DmTypingChangedResponse {
                        account_id: account.map(|a| encode_id(a.as_bytes())),
                        session_id: session.to_string(),
                        network_generation: generation.to_string(),
                        typing_generation: epoch.map(|n| n.to_string()),
                        peer_account_id: None,
                        active: false,
                        reset: true,
                    };
                    crate::account_events::emit_account(&app, session, EVENT, &response);
                }
            }
            enum Change {
                Lifecycle,
                Notice(DmTypingEvent),
                Closed,
            }
            let change = match receiver.as_mut() {
                Some(receiver) => tokio::select! {
                    changed=lifecycle.changed()=>if changed.is_err(){Change::Closed}else{Change::Lifecycle},
                    changed=generations.recv()=>match changed{Err(broadcast::error::RecvError::Closed)=>Change::Closed,_=>Change::Lifecycle},
                    notice=receiver.recv()=>match notice{Ok(n)=>Change::Notice(n),Err(broadcast::error::RecvError::Lagged(_))=>Change::Lifecycle,Err(broadcast::error::RecvError::Closed)=>Change::Lifecycle},
                },
                None => tokio::select! {
                    changed=lifecycle.changed()=>if changed.is_err(){Change::Closed}else{Change::Lifecycle},
                    changed=generations.recv()=>match changed{Err(broadcast::error::RecvError::Closed)=>Change::Closed,_=>Change::Lifecycle},
                },
            };
            match change {
                Change::Closed => break,
                Change::Lifecycle => {
                    receiver = None;
                    binding = None;
                }
                Change::Notice(notice) => {
                    let _operation = state.operations.write().await;
                    let Some((account, session, generation, epoch)) = binding else {
                        continue;
                    };
                    if account != Some(notice.account_id)
                        || epoch != Some(notice.generation)
                        || state.app_locked() == Some(true)
                        || state.event_account_id() != account
                        || state.event_session_id() != session
                        || !state.network_generation_is_current(generation)
                        || !typing_reaches_ui(&state, notice.peer_account_id, notice.active)
                    {
                        continue;
                    }
                    let response = DmTypingChangedResponse {
                        account_id: account.map(|a| encode_id(a.as_bytes())),
                        session_id: session.to_string(),
                        network_generation: generation.to_string(),
                        typing_generation: epoch.map(|n| n.to_string()),
                        peer_account_id: Some(encode_id(notice.peer_account_id.as_bytes())),
                        active: notice.active,
                        reset: false,
                    };
                    crate::account_events::emit_account(&app, session, EVENT, &response);
                }
            }
        }
    });
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A chat-locked DM's typing reaches no UI while the session is closed;
    /// its "stopped" still does, and an open session lets typing through.
    #[tokio::test]
    async fn typing_in_a_chat_locked_dm_reaches_no_ui() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state
            .create_account_with_password(Some("gate-pass".to_owned()))
            .await
            .unwrap();
        let peer = hub_core::ids::AccountId::from_bytes([8; 32]);
        assert!(typing_reaches_ui(&state, peer, true));
        let key = crate::state::chat_lock::chat_key(hub_store::ChatLockTarget::dm(peer));
        state
            .chat_lock_set(
                &key,
                true,
                crate::state::ChatLockGate {
                    password: Some("gate-pass".to_owned()),
                    use_password: true,
                    reason: "typinglock".to_owned(),
                },
            )
            .await
            .unwrap();
        state.chat_lock_set_session_for_test(false);
        assert!(!typing_reaches_ui(&state, peer, true));
        assert!(typing_reaches_ui(&state, peer, false));
        state.chat_lock_set_session_for_test(true);
        assert!(typing_reaches_ui(&state, peer, true));
    }
}
