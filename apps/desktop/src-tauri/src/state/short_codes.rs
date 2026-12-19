//! Short codes on the desktop (plan slice FF1; see `hub_app`'s
//! `short_codes` and `account_short_codes`): the short and permanent friend
//! codes and their rotation, Space codes for an invite or a join link,
//! resolving a typed or pasted code, and acting on one -- a friend request,
//! a join -- through the same flows the long forms take
//! (`request_friend_with_invite`, `scoped_redeem_invite_link`,
//! `scoped_redeem_join_link`); a one-click friend request to a Space member
//! goes through the friend invite the member's device hands out over the
//! Space session (R-FRIEND-1).
//! `scratchpad/friendcodes-contract.md` holds the commands' contract.
//!
//! R-FRIEND-1: a code is resolved and previewed first (`resolve_short_code`:
//! the account and the display name its owner signed, or the Space), and a
//! request or join by code names what the preview showed: a code that by
//! then stands for another account or Space is refused
//! `code_target_changed`, and nothing is sent. Report B: a friend code's
//! preview is kept for [`FRIEND_CODE_PREVIEW_TTL`] ([`FriendCodePreviews`]),
//! so a request by that code naming the account the preview showed sends
//! without a second lookup; any other request by code looks it up again.
//!
//! Like `scoped_redeem_invite_link`, no method holds `self.operations`
//! across a network call, and none holds the `network` lock across the
//! registry's round trips (R-DESK-2): it takes the short-code client under
//! that lock and publishes or resolves after releasing it.

use hub_core::sync::LockExt;
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use hub_app::{
    AccountShortCodeClient, AccountShortCodeError, ResolvedShortCode, ShortCodeUseError,
    SpaceShortCode, SpaceShortCodeLifetime,
};
use hub_core::{
    bot_add::{BotAddMode, BotAddPreviewRequest, BotAddRequestUnsigned},
    bounded::BoundedString,
    codec::OpaqueExtensions,
    friend_invite::FriendInvite,
    ids::{AccountId, RoomId},
    limits::ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS,
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy, PermanentCode};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::network::DesktopShortCodeNetworkError;

use super::friendship::{FriendControlResponse, friend_invite_account, parse_friend_display_name};
use super::scoped_space_settings::{ScopedRedeemJoinLinkResponse, check_join_text};
use super::scoped_spaces::{map_scoped_room_error, parse_scoped_account_id, parse_scoped_room_id};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

/// How long a Space code for a join link lives: seven days, independent of the
/// targeted invite's thirty-day life (owner decision #74 covers single-person
/// friend invites only).
const SPACE_JOIN_CODE_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

/// The short friend code, as shown: `XXXXX-XXXXX`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FriendShortCodeResponse {
    code: String,
}

/// The permanent friend code: `YAPPERS:` and 26 base32 characters, shared
/// by QR, link or copy.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermanentFriendCodeResponse {
    code: String,
}

/// A local peek for the identity strip. The account echo binds a delayed answer to its reader;
/// absence never generates a code or starts the network.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentFriendShortCodeResponse {
    account_id: String,
    code: Option<String>,
}

/// A Space code this device shares.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceShortCodeDto {
    /// As shown: `YAPPERS:` and 26 base32 characters.
    code: String,
    space_id: String,
    /// The invite it stands for; null for a join link.
    invite_operation_id: Option<String>,
    /// Null: it lives until revoked.
    expires_at_ms: Option<u64>,
    /// Its short code, `XXXXX-XXXXX`, while one lives; else null.
    short_code: Option<String>,
    /// The lifetime its short code was made with (`day`, `week`, `month` or
    /// `never`), kept once it ended; null before one was made.
    short_code_lifetime: Option<&'static str>,
    /// When the short code stops working; null while none lives or it lives
    /// until rotated or revoked.
    short_code_expires_at_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceShortCodesResponse {
    codes: Vec<SpaceShortCodeDto>,
}

/// A bot's add codes: the permanent lookup code and the 24 hour short code.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAddCodeDto {
    /// `YAPPERS:` and 26 base32 characters.
    pub permanent: String,
    /// `XXXXX-XXXXX`.
    pub short: String,
    pub short_expires_at_ms: u64,
    pub policy: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokeSpaceShortCodeResponse {
    revoked: bool,
}

/// What a typed code stands for: the preview shown before acting on it.
#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ResolvedShortCodeResponse {
    /// A friend code: the account a friend request would go to, the
    /// display name its owner signed with the code, if any, and whether the
    /// request first solves the work the code asks (owner 2026-11-22: the
    /// sender pays it; the webview shows "preparing request" meanwhile).
    Friend {
        account_id: String,
        display_name: Option<String>,
        request_needs_work: bool,
    },
    /// A Space code for an invite, which joins at once.
    SpaceInvite { space_id: String },
    /// A Space code for a join link, whose Space may hold the request for
    /// approval.
    SpaceJoin { space_id: String },
}

/// Report B: how long a friend code's preview stands in for a fresh lookup
/// when the request by that code is sent. Long enough to read the preview
/// and press Send; short enough that a code rotated since is looked up anew.
const FRIEND_CODE_PREVIEW_TTL: Duration = Duration::from_secs(120);
/// How long an "Add a bot" card stands while the person confirms it; the
/// confirmed add uses the very bot and code the card showed.
const BOT_ADD_PREVIEW_TTL: Duration = Duration::from_secs(300);

/// The resolved card the confirmed add reuses.
pub(super) struct BotAddPreview {
    pub code: String,
    pub bot: AccountId,
    pub address: hub_net::IrohEndpointAddr,
    pub at: Instant,
}

/// What an add ends as, from the bot's answer (`None`: none arrived) and
/// whether this device's copy of the room already shows the bot as a member.
/// A missing answer from a bot that did join is a join, never a failure.
fn bot_add_settled(
    outcome: Option<hub_core::bot_add::BotAddOutcome>,
    bot_is_member: bool,
) -> Option<hub_core::bot_add::BotAddOutcome> {
    outcome.or(bot_is_member.then_some(hub_core::bot_add::BotAddOutcome::Joined))
}

/// Whether the targeted invite an add made for the bot must be cancelled:
/// whenever the add did not settle with the bot in the room.
fn bot_add_invite_should_end(settled: Option<hub_core::bot_add::BotAddOutcome>) -> bool {
    !settled.is_some_and(hub_core::bot_add::BotAddOutcome::is_success)
}

