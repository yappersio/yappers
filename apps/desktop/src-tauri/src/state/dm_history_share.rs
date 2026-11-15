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

    fn share_now_ms() -> Result<u64, DesktopStateError> {
        hub_core::time::unix_now_ms().map_err(|_| DesktopStateError::ClockUnavailable)
    }

    /// The requester's and the friend's rows for one contact, as the profile drawer shows them.
    pub async fn dm_history_share_state(
        &self,
        peer_account_id: String,
    ) -> Result<DmHistoryShareStateResponse, DesktopStateError> {
        let peer = super::parse_account_id(&peer_account_id)?;
        let _operation = self.operations.read().await;
        let account = self.share_account()?;
        let now = Self::share_now_ms()?;
        let outgoing = self
            .app
            .store()
            .dm_history_share_outgoing(account, peer)
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .map(|row| outgoing_dto(&row, now));
        let is_friend = share::contact_is_friend(&self.app, account, peer)
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let incoming = self
            .app
            .store()
            .dm_history_share_incoming(account, peer)
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .filter(|row| is_friend && row.state != hub_store::IncomingShareState::Declined)
            .map(|row| incoming_dto(&self.app, &row))
            .transpose()?;
        Ok(DmHistoryShareStateResponse { outgoing, incoming })
    }

    /// The friend requests whose prompt still stands, for the bell.
    pub async fn dm_history_share_pending(
        &self,
    ) -> Result<Vec<DmHistoryShareIncoming>, DesktopStateError> {
        let _operation = self.operations.read().await;
        let account = self.share_account()?;
        let now = Self::share_now_ms()?;
        let rows = self
            .app
            .store()
            .dm_history_share_pending(account)
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let mut pending = Vec::new();
        for row in rows {
            if !share::prompt_is_live(&row, now) {
                continue;
            }
            if !share::contact_is_friend(&self.app, account, row.peer_account_id)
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
            let now = Self::share_now_ms()?;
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
        let now = Self::share_now_ms()?;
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
            let now = Self::share_now_ms()?;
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
        let now = Self::share_now_ms()?;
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
        let now = Self::share_now_ms()?;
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
