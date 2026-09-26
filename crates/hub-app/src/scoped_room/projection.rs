//! Scoped message projection and query use cases (ADR 0055 plan slice S7,
//! first half): read-only views over already-admitted scoped state --
//! Spaces, channels and channel messages -- built on the exact store reads
//! [`super::authoring`] already exposes and the same S3 reducer
//! ([`hub_room::reduce_scoped_space`]) [`super`]'s authoring paths fold
//! before authorizing a new operation. Nothing here authors, signs or
//! commits anything.
//!
//! # Category grouping and order (ADR 0055 plan slice S20)
//!
//! [`ScopedRoomUseCases::categories`] lists a Space's active categories;
//! [`ScopedRoomUseCases::channels`] groups and sorts its channel list by
//! them. Both apply the same `(order_key, id)` total order
//! `hub_core::fractional_index`'s module doc defines, and both resolve a
//! dangling or archived category reference to uncategorised on the read
//! side rather than dropping the channel or the reference -- see each
//! method's own doc for the full reasoning.
//!
//! # Message ordering and paging (G9)
//!
//! [`ScopedRoomUseCases::messages`] orders a channel's admitted `MESSAGE`
//! operations, across every author's writer lane, by
//! `(created_at_ms, operation_id)` ascending -- G9's own display order, with
//! `operation_id` as the tie-break clocks give no authority over. Pages are
//! served newest-first and bounded by [`MAX_SCOPED_MESSAGE_PAGE_MESSAGES`];
//! [`ScopedMessagePageRequest::before`] resumes strictly before a previous
//! page's oldest message.
//!
//! # Pending content, not errors
//!
//! A message's own operation (author, timestamp, message identity) is
//! always visible once the operation itself is admitted: the identity
//! (including the nonce) travels inside the operation's own
//! `MESSAGE_CREATED` publication, never only inside the (possibly
//! not-yet-arrived) encrypted object. Content resolution can still be
//! incomplete -- the encrypted channel object has not arrived yet, or this
//! device's own detached key grant has not -- and [`ScopedMessageContent`]
//! reports exactly that ([`ScopedMessageContent::ContentPending`] /
//! [`ScopedMessageContent::KeyPending`]) rather than treating either as an
//! error or silently dropping the message from the page. A payload that
//! *does* fully decrypt but does not decode as a well-formed
//! `hub_core::channel_message_payload::ChannelMessagePayload` (ADR 0055 plan
//! slice S23 -- a peer can sign and admit any bytes it likes inside an
//! otherwise-authorized channel object) gets the same non-error treatment,
//! as [`ScopedMessageContent::Malformed`]: one bad message's bytes never
//! fail the whole page.
//!
//! # Room/channel discovery
//!
//! [`ScopedRoomUseCases::list_spaces`] and [`ScopedRoomUseCases::channels`]
//! discover which rooms/channels this store has local state for through
//! [`hub_store::Store::room_scoped_known_rooms`] /
//! [`hub_store::Store::room_scoped_known_scopes`] -- durable, per-store reads
//! over the same `ROOM_SCOPED_ADMISSION_SCOPES` registry
//! [`hub_store::Store::commit_room_scoped_admission`] already populates as a
//! side effect of admitting anything for a scope. A channel's ID is read
//! back out of its `CHANNEL_AUTHORITY`-kind known scope. Every summary this
//! module returns is still re-derived fresh from the reducer on top of that
//! discovery, never trusted on its own: a room the local account is not a
//! member of, or a channel the reducer does not confirm exists, is silently
//! omitted rather than reported as a foreign or empty entry (see the
//! per-method docs).
//!
//! # Space membership (ADR 0055 plan slice S7a)
//!
//! [`ScopedRoomUseCases::space_members`] is the desktop's other missing
//! query (alongside local read markers, [`super::read_marker`]): a Space's
//! current member list. It is a view over exactly the membership
//! [`hub_room::ScopedSpaceState`] already folds
//! ([`hub_room::ScopedSpaceState::members`]), not new protocol, so an
//! account a kick, ban or leave removed (ADR 0055 plan slice S31b) is simply
//! no longer listed. Since ADR 0055 plan slice S33b each member also carries
//! the roles it holds and whether it is a system Admin, and
//! [`ScopedRoomUseCases::space_roles`] lists the roles themselves, from the
//! same fold.
//!
//! # Denied content (ADR 0055 plan slice S31b)
//!
//! A channel's messages are read from every writer lane of it this store
//! holds -- one per (account, membership incarnation), ADR 0055 plan slices
//! S34b and S34d ([`super::authoring::channel_writer_scopes`]) -- a removed
//! member's included, and judged against the channel's whole
//! content fold ([`super::authoring::fetch_channel_content_state`]). A
//! message that fold admits with effect shows as ever, with its author; one
//! it admits without effect -- written above its lane's cutoff, or resting
//! on something without effect -- is never listed, counted or searched. One
//! the fold holds back, because a denial ended its lane's membership
//! incarnation and that channel's cutoff record has not arrived yet, is
//! listed as [`ScopedMessageContent::ContentPending`] (not yet available)
//! rather than vanishing, is never counted unread and never matches a
//! search, and shows again or disappears once the record decides it.
//!
//! # History entitlement (ADR 0055 plan slice S35)
//!
//! What the local account reads of a channel's history is its
//! [`hub_room::ScopedSpaceState::channel_history`] there. Reading from its
//! join or grant on (`FROM_GRANT`), it is shown only the messages signed from
//! that anchor on ([`hub_room::ScopedChannelHistory::shows`]): an earlier
//! message stays admitted -- other messages' dependencies need it, and peers
//! keep serving it -- but is never listed, counted unread, marked read,
//! found by id or matched by a search
//! ([`ScopedRoomUseCases::visible_message_operations`]). Nothing
//! cryptographic enforces this inside the epoch that was current at the
//! anchor, whose key the account holds: like Matrix's `joined` history
//! visibility it relies on the honest client, and any member can hand history
//! on anyway.
//!
//! # Unread counts (ADR 0055 plan slice S7a)
//!
//! [`ScopedChannelSummary::unread_count`] lets a channel list paint an
//! unread badge without a second per-channel query, computed against the
//! local read marker ([`super::read_marker`]) and saturating at
//! [`MAX_SCOPED_CHANNEL_UNREAD_COUNT`] -- see that constant's own doc for
//! why counting stops there rather than walking a long channel's entire
//! history just to paint a badge.
//!
//! # Voice channels (plan milestone M12)
//!
//! [`ScopedChannelSummary`] names each channel's type and the local
//! account's voice standing in it, and [`ScopedRoomUseCases::voice_participants`]
//! lists who is in a voice channel now, read from the in-memory presence
//! book (`super::voice_presence`), never from the store.
//! [`ScopedVoiceLinkStatus`] is how each of this device's voice links stands
//! (`ScopedRoomUseCases::voice_links`, `super::voice_links`).
//!
//! # Delivery (ADR 0055 plan slice M07e1)
//!
//! Each of the local account's own messages carries its ticks,
//! [`ScopedMessageView::delivery`]: sent, or delivered once a device of
//! another account is known to hold it (owner decision 57; see
//! `super::delivery`). A page reads the delivery watermarks its own messages
//! need in one store read, never one per message.
//!
//! # Settings, deletion, reactions and pins (ADR 0055 plan slices S41c and S42c)
//!
//! A Space's and a channel's name are the current ones, and a channel
//! carries its topic and how many of its messages show as pinned. A
//! deleted channel is never listed, and neither is any channel of a deleted
//! Space, whose summary says it is deleted -- the owner's own is not listed
//! at all; reading a deleted channel's messages is refused
//! ([`ScopedRoomError::ChannelArchived`], [`ScopedRoomError::SpaceArchived`]).
//! Every message read carries the message's reaction chips and pinned flag
//! (`super::reactions`, `super::pins`).

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    channel_message_payload::{ChannelMessageAttachmentReference, ChannelMessagePayload},
    channel_object::{
        RoomScopedMessageIdBody, derive_channel_object_commitment_digest,
        derive_room_scoped_message_id,
    },
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    codec::decode_canonical_body,
    fractional_index::OrderKey,
    ids::{
        AccountId, CiphertextBlobHash, ContentId, DeviceId, RoomCategoryId, RoomChannelId, RoomId,
        RoomMessageId, RoomOperationId,
    },
    room::RoomName,
    room_channel::{RoomChannelName, RoomChannelTopic},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeKind,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType},
    room_scoped_operation::{RoomScopedOperationIdBody, SignedRoomScopedOperation},
};
use hub_crypto::DeviceKeyBundle;
use hub_net::HubTransportPath;
use hub_room::{
    ScopedRejectReason, ScopedSpaceMailboxRoute, ScopedSpaceRole, ScopedSpaceState,
    ScopedVoiceStanding,
};
use hub_store::{RoomScopedRoomOrigin, Store};

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, delivery::ScopedDeliveryWatermarks};

/// Bounds one [`ScopedRoomUseCases::messages`] page. A request naming a
/// larger `limit` is silently clamped down to this, never rejected.
pub const MAX_SCOPED_MESSAGE_PAGE_MESSAGES: usize = 100;

/// Cap on [`ScopedChannelSummary::unread_count`] (ADR 0055 plan slice S7a):
/// once counting a channel's unread messages reaches this many, it stops
/// rather than walking the rest of the channel's admitted history just to
/// paint a badge. Set equal to [`MAX_SCOPED_MESSAGE_PAGE_MESSAGES`] -- the
/// most messages [`ScopedRoomUseCases::messages`] itself ever hands a
/// caller in one page -- on the theory that a channel-list badge never
/// needs to distinguish "more unread than one page could show" from "a
/// great deal more"; either way a UI cannot display them all at once, so it
/// renders a ceiling glyph ("99+") once the count reaches this cap rather
/// than the exact number. The underlying scan this cap bounds the *result*
/// of still inherits [`super::authoring::SCOPED_ROOM_WORK_LIMIT`]/G6's own
/// per-scope ceiling, exactly like [`ScopedRoomUseCases::messages`]'s own
/// unpaged fetch already does; this slice's history sizes never approach
/// that ceiling, so a caller-visible count cap is the bound that actually
/// matters here.
pub const MAX_SCOPED_CHANNEL_UNREAD_COUNT: u32 = MAX_SCOPED_MESSAGE_PAGE_MESSAGES as u32;

/// A locally known Space, summarised for a room list: room ID, current
/// display name (ADR 0055 plan slice S41c: its latest rename, else its
/// genesis name), owner (when the genesis is admitted), and whether the
/// local account is the owner or a member. `channel_count` counts only
/// channels the reducer's own fold could confirm exist, are not deleted and
/// the local account reads (ADR 0055 plan slices S34d and S41c), never the
/// raw count of known `CHANNEL_AUTHORITY` scopes discovery found, and none
/// at all in a deleted Space. `avatar` is `None` for both
/// "never set" and "explicitly cleared", the same contract
/// `hub_room::ScopedSpaceState::space_avatar` itself already has (ADR 0055
/// plan slice S24b, owner decision 22).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceSummary {
    pub room_id: RoomId,
    pub name: RoomName,
    pub owner_account_id: Option<AccountId>,
    pub is_owner: bool,
    pub is_member: bool,
    /// The local account's own permission mask (ADR 0055 plan slice S33b,
    /// owner decision 30): the Space's default member mask united with its
    /// roles', every assignable bit for the owner and for an Admin
    /// (`hub_room::ScopedSpaceState::permission_of`), empty for a
    /// non-member.
    pub permissions: RoomPermissions,
    /// Whether the local account is a system Admin of the Space.
    pub is_admin: bool,
    pub channel_count: usize,
    pub avatar: Option<ScopedSpaceAvatarSummary>,
    /// Whether the Space's owner deleted it (ADR 0055 plan slice S41c, owner
    /// decision 72): its members see it as deleted and remove it by leaving.
    /// The owner's own deleted Space is never listed.
    pub archived: bool,
}

/// How this device is getting on with a Space the local account's directory
/// lists under a membership this device has not admitted yet -- one it holds
/// nothing of, or whose rejoin or acceptance has not reached it (ADR 0055
/// plan slices S37c and S37f).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedSyncingState {
    /// A session in the Space is live, or a dial toward one is in flight or
    /// waits out a retry after fewer than three failed dials.
    Connecting,
    /// Three dials failed since one last connected, and no session is live,
    /// or nothing could be dialed at all, or this device runs no session
    /// runtime.
    NoPeerReachable,
}

/// One Space the local account's directory lists live under a membership
/// this device has not admitted, and that the Space list does not show (ADR
/// 0055 plan slices S37c and S37f, owner decision 61): it is being fetched
/// from the account's other devices or a member. It shows no name, which
/// only the Space's own state carries. `since_ms` is when the account's
/// directory first recorded the membership.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSyncingSpace {
    pub room_id: RoomId,
    pub since_ms: u64,
    pub state: ScopedSyncingState,
}