/// A bot's card as the "Add a bot" dialog shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAddPreviewDto {
    pub bot: String,
    pub name: String,
    pub about: Option<String>,
    pub avatar_png: Option<String>,
    pub automated: bool,
    pub commands: Vec<BotAddCommandDto>,
    pub policy: String,
}

#[derive(Debug, Serialize)]
pub struct BotAddCommandDto {
    pub name: String,
    pub description: String,
}

/// The bot's closed-set answer.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAddOutcomeDto {
    pub outcome: String,
    pub detail: String,
}

/// Report B: the friend code the last preview resolved, as typed (trimmed),
/// with the account it stood for and what it resolved to (`T`: the friend
/// invite and the work its owner asks). Only the latest preview is kept.
pub(super) struct FriendCodePreviews<T> {
    last: Option<FriendCodePreview<T>>,
}

struct FriendCodePreview<T> {
    code: Zeroizing<String>,
    account: AccountId,
    resolved: T,
    at: Instant,
}

impl<T> Default for FriendCodePreviews<T> {
    fn default() -> Self {
        Self { last: None }
    }
}

impl<T: Clone> FriendCodePreviews<T> {
    /// Keeps `resolved`, what `code` stood for at `now`: the account
    /// `account`.
    fn remember(&mut self, code: &str, account: AccountId, resolved: T, now: Instant) {
        self.last = Some(FriendCodePreview {
            code: Zeroizing::new(code.trim().to_owned()),
            account,
            resolved,
            at: now,
        });
    }

    /// What the latest preview resolved `code` to, while it is younger than
    /// [`FRIEND_CODE_PREVIEW_TTL`] and stood for `expected`; `None` sends the
    /// caller back to the registry.
    fn reuse(&self, code: &str, expected: AccountId, now: Instant) -> Option<T> {
        self.last
            .as_ref()
            .filter(|preview| {
                preview.code.as_str() == code.trim()
                    && preview.account == expected
                    && now.saturating_duration_since(preview.at) < FRIEND_CODE_PREVIEW_TTL
            })
            .map(|preview| preview.resolved.clone())
    }
}

/// Report B: what a request by `code` sends to, which must be `expected`,
/// the account its preview showed: the preview's own resolution while
/// `previews` still holds it, else `resolve`'s fresh one -- refused
/// `code_target_changed` when that names another account.
async fn previewed_or_resolved<T: Clone>(
    previews: &Mutex<FriendCodePreviews<T>>,
    code: &str,
    expected: AccountId,
    now: Instant,
    resolve: impl Future<Output = Result<(AccountId, T), DesktopStateError>>,
) -> Result<T, DesktopStateError> {
    let previewed = previews.lock_unpoisoned().reuse(code, expected, now);
    if let Some(resolved) = previewed {
        return Ok(resolved);
    }
    let (account, resolved) = resolve.await?;
    if account != expected {
        return Err(DesktopStateError::CodeTargetChanged);
    }
    Ok(resolved)
}

fn space_short_code_dto(code: SpaceShortCode) -> SpaceShortCodeDto {
    SpaceShortCodeDto {
        code: code.code.encode(),
        space_id: encode_id(code.room_id.as_bytes()),
        invite_operation_id: code
            .invite_operation_id
            .map(|operation_id| encode_id(operation_id.as_bytes())),
        expires_at_ms: code.expires_at_ms,
        short_code: code.short.as_ref().map(|short| short.code.clone()),
        short_code_lifetime: code.short_lifetime.map(SpaceShortCodeLifetime::name),
        short_code_expires_at_ms: code.short.and_then(|short| short.ends_at_ms),
    }
}

/// The short-code lifetime the desktop names, `None` for none given.
fn parse_short_lifetime(
    lifetime: Option<&str>,
) -> Result<Option<SpaceShortCodeLifetime>, DesktopStateError> {
    lifetime
        .map(|name| SpaceShortCodeLifetime::from_name(name).ok_or(DesktopStateError::CodeMalformed))
        .transpose()
}

/// Every short-code failure as the desktop's stable codes (see the
/// contract).
fn map_short_code_error(error: DesktopShortCodeNetworkError) -> DesktopStateError {
    match error {
        DesktopShortCodeNetworkError::Unconfigured
        | DesktopShortCodeNetworkError::Supervisor(_) => {
            DesktopStateError::FriendNetworkUnavailable
        }
        DesktopShortCodeNetworkError::ShortCode(error) => match error {
            AccountShortCodeError::Discovery(error) => match error {
                hub_app::mailbox::codes::CodeError::Canonical(
                    hub_core::codec::CanonicalWireError::Unknown(_),
                )
                | hub_app::mailbox::codes::CodeError::Repository(
                    hub_store::mailbox::MailboxError::Unsupported(_),
                ) => DesktopStateError::CodeUnsupported,
                _ => DesktopStateError::FriendInvitePreparation,
            },
            AccountShortCodeError::Code(error) => map_short_code_use_error(error),
            AccountShortCodeError::Network(_) => DesktopStateError::FriendNetworkUnavailable,
            AccountShortCodeError::Friend(_) => DesktopStateError::FriendInvitePreparation,
            AccountShortCodeError::Scoped(error) => map_scoped_room_error(error),
            AccountShortCodeError::MemberHasNoFriendCode => {
                DesktopStateError::MemberFriendCodeUnavailable
            }
            AccountShortCodeError::MemberUnreachable => DesktopStateError::MemberUnreachable,
            AccountShortCodeError::MemberInviteTimedOut => DesktopStateError::MemberInviteTimedOut,
            AccountShortCodeError::MemberRefusesRequests => {
                DesktopStateError::MemberRefusesFriendRequests
            }
            AccountShortCodeError::MemberInviteBusy => DesktopStateError::MemberInviteBusy,
            AccountShortCodeError::NewcomerProbation => DesktopStateError::FriendRequestOnProbation,
        },
    }
}

pub(super) fn map_short_code_client_error(error: AccountShortCodeError) -> DesktopStateError {
    map_short_code_error(DesktopShortCodeNetworkError::ShortCode(error))
}

