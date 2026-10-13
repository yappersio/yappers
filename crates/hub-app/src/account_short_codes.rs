//! Short codes through the active account network (plan slice FF1; see
//! `crate::short_codes`): the personal friend codes and Space codes
//! published through the running endpoint, a typed or pasted code resolved
//! into what it stands for, and the friend invite a Space member's device
//! hands out over the Space session, for a one-click friend request
//! (R-FRIEND-1: member cards carry no friend code). What a resolved code or
//! invite then does -- a friend request, a join -- runs through the existing
//! flows.

use std::sync::Arc;

use hub_core::{
    codec::decode_canonical_body,
    friend_invite::FriendInvite,
    hub_card::HubCard,
    ids::{AccountId, RoomId},
};
use hub_crypto::{PermanentCode, ShortCode};
use hub_net::short_code_registry::ShortCodeRegistry;

use crate::{
    AccountFriendControlError, AccountNetworkSupervisor, AccountNetworkSupervisorError, HubApp,
    ResolvedShortCode, ScopedRoomError, ShortCodeUseError, SpaceShortCode,
    account_friendship::code_invite_of_card, scoped_room::ScopedRoomSessionClient,
    short_codes::FriendCodeForm,
};

impl AccountNetworkSupervisor {
    /// R-DESK-2: what short codes go through -- the app, the registry and
    /// the running runtime's scoped sessions -- for publishing and resolving
    /// codes without this supervisor, so a caller holding it behind a lock
    /// releases the lock before the registry's network round trips. The
    /// first call starts the registry and its republisher.
    pub fn short_code_client(&mut self) -> Result<AccountShortCodeClient, AccountShortCodeError> {
        let registry = self.short_code_registry()?;
        let sessions = self.active_runtime()?.scoped_room_session_client();
        Ok(AccountShortCodeClient {
            app: self.shared_app(),
            registry,
            sessions,
        })
    }

    /// The short friend code as of `now_ms`, with a fresh friend invite
    /// published under it; see [`AccountShortCodeClient::friend_code`].
    pub async fn friend_short_code(
        &mut self,
        now_ms: u64,
    ) -> Result<ShortCode, AccountShortCodeError> {
        let invite = self.prepare_code_invite(now_ms).await?;
        self.short_code_client()?.friend_code(&invite, now_ms).await
    }

    /// A fresh friend invite as of `now_ms`, as
    /// [`Self::prepare_friend_invite`] makes it, in the form the friend
    /// codes stand for: without the card's device route
    /// (`crate::account_friendship::code_invite_of_card`).
    pub async fn prepare_code_invite(
        &mut self,
        now_ms: u64,
    ) -> Result<FriendInvite, AccountShortCodeError> {
        let invite = self.prepare_friend_invite(now_ms).await?.friend_invite;
        let device = self.active_runtime()?.signing_device();
        Ok(code_invite_of_card(invite.card(), &device)?)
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

/// The friend invite a Space member's device hands out
/// ([`AccountShortCodeClient::member_friend_invite`]), and the work a request
/// through it owes (backlog item 7h): always `0`, since the member's device
/// judges a co-member's request by its Spaces switch alone
/// (`crate::friend_request_policy`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberFriendInvite {
    pub invite: FriendInvite,
    pub request_work_bits: u8,
}

/// See [`AccountNetworkSupervisor::short_code_client`]. A client that
/// outlives its runtime still reaches the registry; its member invite
/// requests then find no session.
#[derive(Clone)]
pub struct AccountShortCodeClient {
    app: Arc<HubApp>,
    registry: Arc<dyn ShortCodeRegistry>,
    sessions: ScopedRoomSessionClient,
}

impl AccountShortCodeClient {
    /// The short friend code as of `now_ms`, with `invite` (a fresh friend
    /// invite) published under it: the kept code while enough of it is
    /// left, else a new one. It returns once the registry holds the short
    /// code; the permanent one, if any, follows in the background.
    pub async fn friend_code(
        &self,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<ShortCode, AccountShortCodeError> {
        let code = self
            .app
            .short_codes()
            .friend_code(self.registry.as_ref(), invite, now_ms)
            .await?;
        self.publish_in_background(FriendCodeForm::Permanent, now_ms);
        Ok(code)
    }

    /// A new short friend code, with `invite` (a fresh friend invite)
    /// published under it; the old code lapses. As [`Self::friend_code`],
    /// the permanent code follows in the background.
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
        self.publish_in_background(FriendCodeForm::Permanent, now_ms);
        Ok(code)
    }