/// The Space's current avatar, summarised for a Space list/detail view (ADR
/// 0055 plan slice S24b, owner decision 22). `media_type`/`pixel_width`/
/// `pixel_height`/`encoded_bytes` mirror the admitted image reference's own
/// plaintext facts (never the ciphertext's); `available` is the same custody
/// check [`ScopedAttachmentState::Available`]/`NotDownloaded` uses for an
/// attachment, folded to a plain `bool` here because an avatar has no
/// `Pending`/`Invalid` case to distinguish -- unlike an attachment
/// reference, its own admission *is* its liveness (see
/// [`hub_room::ScopedSpaceState::space_avatar`]'s own doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceAvatarSummary {
    pub operation_id: RoomOperationId,
    pub media_type: String,
    pub pixel_width: u16,
    pub pixel_height: u16,
    pub encoded_bytes: u32,
    pub available: bool,
}

/// One member of a locally known Space, for a member-list view (ADR 0055
/// plan slice S7a). `membership_operation_id` is the exact operation that
/// admitted this account -- the Space genesis (`SPACE_CREATED`) for the
/// owner, or that account's own `TARGET_INVITE_ACCEPTED` for anyone else --
/// read straight back out of [`hub_room::ScopedSpaceState::membership`],
/// which already folds it for the S3 reducer's own use; included here
/// because it is cheap (a map lookup on state this method already folds)
/// and genuinely useful to a caller (for example, to resolve "when/how did
/// this member join"). No join timestamp or display metadata exists on the
/// data model; roles do since ADR 0055 plan slice S33b (owner decision 30),
/// read from the same fold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceMember {
    pub account_id: AccountId,
    pub is_owner: bool,
    /// Whether `account_id` is the local account viewing this list.
    pub is_local: bool,
    pub membership_operation_id: RoomOperationId,
    /// Whether `account_id` is a system Admin: every assignable permission.
    /// The owner is a class of its own, never an Admin.
    pub is_admin: bool,
    /// Every role `account_id` holds, by role id in ascending order (see
    /// [`ScopedRoomUseCases::space_roles`]).
    pub role_ids: Vec<RoomOperationId>,
}

/// One of a Space's roles, summarised for a role list (ADR 0055 plan slice
/// S33b, owner decision 30): its id -- its definition's operation id, which
/// every assignment names -- its name and mask as its concurrent updates
/// resolve them (`hub_room::ScopedSpaceRole`), and how many current members
/// hold it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedRoleSummary {
    pub role_id: RoomOperationId,
    pub name: RoomChannelName,
    pub permissions: RoomPermissions,
    pub member_count: usize,
}

/// One of a Space's channel categories, summarised for a category list (ADR
/// 0055 plan slice S20): its id, name, and its place among its Space
/// siblings. Never archived -- see [`ScopedRoomUseCases::categories`]'s own
/// doc for why an archived category is left out entirely rather than
/// carrying an `archived: bool` flag here (a flag that would never actually
/// vary across a returned list is not information worth exposing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedCategorySummary {
    pub category_id: RoomCategoryId,
    pub name: RoomChannelName,
    /// This category's own fractional-index position among its Space
    /// siblings (`hub_core::fractional_index`). Exposed for the same reason
    /// [`ScopedChannelSummary::order_key`] is: nothing in this slice reorders
    /// a category itself (no `move_category` use case exists yet -- only a
    /// channel's own placement is expressed through neighbours, per
    /// [`ScopedRoomUseCases::move_channel`]), but hiding a value
    /// [`ScopedChannelSummary`] shows for the exact same kind of position
    /// would be an inconsistency, not a simplification.
    pub order_key: OrderKey,
}

/// A channel within one Space the local account reads, summarised for a
/// channel list (ADR 0055 plan slice S34d): one it does not read -- a
/// private channel it is outside of, or one it lost access to -- is never
/// listed, nor is a deleted one (ADR 0055 plan slice S41c).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedChannelSummary {
    pub channel_id: RoomChannelId,
    /// The channel's current name (ADR 0055 plan slice S41c): its latest
    /// rename, else the one its creation named.
    pub name: RoomChannelName,
    /// The channel's topic (ADR 0055 plan slice S41c, owner decision 70),
    /// `None` while none is set or since an empty one cleared it.
    pub topic: Option<RoomChannelTopic>,
    /// How many of the channel's messages this device shows as pinned (ADR
    /// 0055 plan slice S42c, owner decision 76): the live pins naming a
    /// message the local account's history shows with its content, each
    /// message once -- see `super::pins`.
    pub pinned_count: u32,
    /// Whether the channel is private: no live grant to everyone reaches it
    /// (ADR 0055 plan slice S36c, owner decision 32;
    /// [`hub_room::ScopedSpaceState::is_private`]).
    pub is_private: bool,
    /// How the local account may use the channel (ADR 0055 plan slice S34d,
    /// owner decision 32; [`hub_room::ScopedSpaceState::channel_access`]):
    /// read-write, or read-only, where
    /// [`super::ScopedRoomUseCases::send_text`] refuses to post.
    pub mode: RoomChannelAccessMode,
    /// The channel's type (plan milestone M12, ADR 0055 owner decision 43),
    /// text or voice, the one its creation named for good.
    pub channel_type: RoomChannelType,
    /// How the local account may take part in a voice channel now
    /// ([`hub_room::ScopedSpaceState::voice_standing`]): listen, or speak
    /// too. `None` for a text channel, and for an account without
    /// `join_voice`, which may see the channel but not join it.
    pub voice_standing: Option<ScopedVoiceStanding>,
    /// Unread message count for the local account in this channel (ADR
    /// 0055 plan slice S7a), saturating at
    /// [`MAX_SCOPED_CHANNEL_UNREAD_COUNT`]: a value equal to the cap means
    /// "at least this many", never an exact count, so a UI renders it as a
    /// ceiling ("99+") rather than a bare number once it hits the cap.
    /// Computed against the local read marker ([`super::read_marker`]) --
    /// itself local to this device, never synced (see that module's own
    /// doc for why) -- so this count, like the marker underneath it, is
    /// correct for the device you are using and nothing promises it agrees
    /// with any other device of the same account.
    pub unread_count: u32,
    /// This channel's current category (ADR 0055 plan slice S20), already
    /// resolved to `None` (uncategorised) whenever the raw
    /// `CHANNEL_PLACEMENT_SET` names no category, names one this device has
    /// not admitted `CATEGORY_CREATED` for, or names one that has since been
    /// archived -- see [`ScopedRoomUseCases::channels`]'s own doc for why
    /// the read side, not the reducer, resolves that rule. A channel with no
    /// admitted placement at all (never moved since `create_channel`) is
    /// `None` here too.
    pub category_id: Option<RoomCategoryId>,
    /// This channel's own fractional-index position within `category_id`
    /// (or within the uncategorised bucket, when `category_id` is `None`).
    /// A channel with no admitted placement at all seeds at
    /// [`OrderKey::first`], the same default
    /// `hub_room::ScopedSpaceState::channel_placement`'s own doc comment
    /// describes for "never placed". Two channels can legitimately carry
    /// the identical key (concurrent moves to the same spot, or two
    /// never-placed channels both defaulting here); [`ScopedRoomUseCases::channels`]'s
    /// own returned order always tie-breaks an equal key by `channel_id`,
    /// exactly the `(order_key, id)` total order
    /// `hub_core::fractional_index`'s module doc requires.
    pub order_key: OrderKey,
}

/// One participant of a voice channel (plan slice V4, ADR 0055 owner
/// decision 45), for the channel's participant list: the account, the device
/// it takes part from, its own mute and deafen flags, and since when it takes
/// part as far as this device knows -- the creation time of the first state
/// of its participation this device held, which is the participation's start
/// whenever this device heard of it from its first state on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedVoiceParticipant {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub muted: bool,
    pub deafened: bool,
    pub since_ms: u64,
}

/// One Space member's online presence (plan slice S44e, ADR 0055 owner
/// decisions 77 to 81; see `super::space_presence`): whether one of its
/// devices announced itself less than 150 seconds ago, its last seen -- the
/// signed creation time of its newest state, clamped to its receipt, `None`
/// when it hid it or was never seen -- and, only while it is online and this
/// device holds a live session with it, that session's link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedMemberPresence {
    pub account_id: AccountId,
    pub online: bool,
    pub last_seen_ms: Option<u64>,
    pub link: Option<ScopedPeerLink>,
}

/// The link of this device's newest live session with a member (plan slice
/// S44e, ADR 0055 owner decision 81), read from the connection when asked:
/// its path, and its round-trip time when the link has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedPeerLink {
    pub path: HubTransportPath,
    pub rtt_ms: Option<u32>,
}

/// One voice link of this device (plan slice V5b, ADR 0055 owner decision
/// 50): the device another participant of its voice channel takes part
/// from, and how this device's link to it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedVoiceLinkStatus {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub state: ScopedVoiceLinkState,
}

/// How one voice link stands (see `super::voice_links`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedVoiceLinkState {
    /// This device, the lower of the pair, dials the peer device now or
    /// once its first dial's jitter has passed.
    Dialing,
    /// The peer device, the lower of the pair, dials this one.
    AwaitingPeer,
    /// The link is open on `path`; `initiator` when this device dialed it.
    Connected {
        path: HubTransportPath,
        initiator: bool,
    },
    /// This device dials again once the backoff after `reason` has passed.
    Retrying { reason: ScopedVoiceLinkRetry },
}

/// Why a voice link waits to be dialed again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedVoiceLinkRetry {
    /// A dial or an open link failed.
    Failed,
    /// The peer device held its most links and named when to try again.
    Busy,
}

/// The total order [`ScopedRoomUseCases::channels`] sorts its returned list
/// by (ADR 0055 plan slice S20): grouped by category bucket, then within a
/// bucket by `(order_key, channel_id)` -- see that method's own doc for the
/// full reasoning. `category` is `None` for the uncategorised bucket, which
/// this type's derived [`Ord`] places *before* every named category
/// (`Option`'s own derived order: `None < Some(_)`); when it is `Some`, the
/// pair is `(that category's own order key, its id)`, the same
/// `(order_key, id)` tie-break rule applied one level up. Never constructed
/// as a value a caller keeps -- it exists only to decorate a
/// [`ScopedChannelSummary`] for one sort call, then is discarded.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ChannelSortKey {
    category: Option<(OrderKey, RoomCategoryId)>,
    order_key: OrderKey,
    channel_id: RoomChannelId,
}

/// Opaque resume position for [`ScopedRoomUseCases::messages`] paging: the
/// `(created_at_ms, operation_id)` key (G9) of the oldest message already
/// delivered. Round-trip only for an external caller -- construct nothing
/// directly; pass back exactly what a previous
/// [`ScopedMessagePage::next_cursor`] returned, either as the value itself
/// or, across a process boundary such as the desktop's IPC, as the bytes
/// [`Self::encode`] wrote and [`Self::decode`] reads back. This same
/// coordinate is ADR 0055 plan slice S7a's local read-marker position (see
/// [`super::read_marker`]): a marker is "the cursor of the last message
/// marked read", so this one type serves both a message page's resume
/// point and a channel's read marker rather than the crate inventing two
/// notions of "where in the channel is this".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedMessageCursor {
    created_at_ms: u64,
    operation_id: RoomOperationId,
}

/// Length of [`ScopedMessageCursor::encode`]'s output: `created_at_ms` as
/// eight big-endian bytes, then the 32-byte operation id.
const SCOPED_MESSAGE_CURSOR_BYTES: usize = 8 + 32;

impl ScopedMessageCursor {
    /// Length of [`Self::encode`]'s output, for a caller that checks a
    /// carried token's size before decoding it.
    pub const ENCODED_BYTES: usize = SCOPED_MESSAGE_CURSOR_BYTES;

    /// This cursor's fixed-size byte form (ADR 0055 plan slice S7b1a), for a
    /// caller that has to carry it across a process boundary and hand it
    /// back unchanged -- the desktop's IPC. Still opaque to that caller:
    /// only [`Self::decode`] reads it.
    #[must_use]
    pub fn encode(self) -> [u8; SCOPED_MESSAGE_CURSOR_BYTES] {
        let mut encoded = [0; SCOPED_MESSAGE_CURSOR_BYTES];
        encoded[..8].copy_from_slice(&self.created_at_ms.to_be_bytes());
        encoded[8..].copy_from_slice(self.operation_id.as_bytes());
        encoded
    }

    /// Reads back [`Self::encode`]'s output; `None` for any other length.
    /// Every value of the right length decodes: a cursor is only a G9
    /// position to page before, never a capability, so a forged one pages
    /// from a made-up position and grants nothing
    /// [`ScopedRoomUseCases::messages`]'s own channel-access gate would not.
    #[must_use]
    pub fn decode(encoded: &[u8]) -> Option<Self> {
        let encoded: &[u8; SCOPED_MESSAGE_CURSOR_BYTES] = encoded.try_into().ok()?;
        let mut created_at_ms = [0; 8];
        created_at_ms.copy_from_slice(&encoded[..8]);
        let mut operation_id = [0; 32];
        operation_id.copy_from_slice(&encoded[8..]);
        Some(Self::new(
            u64::from_be_bytes(created_at_ms),
            RoomOperationId::from_bytes(operation_id),
        ))
    }