fn map_short_code_use_error(error: ShortCodeUseError) -> DesktopStateError {
    match error {
        ShortCodeUseError::UnsupportedDiscovery => DesktopStateError::CodeUnsupported,
        ShortCodeUseError::Malformed => DesktopStateError::CodeMalformed,
        // A record its owner did not publish reads as no record at all.
        ShortCodeUseError::NotFound
        | ShortCodeUseError::Unreadable
        | ShortCodeUseError::Unbound => DesktopStateError::CodeNotFound,
        ShortCodeUseError::Expired => DesktopStateError::CodeExpired,
        ShortCodeUseError::Unreachable => DesktopStateError::CodeUnreachable,
        ShortCodeUseError::TooManyCodes => DesktopStateError::SpaceCodesFull,
        ShortCodeUseError::TicketMalformed
        | ShortCodeUseError::Revoked
        | ShortCodeUseError::TooLarge
        | ShortCodeUseError::Storage
        | ShortCodeUseError::EntropyUnavailable
        | ShortCodeUseError::BindingUnavailable => DesktopStateError::ShortCodeFailed,
    }
}

impl DesktopState {
    pub async fn current_friend_short_code(
        &self,
    ) -> Result<CurrentFriendShortCodeResponse, DesktopStateError> {
        let _operation = self.operations.write().await;
        let super::StartupAccount::Ready(identity) = self.ready_account()? else {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        };
        let code = self
            .app
            .short_codes()
            .current_friend_code(now_ms())
            .map_err(map_short_code_use_error)?;
        Ok(CurrentFriendShortCodeResponse {
            account_id: encode_id(identity.account_id().as_bytes()),
            code: code.map(|code| code.display()),
        })
    }

    /// Refuses unless an account is ready.
    async fn require_ready_account(&self) -> Result<(), DesktopStateError> {
        let _operation = self.operations.write().await;
        self.ready_account().map(|_| ())
    }

    /// The running network's short-code client, once an account is ready;
    /// the `network` lock is held only while it is taken.
    pub(super) async fn short_code_client(
        &self,
    ) -> Result<AccountShortCodeClient, DesktopStateError> {
        self.require_ready_account().await?;
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let mut network = self.network.lock().await;
        network
            .short_code_client(Arc::clone(&self.app))
            .await
            .map_err(map_short_code_error)
    }

    /// A fresh friend invite and the client that publishes it under the
    /// friend codes, taken under the `network` lock.
    async fn friend_code_publication(
        &self,
    ) -> Result<(FriendInvite, AccountShortCodeClient), DesktopStateError> {
        self.require_ready_account().await?;
        let now = now_ms();
        let mut network = self.network.lock().await;
        network
            .friend_code_publication(Arc::clone(&self.app), now)
            .await
            .map_err(map_short_code_error)
    }

    /// A bot's add codes: the permanent lookup code and the 24 hour short
    /// code, both published under the bot-add subject.
    pub async fn bot_add_code(
        &self,
        policy: hub_core::bot_add::BotAddPolicy,
    ) -> Result<BotAddCodeDto, DesktopStateError> {
        let (invite, client) = self.friend_code_publication().await?;
        let code = client
            .bot_add_code(&invite, policy, now_ms())
            .await
            .map_err(map_short_code_client_error)?;
        Ok(BotAddCodeDto {
            permanent: code.permanent.encode(),
            short: code.short.display(),
            short_expires_at_ms: code.short_expires_at_ms,
            policy: code.policy.as_str().to_owned(),
        })
    }

    /// Resolves a bot add code, reaches the bot and reads its card. Nothing
    /// is added here.
    pub async fn bot_add_preview(
        &self,
        code: String,
    ) -> Result<BotAddPreviewDto, DesktopStateError> {
        let code = code.trim().to_owned();
        let client = self.short_code_client().await?;
        let now = now_ms();
        let invite = match client.resolve(&code, now).await {
            Ok(ResolvedShortCode::BotAdd { invite, .. }) => invite,
            Ok(_) => return Err(DesktopStateError::CodeWrongKind),
            Err(error) => return Err(map_short_code_client_error(error)),
        };
        let bot = invite
            .discovery()
            .map_err(|_| DesktopStateError::CodeMalformed)?
            .account_id;
        let endpoint = {
            self.open_network_content().await;
            let mut network = self.network.lock().await;
            network
                .account_endpoint(Arc::clone(&self.app))
                .await
                .map_err(map_short_code_error)?
        };
        let local = self
            .event_account_id()
            .ok_or(DesktopStateError::FriendNetworkUnavailable)?;
        let imported =
            hub_app::import_friend_invite_on_endpoint(&self.app, &endpoint, local, &invite)
                .await
                .map_err(|_| DesktopStateError::FriendNetworkUnavailable)?;
        let card = imported.imported().card();
        let address = hub_net::endpoint_addr_from_device_route(
            card.unsigned.iroh_endpoint_id,
            card.unsigned.route.as_ref(),
        )
        .map_err(|_| DesktopStateError::FriendNetworkUnavailable)?;
        let mut request_id = [0_u8; 16];
        OsEntropy
            .fill(&mut request_id)
            .map_err(|_| DesktopStateError::ShortCodeFailed)?;
        let response = hub_net::protocols::bot_add::preview(
            &endpoint,
            address.clone(),
            BotAddPreviewRequest {
                version: WireVersion::new(),
                request_id,
                bot,
                requester: local,
                code: BoundedString::new(code.clone())
                    .map_err(|_| DesktopStateError::CodeMalformed)?,
                ext: OpaqueExtensions::default(),
            },
        )
        .await
        .map_err(|_| DesktopStateError::BotAddUnavailable)?;
        let commands = response
            .commands
            .as_slice()
            .iter()
            .map(|command| BotAddCommandDto {
                name: command.name.as_str().to_owned(),
                description: command.description.as_str().to_owned(),
            })
            .collect();
        let preview = BotAddPreviewDto {
            bot: encode_id(bot.as_bytes()),
            name: response.name.as_str().to_owned(),
            about: response
                .about
                .as_ref()
                .map(|about| about.as_str().to_owned()),
            avatar_png: response
                .avatar
                .as_ref()
                .map(|avatar| data_encoding::BASE64.encode(avatar.as_slice())),
            automated: response.automated,
            commands,
            policy: response.policy.as_str().to_owned(),
        };
        *self
            .bot_add_preview
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(BotAddPreview {
            code,
            bot,
            address,
            at: Instant::now(),
        });
        Ok(preview)
    }

