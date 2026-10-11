//! Short codes through the active account network (plan slice FF1; see
//! `crate::short_codes`): the personal friend codes and Space codes
//! published through the running endpoint, a typed or pasted code resolved
//! into what it stands for, and the friend invite a Space member's card
//! leads to, for a one-click friend request. What a resolved code then does
//! -- a friend request, a join -- runs through the existing flows.

use std::sync::Arc;

use hub_core::{
    friend_invite::FriendInvite,
    ids::{AccountId, RoomId},
};
use hub_crypto::{DeviceKeyBundle, PermanentCode, ShortCode};
use hub_net::short_code_registry::ShortCodeRegistry;

use crate::{
    AccountFriendControlError, AccountNetworkSupervisor, AccountNetworkSupervisorError, HubApp,
    ResolvedShortCode, ScopedRoomError, ShortCodeUseError, SpaceShortCode,
};

impl AccountNetworkSupervisor {
    /// R-DESK-2: what short codes go through -- the app, the registry and
    /// the running runtime's signing device -- for publishing and resolving
    /// codes without this supervisor, so a caller holding it behind a lock
    /// releases the lock before the registry's network round trips. The
    /// first call starts the registry and its republisher.
    pub fn short_code_client(&mut self) -> Result<AccountShortCodeClient, AccountShortCodeError> {
        let registry = self.short_code_registry()?;
        let device = self.active_runtime()?.signing_device();
        Ok(AccountShortCodeClient {
            app: self.shared_app(),
            registry,
            device,
        })
    }

    /// The short friend code as of `now_ms`, with a fresh friend invite
    /// published under it; see [`AccountShortCodeClient::friend_code`].
    pub async fn friend_short_code(
        &mut self,
        now_ms: u64,
    ) -> Result<ShortCode, AccountShortCodeError> {
        let invite = self.prepare_friend_invite(now_ms).await?.friend_invite;
        self.short_code_client()?.friend_code(&invite, now_ms).await
    }

    /// What the code `input` names stands for; see
    /// [`AccountShortCodeClient::resolve`].
    pub async fn resolve_short_code(
        &mut self,
        input: &str,
        now_ms: u64,
    ) -> Result<ResolvedShortCode, AccountShortCodeError> {
        self.short_code_client()?.resolve(input, now_ms).await
    }

    /// The friend invite of `account_id`, a member of `room_id`; see
    /// [`AccountShortCodeClient::member_friend_invite`].
    pub async fn member_friend_invite(
        &mut self,
        room_id: RoomId,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<MemberFriendInvite, AccountShortCodeError> {
        self.short_code_client()?
            .member_friend_invite(room_id, account_id, now_ms)
            .await
    }
}

/// The friend invite a Space member's card leads to
/// ([`AccountShortCodeClient::member_friend_invite`]), and the work its code
/// asks of a stranger's request (backlog item 7h, `0` for none).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberFriendInvite {
    pub invite: FriendInvite,
    pub request_work_bits: u8,
}

/// See [`AccountNetworkSupervisor::short_code_client`]. A client that
/// outlives its runtime still reaches the registry; the codes it announces go
/// to whatever Space sessions are live then.
#[derive(Clone)]
pub struct AccountShortCodeClient {
    app: Arc<HubApp>,
    registry: Arc<dyn ShortCodeRegistry>,
    device: Arc<DeviceKeyBundle>,
}

