//! Scoped message projection and query use cases (ADR 0055 plan slice S7,
//! first half): read-only views over already-admitted scoped state --
//! Spaces, channels and channel messages -- built on the exact store reads
//! [`super::authoring`] already exposes, the room's governance
//! (`super::governance::state`) [`super`]'s authoring paths decide from, and
//! the content index (`super::index`). Nothing here authors, signs or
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
//! [`ScopedRoomUseCases::list_spaces`] discovers which rooms this store has
//! local state for through [`hub_store::Store::room_scoped_known_rooms`], a
//! durable read of the registry [`hub_store::Store::commit_room_scoped_admission`]
//! populates as a side effect of admitting anything for a room. A room's
//! channels come from its governance (P2.1, ADR 0057 D10): every channel
//! with an effective creation, never the room's known scopes, which hold a
//! writer lane per member and channel. A room the local account is not a
//! member of is silently omitted rather than reported as a foreign or empty
//! entry (see the per-method docs).
//!
//! # Space membership (ADR 0055 plan slice S7a)
//!
//! [`ScopedRoomUseCases::space_members`] is the desktop's other missing
//! query (alongside local read markers, [`super::read_marker`]): a Space's
//! current member list. It is a view over exactly the membership
//! [`hub_room::GovernanceState`] already holds
//! ([`hub_room::GovernanceState::members`]), not new protocol, so an
//! account a kick, ban or leave removed (ADR 0055 plan slice S31b) is simply
//! no longer listed. Since ADR 0055 plan slice S33b each member also carries
//! the roles it holds and whether it is a system Admin, and
//! [`ScopedRoomUseCases::space_roles`] lists the roles themselves, from the
//! same governance.
//!
//! # Denied content (ADR 0055 plan slice S31b)
//!
//! A channel's messages are read from every writer lane of it this store
//! holds -- one per (account, membership incarnation), ADR 0055 plan slices
//! S34b and S34d ([`super::authoring::channel_writer_scopes`]) -- a removed
//! member's included, and judged by the content index (`super::index`, ADR
//! 0055 plan slice S46e). A message it stores with effect shows as ever,
//! with its author; one it stores without effect -- written above its lane's
//! cutoff, or resting on something without effect -- is never listed,
//! counted or searched. One it holds back, because a denial ended its lane's
//! membership incarnation and that channel's cutoff record has not arrived
//! yet, is listed as [`ScopedMessageContent::ContentPending`] (not yet available)
//! rather than vanishing, is never counted unread and never matches a
//! search, and shows again or disappears once the record decides it.
//!
//! # History entitlement (ADR 0055 plan slice S35)
//!
//! What the local account reads of a channel's history is its
//! [`hub_room::GovernanceState::channel_history`] there. Reading from its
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

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    channel_message_payload::{
        ChannelMessageAttachmentReference, ChannelMessageBody, ChannelMessagePayload,
        ChannelMessagePayloadExt,
    },
    channel_object::{derive_channel_object_commitment_digest, derive_room_scoped_message_id},
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    fractional_index::OrderKey,
    giphy::ChannelMessageGif,
    ids::{
        AccountId, CiphertextBlobHash, ContentId, DeviceId, RoomCategoryId, RoomChannelId, RoomId,
        RoomMessageId, RoomOperationId,
    },
    room::RoomName,
    room_channel::{RoomChannelName, RoomChannelTopic},
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType, RoomIconId, RoomRoleColor,
    },
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::HubTransportPath;
use hub_room::{
    GovernanceState, ScopedChannelHistory, ScopedRejectReason, ScopedSpaceRole, ScopedVoiceStanding,
};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, blocks, delivery::ScopedDeliveryWatermarks,
    derived, epoch_rotation, governance, index, member_profiles, text_refs::ScopedTextReference,
    word_filter::ScopedMessageReview,
};

/// Bounds one [`ScopedRoomUseCases::messages`] page. A request naming a
/// larger `limit` is silently clamped down to this, never rejected.
pub const MAX_SCOPED_MESSAGE_PAGE_MESSAGES: usize = 100;

/// How many timeline windows one main-timeline page reads at most while
/// thread messages leave it (docs/design/threads.md): a page that stays
/// short after them still carries its cursor.
const MAIN_TIMELINE_SCAN_ROUNDS: usize = 8;

/// The fewest timeline rows one main-timeline window reads.
const MAIN_TIMELINE_WINDOW: usize = 64;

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
/// channels the room's governance could confirm exist, are not deleted and
/// the local account reads (ADR 0055 plan slices S34d and S41c), never the
/// raw count of known `CHANNEL_AUTHORITY` scopes discovery found, and none
/// at all in a deleted Space. `avatar` is `None` for both
/// "never set" and "explicitly cleared", the same contract
/// `hub_room::GovernanceState::space_avatar` itself already has (ADR 0055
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
    /// (`hub_room::GovernanceState::permission_of`), empty for a
    /// non-member.
    pub permissions: RoomPermissions,
    /// Whether the local account is a system Admin of the Space.
    pub is_admin: bool,
    pub channel_count: usize,
    pub avatar: Option<ScopedSpaceAvatarSummary>,
    /// 2026-11-29 covers: the Space's banner, `None` for none.
    pub banner: Option<super::ScopedCoverSummary>,
    /// Whether the Space's owner deleted it (ADR 0055 plan slice S41c, owner
    /// decision 72): its members see it as deleted and remove it by leaving.
    /// The owner's own deleted Space is never listed.
    pub archived: bool,
    /// Review of never-brick SP-3: the Space holds a critical governance
    /// record this build cannot apply, by a `MANAGE_SPACE` holder, so this
    /// device signs no key rotation or access grant there: it shows "update
    /// to keep managing keys". Everything else goes on.
    pub keys_need_update: bool,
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
/// directory first recorded the membership; `last_attempt_ms` when this
/// device last tried to reach a member there (`None` while it never did since
/// its session runtime started); `known_members` how many other accounts the
/// directory names as members to fetch it from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSyncingSpace {
    pub room_id: RoomId,
    pub since_ms: u64,
    pub state: ScopedSyncingState,
    pub last_attempt_ms: Option<u64>,
    pub known_members: usize,
}

/// The Space's current avatar, summarised for a Space list/detail view (ADR
/// 0055 plan slice S24b, owner decision 22). `media_type`/`pixel_width`/
/// `pixel_height`/`encoded_bytes` mirror the admitted image reference's own
/// plaintext facts (never the ciphertext's); `available` is the same custody
/// check [`ScopedAttachmentState::Available`]/`NotDownloaded` uses for an
/// attachment, folded to a plain `bool` here because an avatar has no
/// `Pending`/`Invalid` case to distinguish -- unlike an attachment
/// reference, its own admission *is* its liveness (see
/// [`hub_room::GovernanceState::space_avatar`]'s own doc).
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
/// read straight back out of [`hub_room::GovernanceState::membership`],
/// which already holds it for the governance's own use; included here
/// because it is cheap (a map lookup on state this method already reads)
/// and genuinely useful to a caller (for example, to resolve "when/how did
/// this member join"). No join timestamp exists on the data model; roles do
/// since ADR 0055 plan slice S33b (owner decision 30), read from the same
/// governance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceMember {
    pub account_id: AccountId,
    pub is_owner: bool,
    /// Whether `account_id` is the local account viewing this list.
    pub is_local: bool,
    /// The member's display name (plan slice S47b, ADR 0039): the local
    /// account's from its own profile, another member's from the redacted
    /// card it signed for this Space; `None` until this device holds one. A
    /// message author is named by its entry in this list.
    pub display_name: Option<String>,
    pub membership_operation_id: RoomOperationId,
    /// Whether `account_id` is a system Admin: every assignable permission.
    /// The owner is a class of its own, never an Admin.
    pub is_admin: bool,
    /// Every role `account_id` holds, by role id in the Space's role order
    /// (the order [`ScopedRoomUseCases::space_roles`] lists them in),
    /// highest first. The first is the member's top role, and the member's
    /// name shows the colour of the first of them with a colour and the
    /// badge of the first with a badge; the member list groups the member
    /// under the first hoisted one, and with the members of no hoisted role
    /// otherwise (test round 1, T10).
    pub role_ids: Vec<RoomOperationId>,
    /// Whether the card this device holds of `account_id` (the local
    /// account's own profile, for the local account) names a profile photo
    /// (test round 1, T9). A view reads the photo itself once, keyed by
    /// [`Self::profile_revision`], through
    /// [`ScopedRoomUseCases::member_photo`].
    pub has_avatar: bool,
    /// The profile revision of that card; `None` while this device holds no
    /// card of `account_id`. It moves whenever the member changes its
    /// profile -- its photo included -- so it says when a photo read is
    /// stale.
    pub profile_revision: Option<u64>,
    /// R4-C-02: the hash of that photo, so a view's read follows the photo
    /// itself rather than a revision two concurrent edits can share.
    pub photo_hash: Option<[u8; 32]>,
    /// The member's account declares itself automated (a bot): its card says
    /// so, or, for the local account, its own profile. Members see a BOT badge.
    pub automated: bool,
    /// An AI model operates the bot (docs/design/bot-mcp.md 5.8): its card says so, or, for the
    /// local account, its own profile. Members see an AI badge by the BOT badge.
    pub ai_operated: bool,
}

/// P-PRESENCE-SCALE section 3: one page of a Space's members
/// ([`ScopedRoomUseCases::space_members_page`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceMemberPage {
    /// The page's members, in ascending account order.
    pub members: Vec<ScopedSpaceMember>,
    /// The account the next page starts after; `None` on the last page.
    pub next: Option<AccountId>,
    /// How many current members the Space has.
    pub total: usize,
    /// How many of them declare themselves automated (bots).
    pub bots: usize,
}

/// #52: one page of [`ScopedRoomUseCases::search_space_members`].
#[derive(Clone, Debug)]
pub struct ScopedSpaceMemberSearchPage {
    pub members: Vec<ScopedSpaceMember>,
    /// Where the next page goes on, opaque; `None` on the last page.
    pub next: Option<Vec<u8>>,
}

/// #52: the most members one search page holds.
pub const SPACE_MEMBER_SEARCH_LIMIT: usize = 50;
/// #52: the longest search query, in bytes.
const SPACE_MEMBER_SEARCH_QUERY_BYTES: usize = 64;
/// #52: the shortest query read as an account id prefix too.
const ACCOUNT_PREFIX_MIN: usize = 4;

/// One of a Space's roles, summarised for a role list (ADR 0055 plan slice
/// S33b, owner decision 30): its id -- its definition's operation id, which
/// every assignment names -- its name, mask and look as its concurrent
/// updates resolve them (`hub_room::ScopedSpaceRole`), and how many current
/// members hold it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedRoleSummary {
    pub role_id: RoomOperationId,
    pub name: RoomChannelName,
    pub permissions: RoomPermissions,
    /// The colour its holders' names show; `None` for the default.
    pub color: Option<RoomRoleColor>,
    /// The icon its holders' names show; `None` for none.
    pub badge: Option<RoomIconId>,
    /// Whether the member list shows its holders as a group of their own.
    pub hoist: bool,
    pub member_count: usize,
}

/// One open offer of a Space's ownership (ADR 0063), as the roles read
/// states it: the offer's own operation id, the heir it names, and whether
/// the local account is that heir (`mine`) or the owner who offered it
/// (`by_me`). The governance offer carries no signing time, so none is
/// stated here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedOwnershipOfferSummary {
    pub offer_id: RoomOperationId,
    pub heir_account_id: AccountId,
    pub mine: bool,
    pub by_me: bool,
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
    /// The icon shown before the channel's name (test round 1, T10): its
    /// latest update's, else the one its creation named; `None` for none.
    pub icon: Option<RoomIconId>,
    /// How many of the channel's messages this device shows as pinned (ADR
    /// 0055 plan slice S42c, owner decision 76): the live pins naming a
    /// message the local account's history shows with its content, each
    /// message once -- see `super::pins`.
    pub pinned_count: u32,
    /// Whether the channel is private: no live grant to everyone reaches it
    /// (ADR 0055 plan slice S36c, owner decision 32;
    /// [`hub_room::GovernanceState::is_private`]).
    pub is_private: bool,
    /// How the local account may use the channel (ADR 0055 plan slice S34d,
    /// owner decision 32; [`hub_room::GovernanceState::channel_access`]):
    /// read-write, or read-only, where
    /// [`super::ScopedRoomUseCases::send_text`] refuses to post.
    pub mode: RoomChannelAccessMode,
    /// The channel's type (plan milestone M12, ADR 0055 owner decision 43),
    /// text or voice, the one its creation named for good.
    pub channel_type: RoomChannelType,
    /// How the local account may take part in a voice channel now
    /// ([`hub_room::GovernanceState::voice_standing`]): listen, or speak
    /// too. `None` for a text channel, and for an account without
    /// `join_voice`, which may see the channel but not join it.
    pub voice_standing: Option<ScopedVoiceStanding>,
    /// #214: the text channel that is this voice channel's own chat for the
    /// local account, when it names one it may read; `None` for a text
    /// channel or an unpaired voice channel.
    pub chat_channel_id: Option<RoomChannelId>,
    /// 2026-11-29 covers: the channel's cover, `None` for none.
    pub cover: Option<super::ScopedCoverSummary>,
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
    /// admitted placement at all (its creation's own placement, test round 1
    /// backlog item D, not admitted yet) is `None` here too.
    pub category_id: Option<RoomCategoryId>,
    /// This channel's own fractional-index position within `category_id`
    /// (or within the uncategorised bucket, when `category_id` is `None`).
    /// A channel with no admitted placement at all seeds at
    /// [`OrderKey::first`], the default for "never placed"
    /// (`authoring::resolved_channel_bucket`). Two channels can legitimately carry
    /// the identical key (concurrent moves to the same spot, or two
    /// never-placed channels both defaulting here); [`ScopedRoomUseCases::channels`]'s
    /// own returned order always tie-breaks an equal key by `channel_id`,
    /// exactly the `(order_key, id)` total order
    /// `hub_core::fractional_index`'s module doc requires.
    pub order_key: OrderKey,
    /// SEC-1: whether a non-manager should be told that a removed member may
    /// still read new messages here. True only while the local account lacks
    /// `manage_channels`, the channel's epoch is exposed, and this device
    /// first saw that exposure more than ten minutes ago
    /// ([`epoch_rotation::removed_member_may_read`]). Sends are not held.
    pub removed_member_may_read: bool,
}

