//! #182: DM-history share commands: state, ask, approve, decline, stop and cancel.

use hub_app::dm_history_share as share;
use hub_core::ids::AccountId;
use serde::Serialize;

use super::{DesktopState, DesktopStateError};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmHistoryShareOutgoing {
    pub request_id: String,
    pub days: u32,
    pub state: &'static str,
    pub asked_at_ms: u64,
    pub expires_at_ms: u64,
    pub imported: u32,
    pub estimate: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmHistoryShareIncoming {
    pub peer_account_id: String,
    pub request_id: String,
    pub days: u32,
    pub state: &'static str,
    pub received_at_ms: u64,
    pub expires_at_ms: u64,
    pub device_added_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmHistoryShareStateResponse {
    pub outgoing: Option<DmHistoryShareOutgoing>,
    pub incoming: Option<DmHistoryShareIncoming>,
}

impl DesktopState {
    fn share_account(&self) -> Result<AccountId, DesktopStateError> {
        self.event_account_id()
            .ok_or(DesktopStateError::FriendNetworkUnavailable)
    }

    /// The requester's and the friend's rows for one contact, as the profile drawer shows them.
    pub async fn dm_history_share_state(
        &self,
        peer_account_id: String,
    ) -> Result<DmHistoryShareStateResponse, DesktopStateError> {
        let peer = super::parse_account_id(&peer_account_id)?;
        let _operation = self.operations.read().await;
        let account = self.share_account()?;
        let now = super::now_ms();
        let outgoing = self
            .app
            .store()
            .dm_history_share_outgoing(account, peer)
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .map(|row| outgoing_dto(&row, now));
        let row = self
            .app
            .store()
            .dm_history_share_incoming(account, peer)
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let mut incoming = None;
        if let Some(row) = row {
            let shown = match row.state {
                hub_store::IncomingShareState::Declined => Ok(false),
                // Only a request Send can still answer, as the bell shows it.
                hub_store::IncomingShareState::Pending => {
                    share::prompt_stands(&self.app, &row, now)
                }
                _ => share::contact_is_friend(&self.app, account, peer),
            };
            if shown.map_err(|_| DesktopStateError::StateUnavailable)? {
                incoming = Some(incoming_dto(&self.app, &row)?);
            }
        }
        Ok(DmHistoryShareStateResponse { outgoing, incoming })
    }

    /// The friend requests whose prompt still stands, for the bell.
    pub async fn dm_history_share_pending(
        &self,
    ) -> Result<Vec<DmHistoryShareIncoming>, DesktopStateError> {
        let _operation = self.operations.read().await;
        let account = self.share_account()?;
        let now = super::now_ms();
        let rows = self
            .app
            .store()
            .dm_history_share_pending(account)
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let blocked = self.chat_lock_blocked_targets();
        let mut pending = Vec::new();
        for row in rows {
            // #173: a locked chat's request stays out of the bell while the session is
            // closed, exactly as its page and summary do.
            if blocked.contains(&hub_store::ChatLockTarget::dm(row.peer_account_id)) {
                continue;
            }
            if !share::prompt_stands(&self.app, &row, now)
                .map_err(|_| DesktopStateError::StateUnavailable)?
            {
                continue;
            }
            pending.push(incoming_dto(&self.app, &row)?);
        }
        Ok(pending)
    }

    pub async fn dm_history_share_ask(
        &self,
        peer_account_id: String,
        days: u32,
    ) -> Result<DmHistoryShareOutgoing, DesktopStateError> {
        let peer = super::parse_account_id(&peer_account_id)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let result = {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let account = device.identity().account_id();
            let now = super::now_ms();
            let mut entropy = hub_crypto::OsEntropy;
            let row = share::ask(
                &self.app,
                device.signing_device(),
                account,
                peer,
                days,
                now,
                &mut entropy,
            );
            device.lock();
            row
        };
        let now = super::now_ms();
        result
            .map(|row| outgoing_dto(&row, now))
            .map_err(share_state_error)
    }

    pub async fn dm_history_share_approve(
        &self,
        peer_account_id: String,
        request_id: String,
    ) -> Result<DmHistoryShareIncoming, DesktopStateError> {
        let peer = super::parse_account_id(&peer_account_id)?;
        let request = super::parse_request_id(&request_id)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let result = {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let identity = device.identity();
            let now = super::now_ms();
            let mut entropy = hub_crypto::OsEntropy;
            let row = share::approve(
                &self.app,
                device.signing_device(),
                identity.account_id(),
                identity.iroh_endpoint_id(),
                peer,
                *request.as_bytes(),
                now,
                &mut entropy,
            );
            device.lock();
            row
        };
        let row = result.map_err(share_state_error)?;
        incoming_dto(&self.app, &row)
    }

    pub async fn dm_history_share_decline(
        &self,
        peer_account_id: String,
        request_id: String,
    ) -> Result<(), DesktopStateError> {
        let peer = super::parse_account_id(&peer_account_id)?;
        let request = super::parse_request_id(&request_id)?;
        let _operation = self.operations.write().await;
        let account = self.share_account()?;
        let now = super::now_ms();
        share::decline(&self.app, account, peer, *request.as_bytes(), now)
            .map_err(share_state_error)
    }

    pub async fn dm_history_share_stop(
        &self,
        peer_account_id: String,
    ) -> Result<DmHistoryShareIncoming, DesktopStateError> {
        let peer = super::parse_account_id(&peer_account_id)?;
        let _operation = self.operations.write().await;
        let account = self.share_account()?;
        let now = super::now_ms();
        let row = share::stop(&self.app, account, peer, now).map_err(share_state_error)?;
        incoming_dto(&self.app, &row)
    }

    pub async fn dm_history_share_cancel(
        &self,
        peer_account_id: String,
    ) -> Result<(), DesktopStateError> {
        let peer = super::parse_account_id(&peer_account_id)?;
        let _operation = self.operations.write().await;
        let account = self.share_account()?;
        share::cancel(&self.app, account, peer).map_err(share_state_error)
    }
}

fn outgoing_dto(row: &hub_store::OutgoingShare, now_ms: u64) -> DmHistoryShareOutgoing {
    DmHistoryShareOutgoing {
        request_id: data_encoding::HEXLOWER.encode(&row.request_id),
        days: row.days,
        state: match share::outgoing_state_at(row, now_ms) {
            hub_store::OutgoingShareState::Asked => "asked",
            hub_store::OutgoingShareState::Getting => "getting",
            hub_store::OutgoingShareState::Done => "done",
            hub_store::OutgoingShareState::Ended => "ended",
            hub_store::OutgoingShareState::Expired => "expired",
        },
        asked_at_ms: row.asked_at_ms,
        expires_at_ms: row.asked_at_ms.saturating_add(share::ASK_LIFETIME_MS),
        imported: row.imported,
        estimate: row.estimate,
    }
}

fn incoming_dto(
    app: &hub_app::HubApp,
    row: &hub_store::IncomingShare,
) -> Result<DmHistoryShareIncoming, DesktopStateError> {
    let first_seen = app
        .store()
        .dm_history_share_first_seen(
            row.account_id,
            row.peer_account_id,
            row.requester_device_id,
            row.requester_device_generation,
        )
        .map_err(|_| DesktopStateError::StateUnavailable)?;
    let device_added_at_ms = first_seen
        .filter(|seen| !seen.baseline && seen.first_seen_ms != 0)
        .map(|seen| seen.first_seen_ms);
    Ok(DmHistoryShareIncoming {
        peer_account_id: data_encoding::HEXLOWER.encode(row.peer_account_id.as_bytes()),
        request_id: data_encoding::HEXLOWER.encode(&row.request_id),
        days: row.days,
        state: match row.state {
            hub_store::IncomingShareState::Pending => "pending",
            hub_store::IncomingShareState::Approved => "approved",
            hub_store::IncomingShareState::Declined => "declined",
            hub_store::IncomingShareState::Serving => "sending",
            hub_store::IncomingShareState::Served => "sent",
            hub_store::IncomingShareState::Stopped => "stopped",
        },
        received_at_ms: row.received_at_ms,
        expires_at_ms: row
            .grant_expires_at_ms
            .unwrap_or_else(|| row.received_at_ms.saturating_add(share::PROMPT_LIFETIME_MS)),
        device_added_at_ms,
    })
}

fn share_state_error(error: share::DmHistoryShareError) -> DesktopStateError {
    let code = match error {
        share::DmHistoryShareError::NotFriend => "history_share_not_friend",
        share::DmHistoryShareError::Pending => "history_share_pending",
        share::DmHistoryShareError::Gone => "history_share_gone",
        _ => "state_unavailable",
    };
    DesktopStateError::DmHistoryShare(code)
}

#[cfg(all(test, windows))]
mod tests {
    use std::time::Duration;

    use crate::state::friend_control_tests::FriendPair;

    /// #173: a locked peer's history request stays out of the bell while the Locked chats
    /// session is closed, and shows again once it is open.
    #[tokio::test]
    async fn a_locked_peer_is_left_out_of_the_pending_share_list() {
        let pair = FriendPair::open().await;
        tokio::time::timeout(Duration::from_secs(120), async {
            let requested = pair
                .state_a
                .request_friend(pair.friend_invite_b.clone(), "Account A".to_owned())
                .await
                .unwrap();
            assert_eq!(
                crate::state::mailbox_test_support::wait_pending_request(&pair.state_b).await,
                requested.request_id
            );
            pair.state_b
                .accept_contact(requested.request_id.clone())
                .await
                .unwrap();
            crate::state::mailbox_test_support::wait_accepted(&pair.state_a).await;

            let account = pair
                .state_a
                .app
                .store()
                .local_identity()
                .unwrap()
                .unwrap()
                .account_id();
            // The request comes from B's own device: only one Send can answer is shown.
            let requester = pair
                .state_b
                .app
                .store()
                .local_identity()
                .unwrap()
                .unwrap();
            let peer = requester.account_id();
            pair.state_a
                .app
                .store()
                .put_dm_history_share_incoming(&hub_store::IncomingShare {
                    account_id: account,
                    peer_account_id: peer,
                    request_id: [9; 16],
                    days: 30,
                    requester_device_id: requester.device_id(),
                    requester_device_generation: requester.device_generation(),
                    received_at_ms: hub_core::time::unix_now_ms().unwrap(),
                    state: hub_store::IncomingShareState::Pending,
                    decided_at_ms: None,
                    grant_expires_at_ms: None,
                })
                .unwrap();
            assert_eq!(
                pair.state_a.dm_history_share_pending().await.unwrap().len(),
                1
            );

            let key = format!("dm:{}", crate::state::encode_id(peer.as_bytes()));
            // Locking from a closed session needs the app password or a platform prompt; open
            // the session for this test so the lock itself is not the thing under test.
            pair.state_a.chat_lock_set_session_for_test(true);
            pair.state_a
                .chat_lock_set(
                    &key,
                    true,
                    crate::state::ChatLockGate {
                        password: None,
                        use_password: true,
                        reason: String::new(),
                    },
                )
                .await
                .unwrap();
            assert_eq!(
                pair.state_a.dm_history_share_pending().await.unwrap().len(),
                1
            );

            pair.state_a.chat_lock_set_session_for_test(false);
            assert!(
                pair.state_a
                    .dm_history_share_pending()
                    .await
                    .unwrap()
                    .is_empty()
            );
            pair.state_a.chat_lock_set_session_for_test(true);
            assert_eq!(
                pair.state_a.dm_history_share_pending().await.unwrap().len(),
                1
            );
        })
        .await
        .unwrap();
        pair.shutdown().await;
    }
}