    /// Builds a cursor from its raw `(created_at_ms, operation_id)`
    /// position (G9). `pub(super)`, not `pub`: an external caller still
    /// only ever round-trips a cursor this crate already handed it (see
    /// this type's own doc above); internal crate code that builds one
    /// fresh -- [`ScopedRoomUseCases::messages`] from an admitted
    /// operation, [`super::read_marker`] from a durable
    /// `hub_store::RoomScopedReadMarkerPosition` -- uses this constructor
    /// instead of a field literal so both stay in exactly one place.
    pub(super) const fn new(created_at_ms: u64, operation_id: RoomOperationId) -> Self {
        Self {
            created_at_ms,
            operation_id,
        }
    }

    /// This cursor's own `created_at_ms` half of its G9 position.
    /// `pub(super)` for the same reason as [`Self::new`]: meaningful to
    /// [`super::read_marker`]'s own durable storage, never to an external
    /// caller, who only ever treats a cursor as opaque.
    pub(super) const fn created_at_ms(&self) -> u64 {
        self.created_at_ms
    }

    /// This cursor's own `operation_id` half of its G9 position. See
    /// [`Self::created_at_ms`].
    pub(super) const fn operation_id(&self) -> RoomOperationId {
        self.operation_id
    }
}

/// One [`ScopedRoomUseCases::messages`] page request. `before: None` asks
/// for the newest page; `limit` is clamped into
/// `1..=MAX_SCOPED_MESSAGE_PAGE_MESSAGES` (a request for `0` becomes `1`,
/// never the maximum, so an accidental default cannot silently widen into a
/// full page).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedMessagePageRequest {
    pub before: Option<ScopedMessageCursor>,
    pub limit: usize,
}

/// A message's resolved content, or exactly why it is not resolved yet, or
/// that there is deliberately no content to resolve at all (ADR 0055 plan
/// slice S21's [`Self::Deleted`]), or that what did decrypt does not even
/// parse (ADR 0055 plan slice S23's [`Self::Malformed`]). None of the four
/// is an error: the message's own operation (and so its identity, author
/// and timestamp) is already known either way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedMessageContent {
    /// The encrypted channel object and this device's own detached key
    /// grant were both present locally, decrypted successfully, and the
    /// decrypted bytes decoded as a well-formed
    /// [`ChannelMessagePayload`] (ADR 0055 plan slice S23, owner decision
    /// 21). For a message with a current edit (ADR 0055 plan slice S21,
    /// [`ScopedMessageView::edited`]), this is the *edit's* payload,
    /// resolved from the edit's own object -- never the original create's.
    ///
    /// `text` and `attachments` mirror the payload's own shape exactly
    /// (optional text plus a list of references, never both empty -- the
    /// payload's own `validate_shape` already guarantees that on the wire)
    /// rather than a separate sibling variant for attachment-only content: a
    /// real message can carry a caption alongside its attachments, and a
    /// single variant covering every combination needs no reshape to add
    /// attachment-only or text-plus-attachment messages later. `attachments`
    /// here is exactly what the payload claims -- never checked against
    /// `hub_room::ScopedSpaceState::attachment_origin`, or against whether
    /// this device can actually fetch and decrypt the referenced blob; that
    /// resolution is ADR 0055 plan slice S23b2's job (see the module's own
    /// "Pending content, not errors" section and
    /// [`ScopedMessageAttachmentReference`]'s own doc).
    Available {
        text: Option<String>,
        attachments: Vec<ScopedMessageAttachmentReference>,
    },
    /// The channel object is durable locally, but this device has no
    /// detached key grant for it yet (or the author's current device
    /// manifest -- needed to verify the grant's signature -- has not been
    /// registered locally; see [`super::ScopedRoomUseCases::resolve_authority`]
    /// via [`super::ScopedRoomUseCases::register_account_authority`]).
    KeyPending,
    /// The encrypted channel object itself has not arrived locally yet --
    /// or, since ADR 0055 plan slice S31b, the message is held back: a
    /// kick, ban or leave ended its lane's membership incarnation and this
    /// channel's cutoff record for that denial has not arrived, so whether
    /// the message stays is not decided yet (see the module doc's "Denied
    /// content"). Either way more evidence arriving resolves it.
    ContentPending,
    /// This message has an admitted tombstone
    /// (`hub_room::ScopedSpaceState::is_message_deleted`, ADR 0055 plan
    /// slice S21). Deliberately not "content that happens to be empty":
    /// this device never fetches the channel object, resolves the
    /// channel's epoch key, or attempts decryption for a deleted message at
    /// all -- deletion short-circuits content resolution entirely, the
    /// same "moderation acts on a message's identity, not its bytes"
    /// boundary `hub_core::channel_tombstone`'s own module doc already
    /// draws (a tombstone carries a message identity, never ciphertext).
    /// Wins unconditionally over any edit -- see
    /// [`ScopedMessageView::edited`]'s own doc for what that means for a
    /// deleted message's `edited` flag.
    Deleted,
    /// The encrypted channel object and this device's own epoch key were
    /// both present, and decryption itself succeeded (the AEAD tag and the
    /// canonical identity prefix both checked out -- see
    /// `hub_crypto::channel_object::open_channel_object`), but the bytes
    /// after that prefix do not decode as a well-formed
    /// [`ChannelMessagePayload`]: wrong framing, trailing bytes, a
    /// non-canonical encoding, or an attachment reference that fails its
    /// own shape check (ADR 0055 plan slice S23).
    ///
    /// Unlike [`Self::KeyPending`]/[`Self::ContentPending`], more evidence
    /// arriving can never turn this into [`Self::Available`]: the same
    /// signed, admitted operation decrypts to the same bytes every time, so
    /// this is a terminal read, not a transient one. This device's own
    /// authoring ([`super::ScopedRoomUseCases::send_text`]/
    /// [`super::ScopedRoomUseCases::edit_text`]) never produces one --
    /// but a channel member is authorized to publish a `MESSAGE_CREATED`/
    /// `MESSAGE_EDITED` object at all, and admission never decrypts one to
    /// check what is inside (encryption is exactly what keeps its content
    /// from the reducer in the first place), so nothing stops a peer from
    /// signing and admitting arbitrary bytes there. Reporting a distinct
    /// content state here -- rather than failing [`ScopedRoomUseCases::messages`]'s
    /// whole page with a [`ScopedProjectionError`] -- keeps one bad message
    /// from making every other message in the same page unreadable, the
    /// same "pending content, not errors" boundary this module already
    /// draws for [`Self::KeyPending`]/[`Self::ContentPending`].
    Malformed,
}

/// One attachment's binding, read back out of a decoded
/// [`ChannelMessagePayload`] (ADR 0055 plan slice S23, owner decision 21),
/// resolved against locally admitted state (ADR 0055 plan slice S23b2). A
/// read-side mirror of [`ChannelMessageAttachmentReference`] -- not that
/// type itself, so that this slice's own [`state`](Self::state) field, and
/// any later slice's own extensions, never reach back into `hub-core`'s own
/// wire type, exactly how [`ScopedMessageContent::Available`]'s `text` is a
/// plain `String` rather than the wire's own bounded
/// `hub_core::channel_message_payload::ChannelMessageText`. Drops the wire
/// type's own `version` field for the same reason every other view in this
/// module drops one: a framing detail, never something a reader acts on.
///
/// Every field except [`state`](Self::state) is exactly what the message's
/// own author's encrypted payload claims, unconditionally -- a peer is
/// authorized to publish a `MESSAGE_CREATED` object referencing *any*
/// operation id at all, so `origin_operation_id`/`content_id`/
/// `ciphertext_blob_hash`/`ciphertext_bytes`/`plaintext_bytes` are never
/// independently checked against anything here. `plaintext_bytes` in
/// particular is the content container's own full authenticated plaintext
/// count -- it *includes* the canonical identity prefix every channel
/// object's plaintext starts with (see
/// [`hub_crypto::encrypt_channel_attachment_with_epoch`]'s own doc comment),
/// not the plain file size; a UI wanting the file's own size must resolve
/// the attachment (`hub_app::scoped_room::export_scoped_attachment`,
/// [`hub_crypto::VerifiedChannelAttachment::file_bytes`]) rather than
/// subtracting some fixed constant from this field, since the identity
/// prefix this counts is not a fixed size (see that field's own encoding).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMessageAttachmentReference {
    pub origin_operation_id: RoomOperationId,
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub plaintext_bytes: u64,
    pub file_name: String,
    pub media_type: String,
    /// The account that authored the attachment's admitted `ATTACHMENT`
    /// origin -- the one member certain to hold its ciphertext, whom a fetch
    /// no connected peer can serve dials directly (ADR 0055 plan slice S27).
    /// `None` while this fold has no such origin, which is every state but
    /// [`ScopedAttachmentState::Available`]/`NotDownloaded` and an origin in
    /// another channel.
    pub origin_account_id: Option<AccountId>,
    /// Whether this reference actually resolves to something usable (ADR
    /// 0055 plan slice S23b2). See [`ScopedAttachmentState`]'s own doc
    /// comment for what each state means and how it is decided.
    pub state: ScopedAttachmentState,
}

/// One attachment reference's resolved availability (ADR 0055 plan slice
/// S23b2), decided by
/// [`ScopedRoomUseCases::resolve_scoped_message_attachment`] against this
/// device's own locally admitted state -- never by trusting the payload
/// alone, since a channel member is authorized to publish a
/// `MESSAGE_CREATED` object whose references name anything at all
/// (`hub_room::scoped_space::authorize_attachment`'s own doc comment makes
/// this exact point for the admission side; this is its read-side
/// counterpart). No state here is ever an error: an unresolvable or
/// unusable reference is [`Self::Invalid`], reported like any other content
/// fact, never a reason to fail the whole page -- the same "pending
/// content, not errors" discipline this module's own top-level doc section
/// already applies to [`ScopedMessageContent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedAttachmentState {
    /// The reference names an admitted `ATTACHMENT` origin in this same
    /// message's own channel, and this device currently holds its
    /// ciphertext blob locally (a durable
    /// `hub_store::PhysicalBlobOwnerKind::ScopedAttachment` custody record
    /// exists for it) -- ready to export
    /// (`hub_app::scoped_room::export_scoped_attachment`).
    Available,
    /// The reference names an admitted `ATTACHMENT` origin in this same
    /// channel, but this device does not currently hold its ciphertext
    /// blob. Always the state today for an attachment authored by another
    /// device: fetching one over a scoped session is ADR 0055 plan slice
    /// S23c, not yet implemented.
    NotDownloaded,
    /// `origin_operation_id` does not resolve to *any* admitted operation
    /// this device knows about yet -- it may simply not have synced. Unlike
    /// [`Self::Invalid`], more evidence arriving later can turn this into
    /// one of the other three states.
    Pending,
    /// `origin_operation_id` resolves to something this device has already
    /// admitted, but not to a usable attachment origin in this message's
    /// own channel: either it names an operation admitted in a *different*
    /// channel entirely, or it names an admitted operation that is not an
    /// `ATTACHMENT` origin at all (a message create, a governance action,
    /// anything else). Terminal, unlike [`Self::Pending`]: the named
    /// operation's own kind and scope never change once admitted, so no
    /// amount of further sync ever turns this into one of the other three
    /// states.
    Invalid,
}

/// How far one of the local account's own messages got (ADR 0055 plan slice
/// M07e1, owner decision 57): the double tick. Never whether it was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedMessageDelivery {
    /// Authored and committed on a device of the local account; no device of
    /// another account is known to hold it yet.
    Sent,
    /// A device of another account holds it. Neither the local account's own
    /// other devices nor a mailbox accepting it ever make a message this.
    Delivered,
}