/// One participant of a voice channel (plan slice V4, ADR 0055 owner
/// decision 45), for the channel's participant list: the account, the device
/// it takes part from, its own mute and deafen flags, and since when it takes
/// part as far as this device knows -- the creation time of the first state
/// of its participation this device held, which is the participation's start
/// whenever this device heard of it from its first state on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedVoiceParticipant {
    pub video: bool,
    pub can_stream: bool,
    pub account_id: AccountId,
    /// The participant's display name, as [`ScopedSpaceMember::display_name`]
    /// has it (plan slice S47b).
    pub display_name: Option<String>,
    pub device_id: DeviceId,
    pub muted: bool,
    pub deafened: bool,
    pub since_ms: u64,
    /// Whether the local account blocked the participant (plan slice S40,
    /// ADR 0055 decision 52): it stays in the channel and linked, but this
    /// device plays none of its frames, and a UI shows why.
    pub blocked: bool,
}

/// One Space member's online presence (plan slice S44e, ADR 0055 owner
/// decisions 77 to 81; see `super::space_presence`): whether one of its
/// devices announced itself less than 150 seconds ago, its last seen -- the
/// signed creation time of its newest state, clamped to its receipt, `None`
/// when it hid it or was never seen -- and, only while it is online and this
/// device holds a live session with it, that session's link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMemberPresence {
    pub account_id: AccountId,
    pub online: bool,
    pub mirror: bool,
    pub last_seen_ms: Option<u64>,
    pub link: Option<ScopedPeerLink>,
    /// What the member is doing now, when it shared it and this device read
    /// it (owner-approved 2026-11-30); never stored.
    pub activity: Option<hub_core::presence_state::PresenceActivity>,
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
pub(super) struct ChannelSortKey {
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
    /// Crate-visible for durable marker and sibling-wake comparisons. External
    /// callers still treat the cursor as opaque; construction stays within this module.
    pub(crate) const fn created_at_ms(&self) -> u64 {
        self.created_at_ms
    }

    /// This cursor's own `operation_id` half of its G9 position. See
    /// [`Self::created_at_ms`].
    pub(crate) const fn operation_id(&self) -> RoomOperationId {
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
    /// the content index's attachment origins, or against whether
    /// this device can actually fetch and decrypt the referenced blob; that
    /// resolution is ADR 0055 plan slice S23b2's job (see the module's own
    /// "Pending content, not errors" section and
    /// [`ScopedMessageAttachmentReference`]'s own doc).
    Available {
        text: Option<String>,
        attachments: Vec<ScopedMessageAttachmentReference>,
        /// The GIPHY reference of a GIF message, `None` when the marker is
        /// absent, invalid, or mixed with a sticker or attachments.
        gif: Option<Box<ChannelMessageGif>>,
        /// A GIF marker whose reference does not validate: the row shows
        /// "GIF unavailable", no image and no URL.
        gif_invalid: bool,
        /// A valid sticker marker on a message with exactly one attachment;
        /// otherwise the message renders as the ordinary attachment.
        sticker: Option<Box<hub_core::sticker::StickerMarker>>,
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
    /// This message has an admitted tombstone (ADR 0055 plan slice S21; the
    /// content index's, `super::index`). Deliberately not "content that happens to be empty":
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
    /// Forward behaviour: the body decodes as a newer Yappers' (a critical field or kind this
    /// build does not know). It is kept as admitted and shows after an update; until then the
    /// reader sees "this message needs a newer version of Yappers".
    NeedsNewerVersion,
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
    /// `None` while the content index has no such origin, which is every
    /// state but [`ScopedAttachmentState::Available`]/`NotDownloaded` and an
    /// origin in another channel.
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
/// How a download waiting for a holder stands (test 0.0.1 #212): what a card
/// shows as "Paused, X of Y" or "Retrying".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentWait {
    /// The verified ciphertext bytes this device held of it after its last
    /// try, of the reference's `ciphertext_bytes`.
    pub received_bytes: u64,
    /// A retry of it runs now.
    pub retrying: bool,
}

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
    /// [`Self::NotDownloaded`], and a fetch of it ended because no holder
    /// could serve it: it waits for one and is fetched again without anyone
    /// asking (`super::attachment_retries`), from where it stopped. A person
    /// may still fetch it, try it again at once, or cancel the wait. It is not
    /// playable: only part of it, if any, is here.
    Waiting(ScopedAttachmentWait),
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

/// One projected scoped message. Mention markup and threads are deferred
/// and simply do not exist as scoped operations yet, so this view carries
/// no placeholder fields for them. Edit and delete (ADR 0055 plan slice S21)
/// *are* modelled, in `content` and `edited` below, and so are reactions and
/// pins (ADR 0055 plan slices S41c and S42c), in `reactions` and `pinned`,
/// and replies (test round 1, T20), in `reply_to`.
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
    /// #37: when this device first stored it, on its own clock ("Received"); `None` when
    /// not known.
    pub received_at_ms: Option<u64>,
    /// ADR 0066: this device first received it after it already knew a
    /// loss of its author signed later than the time it claims -- shown as
    /// a small "arrived after removal" note; presentational only.
    pub arrived_after_removal: bool,
    pub content: ScopedMessageContent,
    /// Whether `content` reflects an admitted `MESSAGE_EDITED` revision
    /// rather than this message's original create text (ADR 0055 plan
    /// slice S21) -- the flag a desktop rendering this view needs to show
    /// "(edited)" next to a message. Always `false` once `content` is
    /// [`ScopedMessageContent::Deleted`]: delete beats edit
    /// unconditionally (the content index's tombstone wins over the current
    /// edit regardless of which order the two were admitted in), so a
    /// deleted message never also reports its last edit.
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
    /// Polls: the card this reader sees for a marked message whose
    /// definition this device holds, `None` for a message that is not a
    /// poll or whose definition has not arrived. See `super::poll_states`.
    pub poll: Option<super::ScopedPollView>,
    /// Whether a live pin names the message (ADR 0055 plan slice S42c, owner
    /// decision 76); never for a deleted or held-back message.
    pub pinned: bool,
    /// Whether the local account blocked the message's author (plan slice
    /// S40, `super::blocks`). The content stays readable; a UI collapses it.
    pub blocked_author: bool,
    /// The message this one answers (test round 1, T20), `None` for one that
    /// answers nothing -- and for one whose content does not show, since the
    /// reference travels inside its encrypted body (see `super::replies`).
    pub reply_to: Option<ScopedMessageReply>,
    /// Why the message waits for review (test round 1, T34,
    /// `super::word_filter`), `None` for one that does not: a view that
    /// carries one is shown only to its author and to members who hold
    /// `moderate_messages`, until it is approved or gone. Its text is
    /// masked by the Space's word filter either way.
    pub review: Option<ScopedMessageReview>,
    /// 6e E3: whether the author was a newcomer on probation when it sent
    /// the message (`super::probation`): a reader shows its links as plain
    /// text, fetches its attachments only when asked, and notifies nobody
    /// of its mentions.
    pub newcomer: bool,
    /// A typed reference or plain-text mention of a role currently assigned to the reader.
    pub role_mention: bool,
    /// #220: the message's `#channel`, `@person` and `@role` references as
    /// this reader shows them: byte ranges of `content`'s text, which already
    /// reads each under its current name, or neutrally where this reader may
    /// not know it (`super::text_refs`). Empty for content without text.
    pub references: Vec<ScopedTextReference>,
    /// docs/design/threads.md: the thread this message is in -- the thread
    /// id its create names -- `None` for a channel message. The main
    /// timeline never lists a thread's message.
    pub thread_id: Option<RoomOperationId>,
    /// The thread started on this message, as the summary under it shows
    /// it, `None` when there is none or the reader may not see it.
    pub thread: Option<Box<super::ScopedThreadSummary>>,
    /// The slash command this message runs (docs/design/bot-accounts.md, "Commands"): the
    /// bot, the command and its typed options, as its create carries them; `None` for an
    /// ordinary message. The bot reads its invocations here; members show the message's
    /// text, and a bot's reply to it a "used /name" line.
    pub bot_command: Option<Box<hub_core::bot_commands::BotInvocation>>,
    /// The embeds and components of the shown revision (docs/design/bot-accounts.md, "Embeds
    /// and components"); `None` when it carries neither. A reader draws them only for an
    /// author whose card marks it automated; an edit replaces them for everyone.
    pub bot_rich: Option<Box<super::ScopedBotRich>>,
    /// The author forwarded this message from another chat (the create's even field 32): a
    /// label only, which names neither the original author nor the chat.
    pub forwarded: bool,
    /// The link preview the create's author embedded (`hub_core::link_preview`), only when it
    /// passes every reader check against the shown text and attachments; its thumbnail names
    /// one of the attachments by index, which a reader shows in the card and not as a file.
    pub link_preview: Option<Box<hub_core::link_preview::LinkPreview>>,
    /// The video posters the create's author embedded (`hub_core::video_poster`), only when
    /// every pair passes the reader check against the shown attachments; each names a video
    /// and its poster file by index, and a reader shows the poster on the video and not as a
    /// file.
    pub video_posters: Vec<hub_core::video_poster::VideoPoster>,
}

/// One live item of a Space's sticker pack (test round 1, GIFs, design
/// slice D8): a message in the hidden expressions channel that carries one
/// valid sticker marker and exactly one attachment. `create_operation_id` is
/// the pack item's own id; the attachment is fetched through the ordinary
/// scoped attachment path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedStickerPackItem {
    pub message_id: RoomMessageId,
    pub create_operation_id: RoomOperationId,
    pub title: String,
    pub width: u16,
    pub height: u16,
    pub sticker_id: [u8; 32],
    pub origin_operation_id: RoomOperationId,
    pub created_at_ms: u64,
}

/// One message's typed Space-wake targets (#170), resolved before the due
/// pass chooses registrations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SpaceWakeMessageFacts {
    pub author: AccountId,
    /// `@person` references, in message order.
    pub member_refs: Vec<AccountId>,
    /// `@role` references, in message order.
    pub role_refs: Vec<RoomOperationId>,
    pub reply_author: Option<AccountId>,
    pub deleted: bool,
    pub held_for_review: bool,
    pub newcomer: bool,
    /// External findings 5, B9: a poll whose definition this device does not hold yet, so its
    /// options cannot be judged: the wake waits for it (asked for here) rather than wake for
    /// what may be held.
    pub poll_pending: bool,
}

/// The message a reply answers (test round 1, T20): the target's create
/// operation id, as the reply's encrypted body names it, and what this
/// device makes of it now -- resolved on every read, so an edit or a delete
/// of the target shows on the reply's next read (see `super::replies`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMessageReply {
    pub target_operation_id: RoomOperationId,
    pub state: ScopedReplyState,
    /// `Some` when the answered message is an expression: the reply strip
    /// shows the localized word instead of a third-party title.
    pub expression: Option<ScopedMessageExpression>,
    /// The command the answered message runs, when it is a slash command: a bot's reply
    /// to it shows "<invoker> used /<command>" above itself.
    pub command: Option<String>,
}

/// What an expression reply quotes instead of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedMessageExpression {
    Gif,
    Sticker,
}

/// How a reply's target stands on this device (test round 1, T20).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedReplyState {
    /// The target shows in the reply's channel with its content: its author,
    /// the author's name as [`ScopedSpaceMember::display_name`] has it, the
    /// first line of its current text cut to 120 characters (empty for an
    /// attachment-only message), whether it carries attachments, and whether
    /// the reply mentions the local account -- it does when the local account
    /// wrote the target and someone else the reply, as a Discord reply pings
    /// the author it answers.
    Available {
        author_account_id: AccountId,
        author_display_name: Option<String>,
        excerpt: String,
        has_attachments: bool,
        mentions_reader: bool,
    },
    /// The target shows in the reply's channel, deleted: its author is still
    /// known, as the deleted message's own row shows it, and the mention
    /// stands as for [`Self::Available`].
    Deleted {
        author_account_id: AccountId,
        author_display_name: Option<String>,
        mentions_reader: bool,
    },
    /// Nothing this device may show answers to the target: it holds no such
    /// message in this channel -- not synced yet, in another channel, or no
    /// message at all -- or its history hides it, or its content does not
    /// show yet. The reply itself stays; a UI shows "Original message
    /// unavailable".
    Missing,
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

/// What opening one message revision's object gave
/// ([`ScopedRoomUseCases::open_message_body`]): its decoded body, or which
/// [`ScopedMessageContent`] state stands in for it.
pub(super) enum MessageBodyRead {
    Opened(Box<ChannelMessageBody>),
    ContentPending,
    KeyPending,
    Malformed,
    /// A newer Yappers wrote it ([`ScopedMessageContent::NeedsNewerVersion`]).
    NeedsNewerVersion,
}