    /// Sends the confirmed add request: a fresh targeted invite for `space_id`
    /// and a signed request to the bot. The bot verifies the requester's
    /// right on its own synced copy before it stays.
    pub async fn bot_add_request(
        &self,
        code: String,
        space_id: String,
        mode: String,
        expected_bot: String,
    ) -> Result<BotAddOutcomeDto, DesktopStateError> {
        let mode = match mode.as_str() {
            "standard" => BotAddMode::Standard,
            "mirror" => BotAddMode::Mirror,
            _ => return Err(DesktopStateError::BotAddInvalidMode),
        };
        let code = code.trim().to_owned();
        let expected = parse_scoped_account_id(&expected_bot)?;
        let cached = {
            let cache = self
                .bot_add_preview
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            cache
                .as_ref()
                .filter(|preview| {
                    preview.code == code
                        && preview.bot == expected
                        && preview.at.elapsed() < BOT_ADD_PREVIEW_TTL
                })
                .map(|preview| BotAddPreview {
                    code: preview.code.clone(),
                    bot: preview.bot,
                    address: preview.address.clone(),
                    at: preview.at,
                })
        };
        let preview = match cached {
            Some(preview) => preview,
            None => {
                let card = self.bot_add_preview(code.clone()).await?;
                if card.bot != expected_bot {
                    return Err(DesktopStateError::CodeTargetChanged);
                }
                let cache = self
                    .bot_add_preview
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let Some(preview) = cache.as_ref() else {
                    return Err(DesktopStateError::BotAddUnavailable);
                };
                BotAddPreview {
                    code: preview.code.clone(),
                    bot: preview.bot,
                    address: preview.address.clone(),
                    at: preview.at,
                }
            }
        };
        let bot = encode_id(preview.bot.as_bytes());
        let room = parse_scoped_room_id(&space_id)?;
        // The same targeted invite the app would make for a person: a group's
        // goes through the group's own rules (an invite that waits for an
        // admin's approval is not sent; the admin approves it as any other).
        let (link, invite_operation_id) = if self.app.scoped_rooms().group_info(room).is_ok() {
            let invitation = self.scoped_group_invite(space_id.clone(), bot).await?;
            if invitation.pending_approval {
                return Err(DesktopStateError::BotAddPendingApproval);
            }
            (
                invitation
                    .link_text
                    .ok_or(DesktopStateError::BotAddUnavailable)?,
                invitation.operation_id,
            )
        } else {
            let invite = self
                .scoped_create_invite_link(space_id.clone(), bot)
                .await?;
            (invite.link_text, Some(invite.invite_operation_id))
        };
        let local = self
            .event_account_id()
            .ok_or(DesktopStateError::FriendNetworkUnavailable)?;
        let now = now_ms();
        let device = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?
            .0;
        let identity = device.identity();
        let unsigned = BotAddRequestUnsigned {
            version: WireVersion::new(),
            request_id: {
                let mut id = [0_u8; 16];
                OsEntropy
                    .fill(&mut id)
                    .map_err(|_| DesktopStateError::ShortCodeFailed)?;
                id
            },
            bot: preview.bot,
            requester: local,
            requester_device_id: identity.device_id(),
            requester_device_generation: identity.device_generation(),
            requester_public_key: device.signing_device().signing_key().public_key(),
            room_id: room,
            invite: BoundedString::new(link).map_err(|_| DesktopStateError::ShortCodeFailed)?,
            mode,
            code: BoundedString::new(code).map_err(|_| DesktopStateError::CodeMalformed)?,
            issued_at_ms: now,
            ext: OpaqueExtensions::default(),
        };
        let request = device
            .signing_device()
            .sign_bot_add_request(unsigned)
            .map_err(|_| DesktopStateError::ShortCodeFailed)?;
        drop(device);
        let endpoint = {
            self.open_network_content().await;
            let mut network = self.network.lock().await;
            network
                .account_endpoint(Arc::clone(&self.app))
                .await
                .map_err(map_short_code_error)?
        };
        let answer = hub_net::protocols::bot_add::add(&endpoint, preview.address, request).await;
        if let Err(error) = &answer {
            tracing::warn!(?error, "bot add: the bot gave no answer");
        }
        // No answer (a timeout, a dropped link) may still be a bot that joined:
        // this device's own copy of the room says so before anything is undone.
        let bot_is_member = answer.is_err()
            && self
                .app
                .scoped_rooms()
                .is_member(room, preview.bot)
                .unwrap_or(false);
        let settled = bot_add_settled(
            answer.as_ref().ok().map(|answer| answer.outcome),
            bot_is_member,
        );
        if bot_add_invite_should_end(settled)
            && let Some(invite_operation_id) = invite_operation_id
        {
            // The bot did not take the invite: it stops standing.
            if let Err(error) = self
                .scoped_cancel_invite(space_id, invite_operation_id)
                .await
            {
                tracing::warn!(?error, "bot add: the refused invite stays until it expires");
            }
        }
        match (answer, settled) {
            (Ok(answer), _) => Ok(BotAddOutcomeDto {
                outcome: answer.outcome.as_str().to_owned(),
                detail: answer.detail.as_str().to_owned(),
            }),
            (Err(_), Some(outcome)) => Ok(BotAddOutcomeDto {
                outcome: outcome.as_str().to_owned(),
                detail: outcome.as_str().to_owned(),
            }),
            (Err(_), None) => Err(DesktopStateError::BotAddUnavailable),
        }
    }

    /// The short friend code, made and published when there is none with
    /// enough of its day left, with a fresh friend invite published under
    /// it every time.
    pub async fn friend_short_code(&self) -> Result<FriendShortCodeResponse, DesktopStateError> {
        let (invite, client) = self.friend_code_publication().await?;
        let code = client
            .friend_code(&invite, now_ms())
            .await
            .map_err(map_short_code_client_error)?;
        Ok(FriendShortCodeResponse {
            code: code.display(),
        })
    }

    /// A new short friend code; the old one stops resolving once the relay
    /// lets it lapse.
    pub async fn rotate_friend_short_code(
        &self,
    ) -> Result<FriendShortCodeResponse, DesktopStateError> {
        let (invite, client) = self.friend_code_publication().await?;
        let code = client
            .rotate_friend_code(&invite, now_ms())
            .await
            .map_err(map_short_code_client_error)?;
        Ok(FriendShortCodeResponse {
            code: code.display(),
        })
    }

    /// The permanent friend code, created and published the first time,
    /// with a fresh friend invite published under it every time.
    pub async fn permanent_friend_code(
        &self,
    ) -> Result<PermanentFriendCodeResponse, DesktopStateError> {
        let (invite, client) = self.friend_code_publication().await?;
        let code = client
            .permanent_friend_code(&invite, now_ms())
            .await
            .map_err(map_short_code_client_error)?;
        Ok(PermanentFriendCodeResponse {
            code: code.encode(),
        })
    }