/// One projected scoped message. Mentions and thread parents are deferred
/// and simply do not exist as scoped operations yet, so this view carries
/// no placeholder fields for them. Edit and delete (ADR 0055 plan slice S21)
/// *are* modelled, in `content` and `edited` below, and so are reactions and
/// pins (ADR 0055 plan slices S41c and S42c), in `reactions` and `pinned`.
///
/// `message_id`, `create_operation_id`, `author_account_id`,
/// `author_device_id` and `created_at_ms` are always this message's
/// original `MESSAGE_CREATED`'s own values, whatever `content`/`edited`
/// say: G9 ordering and a message's authorship never change underneath an
/// edit (see [`ScopedRoomUseCases::messages`]'s own "Message ordering and
/// paging" doc), and a tombstone carries no authorship of its own to begin
/// with (`hub_core::channel_tombstone`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMessageView {
    pub message_id: RoomMessageId,
    pub create_operation_id: RoomOperationId,
    pub author_account_id: AccountId,
    pub author_device_id: DeviceId,
    pub created_at_ms: u64,
    pub content: ScopedMessageContent,
    /// Whether `content` reflects an admitted `MESSAGE_EDITED` revision
    /// rather than this message's original create text (ADR 0055 plan
    /// slice S21) -- the flag a desktop rendering this view needs to show
    /// "(edited)" next to a message. Always `false` once `content` is
    /// [`ScopedMessageContent::Deleted`]: delete beats edit
    /// unconditionally (`hub_room::ScopedSpaceState::is_message_deleted`
    /// wins over `message_edit` regardless of which order the two were
    /// admitted in), so a deleted message never also reports its last
    /// edit.
    pub edited: bool,
    /// The message's ticks (ADR 0055 plan slice M07e1): `None` for a message
    /// another account authored, else whether a device of another account is
    /// known to hold it ([`ScopedMessageDelivery`]).
    pub delivery: Option<ScopedMessageDelivery>,
    /// The message's reaction chips (ADR 0055 plan slice S42c, owner
    /// decision 74), in the order each emoji was first presented, at most
    /// [`super::MAX_SCOPED_REACTION_CHIPS`]: only what this device decrypts
    /// counts, and a deleted or held-back message has none (see
    /// `super::reactions`).
    pub reactions: Vec<ScopedReactionSummary>,
    /// Whether a live pin names the message (ADR 0055 plan slice S42c, owner
    /// decision 76); never for a deleted or held-back message.
    pub pinned: bool,
}

/// One emoji's reaction chip on a message (ADR 0055 plan slice S42c, owner
/// decision 74): how many accounts' reactions with it count, and whether the
/// local account's does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedReactionSummary {
    pub emoji: String,
    pub count: u32,
    pub reacted_by_me: bool,
}

/// One [`ScopedRoomUseCases::messages`] page: newest-first, bounded by
/// [`MAX_SCOPED_MESSAGE_PAGE_MESSAGES`]. `next_cursor` is `Some` iff strictly
/// older messages remain locally.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMessagePage {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub messages: Vec<ScopedMessageView>,
    pub next_cursor: Option<ScopedMessageCursor>,
}

/// Typed errors specific to this module's query methods.
/// [`super::ScopedRoomError`] already models every store/authorization/crypto
/// failure this module's reads can hit; this only adds the handful of
/// projection-only failure shapes that error does not (and, per the S7
/// brief, must not) cover.
#[derive(Debug, thiserror::Error)]
pub enum ScopedProjectionError {
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    #[error(transparent)]
    Publication(#[from] hub_core::channel_publication::ChannelPublicationError),
    /// An admitted `MESSAGE` operation's publication carried no message
    /// identity. Unreachable for any operation `authorize_scoped_operation`
    /// actually admitted (`decode_scoped_channel_publication`'s own shape
    /// validation requires one for a `WRITER_LANE`-scope `MESSAGE_REVISION`
    /// object), kept as a typed refusal rather than a panic or a silent skip
    /// in case that invariant is ever violated by a future change.
    #[error("admitted message operation carries no message identity")]
    MissingMessageIdentity,
}

impl ScopedRoomUseCases {
    /// Every Space this store has locally admitted anything for
    /// ([`hub_store::Store::room_scoped_known_rooms`]) that the local
    /// account currently owns or is a member of. A known room this store
    /// never actually admitted a genesis for (its own scope was registered
    /// only by, say, a channel object or key grant that arrived out of
    /// order), or one the local account is not a member of, is silently
    /// omitted rather than reported as an empty/foreign entry. So is a
    /// deleted Space the local account owns (ADR 0055 plan slice S41c): its
    /// members see theirs as [`ScopedSpaceSummary::archived`] until they
    /// leave it, but its owner, who cannot leave, has nothing left to do
    /// with it.
    ///
    /// Each Space is folded from its Space scope and each channel from that
    /// and its own authority scope, the folds authoring keeps warm, never
    /// the whole room at once: a Space, or a channel, whose fold holds more
    /// operations than the reducer folds at once
    /// (`hub_room::MAX_SCOPED_SPACE_OPERATIONS`) is left out, or not
    /// counted, rather than failing the list.
    ///
    /// ADR 0055 plan slice S37c: a Space whose current incarnation the local
    /// account's directory lists as left -- a leave or removal another device
    /// of the account recorded -- is left out too, while this device's own
    /// state still shows the membership (`super::space_directory`). A
    /// directory this device cannot read hides nothing.
    pub fn list_spaces(&self) -> Result<Vec<ScopedSpaceSummary>, ScopedProjectionError> {
        let store = self.app.store();
        let local_account_id = self.local_account_id()?;
        let room_ids = store
            .room_scoped_known_rooms()
            .map_err(ScopedRoomError::from)?;
        let directory = self.space_directory().ok();
        let mut summaries = Vec::new();
        for room_id in room_ids {
            let space = [authoring::space_scope(room_id)];
            let folded = authoring::fetch_state(&self.app, room_id, &space);
            let Some(state) = unless_past_ceiling(folded, room_id, None)? else {
                continue;
            };
            let Some(name) = state.name() else {
                continue;
            };
            if !state.is_member(local_account_id) {
                continue;
            }
            let hidden = directory.as_deref().is_some_and(|directory| {
                super::space_directory::space_hidden(directory, &state, local_account_id)
            });
            if hidden {
                continue;
            }
            let owner_account_id = state.owner_account_id();
            let archived = state.is_archived();
            if archived && owner_account_id == Some(local_account_id) {
                continue;
            }
            let mut channel_count = 0;
            for channel_id in known_channel_ids(store, room_id)? {
                if archived {
                    break;
                }
                let folded = authoring::fetch_state(
                    &self.app,
                    room_id,
                    &[space[0], authoring::channel_scope(room_id, channel_id)],
                );
                let Some(channel) = unless_past_ceiling(folded, room_id, Some(channel_id))? else {
                    continue;
                };
                let counts = !channel.is_channel_archived(channel_id)
                    && channel
                        .channel_access(local_account_id, channel_id)
                        .is_some();
                channel_count += usize::from(counts);
            }
            let avatar = match state.space_avatar() {
                Some(current) => Some(ScopedSpaceAvatarSummary {
                    operation_id: current.operation_id,
                    media_type: super::space_avatar::space_avatar_media_type_string(
                        current.avatar.image.media_type,
                    )
                    .to_owned(),
                    pixel_width: current.avatar.image.pixel_width,
                    pixel_height: current.avatar.image.pixel_height,
                    encoded_bytes: current.avatar.image.encoded_bytes,
                    available: self
                        .scoped_attachment_blob_is_local(current.avatar.ciphertext_blob_hash)?,
                }),
                None => None,
            };
            summaries.push(ScopedSpaceSummary {
                room_id,
                name: name.clone(),
                owner_account_id,
                is_owner: owner_account_id == Some(local_account_id),
                is_member: true,
                permissions: state
                    .permission_of(local_account_id)
                    .unwrap_or(RoomPermissions::NONE),
                is_admin: state.is_admin(local_account_id),
                channel_count,
                avatar,
                archived,
            });
        }
        Ok(summaries)
    }

    /// Every Space the local account's directory lists live under an
    /// incarnation this device has not admitted, and that [`Self::list_spaces`]
    /// does not show -- this device holds no genesis of it, or its state shows
    /// the account no member there, as after a rejoin on another device or
    /// while its acceptance waits here (ADR 0055 plan slices S37c and S37f,
    /// `super::space_directory`'s "Needs sync"): the placeholders a Space list
    /// shows while this device fetches them from the account's other devices
    /// or the directory's hinted members. Each carries how the session
    /// runtime is getting on with it, which it reports on every reconcile
    /// pass; a Space no running runtime reported on has no peer reachable. A
    /// Space listed under several incarnations shows once, since the earliest
    /// of them.
    pub fn syncing_spaces(&self) -> Result<Vec<ScopedSyncingSpace>, ScopedProjectionError> {
        let directory = self.space_directory()?;
        let local_account_id = self.local_account_id()?;
        let mut syncing: Vec<ScopedSyncingSpace> = Vec::new();
        for entry in directory.entries() {
            let room_id = entry.room_id;
            if let Some(listed) = syncing.iter_mut().find(|space| space.room_id == room_id) {
                listed.since_ms = listed.since_ms.min(entry.joined_at_ms);
                continue;
            }
            let space = [authoring::space_scope(room_id)];
            let folded = authoring::fetch_state(&self.app, room_id, &space);
            let state = unless_past_ceiling(folded, room_id, None)?;
            let shown = state.as_deref().is_some_and(|state| {
                state.genesis_operation_id().is_some() && state.is_member(local_account_id)
            });
            let needs_sync =
                super::space_directory::space_needs_sync(&directory, room_id, state.as_deref());
            if shown || !needs_sync {
                continue;
            }
            let state = self
                .app
                .scoped_room_runtime
                .bootstrap_state(room_id)
                .unwrap_or(ScopedSyncingState::NoPeerReachable);
            syncing.push(ScopedSyncingSpace {
                room_id,
                since_ms: entry.joined_at_ms,
                state,
            });
        }
        Ok(syncing)
    }

    /// `room_id`'s current, active categories (ADR 0055 plan slice S20), in
    /// the same `(order_key, category_id)` total order
    /// `hub_core::fractional_index`'s module doc defines and [`Self::channels`]'s
    /// own grouped list uses to place each category's bucket. Archived
    /// categories are left out entirely, not merely flagged: archiving is
    /// terminal (nothing ever resurrects one), so an archived category can
    /// never again be any channel's active bucket -- [`Self::channels`]
    /// itself resolves a placement naming one as uncategorised -- and
    /// showing a category nothing can be grouped under, or acted on further,
    /// in a live list would be a dead entry. This mirrors what the legacy
    /// (pre-scoped) category projection's own `!category.archived` filter
    /// did, before that projection was deleted.
    pub fn categories(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedCategorySummary>, ScopedProjectionError> {
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
        let mut categories: Vec<ScopedCategorySummary> = state
            .categories()
            .filter(|(_, category)| !category.archived)
            .map(|(category_id, category)| ScopedCategorySummary {
                category_id,
                name: category.name.clone(),
                order_key: category.order_key.clone(),
            })
            .collect();
        categories.sort_by(|a, b| {
            a.order_key
                .cmp(&b.order_key)
                .then_with(|| a.category_id.cmp(&b.category_id))
        });
        Ok(categories)
    }

    /// Every channel of `room_id` this store has locally admitted a
    /// `CHANNEL_AUTHORITY` scope for
    /// ([`hub_store::Store::room_scoped_known_scopes`]) that the reducer's
    /// own fold confirms actually exists, with whether the local account
    /// currently holds access to each. A deleted channel, and every channel
    /// of a deleted Space, is left out (ADR 0055 plan slice S41c), and so is
    /// a channel whose authority or content fold holds more operations than
    /// the reducer folds at once (`hub_room::MAX_SCOPED_SPACE_OPERATIONS`):
    /// its own reads fail, the list does not. Each channel is folded apart,
    /// from the Space scope and its own.
    ///
    /// **Order (ADR 0055 plan slice S20).** The returned list is grouped and
    /// sorted, never merely filtered: first by category bucket, then within
    /// a bucket by `(order_key, channel_id)` -- exactly the total order
    /// [`hub_core::fractional_index`]'s module doc requires, applied here at
    /// both the category and the channel level via [`ChannelSortKey`]. The
    /// uncategorised bucket -- every channel whose [`ScopedChannelSummary::category_id`]
    /// resolves to `None` -- sorts **before** every named category, matching
    /// the convention comparable chat products use (an "uncategorised"
    /// section pinned above named groups, never interleaved with or below
    /// them) rather than inventing a bespoke placement ADR 0055 does not
    /// pin down. A category's own bucket position is its current
    /// `hub_room::ScopedSpaceCategory::order_key`, read fresh from this
    /// call's own folded state -- never cached, so a concurrent
    /// [`Self::categories`] and `channels` call can never disagree about
    /// where a category sits.
    ///
    /// **Uncategorised resolution.** A channel reads as uncategorised
    /// (`category_id: None`) when it has never been placed at all, or its
    /// placement names a category this reduction does not resolve to a
    /// current, *active* one -- unknown locally, or archived. `hub_room`'s
    /// S20a reducer deliberately admits such a placement rather than
    /// stalling it (a channel's visibility must never depend on unrelated
    /// Space-governance timing); this is that rule's read half, applied
    /// identically here via [`authoring::resolved_channel_bucket`], the same
    /// helper [`Self::move_channel`]'s own neighbour resolution uses so the
    /// two can never disagree about which bucket a channel is showing in.
    pub fn channels(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedChannelSummary>, ScopedProjectionError> {
        let store = self.app.store();
        let local_account_id = self.local_account_id()?;
        let space = authoring::space_scope(room_id);
        // ADR 0055 plan slice S41c: a deleted Space lists no channel.
        if authoring::fetch_state(&self.app, room_id, &[space])?.is_archived() {
            return Ok(Vec::new());
        }
        let mut entries: Vec<(ChannelSortKey, ScopedChannelSummary)> = Vec::new();
        for channel_id in known_channel_ids(store, room_id)? {
            // Each channel is folded with the Space scope alone, as every
            // authoring in it folds its governance, so one channel past the
            // reducer's operation ceiling leaves only itself out.
            let channel_scope = authoring::channel_scope(room_id, channel_id);
            let folded = authoring::fetch_state(&self.app, room_id, &[space, channel_scope]);
            let Some(state) = unless_past_ceiling(folded, room_id, Some(channel_id))? else {
                continue;
            };
            let Some(channel) = state.channel(channel_id) else {
                continue;
            };
            // ADR 0055 plan slice S41c: nor is a deleted channel listed.
            if channel.archived.is_some() {
                continue;
            }
            // ADR 0055 plan slice S34d: a channel the local account does not
            // read is not listed, counted or badged at all -- an outsider
            // learns nothing of a private channel.
            let Some(mode) = state.channel_access(local_account_id, channel_id) else {
                continue;
            };
            // One channel whose content passes the reducer's operation
            // ceiling fails only its own reads, never the list: it is left
            // out, as the channel summary has no state to show it by.
            let folded = authoring::fetch_channel_content_state(&self.app, room_id, channel_id);
            let Some(content) = unless_past_ceiling(folded, room_id, Some(channel_id))? else {
                continue;
            };
            let visible =
                self.visible_message_operations(room_id, channel_id, &content, local_account_id)?;
            let unread_count =
                self.channel_unread_count(channel_id, local_account_id, &content, &visible)?;
            let pinned = super::pins::shown_pins(&content, channel_id, &visible).len();
            let (category_id, order_key) = authoring::resolved_channel_bucket(&state, channel_id);
            let category_bucket = category_id.map(|category_id| {
                let category_order_key = state
                    .category(category_id)
                    .map(|category| category.order_key.clone())
                    // `category_id` was just resolved to one `state.category`
                    // itself confirms exists and is not archived (see
                    // `authoring::resolved_channel_bucket`), so this is
                    // always `Some` in practice; falls back to the same seed
                    // an unplaced channel uses rather than panicking, in
                    // case that invariant is ever violated by a future
                    // change.
                    .unwrap_or_else(OrderKey::first);
                (category_order_key, category_id)
            });
            let sort_key = ChannelSortKey {
                category: category_bucket,
                order_key: order_key.clone(),
                channel_id,
            };
            entries.push((
                sort_key,
                ScopedChannelSummary {
                    channel_id,
                    name: channel.name.clone(),
                    topic: channel.topic.clone(),
                    pinned_count: u32::try_from(pinned).unwrap_or(u32::MAX),
                    is_private: state.is_private(channel_id),
                    mode,
                    channel_type: channel.channel_type,
                    voice_standing: state.voice_standing(local_account_id, channel_id),
                    unread_count,
                    category_id,
                    order_key,
                },
            ));
        }
        entries.sort_by(|(a, _), (b, _)| a.cmp(b));
        Ok(entries.into_iter().map(|(_, summary)| summary).collect())
    }

    /// Who is in `channel_id` of `room_id` now (plan slice V4, ADR 0055
    /// owner decision 45): every live voice state this device holds for the
    /// channel, in account order, this device's own participation included
    /// with the flags it last asked for (see `super::voice_presence`). Only
    /// for a reader of the channel, refused with
    /// [`ScopedRoomError::NoChannelAccess`] otherwise, and for a deleted
    /// channel or Space (ADR 0055 plan slice S41c); a text channel has
    /// nobody in it.
    pub fn voice_participants(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<Vec<ScopedVoiceParticipant>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let scopes = [
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ];
        let state = authoring::fetch_state(&self.app, room_id, &scopes)?;
        if state.channel_access(local_account_id, channel_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id: local_account_id,
            }
            .into());
        }
        super::channel_settings::require_live_channel(&state, channel_id)?;
        Ok(self
            .app
            .scoped_room_runtime
            .voice_presence()
            .participants(room_id, channel_id))
    }

