//! The scoped session handle an account network hands out (R-DESK-2): a
//! cheap clone of the running runtime's scoped session client, so a caller
//! reads it out of the running network and then redeems an invite or a join
//! link -- a dial, a handshake and a join exchange, which wait on the peer --
//! without holding that network. Take it from
//! [`crate::AccountNetworkSupervisor::scoped_sessions`]. Once the runtime has
//! shut down, every redemption answers that its runtime is shutting down.

use hub_core::ids::RoomId;

use crate::scoped_room::ScopedRoomSessionClient;
use crate::{
    ScopedInviteRedemptionError, ScopedInviteTicket, ScopedJoinLink, ScopedJoinLinkRedemption,
    ScopedJoinLinkRedemptionError,
};

/// See the module doc.
#[derive(Clone)]
pub struct AccountScopedSessions {
    sessions: ScopedRoomSessionClient,
}

impl AccountScopedSessions {
    pub(crate) const fn new(sessions: ScopedRoomSessionClient) -> Self {
        Self { sessions }
    }

    /// ADR 0055 plan slice S15: redeems an out-of-band scoped invite ticket,
    /// joining the Space it names, and answers that Space's room id. The
    /// joined session stays with the scoped session runtime, which keeps
    /// syncing it.
    pub async fn redeem_invite(
        &self,
        ticket: ScopedInviteTicket,
    ) -> Result<RoomId, ScopedInviteRedemptionError> {
        self.sessions.redeem_invite(ticket).await
    }

    /// ADR 0055 plan slice S25b2, owner decision 23: redeems a
    /// [`ScopedJoinLink`] by dialing its own device and asking to join, the
    /// join-link counterpart of [`Self::redeem_invite`]. `display_name` is
    /// this account's own bounded, self-asserted name, and `note` its
    /// optional note, both shown to whichever member later decides the
    /// request.
    pub async fn redeem_join_link(
        &self,
        link: ScopedJoinLink,
        display_name: Option<String>,
        note: Option<String>,
    ) -> Result<ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError> {
        self.sessions
            .redeem_join_link(link, display_name, note)
            .await
    }
}

#[cfg(feature = "swarm-hooks")]
impl AccountScopedSessions {
    /// Exercise the runtime's real targeted dial guard, including directory-hidden Spaces.
    pub async fn swarm_ensure_session(&self, room: RoomId, peer: hub_core::ids::AccountId) -> bool {
        self.sessions.ensure_session_with(room, peer).await
    }
}