    /// A new permanent friend code; the old one stops resolving once the
    /// relay lets it lapse.
    pub async fn rotate_permanent_friend_code(
        &self,
    ) -> Result<PermanentFriendCodeResponse, DesktopStateError> {
        let (invite, client) = self.friend_code_publication().await?;
        let code = client
            .rotate_permanent_friend_code(&invite, now_ms())
            .await
            .map_err(map_short_code_client_error)?;
        Ok(PermanentFriendCodeResponse {
            code: code.encode(),
        })
    }

    /// A Space code for `space_id`: an invite of `target_account_id` when
    /// given, which expires with the invite, else a new join link of seven
    /// days, which the code lives as long as. Cancelling the invite, revoking
    /// the link or revoking the code stops it.
    pub async fn create_space_short_code(
        &self,
        space_id: String,
        target_account_id: Option<String>,
        short_lifetime: Option<String>,
    ) -> Result<SpaceShortCodeDto, DesktopStateError> {
        let short_lifetime = parse_short_lifetime(short_lifetime.as_deref())?;
        let issued_at = now_ms();
        let targeted = target_account_id.is_some();
        let link_text = match target_account_id {
            Some(target_account_id) => {
                self.scoped_create_invite_link(space_id, target_account_id)
                    .await?
                    .link_text
            }
            None => {
                self.scoped_create_join_link(
                    space_id,
                    Some(SPACE_JOIN_CODE_LIFETIME_MS),
                    None,
                    false,
                )
                .await?
                .link_text
            }
        };
        let lifetime_ms = if targeted {
            ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS
        } else {
            SPACE_JOIN_CODE_LIFETIME_MS
        };
        let expires_at_ms = issued_at
            .checked_add(lifetime_ms)
            .ok_or(DesktopStateError::ShortCodeFailed)?;
        let client = self.short_code_client().await?;
        let code = client
            .create_space_code(&link_text, Some(expires_at_ms), short_lifetime, now_ms())
            .await
            .map_err(map_short_code_client_error)?;
        Ok(space_short_code_dto(code))
    }

    /// The Space code of `space_id`'s join link `link_operation_id`, one this
    /// device created and which still admits: the kept one, else a new one.
    /// It lives as long as the link: its own expiry, else until the link or
    /// the code is revoked.
    pub async fn space_join_link_code(
        &self,
        space_id: String,
        link_operation_id: String,
        short_lifetime: Option<String>,
    ) -> Result<SpaceShortCodeDto, DesktopStateError> {
        let short_lifetime = parse_short_lifetime(short_lifetime.as_deref())?;
        let room_id = parse_scoped_room_id(&space_id)?;
        let operation_id = super::scoped_spaces::parse_scoped_operation_id(&link_operation_id)?;
        let link_text = self
            .scoped_join_link_text(space_id, link_operation_id)
            .await?
            .link_text;
        let now = now_ms();
        let expires_at_ms = self
            .app
            .scoped_rooms()
            .join_links(room_id, now)
            .map_err(super::scoped_space_settings::map_scoped_join_link_create_error)?
            .into_iter()
            .find(|link| link.link_operation_id == operation_id)
            .ok_or(DesktopStateError::ShortCodeFailed)?
            .expires_at_ms;
        let client = self.short_code_client().await?;
        let code = client
            .create_space_code(&link_text, expires_at_ms, short_lifetime, now)
            .await
            .map_err(map_short_code_client_error)?;
        Ok(space_short_code_dto(code))
    }

    /// A new short code for the Space code `code`, living `short_lifetime`
    /// (null: as the old one did): the old short code stops resolving once its
    /// retirement is written (started at once). The lookup code and the full
    /// link stay as they were.
    pub async fn rotate_space_short_code(
        &self,
        code: String,
        short_lifetime: Option<String>,
    ) -> Result<SpaceShortCodeDto, DesktopStateError> {
        let short_lifetime = parse_short_lifetime(short_lifetime.as_deref())?;
        let code = PermanentCode::parse(&code).map_err(|_| DesktopStateError::CodeMalformed)?;
        let client = self.short_code_client().await?;
        let code = client
            .rotate_space_short_code(&code, short_lifetime, now_ms())
            .await
            .map_err(map_short_code_client_error)?;
        Ok(space_short_code_dto(code))
    }