    /// `room_id`'s current Space members (ADR 0055 plan slice S7a): the
    /// owner plus every accepted invitee whose membership no kick, ban or
    /// leave has ended (ADR 0055 plan slice S31b), in ascending account
    /// order, each flagged for whether they are the Space owner and whether
    /// they are the account viewing this list, and (ADR 0055 plan slice
    /// S33b) with whether it is an Admin and the roles it holds. Requires the
    /// local account to currently be a Space member -- the same typed
    /// refusal [`Self::messages`] already gives a channel-level query with no
    /// standing to ask, here raised one level to the Space itself
    /// ([`ScopedRoomError::NotSpaceMember`]) -- rather than a silently empty
    /// list, matching this file's own convention for "you have no standing
    /// here" (see `non_member_cannot_list_channel_messages` in
    /// `projection_tests`).
    pub fn space_members(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedSpaceMember>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        let owner_account_id = state.owner_account_id();
        Ok(state
            .members()
            .map(|(account_id, membership_operation_id)| ScopedSpaceMember {
                account_id,
                is_owner: owner_account_id == Some(account_id),
                is_local: account_id == local_account_id,
                membership_operation_id,
                is_admin: state.is_admin(account_id),
                role_ids: state.member_roles(account_id).into_iter().collect(),
            })
            .collect())
    }

    /// `room_id`'s roles (ADR 0055 plan slice S33b, owner decision 30) in the
    /// order they were defined -- by their defining operation's
    /// `(created_at_ms, operation_id)`, the G9 order messages are listed in
    /// -- each with its current name and mask and how many current members
    /// hold it. A deleted role is left out. Requires the local account to
    /// currently be a Space member, the same refusal [`Self::space_members`]
    /// gives ([`ScopedRoomError::NotSpaceMember`]).
    pub fn space_roles(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedRoleSummary>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        let roles: Vec<ScopedSpaceRole> = state.roles().collect();
        if roles.is_empty() {
            return Ok(Vec::new());
        }
        let mut member_counts: BTreeMap<RoomOperationId, usize> = BTreeMap::new();
        for (account_id, _) in state.members() {
            for role_id in state.member_roles(account_id) {
                *member_counts.entry(role_id).or_default() += 1;
            }
        }
        // The fold keeps no clock of a role's definition, so each is read off
        // the Space scope's own admitted operations, which hold every one.
        let role_ids: BTreeSet<RoomOperationId> = roles.iter().map(|role| role.role_id).collect();
        let space_operations = authoring::fetch_scope_operations(self.app.store(), space_scope)?;
        let defined_at_ms: BTreeMap<RoomOperationId, u64> = space_operations
            .iter()
            .filter(|operation| role_ids.contains(&operation.unsigned.operation_id))
            .map(|operation| {
                let body = &operation.unsigned.id_body;
                (operation.unsigned.operation_id, body.created_at_ms)
            })
            .collect();
        let mut listed: Vec<((u64, RoomOperationId), ScopedRoleSummary)> = roles
            .into_iter()
            .map(|role| {
                let role_id = role.role_id;
                let defined_at = defined_at_ms.get(&role_id).copied().unwrap_or(0);
                let summary = ScopedRoleSummary {
                    role_id,
                    name: role.name,
                    permissions: role.permissions,
                    member_count: member_counts.get(&role_id).copied().unwrap_or(0),
                };
                ((defined_at, role_id), summary)
            })
            .collect();
        listed.sort_by(|(a, _), (b, _)| a.cmp(b));
        Ok(listed.into_iter().map(|(_, summary)| summary).collect())
    }

    /// `room_id`'s live Space mailbox routes (plan slice M07d, owner decision
    /// 41): every current member's latest route of its current membership
    /// incarnation, keyed by account, as
    /// [`hub_room::ScopedSpaceState::mailbox_routes`] states them -- the
    /// hosted mailboxes a Space mailbox entry reaches a member at while it is
    /// offline. A member that advertises none, as one whose only mailbox is
    /// embedded never does, is left out. Requires the local account to
    /// currently be a Space member, the same refusal [`Self::space_members`]
    /// gives ([`ScopedRoomError::NotSpaceMember`]).
    pub fn space_mailbox_routes(
        &self,
        room_id: RoomId,
    ) -> Result<BTreeMap<AccountId, ScopedSpaceMailboxRoute>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        Ok(state
            .mailbox_routes()
            .map(|(account_id, route)| (account_id, *route))
            .collect())
    }

