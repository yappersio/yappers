//! Scoped-room desktop commands' state methods for categories/channel
//! ordering, message search, the Space avatar, and approval joins (ADR 0055
//! plan slice S7b1b): their own DTOs and error mapping, beside
//! `scoped_spaces.rs`'s own S7b1a methods rather than folding into that
//! file. Reuses that file's id parsers, message DTO and
//! `ScopedRoomError`/`ScopedProjectionError` mapping
//! (`super::scoped_spaces::{…}`, `pub(super)` there for exactly this reuse)
//! rather than duplicating them; this file adds its own mapping only for
//! the hub-app error types S7b1a never surfaced (`ScopedJoinRequestError`,
//! `ScopedMessageSearchError`, `ScopedJoinLinkError`,
//! `ScopedJoinLinkCreateError`/`ScopedJoinLinkRedemptionError`,
//! `ScopedSpaceAvatarFetchError`, plus this file's own two network error
//! enums in `network/scoped.rs`). Like `scoped_spaces.rs`, every response
//! here is flat and carries no room revision -- the scoped protocol has
//! none (see the plan doc's "no scoped analogue, by design").
//!
//! One response type, [`ScopedOperationResponse`], is shared by every
//! mutation below whose only interesting result is the operation id it
//! authored (`rename_category`, `archive_category`, `move_channel`,
//! `set_space_avatar`, `clear_space_avatar`, `set_join_policy`, and ADR 0055
//! plan slice S41d's `update_channel`, `delete_channel`, `rename_space` and
//! `delete_space`) -- the same
//! reuse [`super::scoped_spaces::ScopedMessageSentResponse`] already gives
//! both `scoped_send_message` and `scoped_edit_message`, extended here to
//! every command that shape fits rather than minted fresh per command.

use std::sync::{Arc, atomic::Ordering};

use hub_app::{
    ScopedChannelNeighbors, ScopedJoinLink, ScopedJoinLinkCreateError, ScopedJoinLinkError,
    ScopedJoinLinkOptions, ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError,
    ScopedJoinLinkSummary, ScopedJoinRequestError, ScopedJoinRequestSummary,
    ScopedMessageSearchCursor, ScopedMessageSearchError, ScopedSpaceAvatarFetchError,
    ScopedSpaceAvatarImage,
};
use hub_core::{
    ids::{RoomCategoryId, RoomId, RoomOperationId},
    limits::{ROOM_AVATAR_ENCODED_BYTES, ROOM_JOIN_LINK_MAX_USES},
    room_permissions::RoomHistoryEntitlement,
    room_scoped_control::{RoomIconId, RoomScopedJoinPolicy},
};
use hub_store::RoomScopedHistoryChoice;
use serde::Serialize;

use crate::network::{
    DesktopScopedJoinLinkRedemptionNetworkError, DesktopScopedSpaceAvatarFetchNetworkError,
};

use super::scoped_spaces::{
    ScopedErrorKind, ScopedMessageDto, decode_hex_32, map_scoped_endpoint_hint_network_error,
    map_scoped_projection_error, map_scoped_room_error, parse_scoped_account_id,
    parse_scoped_channel_id, parse_scoped_icon_id, parse_scoped_operation_id, parse_scoped_room_id,
    scoped_invalid_input, scoped_message_dto, scoped_room_error_kind, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

/// Scratch directory, under the data directory, for scoped ciphertext between
/// encryption and blob-store import (ADR 0055 plan slice S7b1b): the
/// `staging_directory` that `ScopedRoomUseCases::set_space_avatar` takes, and
/// the folder a send's cleaned photo copies are written to. It sits beside
/// `content-blobs` so the import stays on one volume, and apart from the
/// legacy path's own staging so the two protocols never race over the same
/// files.
pub(super) const SCOPED_CONTENT_STAGING_DIRECTORY: &str = "scoped-content-staging";
// -- Response DTOs --
//
// Flat and explicit, matching `scoped_spaces.rs`'s own convention: no
// legacy fields, no room revision, fields left unmarked `pub` (private to
// this module -- an external caller only ever sees these through
// `Serialize`, the same way every `scoped_spaces.rs` response already
// works).

/// ADR 0061 (review G4): a move into a category and whether its sync was
/// made with it; `synced` is false when the mover lacks `manage_roles` or
/// the Space's rules refuse the sync, and the move stands alone.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedMoveAndSyncResponse {
    operation_id: String,
    synced: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedCreateCategoryResponse {
    category_id: String,
}

/// Shared by every mutation below whose only interesting result is the
/// operation id it authored -- see this module's own doc for why.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedOperationResponse {
    operation_id: String,
}

#[derive(Debug, Serialize)]
pub struct ScopedSpaceRelaysResponse {
    relays: Vec<String>,
    /// R7-4: how this device trusts these relays in privacy mode
    /// (`state/space_relay_trust.rs`).
    trust: super::space_relay_trust::ScopedSpaceRelayTrust,
}

impl ScopedSpaceRelaysResponse {
    pub(super) const fn new(
        relays: Vec<String>,
        trust: super::space_relay_trust::ScopedSpaceRelayTrust,
    ) -> Self {
        Self { relays, trust }
    }
}

