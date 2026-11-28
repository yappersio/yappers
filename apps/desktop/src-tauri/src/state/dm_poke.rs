//! Account-owned live-only poke events and sender commands. No revisions or
//! durable invalidations: a received poke shakes the open conversation, shows
//! one ephemeral line and is then gone.
use super::{DesktopState, DesktopStateError, encode_id, now_ms, parse_account_id};
use hub_app::{DmPokeEvent, DmPokeSendOutcome, DmPokeState};
use serde::Serialize;
use std::sync::atomic::Ordering;
use tauri::AppHandle;
use tokio::sync::broadcast;

const EVENT: &str = "dm-poke-received";

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PokeSettingsResponse {
    pub receive_pokes: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmPokeStateResponse {
    pub account_id: String,
    pub peer_account_id: String,
    pub self_accepts_pokes: bool,
    pub accepted: bool,
    pub peer_accepts_pokes: bool,
    pub online: bool,
    pub cooldown_ms: u64,
    pub muted: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmPokeResponse {
    pub account_id: String,
    pub session_id: String,
    pub network_generation: String,
    pub outcome: &'static str,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmPokeReceivedResponse {
    pub account_id: Option<String>,
    pub session_id: String,
    pub network_generation: String,
    pub poke_generation: Option<String>,
    pub peer_account_id: Option<String>,
    pub at_ms: u64,
}

fn state_response(
    account: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
    state: DmPokeState,
    muted: bool,
) -> DmPokeStateResponse {
    DmPokeStateResponse {
        account_id: encode_id(account.as_bytes()),
        peer_account_id: encode_id(peer.as_bytes()),
        self_accepts_pokes: state.self_accepts_pokes,
        accepted: state.accepted,
        peer_accepts_pokes: state.peer_accepts_pokes,
        online: state.online,
        cooldown_ms: state.cooldown_ms,
        muted,
    }
}

impl DesktopState {
    /// The current Poke gate for one friend: accepted, signed opt-in, live
    /// connection, local cooldown and the local mute. Reads nothing durable
    /// beyond the contact and cached card.
    pub async fn dm_poke_state(
        &self,
        peer: String,
    ) -> Result<DmPokeStateResponse, DesktopStateError> {
        let peer = parse_account_id(&peer)?;
        let (sender, running) = {
            let network = self.network.lock().await;
            let sender = network
                .dm_poke_sender()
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
        let state = sender
            .state(peer)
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
        Ok(state_response(
            account,
            peer,
            state,
            self.poke_settings.is_muted(peer),
        ))
    }

    /// Sends one ephemeral poke if every gate holds. Never queues, retries or
    /// writes: an offline peer answers `no_live_connection` and nothing leaves.
    pub async fn send_dm_poke(&self, peer: String) -> Result<DmPokeResponse, DesktopStateError> {
        let peer = parse_account_id(&peer)?;
        let (sender, running) = {
            let network = self.network.lock().await;
            let sender = network
                .dm_poke_sender()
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
        let outcome = sender
            .send(peer)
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
        Ok(DmPokeResponse {
            account_id: encode_id(account.as_bytes()),
            session_id: session.to_string(),
            network_generation: generation.to_string(),
            outcome: match outcome {
                DmPokeSendOutcome::Written => "written",
                DmPokeSendOutcome::NoLiveConnection => "no_live_connection",
                DmPokeSendOutcome::SelfOff => "self_off",
                DmPokeSendOutcome::PeerDoesNotAccept => "peer_does_not_accept",
                DmPokeSendOutcome::Cooldown { .. } => "cooldown",
            },
        })
    }

    /// This account's signed poke opt-in, as its current profile carries it.
    pub async fn poke_settings(&self) -> Result<PokeSettingsResponse, DesktopStateError> {
        let _operation = self.operations.write().await;
        self.require_app_unlocked()?;
        let account = self
            .event_account_id()
            .ok_or(DesktopStateError::StateUnavailable)?;
        Ok(PokeSettingsResponse {
            receive_pokes: self.app.stored_accepts_pokes(account),
        })
    }

    /// Republish this account's profile with `receive_pokes`; the signed card
    /// friends already fetch then carries the new opt-in.
    pub async fn set_poke_receive(
        &self,
        enabled: bool,
    ) -> Result<super::AppSnapshot, DesktopStateError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            tracing::warn!(reason = "stale_device_binding", "poke opt-in refused");
            return Err(DesktopStateError::ProfileUpdate);
        }
        let result = self.app.profile_authoring().set_accepts_pokes(
            device.signing_device(),
            enabled,
            now_ms()?,
        );
        device.lock();
        result.map_err(super::map_profile_authoring_error)?;
        let revision = self
            .revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        self.snapshot_for(account, revision)
    }

    /// Persists the local per-friend mute and applies it to the running
    /// receiver. The friend is never told.
    pub async fn set_dm_poke_muted(
        &self,
        peer: String,
        muted: bool,
    ) -> Result<DmPokeStateResponse, DesktopStateError> {
        let peer = parse_account_id(&peer)?;
        let account = {
            let _operation = self.operations.write().await;
            self.require_app_unlocked()?;
            let account = self
                .event_account_id()
                .ok_or(DesktopStateError::StateUnavailable)?;
            self.poke_settings.set(peer, muted)?;
            self.app.set_dm_poke_muted(account, peer, muted);
            account
        };
        let state = self
            .dm_poke_state(encode_id(peer.as_bytes()))
            .await
            .unwrap_or(DmPokeStateResponse {
                account_id: encode_id(account.as_bytes()),
                peer_account_id: encode_id(peer.as_bytes()),
                self_accepts_pokes: self.app.stored_accepts_pokes(account),
                accepted: false,
                peer_accepts_pokes: false,
                online: false,
                cooldown_ms: 0,
                muted,
            });
        Ok(state)
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmPokeStatsResponse {
    pub delivered: u64,
    pub dropped: u64,
    pub auto_muted: bool,
}

#[cfg(feature = "swarm-hooks")]
impl DesktopState {
    /// A bot's modified client sends one poke with no local gate.
    pub async fn poke_forced(
        &self,
        peer: String,
        at_ms: u64,
    ) -> Result<DmPokeResponse, DesktopStateError> {
        let peer = parse_account_id(&peer)?;
        let (sender, running) = {
            let network = self.network.lock().await;
            let sender = network
                .dm_poke_sender()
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
        let outcome = sender
            .send_forced(peer, at_ms)
            .await
            .map_err(|_| DesktopStateError::FriendNetworkUnavailable)?;
        Ok(DmPokeResponse {
            account_id: encode_id(account.as_bytes()),
            session_id: session.to_string(),
            network_generation: generation.to_string(),
            outcome: match outcome {
                DmPokeSendOutcome::Written => "written",
                DmPokeSendOutcome::NoLiveConnection => "no_live_connection",
                DmPokeSendOutcome::SelfOff => "self_off",
                DmPokeSendOutcome::PeerDoesNotAccept => "peer_does_not_accept",
                DmPokeSendOutcome::Cooldown { .. } => "cooldown",
            },
        })
    }

    /// A flood as a modified client: every poke is fresh and ignores the local
    /// cooldown; the receiver's buckets and auto-mute decide what lands.
    pub async fn poke_flood(&self, peer: String, count: u32) -> Result<u32, DesktopStateError> {
        let peer = parse_account_id(&peer)?;
        let (sender, running) = {
            let network = self.network.lock().await;
            let sender = network
                .dm_poke_sender()
                .ok_or(DesktopStateError::FriendNetworkUnavailable)?;
            (sender, network.running_identity().map(|i| i.account_id()))
        };
        let _operation = self.operations.write().await;
        self.require_app_unlocked()?;
        let account = self
            .event_account_id()
            .ok_or(DesktopStateError::FriendNetworkUnavailable)?;
        if running != Some(account) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        drop(_operation);
        let start = now_ms()?;
        let mut written = 0;
        for index in 0..count {
            if matches!(
                sender
                    .send_forced(peer, start.saturating_add(u64::from(index)))
                    .await,
                Ok(DmPokeSendOutcome::Written)
            ) {
                written += 1;
            }
        }
        Ok(written)
    }

    pub async fn poke_stats(&self, peer: String) -> Result<DmPokeStatsResponse, DesktopStateError> {
        let peer = parse_account_id(&peer)?;
        let _operation = self.operations.write().await;
        self.require_app_unlocked()?;
        let account = self
            .event_account_id()
            .ok_or(DesktopStateError::StateUnavailable)?;
        let stats = self.app.dm_poke_stats(account, peer);
        Ok(DmPokeStatsResponse {
            delivered: stats.delivered,
            dropped: stats.dropped,
            auto_muted: stats.auto_muted,
        })
    }
}

/// A poke for a chat-locked DM is dropped before any toast, shake or line.
pub(crate) fn poke_reaches_ui(state: &DesktopState, peer: hub_core::ids::AccountId) -> bool {
    !state.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer))
}

pub(crate) fn spawn_poke_forwarder(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("dm-poke", async move {
        let mut lifecycle = state.network.lock().await.subscribe_dm_history_lifecycle();
        let mut generations = state.network_generation.subscribe();
        let mut receiver = None::<broadcast::Receiver<DmPokeEvent>>;
        let mut binding = None;
        loop {
            {
                // `network` first and on its own, as the typing forwarder does.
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
                    account.and_then(|a| state.app.dm_poke_generation(a))
                } else {
                    None
                };
                let next = (account, session, generation, epoch);
                if binding != Some(next) {
                    receiver = if let (Some(a), Some(_)) = (account, epoch) {
                        state.app.subscribe_dm_pokes(a).ok()
                    } else {
                        None
                    };
                    binding = Some(next);
                }
            }
            enum Change {
                Lifecycle,
                Notice(DmPokeEvent),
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
                        || !poke_reaches_ui(&state, notice.peer_account_id)
                    {
                        continue;
                    }
                    let response = DmPokeReceivedResponse {
                        account_id: account.map(|a| encode_id(a.as_bytes())),
                        session_id: session.to_string(),
                        network_generation: generation.to_string(),
                        poke_generation: epoch.map(|n| n.to_string()),
                        peer_account_id: Some(encode_id(notice.peer_account_id.as_bytes())),
                        at_ms: notice.at_ms,
                    };
                    crate::account_events::emit_account(&app, session, EVENT, &response);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn receive_opt_in_is_a_signed_profile_revision_and_reopens() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state
            .update_profile("Ada".to_owned(), String::new(), String::new(), None, None)
            .await
            .unwrap();
        assert!(!state.poke_settings().await.unwrap().receive_pokes);
        let snapshot = state.set_poke_receive(true).await.unwrap();
        let encoded = serde_json::to_value(snapshot).unwrap();
        assert_eq!(encoded["account"]["profile"]["acceptsPokes"], true);
        assert!(state.poke_settings().await.unwrap().receive_pokes);
        drop(state);

        let reopened = DesktopState::open(Some(directory.path())).unwrap();
        assert!(reopened.poke_settings().await.unwrap().receive_pokes);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_poke_for_a_chat_locked_dm_reaches_no_ui() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state
            .create_account_with_password(Some("gate-pass".to_owned()))
            .await
            .unwrap();
        let peer = hub_core::ids::AccountId::from_bytes([7; 32]);
        let key = crate::state::chat_lock::chat_key(hub_store::ChatLockTarget::dm(peer));
        state
            .chat_lock_set(
                &key,
                true,
                crate::state::ChatLockGate {
                    password: Some("gate-pass".to_owned()),
                    use_password: true,
                    reason: "pokelock".to_owned(),
                },
            )
            .await
            .unwrap();
        assert!(!poke_reaches_ui(&state, peer));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn an_unfriend_prune_drops_the_persisted_mute() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let account = state
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        state.app.rebuild_account_view(account).unwrap();
        let peer = hub_core::ids::AccountId::from_bytes([9; 32]);
        state
            .set_dm_poke_muted(encode_id(peer.as_bytes()), true)
            .await
            .unwrap();
        assert!(state.poke_settings.is_muted(peer));
        state.prune_poke_mutes();
        assert!(!state.poke_settings.is_muted(peer));
        drop(state);
        assert!(
            !DesktopState::open(Some(directory.path()))
                .unwrap()
                .poke_settings
                .is_muted(peer)
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_local_poke_mute_is_persisted_and_restored() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let account = state
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        let peer = hub_core::ids::AccountId::from_bytes([7; 32]);
        let response = state
            .set_dm_poke_muted(encode_id(peer.as_bytes()), true)
            .await
            .unwrap();
        assert!(response.muted);
        assert!(state.poke_settings.is_muted(peer));
        assert!(state.app.dm_poke_muted_peers(account).contains(&peer));
        drop(state);

        let reopened = DesktopState::open(Some(directory.path())).unwrap();
        assert!(reopened.poke_settings.is_muted(peer));
    }
}