/// B5/P2: where an after-read starts, and the channel's change counter when the reader's page was
/// taken. `messages_after` answers a gap when the counter moved, since the change may be at or
/// below the position and an after-read cannot return it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedMessageAfterCursor {
    position: ScopedMessageCursor,
    changes: u64,
}

impl ScopedMessageAfterCursor {
    /// The cursor's encoded length: the 40-byte message position, then the change counter.
    pub const ENCODED_BYTES: usize = ScopedMessageCursor::ENCODED_BYTES + 8;

    #[must_use]
    pub fn encode(self) -> [u8; Self::ENCODED_BYTES] {
        let mut encoded = [0; Self::ENCODED_BYTES];
        encoded[..ScopedMessageCursor::ENCODED_BYTES].copy_from_slice(&self.position.encode());
        encoded[ScopedMessageCursor::ENCODED_BYTES..].copy_from_slice(&self.changes.to_be_bytes());
        encoded
    }

    #[must_use]
    pub fn decode(encoded: &[u8]) -> Option<Self> {
        let encoded: &[u8; Self::ENCODED_BYTES] = encoded.try_into().ok()?;
        let position = ScopedMessageCursor::decode(&encoded[..ScopedMessageCursor::ENCODED_BYTES])?;
        let changes = u64::from_be_bytes(
            encoded[ScopedMessageCursor::ENCODED_BYTES..]
                .try_into()
                .ok()?,
        );
        Some(Self { position, changes })
    }

    pub(super) const fn new(position: ScopedMessageCursor, changes: u64) -> Self {
        Self { position, changes }
    }

    pub(super) const fn position(self) -> ScopedMessageCursor {
        self.position
    }

    pub(super) const fn changes(self) -> u64 {
        self.changes
    }
}

/// One [`ScopedRoomUseCases::messages`] page: newest-first, bounded by
/// [`MAX_SCOPED_MESSAGE_PAGE_MESSAGES`]. `next_cursor` is `Some` iff strictly
/// older messages remain locally. `after_cursor` starts an after-read from the
/// newest message shown (only a newest-first page carries one), with the
/// channel's change counter at that read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMessagePage {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub messages: Vec<ScopedMessageView>,
    pub next_cursor: Option<ScopedMessageCursor>,
    pub after_cursor: Option<ScopedMessageAfterCursor>,
}

/// [`ScopedRoomUseCases::messages_around`]'s page (test round 1, T20): the
/// newest-first page that holds one message, for jumping to a replied-to
/// message that is not loaded yet. `page.next_cursor` resumes older
/// messages as for any page; `has_newer` says whether messages newer than
/// the page remain, which a UI offers to jump back to the newest page for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMessageAroundPage {
    pub page: ScopedMessagePage,
    pub has_newer: bool,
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
    /// identity. Unreachable for any operation admission actually admitted
    /// (`decode_scoped_channel_publication`'s own shape validation requires
    /// one for a `WRITER_LANE`-scope `MESSAGE_REVISION` object), kept as a typed refusal rather than a panic or a silent skip
    /// in case that invariant is ever violated by a future change.
    #[error("admitted message operation carries no message identity")]
    MissingMessageIdentity,
}

pub(super) fn channel_sort_key(
    state: &GovernanceState,
    summary: &ScopedChannelSummary,
) -> ChannelSortKey {
    ChannelSortKey {
        category: summary.category_id.map(|id| {
            (
                state
                    .category(id)
                    .map(|category| category.order_key.clone())
                    .unwrap_or_else(OrderKey::first),
                id,
            )
        }),
        order_key: summary.order_key.clone(),
        channel_id: summary.channel_id,
    }
}

impl ScopedTextReference {
    /// Only text outside admitted references can mention another identity by
    /// name. The projection supplies disjoint byte spans in display order.
    pub fn any_plain_text(text: &str, references: &[Self], matches: impl Fn(&str) -> bool) -> bool {
        let mut end = 0;
        for reference in references {
            if text.get(end..reference.start).is_some_and(&matches) {
                return true;
            }
            end = end.max(reference.end);
        }
        text.get(end..).is_some_and(matches)
    }
}

