//! Scoped-room network-backed desktop commands (ADR 0055 plan slice S7b1b):
//! a scoped Space's approval join link, this device's own dialable address
//! for an invite link it shares (ADR 0055 plan slice S17b), and the scoped
//! session handle that redeems invite links (S7b1a) and join links. Each
//! method starts the network first when it is not running (`ensure_running`)
//! and then reaches the private `full_supervisor`, as this file is a child
//! module of `network`. Redeeming dials a peer, so the session handle is
//! handed back and the caller redeems after releasing this network
//! (R-DESK-2), as `join_preview.rs` hands back a previewer. A Space's avatar
//! downloads through `scoped_attachment.rs`'s fetcher; only its error lives
//! here.

use std::sync::Arc;

use hub_app::{
    AccountNetworkSupervisorError, AccountScopedSessions, HubApp, ScopedEndpointHint,
    ScopedEndpointHintError, ScopedJoinLink, ScopedJoinLinkCreateError,
    ScopedJoinLinkRedemptionError, ScopedLinkDisplayHint, ScopedSpaceAvatarFetchError,
};
use hub_core::ids::RoomId;

use super::DesktopNetwork;

impl DesktopNetwork {
    /// This device's own dialable address -- its running endpoint's id,
    /// direct addresses and relay URLs -- for a scoped invite link to
    /// `room_id` it is about to share (ADR 0055 plan slice S17b): the invite
    /// ticket `ScopedRoomUseCases::invite` authors carries none, since that
    /// use case reads no network runtime. With it, the Space's name signed
    /// by that endpoint's key (test round 1, T8), `None` when this device
    /// holds no name. Starts the network first if it is not already
    /// running, like every other method here; a network that cannot start,
    /// or an endpoint that reports no address at all, is a typed refusal the
    /// caller maps before anything is signed.
    pub async fn scoped_invite_link_hints(
        &mut self,
        app: Arc<HubApp>,
        room_id: RoomId,
    ) -> Result<
        (ScopedEndpointHint, Option<ScopedLinkDisplayHint>),
        DesktopScopedEndpointHintNetworkError,
    > {
        if !self.ensure_running(app).await? {
            return Err(DesktopScopedEndpointHintNetworkError::Unconfigured);
        }
        let supervisor = self
            .full_supervisor()
            .ok_or(DesktopScopedEndpointHintNetworkError::Unconfigured)?;
        let endpoint_hint = supervisor.scoped_endpoint_hint()??;
        let display_hint = supervisor.scoped_link_display_hint(room_id)?;
        Ok((endpoint_hint, display_hint))
    }

    /// Creates a scoped-room approval join link naming this device's own
    /// running endpoint as its dial hint (ADR 0055 plan slice S25b1/S7b1b)
    /// -- its full dialable address since ADR 0055 plan slice S17b. The
    /// supervisor's own
    /// [`hub_app::AccountNetworkSupervisor::create_scoped_join_link`] is
    /// itself synchronous -- it needs no network round trip, only this
    /// account's already-running endpoint's address and a local
    /// policy/permission check, see that use case's own doc -- but starting
    /// the network first if it is not already running is still this
    /// method's own job, so it stays `async` like every other method here.
    pub async fn create_scoped_join_link(
        &mut self,
        app: Arc<HubApp>,
        room_id: RoomId,
    ) -> Result<ScopedJoinLink, DesktopScopedJoinLinkCreateNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopScopedJoinLinkCreateNetworkError::Unconfigured);
        }
        self.full_supervisor()
            .ok_or(DesktopScopedJoinLinkCreateNetworkError::Unconfigured)?
            .create_scoped_join_link(room_id)?
            .map_err(Into::into)
    }

    /// The running network's scoped session handle, started first when it
    /// is not running, which redeems an invite link (ADR 0055 plan slice
    /// S7b1a) or an approval join link (S25b2/S7b1b) -- dialing the link's
    /// device and running the join exchange -- after the caller released this
    /// network (R-DESK-2). `unconfigured` is the caller's own error for a
    /// network that is not configured.
    pub async fn scoped_sessions<E: From<AccountNetworkSupervisorError>>(
        &mut self,
        app: Arc<HubApp>,
        unconfigured: E,
    ) -> Result<AccountScopedSessions, E> {
        if !self.ensure_running(app).await? {
            return Err(unconfigured);
        }
        Ok(self
            .full_supervisor()
            .ok_or(unconfigured)?
            .scoped_sessions()?)
    }
}

/// ADR 0055 plan slice S17b.
#[derive(Debug, thiserror::Error)]
pub enum DesktopScopedEndpointHintNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Hint(#[from] ScopedEndpointHintError),
}

/// ADR 0055 plan slice S7b1b.
#[derive(Debug, thiserror::Error)]
pub enum DesktopScopedJoinLinkCreateNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Create(#[from] ScopedJoinLinkCreateError),
}

/// ADR 0055 plan slice S7b1b.
#[derive(Debug, thiserror::Error)]
pub enum DesktopScopedJoinLinkRedemptionNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Redemption(#[from] ScopedJoinLinkRedemptionError),
}

/// ADR 0055 plan slice S7b1b.
#[derive(Debug, thiserror::Error)]
pub enum DesktopScopedSpaceAvatarFetchNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Fetch(#[from] ScopedSpaceAvatarFetchError),
}
