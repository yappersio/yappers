//! Short codes through the active account network (plan slice FF1; see
//! `crate::short_codes`): the personal friend code and Space codes published
//! through the running endpoint, a typed code resolved into what it stands
//! for, and the friend invite a Space member's card leads to, for a
//! one-click friend request. What a resolved code then does -- a friend
//! request, a join -- runs through the existing flows.

use hub_core::{
    friend_invite::FriendInvite,
    ids::{AccountId, RoomId},
};
use hub_crypto::ShortCode;

use crate::{
    AccountFriendControlError, AccountNetworkSupervisor, AccountNetworkSupervisorError,
    ResolvedShortCode, ScopedRoomError, ShortCodeUseError, SpaceShortCode,
};

impl AccountNetworkSupervisor {
    /// The personal friend code, with a fresh friend invite published under
    /// it: the kept code, else a new one, which this device's member cards
    /// then carry.
    pub async fn friend_short_code(
        &mut self,
        now_ms: u64,
    ) -> Result<ShortCode, AccountShortCodeError> {
        let invite = self.prepare_friend_invite(now_ms).await?.friend_invite;
        let registry = self.short_code_registry()?;
        let app = self.shared_app();
        let had_code = app.short_codes().current_friend_code()?.is_some();
        let code = app
            .short_codes()
            .friend_code(registry.as_ref(), &invite)
            .await?;
        if !had_code {
            self.announce_friend_code()?;
        }
        Ok(code)
    }

    /// A new personal friend code, with a fresh friend invite published
    /// under it; the old code lapses, and this device's member cards carry
    /// the new one.
    pub async fn rotate_friend_short_code(
        &mut self,
        now_ms: u64,
    ) -> Result<ShortCode, AccountShortCodeError> {
        let invite = self.prepare_friend_invite(now_ms).await?.friend_invite;
        let registry = self.short_code_registry()?;
        let code = self
            .shared_app()
            .short_codes()
            .rotate_friend_code(registry.as_ref(), &invite)
            .await?;
        self.announce_friend_code()?;
        Ok(code)
    }

    /// Sends this device's member card, which carries the friend code, to
    /// every Space session.
    fn announce_friend_code(&self) -> Result<(), AccountShortCodeError> {
        let device = self.active_runtime()?.signing_device();
        self.shared_app()
            .scoped_rooms()
            .announce_member_profile(&device);
        Ok(())
    }

    /// A Space code standing for `link_text`, an invite or join link, until
    /// `expires_at_ms`.
    pub async fn create_space_short_code(
        &mut self,
        link_text: &str,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<SpaceShortCode, AccountShortCodeError> {
        let registry = self.short_code_registry()?;
        Ok(self
            .shared_app()
            .short_codes()
            .create_space_code(registry.as_ref(), link_text, expires_at_ms, now_ms)
            .await?)
    }

    /// What the code `input` names stands for.
    pub async fn resolve_short_code(
        &mut self,
        input: &str,
        now_ms: u64,
    ) -> Result<ResolvedShortCode, AccountShortCodeError> {
        let registry = self.short_code_registry()?;
        Ok(self
            .shared_app()
            .short_codes()
            .resolve(registry.as_ref(), input, now_ms)
            .await?)
    }

    /// The friend invite of `account_id`, a member of `room_id`, through the
    /// friend code its member card carries (`crate::scoped_room`'s member
    /// profiles), for an ordinary friend request the receiver sees as any
    /// other. Refused [`AccountShortCodeError::MemberHasNoFriendCode`] when
    /// the member shares none, and [`AccountShortCodeError::MemberCodeMismatch`]
    /// when its code stands for anything but that account's invite.
    pub async fn member_friend_invite(
        &mut self,
        room_id: RoomId,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<FriendInvite, AccountShortCodeError> {
        let code = self
            .shared_app()
            .scoped_rooms()
            .member_friend_code(room_id, account_id)?
            .ok_or(AccountShortCodeError::MemberHasNoFriendCode)?;
        match self.resolve_short_code(code.as_str(), now_ms).await? {
            ResolvedShortCode::FriendInvite(invite)
                if invite.card().unsigned.account_id == account_id =>
            {
                Ok(invite)
            }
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
}

impl From<AccountFriendControlError> for AccountShortCodeError {
    fn from(error: AccountFriendControlError) -> Self {
        Self::Friend(Box::new(error))
    }
}