    /// The live Space codes this device shares for `space_id`.
    pub fn space_short_codes(
        &self,
        space_id: String,
    ) -> Result<SpaceShortCodesResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let codes = self
            .app
            .short_codes()
            .space_codes(room_id, now_ms())
            .map_err(map_short_code_use_error)?;
        Ok(SpaceShortCodesResponse {
            codes: codes.into_iter().map(space_short_code_dto).collect(),
        })
    }

    /// Stops sharing the Space code `code` and retires it: once the
    /// retirement is written (started at once while the network runs, else at
    /// the republisher's next pass) the code reads as not found. The invite or
    /// join link it stands for is revoked in the Space in the same call, so a
    /// joiner still holding the code's old resolution is refused by the
    /// Space's own admission check instead of joining.
    pub async fn revoke_space_short_code(
        &self,
        code: String,
    ) -> Result<RevokeSpaceShortCodeResponse, DesktopStateError> {
        let code = PermanentCode::parse(&code).map_err(|_| DesktopStateError::CodeMalformed)?;
        let now = now_ms();
        let Some(shared) = self
            .app
            .short_codes()
            .space_code(&code, now)
            .map_err(map_short_code_use_error)?
        else {
            return Ok(RevokeSpaceShortCodeResponse { revoked: false });
        };
        let space_id = encode_id(shared.room_id.as_bytes());
        let outcome = if let Some(invite_operation_id) = shared.invite_operation_id {
            self.scoped_cancel_invite(space_id, encode_id(invite_operation_id.as_bytes()))
                .await
                .map(|_| ())
        } else if let Some(link_operation_id) = shared.join_link_operation_id {
            self.scoped_revoke_join_link(space_id, encode_id(link_operation_id.as_bytes()))
                .await
                .map(|_| ())
        } else {
            // No underlying record to revoke: only the code itself goes.
            self.app
                .short_codes()
                .revoke_space_code(&code)
                .map_err(map_short_code_use_error)?;
            self.retire_forgotten_codes().await;
            Ok(())
        };
        if let Err(error) = outcome {
            // The target may be gone already (revoked on another device): the code still stops
            // being shared here, and the target's own error is the one the person sees.
            if let Err(forget_error) = self.app.short_codes().revoke_space_code(&code) {
                tracing::warn!(?forget_error, "the unrevoked Space code was not forgotten");
            }
            self.retire_forgotten_codes().await;
            return Err(error);
        }
        Ok(RevokeSpaceShortCodeResponse { revoked: true })
    }

    /// Starts writing the retirement of the Space codes just forgotten,
    /// through the running network; without it the republisher writes them
    /// at its next pass. The caller does not wait for it: a relay that rate
    /// limits the write keeps it in line for minutes
    /// (`hub_net::short_code_registry::RATE_LIMIT_PATIENCE`), and a cancelled
    /// invite or a revoked code must not hold its command that long.
    pub(super) async fn retire_forgotten_codes(&self) {
        let Ok(client) = self.short_code_client().await else {
            return;
        };
        let now = now_ms();
        crate::crash_capture::spawn_logged(async move {
            if let Err(error) = client.retire_pending(now).await {
                tracing::warn!(?error, "short codes: forgotten codes were not retired yet");
            }
        });
    }

    async fn resolve_code(&self, code: &str) -> Result<ResolvedShortCode, DesktopStateError> {
        let client = self.short_code_client().await?;
        client
            .resolve(code, now_ms())
            .await
            .map_err(map_short_code_client_error)
    }

    /// What the code `code` stands for, without acting on it: the preview a
    /// request or join by code first shows.
    pub async fn resolve_short_code(
        &self,
        code: String,
    ) -> Result<ResolvedShortCodeResponse, DesktopStateError> {
        Ok(match self.resolve_code(&code).await? {
            ResolvedShortCode::FriendInvite {
                invite,
                display_name,
                request_work_bits,
            } => {
                let account = friend_invite_account(&invite)?;
                self.friend_code_previews.lock_unpoisoned().remember(
                    &code,
                    account,
                    (invite, request_work_bits, display_name.clone()),
                    Instant::now(),
                );
                ResolvedShortCodeResponse::Friend {
                    account_id: encode_id(account.as_bytes()),
                    display_name,
                    request_needs_work: request_work_bits > 0,
                }
            }
            ResolvedShortCode::SpaceInvite { link_text } => {
                ResolvedShortCodeResponse::SpaceInvite {
                    space_id: encode_id(room_of_link(&link_text)?.as_bytes()),
                }
            }
            ResolvedShortCode::SpaceJoin { link_text } => ResolvedShortCodeResponse::SpaceJoin {
                space_id: encode_id(room_of_link(&link_text)?.as_bytes()),
            },
            // A bot add code is read by the "Add a bot" dialog, which shows the
            // bot's card before anything is sent; the generic join/friend
            // flows never act on one.
            ResolvedShortCode::BotAdd { .. } => return Err(DesktopStateError::CodeWrongKind),
        })
    }

    /// Sends a friend request to the account whose friend code `code` names
    /// -- a short or a permanent one -- as its friend invite would, once the
    /// code still stands for `expected_account_id`, the account its preview
    /// showed: the preview's own resolution while it is kept
    /// ([`FriendCodePreviews`]), else a fresh lookup. Refused
    /// `code_wrong_kind` for a Space code and `code_target_changed` for
    /// another account.
    pub async fn request_friend_by_code(
        &self,
        code: String,
        display_name: String,
        expected_account_id: String,
    ) -> Result<FriendControlResponse, DesktopStateError> {
        let display_name = parse_friend_display_name(display_name)?;
        let expected = parse_scoped_account_id(&expected_account_id)?;
        let (invite, request_work_bits, peer_name) = previewed_or_resolved(
            &self.friend_code_previews,
            &code,
            expected,
            Instant::now(),
            async {
                let ResolvedShortCode::FriendInvite {
                    invite,
                    request_work_bits,
                    display_name,
                } = self.resolve_code(&code).await?
                else {
                    return Err(DesktopStateError::CodeWrongKind);
                };
                Ok((
                    friend_invite_account(&invite)?,
                    (invite, request_work_bits, display_name),
                ))
            },
        )
        .await?;
        self.request_friend_with_invite(invite, display_name, request_work_bits, peer_name)
            .await
    }

    /// Sends a friend request to `account_id`, a member of `space_id`,
    /// through the friend invite the member's device hands out over the
    /// Space session (R-FRIEND-1); the receiver counts it as a request from a
    /// Space it shares. Refused `member_unreachable`,
    /// `member_invite_timeout`, `member_friend_requests_refused`,
    /// `member_invite_busy` or `member_friend_code_unavailable` by what kept
    /// the member's invite away. The response's `delivery_path` tells a
    /// request that reached the member or its mailbox from one still queued
    /// on this device (`deferred`, `direct_only`, `retry_later`).
    pub async fn request_friend_from_space(
        &self,
        space_id: String,
        account_id: String,
        display_name: String,
    ) -> Result<FriendControlResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let display_name = parse_friend_display_name(display_name)?;
        let client = self.short_code_client().await?;
        let member = client
            .member_friend_invite(room_id, account_id, now_ms())
            .await
            .map_err(map_short_code_client_error)?;
        self.request_friend_with_invite(member.invite, display_name, member.request_work_bits, None)
            .await
    }

    /// Joins the Space the Space code `code` names, once it still names
    /// `expected_space_id`, the Space its preview showed: at once through an
    /// invite, or as a request the Space may hold for approval through a
    /// join link, which alone carries `display_name` and `note`. Refused
    /// `code_wrong_kind` for a friend code and `code_target_changed` for
    /// another Space; a name or note no request could carry is refused
    /// `scoped_invalid_input` before the code is looked up.
    pub async fn join_space_by_code(
        &self,
        code: String,
        display_name: Option<String>,
        note: Option<String>,
        expected_space_id: String,
    ) -> Result<ScopedRedeemJoinLinkResponse, DesktopStateError> {
        let expected = parse_scoped_room_id(&expected_space_id)?;
        check_join_text(display_name.as_deref(), note.as_deref())?;
        let (link_text, is_invite) = match self.resolve_code(&code).await? {
            ResolvedShortCode::FriendInvite { .. } | ResolvedShortCode::BotAdd { .. } => {
                return Err(DesktopStateError::CodeWrongKind);
            }
            ResolvedShortCode::SpaceInvite { link_text } => (link_text, true),
            ResolvedShortCode::SpaceJoin { link_text } => (link_text, false),
        };
        if room_of_link(&link_text)? != expected {
            return Err(DesktopStateError::CodeTargetChanged);
        }
        if is_invite {
            let joined = self.scoped_redeem_invite_link(link_text).await?;
            Ok(ScopedRedeemJoinLinkResponse::Joined {
                space_id: joined.space_id,
            })
        } else {
            self.scoped_redeem_join_link(link_text, display_name, note)
                .await
        }
    }
}

