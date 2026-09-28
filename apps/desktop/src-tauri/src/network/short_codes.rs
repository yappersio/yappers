//! Short codes through the running account network (plan slice FF1): the
//! personal friend code, Space codes, resolving a typed code, and the
//! friend invite a Space member's card leads to. Each method starts the
//! network first when it is not running, then calls the supervisor's own
//! (`hub_app`'s `account_short_codes`), the same shape `scoped.rs` uses.

use std::sync::Arc;

use hub_app::{
    AccountNetworkSupervisorError, AccountShortCodeError, HubApp, ResolvedShortCode, SpaceShortCode,
};
use hub_core::{
    friend_invite::FriendInvite,
    ids::{AccountId, RoomId},
};
use hub_crypto::ShortCode;

use super::DesktopNetwork;

impl DesktopNetwork {
    /// The personal friend code, with a fresh friend invite published under
    /// it.
    pub async fn friend_short_code(
        &mut self,
        app: Arc<HubApp>,
        now_ms: u64,
    ) -> Result<ShortCode, DesktopShortCodeNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopShortCodeNetworkError::Unconfigured);
        }
        Ok(self
            .full_supervisor_mut()
            .ok_or(DesktopShortCodeNetworkError::Unconfigured)?
            .friend_short_code(now_ms)
            .await?)
    }

    /// A new personal friend code; the old one lapses.
    pub async fn rotate_friend_short_code(
        &mut self,
        app: Arc<HubApp>,
        now_ms: u64,
    ) -> Result<ShortCode, DesktopShortCodeNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopShortCodeNetworkError::Unconfigured);
        }
        Ok(self
            .full_supervisor_mut()
            .ok_or(DesktopShortCodeNetworkError::Unconfigured)?
            .rotate_friend_short_code(now_ms)
            .await?)
    }

    /// A Space code standing for `link_text` until `expires_at_ms`.
    pub async fn create_space_short_code(
        &mut self,
        app: Arc<HubApp>,
        link_text: &str,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<SpaceShortCode, DesktopShortCodeNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopShortCodeNetworkError::Unconfigured);
        }
        Ok(self
            .full_supervisor_mut()
            .ok_or(DesktopShortCodeNetworkError::Unconfigured)?
            .create_space_short_code(link_text, expires_at_ms, now_ms)
            .await?)
    }

    /// What the code `input` names stands for.
    pub async fn resolve_short_code(
        &mut self,
        app: Arc<HubApp>,
        input: &str,
        now_ms: u64,
    ) -> Result<ResolvedShortCode, DesktopShortCodeNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopShortCodeNetworkError::Unconfigured);
        }
        Ok(self
            .full_supervisor_mut()
            .ok_or(DesktopShortCodeNetworkError::Unconfigured)?
            .resolve_short_code(input, now_ms)
            .await?)
    }

    /// The friend invite of `account_id`, a member of `room_id`, through the
    /// friend code its member card carries.
    pub async fn member_friend_invite(
        &mut self,
        app: Arc<HubApp>,
        room_id: RoomId,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<FriendInvite, DesktopShortCodeNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopShortCodeNetworkError::Unconfigured);
        }
        Ok(self
            .full_supervisor_mut()
            .ok_or(DesktopShortCodeNetworkError::Unconfigured)?
            .member_friend_invite(room_id, account_id, now_ms)
            .await?)
    }
}

/// Plan slice FF1.
#[derive(Debug, thiserror::Error)]
pub enum DesktopShortCodeNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    ShortCode(#[from] AccountShortCodeError),
}