    /// The permanent friend code, with `invite` (a fresh friend invite)
    /// published under it: the kept code, else a new one. It returns once
    /// the registry holds the permanent code; the short one, if any,
    /// follows in the background.
    pub async fn permanent_friend_code(
        &self,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<PermanentCode, AccountShortCodeError> {
        let code = self
            .app
            .short_codes()
            .permanent_friend_code(self.registry.as_ref(), invite, now_ms)
            .await?;
        self.publish_in_background(FriendCodeForm::Short, now_ms);
        Ok(code)
    }

    /// A new permanent friend code, with `invite` (a fresh friend invite)
    /// published under it; the old one lapses. As
    /// [`Self::permanent_friend_code`], the short code follows in the
    /// background.
    pub async fn rotate_permanent_friend_code(
        &self,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<PermanentCode, AccountShortCodeError> {
        let code = self
            .app
            .short_codes()
            .rotate_permanent_friend_code(self.registry.as_ref(), invite, now_ms)
            .await?;
        self.publish_in_background(FriendCodeForm::Short, now_ms);
        Ok(code)
    }

    /// Publishes the kept `form` friend code in the background, as of
    /// `now_ms`, unless the registry already holds it: what a request for
    /// the other code leaves to follow. Its screen shows its own loader
    /// until it lands, and the republisher retries it at its next pass.
    fn publish_in_background(&self, form: FriendCodeForm, now_ms: u64) {
        let app = Arc::clone(&self.app);
        let registry = Arc::clone(&self.registry);
        tokio::spawn(async move {
            let published = app
                .short_codes()
                .publish_friend_code(registry.as_ref(), form, now_ms)
                .await;
            if let Err(error) = published {
                tracing::warn!(?error, ?form, "short codes: a friend code did not follow");
            }
        });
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

    /// The friend invite of `account_id`, a member of `room_id`, as the
    /// member's own device hands it out over their Space session
    /// (R-FRIEND-1; `crate::scoped_room`'s member profiles, "The friend
    /// invite"), dialing the member once when no session is live, for a
    /// friend request the receiver counts as one from a Space it shares.
    /// Refused [`AccountShortCodeError::MemberHasNoFriendCode`] when no
    /// session reaches the member, its device refuses or does not answer in
    /// time, or what it answers is no friend invite naming that account, and
    /// [`AccountShortCodeError::NewcomerProbation`] while the local account
    /// is a newcomer on probation in the Space and the member no friend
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
        let card = self
            .sessions
            .request_member_invite(room_id, account_id)
            .await
            .map_err(|error| {
                tracing::debug!(?error, "the Space member handed out no friend invite");
                AccountShortCodeError::MemberHasNoFriendCode
            })?;
        let invite = decode_canonical_body::<HubCard>(card.as_slice())
            .ok()
            .and_then(|card| FriendInvite::new(card).ok())
            .filter(|invite| invite.card().unsigned.account_id == account_id)
            .ok_or(AccountShortCodeError::MemberHasNoFriendCode)?;
        Ok(MemberFriendInvite {
            invite,
            request_work_bits: 0,
        })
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
    #[error("the Space member's device handed out no friend invite")]
    MemberHasNoFriendCode,
    #[error("a newcomer on probation sends no friend request to a member who is no friend")]
    NewcomerProbation,
}

impl From<AccountFriendControlError> for AccountShortCodeError {
    fn from(error: AccountFriendControlError) -> Self {
        Self::Friend(Box::new(error))
    }
}