impl ScopedOperationResponse {
    /// For `scoped_moderation.rs`'s kick, ban, unban and leave (ADR 0055 plan
    /// slice S36a), whose results share this shape.
    pub(super) fn new(operation_id: RoomOperationId) -> Self {
        Self {
            operation_id: encode_id(operation_id.as_bytes()),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedMessageSearchResponse {
    results: Vec<ScopedMessageDto>,
    next_cursor: Option<String>,
}

/// `image` is `None` when the Space has no avatar set at all -- distinct
/// from the avatar being set but not yet fetched to this device, which is a
/// `ScopedRoomError::SpaceAvatarNotDownloaded` error instead (see
/// `scoped_space_avatar_image`'s own doc). The frontend turns `data_base64`
/// into a `blob:` URL; the desktop CSP allows `blob:` but not `data:`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpaceAvatarImageResponse {
    pub(super) image: Option<ScopedSpaceAvatarImageDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopedSpaceAvatarImageDto {
    media_type: String,
    pixel_width: u16,
    pixel_height: u16,
    data_base64: String,
}

impl ScopedSpaceAvatarImageResponse {
    /// What the webview is handed: a clean re-encoding of the peer's image
    /// (`super::clean_images`), or no image when it does not decode.
    pub(crate) async fn into_clean(self) -> Self {
        let Some(encoded) = self.image.and_then(|image| {
            data_encoding::BASE64
                .decode(image.data_base64.as_bytes())
                .ok()
        }) else {
            return Self { image: None };
        };
        let image = super::clean_images::clean_photo(encoded)
            .await
            .and_then(|clean| {
                Some(ScopedSpaceAvatarImageDto {
                    media_type: clean.mime_type.to_owned(),
                    pixel_width: u16::try_from(clean.width).ok()?,
                    pixel_height: u16::try_from(clean.height).ok()?,
                    data_base64: data_encoding::BASE64.encode(&clean.bytes),
                })
            });
        Self { image }
    }
}

/// `fetched` is true both when this call actually downloaded the avatar
/// ciphertext and when this device already held it -- see
/// `scoped_fetch_space_avatar`'s own doc for why "already have it" is folded
/// into an ordinary success here rather than surfaced as an error.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedFetchSpaceAvatarResponse {
    pub(super) fetched: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedJoinPolicyResponse {
    policy: String,
}

/// ADR 0055 plan slice S35d, owner decision 55.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedHistoryPolicyResponse {
    policy: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedJoinLinkResponse {
    pub(super) link_text: String,
    pub(super) link_operation_id: String,
}

/// 6e E2 and E3: what this device asks of joins through its links now --
/// the work, in bits, and while surge mode sends them to approval, when it
/// ends -- and how many it admitted in the last hour.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedJoinGuardResponse {
    work_bits: u8,
    surge_until_ms: Option<u64>,
    recent_joins: u32,
}

/// 6e E1: a Space's join links, newest first.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedJoinLinksResponse {
    links: Vec<ScopedJoinLinkSummaryDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedJoinLinkSummaryDto {
    link_operation_id: String,
    creator_account_id: String,
    created_at_ms: u64,
    expires_at_ms: Option<u64>,
    max_uses: Option<u16>,
    uses: u32,
    requires_approval: bool,
    admits: bool,
    own: bool,
}

/// Mirrors [`ScopedJoinLinkRedemption`]'s own outcomes.
#[derive(Debug, Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ScopedRedeemJoinLinkResponse {
    Joined {
        space_id: String,
    },
    RequestPending {
        space_id: String,
    },
    /// #165: no member answered; the join is queued on this device and
    /// retried in the background.
    Queued {
        space_id: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedPendingJoinRequestsResponse {
    requests: Vec<ScopedJoinRequestSummaryDto>,
    /// US-08: new requests this device refused while the Space's book was
    /// full; each requester was told to retry later.
    refused_count: u64,
    /// When this device last refused one, `None` if never.
    last_refused_at_ms: Option<u64>,
}

/// #36: how many join requests wait in each Space whose requests the local
/// account decides; Spaces with none are left out.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedJoinRequestCountsResponse {
    counts: Vec<ScopedJoinRequestCountDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedJoinRequestCountDto {
    space_id: String,
    count: u32,
}

/// #35: the join requests this device sent and waits on (`waiting`) or the
/// Space refused (`declined`, shown until dismissed).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedPendingJoinsResponse {
    joins: Vec<ScopedPendingJoinDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedPendingJoinDto {
    space_id: String,
    space_name: Option<String>,
    requested_at_ms: u64,
    status: &'static str,
    /// #165: no member answered the link yet, so it waits for one to come online.
    waiting_for_member: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedJoinRequestSummaryDto {
    requester_account_id: String,
    link_operation_id: Option<String>,
    display_name: Option<String>,
    note: Option<String>,
    requested_at_ms: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedApproveJoinRequestResponse {
    invite_operation_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedDenyJoinRequestResponse {
    removed: bool,
}

fn scoped_join_request_summary_dto(
    summary: ScopedJoinRequestSummary,
) -> ScopedJoinRequestSummaryDto {
    ScopedJoinRequestSummaryDto {
        requester_account_id: encode_id(summary.requester_account_id.as_bytes()),
        link_operation_id: summary
            .link_operation_id
            .map(|link| encode_id(link.as_bytes())),
        display_name: summary.display_name,
        note: summary.note,
        requested_at_ms: summary.requested_at_ms,
    }
}

fn scoped_join_link_summary_dto(summary: ScopedJoinLinkSummary) -> ScopedJoinLinkSummaryDto {
    ScopedJoinLinkSummaryDto {
        link_operation_id: encode_id(summary.link_operation_id.as_bytes()),
        creator_account_id: encode_id(summary.creator_account_id.as_bytes()),
        created_at_ms: summary.created_at_ms,
        expires_at_ms: summary.expires_at_ms,
        max_uses: summary.max_uses,
        uses: summary.uses,
        requires_approval: summary.requires_approval,
        admits: summary.admits,
        own: summary.own,
    }
}

/// 6e E1: a new link's options as the frontend sends them -- a lifetime of
/// at least a minute, or none, and a use limit of 1 to
/// [`ROOM_JOIN_LINK_MAX_USES`], or none -- else `scoped_invalid_input`
/// before anything is signed.
fn parse_scoped_join_link_options(
    expires_in_ms: Option<u64>,
    max_uses: Option<u16>,
    requires_approval: bool,
) -> Result<ScopedJoinLinkOptions, DesktopStateError> {
    const MIN_LIFETIME_MS: u64 = 60_000;
    if expires_in_ms.is_some_and(|lifetime| lifetime < MIN_LIFETIME_MS)
        || max_uses.is_some_and(|uses| uses == 0 || uses > ROOM_JOIN_LINK_MAX_USES)
    {
        return Err(scoped_invalid_input());
    }
    Ok(ScopedJoinLinkOptions {
        expires_in_ms,
        max_uses,
        requires_approval,
    })
}

pub(super) fn scoped_space_avatar_image_dto(
    image: ScopedSpaceAvatarImage,
) -> ScopedSpaceAvatarImageDto {
    ScopedSpaceAvatarImageDto {
        media_type: image.media_type,
        pixel_width: image.pixel_width,
        pixel_height: image.pixel_height,
        data_base64: data_encoding::BASE64.encode(&image.encoded),
    }
}

// -- Id parsing and cursor encoding --

/// The category id counterpart of `scoped_spaces.rs`'s own id parsers, on
/// the same lowercase-hex, 32-byte encoding.
pub(super) fn parse_scoped_category_id(value: &str) -> Result<RoomCategoryId, DesktopStateError> {
    decode_hex_32(value)
        .map(RoomCategoryId::from_bytes)
        .ok_or_else(scoped_invalid_input)
}

/// A search page's `nextCursor` is [`ScopedMessageSearchCursor::encode`]'s
/// bytes in the same lowercase hex `encode_id` already writes for every
/// other id and cursor in this file's sibling -- the frontend hands it back
/// unchanged as the next request's `cursor`.
fn encode_scoped_message_search_cursor(cursor: ScopedMessageSearchCursor) -> String {
    encode_id(&cursor.encode())
}

fn parse_scoped_message_search_cursor(
    value: &str,
) -> Result<ScopedMessageSearchCursor, DesktopStateError> {
    if value.len() != 2 * ScopedMessageSearchCursor::ENCODED_BYTES {
        return Err(scoped_invalid_input());
    }
    data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .ok()
        .and_then(|bytes| ScopedMessageSearchCursor::decode(&bytes))
        .ok_or_else(scoped_invalid_input)
}

/// The base64 decoder for a Space avatar's raw image bytes: bounded by
/// [`ROOM_AVATAR_ENCODED_BYTES`], standard alphabet, and a canonical-encoding
/// round-trip check, failing closed with `scoped_invalid_input`.
pub(super) fn decode_scoped_space_avatar(value: &str) -> Result<Vec<u8>, DesktopStateError> {
    let max_encoded_len = ROOM_AVATAR_ENCODED_BYTES.saturating_add(2) / 3 * 4;
    if value.is_empty() || value.len() > max_encoded_len {
        return Err(scoped_invalid_input());
    }
    let avatar = data_encoding::BASE64
        .decode(value.as_bytes())
        .map_err(|_| scoped_invalid_input())?;
    if avatar.is_empty()
        || avatar.len() > ROOM_AVATAR_ENCODED_BYTES
        || data_encoding::BASE64.encode(&avatar) != value
    {
        return Err(scoped_invalid_input());
    }
    Ok(avatar)
}

/// `RoomScopedJoinPolicy` decodes from the wire only through its own three
/// named consts (`hub_core::room_scoped_control`'s `closed_kind!` macro
/// rejects anything else at `Deserialize`), so every value this process can
/// ever hold is one of the three arms below; the trailing arm mirrors
/// `ScopedRoomUseCases::record_join_request`'s own identical
/// `_ => unreachable!("closed join policy")` for the same closed type.
fn join_policy_wire_string(policy: RoomScopedJoinPolicy) -> &'static str {
    if policy == RoomScopedJoinPolicy::INVITE_ONLY {
        "invite_only"
    } else if policy == RoomScopedJoinPolicy::APPROVAL {
        "approval"
    } else if policy == RoomScopedJoinPolicy::OPEN {
        "open"
    } else {
        unreachable!("closed join policy")
    }
}

pub(super) fn parse_join_policy_wire_string(
    value: &str,
) -> Result<RoomScopedJoinPolicy, DesktopStateError> {
    match value {
        "invite_only" => Ok(RoomScopedJoinPolicy::INVITE_ONLY),
        "approval" => Ok(RoomScopedJoinPolicy::APPROVAL),
        "open" => Ok(RoomScopedJoinPolicy::OPEN),
        _ => Err(scoped_invalid_input()),
    }
}

/// Admitted governance holds only the two `RoomHistoryEntitlement` values this
/// build knows: an action naming another decodes as unknown and takes no
/// effect (P-FORWARD-COMPAT), the same shape `join_policy_wire_string` gives
/// the join policy (ADR 0055 plan slice S35d).
fn history_policy_wire_string(history: RoomHistoryEntitlement) -> &'static str {
    if history == RoomHistoryEntitlement::ALL_RETAINED {
        "all_retained"
    } else if history == RoomHistoryEntitlement::FROM_GRANT {
        "from_grant"
    } else {
        unreachable!("closed history entitlement")
    }
}

/// `pub(super)`: also parses a channel grant's own explicit history choice
/// (`scoped_channel_access.rs`'s `scoped_grant_channel_access`, ADR 0055 plan
/// slice S35d), which shares this same closed wire vocabulary.
pub(super) fn parse_history_policy_wire_string(
    value: &str,
) -> Result<RoomHistoryEntitlement, DesktopStateError> {
    match value {
        "all_retained" => Ok(RoomHistoryEntitlement::ALL_RETAINED),
        "from_grant" => Ok(RoomHistoryEntitlement::FROM_GRANT),
        _ => Err(scoped_invalid_input()),
    }
}

// -- Error mapping --

fn map_scoped_message_search_error(error: ScopedMessageSearchError) -> DesktopStateError {
    match error {
        ScopedMessageSearchError::InvalidQuery
        | ScopedMessageSearchError::CursorScopeMismatch
        | ScopedMessageSearchError::CursorQueryMismatch => {
            DesktopStateError::Scoped(ScopedErrorKind::InvalidInput)
        }
        ScopedMessageSearchError::Projection(inner) => map_scoped_projection_error(inner),
    }
}

/// Every [`ScopedJoinRequestError`] variant this slice can surface, bucketed
/// the way `scoped_spaces.rs`'s own mapping functions already do: a wrapped
/// [`hub_app::ScopedRoomError`] delegates to [`scoped_room_error_kind`], a
/// local store fault is `StorageUnavailable`, a raw operation-construction
/// failure (`Canonical`/`Crypto`) is `Internal` matching
/// [`hub_app::ScopedRoomError`]'s own identical variants, `Limit` is
/// `InvalidInput` matching that same precedent, and a refusal this module's
/// own local checks issue (`AlreadyMember`, `InvitePermissionDenied`,
/// `PolicyDoesNotAcceptRequests`) is `Rejected`. `RequestNotFound` is
/// `NotFound`: a caller can only ever have a `requester_account_id` to
/// approve/deny by already having observed it in a pending-requests list.
pub(super) fn map_scoped_join_request_error(error: ScopedJoinRequestError) -> DesktopStateError {
    use ScopedJoinRequestError as E;
    let kind = match &error {
        E::Room(inner) => scoped_room_error_kind(inner),
        E::Store(_) => ScopedErrorKind::StorageUnavailable,
        E::Canonical(_) | E::Crypto(_) => ScopedErrorKind::Internal,
        E::Limit(_) => ScopedErrorKind::InvalidInput,
        E::AlreadyMember { .. }
        | E::InvitePermissionDenied { .. }
        | E::PolicyDoesNotAcceptRequests { .. } => ScopedErrorKind::Rejected,
        E::RequestNotFound { .. } => ScopedErrorKind::NotFound,
    };
    DesktopStateError::Scoped(kind)
}

/// Every [`ScopedJoinLinkError`] variant reached by parsing caller-supplied
/// text (every variant but `OutputTooLong`, an unusable endpoint hint
/// included) is a malformed-text shape, the same folding
/// [`super::scoped_spaces`]'s own invite-link mapping already gives
/// [`hub_app::ScopedInviteLinkError`]'s own parse shapes; a critical
/// extension field this build does not know instead says the link needs a
/// newer app. [`ScopedJoinLinkError::OutputTooLong`] only occurs encoding a
/// link this device just built from its own bounded endpoint hint (per that
/// type's own doc), never from caller input, so it is bucketed separately
/// rather than folded in with the rest.
fn map_scoped_join_link_error(error: ScopedJoinLinkError) -> DesktopStateError {
    use ScopedJoinLinkError as E;
    let kind = match error {
        E::NonAscii
        | E::InputTooLong
        | E::InvalidPrefix
        | E::InvalidEncoding
        | E::UnsupportedVersion
        | E::ChecksumMismatch
        | E::InvalidEndpointHint
        | E::InvalidDisplayHint
        | E::ExtensionTooLarge => ScopedErrorKind::InvalidInput,
        E::UnknownCriticalExtension { .. } => ScopedErrorKind::LinkNeedsNewerApp,
        E::OutputTooLong => ScopedErrorKind::Internal,
    };
    DesktopStateError::Scoped(kind)
}

/// `scoped_invalid_input` unless the name and note a join-link request carries fit it, checked
/// before any network work.
pub(super) fn check_join_text(
    display_name: Option<&str>,
    note: Option<&str>,
) -> Result<(), DesktopStateError> {
    hub_core::room_scoped_session::typed_join_link_text(display_name, note)
        .map(|_| ())
        .map_err(|_| scoped_invalid_input())
}

/// `EndpointHint` -- this device's running endpoint reports no address a
/// link could carry (ADR 0055 plan slice S17b) -- is `NetworkUnavailable`,
/// the same bucket `scoped_spaces.rs` gives the invite link's own
/// unresolvable address and every other scoped network failure. An unknown
/// link, or one this device holds no key of (6e E1), is `NotFound`.
pub(super) fn map_scoped_join_link_create_error(
    error: ScopedJoinLinkCreateError,
) -> DesktopStateError {
    use ScopedJoinLinkCreateError as E;
    let kind = match &error {
        E::Room(inner) => scoped_room_error_kind(inner),
        E::InvitePermissionDenied { .. } | E::PolicyIsInviteOnly { .. } => {
            ScopedErrorKind::Rejected
        }
        E::TooManyLinks { .. } => ScopedErrorKind::JoinLinksFull,
        E::UnknownLink { .. } => ScopedErrorKind::NotFound,
        E::Keys(_) => ScopedErrorKind::StorageUnavailable,
        E::Crypto(_) | E::Canonical(_) => ScopedErrorKind::Internal,
        E::EndpointHint(_) => ScopedErrorKind::NetworkUnavailable,
    };
    if matches!(kind, ScopedErrorKind::Rejected) {
        // The UI says only "rejected"; the log keeps which rule refused.
        tracing::warn!(?error, "scoped join link refused");
    }
    DesktopStateError::Scoped(kind)
}

/// Mirrors `scoped_spaces.rs`'s own `scoped_invite_redemption_error_kind`
/// bucketing exactly, minus the two variants
/// [`ScopedJoinLinkRedemptionError`] has no equivalent for (`NoEndpointHint`
/// -- a join link always carries its dial hint; `IssuerMismatch` -- a join
/// link names no issuer identity to mismatch against). In particular
/// `InvalidEndpointHint` is `InvalidInput` there, not `NetworkUnavailable`,
/// because the unusable hint traces back to a value another device
/// produced rather than this call's own network state; kept identical here
/// for the same reason.
fn scoped_join_link_redemption_error_kind(
    error: &ScopedJoinLinkRedemptionError,
) -> ScopedErrorKind {
    use ScopedJoinLinkRedemptionError as E;
    if error.is_transient() {
        return ScopedErrorKind::NetworkUnavailable;
    }
    match error {
        E::SpaceLimitReached { .. } => ScopedErrorKind::SpaceLimitReached,
        E::ActionAdmissionUnavailable => ScopedErrorKind::ActionChanged,
        E::DialFailed(hub_net::ScopedLinkError::PeerLacksProtocol(_)) => {
            ScopedErrorKind::PeerNeedsUpdate
        }
        E::HandshakeFailed(hub_app::ScopedSessionError::ClosedByPeer { code, .. })
            if *code != hub_core::room_scoped_session::RoomScopedCloseCode::BUSY.code() =>
        {
            ScopedErrorKind::Rejected
        }
        E::HandshakeFailed(hub_app::ScopedSessionError::Unauthorized) => ScopedErrorKind::Rejected,
        E::DialFailed(_) | E::HandshakeFailed(_) | E::TimedOut | E::RuntimeShuttingDown => {
            ScopedErrorKind::NetworkUnavailable
        }
        E::InvalidEndpointHint(_) => ScopedErrorKind::InvalidInput,
        E::JoinRefused(hub_app::ScopedJoinError::LinkRefused(code))
            if *code
                == hub_core::room_scoped_session::RoomScopedJoinLinkRefusal::REQUEST_BOOK_FULL =>
        {
            ScopedErrorKind::JoinRequestsFull
        }
        E::JoinRefused(hub_app::ScopedJoinError::LinkRefused(code))
            if *code
                == hub_core::room_scoped_session::RoomScopedJoinLinkRefusal::MIRROR_ROLE_UNSUPPORTED =>
        {
            ScopedErrorKind::LinkNeedsNewerApp
        }
        // The link device's own admission refused: revoked, expired, used up, its creator lost
        // the right, or the policy no longer takes requests. This is also what a joiner holding
        // a resolution cached before a revoke gets, after the Space's records caught up.
        E::JoinRefused(hub_app::ScopedJoinError::LinkRefused(_)) => {
            ScopedErrorKind::JoinLinkUnavailable
        }
        E::IssuerBlocked | E::JoinWork(_) | E::JoinRefused(_) => ScopedErrorKind::Rejected,
        E::ClockUnavailable => ScopedErrorKind::Internal,
    }
}

fn map_scoped_join_link_redemption_network_error(
    error: DesktopScopedJoinLinkRedemptionNetworkError,
) -> DesktopStateError {
    use DesktopScopedJoinLinkRedemptionNetworkError as E;
    let kind = match &error {
        E::Unconfigured | E::Supervisor(_) => ScopedErrorKind::NetworkUnavailable,
        E::Redemption(inner) => scoped_join_link_redemption_error_kind(inner),
    };
    DesktopStateError::Scoped(kind)
}

/// Every [`ScopedSpaceAvatarFetchError`] bucketed for this file's generic
/// `scoped_*` error surface. [`ScopedSpaceAvatarFetchError::AlreadyAvailable`]
/// is intercepted before this is ever reached -- see
/// `DesktopState::scoped_fetch_space_avatar`'s own doc for why "this device
/// already has it" is folded into an ordinary `fetched: true` success
/// rather than surfaced as a caller-visible error -- so that arm is
/// unreachable from this file's own call site; it is still given an honest
/// bucket rather than `unreachable!()` so this stays a total, independently
/// correct mapping of the type it names.
fn scoped_space_avatar_fetch_error_kind(error: &ScopedSpaceAvatarFetchError) -> ScopedErrorKind {
    use ScopedSpaceAvatarFetchError as E;
    match error {
        E::ContentUnavailable => ScopedErrorKind::NetworkUnavailable,
        E::Room(inner) => scoped_room_error_kind(inner),
        E::NoAvatar(_) | E::NoCover(_) | E::NoMemberPhoto { .. } | E::NoBotCommands { .. } => {
            ScopedErrorKind::NotFound
        }
        E::NoSound { .. } => ScopedErrorKind::SoundNotFound,
        E::AlreadyAvailable => ScopedErrorKind::Internal,
        E::NoConnectedPeer
        | E::EveryPeerRefused(_)
        | E::EveryTransferFailed(_)
        | E::Stalled(_)
        | E::Paused => ScopedErrorKind::NetworkUnavailable,
        E::BlobStore(_) | E::PhysicalBlob(_) => ScopedErrorKind::StorageUnavailable,
        E::ClockUnavailable => ScopedErrorKind::Internal,
    }
}

pub(super) fn map_scoped_space_avatar_fetch_network_error(
    error: DesktopScopedSpaceAvatarFetchNetworkError,
) -> DesktopStateError {
    use DesktopScopedSpaceAvatarFetchNetworkError as E;
    let kind = match &error {
        E::Unconfigured | E::Supervisor(_) => ScopedErrorKind::NetworkUnavailable,
        E::Fetch(inner) => scoped_space_avatar_fetch_error_kind(inner),
    };
    DesktopStateError::Scoped(kind)
}

impl DesktopState {
    pub async fn scoped_space_relays(
        &self,
        space_id: String,
    ) -> Result<ScopedSpaceRelaysResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let relays = self
            .app
            .scoped_rooms()
            .space_relays(room)
            .map_err(map_scoped_room_error)?;
        Ok(ScopedSpaceRelaysResponse::new(
            relays,
            self.space_relay_trust_of(room)?,
        ))
    }

    pub async fn scoped_set_space_relays(
        &self,
        space_id: String,
        relays: Vec<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let operation = self
            .app
            .scoped_rooms()
            .set_space_relays(device.signing_device(), room, &relays, now)
            .map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse::new(operation))
    }

    /// [`SCOPED_CONTENT_STAGING_DIRECTORY`], created on first use. Shared by
    /// the scoped avatar write and the outgoing-photo clean copies.
    pub(super) fn scoped_content_staging_directory(
        &self,
    ) -> Result<std::path::PathBuf, DesktopStateError> {
        let directory = self
            .app
            .store()
            .data_dir()
            .join(SCOPED_CONTENT_STAGING_DIRECTORY);
        std::fs::create_dir_all(&directory)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        Ok(directory)
    }

    /// ADR 0055 plan slice S7b1b.
    pub async fn scoped_create_category(
        &self,
        space_id: String,
        name: String,
    ) -> Result<ScopedCreateCategoryResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result =
            self.app
                .scoped_rooms()
                .create_category(device.signing_device(), room_id, &name, now);
        let category_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedCreateCategoryResponse {
            category_id: encode_id(category_id.as_bytes()),
        })
    }

