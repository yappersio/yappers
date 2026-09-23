//! ADR 0055 plan slice S25b2, owner decision 23: building a shareable
//! [`crate::ScopedJoinLink`] from a running account. The text codec itself
//! (`crate::scoped_join_link`, ADR 0055 plan slice S25b1) is a pure,
//! no-network encode/decode with no opinion on when building one is
//! actually allowed; this module is that missing local policy/permission
//! gate, called by `crate::AccountNetworkRuntime::create_scoped_join_link`
//! before it ever hands a link's text out. Redeeming a link (the
//! session-level half: dialing it, asking to join) is `join.rs`'s and
//! `session_runtime.rs`'s own job, not this module's.

use hub_core::{
    ids::{AccountId, RoomId},
    room_permissions::RoomPermissions,
    room_scoped_control::RoomScopedJoinPolicy,
};

use crate::ScopedJoinLink;

use super::{
    ScopedEndpointHint, ScopedEndpointHintError, ScopedRoomError, ScopedRoomUseCases, authoring,
};

/// [`ScopedRoomUseCases::create_join_link`]'s own typed refusal.
#[derive(Debug, thiserror::Error)]
pub enum ScopedJoinLinkCreateError {
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    /// The local account does not currently hold [`RoomPermissions::INVITE`]
    /// -- the same standing approving a stored request already needs
    /// (`join_request::ScopedRoomUseCases::approve_join_request`, through
    /// `ScopedRoomUseCases::invite`'s own S3 reducer check), so a device
    /// that could never approve anyone has no business handing the link
    /// out either. Folds a non-member (who holds no permission bits at
    /// all) into this same refusal, matching
    /// `join_request::require_invite_permission`'s own single check.
    #[error("room {room_id:?} account {account_id:?} lacks the invite permission")]
    InvitePermissionDenied {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// The Space's join policy is `INVITE_ONLY`: a link would name a device
    /// that immediately refuses every request it dials in with (owner
    /// decision 23: "switching the policy back to invite-only disables
    /// every link at once").
    #[error("room {room_id:?} join policy is invite-only")]
    PolicyIsInviteOnly { room_id: RoomId },
    /// ADR 0055 plan slice S17b: the device's own running endpoint has no
    /// address a link could carry (see
    /// [`ScopedEndpointHint::from_endpoint_addr`]). Raised by
    /// `crate::AccountNetworkRuntime::create_scoped_join_link` while it
    /// resolves the hint it hands [`ScopedRoomUseCases::create_join_link`],
    /// never by that pure gate itself, so no link is ever created without
    /// one.
    #[error("the local endpoint has no shareable address: {0}")]
    EndpointHint(#[from] ScopedEndpointHintError),
}

impl ScopedRoomUseCases {
    /// Builds a [`ScopedJoinLink`] naming `room_id` and
    /// `issuer_endpoint_hint` -- the caller's own running endpoint's
    /// dialable address (ADR 0055 plan slice S17b):
    /// `AccountNetworkRuntime::create_scoped_join_link` supplies its own
    /// live one, the identity a dialed handshake actually authenticates
    /// against plus the addresses a requester reaches it at, never merely
    /// this device's stored `LocalIdentity` hint. Refuses unless the local
    /// account currently holds [`RoomPermissions::INVITE`] and the Space's
    /// join policy is not [`RoomScopedJoinPolicy::INVITE_ONLY`] (owner
    /// decision 23). The link itself carries no secret (see
    /// [`ScopedJoinLink`]'s own doc); this gate exists purely so a device
    /// does not hand out a link that could never actually admit anyone.
    pub fn create_join_link(
        &self,
        room_id: RoomId,
        issuer_endpoint_hint: ScopedEndpointHint,
    ) -> Result<ScopedJoinLink, ScopedJoinLinkCreateError> {
        let local_account_id = self.local_account_id()?;
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
        if state.join_policy() == RoomScopedJoinPolicy::INVITE_ONLY {
            return Err(ScopedJoinLinkCreateError::PolicyIsInviteOnly { room_id });
        }
        match state.permission_of(local_account_id) {
            Some(permissions) if permissions.contains(RoomPermissions::INVITE) => {}
            _ => {
                return Err(ScopedJoinLinkCreateError::InvitePermissionDenied {
                    room_id,
                    account_id: local_account_id,
                });
            }
        }
        Ok(ScopedJoinLink::new(room_id, issuer_endpoint_hint))
    }
}