#[cfg(feature = "test-hooks")]
thread_local! {
    static ROLE_WORK: std::cell::Cell<(usize, usize, usize)> = const { std::cell::Cell::new((0, 0, 0)) };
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
    /// Each Space and its channels are read off the room's governance
    /// (`super::governance::state`), which every authoring shares.
    ///
    /// ADR 0055 plan slice S37c: a Space whose current incarnation the local
    /// account's directory lists as left -- a leave or removal another device
    /// of the account recorded -- is left out too, while this device's own
    /// state still shows the membership (`super::space_directory`). A
    /// directory this device cannot read hides nothing. So is a Space the
    /// account waits to leave (`super::pending_leave`).
    pub(crate) fn list_joined_rooms(
        &self,
    ) -> Result<Vec<ScopedSpaceSummary>, ScopedProjectionError> {
        let store = self.app.store();
        let local_account_id = self.local_account_id()?;
        let room_ids = store
            .room_scoped_known_rooms()
            .map_err(ScopedRoomError::from)?;
        let directory = self.space_directory().ok();
        // 0.0.1 test #185: a Space the account waits to leave shows nowhere.
        let leaving = self.pending_leaves();
        let mut summaries = Vec::new();
        for room_id in room_ids.into_iter().filter(|room| !leaving.contains(room)) {
            let result = (|| -> Result<Option<ScopedSpaceSummary>, ScopedProjectionError> {
                let state = governance::state(&self.app, room_id)?;
                let Some(name) = state.name() else {
                    return Ok(None);
                };
                if !state.is_member(local_account_id) {
                    return Ok(None);
                }
                let hidden = directory.as_deref().is_some_and(|directory| {
                    super::space_directory::space_hidden(directory, &state, local_account_id)
                });
                if hidden {
                    return Ok(None);
                }
                let owner_account_id = state.owner_account_id();
                let archived = state.is_archived();
                if archived && owner_account_id == Some(local_account_id) {
                    return Ok(None);
                }
                let mut channel_count = 0;
                for (channel_id, _) in state.channels() {
                    if archived {
                        break;
                    }
                    let counts = !state.is_channel_archived(channel_id)
                        && state.channel_access(local_account_id, channel_id).is_some();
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
                let banner = state
                    .space_banner()
                    .map(|banner| self.cover_summary(banner))
                    .transpose()?;
                Ok(Some(ScopedSpaceSummary {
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
                    banner,
                    archived,
                    keys_need_update: state.keys_held_back_for(local_account_id),
                }))
            })();
            match result {
                Ok(Some(summary)) => summaries.push(summary),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(room = ?room_id, ?error, "skipping unreadable joined room")
                }
            }
        }
        Ok(summaries)
    }

    pub fn list_spaces(&self) -> Result<Vec<ScopedSpaceSummary>, ScopedProjectionError> {
        self.list_joined_rooms()?
            .into_iter()
            .filter_map(
                |summary| match governance::committed_state(&self.app, summary.room_id) {
                    Ok(state)
                        if state.space_kind()
                            == Some(hub_core::room_scoped_control::SpaceKind::SPACE) =>
                    {
                        Some(Ok(summary))
                    }
                    Ok(_) => None,
                    Err(error) => {
                        tracing::warn!(room = ?summary.room_id, ?error, "skipping unreadable Space");
                        None
                    },
                },
            )
            .collect()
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
    /// of them. A Space the account waits to leave shows not at all
    /// (`super::pending_leave`).
    pub fn syncing_spaces(&self) -> Result<Vec<ScopedSyncingSpace>, ScopedProjectionError> {
        let directory = self.space_directory()?;
        let local_account_id = self.local_account_id()?;
        let leaving = self.pending_leaves();
        let mut syncing: Vec<ScopedSyncingSpace> = Vec::new();
        for entry in directory.entries() {
            let room_id = entry.room_id;
            if leaving.contains(&room_id) {
                continue;
            }
            if let Some(listed) = syncing.iter_mut().find(|space| space.room_id == room_id) {
                listed.since_ms = listed.since_ms.min(entry.joined_at_ms);
                continue;
            }
            let state = governance::state(&self.app, room_id)?;
            if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP) {
                continue;
            }
            let shown = state.genesis_operation_id().is_some() && state.is_member(local_account_id);
            let needs_sync =
                super::space_directory::space_needs_sync(&directory, room_id, Some(&state));
            if shown || !needs_sync {
                continue;
            }
            let report = self.app.scoped_room_runtime.bootstrap_report(room_id);
            let known_members = directory
                .entries()
                .iter()
                .filter(|listed| listed.room_id == room_id)
                .flat_map(|listed| listed.bootstrap.as_slice())
                .map(|(account_id, _)| *account_id)
                .filter(|account_id| *account_id != local_account_id)
                .collect::<BTreeSet<AccountId>>()
                .len();
            syncing.push(ScopedSyncingSpace {
                room_id,
                since_ms: entry.joined_at_ms,
                state: report.map_or(ScopedSyncingState::NoPeerReachable, |report| report.state),
                last_attempt_ms: report.and_then(|report| report.last_attempt_ms),
                known_members,
            });
        }
        // Rank 35: the Spaces a words-only restore learned and is fetching, until their
        // history verifies (`crate::account_restore::spaces`).
        for room_id in crate::account_restore::spaces::candidate_rooms(&self.app) {
            if leaving.contains(&room_id) || syncing.iter().any(|space| space.room_id == room_id) {
                continue;
            }
            let state = governance::state(&self.app, room_id)?;
            if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP)
                || (state.genesis_operation_id().is_some() && state.is_member(local_account_id))
            {
                continue;
            }
            let candidates = crate::account_restore::spaces::candidates_for(&self.app, room_id);
            if candidates
                .iter()
                .all(|(incarnation, _)| state.is_admitted(*incarnation))
            {
                continue;
            }
            let report = self.app.scoped_room_runtime.bootstrap_report(room_id);
            syncing.push(ScopedSyncingSpace {
                room_id,
                since_ms: candidates
                    .iter()
                    .filter_map(|(incarnation, _)| {
                        crate::account_restore::spaces::candidate_joined_at(
                            &self.app,
                            room_id,
                            *incarnation,
                        )
                    })
                    .min()
                    .unwrap_or_default(),
                state: report.map_or(ScopedSyncingState::NoPeerReachable, |report| report.state),
                last_attempt_ms: report.and_then(|report| report.last_attempt_ms),
                known_members: candidates
                    .iter()
                    .flat_map(|(_, hints)| hints.iter().map(|(account, _)| *account))
                    .filter(|account| *account != local_account_id)
                    .collect::<BTreeSet<AccountId>>()
                    .len(),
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
        let state = governance::state(&self.app, room_id)?;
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

    /// Every channel of `room_id` the room's governance names (P2.1, ADR
    /// 0057 D10: never a read of the room's known scopes), with whether the
    /// local account currently holds access to each, and its unread count
    /// read off its counter row (`index`'s "Unread counters"). A deleted channel, and every channel
    /// of a deleted Space, is left out (ADR 0055 plan slice S41c).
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
    /// `hub_room::ScopedSpaceCategory::order_key`, read fresh from the
    /// governance this call reads -- never cached, so a concurrent
    /// [`Self::categories`] and `channels` call can never disagree about
    /// where a category sits.
    ///
    /// **Uncategorised resolution.** A channel reads as uncategorised
    /// (`category_id: None`) when it has never been placed at all, or its
    /// placement names a category the governance does not resolve to a
    /// current, *active* one -- unknown locally, or archived. `hub_room`'s
    /// S20a rules deliberately admit such a placement rather than
    /// stalling it (a channel's visibility must never depend on unrelated
    /// Space-governance timing); this is that rule's read half, applied
    /// identically here via [`authoring::resolved_channel_bucket`], the same
    /// helper [`Self::move_channel`]'s own neighbour resolution uses so the
    /// two can never disagree about which bucket a channel is showing in.
    pub fn channels(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedChannelSummary>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        // ADR 0055 plan slice S41c: a deleted Space lists no channel.
        if state.is_archived() {
            return Ok(Vec::new());
        }
        if state.channels().any(|(id, channel)| {
            channel.archived.is_none() && state.channel_access(local_account_id, id).is_some()
        }) {
            self.settle_permissions(room_id, index::PermissionTarget::All)?;
        }
        let mut entries = Vec::new();
        for (channel_id, _) in state.channels() {
            if let Some(summary) =
                self.project_channel_summary(room_id, channel_id, local_account_id, &state)?
            {
                entries.push((channel_sort_key(&state, &summary), summary));
            }
        }
        entries.sort_by(|(a, _), (b, _)| a.cmp(b));
        Ok(entries.into_iter().map(|(_, summary)| summary).collect())
    }

    /// The id of `room_id`'s hidden expressions channel, when one exists and
    /// the local account reads it. The sticker pack lives there; the channel
    /// never appears in [`Self::channels`]. Review M2: only a live text
    /// channel that grants Everyone access counts, so every member resolves
    /// the same channel, and of several the smallest id wins.
    pub fn expressions_channel(
        &self,
        room_id: RoomId,
    ) -> Result<Option<RoomChannelId>, ScopedProjectionError> {
        let local = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        // Review M2: of the marked channels that can hold the pack, the
        // lowest channel id, so every reader of the same state picks one.
        Ok(state
            .channels()
            .filter(|(channel_id, channel)| {
                channel.expressions
                    && channel.archived.is_none()
                    && channel.channel_type == RoomChannelType::TEXT
                    && state
                        .live_access_grants(*channel_id)
                        .values()
                        .any(|(grantee, _)| *grantee == RoomChannelAccessGrantee::Everyone)
                    && state.channel_access(local, *channel_id).is_some()
            })
            .map(|(channel_id, _)| channel_id)
            .min())
    }

    /// The live items of `room_id`'s Space sticker pack, newest first
    /// (test round 1, GIFs, design slice D8): messages in the hidden
    /// expressions channel that carry a valid sticker marker and exactly one
    /// attachment, capped at [`hub_core::limits::SPACE_EXPRESSIONS_MAX_ITEMS`].
    pub fn expression_pack(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
    ) -> Result<Vec<ScopedStickerPackItem>, ScopedProjectionError> {
        let Some(channel_id) = self.expressions_channel(room_id)? else {
            return Ok(Vec::new());
        };
        let max = hub_core::limits::SPACE_EXPRESSIONS_MAX_ITEMS;
        let mut items = Vec::new();
        let mut before = None;
        loop {
            let page = self.messages(
                device,
                room_id,
                channel_id,
                ScopedMessagePageRequest { before, limit: 100 },
            )?;
            for message in page.messages {
                let ScopedMessageContent::Available {
                    sticker: Some(marker),
                    attachments,
                    ..
                } = &message.content
                else {
                    continue;
                };
                if marker.validate().is_err() || attachments.len() != 1 {
                    continue;
                }
                let attachment = &attachments[0];
                if attachment.state == ScopedAttachmentState::Invalid {
                    continue;
                }
                items.push(ScopedStickerPackItem {
                    message_id: message.message_id,
                    create_operation_id: message.create_operation_id,
                    title: marker.title.as_str().to_owned(),
                    width: marker.width,
                    height: marker.height,
                    sticker_id: marker.sticker_id,
                    origin_operation_id: attachment.origin_operation_id,
                    created_at_ms: message.created_at_ms,
                });
                if items.len() >= max {
                    return Ok(items);
                }
            }
            let Some(next) = page.next_cursor else {
                break;
            };
            before = Some(next);
        }
        Ok(items)
    }

    pub(super) fn project_channel_summary(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        local: AccountId,
        state: &Arc<GovernanceState>,
    ) -> Result<Option<ScopedChannelSummary>, ScopedProjectionError> {
        let Some(channel) = state
            .channel(channel_id)
            .filter(|channel| channel.archived.is_none())
        else {
            return Ok(None);
        };
        // The hidden expressions channel holds the Space sticker pack and is
        // never part of the ordinary channel list, its unread counts, search
        // or notifications. Its messages still sync and read by id.
        if channel.expressions {
            return Ok(None);
        }
        let Some(mode) = state.channel_access(local, channel_id) else {
            return Ok(None);
        };
        let Some(history) = state.channel_history(local, channel_id) else {
            return Ok(None);
        };
        index::ensure_index_ready(&self.app, room_id)?;
        let unread_count = self.unread_badge(room_id, channel_id, local, history)?;
        let pinned_count = self.shown_pin_count(room_id, channel_id, local, state)?;
        let (category_id, order_key) = authoring::resolved_channel_bucket(state, channel_id);
        Ok(Some(ScopedChannelSummary {
            channel_id,
            name: channel.name.clone(),
            topic: channel.topic.clone(),
            icon: channel.icon.clone(),
            pinned_count,
            is_private: state.is_private(channel_id),
            mode,
            channel_type: channel.channel_type,
            voice_standing: state.voice_standing(local, channel_id),
            chat_channel_id: state.channel_chat(local, channel_id),
            cover: state
                .channel_cover(channel_id)
                .map(|cover| self.cover_summary(cover))
                .transpose()?,
            unread_count,
            category_id,
            order_key,
            removed_member_may_read: epoch_rotation::removed_member_may_read(
                &self.app, state, channel_id,
            ),
        }))
    }

    /// Who is in `channel_id` of `room_id` now (plan slice V4, ADR 0055
    /// owner decision 45): every live voice state this device holds for the
    /// channel, in account order, this device's own participation included
    /// with the flags it last asked for (see `super::voice_presence`). Only
    /// for a reader of the channel, refused with
    /// [`ScopedRoomError::NoChannelAccess`] otherwise, and for a deleted
    /// channel or Space (ADR 0055 plan slice S41c); a text channel has
    /// nobody in it.
    /// How many distinct people are in this device's live voice channel, by
    /// account: a count only, never a name or a member row.
    #[must_use]
    pub fn local_voice_people(&self) -> Option<u32> {
        let (room_id, channel_id) = self.local_voice_channel()?;
        let participants = self
            .app
            .scoped_room_runtime
            .voice_presence()
            .participants(room_id, channel_id);
        let accounts: BTreeSet<_> = participants
            .iter()
            .map(|participant| participant.account_id)
            .collect();
        Some(u32::try_from(accounts.len()).unwrap_or(u32::MAX))
    }

    pub fn voice_participants(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<Vec<ScopedVoiceParticipant>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if state.channel_access(local_account_id, channel_id).is_none() {
            return Err(self
                .channel_refusal(&state, room_id, channel_id, local_account_id)
                .into());
        }
        super::channel_settings::require_live_channel(&state, channel_id)?;
        let participants = self
            .app
            .scoped_room_runtime
            .voice_presence()
            .participants(room_id, channel_id);
        let names = member_profiles::member_display_names(
            &self.app,
            room_id,
            &state,
            local_account_id,
            participants
                .iter()
                .map(|participant| participant.account_id),
        );
        let blocked = blocks::blocked_accounts(&self.app);
        Ok(participants
            .into_iter()
            .map(|participant| {
                let can_stream = super::member_moderation::streams_now(
                    &state,
                    participant.account_id,
                    channel_id,
                );
                ScopedVoiceParticipant {
                    can_stream,
                    video: participant.video && can_stream,
                    display_name: names.get(&participant.account_id).cloned(),
                    blocked: blocked.contains(&participant.account_id),
                    ..participant
                }
            })
            .collect())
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
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        let rank = self.space_role_ranks(room_id, &state)?;
        Ok(state
            .members()
            .map(|(account_id, membership_operation_id)| {
                self.space_member(
                    room_id,
                    &state,
                    &rank,
                    local_account_id,
                    account_id,
                    membership_operation_id,
                )
            })
            .collect())
    }

    /// Local cached names for a bounded shared-content page; never requests member cards.
    pub(crate) fn shared_content_names(
        &self,
        room_id: RoomId,
        accounts: impl IntoIterator<Item = AccountId>,
    ) -> Result<std::collections::BTreeMap<AccountId, String>, ScopedProjectionError> {
        let local = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local,
            }
            .into());
        }
        Ok(member_profiles::member_display_names(
            &self.app, room_id, &state, local, accounts,
        ))
    }

    /// P-PRESENCE-SCALE section 3: [`Self::space_members`] one page at a
    /// time, for a virtualized member list: at most `limit` members, those
    /// after `after` in ascending account order, each named from its names
    /// row alone, with the account the next page starts after and the
    /// Space's member count. The same refusal as [`Self::space_members`].
    pub fn space_members_page(
        &self,
        room_id: RoomId,
        after: Option<AccountId>,
        limit: usize,
    ) -> Result<ScopedSpaceMemberPage, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        let rank = self.space_role_ranks(room_id, &state)?;
        // A range read from the cursor, never a walk over the members before it (G7-01).
        let mut rest = state.members_after(after);
        let members: Vec<ScopedSpaceMember> = rest
            .by_ref()
            .take(limit)
            .map(|(account_id, membership_operation_id)| {
                self.space_member(
                    room_id,
                    &state,
                    &rank,
                    local_account_id,
                    account_id,
                    membership_operation_id,
                )
            })
            .collect();
        let next = rest
            .next()
            .and(members.last().map(|member| member.account_id));
        Ok(ScopedSpaceMemberPage {
            members,
            next,
            total: state.member_count(),
            bots: member_profiles::member_bot_count(&self.app, room_id, &state, local_account_id),
        })
    }

    /// G7-01: the member list rows of `accounts`, as [`Self::space_members_page`] gives them, for
    /// the rows a changed member card made stale: one point read per account, never a page. An
    /// account that is no current member is left out. The same refusal as
    /// [`Self::space_members`].
    pub fn space_members_by_id(
        &self,
        room_id: RoomId,
        accounts: &[AccountId],
    ) -> Result<Vec<ScopedSpaceMember>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        let rank = self.space_role_ranks(room_id, &state)?;
        Ok(accounts
            .iter()
            .filter_map(|account_id| {
                let membership = state.membership(*account_id)?;
                Some(self.space_member(
                    room_id,
                    &state,
                    &rank,
                    local_account_id,
                    *account_id,
                    membership,
                ))
            })
            .collect())
    }

    /// Which of the local account's Spaces list each of `accounts` as a current member, in
    /// `accounts`' order: what the desktop shows of an account it decides about (owner,
    /// 2026-10-24). One read of the known rooms, then each room's governance only where it is
    /// already in memory ([`governance::loaded_state`]) and a point lookup per account: a room no
    /// read has loaded yet is left out rather than folded here, so the answer may be partial and
    /// never costs a load or a wait on a writer. Groups, unnamed and deleted Spaces and rooms the
    /// local account is no member of are left out, as the Space list leaves them out.
    pub fn shared_spaces(
        &self,
        accounts: &[AccountId],
    ) -> Result<Vec<(AccountId, Vec<RoomId>)>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let room_ids = self
            .app
            .store()
            .room_scoped_known_rooms()
            .map_err(ScopedRoomError::from)?;
        let mut shared: Vec<(AccountId, Vec<RoomId>)> = accounts
            .iter()
            .map(|account_id| (*account_id, Vec::new()))
            .collect();
        for room_id in room_ids {
            let Some(state) = governance::loaded_state(&self.app, room_id) else {
                continue;
            };
            if state.name().is_none()
                || state.is_archived()
                || !state.is_member(local_account_id)
                || state.space_kind() != Some(hub_core::room_scoped_control::SpaceKind::SPACE)
            {
                continue;
            }
            for (account_id, room_ids) in &mut shared {
                if *account_id != local_account_id && state.is_member(*account_id) {
                    room_ids.push(room_id);
                }
            }
        }
        Ok(shared)
    }

    /// #52: the current members of `room_id` a picker's `query` names, a
    /// bounded page at a time: on the first page the local account and the
    /// members whose account id starts with a hex `query` (the member list
    /// shows a member without a name by its id), then on every page the
    /// members whose shown name has a word that starts with `query`
    /// (`member_profiles`' word index, a bounded range read), in name order.
    /// No list of every member is read. An empty query finds no member: a
    /// picker shows the Space's roles then. `after` is a page's `next`.
    pub fn search_space_members(
        &self,
        room_id: RoomId,
        query: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<ScopedSpaceMemberSearchPage, ScopedProjectionError> {
        let invalid = || {
            ScopedProjectionError::from(ScopedRoomError::Rejected(
                ScopedRejectReason::InvalidPayload,
            ))
        };
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        let query = member_profiles::fold_name(query);
        if query.len() > SPACE_MEMBER_SEARCH_QUERY_BYTES {
            return Err(invalid());
        }
        let limit = limit.clamp(1, SPACE_MEMBER_SEARCH_LIMIT);
        let after = match after {
            None => None,
            Some(cursor) => {
                if cursor.len() < AccountId::BYTE_LEN {
                    return Err(invalid());
                }
                let (account, word) = cursor.split_at(AccountId::BYTE_LEN);
                let account: [u8; 32] = account.try_into().map_err(|_| invalid())?;
                let word = std::str::from_utf8(word).map_err(|_| invalid())?;
                Some((word.to_owned(), AccountId::from_bytes(account)))
            }
        };
        if query.is_empty() {
            return Ok(ScopedSpaceMemberSearchPage {
                members: Vec::new(),
                next: None,
            });
        }
        // The first page's own finds, read again on every page so a later
        // page leaves them out.
        let mut first: Vec<AccountId> = Vec::new();
        // External findings 5, B14: names are searched as the Space shows them, masked, so a
        // filtered word never finds the member whose name hides it.
        if member_profiles::local_member_name(&self.app, local_account_id).is_some_and(|name| {
            member_profiles::name_match(&self.masked(&state, &name), &query).is_some()
        }) {
            first.push(local_account_id);
        }
        if let Some(lower) = account_prefix_floor(&query) {
            let mut candidates = state.members_after(Some(lower));
            let exact = state
                .membership(lower)
                .map(|membership| (lower, membership));
            for (account_id, _) in exact.into_iter().chain(&mut candidates) {
                if first.len() >= limit {
                    break;
                }
                let hex = hex_id(account_id);
                if !hex.starts_with(&query) {
                    break;
                }
                if !first.contains(&account_id) {
                    first.push(account_id);
                }
            }
        }
        let mut accounts = if after.is_none() {
            first.clone()
        } else {
            Vec::new()
        };
        let wanted = limit.saturating_sub(accounts.len()).max(1);
        let found = member_profiles::member_name_search(
            &self.app,
            room_id,
            &query,
            after.as_ref(),
            wanted,
            wanted.saturating_mul(4),
        );
        let shown = member_profiles::member_display_names(
            &self.app,
            room_id,
            &state,
            local_account_id,
            found.accounts.iter().copied(),
        );
        for account_id in found.accounts {
            // The names rows can hold a member removed a moment ago; a name matches as shown.
            if state.is_member(account_id)
                && !first.contains(&account_id)
                && shown
                    .get(&account_id)
                    .is_some_and(|name| member_profiles::name_match(name, &query).is_some())
            {
                accounts.push(account_id);
            }
        }
        let next = found.next.map(|(word, account_id)| {
            let mut cursor = account_id.as_bytes().to_vec();
            cursor.extend_from_slice(word.as_bytes());
            cursor
        });
        let rank = self.space_role_ranks(room_id, &state)?;
        let members = accounts
            .into_iter()
            .filter_map(|account_id| {
                let membership = state.membership(account_id)?;
                Some(self.space_member(
                    room_id,
                    &state,
                    &rank,
                    local_account_id,
                    account_id,
                    membership,
                ))
            })
            .collect();
        Ok(ScopedSpaceMemberSearchPage { members, next })
    }

    /// Each of `room_id`'s roles by its place in the Space's role order.
    fn space_role_ranks(
        &self,
        room_id: RoomId,
        state: &GovernanceState,
    ) -> Result<BTreeMap<RoomOperationId, usize>, ScopedProjectionError> {
        Ok(self
            .space_role_order(room_id, state)?
            .iter()
            .enumerate()
            .map(|(rank, role)| (role.role_id, rank))
            .collect())
    }

    /// Catalog rows visited by both ranking and explicit lists, assigned IDs
    /// looked up, and high-water mark of the page's live role name buffers.
    #[cfg(feature = "test-hooks")]
    pub fn take_role_projection_work(&self) -> (usize, usize, usize) {
        ROLE_WORK.with(std::cell::Cell::take)
    }

    #[cfg(feature = "test-hooks")]
    pub(super) fn count_assigned_roles(&self, ids: usize, names: usize) {
        ROLE_WORK.with(|work| {
            let (catalog, assigned, peak) = work.get();
            work.set((catalog, assigned + ids, peak.max(names)));
        });
    }

    /// The member list row of `account_id`, a current member of `room_id`
    /// by `membership_operation_id`: its roles in `rank`'s order, named from
    /// its names row.
    fn space_member(
        &self,
        room_id: RoomId,
        state: &GovernanceState,
        rank: &BTreeMap<RoomOperationId, usize>,
        local_account_id: AccountId,
        account_id: AccountId,
        membership_operation_id: RoomOperationId,
    ) -> ScopedSpaceMember {
        let mut role_ids: Vec<RoomOperationId> =
            state.member_roles(account_id).into_iter().collect();
        role_ids.sort_by_key(|role_id| rank.get(role_id).copied().unwrap_or(usize::MAX));
        let named = member_profiles::member_name(&self.app, room_id, account_id, local_account_id);
        ScopedSpaceMember {
            account_id,
            is_owner: state.owner_account_id() == Some(account_id),
            is_local: account_id == local_account_id,
            // External findings 5, B14: shown masked by the Space's word filter.
            display_name: named.as_ref().map(|(name, _)| self.masked(state, name)),
            membership_operation_id,
            is_admin: state.is_admin(account_id),
            role_ids,
            has_avatar: named.as_ref().is_some_and(|(_, mark)| mark.has_avatar),
            profile_revision: named.as_ref().map(|(_, mark)| mark.profile_revision),
            photo_hash: named.as_ref().and_then(|(_, mark)| mark.photo_hash),
            automated: named.as_ref().is_some_and(|(_, mark)| mark.automated),
            ai_operated: named.as_ref().is_some_and(|(_, mark)| mark.ai_operated),
        }
    }

    /// `room_id`'s roles (ADR 0055 plan slice S33b, owner decision 30) in the
    /// Space's role order ([`Self::space_role_order`]), each with its current
    /// name, mask and look and how many current members hold it. A deleted
    /// role is left out. Requires the local account to currently be a Space
    /// member, the same refusal [`Self::space_members`] gives
    /// ([`ScopedRoomError::NotSpaceMember`]).
    pub fn space_roles(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedRoleSummary>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        let roles = self.space_role_order(room_id, &state)?;
        if roles.is_empty() {
            return Ok(Vec::new());
        }
        Ok(roles
            .into_iter()
            .map(|role| ScopedRoleSummary {
                role_id: role.role_id,
                name: role.name,
                permissions: role.permissions,
                color: role.color,
                badge: role.badge,
                hoist: role.hoist,
                member_count: state.role_member_count(role.role_id),
            })
            .collect())
    }

    /// `room_id`'s open ownership offers (ADR 0063), each naming its heir and
    /// whether the local account is that heir (`mine`) or the owner who made
    /// the offer (`by_me`). Requires the local account to currently be a
    /// Space member, the same refusal [`Self::space_roles`] gives.
    pub fn space_ownership_offers(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedOwnershipOfferSummary>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        Ok(state
            .ownership_offers()
            .iter()
            .map(|offer| ScopedOwnershipOfferSummary {
                offer_id: offer.operation_id,
                heir_account_id: offer.heir_account_id,
                mine: offer.heir_account_id == local_account_id,
                by_me: offer.offering_account_id == local_account_id,
            })
            .collect())
    }

    /// `state`'s standing roles in the Space's role order, highest first:
    /// the order they were defined in, by their defining operation's
    /// `(created_at_ms, operation_id)`, the G9 order messages are listed in.
    /// Roles carry no position of their own, so the first defined ranks
    /// highest, as the role list shows it on top (test round 1, T10). The
    /// governance keeps no clock of a role's definition, so each is read off
    /// its own defining operation, one point read per role.
    fn space_role_order(
        &self,
        room_id: RoomId,
        state: &GovernanceState,
    ) -> Result<Vec<ScopedSpaceRole>, ScopedProjectionError> {
        let space_scope = authoring::space_scope(room_id);
        let mut ordered: Vec<((u64, RoomOperationId), ScopedSpaceRole)> = Vec::new();
        for role in state.roles() {
            #[cfg(feature = "test-hooks")]
            ROLE_WORK.with(|work| {
                let (catalog, assigned, peak) = work.get();
                work.set((catalog + 1, assigned, peak));
            });
            let defined =
                authoring::find_scope_operation(self.app.store(), space_scope, role.role_id)?;
            let defined_at =
                defined.map_or(0, |operation| operation.unsigned.id_body.created_at_ms);
            ordered.push(((defined_at, role.role_id), role));
        }
        ordered.sort_by(|(a, _), (b, _)| a.cmp(b));
        Ok(ordered.into_iter().map(|(_, role)| role).collect())
    }

    /// `channel_id`'s access list (ADR 0055 plan slice S36c, owner decision
    /// 32): every live access grant of the channel -- one no revocation with
    /// effect names -- with its grantee and mode, keyed by the grant's own
    /// operation id, the one [`Self::revoke_channel_access`] names, as
    /// [`hub_room::GovernanceState::live_access_grants`] states them. Only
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
        let state = governance::state(&self.app, room_id)?;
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
        let (local_account_id, state, history) = self.message_reading(room_id, channel_id)?;
        let limit = page.limit.clamp(1, MAX_SCOPED_MESSAGE_PAGE_MESSAGES);
        let before_position = page
            .before
            .map(|cursor| (cursor.created_at_ms, cursor.operation_id));
        // P2: the counter is sampled before the page read, so a change racing this read leaves the
        // cursor behind the counter and the next after-read gaps, never misses it.
        let changes = index::channel_change_counter(self.app.store(), room_id, channel_id)?;
        let mut page = self.message_page(
            device,
            room_id,
            channel_id,
            local_account_id,
            &state,
            history,
            before_position,
            limit,
        )?;
        if before_position.is_none() {
            page.after_cursor = page.messages.first().map(|message| {
                ScopedMessageAfterCursor::new(
                    ScopedMessageCursor::new(message.created_at_ms, message.create_operation_id),
                    changes,
                )
            });
        }
        Ok(page)
    }

    /// B5/P1/P2: only the messages of `channel_id` newer than `after.position`, from ONE forward
    /// range read bounded by `limit`, so a message admitted between that read and opening them is
    /// never dropped. `after.changes` is the channel's change counter when the reader's page was
    /// taken; a different counter means an edit, delete, reaction, pin, unpin, approval, late
    /// arrival or key release may sit at or below the position, which this read cannot return, so
    /// `Ok(None)` asks for a reload. `Ok(None)` also answers when more than `limit` are newer.
    /// Refused exactly as [`Self::messages`] is.
    pub fn messages_after(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        after: ScopedMessageAfterCursor,
        limit: usize,
    ) -> Result<Option<ScopedMessagePage>, ScopedProjectionError> {
        self.messages_after_impl(device, room_id, channel_id, after, limit, || {})
    }

    /// [`Self::messages_after`] with a hook between its one forward read and opening the rows --
    /// what the P1 admission-race test runs a send in.
    #[cfg(test)]
    pub(super) fn messages_after_with_gate(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        after: ScopedMessageAfterCursor,
        limit: usize,
        between_scan_and_open: impl FnOnce(),
    ) -> Result<Option<ScopedMessagePage>, ScopedProjectionError> {
        self.messages_after_impl(
            device,
            room_id,
            channel_id,
            after,
            limit,
            between_scan_and_open,
        )
    }

    fn messages_after_impl(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        after: ScopedMessageAfterCursor,
        limit: usize,
        between_scan_and_open: impl FnOnce(),
    ) -> Result<Option<ScopedMessagePage>, ScopedProjectionError> {
        let (local_account_id, state, _history) = self.message_reading(room_id, channel_id)?;
        let limit = limit.clamp(1, MAX_SCOPED_MESSAGE_PAGE_MESSAGES);
        let changes = index::channel_change_counter(self.app.store(), room_id, channel_id)?;
        if changes != after.changes() {
            return Ok(None);
        }
        let position = after.position();
        let after_position = (position.created_at_ms, position.operation_id);
        let newer = self.timeline_scan_newer(room_id, channel_id, after_position, limit + 1)?;
        if newer.len() > limit {
            return Ok(None);
        }
        between_scan_and_open();
        let mut messages = self.open_page_messages(
            device,
            room_id,
            channel_id,
            local_account_id,
            &state,
            &newer,
        )?;
        // docs/design/threads.md: a thread's messages leave the main timeline.
        messages.retain(main_timeline_shows);
        let after_cursor = messages
            .first()
            .map(|message| {
                ScopedMessageAfterCursor::new(
                    ScopedMessageCursor::new(message.created_at_ms, message.create_operation_id),
                    changes,
                )
            })
            .or(Some(after));
        Ok(Some(ScopedMessagePage {
            room_id,
            channel_id,
            messages,
            next_cursor: None,
            after_cursor,
        }))
    }

    /// The newest-first page of `channel_id` that holds the message
    /// `create_operation_id` creates (test round 1, T20), for jumping to a
    /// replied-to message that is not loaded yet: at most half of `limit`
    /// newer messages, then that message and older ones, `limit` in all
    /// where the channel holds that many, clamped as [`Self::messages`]
    /// clamps it. `Ok(None)` when the local account's history of the channel
    /// shows no such message here, as [`Self::scoped_message_view`] answers;
    /// refused exactly as [`Self::messages`] is. Cost: one short forward
    /// range read past the message, then one page read.
    pub fn messages_around(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        limit: usize,
    ) -> Result<Option<ScopedMessageAroundPage>, ScopedProjectionError> {
        let (local_account_id, state, history) = self.message_reading(room_id, channel_id)?;
        let Some(message) = self.resolve_message(room_id, channel_id, create_operation_id)? else {
            return Ok(None);
        };
        let created_at_ms = message.create.unsigned.id_body.created_at_ms;
        if !history.shows(created_at_ms) {
            return Ok(None);
        }
        let limit = limit.clamp(1, MAX_SCOPED_MESSAGE_PAGE_MESSAGES);
        let newer_limit = limit / 2;
        // The row just past the newest the page keeps bounds the page.
        let newer = self.timeline_scan_newer(
            room_id,
            channel_id,
            (created_at_ms, create_operation_id),
            newer_limit + 1,
        )?;
        let before_position = newer.get(newer_limit).copied();
        let page = self.message_page(
            device,
            room_id,
            channel_id,
            local_account_id,
            &state,
            history,
            before_position,
            limit,
        )?;
        Ok(Some(ScopedMessageAroundPage {
            page,
            has_newer: before_position.is_some(),
        }))
    }

    /// What reading `channel_id`'s messages needs, and the refusals
    /// [`Self::messages`] documents: the local account, the room's
    /// governance and the account's history of the channel, with the content
    /// index ready.
    pub(super) fn message_reading(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<(AccountId, Arc<GovernanceState>, ScopedChannelHistory), ScopedProjectionError>
    {
        let local_account_id = self.local_account_id()?;

        // ADR 0055 plan slice S46e: content standing (which create shows,
        // which edit or tombstone currently takes effect on it) comes from
        // the content index (design section 7), never a content fold -- see
        // the module doc's "Denied content", now index-backed. Only channel
        // access, whether the channel is live and history entitlement stay
        // governance, which the room's governance state answers.
        let state = governance::state(&self.app, room_id)?;
        if state
            .channel_lane_basis(channel_id, local_account_id)
            .is_none()
        {
            return Err(self
                .channel_refusal(&state, room_id, channel_id, local_account_id)
                .into());
        }
        super::channel_settings::require_live_channel(&state, channel_id)?;
        // `channel_lane_basis` just confirmed access, so a history always
        // resolves too (`GovernanceState::channel_history`'s own contract).
        let history = state
            .channel_history(local_account_id, channel_id)
            .ok_or_else(|| self.channel_refusal(&state, room_id, channel_id, local_account_id))?;
        index::ensure_index_ready(&self.app, room_id)?;
        Ok((local_account_id, state, history))
    }

    /// SPC-02: the refusal a channel read gives when `channel_id` has no basis for `account_id`.
    /// A member whose device has not completed its first opening exchange in `room_id` since
    /// this process started may still be waiting for the channel's scope and the member's own
    /// grant, so the channel may arrive: that is [`ScopedRoomError::ChannelCatchingUp`], not a
    /// denial. Once one exchange completed in the room, or for a non-member, the refusal is
    /// [`ScopedRoomError::NoChannelAccess`] as before.
    fn channel_refusal(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        channel_id: RoomChannelId,
        account_id: AccountId,
    ) -> ScopedRoomError {
        if state.is_member(account_id) && !self.app.scoped_room_runtime.room_exchanged(room_id) {
            ScopedRoomError::ChannelCatchingUp {
                room_id,
                channel_id,
            }
        } else {
            ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            }
        }
    }

    /// One newest-first page of at most `limit` messages strictly before
    /// `before_position` (`None` for the newest), each opened and marked.
    #[allow(clippy::too_many_arguments)]
    fn message_page(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        local_account_id: AccountId,
        state: &GovernanceState,
        history: ScopedChannelHistory,
        before_position: Option<(u64, RoomOperationId)>,
        limit: usize,
    ) -> Result<ScopedMessagePage, ScopedProjectionError> {
        // docs/design/threads.md: a thread's messages leave the main
        // timeline, so a page reads on until it is full or the channel ends,
        // at most [`MAIN_TIMELINE_SCAN_ROUNDS`] windows. The first window is
        // the page itself, so a channel without threads reads no row before
        // it; only a page that thread messages left short reads on, in
        // windows of at least [`MAIN_TIMELINE_WINDOW`]. A full page resumes
        // before its own oldest message.
        let mut window_rows = limit;
        let mut messages: Vec<ScopedMessageView> = Vec::new();
        let mut before_position = before_position;
        let mut next_position = None;
        for _ in 0..MAIN_TIMELINE_SCAN_ROUNDS {
            let (window, next) =
                self.timeline_scan(room_id, channel_id, history, before_position, window_rows)?;
            let page = self.open_page_messages(
                device,
                room_id,
                channel_id,
                local_account_id,
                state,
                &window,
            )?;
            let mut shown = page.into_iter().filter(main_timeline_shows);
            for view in shown.by_ref() {
                messages.push(view);
                if messages.len() == limit {
                    break;
                }
            }
            if messages.len() == limit {
                // A full page resumes before its own oldest message only when
                // something older is left: another shown message of this
                // window, or older rows past it. `next_cursor` stays `None`
                // at the channel's end.
                let more = shown.next().is_some() || next.is_some();
                next_position = more
                    .then(|| messages.last())
                    .flatten()
                    .map(|view| (view.created_at_ms, view.create_operation_id));
                break;
            }
            next_position = next;
            if next.is_none() {
                break;
            }
            before_position = next;
            window_rows = limit.max(MAIN_TIMELINE_WINDOW);
        }
        let next_cursor = next_position.map(|(created_at_ms, operation_id)| ScopedMessageCursor {
            created_at_ms,
            operation_id,
        });

        Ok(ScopedMessagePage {
            room_id,
            channel_id,
            messages,
            next_cursor,
            after_cursor: None,
        })
    }

    /// Opens `window`'s creates (oldest first) as a newest-first page: each resolved and marked,
    /// and only those the reader may see. One list of exact positions, never a second timeline
    /// read, so a message admitted meanwhile can neither shift nor drop one.
    pub(super) fn open_page_messages(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        local_account_id: AccountId,
        state: &GovernanceState,
        window: &[(u64, RoomOperationId)],
    ) -> Result<Vec<ScopedMessageView>, ScopedProjectionError> {
        let mut resolved = Vec::with_capacity(window.len());
        for (_, operation_id) in window {
            if let Some(message) = self.resolve_message(room_id, channel_id, *operation_id)? {
                resolved.push(message);
            }
        }
        let deliveries = ScopedDeliveryWatermarks::load(
            self.app.store(),
            local_account_id,
            resolved.iter().map(|message| &message.create),
        )?;
        let mut messages = Vec::with_capacity(resolved.len());
        for message in resolved.iter().rev() {
            let delivery = deliveries.delivery(&message.create);
            messages.push(
                self.open_scoped_message_view(device, room_id, channel_id, message, delivery)?,
            );
        }
        self.mark_message_views(device, room_id, channel_id, state, &mut messages)?;
        // Test round 1, T34: a message waiting for review shows only to its
        // author and to a reviewer.
        let reader = self.held_reader(state)?;
        messages.retain(|view| reader.shows(view));
        Ok(messages)
    }

    /// ADR 0055 plan slice S23c2b, owner decision 21: resolves exactly one
    /// message's current view by its own create operation id -- the same
    /// reads [`Self::messages`] itself builds from (channel access required,
    /// every writer lane included so its tombstone and current edit answer
    /// for real), but without paging through that
    /// method's own newest-first list to find one specific message. This is
    /// what lets the attachment fetch use case
    /// (`crate::scoped_attachment_fetch::fetch_scoped_attachment_ciphertext`,
    /// reached through `AccountAttachmentFetcher::fetch_scoped_attachment`)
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
        let (local_account_id, state, history) = self.message_reading(room_id, channel_id)?;
        let Some(message) = self.resolve_message(room_id, channel_id, create_operation_id)? else {
            return Ok(None);
        };
        if !history.shows(message.create.unsigned.id_body.created_at_ms) {
            return Ok(None);
        }
        let deliveries =
            ScopedDeliveryWatermarks::load(self.app.store(), local_account_id, [&message.create])?;
        let delivery = deliveries.delivery(&message.create);
        let mut view =
            [self.open_scoped_message_view(device, room_id, channel_id, &message, delivery)?];
        self.mark_message_views(device, room_id, channel_id, &state, &mut view)?;
        let [view] = view;
        // Test round 1, T34: as a page leaves it out.
        if !self.held_reader(&state)?.shows(&view) {
            return Ok(None);
        }
        Ok(Some(view))
    }

    /// #170: what a Space waker needs of one message to choose its typed
    /// targets, without the reader's block list or UI references. A message
    /// that cannot be opened still reports its author, so ALL-level
    /// registrations can be woken; mentions need the opened body.
    pub(crate) fn space_wake_message_facts(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
    ) -> Result<Option<SpaceWakeMessageFacts>, ScopedProjectionError> {
        let Some(message) = self.resolve_message(room_id, channel_id, create_operation_id)? else {
            return Ok(None);
        };
        let body = &message.create.unsigned.id_body;
        let mut facts = SpaceWakeMessageFacts {
            author: body.author_account_id,
            member_refs: Vec::new(),
            role_refs: Vec::new(),
            reply_author: None,
            deleted: message.deleted,
            held_for_review: false,
            newcomer: message.newcomer,
            poll_pending: false,
        };
        if facts.deleted {
            return Ok(Some(facts));
        }
        let Some(current) = &message.current else {
            return Ok(Some(facts));
        };
        let body =
            match self.open_message_body_in_state(device, room_id, channel_id, current, None)? {
                MessageBodyRead::Opened(body) => *body,
                MessageBodyRead::ContentPending
                | MessageBodyRead::KeyPending
                | MessageBodyRead::Malformed
                | MessageBodyRead::NeedsNewerVersion => return Ok(Some(facts)),
            };
        // External findings 5, B10: only the references a reader shows wake anyone -- each
        // usable in the text (`valid_text_refs`) -- the same ones AutoMod's mention limit counts.
        let usable = body.payload.text.as_ref().map_or_else(Vec::new, |text| {
            hub_core::channel_message_payload::valid_text_refs(text.as_str(), &body.payload.ext)
        });
        for reference in usable {
            match reference.target {
                hub_core::channel_message_payload::TextRefTarget::Member(account_id) => {
                    facts.member_refs.push(account_id);
                }
                hub_core::channel_message_payload::TextRefTarget::Role(role_id) => {
                    facts.role_refs.push(role_id);
                }
                hub_core::channel_message_payload::TextRefTarget::Channel(_) => {}
            }
        }
        facts.reply_author = body.reply_to.and_then(|reply| {
            self.resolve_message(room_id, channel_id, reply.target_operation_id)
                .ok()
                .flatten()
                .map(|target| target.create.unsigned.id_body.author_account_id)
        });
        let text = body.payload.text.map(|text| text.into_inner());
        let shown = self.filter_message_content(
            room_id,
            channel_id,
            current,
            ScopedMessageContent::Available {
                text,
                attachments: Vec::new(),
                gif: None,
                gif_invalid: false,
                sticker: None,
            },
            &body.payload.ext,
        )?;
        facts.held_for_review = shown.review.is_some();
        // External findings 5, B9: a poll's question and options hold its message as its text
        // does, so a held poll wakes nobody.
        if !facts.held_for_review && body.payload.ext.poll.is_some() {
            let state = governance::state(&self.app, room_id)?;
            let topic = index::channel_topic(room_id, channel_id)?;
            // The stored definition itself, hidden or not: what a reader's card would show.
            match super::poll_states::definition_store(
                self.app.store(),
                topic,
                create_operation_id,
            )? {
                Some(definition) => {
                    let mut poll = super::ScopedPollView::unresolved();
                    poll.question = definition.payload.question.as_str().to_owned();
                    poll.options = definition
                        .payload
                        .options
                        .as_slice()
                        .iter()
                        .map(|option| super::ScopedPollOption {
                            text: option.as_str().to_owned(),
                            count: 0,
                            chosen: false,
                        })
                        .collect();
                    facts.held_for_review = self
                        .filter_poll(&state, room_id, channel_id, create_operation_id, &mut poll)?
                        .is_some();
                }
                None => {
                    facts.poll_pending = true;
                    super::poll_sync::want(&self.app, room_id, channel_id, &[create_operation_id]);
                }
            }
        }
        Ok(Some(facts))
    }

    /// Inactive held-Arc data-read foundation, NOT an attachment authority or
    /// custody proof. Caller must separately expand/corroborate all captured
    /// authority rows and use bounded prepared grants before enabling Mirror.
    /// No rebuilding, decrypt-worker entry, UI decoration or owner reacquisition.
    // Inactive held-actor mirror read foundation, kept only for its proof tests.
    #[cfg(test)]
    pub(super) fn mirror_message_view_held(
        &self,
        device: &DeviceKeyBundle,
        held: &governance::RoomLock<'_>,
        actor: &governance::MirrorActorRead,
    ) -> Result<Option<ScopedMessageView>, ScopedProjectionError> {
        let source = actor.source();
        let target = source.target();
        let Some(current) = governance::mirror_actor_read_held(&self.app, held, source.clone())?
        else {
            return Ok(None);
        };
        if !Arc::ptr_eq(current.state(), actor.state())
            || !index::index_ready(self.app.store(), target.room_id)
        {
            return Ok(None);
        }
        let local = self.local_account_id()?;
        if local != target.local_account_id {
            return Ok(None);
        }
        let state = actor.state();
        if state.channel_lane_basis(target.channel_id, local).is_none() {
            return Ok(None);
        }
        super::channel_settings::require_live_channel(state, target.channel_id)?;
        let Some(history) = state.channel_history(local, target.channel_id) else {
            return Ok(None);
        };
        let Some(message) = self.resolve_message_in_state(
            target.room_id,
            target.channel_id,
            target.create_operation_id,
            Some(Arc::clone(state)),
        )?
        else {
            return Ok(None);
        };
        if !history.shows(message.create.unsigned.id_body.created_at_ms) {
            return Ok(None);
        }
        let view = self.open_scoped_message_view_in_state(
            device,
            target.room_id,
            target.channel_id,
            &message,
            None,
            Some(state),
        )?;
        if !self.held_reader(state)?.shows(&view) {
            return Ok(None);
        }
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

    /// `channel_id`'s exact `(created_at_ms, operation_id)` position (G9)
    /// for the admitted `MESSAGE` operation whose id is `operation_id`, or
    /// `None` when this device does not store it there with effect or
    /// `EpochUnknown` at all (ADR 0055 plan slice S46e: from the content
    /// index, design section 7) -- the local store genuinely
    /// does not have it, as opposed to having it but not yet being able to
    /// decrypt it. Never resolves content or key material (see the
    /// module's own "Pending content, not errors" section): marking a
    /// message read never needs to resolve its text.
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
        let state = governance::state(&self.app, room_id)?;
        let Some(history) = state.channel_history(local_account_id, channel_id) else {
            return Ok(None);
        };
        index::ensure_index_ready(&self.app, room_id)?;
        let Some(message) = self.resolve_message(room_id, channel_id, operation_id)? else {
            return Ok(None);
        };
        let created_at_ms = message.create.unsigned.id_body.created_at_ms;
        if !history.shows(created_at_ms) {
            return Ok(None);
        }
        Ok(Some(ScopedMessageCursor::new(created_at_ms, operation_id)))
    }

    /// Builds one message's view from its [`index::ResolvedMessage`]
    /// (ADR 0055 plan slice S46e, design section 7): a deleted message's
    /// `content` is [`ScopedMessageContent::Deleted`] and `edited` is
    /// `false` unconditionally, whatever its own current revision otherwise
    /// resolves to (see [`ScopedMessageView::edited`]'s own doc for why --
    /// a delete admitted before or after an edit reads identically either
    /// way); one whose current revision does not show yet (held, or on an
    /// epoch not announced) is [`ScopedMessageContent::ContentPending`];
    /// otherwise the current revision's own object -- the create's, or an
    /// edit's -- resolves the content, and `edited` is whether that
    /// revision is the create itself. `delivery` is the message's ticks,
    /// which the caller reads for its whole page
    /// (`super::delivery::ScopedDeliveryWatermarks`). Every view -- a page's,
    /// a search result's, a pinned item's -- says whether the local account
    /// blocked its author (plan slice S40), from the cached set.
    pub(super) fn open_scoped_message_view(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message: &index::ResolvedMessage,
        delivery: Option<ScopedMessageDelivery>,
    ) -> Result<ScopedMessageView, ScopedProjectionError> {
        self.open_scoped_message_view_in_state(device, room_id, channel_id, message, delivery, None)
    }

    fn open_scoped_message_view_in_state(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message: &index::ResolvedMessage,
        delivery: Option<ScopedMessageDelivery>,
        state: Option<&Arc<GovernanceState>>,
    ) -> Result<ScopedMessageView, ScopedProjectionError> {
        let body = &message.create.unsigned.id_body;
        let create_operation_id = message.create.unsigned.operation_id;
        let publication = decode_scoped_channel_publication(&message.create)?;
        let message_id_body = publication
            .commitment
            .identity
            .message
            .ok_or(ScopedProjectionError::MissingMessageIdentity)?;
        let message_id =
            derive_room_scoped_message_id(&message_id_body).map_err(ScopedRoomError::from)?;
        let blocked_author = blocks::is_blocked(&self.app, body.author_account_id);

        if message.deleted {
            // docs/design/threads.md: a deleted message stays where its
            // create put it, so its thread is read off the create's payload.
            let thread_id = self
                .open_scoped_message_content_in_state(
                    device,
                    room_id,
                    channel_id,
                    &message.create,
                    &message.create,
                    state,
                )
                .ok()
                .and_then(|(_, _, ext)| thread_of_ext(&ext, create_operation_id));
            return Ok(ScopedMessageView {
                message_id,
                create_operation_id,
                author_account_id: body.author_account_id,
                author_device_id: body.author_device_id,
                created_at_ms: body.created_at_ms,
                received_at_ms: message.received_at_ms,
                arrived_after_removal: message.arrived_after_removal,
                content: ScopedMessageContent::Deleted,
                edited: false,
                delivery,
                reactions: Vec::new(),
                poll: None,
                pinned: false,
                blocked_author,
                reply_to: None,
                review: None,
                newcomer: message.newcomer,
                role_mention: false,
                references: Vec::new(),
                thread_id,
                thread: None,
                bot_command: None,
                bot_rich: None,
                forwarded: false,
                link_preview: None,
                video_posters: Vec::new(),
            });
        }
        let Some(current) = &message.current else {
            return Ok(ScopedMessageView {
                message_id,
                create_operation_id,
                author_account_id: body.author_account_id,
                author_device_id: body.author_device_id,
                created_at_ms: body.created_at_ms,
                received_at_ms: message.received_at_ms,
                arrived_after_removal: message.arrived_after_removal,
                content: ScopedMessageContent::ContentPending,
                edited: false,
                delivery,
                reactions: Vec::new(),
                poll: None,
                pinned: false,
                blocked_author,
                reply_to: None,
                review: None,
                newcomer: message.newcomer,
                role_mention: false,
                references: Vec::new(),
                thread_id: None,
                thread: None,
                bot_command: None,
                bot_rich: None,
                forwarded: false,
                link_preview: None,
                video_posters: Vec::new(),
            });
        };
        let edited = current.unsigned.operation_id != create_operation_id;
        let (content, reply_target, ext) = self.open_scoped_message_content_in_state(
            device,
            room_id,
            channel_id,
            &message.create,
            current,
            state,
        )?;
        // Test round 1, T34: the Space's word filter masks the text, and may
        // hold this revision for review; #220: its references resolve for
        // this reader.
        let shown = match state {
            Some(state) => self.filter_message_content_in_state(
                room_id,
                channel_id,
                current,
                content,
                &ext,
                Some(state),
            )?,
            None => self.filter_message_content(room_id, channel_id, current, content, &ext)?,
        };
        let content = shown.content;
        let review = shown.review;
        let poll = ext.poll.is_some().then(super::ScopedPollView::unresolved);
        // A held or masked text shows no card: the preview is checked against what shows.
        let link_preview = match (&content, review.is_none()) {
            (
                ScopedMessageContent::Available {
                    text: Some(text),
                    attachments,
                    ..
                },
                true,
            ) => {
                let files: Vec<_> = attachments
                    .iter()
                    .map(|attachment| {
                        crate::link_preview::space_preview_attachment(
                            &attachment.media_type,
                            &attachment.file_name,
                            attachment.plaintext_bytes,
                        )
                    })
                    .collect();
                crate::readable_link_preview(ext.link_preview.as_ref(), text, &files).map(Box::new)
            }
            _ => None,
        };
        let video_posters = match (&content, review.is_none()) {
            (ScopedMessageContent::Available { attachments, .. }, true) => {
                let files: Vec<_> = attachments
                    .iter()
                    .map(|attachment| {
                        crate::link_preview::space_preview_attachment(
                            &attachment.media_type,
                            &attachment.file_name,
                            attachment.plaintext_bytes,
                        )
                    })
                    .collect();
                hub_core::video_poster::readable_video_posters(ext.video_posters.as_ref(), &files)
            }
            _ => Vec::new(),
        };

        Ok(ScopedMessageView {
            message_id,
            create_operation_id,
            author_account_id: body.author_account_id,
            author_device_id: body.author_device_id,
            created_at_ms: body.created_at_ms,
            received_at_ms: message.received_at_ms,
            arrived_after_removal: message.arrived_after_removal,
            content,
            edited,
            delivery,
            reactions: Vec::new(),
            poll,
            pinned: false,
            blocked_author,
            // Test round 1, T20: `mark_message_views` resolves the target
            // (`super::replies`); until then it reads as missing.
            reply_to: reply_target.map(|target_operation_id| ScopedMessageReply {
                target_operation_id,
                state: ScopedReplyState::Missing,
                expression: None,
                command: None,
            }),
            review,
            newcomer: message.newcomer,
            role_mention: false,
            references: shown.references,
            thread_id: thread_of_ext(&ext, create_operation_id),
            thread: None,
            bot_command: ext
                .bot_command
                .clone()
                .filter(|invocation| invocation.validate_shape().is_ok())
                .map(Box::new),
            bot_rich: (ext.embeds.is_some() || ext.components.is_some()).then(|| {
                Box::new(super::ScopedBotRich {
                    embeds: ext.embeds.clone(),
                    components: ext.components.clone(),
                })
            }),
            forwarded: ext.forwarded.is_some(),
            link_preview,
            video_posters,
        })
    }

    /// Resolves one message's content, treating every kind of missing
    /// evidence (channel object, admitted epoch, or this device's own
    /// epoch key) as [`ScopedMessageContent::KeyPending`]/
    /// [`ScopedMessageContent::ContentPending`], and a decrypted body that
    /// does not decode as [`ScopedMessageContent::Malformed`] (see
    /// [`Self::open_message_body`]), rather than a hard error. With the
    /// content, the create operation id the body answers when it is a reply
    /// (test round 1, T20), which only an opened body can name.
    ///
    /// ADR 0055 plan slice S21: `current` is the message's current revision
    /// -- its create, or its winning edit -- and `create` its create; the
    /// body shown is [`Self::open_shown_message_body_in_state`]'s, the
    /// current revision's text over the create's attachments and reply.
    /// Each attachment reference resolves against `channel_id` (ADR 0055
    /// plan slice S23b2, [`Self::resolve_scoped_message_attachment`]); the
    /// only `Err` that resolution can add is a genuine store fault resolving
    /// an attachment's local custody (never "evidence not yet available",
    /// which resolves to [`ScopedAttachmentState::Pending`]/
    /// [`ScopedAttachmentState::NotDownloaded`] instead).
    fn open_scoped_message_content_in_state(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create: &SignedRoomScopedOperation,
        current: &SignedRoomScopedOperation,
        state: Option<&Arc<GovernanceState>>,
    ) -> Result<
        (
            ScopedMessageContent,
            Option<RoomOperationId>,
            ChannelMessagePayloadExt,
        ),
        ScopedProjectionError,
    > {
        let unopened = |content| Ok((content, None, ChannelMessagePayloadExt::default()));
        let body = match self
            .open_shown_message_body_in_state(device, room_id, channel_id, create, current, state)?
        {
            MessageBodyRead::Opened(body) => *body,
            MessageBodyRead::ContentPending => {
                return unopened(ScopedMessageContent::ContentPending);
            }
            MessageBodyRead::KeyPending => return unopened(ScopedMessageContent::KeyPending),
            MessageBodyRead::Malformed => return unopened(ScopedMessageContent::Malformed),
            MessageBodyRead::NeedsNewerVersion => {
                return unopened(ScopedMessageContent::NeedsNewerVersion);
            }
        };
        let reply_target = body.reply_to.map(|reply| reply.target_operation_id);
        let payload: ChannelMessagePayload = body.payload;
        let empty_attachments = payload.attachments.is_empty();
        let attachment_count = payload.attachments.len();
        // A marker never makes a message malformed: an invalid GIF or sticker
        // is dropped here and the rest of the message renders normally. GIF
        // and sticker markers together, or a GIF with attachments, are never
        // authored and are ignored when a hostile sender writes them.
        let gif_marker = payload
            .ext
            .gif
            .clone()
            .filter(|_| payload.ext.sticker.is_none() && empty_attachments);
        let gif_valid = gif_marker
            .as_ref()
            .is_some_and(|marker| marker.gif.validate().is_ok());
        let gif_invalid = gif_marker.is_some() && !gif_valid;
        let gif = if gif_valid {
            gif_marker.map(Box::new)
        } else {
            None
        };
        // Review M1: a marker counts only on one WebP within the sticker
        // bound (the plaintext count includes the identity prefix); the
        // bytes themselves are checked against the id where they are read.
        let sticker = payload
            .ext
            .sticker
            .clone()
            .filter(|marker| {
                marker.validate().is_ok()
                    && attachment_count == 1
                    && payload.attachments.as_slice().first().is_some_and(|file| {
                        file.media_type.as_str() == "image/webp"
                            && file.plaintext_bytes
                                <= hub_core::sticker::STICKER_MAX_BYTES
                                    + hub_core::limits::CHANNEL_OBJECT_IDENTITY_BYTES as u64
                    })
            })
            .map(Box::new);
        let text = payload.text.map(|text| text.into_inner());
        let ext = payload.ext;
        let mut attachments = Vec::with_capacity(attachment_count);
        for reference in payload.attachments.into_inner() {
            attachments
                .push(self.resolve_scoped_message_attachment(room_id, channel_id, reference)?);
        }
        let content = ScopedMessageContent::Available {
            text,
            attachments,
            gif,
            gif_invalid,
            sticker,
        };
        Ok((content, reply_target, ext))
    }

    /// The body a message shows: its current revision `current`'s text over
    /// its create `create`'s attachments and reply. An edit changes the text
    /// only, as a DM edit does: whatever an edit's own body carries besides
    /// its text -- nothing, in an edit authored before edits carried the
    /// create's parts on -- the message keeps the files and the reply its
    /// create gave it. While the create does not open on this device (its
    /// object not here yet, its epoch's key not held) the edit's own parts
    /// stand in, which an edit authored now carries over from the create.
    /// The state is the current revision's: what does not open there is
    /// what the message reads as.
    pub(super) fn open_shown_message_body(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create: &SignedRoomScopedOperation,
        current: &SignedRoomScopedOperation,
    ) -> Result<MessageBodyRead, ScopedRoomError> {
        self.open_shown_message_body_in_state(device, room_id, channel_id, create, current, None)
    }

    fn open_shown_message_body_in_state(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create: &SignedRoomScopedOperation,
        current: &SignedRoomScopedOperation,
        state: Option<&Arc<GovernanceState>>,
    ) -> Result<MessageBodyRead, ScopedRoomError> {
        let read = self.open_message_body_in_state(device, room_id, channel_id, current, state)?;
        let MessageBodyRead::Opened(body) = read else {
            return Ok(read);
        };
        if current.unsigned.operation_id == create.unsigned.operation_id {
            return Ok(MessageBodyRead::Opened(body));
        }
        Ok(MessageBodyRead::Opened(
            match self.open_message_body_in_state(device, room_id, channel_id, create, state)? {
                MessageBodyRead::Opened(original) => Box::new(shown_revision(*original, *body)),
                MessageBodyRead::ContentPending
                | MessageBodyRead::KeyPending
                | MessageBodyRead::Malformed
                | MessageBodyRead::NeedsNewerVersion => body,
            },
        ))
    }

    /// Opens one message revision's object and decodes its framed body (ADR
    /// 0055 plan slice S23, owner decision 21; with its reply reference, test
    /// round 1, T20): [`MessageBodyRead::ContentPending`] while the object
    /// has not arrived, [`MessageBodyRead::KeyPending`] while this device
    /// cannot resolve the epoch key the publication binds, and
    /// [`MessageBodyRead::Malformed`] for a body that decrypts but does not
    /// decode. Only a genuine decryption failure (a tampered ciphertext, a
    /// wrong content key) on evidence that *is* present is an `Err`.
    ///
    /// This is the one place that draws the line
    /// [`ScopedMessageContent::Malformed`]'s own doc comment describes: a
    /// body that fails to decode -- wrong framing, trailing bytes, a
    /// non-canonical encoding, an attachment or reply reference that fails
    /// its own shape check -- is a content state, never an error; a channel
    /// member is authorized to publish a `MESSAGE_CREATED` object at all,
    /// and admission never decrypts one to check what is inside, so one bad
    /// message's bytes must never make every other message in the same page
    /// unreadable.
    ///
    /// ADR 0055 owner decision 20: a message's content key is derived from
    /// its channel's epoch key plus its own identity
    /// ([`hub_crypto::open_channel_object_with_epoch`]), never sealed per
    /// message. The key is the one of the epoch the publication binds (ADR
    /// 0055 plan slice S32), the channel's current epoch or one a rotation
    /// has since replaced, so a message written before a rotation stays
    /// readable to every device that holds its epoch, and one written after
    /// it stays `KeyPending` on a device that lost access. A create and an
    /// edit decrypt identically (an edit's object is a
    /// `ChannelObjectKind::MESSAGE_REVISION` exactly like a create's own,
    /// with an independent content key from its own fresh object nonce --
    /// see [`hub_crypto::derive_channel_message_key`]).
    pub(super) fn open_message_body(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation: &SignedRoomScopedOperation,
    ) -> Result<MessageBodyRead, ScopedRoomError> {
        self.open_message_body_in_state(device, room_id, channel_id, operation, None)
    }

    fn open_message_body_in_state(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation: &SignedRoomScopedOperation,
        state: Option<&Arc<GovernanceState>>,
    ) -> Result<MessageBodyRead, ScopedRoomError> {
        let publication = decode_scoped_channel_publication(operation)?;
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
            return Ok(MessageBodyRead::ContentPending);
        }

        let store = self.app.store();
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)?;
        let Some(object) = store.room_scoped_object(object_id)? else {
            // Space flood #1: an object reclaimed because it was no message
            // is malformed for good, not pending.
            let invalid = store
                .room_scoped_index_get(
                    hub_store::RoomScopedIndexTable::ObjectReclaims,
                    &hub_store::object_reclaims_key(object_id),
                )?
                .is_some_and(|reason| super::index::flood::reclaim_malformed(&reason));
            return Ok(if invalid {
                MessageBodyRead::Malformed
            } else {
                MessageBodyRead::ContentPending
            });
        };

        // The epoch this object binds, whatever the channel's current one is
        // now (ADR 0055 plan slice S32).
        let key = match state {
            Some(state) => self.resolve_channel_epoch_key_in_state(
                channel_id,
                device,
                publication.epoch_id,
                state,
            )?,
            None => {
                self.resolve_channel_epoch_key(room_id, channel_id, device, publication.epoch_id)?
            }
        };
        let Some(epoch_key) = key else {
            return Ok(MessageBodyRead::KeyPending);
        };

        let plaintext = hub_crypto::open_channel_object_with_epoch(
            &epoch_key,
            &publication.commitment,
            &object.ciphertext,
        )?;
        Ok(match ChannelMessageBody::decode(&plaintext) {
            Ok(body) => MessageBodyRead::Opened(Box::new(body)),
            // "Unknown is never malformed" (codec.rs): a newer build's message waits for an
            // update instead of reading as broken.
            Err(hub_core::codec::CanonicalWireError::Unknown(_)) => {
                MessageBodyRead::NeedsNewerVersion
            }
            Err(_) => MessageBodyRead::Malformed,
        })
    }

    /// Resolves one attachment reference's [`ScopedAttachmentState`] (ADR
    /// 0055 plan slice S23b2) against the content index (ADR 0055 plan
    /// slice S46e, [`index::indexed_attachment`]): one point read of its
    /// content row, rather than a content fold.
    ///
    /// [`index::indexed_attachment`] answers `Some` only for an operation
    /// this device stores as an `ATTACHMENT` origin with effect; it does not
    /// itself distinguish "stored as something else" from "not stored at
    /// all" (both read `None` there), so both read [`ScopedAttachmentState::Pending`]
    /// here -- a narrower answer than the content fold this replaces once
    /// gave for "admitted as something else", which is [`ScopedAttachmentState::Invalid`]
    /// forever; the practical difference is only how a reference to a
    /// forged origin id displays, never whether it can resolve to
    /// `Available` or `NotDownloaded`.
    ///
    /// An origin stored in *another* channel also reads
    /// [`ScopedAttachmentState::Pending`], its author left out too (review
    /// round 1, fix round 2): nothing outside `channel_id`'s own channel can
    /// ever resolve to `Available` or `NotDownloaded`, but a reference to one
    /// must never read differently from one this device has simply not
    /// indexed yet -- either telling the two apart would tell a reader
    /// something about a channel it cannot read, whether an origin exists
    /// there at all or who posted it.
    fn resolve_scoped_message_attachment(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        reference: ChannelMessageAttachmentReference,
    ) -> Result<ScopedMessageAttachmentReference, ScopedProjectionError> {
        let origin = index::indexed_attachment(self.app.store(), reference.origin_operation_id)?;
        // Review round 1, fix round 2: a reference to an origin in another channel must resolve
        // exactly like one this device has not indexed at all -- `Pending`, never `Invalid` --
        // and without its author either. Either one, told apart from the other, would tell a
        // reader something about a channel it cannot read: that an origin exists there at all,
        // or who posted it. This restores what this slice's own earlier "Invalid vs Pending"
        // simplification had dropped.
        let (attachment_state, origin_account_id) = match origin {
            Some(origin) if origin.channel_id == channel_id => {
                let state =
                    if self.scoped_attachment_blob_is_local(reference.ciphertext_blob_hash)? {
                        // R6-I-06: a release of its copy refreshes this card.
                        crate::content_resource_policy::note_copy_shown(
                            &self.app,
                            reference.ciphertext_blob_hash,
                            room_id,
                            channel_id,
                        );
                        ScopedAttachmentState::Available
                    } else if let Some(wait) = self
                        .app
                        .scoped_room_runtime
                        .attachment_retries()
                        .wait_status(reference.origin_operation_id)
                    {
                        ScopedAttachmentState::Waiting(wait)
                    } else {
                        ScopedAttachmentState::NotDownloaded
                    };
                (state, Some(origin.account_id))
            }
            Some(_) | None => (ScopedAttachmentState::Pending, None),
        };
        Ok(ScopedMessageAttachmentReference {
            origin_operation_id: reference.origin_operation_id,
            content_id: reference.content_id,
            ciphertext_blob_hash: reference.ciphertext_blob_hash,
            ciphertext_bytes: reference.ciphertext_bytes,
            plaintext_bytes: reference.plaintext_bytes,
            file_name: reference.file_name.into_inner(),
            media_type: reference.media_type.into_inner(),
            origin_account_id,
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
    /// row *is* the fact this asks about. A copy the contribution settings
    /// released (test round 1, T38) is no longer local, although its blob
    /// waits on disk for collection: fetching it again re-owns it from there.
    fn scoped_attachment_blob_is_local(
        &self,
        ciphertext_blob_hash: CiphertextBlobHash,
    ) -> Result<bool, ScopedRoomError> {
        let key = hub_store::PhysicalBlobKey::from_bytes(*ciphertext_blob_hash.as_bytes());
        Ok(self.app.store().physical_blobs().is_held(key)?)
    }

    /// ADR 0055 plan slice S23c1, owner decision 21: whether at least one
    /// message in `channel_id` that shows, undeleted, references
    /// `origin_operation_id` from inside its current revision's encrypted
    /// payload -- the exact fact a permit grant's "the attachment is still
    /// live" condition needs
    /// (`super::attachment_permit::ScopedRoomUseCases::resolve_scoped_attachment_permit`,
    /// this method's only caller). A tombstoned message's reference no
    /// longer counts, matching this ADR's own text: "A tombstone disables
    /// the message's references" -- exactly what a user means by deleting a
    /// message with a file in it. Neither does a message the content index
    /// holds back or stores without effect (ADR 0055 plan slice S31b): what
    /// no member is shown is nothing to serve.
    ///
    /// **Cost.** ADR 0055 plan slice S46f: one prefix of this device's
    /// attachment references (`room_scoped_attachment_refs`, which its
    /// decrypt worker derives from each message's current revision, see
    /// `super::derived`) and one content index read per message it names --
    /// never a pass over the channel's messages.
    ///
    /// **Key material.** `local_device` -- `Some` whenever the caller has one
    /// to give (`super::sync`'s own sync loop always does, ADR 0055 plan
    /// slice S23c2a) -- first runs one chunk of this device's decrypt worker
    /// ([`Self::run_decrypt_chunk`]); the session runtime's worker task
    /// derives the rest in the background. `None` -- `crate::content_serve`'s
    /// own serve-time
    /// revalidation, which has no device key to give -- reads the
    /// references as the worker last left them, which stays exactly correct
    /// there: revalidation only ever runs against a permit this same process
    /// granted moments earlier, through the `Some` branch, and a reference
    /// leaves in the same transaction as the tombstone or flip that ends it.
    /// The direction this can still be wrong in is "refuses a still-live
    /// attachment" (a reference not derived yet), never "serves a deleted
    /// one".
    #[cfg(test)]
    pub(super) fn channel_has_live_attachment_reference(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
        local_device: Option<&DeviceKeyBundle>,
    ) -> Result<bool, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        self.channel_has_attachment_reference_in_history(
            &state,
            room_id,
            channel_id,
            origin_operation_id,
            None,
            local_device,
        )
    }

    /// The network grant/GET/ongoing-transfer predicate. Only a currently live
    /// referencing message shown by this requester's channel history counts.
    /// One attachment-reference prefix and one content point read per candidate
    /// suffice; the origin's timestamp does not determine re-share visibility.
    ///
    /// **Key material.** `Some` runs a decrypt-worker chunk before reading the
    /// references. GET and transfer revalidation pass `None`: tombstones and
    /// revision changes remove derived references transactionally, and current
    /// requester history is read afresh even when the decrypt worker is idle.
    ///
    /// `state` is the caller's governance snapshot of `room_id` (P6-S1: one
    /// snapshot per permit resolve, not one per step).
    pub(super) fn channel_has_attachment_reference_visible_to(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
        requester_account_id: AccountId,
        local_device: Option<&DeviceKeyBundle>,
    ) -> Result<bool, ScopedRoomError> {
        let Some(history) = state.channel_history(requester_account_id, channel_id) else {
            return Ok(false);
        };
        self.channel_has_attachment_reference_in_history(
            state,
            room_id,
            channel_id,
            origin_operation_id,
            Some(history),
            local_device,
        )
    }

    fn channel_has_attachment_reference_in_history(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
        history: Option<ScopedChannelHistory>,
        local_device: Option<&DeviceKeyBundle>,
    ) -> Result<bool, ScopedRoomError> {
        // ADR 0055 plan slice S41c: nothing of a deleted channel is served.
        if state.is_archived() || state.is_channel_archived(channel_id) {
            return Ok(false);
        }
        if let Some(device) = local_device {
            self.run_decrypt_chunk(device, room_id)?;
        }
        let topic = index::channel_topic(room_id, channel_id)?;
        for create_operation_id in
            derived::referencing_creates(self.app.store(), topic, origin_operation_id)?
        {
            if index::shows_marks_in_history(
                &self.app,
                room_id,
                channel_id,
                create_operation_id,
                history,
            )? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// What the edit `edit` of the message whose create is `create` shows: the
/// edit's text and extension region, and the create's attachments and reply
/// -- an edit changes the text only (see
/// [`ScopedRoomUseCases::open_shown_message_body`]), and carries on the
/// region the message showed when it was written (`super::edited_body`).
pub(super) fn shown_revision(
    create: ChannelMessageBody,
    edit: ChannelMessageBody,
) -> ChannelMessageBody {
    let mut ext = edit.payload.ext;
    // docs/design/threads.md: only the create says which thread a message
    // is in, and which command it runs.
    ext.thread = create.payload.ext.thread;
    ext.bot_command = create.payload.ext.bot_command;
    // Only the create says whether the message was forwarded, and what its link preview is.
    ext.forwarded = create.payload.ext.forwarded;
    ext.link_preview = create.payload.ext.link_preview;
    ext.video_posters = create.payload.ext.video_posters;
    ChannelMessageBody {
        payload: ChannelMessagePayload {
            ext,
            version: edit.payload.version,
            text: edit.payload.text,
            attachments: create.payload.attachments,
        },
        reply_to: create.reply_to,
    }
}

/// Whether the main timeline lists `view` (docs/design/threads.md): a
/// channel message, or a standalone thread's first message, which the
/// channel shows as the one "started a thread" line. Every other thread
/// message shows only in its thread.
fn main_timeline_shows(view: &ScopedMessageView) -> bool {
    view.thread_id
        .is_none_or(|thread| thread == view.create_operation_id)
}

/// The thread a create whose payload extension is `ext` belongs to.
fn thread_of_ext(
    ext: &hub_core::channel_message_payload::ChannelMessagePayloadExt,
    create_operation_id: RoomOperationId,
) -> Option<RoomOperationId> {
    match ext.thread? {
        Some(anchor) if anchor.as_bytes() != &[0; 32] => Some(anchor),
        Some(_) => None,
        None => Some(create_operation_id),
    }
}

/// Every channel `room_id`'s governance names -- each with an effective
/// `CHANNEL_CREATED`, deleted ones included -- in id order (P2.1, ADR 0057
/// D10): read off the Space's state, never off the room's registry of known
/// scopes, which holds a writer lane per member and channel.
pub(super) fn known_channel_ids(
    app: &crate::HubApp,
    room_id: RoomId,
) -> Result<Vec<RoomChannelId>, ScopedRoomError> {
    Ok(governance::state(app, room_id)?
        .channels()
        .map(|(channel_id, _)| channel_id)
        .collect())
}

/// #52: the lowest account id a hex `query` of at least [`ACCOUNT_PREFIX_MIN`]
/// characters starts, `None` for any other query.
fn account_prefix_floor(query: &str) -> Option<AccountId> {
    if query.len() < ACCOUNT_PREFIX_MIN
        || query.len() > AccountId::BYTE_LEN * 2
        || !query.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let mut bytes = [0_u8; 32];
    for (index, digit) in query.bytes().enumerate() {
        let nibble = char::from(digit).to_digit(16)? as u8;
        bytes[index / 2] |= if index.is_multiple_of(2) {
            nibble << 4
        } else {
            nibble
        };
    }
    Some(AccountId::from_bytes(bytes))
}

/// An account id as the desktop shows it: lowercase hex.
fn hex_id(account_id: AccountId) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in account_id.as_bytes() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}
