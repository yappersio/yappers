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
    ids::{AccountId, RoomId},
    mailbox::request::FriendDiscovery,
};
use hub_crypto::{LOOKUP_TICKET_LIFETIME_MS, PermanentCode, ShortCode};
use hub_net::short_code_registry::{ShortCodeRegistry, awaited};

use crate::{
    AccountFriendControlError, AccountNetworkSupervisor, AccountNetworkSupervisorError, HubApp,
    ResolvedShortCode, ScopedRoomError, ShortCodeUseError, SpaceShortCode, SpaceShortCodeLifetime,
    scoped_room::{ScopedMemberInviteError, ScopedRoomSessionClient},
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
        let runtime = self.active_runtime()?;
        let sessions = runtime.scoped_room_session_client();
        let endpoint = runtime.endpoint().clone();
        Ok(AccountShortCodeClient {
            app: self.shared_app(),
            registry,
            sessions,
            endpoint,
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

    /// Current root/service-verifiable discovery for the retained lookup keys.
    /// Device routes are outside this payload.
    pub async fn prepare_code_invite(
        &mut self,
        now_ms: u64,
    ) -> Result<FriendInvite, AccountShortCodeError> {
        Ok(self.prepare_friend_invite(now_ms).await?.friend_invite)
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
    /// The running endpoint, for a direct ask of a friend (#59).
    endpoint: hub_net::IrohEndpoint,
}

impl AccountShortCodeClient {
    /// #59 "Get your backup from a trusted friend" by the friend's code: resolves the code,
    /// imports the friend's current devices and asks them directly for this
    /// account's backup (see [`HubApp::ask_friend_for_restore_backup`]).
    pub async fn ask_restore_backup_by_code(
        &self,
        input: &str,
        now_ms: u64,
    ) -> Result<crate::RestoreBackupAskOutcome, AccountShortCodeError> {
        let ResolvedShortCode::FriendInvite {
            invite,
            display_name,
            ..
        } = self.resolve(input, now_ms).await?
        else {
            return Err(ShortCodeUseError::TicketMalformed.into());
        };
        let local = self
            .app
            .store()
            .local_identity()
            .map_err(|_| ShortCodeUseError::Unreachable)?
            .ok_or(ShortCodeUseError::Unreachable)?
            .account_id();
        let holder = match crate::friend_code_resolution::import_friend_invite_on_endpoint(
            &self.app,
            &self.endpoint,
            local,
            &invite,
        )
        .await
        {
            Ok(resolved) => resolved.imported().account_id(),
            Err(error) => {
                tracing::info!(
                    ?error,
                    "restore: the friend's code named no reachable account"
                );
                return Ok(crate::RestoreBackupAskOutcome::Unreachable);
            }
        };
        Ok(self
            .app
            .ask_friend_for_restore_backup(&self.endpoint, holder, display_name)
            .await)
    }

    /// #59: asks the known friend `holder` directly for this account's backup.
    pub async fn ask_restore_backup_from(
        &self,
        holder: AccountId,
        holder_name: Option<String>,
    ) -> crate::RestoreBackupAskOutcome {
        self.app
            .ask_friend_for_restore_backup(&self.endpoint, holder, holder_name)
            .await
    }

    /// The bot add codes of a bot account: its permanent lookup code and its
    /// 24 hour short code, both published under the distinct bot-add subject.
    pub async fn bot_add_code(
        &self,
        invite: &FriendInvite,
        policy: hub_core::bot_add::BotAddPolicy,
        now_ms: u64,
    ) -> Result<crate::BotAddCode, AccountShortCodeError> {
        Ok(awaited(self.app.short_codes().bot_add_code(
            self.registry.as_ref(),
            invite,
            policy,
            now_ms,
        ))
        .await?)
    }

    /// The short friend code as of `now_ms`, with `invite` (a fresh friend
    /// invite) published under it: the kept code while enough of it is
    /// left, else a new one. It returns once the registry holds the short
    /// code; the permanent one, if any, follows in the background.
    pub async fn friend_code(
        &self,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<ShortCode, AccountShortCodeError> {
        let code = awaited(self.app.short_codes().friend_code(
            self.registry.as_ref(),
            invite,
            now_ms,
        ))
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
        let code = awaited(self.app.short_codes().rotate_friend_code(
            self.registry.as_ref(),
            invite,
            now_ms,
        ))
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
        let code = awaited(self.app.short_codes().permanent_friend_code(
            self.registry.as_ref(),
            invite,
            now_ms,
        ))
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
        let code = awaited(self.app.short_codes().rotate_permanent_friend_code(
            self.registry.as_ref(),
            invite,
            now_ms,
        ))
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
    /// `expires_at_ms` (`None`: until revoked), with a short code living
    /// `short_lifetime` when one is made (see
    /// [`crate::ShortCodes::create_space_code`]).
    pub async fn create_space_code(
        &self,
        link_text: &str,
        expires_at_ms: Option<u64>,
        short_lifetime: Option<SpaceShortCodeLifetime>,
        now_ms: u64,
    ) -> Result<SpaceShortCode, AccountShortCodeError> {
        Ok(awaited(self.app.short_codes().create_space_code(
            self.registry.as_ref(),
            link_text,
            expires_at_ms,
            short_lifetime,
            now_ms,
        ))
        .await?)
    }

    /// A new short code for the Space code `code`, living `lifetime` (`None`:
    /// as the old one did); the old one is retired.
    pub async fn rotate_space_short_code(
        &self,
        code: &PermanentCode,
        lifetime: Option<SpaceShortCodeLifetime>,
        now_ms: u64,
    ) -> Result<SpaceShortCode, AccountShortCodeError> {
        Ok(awaited(self.app.short_codes().rotate_space_short_code(
            self.registry.as_ref(),
            code,
            lifetime,
            now_ms,
        ))
        .await?)
    }

    /// Writes the retirement of the codes that left this device's book and
    /// wait for one (see `crate::short_codes`); returns how many were written.
    pub async fn retire_pending(&self, now_ms: u64) -> Result<usize, AccountShortCodeError> {
        Ok(self
            .app
            .short_codes()
            .retire_pending(self.registry.as_ref(), now_ms)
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
    /// Each way it can fail is its own error, so the person hears the real
    /// cause: [`AccountShortCodeError::MemberUnreachable`] when no session
    /// reaches the member in time or it ends before answering,
    /// [`AccountShortCodeError::MemberInviteTimedOut`] when the member's
    /// device does not answer in time,
    /// [`AccountShortCodeError::MemberRefusesRequests`] when it hands out no
    /// invite, [`AccountShortCodeError::MemberInviteBusy`] while another ask
    /// of the member is pending, [`AccountShortCodeError::MemberHasNoFriendCode`]
    /// when what it answers is no friend invite naming that account, and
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
        // #150 step 2: the member code on the member's stored card, while its
        // sealed ticket can still be live.
        if let Some(found) = self
            .app
            .member_invite_from_card(self.registry.as_ref(), room_id, account_id, now_ms)
            .await?
        {
            return Ok(found);
        }
        // #150 step 3: the live ask, the only route to an account with no
        // mailbox or a card without an invite.
        let card = self
            .sessions
            .request_member_invite(room_id, account_id)
            .await
            .map_err(|error| {
                tracing::debug!(?error, "the Space member handed out no friend invite");
                member_invite_error(error)
            })?;
        let invite = decode_canonical_body::<FriendDiscovery>(card.as_slice())
            .ok()
            .filter(|discovery| discovery.account_id == account_id)
            .and_then(|discovery| FriendInvite::new(&discovery).ok())
            .ok_or(AccountShortCodeError::MemberHasNoFriendCode)?;
        Ok(MemberFriendInvite {
            invite,
            request_work_bits: 0,
        })
    }
}

impl HubApp {
    /// #150 step 2: the friend invite a member's stored card names, through
    /// its member code, while that code's sealed ticket can still be live.
    /// `None` when the card has no invite, it lapsed, the registry does not
    /// answer it, or it names another account -- the caller then uses the
    /// live ask.
    pub(crate) async fn member_invite_from_card(
        &self,
        registry: &dyn ShortCodeRegistry,
        room_id: RoomId,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<Option<MemberFriendInvite>, AccountShortCodeError> {
        let Some(card_invite) = self
            .store()
            .room_scoped_member_invite(room_id, account_id)
            .map_err(|_| ShortCodeUseError::Storage)?
        else {
            return Ok(None);
        };
        if card_invite
            .sealed_at_ms
            .saturating_add(LOOKUP_TICKET_LIFETIME_MS)
            <= now_ms
        {
            return Ok(None);
        }
        let code = PermanentCode::from_fingerprint(card_invite.code);
        let Ok(ResolvedShortCode::FriendInvite {
            invite,
            request_work_bits: _,
            ..
        }) = self
            .short_codes()
            .resolve(registry, &code.encode(), now_ms)
            .await
        else {
            return Ok(None);
        };
        if !invite
            .discovery()
            .is_ok_and(|discovery| discovery.account_id == account_id)
        {
            return Ok(None);
        }
        Ok(Some(MemberFriendInvite {
            invite,
            request_work_bits: 0,
        }))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountShortCodeError {
    /// Current mailbox discovery is pending, unsupported or failed its local authority checks.
    #[error(transparent)]
    Discovery(#[from] crate::mailbox::codes::CodeError),
    #[error(transparent)]
    Code(#[from] ShortCodeUseError),
    #[error(transparent)]
    Network(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Friend(Box<AccountFriendControlError>),
    #[error(transparent)]
    Scoped(#[from] ScopedRoomError),
    /// No session reached the Space member within the user-action deadline,
    /// or it ended before the member answered.
    #[error("the Space member could not be reached")]
    MemberUnreachable,
    /// The Space member's device did not answer the ask in time.
    #[error("the Space member's device did not answer in time")]
    MemberInviteTimedOut,
    /// The Space member's device handed out no friend invite: it takes no
    /// friend requests from members of the Spaces it shares, or not from
    /// this account yet. Its answer never tells which.
    #[error("the Space member takes no friend requests from Space members")]
    MemberRefusesRequests,
    /// An ask of the same member is still pending on its session.
    #[error("a friend invite ask of the Space member is already pending")]
    MemberInviteBusy,
    /// What the member's device handed out is no friend invite naming it.
    #[error("the Space member's device handed out no usable friend invite")]
    MemberHasNoFriendCode,
    #[error("a newcomer on probation sends no friend request to a member who is no friend")]
    NewcomerProbation,
}

/// Each way a member invite ask ends without an invite, as its own
/// [`AccountShortCodeError`].
const fn member_invite_error(error: ScopedMemberInviteError) -> AccountShortCodeError {
    match error {
        ScopedMemberInviteError::NoLiveSession | ScopedMemberInviteError::SessionEnded => {
            AccountShortCodeError::MemberUnreachable
        }
        ScopedMemberInviteError::TimedOut => AccountShortCodeError::MemberInviteTimedOut,
        ScopedMemberInviteError::Refused => AccountShortCodeError::MemberRefusesRequests,
        ScopedMemberInviteError::TooManyOutstanding => AccountShortCodeError::MemberInviteBusy,
    }
}

impl From<AccountFriendControlError> for AccountShortCodeError {
    fn from(error: AccountFriendControlError) -> Self {
        Self::Friend(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Report B: every way a member invite ask fails keeps its own error,
    /// so the person hears the real cause, never one catch-all.
    #[test]
    fn each_member_invite_failure_maps_to_its_own_error() {
        let mapped = |error| format!("{:?}", member_invite_error(error));
        assert_eq!(
            mapped(ScopedMemberInviteError::NoLiveSession),
            "MemberUnreachable"
        );
        assert_eq!(
            mapped(ScopedMemberInviteError::SessionEnded),
            "MemberUnreachable"
        );
        assert_eq!(
            mapped(ScopedMemberInviteError::TimedOut),
            "MemberInviteTimedOut"
        );
        assert_eq!(
            mapped(ScopedMemberInviteError::Refused),
            "MemberRefusesRequests"
        );
        assert_eq!(
            mapped(ScopedMemberInviteError::TooManyOutstanding),
            "MemberInviteBusy"
        );
    }
}
