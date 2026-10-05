//! Scoped-room network-backed desktop commands (ADR 0055 plan slice S7b1b):
//! a scoped Space's approval join link (create/redeem), this device's own
//! dialable address for an invite link it shares (ADR 0055 plan slice
//! S17b), and fetching a Space's avatar ciphertext from a connected peer,
//! beside `DesktopNetwork`'s own scoped invite redemption
//! (`redeem_scoped_invite`, ADR 0055 plan slice S7b1a) in the parent module
//! rather than duplicating its shape. Each method here is the same `if
//! !self.ensure_running(app).await? { Unconfigured }` then
//! `self.full_supervisor().ok_or(Unconfigured)?.<call>(...)` shape
//! `redeem_scoped_invite` already uses; see that method's own doc. Only the
//! avatar fetch leaves the first step to its caller, so that a shutdown can
//! drop it (see its own doc). As this file is a child module of `network`,
//! it can reach that private `full_supervisor` the same way
//! `redeem_scoped_invite` itself does.

use std::sync::Arc;

use hub_app::{
    AccountNetworkSupervisorError, HubApp, ScopedEndpointHint, ScopedEndpointHintError,
    ScopedJoinLink, ScopedJoinLinkCreateError, ScopedJoinLinkRedemption,
    ScopedJoinLinkRedemptionError, ScopedLinkDisplayHint, ScopedSpaceAvatarFetchError,
    ScopedSpaceAvatarFetchOutcome,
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

    /// Redeems a scoped-room approval join link (ADR 0055 plan slice
    /// S25b2/S7b1b): dials the link's own device and runs the join
    /// exchange, either joining at once or leaving a pending request behind
    /// -- see [`ScopedJoinLinkRedemption`]'s own doc for the two outcomes.
    pub async fn redeem_scoped_join_link(
        &mut self,
        app: Arc<HubApp>,
        link: ScopedJoinLink,
        display_name: Option<String>,
        note: Option<String>,
    ) -> Result<ScopedJoinLinkRedemption, DesktopScopedJoinLinkRedemptionNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopScopedJoinLinkRedemptionNetworkError::Unconfigured);
        }
        self.full_supervisor()
            .ok_or(DesktopScopedJoinLinkRedemptionNetworkError::Unconfigured)?
            .redeem_scoped_join_link(link, display_name, note)
            .await?
            .map_err(Into::into)
    }

    /// Fetches a Space's avatar ciphertext from a connected peer (ADR 0055
    /// plan slice S24b/S7b1b). Needs a running network, which the caller
    /// starts first with [`Self::ensure_running`]: without one this is
    /// `Unconfigured`. It starts and recovers nothing itself, so a caller may
    /// drop this future half way -- the desktop does when shutdown begins --
    /// without cutting a lifecycle step short, the same contract as
    /// `fetch_scoped_attachment`. Takes `&mut self` like every network call
    /// of this type, though it changes nothing.
    pub async fn fetch_scoped_space_avatar(
        &mut self,
        room_id: RoomId,
    ) -> Result<ScopedSpaceAvatarFetchOutcome, DesktopScopedSpaceAvatarFetchNetworkError> {
        self.full_supervisor()
            .ok_or(DesktopScopedSpaceAvatarFetchNetworkError::Unconfigured)?
            .fetch_scoped_space_avatar(room_id)
            .await?
            .map_err(Into::into)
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