    /// ADR 0055 plan slice S7b1b.
    pub async fn scoped_rename_category(
        &self,
        space_id: String,
        category_id: String,
        name: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let category_id = parse_scoped_category_id(&category_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().rename_category(
            device.signing_device(),
            room_id,
            category_id,
            &name,
            now,
        );
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse {
            operation_id: encode_id(operation_id.as_bytes()),
        })
    }

    /// ADR 0055 plan slice S7b1b.
    pub async fn scoped_archive_category(
        &self,
        space_id: String,
        category_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let category_id = parse_scoped_category_id(&category_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().archive_category(
            device.signing_device(),
            room_id,
            category_id,
            now,
        );
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse {
            operation_id: encode_id(operation_id.as_bytes()),
        })
    }

    /// `category_id` is the channel's new target bucket (`None` for
    /// uncategorised); `after_channel_id`/`before_channel_id` name its new
    /// neighbours in that same bucket, exactly like
    /// [`ScopedChannelNeighbors`]'s own doc describes (ADR 0055 plan slice
    /// S7b1b).
    pub async fn scoped_move_channel(
        &self,
        space_id: String,
        channel_id: String,
        category_id: Option<String>,
        after_channel_id: Option<String>,
        before_channel_id: Option<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let category_id = category_id
            .as_deref()
            .map(parse_scoped_category_id)
            .transpose()?;
        let after = after_channel_id
            .as_deref()
            .map(parse_scoped_channel_id)
            .transpose()?;
        let before = before_channel_id
            .as_deref()
            .map(parse_scoped_channel_id)
            .transpose()?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().move_channel(
            device.signing_device(),
            room_id,
            channel_id,
            category_id,
            ScopedChannelNeighbors { after, before },
            now,
        );
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse {
            operation_id: encode_id(operation_id.as_bytes()),
        })
    }

    /// ADR 0061: [`Self::scoped_move_channel`] into `category_id` with a
    /// sync of the channel's permissions to it in the same batch when the
    /// local account holds `manage_roles` -- what creating a channel in a
    /// category does, so it starts synced with no gap.
    pub async fn scoped_move_channel_and_sync(
        &self,
        space_id: String,
        channel_id: String,
        category_id: String,
        after_channel_id: Option<String>,
        before_channel_id: Option<String>,
    ) -> Result<ScopedMoveAndSyncResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let category_id = parse_scoped_category_id(&category_id)?;
        let after = after_channel_id
            .as_deref()
            .map(parse_scoped_channel_id)
            .transpose()?;
        let before = before_channel_id
            .as_deref()
            .map(parse_scoped_channel_id)
            .transpose()?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().move_channel_and_sync(
            device.signing_device(),
            room_id,
            channel_id,
            category_id,
            ScopedChannelNeighbors { after, before },
            now,
        );
        let (operation_id, synced) = result.map_err(map_scoped_room_error)?;
        Ok(ScopedMoveAndSyncResponse {
            operation_id: encode_id(operation_id.as_bytes()),
            synced,
        })
    }

    /// Renames the channel and/or sets its topic and/or its icon (ADR 0055
    /// plan slice S41d; the icon since test round 1, T10): each left as it is
    /// when `None`. The name and topic are trimmed of surrounding whitespace
    /// first, and a `topic` empty once trimmed clears the topic; an empty
    /// `icon` clears the icon, and any other that is no kebab-case ASCII icon
    /// id within its bound is `scoped_invalid_input`. Needs
    /// `manage_channels`.
    pub async fn scoped_update_channel(
        &self,
        space_id: String,
        channel_id: String,
        name: Option<String>,
        topic: Option<String>,
        icon: Option<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let icon = match icon {
            None => None,
            Some(icon) if icon.is_empty() => Some(None),
            Some(icon) => Some(Some(parse_scoped_icon_id(icon)?)),
        };
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().update_channel(
            device.signing_device(),
            room_id,
            channel_id,
            name.as_deref().map(str::trim),
            topic.as_deref().map(str::trim),
            icon.as_ref()
                .map(|icon| icon.as_ref().map(RoomIconId::as_str)),
            now,
        );
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse::new(operation_id))
    }

    /// #214: sets the ordinary text channel that is a voice or app channel's
    /// own chat, or clears it with `None` (an app channel's chat is then off).
    /// Needs `manage_channels` on the channel; a target that is no live voice,
    /// app or text channel of the Space is `scoped_invalid_input`.
    pub async fn scoped_set_channel_chat(
        &self,
        space_id: String,
        channel_id: String,
        chat_channel_id: Option<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let owner_channel_id = parse_scoped_channel_id(&channel_id)?;
        let chat = chat_channel_id
            .as_deref()
            .map(parse_scoped_channel_id)
            .transpose()?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().set_channel_chat(
            device.signing_device(),
            room_id,
            owner_channel_id,
            chat,
            now,
        );
        let operation_id = result.map_err(|error| match error {
            hub_app::ScopedRoomError::InvalidChannelChatTarget => scoped_invalid_input(),
            error => map_scoped_room_error(error),
        })?;
        Ok(ScopedOperationResponse::new(operation_id))
    }

    /// Deletes the channel for everyone as their devices receive it (ADR
    /// 0055 plan slice S41d): terminal. Needs `manage_channels`.
    pub async fn scoped_delete_channel(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().archive_channel(
            device.signing_device(),
            room_id,
            channel_id,
            now,
        );
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse::new(operation_id))
    }

    /// Renames the Space (ADR 0055 plan slice S41d), its name trimmed of
    /// surrounding whitespace first. Needs `manage_space`.
    pub async fn scoped_rename_space(
        &self,
        space_id: String,
        name: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().rename_space(
            device.signing_device(),
            room_id,
            name.trim(),
            now,
        );
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse::new(operation_id))
    }

    /// Deletes the Space for everyone as their devices receive it (ADR 0055
    /// plan slice S41d): owner only, terminal. Its members then see it as
    /// deleted and remove it by leaving; the owner's own copy leaves its
    /// Space list.
    pub async fn scoped_delete_space(
        &self,
        space_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self
            .app
            .scoped_rooms()
            .archive_space(device.signing_device(), room_id, now);
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse::new(operation_id))
    }

    /// Search decrypts each candidate it inspects, so -- like
    /// `scoped_channel_messages` -- this also unlocks the device (ADR 0055
    /// plan slice S7b1b). The cursor travels as lowercase hex of
    /// [`ScopedMessageSearchCursor::encode`], matching every other cursor
    /// and id in this file's sibling.
    pub async fn scoped_search_messages(
        &self,
        space_id: String,
        channel_id: String,
        query: String,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<ScopedMessageSearchResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        if self.chat_lock_blocks(hub_store::ChatLockTarget::room(room_id)) {
            return Ok(ScopedMessageSearchResponse {
                results: Vec::new(),
                next_cursor: None,
            });
        }
        let cursor = cursor
            .as_deref()
            .map(parse_scoped_message_search_cursor)
            .transpose()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        // R-DESK-1: a search walks and decrypts channel history on the store.
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().search_messages(
                device.signing_device(),
                room_id,
                channel_id,
                &query,
                cursor,
                limit,
            )
        });
        let page = result.map_err(map_scoped_message_search_error)?;
        Ok(ScopedMessageSearchResponse {
            results: page.results.into_iter().map(scoped_message_dto).collect(),
            next_cursor: page.next_cursor.map(encode_scoped_message_search_cursor),
        })
    }

    /// Order (ADR 0055 plan slice S7b1b): content-operation lease, decode
    /// and validate the base64 input, resolve `blobs`, prepare the staging
    /// directory, then the usual device-unlock/operations-lock/binding-check
    /// dance around the actual write. Missing content storage at either the
    /// lease or the `blobs` step is `StorageUnavailable`; image validation
    /// itself (format, size, dimensions) happens inside
    /// `ScopedRoomUseCases::set_space_avatar` and surfaces through
    /// [`map_scoped_room_error`] as `InvalidInput`.
    pub async fn scoped_set_space_avatar(
        &self,
        space_id: String,
        avatar_base64: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let bytes = decode_scoped_space_avatar(&avatar_base64)?;
        let room_id = parse_scoped_room_id(&space_id)?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let staging_directory = self.scoped_content_staging_directory()?;
        let now = now_ms();
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        let result = self
            .app
            .scoped_rooms()
            .set_space_avatar(
                device.signing_device(),
                &blobs,
                room_id,
                bytes,
                &staging_directory,
                now,
            )
            .await;
        device.lock();
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse {
            operation_id: encode_id(operation_id.as_bytes()),
        })
    }

    /// ADR 0055 plan slice S7b1b.
    pub async fn scoped_clear_space_avatar(
        &self,
        space_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result =
            self.app
                .scoped_rooms()
                .clear_space_avatar(device.signing_device(), room_id, now);
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse {
            operation_id: encode_id(operation_id.as_bytes()),
        })
    }

    /// `space_avatar_image` takes no device (it decrypts with the Space's
    /// own content key, not this device's identity key), so this never
    /// unlocks the device -- only `scoped_set_space_avatar` needs that (ADR
    /// 0055 plan slice S7b1b). A Space with no avatar reads `image: None`; a
    /// Space with an avatar this device has not fetched yet surfaces
    /// `ScopedRoomError::SpaceAvatarNotDownloaded`, mapped like every other
    /// `ScopedRoomError` through [`map_scoped_room_error`] -- the frontend
    /// should call `scoped_fetch_space_avatar` and retry.
    pub async fn scoped_space_avatar_image(
        &self,
        space_id: String,
    ) -> Result<ScopedSpaceAvatarImageResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        // `content_blobs` before `operations`, as in `scoped_set_space_avatar`:
        // content storage initialization holds `content_blobs` while it
        // takes other locks, so never wait for it while holding `operations`.
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let image = self
            .app
            .scoped_rooms()
            .space_avatar_image(&blobs, room_id)
            .await
            .map_err(map_scoped_room_error)?;
        Ok(ScopedSpaceAvatarImageResponse {
            image: image.map(scoped_space_avatar_image_dto),
        })
    }

    /// Fetches the Space avatar's ciphertext from a connected peer over the
    /// network (ADR 0055 plan slice S7b1b). Never holds `self.operations`
    /// across the network call, matching `scoped_redeem_invite_link`.
    /// `ScopedSpaceAvatarFetchError::AlreadyAvailable` -- this device
    /// already holds the ciphertext locally -- is folded into an ordinary
    /// `fetched: true` success rather than surfaced as an error: from the
    /// caller's own point of view (can `scoped_space_avatar_image` be
    /// called now?) the two cases are identical.
    ///
    /// The `network` lock is held only to start the network and take its
    /// fetcher, the download takes an attachment slot, and shutdown ends it,
    /// as for `scoped_fetch_attachment`, whose doc has the reasons (R-DESK-2).
    pub async fn scoped_fetch_space_avatar(
        &self,
        space_id: String,
    ) -> Result<ScopedFetchSpaceAvatarResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        {
            let _operation = self.operations.write().await;
            self.ready_account()?;
        }
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let _slot = self.attachment_fetch_slot().await?;
        let mut network = self.network.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable,
            ));
        }
        network
            .ensure_running(Arc::clone(&self.app))
            .await
            .map_err(|error| map_scoped_space_avatar_fetch_network_error(error.into()))?;
        let fetcher = network
            .attachment_fetcher(DesktopScopedSpaceAvatarFetchNetworkError::Unconfigured)
            .map_err(map_scoped_space_avatar_fetch_network_error)?;
        drop(network);
        let fetched = self
            .until_shutdown(async {
                #[cfg(test)]
                let fetch_gate = self
                    .content_test_gates
                    .lock()
                    .await
                    .during_scoped_avatar_fetch
                    .clone();
                #[cfg(test)]
                if let Some(gate) = fetch_gate {
                    gate.enter().await;
                }
                fetcher.fetch_scoped_space_avatar(room_id).await
            })
            .await;
        let Some(result) = fetched else {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable,
            ));
        };
        match result {
            Ok(_) | Err(ScopedSpaceAvatarFetchError::AlreadyAvailable) => {
                Ok(ScopedFetchSpaceAvatarResponse { fetched: true })
            }
            Err(other) => Err(map_scoped_space_avatar_fetch_network_error(other.into())),
        }
    }

    /// ADR 0055 plan slice S7b1b.
    pub async fn scoped_join_policy(
        &self,
        space_id: String,
    ) -> Result<ScopedJoinPolicyResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let policy = self
            .app
            .scoped_rooms()
            .join_policy(room_id)
            .map_err(map_scoped_join_request_error)?;
        Ok(ScopedJoinPolicyResponse {
            policy: join_policy_wire_string(policy).to_owned(),
        })
    }

    /// `policy` is one of `"invite_only"`/`"approval"`/`"open"`; anything
    /// else is `scoped_invalid_input` before any operation is authored (ADR
    /// 0055 plan slice S7b1b).
    pub async fn scoped_set_join_policy(
        &self,
        space_id: String,
        policy: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let policy = parse_join_policy_wire_string(&policy)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result =
            self.app
                .scoped_rooms()
                .set_join_policy(device.signing_device(), room_id, policy, now);
        let operation_id = result.map_err(map_scoped_join_request_error)?;
        Ok(ScopedOperationResponse {
            operation_id: encode_id(operation_id.as_bytes()),
        })
    }

    /// The history a member joining this Space now reads (ADR 0055 plan
    /// slice S35d, owner decision 55); needs membership, like the join
    /// policy.
    pub async fn scoped_history_policy(
        &self,
        space_id: String,
    ) -> Result<ScopedHistoryPolicyResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let policy = self
            .app
            .scoped_rooms()
            .history_policy(room_id)
            .map_err(map_scoped_room_error)?;
        Ok(ScopedHistoryPolicyResponse {
            policy: history_policy_wire_string(policy).to_owned(),
        })
    }

    /// `policy` is one of `"all_retained"`/`"from_grant"`; anything else is
    /// `scoped_invalid_input` before any operation is authored. Needs
    /// `manage_space` (ADR 0055 plan slice S35d, owner decision 55).
    pub async fn scoped_set_history_policy(
        &self,
        space_id: String,
        policy: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let policy = parse_history_policy_wire_string(&policy)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().set_history_policy(
            device.signing_device(),
            room_id,
            policy,
            now,
        );
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse {
            operation_id: encode_id(operation_id.as_bytes()),
        })
    }

    /// How far back this device holds the Space it is about to join
    /// (P-RANGED-HISTORY): `history` is one of `"last_7_days"`,
    /// `"last_30_days"`, `"last_90_days"` or `"all"`, anything else
    /// `scoped_invalid_input`. `"all"` is S8's [`RoomScopedHistoryChoice::AllNewestFirst`]:
    /// a local choice with no wire value, which runs the whole history
    /// through the newest-first pass so the first message shows at once.
    /// A local preference, stored before the join's redemption so the
    /// Space's first sync already follows it; it needs no membership.
    pub async fn scoped_choose_join_history(
        &self,
        space_id: String,
        history: String,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let choice = match history.as_str() {
            "last_7_days" => RoomScopedHistoryChoice::Last7Days,
            "last_30_days" => RoomScopedHistoryChoice::Last30Days,
            "last_90_days" => RoomScopedHistoryChoice::Last90Days,
            "all" => RoomScopedHistoryChoice::AllNewestFirst,
            _ => return Err(scoped_invalid_input()),
        };
        let now = now_ms();
        let _operation = self.operations.write().await;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .choose_join_history_window(room_id, choice, now)
            .map_err(map_scoped_room_error)?;
        Ok(())
    }

    /// Creates a join link of the Space (6e E1) with the given options,
    /// naming this device's own running endpoint, resolved through the
    /// network (started first if it is not running) before the device is
    /// unlocked or anything is signed, and the Space's name signed by that
    /// endpoint's key. Never holds `self.operations` across the network call,
    /// matching `scoped_create_invite_link`.
    pub async fn scoped_create_join_link(
        &self,
        space_id: String,
        expires_in_ms: Option<u64>,
        max_uses: Option<u16>,
        requires_approval: bool,
    ) -> Result<ScopedJoinLinkResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let options = parse_scoped_join_link_options(expires_in_ms, max_uses, requires_approval)?;
        self.with_link_hints(room_id, |rooms, device, hint, now| {
            rooms.create_join_link(device, room_id, options, hint, now)
        })
        .await
    }

    /// The text of the Space's join link `link_operation_id` again (6e E1):
    /// only a link this device created, which still admits.
    pub async fn scoped_join_link_text(
        &self,
        space_id: String,
        link_operation_id: String,
    ) -> Result<ScopedJoinLinkResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let link_operation_id = parse_scoped_operation_id(&link_operation_id)?;
        self.with_link_hints(room_id, |rooms, device, hint, now| {
            rooms.join_link(device, room_id, link_operation_id, hint, now)
        })
        .await
    }

    /// Resolves this device's link hints, unlocks the device and runs
    /// `build`, then encodes the link it builds with the Space's signed name.
    pub(super) async fn with_link_hints(
        &self,
        room_id: RoomId,
        build: impl FnOnce(
            hub_app::ScopedRoomUseCases,
            &hub_crypto::DeviceKeyBundle,
            hub_app::ScopedEndpointHint,
            u64,
        ) -> Result<ScopedJoinLink, ScopedJoinLinkCreateError>,
    ) -> Result<ScopedJoinLinkResponse, DesktopStateError> {
        {
            let _operation = self.operations.write().await;
            self.ready_account()?;
        }
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let mut network = self.network.lock().await;
        let (hint, display_hint) = network
            .scoped_link_hints(Arc::clone(&self.app), room_id)
            .await
            .map_err(map_scoped_endpoint_hint_network_error)?;
        drop(network);
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = build(self.app.scoped_rooms(), device.signing_device(), hint, now);
        let link = result.map_err(map_scoped_join_link_create_error)?;
        let link_operation_id = link.link_operation_id();
        // The hint is signed by the key of the endpoint the link names, so it
        // always verifies; a link without it still joins.
        let link = link.clone().with_display_hint(display_hint).unwrap_or(link);
        let link_text = link.into_text().map_err(map_scoped_join_link_error)?;
        Ok(ScopedJoinLinkResponse {
            link_text,
            link_operation_id: encode_id(link_operation_id.as_bytes()),
        })
    }

    /// The Space's join links (6e E1), for a member holding `invite`.
    pub async fn scoped_join_links(
        &self,
        space_id: String,
    ) -> Result<ScopedJoinLinksResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let links = self
            .app
            .scoped_rooms()
            .join_links(room_id, now)
            .map_err(map_scoped_join_link_create_error)?;
        Ok(ScopedJoinLinksResponse {
            links: links
                .into_iter()
                .map(scoped_join_link_summary_dto)
                .collect(),
        })
    }

    /// The join guard of the Space's links on this device (6e E2 and E3),
    /// for a member holding `invite`.
    pub async fn scoped_join_guard(
        &self,
        space_id: String,
    ) -> Result<ScopedJoinGuardResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let status = self
            .app
            .scoped_rooms()
            .join_guard_status(room_id, now)
            .map_err(map_scoped_join_request_error)?;
        Ok(ScopedJoinGuardResponse {
            work_bits: status.work_bits,
            surge_until_ms: status.surge_until_ms,
            recent_joins: status.recent_joins,
        })
    }

    /// Revokes the Space's join link `link_operation_id` (6e E1).
    pub async fn scoped_revoke_join_link(
        &self,
        space_id: String,
        link_operation_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let link_operation_id = parse_scoped_operation_id(&link_operation_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().revoke_join_link(
            device.signing_device(),
            room_id,
            link_operation_id,
            now,
        );
        let operation_id = result.map_err(map_scoped_join_link_create_error)?;
        // The bound device holds `self.operations`, which retiring the code takes again.
        drop(device);
        // The link's code, if this device shares one, stops with it.
        if let Err(error) = self
            .app
            .short_codes()
            .forget_invite(room_id, link_operation_id)
        {
            tracing::warn!(?error, "the revoked join link's code was not forgotten");
        }
        self.retire_forgotten_codes().await;
        Ok(ScopedOperationResponse::new(operation_id))
    }

    /// Redeems a scoped-room approval join link over the network (ADR 0055
    /// plan slice S7b1b). Never holds `self.operations` across the network
    /// call, matching `scoped_redeem_invite_link`. `note` is the requester's
    /// optional note to whoever decides; a blank one is sent as none. A name
    /// or note no request could carry is refused `scoped_invalid_input`
    /// before the network is opened.
    pub async fn scoped_redeem_join_link(
        &self,
        link_text: String,
        display_name: Option<String>,
        note: Option<String>,
    ) -> Result<ScopedRedeemJoinLinkResponse, DesktopStateError> {
        let link = ScopedJoinLink::parse(&link_text).map_err(map_scoped_join_link_error)?;
        check_join_text(display_name.as_deref(), note.as_deref())?;
        {
            let _operation = self.operations.write().await;
            self.ready_account()?;
        }
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        // R-DESK-2: the `network` lock is held only to take the session handle;
        // the dial and the join exchange run without it.
        let sessions = self
            .network
            .lock()
            .await
            .scoped_sessions(
                Arc::clone(&self.app),
                DesktopScopedJoinLinkRedemptionNetworkError::Unconfigured,
            )
            .await
            .map_err(map_scoped_join_link_redemption_network_error)?;
        let redemption = sessions
            .redeem_join_link(link, display_name, note)
            .await
            .map_err(|error| map_scoped_join_link_redemption_network_error(error.into()))?;
        Ok(match redemption {
            ScopedJoinLinkRedemption::Joined(room_id) => ScopedRedeemJoinLinkResponse::Joined {
                space_id: encode_id(room_id.as_bytes()),
            },
            ScopedJoinLinkRedemption::RequestPending(room_id) => {
                ScopedRedeemJoinLinkResponse::RequestPending {
                    space_id: encode_id(room_id.as_bytes()),
                }
            }
            ScopedJoinLinkRedemption::Queued(room_id) => ScopedRedeemJoinLinkResponse::Queued {
                space_id: encode_id(room_id.as_bytes()),
            },
        })
    }

    /// #36: the waiting join requests per Space (see
    /// [`ScopedJoinRequestCountsResponse`]).
    pub async fn scoped_join_request_counts(
        &self,
    ) -> Result<ScopedJoinRequestCountsResponse, DesktopStateError> {
        let now = now_ms();
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let counts = self
            .app
            .scoped_rooms()
            .pending_join_request_counts(now)
            .map_err(map_scoped_join_request_error)?;
        Ok(ScopedJoinRequestCountsResponse {
            counts: counts
                .into_iter()
                .map(|(room_id, count)| ScopedJoinRequestCountDto {
                    space_id: encode_id(room_id.as_bytes()),
                    count: u32::try_from(count).unwrap_or(u32::MAX),
                })
                .collect(),
        })
    }

    /// #35: the join requests this device waits on (see
    /// [`ScopedPendingJoinsResponse`]).
    pub async fn scoped_pending_joins(
        &self,
    ) -> Result<ScopedPendingJoinsResponse, DesktopStateError> {
        let now = now_ms();
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let joins = self
            .app
            .scoped_rooms()
            .pending_joins(now)
            .map_err(map_scoped_room_error)?;
        Ok(ScopedPendingJoinsResponse {
            joins: joins
                .into_iter()
                .map(|join| ScopedPendingJoinDto {
                    space_id: encode_id(join.room_id.as_bytes()),
                    space_name: join.space_name,
                    requested_at_ms: join.requested_at_ms,
                    status: if join.declined { "declined" } else { "waiting" },
                    waiting_for_member: join.waiting_for_member,
                })
                .collect(),
        })
    }

    /// #35: stops waiting on the join request for `space_id`, or dismisses
    /// its refusal; whether there was one.
    pub async fn scoped_cancel_pending_join(
        &self,
        space_id: String,
    ) -> Result<bool, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .cancel_pending_join(room_id)
            .map_err(map_scoped_room_error)
    }

    /// ADR 0055 plan slice S7b1b.
    pub async fn scoped_pending_join_requests(
        &self,
        space_id: String,
    ) -> Result<ScopedPendingJoinRequestsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let rooms = self.app.scoped_rooms();
        let requests = rooms
            .pending_join_requests(room_id, now)
            .map_err(map_scoped_join_request_error)?;
        let refusals = rooms
            .join_request_refusals(room_id)
            .map_err(map_scoped_join_request_error)?;
        Ok(ScopedPendingJoinRequestsResponse {
            requests: requests
                .into_iter()
                .map(scoped_join_request_summary_dto)
                .collect(),
            refused_count: refusals.count,
            last_refused_at_ms: (refusals.count > 0).then_some(refusals.last_refused_at_ms),
        })
    }

    /// Approves the request by issuing an ordinary targeted invite, through
    /// the request's join link while it admits (6e E1); the requester
    /// receives it the next time it connects, so there is nothing else to do
    /// here (ADR 0055 plan slice S7b1b).
    pub async fn scoped_approve_join_request(
        &self,
        space_id: String,
        requester_account_id: String,
    ) -> Result<ScopedApproveJoinRequestResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let requester_account_id = parse_scoped_account_id(&requester_account_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().approve_join_request(
            device.signing_device(),
            room_id,
            requester_account_id,
            now,
        );
        let ticket = result.map_err(map_scoped_join_request_error)?;
        let invite_operation_id = ticket.invite_operation.unsigned.operation_id;
        Ok(ScopedApproveJoinRequestResponse {
            invite_operation_id: encode_id(invite_operation_id.as_bytes()),
        })
    }

    /// Denies (removes) a pending request. Idempotent: an unknown or
    /// already-resolved requester returns `removed: false` rather than an
    /// error (ADR 0055 plan slice S7b1b). Signs nothing, so this never
    /// unlocks the device.
    pub async fn scoped_deny_join_request(
        &self,
        space_id: String,
        requester_account_id: String,
    ) -> Result<ScopedDenyJoinRequestResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let requester_account_id = parse_scoped_account_id(&requester_account_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let removed = self
            .app
            .scoped_rooms()
            .deny_join_request(room_id, requester_account_id)
            .map_err(map_scoped_join_request_error)?;
        Ok(ScopedDenyJoinRequestResponse { removed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_link_capacity_preserves_actionable_code() {
        let error = map_scoped_join_link_create_error(ScopedJoinLinkCreateError::TooManyLinks {
            room_id: hub_core::ids::RoomId::from_bytes([1; 32]),
        });
        assert!(matches!(
            error,
            DesktopStateError::Scoped(ScopedErrorKind::JoinLinksFull)
        ));
        assert_eq!(
            ScopedErrorKind::JoinLinksFull.code(),
            "scoped_join_links_full"
        );
    }

    use std::time::Duration;

    use tokio::time::timeout;

    use crate::state::attachment_selections::DesktopAsyncContentTestGate;

    const SHORT_WAIT: Duration = Duration::from_secs(5);
    const COMMAND_WAIT: Duration = Duration::from_secs(15);

    #[test]
    fn join_setup_retry_keeps_transient_failures_separate_from_definitive_refusals() {
        let transient =
            ScopedJoinLinkRedemptionError::DialFailed(hub_net::ScopedLinkError::Unreachable);
        let kind = scoped_join_link_redemption_error_kind(&transient);
        assert_eq!(kind, ScopedErrorKind::NetworkUnavailable);
        assert_eq!(kind.code(), "scoped_network_unavailable");
        let refused = hub_app::ScopedJoinError::LinkRefused(
            hub_core::room_scoped_session::RoomScopedJoinLinkRefusal::POLICY_CLOSED,
        )
        .into();
        assert_eq!(
            scoped_join_link_redemption_error_kind(&refused),
            ScopedErrorKind::JoinLinkUnavailable
        );
        assert_eq!(
            scoped_join_link_redemption_error_kind(&refused).code(),
            "join_link_unavailable"
        );
        assert!(transient.is_transient());
        assert!(!refused.is_transient());
        // US-08: a full request book asks the requester to try again later.
        let full = hub_app::ScopedJoinError::LinkRefused(
            hub_core::room_scoped_session::RoomScopedJoinLinkRefusal::REQUEST_BOOK_FULL,
        )
        .into();
        let kind = scoped_join_link_redemption_error_kind(&full);
        assert_eq!(kind, ScopedErrorKind::JoinRequestsFull);
        assert_eq!(kind.code(), "scoped_join_requests_full");
        let mirror = hub_app::ScopedJoinError::LinkRefused(
            hub_core::room_scoped_session::RoomScopedJoinLinkRefusal::MIRROR_ROLE_UNSUPPORTED,
        )
        .into();
        let kind = scoped_join_link_redemption_error_kind(&mirror);
        assert_eq!(kind, ScopedErrorKind::LinkNeedsNewerApp);
        assert_eq!(kind.code(), "scoped_link_needs_newer_app");
        let banned = ScopedJoinLinkRedemptionError::HandshakeFailed(
            hub_app::ScopedSessionError::ClosedByPeer {
                code: hub_core::room_scoped_session::RoomScopedCloseCode::UNAUTHORIZED.code(),
                retry_after_ms: None,
            },
        );
        assert_eq!(
            scoped_join_link_redemption_error_kind(&banned),
            ScopedErrorKind::Rejected
        );
    }

    /// Mirrors `scoped_spaces.rs`'s own `ready_state` test-harness
    /// convention: a fresh account, no network. The returned directory owns
    /// the vault/store files and must outlive `state`.
    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        (directory, state)
    }

    /// A name or note no join request could carry is refused as input before
    /// a code is looked up or the network is opened: with no network here,
    /// only text that fits reaches each command's network error.
    #[tokio::test]
    async fn join_text_is_refused_as_input_before_any_network_work() {
        let (_directory, state) = ready_state().await;
        let endpoint = hub_net::IrohSecretKey::from_bytes(&[0x22; 32]).public();
        let address = hub_net::IrohEndpointAddr::new(endpoint)
            .with_ip_addr("127.0.0.1:49152".parse().unwrap());
        let room_id = RoomId::from_bytes([0x11; 32]);
        let link = ScopedJoinLink::new(
            room_id,
            RoomOperationId::from_bytes([0x33; 32]),
            hub_crypto::RoomJoinLinkKey::from_seed(zeroize::Zeroizing::new([0x44; 32])),
            hub_app::ScopedEndpointHint::from_endpoint_addr(&address).unwrap(),
        )
        .into_text()
        .unwrap();
        let space_id = encode_id(room_id.as_bytes());
        let code = || "ABCD-EFGH".to_owned();
        for (name, note) in [
            (Some("x".repeat(1_000)), None),
            (Some("bad\nname".to_owned()), None),
            (None, Some("x".repeat(281))),
            (None, Some("bad\tnote".to_owned())),
        ] {
            assert!(matches!(
                state
                    .scoped_redeem_join_link(link.clone(), name.clone(), note.clone())
                    .await,
                Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
            ));
            assert!(matches!(
                state
                    .join_space_by_code(code(), name, note, space_id.clone())
                    .await,
                Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
            ));
        }
        let (name, note) = (Some(" Ada ".to_owned()), Some("See you\nthere".to_owned()));
        assert!(matches!(
            state
                .scoped_redeem_join_link(link, name.clone(), note.clone())
                .await,
            Err(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable
            ))
        ));
        assert!(matches!(
            state.join_space_by_code(code(), name, note, space_id).await,
            Err(DesktopStateError::FriendNetworkUnavailable)
        ));
    }

    /// The directories and the mailbox [`ready_networked_state`] keeps, and its state.
    type NetworkedState = (tempfile::TempDir, DesktopState);

    /// A ready account whose network is configured on the local-only
    /// transport, naming a local mailbox: an avatar download then takes the
    /// running network's fetcher and parks in its transfer (R-DESK-2). The
    /// directories and the mailbox must outlive the state.
    async fn ready_networked_state() -> NetworkedState {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open_with_network(
            Some(directory.path()),
            Some(crate::network::DesktopNetworkConfig::local()),
        )
        .unwrap();
        state.create_account().await.unwrap();
        state.initialize_content_storage().await.unwrap();
        (directory, state)
    }

    /// ADR 0055 plan slice S41d: a channel's rename and topic show in its
    /// summary, trimmed, and an empty or blank topic clears it; a deleted
    /// channel leaves the list and its messages read as not found; a renamed
    /// Space shows its new name, trimmed, and the owner's own deleted Space
    /// leaves the list.
    #[tokio::test]
    async fn channel_and_space_settings_rename_set_the_topic_and_delete() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Settings Space".to_owned())
            .await
            .unwrap();
        let space_id = serde_json::to_value(created).unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let channel_id = serde_json::to_value(created_channel).unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();

        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        assert!(channels["channels"][0]["topic"].is_null());
        assert_eq!(channels["channels"][0]["pinnedCount"], 0);

        let updated = state
            .scoped_update_channel(
                space_id.clone(),
                channel_id.clone(),
                Some("plans".to_owned()),
                Some("Where we go\nand when".to_owned()),
                None,
            )
            .await
            .unwrap();
        let updated = serde_json::to_value(updated).unwrap();
        assert_eq!(updated["operationId"].as_str().unwrap().len(), 64);
        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        assert_eq!(channels["channels"][0]["name"], "plans");
        assert_eq!(channels["channels"][0]["topic"], "Where we go\nand when");

        state
            .scoped_update_channel(
                space_id.clone(),
                channel_id.clone(),
                None,
                Some(String::new()),
                None,
            )
            .await
            .unwrap();
        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        assert_eq!(channels["channels"][0]["name"], "plans");
        assert!(channels["channels"][0]["topic"].is_null());

        assert!(matches!(
            state
                .scoped_update_channel(space_id.clone(), channel_id.clone(), None, None, None)
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
        // Names and topics are trimmed, and a topic of whitespace clears it.
        state
            .scoped_update_channel(
                space_id.clone(),
                channel_id.clone(),
                Some(" padded ".to_owned()),
                Some("\n Around the edges \n".to_owned()),
                None,
            )
            .await
            .unwrap();
        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        assert_eq!(channels["channels"][0]["name"], "padded");
        assert_eq!(channels["channels"][0]["topic"], "Around the edges");
        state
            .scoped_update_channel(
                space_id.clone(),
                channel_id.clone(),
                None,
                Some(" \n ".to_owned()),
                None,
            )
            .await
            .unwrap();
        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        assert_eq!(channels["channels"][0]["name"], "padded");
        assert!(channels["channels"][0]["topic"].is_null());
        assert!(matches!(
            state
                .scoped_update_channel(
                    space_id.clone(),
                    channel_id.clone(),
                    Some("   ".to_owned()),
                    None,
                    None,
                )
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));

        state
            .scoped_delete_channel(space_id.clone(), channel_id.clone())
            .await
            .unwrap();
        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        assert!(channels["channels"].as_array().unwrap().is_empty());
        assert!(matches!(
            state
                .scoped_channel_messages(space_id.clone(), channel_id, None, 16)
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NotFound))
        ));

        state
            .scoped_rename_space(space_id.clone(), "  Renamed Space\n".to_owned())
            .await
            .unwrap();
        let listed = serde_json::to_value(state.scoped_list_spaces().await.unwrap()).unwrap();
        assert_eq!(listed["spaces"][0]["name"], "Renamed Space");
        assert_eq!(listed["spaces"][0]["archived"], false);
        assert_eq!(listed["spaces"][0]["channelCount"], 0);

        state.scoped_delete_space(space_id.clone()).await.unwrap();
        let listed = serde_json::to_value(state.scoped_list_spaces().await.unwrap()).unwrap();
        assert!(listed["spaces"].as_array().unwrap().is_empty());
        assert!(matches!(
            state.scoped_delete_space(space_id).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NotFound))
        ));
    }

    /// Test round 1, T10: a channel created with an icon lists it, text or
    /// voice alike; an update sets it or, given an empty one, clears it, and
    /// leaves it be when given none. An icon that is no kebab-case ASCII id
    /// is refused as `scoped_invalid_input`, on creation and on update.
    #[tokio::test]
    async fn a_channel_icon_is_created_set_and_cleared_through_the_bridge() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Icon Space".to_owned())
            .await
            .unwrap();
        let space_id = serde_json::to_value(created).unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let open = || crate::state::ScopedChannelAccessChoice::Open;
        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                open(),
                Some("crossed-swords".to_owned()),
            )
            .await
            .unwrap();
        let channel_id = serde_json::to_value(created_channel).unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();
        let icon_of = |channels: &serde_json::Value, channel_id: &str| {
            channels["channels"]
                .as_array()
                .unwrap()
                .iter()
                .find(|channel| channel["channelId"] == channel_id)
                .expect("the channel is listed")["icon"]
                .clone()
        };
        async fn listed(state: &DesktopState, space_id: &str) -> serde_json::Value {
            let channels = state
                .scoped_space_channels(space_id.to_owned())
                .await
                .unwrap();
            serde_json::to_value(channels).unwrap()
        }
        assert_eq!(
            icon_of(&listed(&state, &space_id).await, &channel_id),
            "crossed-swords"
        );

        state
            .scoped_update_channel(
                space_id.clone(),
                channel_id.clone(),
                Some("plans".to_owned()),
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            icon_of(&listed(&state, &space_id).await, &channel_id),
            "crossed-swords"
        );
        state
            .scoped_update_channel(
                space_id.clone(),
                channel_id.clone(),
                None,
                None,
                Some("crown".to_owned()),
            )
            .await
            .unwrap();
        assert_eq!(
            icon_of(&listed(&state, &space_id).await, &channel_id),
            "crown"
        );
        state
            .scoped_update_channel(
                space_id.clone(),
                channel_id.clone(),
                None,
                None,
                Some(String::new()),
            )
            .await
            .unwrap();
        assert!(icon_of(&listed(&state, &space_id).await, &channel_id).is_null());

        for icon in ["Crown", "-crown", "crown-", "cr--own", "cr_own", " crown"] {
            assert!(matches!(
                state
                    .scoped_update_channel(
                        space_id.clone(),
                        channel_id.clone(),
                        None,
                        None,
                        Some(icon.to_owned()),
                    )
                    .await,
                Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
            ));
            assert!(matches!(
                state
                    .scoped_create_voice_channel(
                        space_id.clone(),
                        "lounge".to_owned(),
                        open(),
                        Some(icon.to_owned()),
                    )
                    .await,
                Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
            ));
        }
        let voice = state
            .scoped_create_voice_channel(
                space_id.clone(),
                "lounge".to_owned(),
                open(),
                Some("lute".to_owned()),
            )
            .await
            .unwrap();
        let voice_id = serde_json::to_value(voice).unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();
        let channels = listed(&state, &space_id).await;
        assert_eq!(icon_of(&channels, &voice_id), "lute");
        assert_eq!(channels["channels"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn category_lifecycle_and_channel_move_are_reflected_in_space_channels() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Category Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let created_channel = serde_json::to_value(created_channel).unwrap();
        let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();

        let created_category = state
            .scoped_create_category(space_id.clone(), "Topics".to_owned())
            .await
            .unwrap();
        let created_category = serde_json::to_value(created_category).unwrap();
        let category_id = created_category["categoryId"].as_str().unwrap().to_owned();
        assert_eq!(category_id.len(), 64);

        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        let categories = channels["categories"].as_array().unwrap();
        assert_eq!(categories.len(), 1);
        assert_eq!(categories[0]["categoryId"].as_str().unwrap(), category_id);
        assert_eq!(categories[0]["name"], "Topics");

        let renamed = state
            .scoped_rename_category(space_id.clone(), category_id.clone(), "Renamed".to_owned())
            .await
            .unwrap();
        let renamed = serde_json::to_value(renamed).unwrap();
        assert_eq!(renamed["operationId"].as_str().unwrap().len(), 64);

        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        assert_eq!(channels["categories"][0]["name"], "Renamed");

        let moved = state
            .scoped_move_channel(
                space_id.clone(),
                channel_id.clone(),
                Some(category_id.clone()),
                None,
                None,
            )
            .await
            .unwrap();
        let moved = serde_json::to_value(moved).unwrap();
        assert_eq!(moved["operationId"].as_str().unwrap().len(), 64);

        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        assert_eq!(
            channels["channels"][0]["categoryId"].as_str().unwrap(),
            category_id
        );

        let archived = state
            .scoped_archive_category(space_id.clone(), category_id)
            .await
            .unwrap();
        let archived = serde_json::to_value(archived).unwrap();
        assert_eq!(archived["operationId"].as_str().unwrap().len(), 64);

        let channels = state.scoped_space_channels(space_id).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        assert!(
            channels["categories"].as_array().unwrap().is_empty(),
            "an archived category must not be listed"
        );
        assert!(
            channels["channels"][0]["categoryId"].is_null(),
            "a channel placed in an archived category reads as uncategorised"
        );
    }

    #[tokio::test]
    async fn search_finds_a_sent_message_and_pages_with_the_hex_cursor() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Search Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let created_channel = serde_json::to_value(created_channel).unwrap();
        let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();

        for text in ["needle one", "needle two", "no match"] {
            state
                .scoped_send_message(space_id.clone(), channel_id.clone(), text.to_owned())
                .await
                .unwrap();
        }

        // One page at a time (limit 1), following `nextCursor`. Sends this
        // close together can tie on `created_at_ms`, so -- like
        // `scoped_spaces.rs`'s own `message_pages_follow_the_next_cursor_to_the_oldest_message`
        // -- only the *set* found across pages is asserted, never which
        // "needle" match lands on which page. A tie can also sort "no match"
        // oldest, and then the last page inspects only it and comes back
        // empty.
        let mut found_texts = Vec::new();
        let mut cursor = None;
        loop {
            let page = state
                .scoped_search_messages(
                    space_id.clone(),
                    channel_id.clone(),
                    "needle".to_owned(),
                    cursor,
                    1,
                )
                .await
                .unwrap();
            let page = serde_json::to_value(page).unwrap();
            let results = page["results"].as_array().unwrap();
            assert!(results.len() <= 1, "{page:?}");
            for result in results {
                found_texts.push(result["content"]["text"].as_str().unwrap().to_owned());
            }
            match page["nextCursor"].as_str() {
                Some(next) => {
                    assert_eq!(next.len(), 2 * ScopedMessageSearchCursor::ENCODED_BYTES);
                    cursor = Some(next.to_owned());
                }
                None => break,
            }
        }
        found_texts.sort_unstable();
        assert_eq!(found_texts, ["needle one", "needle two"]);
    }

    #[tokio::test]
    async fn join_policy_round_trips_and_rejects_an_unknown_value() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Policy Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();

        let policy = state.scoped_join_policy(space_id.clone()).await.unwrap();
        let policy = serde_json::to_value(policy).unwrap();
        assert_eq!(policy["policy"], "invite_only");

        let set = state
            .scoped_set_join_policy(space_id.clone(), "approval".to_owned())
            .await
            .unwrap();
        let set = serde_json::to_value(set).unwrap();
        assert_eq!(set["operationId"].as_str().unwrap().len(), 64);

        let policy = state.scoped_join_policy(space_id.clone()).await.unwrap();
        let policy = serde_json::to_value(policy).unwrap();
        assert_eq!(policy["policy"], "approval");

        assert!(matches!(
            state
                .scoped_set_join_policy(space_id, "not-a-policy".to_owned())
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
    }

    /// ADR 0055 plan slice S35d: the Space's history policy defaults to
    /// `all_retained`, round-trips through `scoped_set_history_policy`, and
    /// rejects an unknown value the same way the join policy does.
    #[tokio::test]
    async fn history_policy_round_trips_and_rejects_an_unknown_value() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("History Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();

        let policy = state.scoped_history_policy(space_id.clone()).await.unwrap();
        let policy = serde_json::to_value(policy).unwrap();
        assert_eq!(policy["policy"], "all_retained");

        let set = state
            .scoped_set_history_policy(space_id.clone(), "from_grant".to_owned())
            .await
            .unwrap();
        let set = serde_json::to_value(set).unwrap();
        assert_eq!(set["operationId"].as_str().unwrap().len(), 64);

        let policy = state.scoped_history_policy(space_id.clone()).await.unwrap();
        let policy = serde_json::to_value(policy).unwrap();
        assert_eq!(policy["policy"], "from_grant");

        assert!(matches!(
            state
                .scoped_set_history_policy(space_id, "not-a-policy".to_owned())
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
    }

    /// S8: choosing "all" at a join stores everything through the
    /// newest-first pass (`AllNewestFirst`), not the ordinary-sync `All`,
    /// and a shorter choice still stores its own window.
    #[tokio::test]
    async fn choosing_all_at_a_join_stores_the_newest_first_pass() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("All join".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let room_id = parse_scoped_room_id(&space_id).unwrap();

        state
            .scoped_choose_join_history(space_id.clone(), "all".to_owned())
            .await
            .unwrap();
        let window = state
            .app
            .store()
            .room_scoped_history_window_row(room_id)
            .unwrap()
            .expect("a join choice stores a window");
        assert_eq!(window.choice, RoomScopedHistoryChoice::AllNewestFirst);
        assert_eq!(window.since_ms, 0);
        assert!(window.windowed());

        state
            .scoped_choose_join_history(space_id, "last_7_days".to_owned())
            .await
            .unwrap();
        assert_eq!(
            state
                .app
                .store()
                .room_scoped_history_window_row(room_id)
                .unwrap()
                .unwrap()
                .choice,
            RoomScopedHistoryChoice::Last7Days
        );
    }

    /// ADR 0055 plan slice S17b: a join link cannot be created while this
    /// device's endpoint reports no shareable address -- the same
    /// `scoped_network_unavailable` as no network at all -- and a link whose
    /// endpoint hint is unusable is malformed input.
    #[test]
    fn join_link_endpoint_hint_failures_map_to_their_buckets() {
        use hub_app::ScopedEndpointHintError;

        let create = ScopedJoinLinkCreateError::EndpointHint(ScopedEndpointHintError::NoAddress);
        assert!(matches!(
            map_scoped_join_link_create_error(create),
            DesktopStateError::Scoped(ScopedErrorKind::NetworkUnavailable)
        ));
        assert!(matches!(
            map_scoped_join_link_error(ScopedJoinLinkError::InvalidEndpointHint),
            DesktopStateError::Scoped(ScopedErrorKind::InvalidInput)
        ));
        assert!(matches!(
            map_scoped_join_link_error(ScopedJoinLinkError::UnknownCriticalExtension { field: 5 }),
            DesktopStateError::Scoped(ScopedErrorKind::LinkNeedsNewerApp)
        ));
    }

    #[tokio::test]
    async fn pending_join_requests_start_empty_and_deny_of_an_unknown_requester_is_a_no_op() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Requests Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();

        let pending = state
            .scoped_pending_join_requests(space_id.clone())
            .await
            .unwrap();
        let pending = serde_json::to_value(pending).unwrap();
        assert!(pending["requests"].as_array().unwrap().is_empty());
        assert_eq!(pending["refusedCount"], 0);
        assert!(pending["lastRefusedAtMs"].is_null());

        let (_other_directory, other) = ready_state().await;
        let other_snapshot = serde_json::to_value(other.snapshot().unwrap()).unwrap();
        let other_account_id = other_snapshot["account"]["accountId"]
            .as_str()
            .unwrap()
            .to_owned();

        let denied = state
            .scoped_deny_join_request(space_id, other_account_id)
            .await
            .unwrap();
        let denied = serde_json::to_value(denied).unwrap();
        assert_eq!(denied["removed"], false);
    }

    /// The smallest valid PNG this codebase already trusts through the same
    /// `hub_net::validate_room_avatar` pipeline the scoped avatar path uses.
    /// A literal rather than built with the `image` crate's `PngEncoder`
    /// (what the hub-app-level `scoped_room::space_avatar_tests` uses):
    /// `image` is not a dependency of this crate.
    const SAMPLE_AVATAR_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

    #[tokio::test]
    async fn space_avatar_round_trips_set_image_and_clear() {
        let (_directory, state) = ready_state().await;
        state.initialize_content_storage().await.unwrap();
        let created = state
            .scoped_create_space("Avatar Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();

        let before = state
            .scoped_space_avatar_image(space_id.clone())
            .await
            .unwrap();
        let before = serde_json::to_value(before).unwrap();
        assert!(before["image"].is_null());

        let set = state
            .scoped_set_space_avatar(space_id.clone(), SAMPLE_AVATAR_BASE64.to_owned())
            .await
            .unwrap();
        let set = serde_json::to_value(set).unwrap();
        assert_eq!(set["operationId"].as_str().unwrap().len(), 64);

        let image = state
            .scoped_space_avatar_image(space_id.clone())
            .await
            .unwrap();
        let image = serde_json::to_value(image).unwrap();
        assert!(!image["image"].is_null(), "avatar image present: {image:?}");
        assert_eq!(image["image"]["mediaType"], "image/png");
        assert_eq!(
            image["image"]["dataBase64"].as_str().unwrap(),
            SAMPLE_AVATAR_BASE64,
            "a canonical base64 encoding round-trips byte for byte"
        );

        let cleared = state
            .scoped_clear_space_avatar(space_id.clone())
            .await
            .unwrap();
        let cleared = serde_json::to_value(cleared).unwrap();
        assert_eq!(cleared["operationId"].as_str().unwrap().len(), 64);

        let after = state.scoped_space_avatar_image(space_id).await.unwrap();
        let after = serde_json::to_value(after).unwrap();
        assert!(after["image"].is_null());
    }

    /// A Space avatar fetch ends when shutdown begins, as an attachment
    /// fetch does (see `scoped_attachment_fetch_ends_when_shutdown_begins`
    /// in `scoped_attachments.rs`): the parked download holds no `network`
    /// lock (R-DESK-2), so shutdown proceeds, and the download must end with
    /// it rather than run on a stopped network.
    #[tokio::test]
    async fn scoped_avatar_fetch_ends_when_shutdown_begins() {
        timeout(Duration::from_secs(60), async {
            let (_directory, state) = ready_networked_state().await;
            let state = Arc::new(state);
            let gate = DesktopAsyncContentTestGate::default();
            state
                .content_test_gates
                .lock()
                .await
                .during_scoped_avatar_fetch = Some(gate.clone());
            let fetch_state = Arc::clone(&state);
            let space_id = "01".repeat(32);
            let fetch =
                tokio::spawn(async move { fetch_state.scoped_fetch_space_avatar(space_id).await });
            timeout(SHORT_WAIT, gate.wait_until_entered())
                .await
                .expect("the avatar fetch must reach its gate");
            assert!(!fetch.is_finished());

            timeout(COMMAND_WAIT, state.shutdown_network())
                .await
                .expect("shutdown must not wait for a parked avatar fetch");
            assert!(matches!(
                timeout(SHORT_WAIT, fetch)
                    .await
                    .expect("the avatar fetch must end with shutdown")
                    .unwrap(),
                Err(DesktopStateError::Scoped(
                    ScopedErrorKind::NetworkUnavailable
                ))
            ));
        })
        .await
        .expect("avatar fetch shutdown test must not hang");
    }
}