/// The Space a resolved invite or join link names.
fn room_of_link(link_text: &str) -> Result<RoomId, DesktopStateError> {
    if let Ok(link) = hub_app::ScopedInviteLink::parse(link_text) {
        return Ok(link.room_id());
    }
    Ok(hub_app::ScopedJoinLink::parse(link_text)
        .map_err(|_| DesktopStateError::ShortCodeFailed)?
        .room_id())
}

impl std::fmt::Debug for FriendShortCodeResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A code is a bearer secret.
        formatter
            .debug_struct("FriendShortCodeResponse")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PermanentFriendCodeResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A code is a bearer secret.
        formatter
            .debug_struct("PermanentFriendCodeResponse")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for CurrentFriendShortCodeResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A code is a bearer secret.
        formatter
            .debug_struct("CurrentFriendShortCodeResponse")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SpaceShortCodeDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A code is a bearer secret.
        formatter
            .debug_struct("SpaceShortCodeDto")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod member_and_preview_tests {
    use super::*;

    fn ipc_code(error: AccountShortCodeError) -> String {
        let error = crate::command_error::CommandError::from(map_short_code_client_error(error));
        serde_json::to_value(error).unwrap()["code"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Report B: each reason a member's friend invite stays away reaches
    /// the webview as its own code, never one catch-all.
    #[test]
    fn each_member_invite_failure_has_its_own_ipc_code() {
        let codes = [
            AccountShortCodeError::MemberUnreachable,
            AccountShortCodeError::MemberInviteTimedOut,
            AccountShortCodeError::MemberRefusesRequests,
            AccountShortCodeError::MemberInviteBusy,
            AccountShortCodeError::MemberHasNoFriendCode,
        ]
        .map(ipc_code);
        assert_eq!(
            codes,
            [
                "member_unreachable",
                "member_invite_timeout",
                "member_friend_requests_refused",
                "member_invite_busy",
                "member_friend_code_unavailable",
            ]
        );
    }

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    /// A resolver that counts its lookups and answers `account`.
    async fn lookup(
        lookups: &std::sync::atomic::AtomicUsize,
        account: AccountId,
    ) -> Result<(AccountId, u8), DesktopStateError> {
        lookups.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok((account, 7))
    }

    #[tokio::test]
    async fn a_preview_keeps_the_name_bound_to_the_expected_account() {
        let previews = Mutex::new(FriendCodePreviews::default());
        let now = Instant::now();
        previews
            .lock()
            .unwrap()
            .remember("4XH2K-9MQ7R", account(1), (3_u8, "Aiko"), now);
        let result = previewed_or_resolved(&previews, "4XH2K-9MQ7R", account(1), now, async {
            Err(DesktopStateError::CodeWrongKind)
        })
        .await;
        assert_eq!(result.unwrap(), (3, "Aiko"));
    }

    /// Report B: Send after a preview takes the preview's resolution, with
    /// no second lookup, for the code as typed (spaces around it aside).
    #[tokio::test]
    async fn a_request_after_its_preview_does_not_look_the_code_up_again() {
        let previews = Mutex::new(FriendCodePreviews::default());
        let lookups = std::sync::atomic::AtomicUsize::new(0);
        let now = Instant::now();
        previews
            .lock()
            .unwrap()
            .remember("4XH2K-9MQ7R", account(1), 3_u8, now);
        let sent = previewed_or_resolved(
            &previews,
            " 4XH2K-9MQ7R ",
            account(1),
            now + Duration::from_secs(30),
            lookup(&lookups, account(1)),
        )
        .await;
        assert_eq!(sent.unwrap(), 3);
        assert_eq!(lookups.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// Report B: the preview stands in only for the account it showed and
    /// only for [`FRIEND_CODE_PREVIEW_TTL`]; every other request looks the
    /// code up again, and a code that now names another account is still
    /// refused `code_target_changed`.
    #[tokio::test]
    async fn a_request_the_preview_does_not_cover_looks_up_and_keeps_the_target_check() {
        let previews = Mutex::new(FriendCodePreviews::default());
        let lookups = std::sync::atomic::AtomicUsize::new(0);
        let now = Instant::now();
        previews
            .lock()
            .unwrap()
            .remember("4XH2K-9MQ7R", account(1), 3_u8, now);
        // Another expected account than the preview showed: looked up.
        let other = previewed_or_resolved(
            &previews,
            "4XH2K-9MQ7R",
            account(2),
            now,
            lookup(&lookups, account(1)),
        )
        .await;
        assert!(matches!(other, Err(DesktopStateError::CodeTargetChanged)));
        // An expired preview whose code now names another account: refused.
        let expired = previewed_or_resolved(
            &previews,
            "4XH2K-9MQ7R",
            account(1),
            now + FRIEND_CODE_PREVIEW_TTL,
            lookup(&lookups, account(2)),
        )
        .await;
        assert!(matches!(expired, Err(DesktopStateError::CodeTargetChanged)));
        // Another code: looked up, sent when it still names the account.
        let fresh = previewed_or_resolved(
            &previews,
            "7RQM9-K2HX4",
            account(1),
            now,
            lookup(&lookups, account(1)),
        )
        .await;
        assert_eq!(fresh.unwrap(), 7);
        assert_eq!(lookups.load(std::sync::atomic::Ordering::SeqCst), 3);
    }
}

#[cfg(all(test, windows))]
mod tests {
    /// A refused or unanswered add never leaves the bot's invite standing.
    #[test]
    fn an_unanswered_add_of_a_bot_that_joined_is_a_join() {
        use hub_core::bot_add::BotAddOutcome;
        let settled = super::bot_add_settled(None, true);
        assert_eq!(settled, Some(BotAddOutcome::Joined));
        assert!(!super::bot_add_invite_should_end(settled));
        // Without the membership, nothing settled: the invite ends.
        assert_eq!(super::bot_add_settled(None, false), None);
        // The bot's own answer always wins.
        assert_eq!(
            super::bot_add_settled(Some(BotAddOutcome::NotAllowed), true),
            Some(BotAddOutcome::NotAllowed)
        );
    }

    #[test]
    fn a_refused_add_cancels_its_invite() {
        use hub_core::bot_add::BotAddOutcome;
        assert!(super::bot_add_invite_should_end(None));
        for value in 0..=11 {
            let outcome = BotAddOutcome::from_u8(value).unwrap();
            assert_eq!(
                super::bot_add_invite_should_end(Some(outcome)),
                !matches!(
                    outcome,
                    BotAddOutcome::Joined | BotAddOutcome::AlreadyMember
                ),
                "{outcome:?}"
            );
        }
    }

    use super::*;
    use crate::state::ScopedErrorKind;

    #[tokio::test]
    async fn current_friend_code_peek_refuses_without_a_ready_account() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert!(matches!(
            state.current_friend_short_code().await,
            Err(DesktopStateError::FriendNetworkUnavailable)
        ));
        assert!(!directory.path().join("short-codes.v1").exists());
    }

    #[tokio::test]
    async fn current_friend_code_peek_is_local_nullable_account_bound_and_does_not_create_a_book() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let super::super::StartupAccount::Ready(identity) = state.ready_account().unwrap() else {
            panic!("ready account");
        };
        let _held_network = state.network.lock().await;
        for _ in 0..2 {
            let response = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                state.current_friend_short_code(),
            )
            .await
            .expect("a local peek never waits for the network")
            .unwrap();
            let response = serde_json::to_value(response).unwrap();
            assert_eq!(
                response,
                serde_json::json!({"accountId": encode_id(identity.account_id().as_bytes()), "code": null})
            );
        }
        assert!(!directory.path().join("short-codes.v1").exists());
        assert_eq!(
            state
                .app
                .short_codes()
                .current_friend_code(now_ms())
                .unwrap(),
            None
        );
    }

    /// NET-5 (never-brick): an unreadable book is kept aside, never deleted, and short codes
    /// work again instead of failing every call.
    #[tokio::test]
    async fn current_friend_code_peek_keeps_an_unreadable_book_aside_and_works_again() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("short-codes.v1");
        let old = b"unreadable existing short code book";
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        drop(state);
        std::fs::write(&path, old).unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert!(state.current_friend_short_code().await.is_ok());
        assert_eq!(
            std::fs::read(directory.path().join("short-codes.v1.damaged")).unwrap(),
            old
        );
    }

    /// A revoked Space code also revokes the join link it stands for: the Space's own admission
    /// then refuses a joiner that kept the code's old resolution, and a fresh resolution reads
    /// as not found once the retirement is written.
    #[tokio::test]
    async fn revoking_a_space_code_revokes_its_link_and_stops_a_cached_resolution() {
        use hub_net::short_code_registry::MemoryShortCodeRegistry;
        use tokio::time::timeout;

        use crate::network::DesktopNetworkConfig;

        async fn step<T>(name: &str, future: impl std::future::Future<Output = T>) -> T {
            timeout(std::time::Duration::from_secs(90), future)
                .await
                .unwrap_or_else(|_| panic!("{name} did not end within 90 s"))
        }

        let owner_directory = tempfile::tempdir().unwrap();
        let owner = DesktopState::open_with_network(
            Some(owner_directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap();
        owner.create_account().await.unwrap();
        step("owner network", owner.start_network()).await.unwrap();
        let registry: Arc<dyn hub_net::short_code_registry::ShortCodeRegistry> =
            Arc::new(MemoryShortCodeRegistry::default());
        owner.app.short_codes().use_registry(Arc::clone(&registry));

        let created = step(
            "create Space",
            owner.scoped_create_space("Revocable Space".to_owned()),
        )
        .await
        .unwrap();
        let space_id = serde_json::to_value(created).unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        step(
            "open join policy",
            owner.scoped_set_join_policy(space_id.clone(), "open".to_owned()),
        )
        .await
        .unwrap();
        let join = step(
            "create join link",
            owner.scoped_create_join_link(space_id.clone(), None, None, false),
        )
        .await
        .unwrap();
        let join = serde_json::to_value(join).unwrap();
        let link_text = join["linkText"].as_str().unwrap().to_owned();
        let link_operation_id = join["linkOperationId"].as_str().unwrap().to_owned();
        let code = step(
            "create code",
            owner.space_join_link_code(space_id.clone(), link_operation_id.clone(), None),
        )
        .await
        .unwrap();

        let joiner_directory = tempfile::tempdir().unwrap();
        let joiner = DesktopState::open_with_network(
            Some(joiner_directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap();
        joiner.create_account().await.unwrap();
        step("joiner network", joiner.start_network())
            .await
            .unwrap();
        joiner.app.short_codes().use_registry(Arc::clone(&registry));
        // The joiner sees the code before the revoke: this is the resolution it keeps.
        assert!(matches!(
            step(
                "resolve before revoke",
                joiner.resolve_short_code(code.code.clone()),
            )
            .await
            .unwrap(),
            ResolvedShortCodeResponse::SpaceJoin { .. }
        ));

        assert!(
            step(
                "revoke code",
                owner.revoke_space_short_code(code.code.clone()),
            )
            .await
            .unwrap()
            .revoked
        );
        let links = step("list links", owner.scoped_join_links(space_id.clone()))
            .await
            .unwrap();
        let links = serde_json::to_value(links).unwrap();
        assert!(
            links["links"]
                .as_array()
                .unwrap()
                .iter()
                .all(|link| link["linkOperationId"] != link_operation_id),
            "the revoked code's link is still listed: {links}"
        );

        // The cached resolution names the now-revoked link; the Space's admission refuses it.
        assert!(matches!(
            step(
                "cached join",
                joiner.scoped_redeem_join_link(link_text, Some("Bob".to_owned()), None),
            )
            .await,
            Err(DesktopStateError::Scoped(
                ScopedErrorKind::JoinLinkUnavailable
            ))
        ));

        // Once the retirement is written, a fresh joiner does not find the code at all.
        step(
            "retire",
            owner
                .short_code_client()
                .await
                .unwrap()
                .retire_pending(now_ms()),
        )
        .await
        .unwrap();
        assert!(matches!(
            step(
                "fresh join",
                joiner.join_space_by_code(
                    code.code.clone(),
                    Some("Bob".to_owned()),
                    None,
                    space_id.clone(),
                ),
            )
            .await,
            Err(DesktopStateError::CodeNotFound)
        ));

        step("owner shutdown", owner.shutdown_network()).await;
        step("joiner shutdown", joiner.shutdown_network()).await;
    }
}