impl AccountShortCodeClient {
    /// The short friend code as of `now_ms`, with `invite` (a fresh friend
    /// invite) published under it: the kept code while enough of it is
    /// left, else a new one, which this device's member cards then carry.
    pub async fn friend_code(
        &self,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<ShortCode, AccountShortCodeError> {
        let held = self.app.short_codes().current_friend_code(now_ms)?;
        let code = self
            .app
            .short_codes()
            .friend_code(self.registry.as_ref(), invite, now_ms)
            .await?;
        if held != Some(code) {
            self.announce_friend_code();
        }
        Ok(code)
    }

    /// A new short friend code, with `invite` (a fresh friend invite)
    /// published under it; the old code lapses, and this device's member
    /// cards carry the new one.
    pub async fn rotate_friend_code(
        &self,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<ShortCode, AccountShortCodeError> {
        let code = self
            .app
            .short_codes()
            .rotate_friend_code(self.registry.as_ref(), invite, now_ms)
            .await?;
        self.announce_friend_code();
        Ok(code)
    }

    /// The permanent friend code, with `invite` (a fresh friend invite)
    /// published under it: the kept code, else a new one.
    pub async fn permanent_friend_code(
        &self,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<PermanentCode, AccountShortCodeError> {
        Ok(self
            .app
            .short_codes()
            .permanent_friend_code(self.registry.as_ref(), invite, now_ms)
            .await?)
    }

    /// A new permanent friend code, with `invite` (a fresh friend invite)
    /// published under it; the old one lapses.
    pub async fn rotate_permanent_friend_code(
        &self,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<PermanentCode, AccountShortCodeError> {
        Ok(self
            .app
            .short_codes()
            .rotate_permanent_friend_code(self.registry.as_ref(), invite, now_ms)
            .await?)
    }

    /// Sends this device's member card, which carries the short friend
    /// code, to every Space session.
    fn announce_friend_code(&self) {
        self.app
            .scoped_rooms()
            .announce_member_profile(&self.device);
    }

    /// A Space code standing for `link_text`, an invite or join link, until
    /// `expires_at_ms`.
    pub async fn create_space_code(
        &self,
        link_text: &str,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<SpaceShortCode, AccountShortCodeError> {
        Ok(self
            .app
            .short_codes()
            .create_space_code(self.registry.as_ref(), link_text, expires_at_ms, now_ms)
            .await?)
    }

    /// What the code `input` names stands for.
    pub async fn resolve(
        &self,
        input: &str,
        now_ms: u64,
    ) -> Result<ResolvedShortCode, AccountShortCodeError> {
        Ok(self
            .app
            .short_codes()
            .resolve(self.registry.as_ref(), input, now_ms)
            .await?)
    }

    /// The friend invite of `account_id`, a member of `room_id`, through the
    /// short friend code its member card carries (`crate::scoped_room`'s
    /// member profiles), for an ordinary friend request the receiver sees as
    /// any other. The card is signed by the member's device, and the code
    /// bound to its publisher, so the invite is the member's own. Refused
    /// [`AccountShortCodeError::MemberHasNoFriendCode`] when the member
    /// shares none, [`AccountShortCodeError::MemberCodeMismatch`] when its
    /// code stands for anything but that account's invite, and
    /// [`AccountShortCodeError::NewcomerProbation`] while the local account is
    /// a newcomer on probation in the Space and the member no friend
    /// (backlog item 7h).
    pub async fn member_friend_invite(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<MemberFriendInvite, AccountShortCodeError> {
        #[cfg(feature = "swarm-hooks")]
        let modified = crate::swarm_hooks::skips(crate::swarm_hooks::SKIP_NEWCOMER_FRIEND_REQUEST);
        #[cfg(not(feature = "swarm-hooks"))]
        let modified = false;
        if !modified
            && !self
                .app
                .scoped_rooms()
                .may_request_member(room_id, account_id, now_ms)?
        {
            return Err(AccountShortCodeError::NewcomerProbation);
        }
        let code = self
            .app
            .scoped_rooms()
            .member_friend_code(room_id, account_id)?
            .ok_or(AccountShortCodeError::MemberHasNoFriendCode)?;
        match self.resolve(code.as_str(), now_ms).await? {
            ResolvedShortCode::FriendInvite {
                invite,
                request_work_bits,
                ..
            } if invite.card().unsigned.account_id == account_id => Ok(MemberFriendInvite {
                invite,
                request_work_bits,
            }),
            _ => Err(AccountShortCodeError::MemberCodeMismatch),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountShortCodeError {
    #[error(transparent)]
    Code(#[from] ShortCodeUseError),
    #[error(transparent)]
    Network(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Friend(Box<AccountFriendControlError>),
    #[error(transparent)]
    Scoped(#[from] ScopedRoomError),
    #[error("the Space member shares no friend code")]
    MemberHasNoFriendCode,
    #[error("the Space member's friend code stands for another account")]
    MemberCodeMismatch,
    #[error("a newcomer on probation sends no friend request to a member who is no friend")]
    NewcomerProbation,
}

impl From<AccountFriendControlError> for AccountShortCodeError {
    fn from(error: AccountFriendControlError) -> Self {
        Self::Friend(Box::new(error))
    }
}