    /// `channel_id`'s access list (ADR 0055 plan slice S36c, owner decision
    /// 32): every live access grant of the channel -- one no revocation with
    /// effect names -- with its grantee and mode, keyed by the grant's own
    /// operation id, the one [`Self::revoke_channel_access`] names, as
    /// [`hub_room::ScopedSpaceState::live_access_grants`] states them. Only
    /// for an account that could change the list, refused as a typed
    /// [`ScopedRoomError`]: a local account that is no member
    /// ([`ScopedRoomError::NotSpaceMember`], as [`Self::space_members`]
    /// gives), one without `manage_channels` ([`ScopedRoomError::Rejected`]
    /// with `ChannelAccessGrantPermissionDenied`) and one without access to
    /// the channel ([`ScopedRoomError::NoChannelAccess`]), the refusals
    /// [`Self::grant_channel_access`] gives.
    pub fn channel_access_grants(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<
        BTreeMap<RoomOperationId, (RoomChannelAccessGrantee, RoomChannelAccessMode)>,
        ScopedProjectionError,
    > {
        let local_account_id = self.local_account_id()?;
        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space, channel])?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        super::require_channel_manager(
            &state,
            room_id,
            channel_id,
            local_account_id,
            ScopedRejectReason::ChannelAccessGrantPermissionDenied,
        )?;
        Ok(state.live_access_grants(channel_id))
    }

    /// One newest-first page of `channel_id`'s admitted text messages, from
    /// every author's writer lane, ordered by `(created_at_ms, operation_id)`
    /// (G9) of each message's *create*: an edit never moves it, and a
    /// delete never removes it (ADR 0055 plan slice S21; see
    /// [`ScopedMessageView::edited`]/[`ScopedMessageContent::Deleted`]).
    /// Fails with [`ScopedRoomError::NoChannelAccess`] (wrapped in
    /// [`ScopedProjectionError::Room`]) if the local account holds no
    /// current `CHANNEL_ACCESS_GRANTED` for this channel -- the same typed
    /// refusal [`super::ScopedRoomUseCases::send_text`] and
    /// [`super::ScopedRoomUseCases::ensure_writer_lane`] already use for the
    /// same condition, rather than a silently empty page -- and with
    /// [`ScopedRoomError::ChannelArchived`]/[`ScopedRoomError::SpaceArchived`]
    /// for a deleted channel or Space (ADR 0055 plan slice S41c). Each
    /// message carries its reaction chips and pinned flag (ADR 0055 plan
    /// slice S42c, `super::reactions`).
    pub fn messages(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        page: ScopedMessagePageRequest,
    ) -> Result<ScopedMessagePage, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;

        // ADR 0055 plan slice S21: folded over every writer lane too, not
        // just Space and channel -- `is_message_deleted`/`message_edit`
        // below are folded from `MODERATION`/`MESSAGE_EDITED` operations
        // that live in a writer lane, so the narrower fold every other read
        // in this module uses would never see them (a tombstone's own lane
        // routinely belongs to a *different* member than the message's
        // author -- see `hub_room::scoped_space::authorize_moderation`'s own
        // doc comment). ADR 0055 plan slice S31b: the same fold decides
        // which messages show at all (see the module doc's "Denied
        // content").
        let state = authoring::fetch_channel_content_state(&self.app, room_id, channel_id)?;
        if state
            .channel_lane_basis(channel_id, local_account_id)
            .is_none()
        {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id: local_account_id,
            }
            .into());
        }
        super::channel_settings::require_live_channel(&state, channel_id)?;

        let mut ascending =
            self.visible_message_operations(room_id, channel_id, &state, local_account_id)?;
        ascending.sort_by_key(message_cursor_key);

        let limit = page.limit.clamp(1, MAX_SCOPED_MESSAGE_PAGE_MESSAGES);
        let cutoff = match page.before {
            None => ascending.len(),
            Some(cursor) => ascending.partition_point(|operation| {
                message_cursor_key(operation) < (cursor.created_at_ms, cursor.operation_id)
            }),
        };
        let window = &ascending[..cutoff];
        let start = window.len().saturating_sub(limit);
        let next_cursor = if start > 0 {
            let (created_at_ms, operation_id) = message_cursor_key(&window[start]);
            Some(ScopedMessageCursor {
                created_at_ms,
                operation_id,
            })
        } else {
            None
        };

        let page_operations = &window[start..];
        let deliveries =
            ScopedDeliveryWatermarks::load(self.app.store(), local_account_id, page_operations)?;
        let mut messages = Vec::with_capacity(page_operations.len());
        for operation in page_operations.iter().rev() {
            messages.push(self.open_scoped_message_view(
                device,
                room_id,
                &state,
                operation,
                deliveries.delivery(operation),
            )?);
        }
        self.mark_message_views(device, room_id, channel_id, &state, &mut messages)?;

        Ok(ScopedMessagePage {
            room_id,
            channel_id,
            messages,
            next_cursor,
        })
    }

    /// ADR 0055 plan slice S23c2b, owner decision 21: resolves exactly one
    /// message's current view by its own create operation id -- the same
    /// fold [`Self::messages`] itself builds from (channel access required,
    /// every writer lane included so `is_message_deleted`/`message_edit`
    /// answer for real), but without paging through that
    /// method's own newest-first list to find one specific message. This is
    /// what lets the attachment fetch use case
    /// (`crate::scoped_attachment_fetch::fetch_scoped_attachment_ciphertext`,
    /// reached through `AccountNetworkRuntime::fetch_scoped_attachment`)
    /// treat "the message's own decrypted payload, via the projection" as
    /// the sole local authority for one attachment reference: it resolves
    /// this exact view, then reads the matching entry out of
    /// [`ScopedMessageContent::Available::attachments`] itself, rather than
    /// this module inventing a second, narrower attachment-only accessor.
    /// `pub` since ADR 0055 plan slice S7b1c, so the desktop's attachment
    /// export resolves the one message it exports from instead of paging the
    /// channel for it.
    ///
    /// `Ok(None)` when this device holds no admitted `MESSAGE_CREATED` with
    /// this id in `channel_id` at all: a stale, foreign or mistyped id, or
    /// one this device has simply not synced yet -- the same "not yet
    /// observed" case [`Self::channel_message_cursor`] already reports as
    /// `None` for the identical lookup, and the same "resolve against local
    /// state before doing any work" discipline every other lookup-by-id
    /// method in this crate already follows. A deleted channel or Space is
    /// refused, and the view carries its reactions and pinned flag, exactly
    /// as in [`Self::messages`] (ADR 0055 plan slices S41c and S42c).
    pub fn scoped_message_view(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
    ) -> Result<Option<ScopedMessageView>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;

        let state = authoring::fetch_channel_content_state(&self.app, room_id, channel_id)?;
        if state
            .channel_lane_basis(channel_id, local_account_id)
            .is_none()
        {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id: local_account_id,
            }
            .into());
        }
        super::channel_settings::require_live_channel(&state, channel_id)?;

        let Some(operation) = self
            .visible_message_operations(room_id, channel_id, &state, local_account_id)?
            .into_iter()
            .find(|operation| operation.unsigned.operation_id == create_operation_id)
        else {
            return Ok(None);
        };
        let deliveries =
            ScopedDeliveryWatermarks::load(self.app.store(), local_account_id, [&operation])?;
        let mut view = [self.open_scoped_message_view(
            device,
            room_id,
            &state,
            &operation,
            deliveries.delivery(&operation),
        )?];
        self.mark_message_views(device, room_id, channel_id, &state, &mut view)?;
        let [view] = view;
        Ok(Some(view))
    }

    /// The local account id, read from the store's own identity once and
    /// remembered by the scoped room runtime after (ADR 0055 plan slice P3,
    /// `registry::ScopedRoomRuntime::local_account_id`): admission, its
    /// publishes and every authority resolve ask for it. `pub(super)`:
    /// [`super::read_marker`] needs exactly this same resolution for its own
    /// two methods, and every other authoring method in
    /// [`super`]/[`super::authoring`] already resolves it the same way rather
    /// than taking it as a caller-supplied parameter, so `read_marker`'s
    /// methods follow that same convention instead of re-deriving it
    /// themselves.
    pub(super) fn local_account_id(&self) -> Result<AccountId, ScopedRoomError> {
        self.app
            .scoped_room_runtime
            .local_account_id(self.app.store())
    }

    /// Every durably admitted `MESSAGE_CREATED` operation in `channel_id`,
    /// across every writer lane [`authoring::channel_writer_scopes`] names,
    /// in no particular order -- callers that need G9 order sort or compare
    /// explicitly. The one "walk every member's writer lane" scan behind
    /// [`Self::messages`] (which sorts and pages it),
    /// [`Self::channel_message_cursor`] (which searches it for one exact id)
    /// and [`Self::channel_unread_count`] (which compares each entry's
    /// position against the local read marker), kept in this one place
    /// rather than copied three times. Does not itself check channel access
    /// -- every caller here already has, or deliberately skips, that check
    /// on its own terms (see each caller's own doc).
    ///
    /// **Without effect, never listed (ADR 0055 plan slice S31b).** `state`
    /// -- the channel's content fold,
    /// [`authoring::fetch_channel_content_state`] -- decides each create's
    /// standing: one it admits without effect (written above its lane's
    /// cutoff, or resting on something without effect) is left out here,
    /// so nothing downstream shows, counts or searches it. One it holds
    /// back (durable, but not admitted until a denial's channel record
    /// arrives) stays in: [`Self::open_scoped_message_view`] shows it as
    /// not yet available, and [`Self::channel_unread_count`] does not count
    /// it.
    ///
    /// **Creates only (ADR 0055 plan slice S21; ADR 0055 plan slice S23).**
    /// A `MESSAGE`-kind operation can carry any of three publication kinds,
    /// and this function keeps only `MESSAGE_CREATED`, for two different
    /// reasons:
    ///
    /// - `MESSAGE_EDITED` is, structurally, also a `MESSAGE`-kind operation
    ///   in the exact same writer lane its own create lives in -- so
    ///   without this filter, every edit would surface here as a *second*,
    ///   separate "message" alongside the create it actually revises, and
    ///   [`Self::messages`] would list it as such. Every one of this
    ///   function's own callers wants exactly "the channel's messages",
    ///   each counted once at its create's own G9 position:
    ///   [`Self::open_scoped_message_view`] folds a create's current edit
    ///   onto it (via `hub_room::ScopedSpaceState::message_edit`) rather
    ///   than this function ever surfacing the edit as its own entry, and
    ///   [`Self::channel_message_cursor`]/[`Self::channel_unread_count`]
    ///   both need a message's *position*, which an edit never changes
    ///   (G9).
    /// - `ATTACHMENT` (ADR 0055 plan slice S23, owner decision 21): an
    ///   attachment origin is its own immutable publication, admitted on
    ///   exactly the same terms as a message create
    ///   (`hub_room::scoped_space::authorize_attachment`), but it is not
    ///   itself a message -- `ChannelObjectIdentity::validate_shape`'s own
    ///   `ATTACHMENT` branch requires `message: None`, always -- and it is
    ///   shown only through whichever message's own payload later
    ///   references it (ADR 0055 plan slice S23b2's job, not this
    ///   function's). Before this arm excluded it, an admitted attachment
    ///   origin reached [`Self::open_scoped_message_view`] exactly like a
    ///   create would, which unconditionally reads `identity.message` for
    ///   every operation it is handed and failed [`Self::messages`]'s
    ///   *entire* page with [`ScopedProjectionError::MissingMessageIdentity`]
    ///   the moment it found `None` there -- any channel member, being
    ///   authorized to publish an attachment origin at all, could break
    ///   every other member's view of that channel this way. Excluding it
    ///   here also keeps it out of [`Self::channel_message_cursor`] (its
    ///   own operation id is not a message position to mark read against)
    ///   and [`Self::channel_unread_count`] (not a message to badge as
    ///   unread).
    ///
    /// A publication that fails to decode here is let through rather than
    /// silently dropped -- unreachable in practice, since admission itself
    /// already decoded it once (`hub_room::scoped_space::authorize_message`),
    /// but if that invariant is ever violated, the exact same error still
    /// surfaces downstream from [`Self::open_scoped_message_view`]'s own
    /// re-decode, exactly as it did before this function started
    /// filtering by kind.
    pub(super) fn channel_message_operations(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &ScopedSpaceState,
    ) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
        let store = self.app.store();
        let mut operations = Vec::new();
        for writer_scope in authoring::channel_writer_scopes(&self.app, room_id, channel_id)? {
            for operation in authoring::fetch_scope_operations(store, writer_scope)? {
                if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
                    continue;
                }
                let is_excluded_kind = matches!(
                    hub_core::channel_publication::decode_scoped_channel_publication(&operation),
                    Ok(publication) if publication.kind != ChannelPublicationKind::MESSAGE_CREATED
                );
                let without_effect = state
                    .ineffective_reason(operation.unsigned.operation_id)
                    .is_some();
                if !is_excluded_kind && !without_effect {
                    operations.push(operation);
                }
            }
        }
        Ok(operations)
    }

    /// [`Self::channel_message_operations`] narrowed to what `account_id`'s
    /// history of the channel shows (ADR 0055 plan slice S35; see the module
    /// doc's "History entitlement"): every one for a reader of the whole
    /// retained history, only those signed from its anchor on for one
    /// reading from its join or grant on, and none for an account without
    /// access. What every read of the channel's messages lists, counts,
    /// marks or searches; serving a message's content to a peer is judged
    /// without it.
    pub(super) fn visible_message_operations(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &ScopedSpaceState,
        account_id: AccountId,
    ) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
        let Some(history) = state.channel_history(account_id, channel_id) else {
            return Ok(Vec::new());
        };
        let mut operations = self.channel_message_operations(room_id, channel_id, state)?;
        operations.retain(|operation| history.shows(operation.unsigned.id_body.created_at_ms));
        Ok(operations)
    }

    /// The `MESSAGE_CREATED` of `message_id` among
    /// [`Self::visible_message_operations`] -- the message a reader names by
    /// the id its view carries, for a reaction, pin or unpin (ADR 0055 plan
    /// slice S42c) -- or `None` when `account_id`'s history of the channel
    /// shows no such message. Two creates share one message id only when
    /// their author reused a nonce; the first of them in G9 order is the
    /// message then.
    pub(super) fn visible_message_create(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &ScopedSpaceState,
        account_id: AccountId,
        message_id: RoomMessageId,
    ) -> Result<Option<SignedRoomScopedOperation>, ScopedRoomError> {
        let mut found: Option<SignedRoomScopedOperation> = None;
        for operation in self.visible_message_operations(room_id, channel_id, state, account_id)? {
            let publication =
                hub_core::channel_publication::decode_scoped_channel_publication(&operation)?;
            let Some(identity) = publication.commitment.identity.message else {
                continue;
            };
            let position = message_cursor_key(&operation);
            let earlier = found
                .as_ref()
                .map(message_cursor_key)
                .is_none_or(|first| position < first);
            if earlier && derive_room_scoped_message_id(&identity)? == message_id {
                found = Some(operation);
            }
        }
        Ok(found)
    }

    /// Resolves `create_operation_id`'s exact message identity (ADR 0055
    /// plan slice S21) by searching every writer lane of the channel for it
    /// -- the same discovery [`Self::channel_message_operations`] already
    /// performs, so a message without effect is not found either. `None`
    /// means this device's local state holds no
    /// admitted `MESSAGE_CREATED` with this id in this channel at all: a
    /// stale, foreign or mistyped id, or one this device has simply not
    /// synced yet -- the same "a caller can only ever have this id by
    /// already having observed it" reasoning
    /// [`super::ScopedRoomError::InviteNotFound`] already documents for the
    /// analogous Space-level case.
    ///
    /// [`super::ScopedRoomUseCases::edit_text`]/
    /// [`super::ScopedRoomUseCases::delete_message`] are this function's
    /// only callers outside this module, and both need only this identity
    /// -- never this create's full content, current author standing, or
    /// current edit/delete state. *Authoring* a candidate edit or
    /// tombstone needs nothing more than the exact identity to bind
    /// against; *authorizing* it is entirely the S3 reducer's own job once
    /// the candidate reaches admission (see each of those methods' own doc
    /// comments for why neither re-implements an authorship or permission
    /// pre-check here).
    pub(super) fn channel_message_identity(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
    ) -> Result<Option<RoomScopedMessageIdBody>, ScopedRoomError> {
        let state = authoring::fetch_channel_content_state(&self.app, room_id, channel_id)?;
        let operations = self.channel_message_operations(room_id, channel_id, &state)?;
        let Some(operation) = operations
            .into_iter()
            .find(|operation| operation.unsigned.operation_id == create_operation_id)
        else {
            return Ok(None);
        };
        let publication =
            hub_core::channel_publication::decode_scoped_channel_publication(&operation)?;
        Ok(publication.commitment.identity.message)
    }

    /// `channel_id`'s exact `(created_at_ms, operation_id)` position (G9)
    /// for the admitted `MESSAGE` operation whose id is `operation_id`, or
    /// `None` if no such operation is locally admitted in this channel at
    /// all -- the local store genuinely does not have it, as opposed to
    /// having it but not yet being able to decrypt it. This walk only ever
    /// reads each candidate operation's own header (never its content or
    /// any key material -- see the module's own "Pending content, not
    /// errors" section), so it can never itself report
    /// `KeyPending`/`ContentPending`; marking a message read never needs to
    /// resolve its text.
    ///
    /// `pub(super)` for [`super::read_marker::ScopedRoomUseCases::mark_channel_read`],
    /// which needs exactly this "does the local store hold this message,
    /// and if so where does it sort" answer and nothing about its content.
    pub(super) fn channel_message_cursor(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation_id: RoomOperationId,
    ) -> Result<Option<ScopedMessageCursor>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = authoring::fetch_channel_content_state(&self.app, room_id, channel_id)?;
        let operations =
            self.visible_message_operations(room_id, channel_id, &state, local_account_id)?;
        Ok(operations.into_iter().find_map(|operation| {
            (operation.unsigned.operation_id == operation_id).then(|| {
                ScopedMessageCursor::new(operation.unsigned.id_body.created_at_ms, operation_id)
            })
        }))
    }

    /// Counts `channel_id`'s messages admitted with effect strictly newer
    /// (G9) than `local_account_id`'s current read marker
    /// ([`hub_store::Store::room_scoped_read_marker`]), saturating at
    /// [`MAX_SCOPED_CHANNEL_UNREAD_COUNT`] -- see that constant's own doc
    /// for why 100 is the right place to stop. No read marker at all counts
    /// every such message as unread: a channel this device has never opened
    /// has everything in it still unread. A message held back until a
    /// denial's channel record arrives is not counted, and one without
    /// effect is not even listed (ADR 0055 plan slice S31b; see
    /// [`Self::channel_message_operations`]). `state` is the channel's
    /// content fold ([`authoring::fetch_channel_content_state`]) and
    /// `operations` what [`Self::visible_message_operations`] lists from it,
    /// which [`Self::channels`] also counts the channel's pins in.
    ///
    /// ADR 0055 plan slice S37d, owner decision 67: in a Space this device
    /// obtained by syncing it from the account's devices or a member, rather
    /// than by creating or joining it, every message created before this
    /// device first admitted the local account's membership there counts as
    /// read (`hub_store::Store::room_scoped_room_origin`): its account read
    /// or skipped it elsewhere. The floor compares the author's clock with
    /// this device's, so a message from an author whose clock lags behind by
    /// more than the time since that admission counts as read too.
    fn channel_unread_count(
        &self,
        channel_id: RoomChannelId,
        local_account_id: AccountId,
        state: &ScopedSpaceState,
        operations: &[SignedRoomScopedOperation],
    ) -> Result<u32, ScopedRoomError> {
        let store = self.app.store();
        let marker =
            store.room_scoped_read_marker(local_account_id, state.room_id(), channel_id)?;
        let read_before_ms = match store.room_scoped_room_origin(state.room_id())? {
            Some(record) if record.origin == RoomScopedRoomOrigin::Synced => {
                record.first_admitted_ms
            }
            _ => 0,
        };
        let mut count: u32 = 0;
        for operation in operations {
            if !state.is_effective(operation.unsigned.operation_id)
                || operation.unsigned.id_body.created_at_ms < read_before_ms
            {
                continue;
            }
            let position = message_cursor_key(operation);
            let is_unread = match marker {
                Some(marker) => position > (marker.created_at_ms, marker.operation_id),
                None => true,
            };
            if is_unread {
                count = count.saturating_add(1);
                if count >= MAX_SCOPED_CHANNEL_UNREAD_COUNT {
                    return Ok(MAX_SCOPED_CHANNEL_UNREAD_COUNT);
                }
            }
        }
        Ok(count)
    }

    /// Builds one message's view from its `MESSAGE_CREATED` operation
    /// (`operation`) and `state` -- already folded over this channel's
    /// every writer lane by [`Self::messages`]'s own caller, so
    /// `hub_room::ScopedSpaceState::is_message_deleted`/`message_edit`
    /// answer for real rather than reporting "never" regardless of what
    /// actually happened (ADR 0055 plan slice S21).
    ///
    /// Deletion is checked first and wins unconditionally: a deleted
    /// message's `content` is [`ScopedMessageContent::Deleted`] and
    /// `edited` is `false`, whatever `message_edit` separately reports for
    /// the same create (see that state accessor's own doc, and
    /// [`ScopedMessageView::edited`]'s, for why -- a delete admitted
    /// before or after an edit reads identically either way). Otherwise, a
    /// current edit's own object -- looked up by its exact operation id,
    /// in this create's own writer lane (`authoring::find_scope_operation`;
    /// an edit always lives in its create's own lane, since only the
    /// original author ever edits) -- supplies `content` instead of the
    /// create's own object, and `edited` is `true`. `delivery` is the
    /// message's ticks, which the caller read for its whole page
    /// (`super::delivery::ScopedDeliveryWatermarks`).
    pub(super) fn open_scoped_message_view(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        state: &ScopedSpaceState,
        operation: &SignedRoomScopedOperation,
        delivery: Option<ScopedMessageDelivery>,
    ) -> Result<ScopedMessageView, ScopedProjectionError> {
        let body = &operation.unsigned.id_body;
        let create_operation_id = operation.unsigned.operation_id;
        let publication =
            hub_core::channel_publication::decode_scoped_channel_publication(operation)?;
        let message_id_body = publication
            .commitment
            .identity
            .message
            .ok_or(ScopedProjectionError::MissingMessageIdentity)?;
        let message_id =
            derive_room_scoped_message_id(&message_id_body).map_err(ScopedRoomError::from)?;

        if state.is_message_deleted(create_operation_id) {
            return Ok(ScopedMessageView {
                message_id,
                create_operation_id,
                author_account_id: body.author_account_id,
                author_device_id: body.author_device_id,
                created_at_ms: body.created_at_ms,
                content: ScopedMessageContent::Deleted,
                edited: false,
                delivery,
                reactions: Vec::new(),
                pinned: false,
            });
        }
        // ADR 0055 plan slice S31b: durable here, but held back by the fold
        // until a denial's channel record decides it -- not yet available,
        // never read (see the module doc's "Denied content").
        if !state.is_admitted(create_operation_id) {
            return Ok(ScopedMessageView {
                message_id,
                create_operation_id,
                author_account_id: body.author_account_id,
                author_device_id: body.author_device_id,
                created_at_ms: body.created_at_ms,
                content: ScopedMessageContent::ContentPending,
                edited: false,
                delivery,
                reactions: Vec::new(),
                pinned: false,
            });
        }

        let (content, edited) = match state.message_edit(create_operation_id) {
            Some(edit_operation_id) => {
                let store = self.app.store();
                match authoring::find_scope_operation(store, body.scope, edit_operation_id)? {
                    Some(edit_operation) => {
                        let edit_body = &edit_operation.unsigned.id_body;
                        let edit_publication =
                            hub_core::channel_publication::decode_scoped_channel_publication(
                                &edit_operation,
                            )?;
                        let content = self.open_scoped_message_content(
                            device,
                            room_id,
                            state,
                            edit_body,
                            &edit_publication,
                        )?;
                        (content, true)
                    }
                    // Unreachable in practice: `state` folded this exact
                    // edit operation into `message_edit` from this same
                    // scope's own durable history (see this function's own
                    // doc), so a fresh read of that scope always finds it
                    // too. Kept total rather than panicking, matching this
                    // whole module's convention of reporting evidence that
                    // is merely not-yet-resolved as pending content rather
                    // than a hard error.
                    None => (ScopedMessageContent::ContentPending, true),
                }
            }
            None => {
                let content =
                    self.open_scoped_message_content(device, room_id, state, body, &publication)?;
                (content, false)
            }
        };

        Ok(ScopedMessageView {
            message_id,
            create_operation_id,
            author_account_id: body.author_account_id,
            author_device_id: body.author_device_id,
            created_at_ms: body.created_at_ms,
            content,
            edited,
            delivery,
            reactions: Vec::new(),
            pinned: false,
        })
    }

    /// Resolves one message's content, treating every kind of missing
    /// evidence (channel object, admitted epoch, or this device's own
    /// epoch key) as [`ScopedMessageContent::KeyPending`]/
    /// [`ScopedMessageContent::ContentPending`], and a decrypted payload
    /// that does not decode as a well-formed
    /// [`hub_core::channel_message_payload::ChannelMessagePayload`] as
    /// [`ScopedMessageContent::Malformed`] (ADR 0055 plan slice S23),
    /// rather than a hard error -- only a genuine decryption failure (a
    /// tampered ciphertext, a wrong content key) on evidence that *is*
    /// present propagates as [`ScopedProjectionError`]. See
    /// [`ScopedMessageContent::Malformed`]'s own doc for why a decode
    /// failure specifically stays a content state rather than joining that
    /// short list of hard errors.
    ///
    /// ADR 0055 owner decision 20: a message's content key is derived from
    /// its channel's epoch key plus its own identity
    /// ([`hub_crypto::open_channel_object_with_epoch`]), never sealed per
    /// message. The key is the one of the epoch the publication binds (ADR
    /// 0055 plan slice S32), the channel's current epoch or one a rotation
    /// has since replaced, so a message written before a rotation stays
    /// readable to every device that holds its epoch, and one written after
    /// it stays `KeyPending` on a device that lost access.
    ///
    /// ADR 0055 plan slice S21: `body`/`publication` name whichever
    /// operation's own object this call should resolve -- the message's
    /// original create, or (for a message with a current edit) the edit
    /// itself -- decided by [`Self::open_scoped_message_view`], the only
    /// caller. Both kinds decrypt identically (an edit's object is a
    /// `ChannelObjectKind::MESSAGE_REVISION` exactly like a create's own,
    /// with an independent content key from its own fresh object nonce --
    /// see [`hub_crypto::derive_channel_message_key`]), so this function's
    /// own logic never needs to distinguish them beyond the kind guard
    /// below.
    fn open_scoped_message_content(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        state: &ScopedSpaceState,
        body: &RoomScopedOperationIdBody,
        publication: &ChannelObjectPublication,
    ) -> Result<ScopedMessageContent, ScopedProjectionError> {
        if !matches!(
            publication.kind,
            ChannelPublicationKind::MESSAGE_CREATED | ChannelPublicationKind::MESSAGE_EDITED
        ) {
            // Attachments ride this same `MESSAGE` operation kind as a
            // distinct publication kind; their content path (ADR 0055 plan
            // slice S23) is still deferred, and no admitted operation is
            // any other kind today for a text message (see
            // `hub_room::scoped_space::authorize_message`) -- but a future
            // attachment publication should not be misread as fresh text
            // either.
            return Ok(ScopedMessageContent::ContentPending);
        }

        let store = self.app.store();
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)
            .map_err(ScopedRoomError::from)?;
        let Some(object) = store
            .room_scoped_object(object_id)
            .map_err(ScopedRoomError::from)?
        else {
            return Ok(ScopedMessageContent::ContentPending);
        };

        let Some(channel_id) = body.scope.channel_id else {
            // Never reachable for an admitted `MESSAGE` (its `WRITER_LANE`
            // scope always carries one), kept total rather than panicking.
            return Ok(ScopedMessageContent::KeyPending);
        };
        // The epoch this object binds, whatever the channel's current one is
        // now (ADR 0055 plan slice S32). `state` is the caller's own broader
        // fold (`Self::messages` folds every current writer lane alongside
        // Space/channel, ADR 0055 plan slice S21's own requirement so
        // `is_message_deleted`/`message_edit` answer for real), reused below
        // because ADR 0055 plan slice S23b2's own attachment resolution needs
        // this exact fold's `attachment_origin`/`is_admitted` accessors,
        // which a Space+channel-only fold would not carry.
        let Some(epoch_key) =
            self.resolve_channel_epoch_key(room_id, channel_id, device, publication.epoch_id)?
        else {
            return Ok(ScopedMessageContent::KeyPending);
        };

        let plaintext = hub_crypto::open_channel_object_with_epoch(
            &epoch_key,
            &publication.commitment,
            &object.ciphertext,
        )
        .map_err(ScopedRoomError::from)?;
        self.decode_message_payload_content(state, channel_id, &plaintext)
    }

    /// Decodes a message's decrypted plaintext (already identity-prefix-
    /// stripped by `hub_crypto::channel_object::open_channel_object`) as a
    /// framed [`ChannelMessagePayload`] (ADR 0055 plan slice S23, owner
    /// decision 21), resolving each attachment reference against `state`
    /// (ADR 0055 plan slice S23b2, [`Self::resolve_scoped_message_attachment`]).
    ///
    /// This is the one place that draws the line
    /// [`ScopedMessageContent::Malformed`]'s own doc comment describes: a
    /// payload that fails to decode -- wrong framing, trailing bytes, a
    /// non-canonical encoding, or an attachment reference that fails its
    /// own shape check -- becomes [`ScopedMessageContent::Malformed`] here,
    /// rather than propagating a [`ScopedProjectionError`]; a channel
    /// member is authorized to publish a `MESSAGE_CREATED` object at all,
    /// and admission never decrypts one to check what is inside, so one bad
    /// message's bytes must never make every other message in the same
    /// page unreadable. The only `Err` this can still return is a genuine
    /// store fault resolving an attachment's local custody (never "evidence
    /// not yet available", which resolves to
    /// [`ScopedAttachmentState::Pending`]/[`ScopedAttachmentState::NotDownloaded`]
    /// instead) -- the same "pending content, not errors" boundary this
    /// module's own top-level doc section already draws.
    fn decode_message_payload_content(
        &self,
        state: &ScopedSpaceState,
        channel_id: RoomChannelId,
        plaintext: &[u8],
    ) -> Result<ScopedMessageContent, ScopedProjectionError> {
        let Ok(payload) = decode_canonical_body::<ChannelMessagePayload>(plaintext) else {
            return Ok(ScopedMessageContent::Malformed);
        };
        let mut attachments = Vec::with_capacity(payload.attachments.as_slice().len());
        for reference in payload.attachments.into_inner() {
            attachments.push(self.resolve_scoped_message_attachment(state, channel_id, reference)?);
        }
        Ok(ScopedMessageContent::Available {
            text: payload.text.map(|text| text.into_inner()),
            attachments,
        })
    }

    /// Resolves one attachment reference's [`ScopedAttachmentState`] (ADR
    /// 0055 plan slice S23b2) against `state` -- the same fold
    /// [`Self::decode_message_payload_content`] already has in hand, which
    /// must already include `channel_id`'s own writer lanes for
    /// `attachment_origin`/`is_admitted` to see an admitted `ATTACHMENT`
    /// origin at all (see [`Self::messages`]'s own fold).
    ///
    /// `state.attachment_origin` alone cannot distinguish "not yet seen"
    /// from "will never be an attachment" -- both read `None`, since it only
    /// ever records operations admission actually folded as `ATTACHMENT`
    /// publications (`hub_room::scoped_space::apply_admitted_message`). This
    /// checks `state.is_admitted` as the tie-breaker: an id admitted within
    /// this fold as *something else* is [`ScopedAttachmentState::Invalid`]
    /// forever (an operation's own kind and scope never change once
    /// admitted); an id this fold has not admitted anything for at all is
    /// still [`ScopedAttachmentState::Pending`], since it may simply not
    /// have synced yet.
    ///
    /// The fold covers only `channel_id`'s own scopes, so an origin admitted
    /// in *another* channel is not in it and reads `Pending` too, the same
    /// as a reference to an id that exists nowhere. Telling those apart
    /// would need a lookup across every channel's lanes, and it would not
    /// change the outcome that matters: nothing outside this channel's fold
    /// can ever resolve to `Available` or `NotDownloaded`. The `Some` arm
    /// for another channel below is kept for a caller that folds more
    /// broadly, not because this caller reaches it.
    fn resolve_scoped_message_attachment(
        &self,
        state: &ScopedSpaceState,
        channel_id: RoomChannelId,
        reference: ChannelMessageAttachmentReference,
    ) -> Result<ScopedMessageAttachmentReference, ScopedProjectionError> {
        let origin = state.attachment_origin(reference.origin_operation_id);
        let attachment_state = match origin {
            Some(origin) if origin.channel_id == channel_id => {
                if self.scoped_attachment_blob_is_local(reference.ciphertext_blob_hash)? {
                    ScopedAttachmentState::Available
                } else {
                    ScopedAttachmentState::NotDownloaded
                }
            }
            Some(_origin_in_another_channel) => ScopedAttachmentState::Invalid,
            None if state.is_admitted(reference.origin_operation_id) => {
                ScopedAttachmentState::Invalid
            }
            None => ScopedAttachmentState::Pending,
        };
        Ok(ScopedMessageAttachmentReference {
            origin_operation_id: reference.origin_operation_id,
            content_id: reference.content_id,
            ciphertext_blob_hash: reference.ciphertext_blob_hash,
            ciphertext_bytes: reference.ciphertext_bytes,
            plaintext_bytes: reference.plaintext_bytes,
            file_name: reference.file_name.into_inner(),
            media_type: reference.media_type.into_inner(),
            origin_account_id: origin.map(|origin| origin.account_id),
            state: attachment_state,
        })
    }

    /// Whether this device currently has a durable custody record
    /// (`hub_store::PhysicalBlobOwnerKind::ScopedAttachment`, or any other
    /// owner kind that happens to share the same physical ciphertext hash --
    /// custody is keyed by content, not by which kind of owner claimed it
    /// first) for `ciphertext_blob_hash`. A synchronous, `hub_store`-only
    /// check -- deliberately never touches `hub_net::FilesystemBlobStore`'s
    /// own async API, which every method in this module (a plain, non-async
    /// read layer, like every other query in this file) cannot call in the
    /// first place. Reusing the physical-blob ledger
    /// `attachment_authoring::ScopedRoomUseCases::stage_attachments`
    /// already writes into on successful import means this needs no
    /// separate "have I imported this" bookkeeping of its own: the ledger
    /// row *is* the fact this asks about.
    fn scoped_attachment_blob_is_local(
        &self,
        ciphertext_blob_hash: CiphertextBlobHash,
    ) -> Result<bool, ScopedRoomError> {
        let key = hub_store::PhysicalBlobKey::from_bytes(*ciphertext_blob_hash.as_bytes());
        Ok(self.app.store().physical_blobs().get(key)?.is_some())
    }

    /// ADR 0055 plan slice S23c1, owner decision 21: whether at least one
    /// currently admitted, non-deleted message in `channel_id` references
    /// `origin_operation_id` from inside its own encrypted payload -- the
    /// exact fact a permit grant's "the attachment is still live" condition
    /// needs (`super::attachment_permit::ScopedRoomUseCases::resolve_scoped_attachment_permit`,
    /// this method's only caller). A tombstoned message's reference no
    /// longer counts, matching this ADR's own text: "A tombstone disables
    /// the message's references" -- exactly what a user means by deleting a
    /// message with a file in it. Neither does a message the channel's
    /// content fold holds back or admits without effect (ADR 0055 plan
    /// slice S31b): what no member is shown is nothing to serve.
    ///
    /// **Cost.** One pass over every admitted `MESSAGE_CREATED` in this
    /// channel, decrypting each non-deleted one's *current* (edit-aware)
    /// object to read its plaintext attachment references -- essentially
    /// [`Self::open_scoped_message_view`]'s own create/edit resolution,
    /// without building the full view list [`Self::messages`] renders. This
    /// runs once per inbound permit request, not once per served byte; a
    /// channel with heavy attachment traffic pays it on every request. An
    /// index keyed by origin operation id would make this O(1), but staying
    /// correct would need it to react to *any* later edit (references can
    /// change) or delete (a reference disappears) landing on *any* message
    /// in the channel, not only the one a request happens to name -- the
    /// durable, admission-time bookkeeping this slice's own reducer
    /// deliberately does not do (`hub_room::scoped_space::authorize_attachment`'s
    /// own doc: an attachment origin is "not itself a message... shown only
    /// through whichever message's own payload later references it"). A
    /// linear scan needs none of that extra machinery to stay correct: it
    /// is always exactly as correct as `Self::messages` itself already is,
    /// for free.
    ///
    /// **Key material.** ADR 0055 plan slice S23c2a closed this method's own
    /// original limit: `local_device` -- `Some` whenever the caller actually
    /// has one to give (`super::sync`'s own sync loop, as of S23c2a, always
    /// does; see that module's "Attachment permit requests" section) --
    /// resolves the epoch key exactly the way [`Self::open_scoped_message_content`]
    /// does, through [`Self::resolve_channel_epoch_key`]: this process's own
    /// already-warmed cache first, falling back to opening (and caching)
    /// this device's own durable, restart-safe self-sealed grant when the
    /// cache is cold. `None` -- `crate::content_serve`'s own serve-time
    /// revalidation, which still has no device key to give (see that
    /// module's own doc for why widening its own wiring for this one read
    /// did not carry its own weight) -- keeps this method's original
    /// cache-only behaviour, which stays exactly correct there: revalidation
    /// only ever runs against a permit this same process already granted
    /// moments earlier, and granting is exactly what just warmed the cache
    /// for this same epoch, through the `Some` branch above, so revalidation
    /// never actually observes a cold one. Either way, a cache miss simply
    /// finds no live reference here -- refused by this method's caller
    /// exactly as a genuinely deleted reference is, never served on an
    /// unverified guess: the direction this can still be wrong in is
    /// "refuses a still-live attachment" (only ever reachable through the
    /// `None` branch's own narrower guarantee above), never "serves a
    /// deleted one".
    pub(super) fn channel_has_live_attachment_reference(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
        local_device: Option<&DeviceKeyBundle>,
    ) -> Result<bool, ScopedRoomError> {
        let store = self.app.store();
        let state = authoring::fetch_channel_content_state(&self.app, room_id, channel_id)?;
        // ADR 0055 plan slice S41c: nothing of a deleted channel is served.
        if state.is_archived() || state.is_channel_archived(channel_id) {
            return Ok(false);
        }

        for create_operation in self.channel_message_operations(room_id, channel_id, &state)? {
            let create_operation_id = create_operation.unsigned.operation_id;
            if !state.is_effective(create_operation_id)
                || state.is_message_deleted(create_operation_id)
            {
                continue;
            }
            let scope = create_operation.unsigned.id_body.scope;
            let current_operation = match state.message_edit(create_operation_id) {
                Some(edit_operation_id) => {
                    match authoring::find_scope_operation(store, scope, edit_operation_id)? {
                        Some(edit_operation) => edit_operation,
                        // Unreachable in practice -- see
                        // `Self::open_scoped_message_view`'s own identical
                        // case; kept total rather than panicking.
                        None => continue,
                    }
                }
                None => create_operation,
            };
            let publication = hub_core::channel_publication::decode_scoped_channel_publication(
                &current_operation,
            )?;
            if !matches!(
                publication.kind,
                ChannelPublicationKind::MESSAGE_CREATED | ChannelPublicationKind::MESSAGE_EDITED
            ) {
                continue;
            }
            let object_id = derive_channel_object_commitment_digest(&publication.commitment)
                .map_err(ScopedRoomError::from)?;
            let Some(object) = store
                .room_scoped_object(object_id)
                .map_err(ScopedRoomError::from)?
            else {
                continue;
            };
            // ADR 0055 plan slice S32: the epoch this object binds.
            let epoch_id = publication.epoch_id;
            // ADR 0055 plan slice S23c2a: with a device, resolve exactly the
            // way an ordinary read does (durable fallback on a cold cache);
            // without one, stay cache-only -- see this method's own "Key
            // material" doc for why each caller gets the treatment it does.
            let epoch_key = match local_device {
                Some(device) => {
                    self.resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
                }
                None => self
                    .app
                    .scoped_room_runtime
                    .cached_channel_epoch_key(epoch_id),
            };
            let Some(epoch_key) = epoch_key else {
                continue;
            };
            let Ok(plaintext) = hub_crypto::open_channel_object_with_epoch(
                &epoch_key,
                &publication.commitment,
                &object.ciphertext,
            ) else {
                continue;
            };
            let Ok(payload) = decode_canonical_body::<ChannelMessagePayload>(&plaintext) else {
                continue;
            };
            if payload
                .attachments
                .as_slice()
                .iter()
                .any(|reference| reference.origin_operation_id == origin_operation_id)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The channel IDs of every `CHANNEL_AUTHORITY`-kind scope
/// [`hub_store::Store::room_scoped_known_scopes`] has recorded for
/// `room_id`. A scope of that kind always carries a `channel_id` (the S1
/// carrier that registers it, `CHANNEL_CREATED`, has no other shape), so
/// this never silently drops a channel for lacking one; it exists only to
/// turn `room_scoped_known_scopes`'s general scope listing into exactly the
/// IDs [`ScopedRoomUseCases::list_spaces`] and [`ScopedRoomUseCases::channels`]
/// need to fold state for.
///
/// `pub(super)`: `super::sync` (ADR 0055 plan slice S11b1) reuses this exact
/// discovery to build its own G12 visibility filter over every locally known
/// channel, rather than re-deriving the same registry scan.
/// `folded`, a fold for a list, or `None` with a warning when the reducer
/// refused to fold that many operations
/// (`hub_room::MAX_SCOPED_SPACE_OPERATIONS`): a list leaves out the one
/// Space or channel past the ceiling rather than failing for every other.
fn unless_past_ceiling<T>(
    folded: Result<T, ScopedRoomError>,
    room_id: RoomId,
    channel_id: Option<RoomChannelId>,
) -> Result<Option<T>, ScopedRoomError> {
    match folded {
        Ok(folded) => Ok(Some(folded)),
        Err(ScopedRoomError::ScopedSpace(error)) => {
            tracing::warn!(
                room = ?room_id,
                channel = ?channel_id,
                %error,
                "scoped lists: the fold passes the operation ceiling; it is left out"
            );
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

pub(super) fn known_channel_ids(
    store: &Store,
    room_id: RoomId,
) -> Result<Vec<RoomChannelId>, ScopedRoomError> {
    let scopes = store.room_scoped_known_scopes(room_id)?;
    Ok(scopes
        .into_iter()
        .filter(|scope| scope.kind == RoomScopeKind::CHANNEL_AUTHORITY)
        .filter_map(|scope| scope.channel_id)
        .collect())
}

pub(super) fn message_cursor_key(operation: &SignedRoomScopedOperation) -> (u64, RoomOperationId) {
    (
        operation.unsigned.id_body.created_at_ms,
        operation.unsigned.operation_id,
    )
}
