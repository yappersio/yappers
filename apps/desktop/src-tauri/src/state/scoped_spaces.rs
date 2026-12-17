//! Scoped-room desktop commands' state methods (ADR 0055 plan slice S7b1a):
//! their own DTOs and error mapping, beside the legacy `Space` methods in
//! `rooms.rs` rather than replacing them. The scoped protocol has no
//! room-wide revision (see the plan doc's "no scoped analogue, by design"),
//! so these responses never carry one.

use std::sync::Arc;

use hub_app::{
    ScopedAttachmentState, ScopedCategorySummary, ScopedChannelSummary, ScopedEndpointHintError,
    ScopedInviteLink, ScopedInviteLinkError, ScopedInviteRedemptionError, ScopedInviteTicket,
    ScopedLeaveOutcome, ScopedMessageAfterCursor, ScopedMessageAttachmentReference,
    ScopedMessageContent, ScopedMessageCursor, ScopedMessageDelivery, ScopedMessagePageRequest,
    ScopedMessageReply, ScopedMessageReview, ScopedMessageView, ScopedProjectionError,
    ScopedReactionSummary, ScopedReadMarkerError, ScopedReplyState, ScopedRoomError,
    ScopedSpaceMember, ScopedSpaceSummary, ScopedSyncingSpace, ScopedTextReference,
    ScopedTextReferenceTarget, ScopedVoiceCallFull, UnlockedLocalDevice,
};
use hub_audio::SoundClipError;
use hub_core::ids::{AccountId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId};
use hub_core::room_scoped_control::{
    RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType, RoomIconId,
};
use hub_store::{ChatLockTarget, LocalIdentity, RoomScopedReadMarkerPosition};
use serde::{Deserialize, Serialize};

use crate::command_error::CommandError;
use crate::latency_trace::CommandTrace;
use crate::network::{
    DesktopScopedEndpointHintNetworkError, DesktopScopedInviteRedemptionNetworkError,
};

use super::scoped_channel_access::{
    ScopedChannelAccessChoice, ScopedChannelModeDto, parse_scoped_channel_access_choice,
    scoped_channel_mode_dto,
};
use super::scoped_roles::{
    ScopedOperationsResponse, scoped_operations_response, scoped_permission_names,
};
use super::scoped_space_settings::ScopedOperationResponse;
use super::{DesktopState, DesktopStateError, StartupAccount, encode_id, now_ms};

/// Stable error-code buckets for every scoped-room failure the desktop
/// surfaces (ADR 0055 plan slice S7b1a). `DesktopStateError::Scoped` wraps
/// this instead of adding one `DesktopStateError` variant per scoped failure
/// shape, so the exhaustive `code` match in `commands.rs` gains exactly one
/// new arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScopedErrorKind {
    InvalidInput,
    NotMember,
    NotGroup,
    AlreadyInCall,
    ClockUnavailable,
    NoChannelAccess,
    /// SPC-02: this member's device has not finished its first exchange in the Space since it
    /// started, so a channel it cannot read yet may still arrive.
    ChannelCatchingUp,
    /// The member may speak in the channel but not turn on a camera or share (no STREAM).
    NoStreamAccess,
    NotFound,
    Rejected,
    SpaceFull,
    SpaceLimitReached,
    JoinLinksFull,
    /// US-08: the Space's join-request list on the device the link reached is
    /// full; the request was not taken, and asking again later may succeed.
    JoinRequestsFull,
    /// The Space's admission refused a join link: it was revoked, expired,
    /// used up, its creator lost the right, or its policy no longer accepts
    /// requests. A joiner holding a cached resolution sees this too.
    JoinLinkUnavailable,
    ActionChanged,
    NetworkUnavailable,
    StorageUnavailable,
    /// This machine's audio devices could not be listed (plan slice V8).
    AudioUnavailable,
    /// A preview was asked of an attachment this device has not downloaded
    /// yet (plan slice T4): the viewer offers the download.
    AttachmentNotDownloaded,
    /// A preview was asked of an attachment longer than the preview cap (plan
    /// slice T4): the viewer offers a save instead.
    AttachmentPreviewTooLarge,
    /// A mini app bundle over the 10 MB the host reads: a pin naming one is refused, one
    /// already named never runs.
    WebxdcBundleTooLarge,
    WebxdcStorageFull,
    /// HUNT-apps-7/10/11: an app room pin that moves the state epoch back, or changes the
    /// room's mode without a new epoch.
    WebxdcPinRefused,
    AttachmentPreviewUnsupported,
    AttachmentContentUnavailable,
    AttachmentNoConnectedPeer,
    AttachmentPeersRefused,
    AttachmentTransfersFailed,
    /// The file changed between the upload's plaintext hash pass and its
    /// encrypt pass, so the upload was refused before it was sent.
    AttachmentSourceChanged,
    /// A risky file from a newcomer on probation is held back for now
    /// (`hub_app::ScopedRoomUseCases::newcomer_holds_files`).
    AttachmentNewcomerHeld,
    /// The person cancelled the download (`scoped_cancel_attachment_fetch`).
    /// The DM file download's own code, so one message covers both.
    AttachmentFetchCancelled,
    /// The peer a dial reached runs a build without the protocol (D7,
    /// `PeerLacksProtocol`): the other side needs to update.
    PeerNeedsUpdate,
    /// A reply named a message this device holds in another channel, or
    /// holds as no message at all (test round 1, T20).
    ReplyTargetOutsideChannel,
    /// A slash command names no current member as its bot, or is malformed.
    InvalidBotCommand,
    /// A press, choice or Yapp call names no bot message, component or app this device can
    /// send it for.
    InvalidBotInteraction,
    /// A Yapp's host call goes only to a deployer that is a bot.
    YappHostNotABot,
    /// Only an automated account sends embeds and components.
    NotABot,
    /// The picture cannot be a sticker (not PNG/JPEG/still WebP, or no
    /// bounded decode).
    StickerInvalid,
    /// The sticker's canonical bytes are over 512 KiB.
    StickerTooLarge,
    /// An animated PNG, or an animation the sticker bounds cannot hold.
    StickerAnimated,
    /// No peer that holds a public sticker pack can be reached now.
    StickerPackOwnerOffline,
    /// A public sticker pack needs a newer version of the app.
    StickerPackNewerVersion,
    /// A public sticker pack's manifest or stickers did not verify.
    StickerPackUnsafe,
    /// The person cancelled a public sticker pack copy.
    StickerPackCancelled,
    /// The Space's sticker pack already lists its 120 items.
    ExpressionsFull,
    /// The local account lacks `manage_expressions` in this Space.
    ExpressionsPermission,
    /// The Space has no expressions channel yet and this device may not
    /// create one.
    ExpressionsNotEnabled,
    /// A Space pack item could not be read or verified on this device.
    ExpressionsUnavailable,
    /// The Space's word filter blocks the text about to be sent (test round
    /// 1, T34): `scoped_check_outgoing_text` names the entries.
    WordFilterBlocked,
    /// Polls: the target has no definition this device holds.
    PollNotFound,
    /// Polls: the vote or end arrived after the effective end.
    PollClosed,
    /// Polls: the author already ended this poll.
    PollAlreadyEnded,
    /// Polls: only the poll message's author may end it.
    PollNotAuthor,
    /// Polls: the choice set does not fit the poll.
    PollInvalidChoices,
    /// Polls: the voters request names an option the poll does not have.
    PollOptionOutOfRange,
    /// Polls: a marked poll message is not editable.
    PollMessageNotEditable,
    PrunePinsExceeded,
    /// A role or member change would need more records than one batch
    /// commits (P-SPACE-AUTHZ decision D5); it becomes possible with a later
    /// update.
    ChangeTooLarge,
    /// A voice call refused this device as one participant too many
    /// (P-VOICE-FORWARDERS section 3.10): its 75 places are taken, its
    /// members' connections carry no more, or a member's build takes no
    /// forwarded audio.
    VoiceCallFull,
    VoiceCallFullCapacity,
    VoiceCallNeedsUpdate,
    /// The Space holds governance this build cannot apply, so it refuses key rotations and
    /// channel access grants until an update.
    KeysNeedUpdate,
    /// Review of land/c2 (M1): an override would let a role the onboarding offers do more
    /// than take part; the role leaves onboarding first.
    OnboardingSelfRoleTooWide,
    /// Never-brick SP-1: this device made as many channels as it may within the last hour;
    /// it creates more later.
    ChannelCreationRate,
    /// This device's clock is behind what it already signed in the Space by more than the
    /// allowed skew: a record dated now would be refused.
    ClockBehind,
    /// A shared invite or join link carries a critical extension field this
    /// build does not know: update to open it.
    LinkNeedsNewerApp,
    /// The message would break the rate limit, slow mode or the new-member
    /// wait (P-MODERATION-SCALE): `scoped_send_pacing` says until when.
    SendPaced,
    /// Moderation pack: the Space is in lockdown and admits nobody new.
    SpaceLockedDown,
    /// Moderation pack: the local account is in timeout in the Space.
    TimedOut,
    /// The message carries a link, attachments or too many mentions while
    /// its author is a newcomer on probation (6e E3).
    NewcomerProbation,
    /// Mirroring a Space needs its ownership, MANAGE_SPACE or MIRROR_SPACE,
    /// and the local member holds none of them.
    MirrorNotPermitted,
    /// Waking a Space's sleeping members needs the same standing as
    /// mirroring: its ownership, MANAGE_SPACE or MIRROR_SPACE.
    WakeNotPermitted,
    /// The Space waits on work of its own: a permission change still being
    /// applied, a record it waits for. The same action succeeds shortly; the
    /// Space send queue tries it again by itself.
    Busy,
    /// #49: the owner, Admins and moderators cannot be reported.
    ReportTargetStaff,
    /// ADR 0063: a member other than the owner tried to offer the Space.
    OwnershipOfferNotOwner,
    /// ADR 0063: the named offer is no longer open to the local account.
    OwnershipOfferClosed,
    /// ADR 0063: the owner tried to offer the Space to itself.
    OwnershipOfferSelf,
    /// Soundboard: the clip or its source is not audio the clip path reads.
    SoundClipInvalid,
    /// Soundboard: the clip, or the trim asked of its source, is outside its duration bounds.
    SoundClipTooLong,
    /// Soundboard: the source or the encoded clip is over its byte bound.
    SoundClipTooLarge,
    /// Soundboard: the Space's pack already holds its 48 sounds.
    SoundPackFull,
    /// Soundboard: the local account lacks `manage_sounds` in this Space.
    SoundPermissionDenied,
    /// Soundboard: the sound is not in the Space's pack.
    SoundNotFound,
    /// Soundboard: no call, nobody else in it, or the clip is not on this device.
    SoundboardUnavailable,
    /// "My sounds": the library holds its 128 sounds already.
    PersonalLibraryFull,
    /// "My sounds": the library holds this clip already.
    PersonalSoundDuplicate,
    /// "My sounds": no device that holds the clip answered in time.
    PersonalSoundUnreachable,
    Internal,
}

impl ScopedErrorKind {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::InvalidInput => "scoped_invalid_input",
            Self::NotMember => "scoped_not_member",
            Self::NotGroup => "scoped_not_a_group",
            Self::AlreadyInCall => "already_in_call",
            Self::ClockUnavailable => "clock_unavailable",
            Self::NoChannelAccess => "scoped_no_channel_access",
            Self::ChannelCatchingUp => "scoped_channel_catching_up",
            Self::NoStreamAccess => "scoped_no_stream_access",
            Self::NotFound => "scoped_not_found",
            Self::Rejected => "scoped_rejected",
            Self::SpaceFull => "scoped_space_full",
            Self::SpaceLimitReached => "scoped_space_limit_reached",
            Self::JoinLinksFull => "scoped_join_links_full",
            Self::JoinRequestsFull => "scoped_join_requests_full",
            Self::JoinLinkUnavailable => "join_link_unavailable",
            Self::ActionChanged => "scoped_action_changed",
            Self::NetworkUnavailable => "scoped_network_unavailable",
            Self::StorageUnavailable => "scoped_storage_unavailable",
            Self::AudioUnavailable => "scoped_audio_unavailable",
            Self::AttachmentNotDownloaded => "scoped_attachment_not_downloaded",
            Self::AttachmentPreviewTooLarge => "scoped_attachment_preview_too_large",
            Self::WebxdcBundleTooLarge => "webxdc_bundle_too_large",
            Self::WebxdcStorageFull => "webxdc_storage_full",
            Self::WebxdcPinRefused => "webxdc_pin_refused",
            Self::AttachmentPreviewUnsupported => "scoped_attachment_preview_unsupported",
            Self::AttachmentContentUnavailable => "scoped_attachment_content_unavailable",
            Self::AttachmentNoConnectedPeer => "scoped_attachment_no_connected_peer",
            Self::AttachmentPeersRefused => "scoped_attachment_peers_refused",
            Self::AttachmentNewcomerHeld => "scoped_attachment_newcomer_held",
            Self::AttachmentTransfersFailed => "scoped_attachment_transfers_failed",
            Self::AttachmentSourceChanged => "attachment_source_changed",
            Self::AttachmentFetchCancelled => "attachment_fetch_cancelled",
            Self::PeerNeedsUpdate => "peer_needs_update",
            Self::ReplyTargetOutsideChannel => "scoped_reply_target_outside_channel",
            Self::InvalidBotCommand => "scoped_invalid_bot_command",
            Self::InvalidBotInteraction => "scoped_invalid_bot_interaction",
            Self::YappHostNotABot => "scoped_yapp_host_not_a_bot",
            Self::NotABot => "scoped_not_a_bot",
            Self::StickerInvalid => "sticker_invalid",
            Self::StickerTooLarge => "sticker_too_large",
            Self::StickerAnimated => "sticker_animated",
            Self::StickerPackOwnerOffline => "sticker_pack_owner_offline",
            Self::StickerPackNewerVersion => "sticker_pack_newer_version",
            Self::StickerPackUnsafe => "sticker_pack_unsafe",
            Self::StickerPackCancelled => "sticker_pack_cancelled",
            Self::ExpressionsFull => "expressions_full",
            Self::ExpressionsPermission => "expressions_permission",
            Self::ExpressionsNotEnabled => "expressions_not_enabled",
            Self::ExpressionsUnavailable => "expressions_unavailable",
            Self::PrunePinsExceeded => "scoped_prune_pins_exceeded",
            Self::WordFilterBlocked => "scoped_word_filter_blocked",
            Self::PollNotFound => "poll_not_found",
            Self::PollClosed => "poll_closed",
            Self::PollAlreadyEnded => "poll_already_ended",
            Self::PollNotAuthor => "poll_not_author",
            Self::PollInvalidChoices => "poll_invalid_choices",
            Self::PollOptionOutOfRange => "poll_option_out_of_range",
            Self::PollMessageNotEditable => "poll_message_not_editable",
            Self::ChangeTooLarge => "scoped_change_too_large",
            Self::VoiceCallFull => "scoped_voice_call_full",
            Self::VoiceCallFullCapacity => "scoped_voice_call_full_capacity",
            Self::VoiceCallNeedsUpdate => "scoped_voice_call_needs_update",
            Self::KeysNeedUpdate => "scoped_keys_need_update",
            Self::OnboardingSelfRoleTooWide => "scoped_onboarding_self_role_too_wide",
            Self::ChannelCreationRate => "scoped_channel_creation_rate",
            Self::ClockBehind => "scoped_clock_behind",
            Self::LinkNeedsNewerApp => "scoped_link_needs_newer_app",
            Self::SendPaced => "scoped_send_paced",
            Self::SpaceLockedDown => "scoped_space_locked_down",
            Self::TimedOut => "scoped_timed_out",
            Self::NewcomerProbation => "scoped_newcomer_probation",
            Self::MirrorNotPermitted => "scoped_mirror_not_permitted",
            Self::WakeNotPermitted => "scoped_wake_not_permitted",
            Self::Busy => "scoped_busy",
            Self::ReportTargetStaff => "scoped_report_target_staff",
            Self::OwnershipOfferNotOwner => "scoped_ownership_offer_not_owner",
            Self::OwnershipOfferClosed => "scoped_ownership_offer_closed",
            Self::OwnershipOfferSelf => "scoped_ownership_offer_self",
            Self::SoundClipInvalid => "sound_clip_invalid",
            Self::SoundClipTooLong => "sound_clip_too_long",
            Self::SoundClipTooLarge => "sound_clip_too_large",
            Self::SoundPackFull => "sound_pack_full",
            Self::SoundPermissionDenied => "sound_permission_denied",
            Self::SoundNotFound => "sound_not_found",
            Self::SoundboardUnavailable => "soundboard_unavailable",
            Self::PersonalLibraryFull => "personal_library_full",
            Self::PersonalSoundDuplicate => "personal_sound_duplicate",
            Self::PersonalSoundUnreachable => "personal_sound_unreachable",
            Self::Internal => "scoped_internal",
        }
    }
}

// -- Response DTOs --
//
// Flat and explicit (no legacy fields, no room revision). Nested DTOs and
// their conversion functions stay private to `state` -- the message DTO,
// the id parsers and the error mapping are shared with the other scoped
// state files -- and only the top-level response types a
// `#[tauri::command]` wrapper names need to be `pub`.

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpaceListResponse {
    spaces: Vec<ScopedSpaceSummaryDto>,
    /// ADR 0055 plan slice S37f: every Space the account's directory lists
    /// that this device is still fetching.
    syncing: Vec<ScopedSyncingSpaceDto>,
    /// Live Spaces past the account's 1,024-entry directory bound that the
    /// list cannot show. Local admission refuses at the bound; this only
    /// appears when another device of the account pushed past it.
    directory_overflow: usize,
}

/// 0.0.1 test #185: what leaving a Space this device is still fetching did
/// (`hub_app::ScopedLeaveOutcome`): `"left"`, or `"pending"` -- the leave is
/// signed and sent as soon as a member or another device of the account is
/// reached, and the Space shows nowhere meanwhile.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSyncingSpaceLeaveResponse {
    outcome: &'static str,
}

/// One Space this device is still fetching from the account's other
/// devices or a member (ADR 0055 plan slice S37f, 0.0.1 test #75): its id,
/// the name the account's backup gave it (`None` without one), when the
/// account's directory recorded the membership, how it is getting on
/// (`super::syncing_spaces::syncing_state`), when this device last tried to
/// reach a member there, and how many members the directory names to fetch
/// it from.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedSyncingSpaceDto {
    space_id: String,
    name: Option<String>,
    since_ms: u64,
    state: super::syncing_spaces::SyncingStateDto,
    last_attempt_ms: Option<u64>,
    known_members: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedCreateSpaceResponse {
    space_id: String,
    genesis_operation_id: String,
    /// Plan slice T15: why the Space's first channels are not all there, as
    /// the command that failed would have answered it; the Space stays, and
    /// the user adds the missing channels by hand. `None` when both were
    /// made, and for a Space made through [`DesktopState::scoped_create_space`],
    /// which makes no channel.
    default_channels_error: Option<CommandError>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpaceChannelsResponse {
    channels: Vec<ScopedChannelSummaryDto>,
    categories: Vec<ScopedCategorySummaryDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedCreateChannelResponse {
    pub(crate) channel_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedMessagePageResponse {
    messages: Vec<ScopedMessageDto>,
    next_cursor: Option<String>,
    /// The group is locked and the Locked chats session is closed: the rows carry no content.
    locked: bool,
    /// B5/P2: where an after-read starts from the newest message shown, with the channel's change
    /// counter. Sent when a newest-first page holds a message.
    #[serde(skip_serializing_if = "Option::is_none")]
    after_cursor: Option<String>,
    /// B5: an after-read found more new messages than it may return, or a change below its
    /// cursor; the reader loads the newest page instead. Sent only when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    gap: bool,
}

impl ScopedMessagePageResponse {
    /// `page` as the bridge carries it: a locked group's rows without their
    /// content, keeping the host-computed mention.
    pub(super) fn from_page(
        state: &DesktopState,
        room_id: RoomId,
        channel_id: RoomChannelId,
        page: hub_app::ScopedMessagePage,
        locked: bool,
    ) -> Self {
        let account = match state.ready_account() {
            Ok(StartupAccount::Ready(identity)) => Some(identity.account_id()),
            _ => None,
        };
        Self {
            messages: page
                .messages
                .into_iter()
                .map(|message| {
                    let member_mention = account.is_some_and(|account| {
                        message.references.iter().any(|reference| {
                            matches!(
                                &reference.target,
                                ScopedTextReferenceTarget::Member { account_id, .. }
                                    if *account_id == account
                            )
                        })
                    });
                    let mut dto = if locked {
                        let plain_mention = state
                            .app
                            .scoped_rooms()
                            .message_mentions_reader(
                                room_id,
                                channel_id,
                                message.created_at_ms,
                                message.create_operation_id,
                            )
                            .unwrap_or(false);
                        scoped_message_locked_dto(message, plain_mention)
                    } else {
                        scoped_message_dto(message)
                    };
                    dto.notice_member_mention = member_mention;
                    dto
                })
                .collect(),
            next_cursor: page.next_cursor.map(encode_scoped_message_cursor),
            locked,
            after_cursor: page.after_cursor.map(encode_scoped_message_after_cursor),
            gap: false,
        }
    }

    /// What a background notice reads of each message, typed (code review P5 #9).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn notice_views(&self) -> Vec<crate::background_notify::ChannelNoticeView<'_>> {
        self.messages
            .iter()
            .map(|message| {
                let text = match &message.content {
                    ScopedMessageContentDto::Available { text, .. } => {
                        text.as_deref().unwrap_or_default()
                    }
                    _ => "",
                };
                crate::background_notify::ChannelNoticeView {
                    author_account_id: &message.author_account_id,
                    blocked_author: message.blocked_author,
                    available: message.notice_available,
                    text,
                    position: RoomScopedReadMarkerPosition::new(
                        message.created_at_ms,
                        message.create_operation_id,
                    ),
                    received_at_ms: message.received_at_ms.unwrap_or(message.created_at_ms),
                    newcomer: message.newcomer,
                    mentions_reader: message.mentions_me || message.notice_member_mention,
                }
            })
            .collect()
    }
}

/// The page of a channel that holds one message (test round 1, T20): newest
/// first, `next_cursor` resuming older messages as a page's does, and
/// `has_newer` whether messages newer than the page remain -- the newest
/// page is then one plain `scoped_channel_messages` call away.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedMessagesAroundResponse {
    messages: Vec<ScopedMessageDto>,
    next_cursor: Option<String>,
    has_newer: bool,
    /// The group is locked and the Locked chats session is closed: the rows carry no content.
    locked: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedMessageSentResponse {
    message_id: String,
    operation_id: String,
}

impl ScopedMessageSentResponse {
    pub(super) fn new(sent: hub_app::ScopedMessageSent) -> Self {
        Self {
            message_id: encode_id(sent.message_id.as_bytes()),
            operation_id: encode_id(sent.operation_id.as_bytes()),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedDeleteMessageResponse {
    operation_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedMarkChannelReadResponse {
    space_id: String,
    channel_id: String,
}

/// #217: the channels a Space-wide mark-read marked; each reads zero unread now.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedMarkSpaceReadResponse {
    space_id: String,
    channel_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedInviteLinkResponse {
    pub(super) link_text: String,
    pub(super) invite_operation_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedCancelInviteResponse {
    cancellation_operation_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedRedeemInviteLinkResponse {
    pub(crate) space_id: String,
}

/// The accounts whose reaction with one emoji to one message counts, in the
/// order they reacted (ADR 0055 plan slice S42d).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedMessageReactorsResponse {
    account_ids: Vec<String>,
}

/// Polls: one page of the accounts whose choices include an option.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedPollVotersResponse {
    pub(super) account_ids: Vec<String>,
    pub(super) next: Option<String>,
}

/// A page of a channel's pinned messages, newest pin first (ADR 0055 plan
/// slice S42d): each exactly as a message page shows it. `next_cursor`, in a
/// message page's cursor form, lists the older pins as the next `before`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedPinnedMessagesResponse {
    messages: Vec<ScopedMessageDto>,
    next_cursor: Option<String>,
}

/// `permissions` is the local account's own permission mask by name, in
/// ascending name order, never the raw mask (ADR 0055 plan slice S36b; see
/// `scoped_roles.rs`'s own doc). `name` is the Space's current name and
/// `archived` whether its owner deleted it (ADR 0055 plan slice S41d): the
/// owner's own deleted Space is never listed.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedSpaceSummaryDto {
    space_id: String,
    name: String,
    owner_account_id: Option<String>,
    is_owner: bool,
    is_member: bool,
    permissions: Vec<&'static str>,
    is_admin: bool,
    channel_count: u32,
    avatar: Option<ScopedSpaceAvatarSummaryDto>,
    /// 2026-11-29 covers: the Space's banner, sent only when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    banner: Option<ScopedCoverSummaryDto>,
    archived: bool,
    keys_need_update: bool,
}

/// 2026-11-29 covers: a channel cover or the Space banner, as a list shows
/// it. `available` says whether this device holds the ciphertext; when it
/// does not, the frontend fetches it before asking for the image.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopedCoverSummaryDto {
    operation_id: String,
    media_type: String,
    pixel_width: u16,
    pixel_height: u16,
    encoded_bytes: u32,
    focal_x: u8,
    focal_y: u8,
    available: bool,
}

fn scoped_cover_summary_dto(cover: hub_app::ScopedCoverSummary) -> ScopedCoverSummaryDto {
    ScopedCoverSummaryDto {
        operation_id: encode_id(cover.operation_id.as_bytes()),
        media_type: cover.media_type,
        pixel_width: cover.pixel_width,
        pixel_height: cover.pixel_height,
        encoded_bytes: cover.encoded_bytes,
        focal_x: cover.focal_x,
        focal_y: cover.focal_y,
        available: cover.available,
    }
}

/// `available` says whether this device already holds the avatar's
/// ciphertext; when it does not, the frontend fetches it before asking for
/// the image.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedSpaceAvatarSummaryDto {
    operation_id: String,
    media_type: String,
    pixel_width: u16,
    pixel_height: u16,
    encoded_bytes: u32,
    available: bool,
}

/// What a channel carries, by its stable wire name (plan milestone M12, ADR
/// 0055 owner decision 43): messages, live voice, or -- plan slice S1, run
/// since webxdc S6 -- an app room. Its creation names it for good.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopedChannelType {
    Text,
    Voice,
    App,
    /// docs/design/threads.md: a forum channel, whose top level lists posts.
    Forum,
}

/// Only a channel the local account reads is listed; `mode` is how it may
/// use it and `is_private` whether no live grant to everyone stands there
/// (ADR 0055 plan slice S36c; see `scoped_channel_access.rs`'s own doc).
/// `channel_type` tells a voice channel, which carries no messages, from a
/// text one (plan slice V9). `topic` is `null` while none is set, and
/// `pinned_count` counts the messages this device shows as pinned (ADR 0055
/// plan slices S41d and S42d); a deleted channel is never listed.
/// #220: one reference the composer picked, in UTF-16 code units of `text`
/// (what a JS string index is).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedTextReferenceInput {
    start: u32,
    end: u32,
    kind: String,
    id: String,
}

/// Converts the composer's UTF-16 spans to the byte spans the wire carries.
/// A span that does not parse or does not lie on character boundaries is
/// dropped; it never fails the send.
pub(super) fn text_refs_for_caption(
    text: &str,
    references: Option<&[ScopedTextReferenceInput]>,
) -> Vec<hub_core::channel_message_payload::TextRef> {
    text_refs_from_input(text, references)
}

fn text_refs_from_input(
    text: &str,
    references: Option<&[ScopedTextReferenceInput]>,
) -> Vec<hub_core::channel_message_payload::TextRef> {
    let Some(references) = references else {
        return Vec::new();
    };
    convert_text_refs(text.chars(), references)
}

fn convert_text_refs(
    characters: impl Iterator<Item = char>,
    references: &[ScopedTextReferenceInput],
) -> Vec<hub_core::channel_message_payload::TextRef> {
    if references.is_empty() {
        return Vec::new();
    }
    // Index UTF-16 boundaries once, including the invalid boundary inside a
    // surrogate pair. Unordered input spans need no extra walks over the text.
    let mut offsets = vec![0_usize];
    let mut bytes = 0;
    for character in characters {
        if character.len_utf16() == 2 {
            offsets.push(usize::MAX);
        }
        bytes += character.len_utf8();
        offsets.push(bytes);
    }
    let byte_at = |unit: u32| -> Option<usize> {
        let byte = *offsets.get(usize::try_from(unit).ok()?)?;
        (byte != usize::MAX).then_some(byte)
    };
    references
        .iter()
        .filter_map(|reference| {
            let start = byte_at(reference.start)?;
            let end = byte_at(reference.end)?;
            let target = match reference.kind.as_str() {
                "channel" => hub_core::channel_message_payload::TextRefTarget::Channel(
                    parse_scoped_channel_id(&reference.id).ok()?,
                ),
                "member" => hub_core::channel_message_payload::TextRefTarget::Member(
                    super::parse_account_id(&reference.id).ok()?,
                ),
                "role" => hub_core::channel_message_payload::TextRefTarget::Role(
                    parse_scoped_operation_id(&reference.id).ok()?,
                ),
                _ => return None,
            };
            Some(hub_core::channel_message_payload::TextRef { start, end, target })
        })
        .collect()
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedChannelSummaryDto {
    channel_id: String,
    name: String,
    mode: ScopedChannelModeDto,
    channel_type: ScopedChannelType,
    is_private: bool,
    unread_count: u32,
    category_id: Option<String>,
    topic: Option<String>,
    /// The icon id shown before the channel's name (test round 1, T10);
    /// `None` for none.
    icon: Option<String>,
    /// #214: the effective text channel a voice channel names as its chat,
    /// sent only when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_channel_id: Option<String>,
    /// 2026-11-29 covers: the channel's cover, sent only when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    cover: Option<ScopedCoverSummaryDto>,
    pinned_count: u32,
    /// SEC-1: a non-manager's channel read says a removed member may still
    /// read new messages here. Sends are not held.
    removed_member_may_read: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedCategorySummaryDto {
    category_id: String,
    name: String,
}

/// `role_ids` lists every role the member holds (ADR 0055 plan slice S36b)
/// in the role list's order, the first defined highest (test round 1, T10):
/// its first is the member's top role, its name shows the colour and badge
/// of the first of them with one, and the member list groups it under the
/// first hoisted one (`scoped_roles.rs`). `display_name` is the name the member signed
/// for this Space, or the local account's own profile name; `null` until
/// this device holds one (plan slice S47b). A friend's contact name takes
/// precedence where the UI has both. `has_avatar` and `profile_revision`
/// (test round 1, T9) state the member's profile photo without reading it:
/// whether the card this device holds of it carries one, and that card's
/// profile revision (`null` while no card is held). The photo itself is one
/// `scoped_member_photo` read, which a view keys by the revision.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopedSpaceMemberDto {
    account_id: String,
    is_owner: bool,
    is_local: bool,
    display_name: Option<String>,
    membership_operation_id: String,
    is_admin: bool,
    role_ids: Vec<String>,
    has_avatar: bool,
    profile_revision: Option<u64>,
    /// R4-C-02: the photo's hash (hex), what a view keys its photo read by.
    photo_hash: Option<String>,
    /// The member's account declares itself automated (a bot): a BOT badge by its name.
    automated: bool,
    /// An AI model operates the bot (docs/design/bot-mcp.md 5.8): an AI badge by the BOT badge.
    ai_operated: bool,
}

/// `delivery` is the double tick (ADR 0055 plan slices M07e1 and M07e2,
/// owner decision 57): `null` for a message another account authored,
/// `"sent"` for the local account's own message once committed on this
/// device, `"delivered"` once a device of another account is known to hold
/// it. Never a claim that it was read. `reactions` are the message's
/// reaction chips, at most 20 in the order each emoji was first presented,
/// counting only what this device decrypts, and `pinned` whether a live pin
/// names it; a deleted message has neither (ADR 0055 plan slice S42d).
/// `blocked_author` is whether the local account blocked the author (plan
/// slice S40): the content is still there, for a UI to collapse. `reply_to`
/// is the message it answers (test round 1, T20), `null` for one that
/// answers nothing. `review` is why the message waits for review (test round
/// 1, T34), `null` for one that does not: only its author and members who
/// hold `moderate_messages` are shown such a message. `newcomer` is whether
/// the author was a newcomer on probation when it sent it (6e E3): its links
/// show as plain text, its attachments are fetched only when asked, and its
/// mentions notify nobody.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopedMessageDto {
    message_id: String,
    #[serde(serialize_with = "serialize_create_operation_id")]
    create_operation_id: RoomOperationId,
    author_account_id: String,
    author_device_id: String,
    created_at_ms: u64,
    /// #37: when this device first stored it ("Received" in message info).
    received_at_ms: Option<u64>,
    /// ADR 0066: the "arrived after removal" note; left out when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    arrived_after_removal: bool,
    edited: bool,
    content: ScopedMessageContentDto,
    delivery: Option<ScopedMessageDeliveryDto>,
    reactions: Vec<ScopedReactionDto>,
    /// Polls: the card for a marked message whose definition this device holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    poll: Option<ScopedPollDto>,
    pinned: bool,
    blocked_author: bool,
    reply_to: Option<ScopedMessageReplyDto>,
    review: Option<ScopedMessageReviewDto>,
    newcomer: bool,
    role_mention: bool,
    /// This message mentions the local account: kept on a locked page so the notification
    /// engine can still count it.
    mentions_me: bool,
    /// The locked DTO masks content, but the native notice still needs its admission facts.
    #[serde(skip)]
    notice_available: bool,
    #[serde(skip)]
    notice_member_mention: bool,
    /// #220: the message's references, spans in UTF-16 units of the shown
    /// text; omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    references: Vec<ScopedTextReferenceDto>,
    /// docs/design/threads.md: the thread id this message is in; omitted for
    /// a channel message.
    #[serde(skip_serializing_if = "Option::is_none")]
    thread_id: Option<String>,
    /// The thread started on this message, as the summary under it shows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    thread: Option<super::scoped_threads::ScopedThreadSummaryDto>,
    /// The slash command this message runs (docs/design/bot-accounts.md); omitted for an
    /// ordinary message.
    #[serde(skip_serializing_if = "Option::is_none")]
    bot_command: Option<super::scoped_bot_commands::ScopedBotCommandRefDto>,
    /// A bot's embeds and component rows; the timeline draws them only for an author whose
    /// card marks it automated.
    #[serde(skip_serializing_if = "Option::is_none")]
    bot_rich: Option<super::scoped_bot_interactions::ScopedBotRichDto>,
    /// The author forwarded this message from another chat; omitted when not.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    forwarded: bool,
    /// The link preview its author embedded, when it passed every reader check; omitted then.
    #[serde(skip_serializing_if = "Option::is_none")]
    link_preview: Option<super::LinkPreviewSnapshot>,
    /// The video posters its author embedded, when they passed every reader check; omitted then.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    video_posters: Vec<super::VideoPosterSnapshot>,
}

fn serialize_create_operation_id<S: serde::Serializer>(
    id: &RoomOperationId,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&encode_id(id.as_bytes()))
}

/// Polls: one option of a poll card.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedPollOptionDto {
    text: String,
    count: u32,
    chosen: bool,
}

/// Polls: a message's card, with this reader's own choice and standing.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedPollDto {
    question: String,
    options: Vec<ScopedPollOptionDto>,
    multiple: bool,
    show_voters: bool,
    ends_at_ms: Option<u64>,
    ended_at_ms: Option<u64>,
    total_votes: u32,
    my_choices: u16,
    can_vote: bool,
    can_end: bool,
}

fn scoped_poll_dto(view: hub_app::ScopedPollView) -> ScopedPollDto {
    ScopedPollDto {
        question: view.question,
        options: view
            .options
            .into_iter()
            .map(|option| ScopedPollOptionDto {
                text: option.text,
                count: option.count,
                chosen: option.chosen,
            })
            .collect(),
        multiple: view.multiple,
        show_voters: view.show_voters,
        ends_at_ms: view.ends_at_ms,
        ended_at_ms: view.ended_at_ms,
        total_votes: view.total_votes,
        my_choices: view.my_choices,
        can_vote: view.can_vote,
        can_end: view.can_end,
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedTextReferenceDto {
    start: u32,
    end: u32,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    channel_type: Option<ScopedChannelType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    named: Option<bool>,
}

/// Why a message waits for review (test round 1, T34):
/// `revision_operation_id` is the revision held -- its create, or the edit
/// whose text is current -- which `scoped_approve_message` names; `entries`
/// the word-filter entries that hold it, by label (`spam`, `salak*`, or a
/// built-in list's word); `expires_at_ms` when it is gone unless approved.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedMessageReviewDto {
    revision_operation_id: String,
    entries: Vec<String>,
    reasons: Vec<&'static str>,
    expires_at_ms: u64,
}

/// The message a reply answers (test round 1, T20), as this device resolves
/// it on every read: `target_operation_id` is its create operation id, the
/// id `messages_around` and a message DTO's `createOperationId` use, and
/// `state` is `available`, `deleted` or `missing` ("Original message
/// unavailable": not held here, in another channel, hidden by the reader's
/// history, or not decryptable yet). `author_account_id` and
/// `author_display_name` -- the name the member list shows, `null` until
/// this device holds one -- are set unless it is missing; `excerpt`, the
/// first line of its current text cut to 120 characters (empty for an
/// attachment-only message), and `has_attachments` only while it is
/// available. `mentions_reader` is whether the reply mentions the local
/// account: it wrote the target, someone else the reply.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedMessageReplyDto {
    target_operation_id: String,
    state: ScopedReplyStateDto,
    author_account_id: Option<String>,
    author_display_name: Option<String>,
    excerpt: Option<String>,
    has_attachments: bool,
    mentions_reader: bool,
    /// `gif` or `sticker` when the answered message is an expression.
    expression: Option<ScopedExpressionDto>,
    /// The command the answered message runs, when it is a slash command: a bot's reply shows
    /// "<invoker> used /<command>". Omitted otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ScopedReplyStateDto {
    Available,
    Deleted,
    Missing,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ScopedExpressionDto {
    Gif,
    Sticker,
}

/// One emoji's reaction chip on a message (ADR 0055 plan slice S42d).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedReactionDto {
    emoji: String,
    count: u32,
    reacted_by_me: bool,
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum ScopedMessageContentDto {
    Available {
        text: Option<String>,
        attachments: Vec<ScopedMessageAttachmentDto>,
        gif: Option<Box<ScopedGifDto>>,
        gif_invalid: bool,
        sticker: Option<Box<ScopedStickerDto>>,
    },
    KeyPending,
    ContentPending,
    Deleted,
    Malformed,
    /// Forward behaviour: a newer Yappers wrote it; shown with Update.
    NeedsNewerVersion,
    /// #173: the group is locked and the Locked chats session is closed.
    Locked,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedGifDto {
    id: String,
    title: String,
    animated_url: String,
    still_url: String,
    width: u16,
    height: u16,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedStickerDto {
    title: String,
    width: u16,
    height: u16,
    sticker_id: String,
    pack_item: Option<String>,
    pack: Option<super::scoped_expressions::StickerPackRefDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedMessageAttachmentDto {
    origin_operation_id: String,
    file_name: String,
    media_type: String,
    ciphertext_bytes: u64,
    plaintext_bytes: u64,
    state: ScopedAttachmentStateDto,
    /// Set exactly while `state` is `waiting` (#212): how far it got and whether a retry runs.
    wait: Option<ScopedAttachmentWaitDto>,
}

/// A file waiting for a holder (#212): `receivedBytes` of the ciphertext's `ciphertextBytes`
/// are held here, verified, as of its last try; `retrying` while a retry of it runs.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedAttachmentWaitDto {
    received_bytes: u64,
    retrying: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ScopedAttachmentStateDto {
    Available,
    NotDownloaded,
    Waiting,
    Pending,
    Invalid,
}

/// ADR 0055 plan slice M07e2, owner decision 57: the wire form of
/// [`ScopedMessageDelivery`] the message DTO's `delivery` field carries.
#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ScopedMessageDeliveryDto {
    Sent,
    Delivered,
}

fn scoped_syncing_space_dto(
    space: ScopedSyncingSpace,
    facts: super::syncing_spaces::SyncingSpaceFacts,
    now_ms: u64,
) -> ScopedSyncingSpaceDto {
    ScopedSyncingSpaceDto {
        space_id: encode_id(space.room_id.as_bytes()),
        name: facts.name,
        since_ms: space.since_ms,
        state: super::syncing_spaces::syncing_state(space.state, facts.first_listed_ms, now_ms),
        last_attempt_ms: space.last_attempt_ms,
        known_members: space.known_members,
    }
}

fn scoped_space_summary_dto(summary: ScopedSpaceSummary) -> ScopedSpaceSummaryDto {
    ScopedSpaceSummaryDto {
        space_id: encode_id(summary.room_id.as_bytes()),
        name: summary.name.as_str().to_owned(),
        owner_account_id: summary.owner_account_id.map(|id| encode_id(id.as_bytes())),
        is_owner: summary.is_owner,
        is_member: summary.is_member,
        permissions: scoped_permission_names(summary.permissions),
        is_admin: summary.is_admin,
        channel_count: u32::try_from(summary.channel_count).unwrap_or(u32::MAX),
        avatar: summary.avatar.map(|avatar| ScopedSpaceAvatarSummaryDto {
            operation_id: encode_id(avatar.operation_id.as_bytes()),
            media_type: avatar.media_type,
            pixel_width: avatar.pixel_width,
            pixel_height: avatar.pixel_height,
            encoded_bytes: avatar.encoded_bytes,
            available: avatar.available,
        }),
        banner: summary.banner.map(scoped_cover_summary_dto),
        archived: summary.archived,
        keys_need_update: summary.keys_need_update,
    }
}

/// `RoomChannelType` is an open kind: this build knows `TEXT`, `VOICE` and
/// (plan slice S1) `APP`, and a later build may add more. A code this build
/// does not know cannot reach a folded channel (its creation validates the
/// type), but the mapping still never panics on remote data; anything but
/// text or voice renders as the app-room update card.
pub(super) fn scoped_channel_type(channel_type: RoomChannelType) -> ScopedChannelType {
    if channel_type == RoomChannelType::TEXT {
        ScopedChannelType::Text
    } else if channel_type == RoomChannelType::VOICE {
        ScopedChannelType::Voice
    } else if channel_type == RoomChannelType::FORUM {
        ScopedChannelType::Forum
    } else {
        ScopedChannelType::App
    }
}

fn scoped_channel_summary_dto(summary: ScopedChannelSummary) -> ScopedChannelSummaryDto {
    ScopedChannelSummaryDto {
        channel_id: encode_id(summary.channel_id.as_bytes()),
        name: summary.name.as_str().to_owned(),
        mode: scoped_channel_mode_dto(summary.mode),
        channel_type: scoped_channel_type(summary.channel_type),
        is_private: summary.is_private,
        unread_count: summary.unread_count,
        category_id: summary.category_id.map(|id| encode_id(id.as_bytes())),
        topic: summary.topic.map(|topic| topic.into_inner()),
        icon: summary.icon.map(|icon| icon.as_str().to_owned()),
        chat_channel_id: summary
            .chat_channel_id
            .map(|channel_id| encode_id(channel_id.as_bytes())),
        cover: summary.cover.map(scoped_cover_summary_dto),
        pinned_count: summary.pinned_count,
        removed_member_may_read: summary.removed_member_may_read,
    }
}

fn scoped_category_summary_dto(summary: ScopedCategorySummary) -> ScopedCategorySummaryDto {
    ScopedCategorySummaryDto {
        category_id: encode_id(summary.category_id.as_bytes()),
        name: summary.name.as_str().to_owned(),
    }
}

pub(super) fn scoped_space_member_dto(member: ScopedSpaceMember) -> ScopedSpaceMemberDto {
    ScopedSpaceMemberDto {
        account_id: encode_id(member.account_id.as_bytes()),
        is_owner: member.is_owner,
        is_local: member.is_local,
        display_name: member.display_name,
        membership_operation_id: encode_id(member.membership_operation_id.as_bytes()),
        is_admin: member.is_admin,
        role_ids: member
            .role_ids
            .iter()
            .map(|role_id| encode_id(role_id.as_bytes()))
            .collect(),
        has_avatar: member.has_avatar,
        profile_revision: member.profile_revision,
        photo_hash: member.photo_hash.map(|hash| encode_id(&hash)),
        automated: member.automated,
        ai_operated: member.ai_operated,
    }
}

/// Converts a byte span of `text` to UTF-16 code units, what the webview
/// indexes a string by.
fn utf16_span(text: &str, start: usize, end: usize) -> Option<(u32, u32)> {
    if start > end
        || end > text.len()
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(end)
    {
        return None;
    }
    let units = |slice: &str| u32::try_from(slice.encode_utf16().count()).ok();
    Some((units(&text[..start])?, units(&text[..end])?))
}

fn scoped_text_reference_dto(
    text: &str,
    reference: &ScopedTextReference,
) -> Option<ScopedTextReferenceDto> {
    let (start, end) = utf16_span(text, reference.start, reference.end)?;
    let (kind, id, channel_type, named) = match &reference.target {
        ScopedTextReferenceTarget::Channel {
            channel_id,
            channel_type,
        } => (
            "channel",
            Some(encode_id(channel_id.as_bytes())),
            Some(scoped_channel_type(*channel_type)),
            None,
        ),
        ScopedTextReferenceTarget::UnknownChannel => ("unknownChannel", None, None, None),
        ScopedTextReferenceTarget::Member { account_id, named } => (
            "member",
            Some(encode_id(account_id.as_bytes())),
            None,
            Some(*named),
        ),
        ScopedTextReferenceTarget::Role { role_id } => {
            ("role", Some(encode_id(role_id.as_bytes())), None, None)
        }
        ScopedTextReferenceTarget::UnknownRole => ("unknownRole", None, None, None),
    };
    Some(ScopedTextReferenceDto {
        start,
        end,
        kind,
        id,
        channel_type,
        named,
    })
}

pub(super) fn scoped_message_dto(view: ScopedMessageView) -> ScopedMessageDto {
    let mentions_me = view.role_mention
        || view.reply_to.as_ref().is_some_and(|reply| {
            matches!(
                &reply.state,
                ScopedReplyState::Available {
                    mentions_reader: true,
                    ..
                } | ScopedReplyState::Deleted {
                    mentions_reader: true,
                    ..
                }
            )
        });
    let references = match &view.content {
        ScopedMessageContent::Available {
            text: Some(text), ..
        } => view
            .references
            .iter()
            .filter_map(|reference| scoped_text_reference_dto(text, reference))
            .collect(),
        _ => Vec::new(),
    };
    ScopedMessageDto {
        message_id: encode_id(view.message_id.as_bytes()),
        create_operation_id: view.create_operation_id,
        author_account_id: encode_id(view.author_account_id.as_bytes()),
        author_device_id: encode_id(view.author_device_id.as_bytes()),
        created_at_ms: view.created_at_ms,
        received_at_ms: view.received_at_ms,
        arrived_after_removal: view.arrived_after_removal,
        edited: view.edited,
        notice_available: matches!(view.content, ScopedMessageContent::Available { .. }),
        content: scoped_message_content_dto(view.content),
        delivery: view.delivery.map(scoped_message_delivery_dto),
        reactions: view
            .reactions
            .into_iter()
            .map(scoped_reaction_dto)
            .collect(),
        poll: view.poll.map(scoped_poll_dto),
        pinned: view.pinned,
        blocked_author: view.blocked_author,
        reply_to: view.reply_to.map(scoped_message_reply_dto),
        review: view.review.map(scoped_message_review_dto),
        newcomer: view.newcomer,
        role_mention: view.role_mention,
        mentions_me,
        notice_member_mention: false,
        references,
        thread_id: view.thread_id.map(|thread| encode_id(thread.as_bytes())),
        thread: view
            .thread
            .map(|thread| super::scoped_threads::scoped_thread_summary_dto(*thread)),
        bot_command: view
            .bot_command
            .map(|invocation| super::scoped_bot_commands::scoped_bot_command_ref_dto(&invocation)),
        bot_rich: view
            .bot_rich
            .map(|rich| super::scoped_bot_interactions::scoped_bot_rich_dto(&rich)),
        forwarded: view.forwarded,
        link_preview: view
            .link_preview
            .as_deref()
            .map(super::LinkPreviewSnapshot::from),
        video_posters: view
            .video_posters
            .iter()
            .map(super::VideoPosterSnapshot::from)
            .collect(),
    }
}

/// #173: the row of a locked group while the Locked chats session is closed: ids, author,
/// times, delivery state and the host-computed mention stay; text, files, reactions, reply and
/// review do not.
fn scoped_message_locked_dto(view: ScopedMessageView, plain_mention: bool) -> ScopedMessageDto {
    let mentions_me = plain_mention
        || view.role_mention
        || view.reply_to.as_ref().is_some_and(|reply| {
            matches!(
                &reply.state,
                ScopedReplyState::Available {
                    mentions_reader: true,
                    ..
                } | ScopedReplyState::Deleted {
                    mentions_reader: true,
                    ..
                }
            )
        });
    ScopedMessageDto {
        message_id: encode_id(view.message_id.as_bytes()),
        create_operation_id: view.create_operation_id,
        author_account_id: encode_id(view.author_account_id.as_bytes()),
        author_device_id: encode_id(view.author_device_id.as_bytes()),
        created_at_ms: view.created_at_ms,
        received_at_ms: view.received_at_ms,
        arrived_after_removal: view.arrived_after_removal,
        edited: view.edited,
        content: ScopedMessageContentDto::Locked,
        delivery: view.delivery.map(scoped_message_delivery_dto),
        reactions: Vec::new(),
        poll: None,
        pinned: false,
        blocked_author: view.blocked_author,
        reply_to: None,
        review: None,
        newcomer: view.newcomer,
        role_mention: view.role_mention,
        mentions_me,
        notice_available: matches!(view.content, ScopedMessageContent::Available { .. }),
        notice_member_mention: false,
        // The locked page has no text, so it has no references to draw.
        references: Vec::new(),
        thread_id: view.thread_id.map(|thread| encode_id(thread.as_bytes())),
        thread: None,
        bot_command: None,
        bot_rich: None,
        forwarded: false,
        link_preview: None,
        video_posters: Vec::new(),
    }
}

fn scoped_message_review_dto(review: ScopedMessageReview) -> ScopedMessageReviewDto {
    ScopedMessageReviewDto {
        revision_operation_id: encode_id(review.revision_operation_id.as_bytes()),
        entries: review.entries,
        reasons: review
            .reasons
            .into_iter()
            .map(|reason| reason.name())
            .collect(),
        expires_at_ms: review.expires_at_ms,
    }
}

fn scoped_message_reply_dto(reply: ScopedMessageReply) -> ScopedMessageReplyDto {
    let target_operation_id = encode_id(reply.target_operation_id.as_bytes());
    match reply.state {
        ScopedReplyState::Available {
            author_account_id,
            author_display_name,
            excerpt,
            has_attachments,
            mentions_reader,
        } => ScopedMessageReplyDto {
            target_operation_id,
            state: ScopedReplyStateDto::Available,
            author_account_id: Some(encode_id(author_account_id.as_bytes())),
            author_display_name,
            excerpt: Some(excerpt),
            has_attachments,
            mentions_reader,
            expression: reply.expression.map(scoped_expression_dto),
            command: reply.command,
        },
        ScopedReplyState::Deleted {
            author_account_id,
            author_display_name,
            mentions_reader,
        } => ScopedMessageReplyDto {
            target_operation_id,
            state: ScopedReplyStateDto::Deleted,
            author_account_id: Some(encode_id(author_account_id.as_bytes())),
            author_display_name,
            excerpt: None,
            has_attachments: false,
            mentions_reader,
            expression: None,
            command: None,
        },
        ScopedReplyState::Missing => ScopedMessageReplyDto {
            target_operation_id,
            state: ScopedReplyStateDto::Missing,
            author_account_id: None,
            author_display_name: None,
            excerpt: None,
            has_attachments: false,
            mentions_reader: false,
            expression: None,
            command: None,
        },
    }
}

const fn scoped_expression_dto(
    expression: hub_app::ScopedMessageExpression,
) -> ScopedExpressionDto {
    match expression {
        hub_app::ScopedMessageExpression::Gif => ScopedExpressionDto::Gif,
        hub_app::ScopedMessageExpression::Sticker => ScopedExpressionDto::Sticker,
    }
}

fn scoped_reaction_dto(reaction: ScopedReactionSummary) -> ScopedReactionDto {
    ScopedReactionDto {
        emoji: reaction.emoji,
        count: reaction.count,
        reacted_by_me: reaction.reacted_by_me,
    }
}

fn scoped_message_content_dto(content: ScopedMessageContent) -> ScopedMessageContentDto {
    match content {
        ScopedMessageContent::Available {
            text,
            attachments,
            gif,
            gif_invalid,
            sticker,
        } => ScopedMessageContentDto::Available {
            text,
            attachments: attachments
                .into_iter()
                .map(scoped_message_attachment_dto)
                .collect(),
            gif: gif.map(|gif| {
                Box::new(ScopedGifDto {
                    id: gif.gif.id.as_str().to_owned(),
                    title: gif.gif.title.as_str().to_owned(),
                    animated_url: gif.gif.animated_url.as_str().to_owned(),
                    still_url: gif.gif.still_url.as_str().to_owned(),
                    width: gif.gif.width,
                    height: gif.gif.height,
                })
            }),
            gif_invalid,
            sticker: sticker.map(|sticker| {
                Box::new(ScopedStickerDto {
                    title: sticker.title.as_str().to_owned(),
                    width: sticker.width,
                    height: sticker.height,
                    sticker_id: encode_id(&sticker.sticker_id),
                    pack_item: sticker
                        .pack_item
                        .map(|pack_item| encode_id(pack_item.as_bytes())),
                    pack: sticker.ext.pack.map(Into::into),
                })
            }),
        },
        ScopedMessageContent::KeyPending => ScopedMessageContentDto::KeyPending,
        ScopedMessageContent::ContentPending => ScopedMessageContentDto::ContentPending,
        ScopedMessageContent::Deleted => ScopedMessageContentDto::Deleted,
        ScopedMessageContent::Malformed => ScopedMessageContentDto::Malformed,
        ScopedMessageContent::NeedsNewerVersion => ScopedMessageContentDto::NeedsNewerVersion,
    }
}

fn scoped_message_attachment_dto(
    attachment: ScopedMessageAttachmentReference,
) -> ScopedMessageAttachmentDto {
    ScopedMessageAttachmentDto {
        origin_operation_id: encode_id(attachment.origin_operation_id.as_bytes()),
        file_name: attachment.file_name,
        media_type: attachment.media_type,
        ciphertext_bytes: attachment.ciphertext_bytes,
        plaintext_bytes: attachment.plaintext_bytes,
        state: scoped_attachment_state_dto(attachment.state),
        wait: match attachment.state {
            ScopedAttachmentState::Waiting(wait) => Some(ScopedAttachmentWaitDto {
                received_bytes: wait.received_bytes.min(attachment.ciphertext_bytes),
                retrying: wait.retrying,
            }),
            _ => None,
        },
    }
}

const fn scoped_attachment_state_dto(state: ScopedAttachmentState) -> ScopedAttachmentStateDto {
    match state {
        ScopedAttachmentState::Available => ScopedAttachmentStateDto::Available,
        ScopedAttachmentState::NotDownloaded => ScopedAttachmentStateDto::NotDownloaded,
        ScopedAttachmentState::Waiting(_) => ScopedAttachmentStateDto::Waiting,
        ScopedAttachmentState::Pending => ScopedAttachmentStateDto::Pending,
        ScopedAttachmentState::Invalid => ScopedAttachmentStateDto::Invalid,
    }
}

const fn scoped_message_delivery_dto(delivery: ScopedMessageDelivery) -> ScopedMessageDeliveryDto {
    match delivery {
        ScopedMessageDelivery::Sent => ScopedMessageDeliveryDto::Sent,
        ScopedMessageDelivery::Delivered => ScopedMessageDeliveryDto::Delivered,
    }
}

// -- Id parsing --
//
// `rooms.rs`'s own `parse_room_id`/`decode_hex_32` are private (`parse_room_id`
// is `pub(super)`, reachable, but its own `decode_hex_32` helper is not), and
// scoped ids must fail closed with `scoped_invalid_input` rather than a
// legacy `invalid_space_id`-style code, so this defines its own equivalents
// on the same lowercase-hex, 32-byte encoding `encode_id` already writes.

pub(super) fn decode_hex_32(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 {
        return None;
    }
    data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .ok()?
        .try_into()
        .ok()
}

/// A message page's `nextCursor` is `ScopedMessageCursor::encode`'s bytes in
/// the same lowercase hex `encode_id` writes; the frontend hands it back
/// unchanged as the next request's `before`.
pub(super) fn encode_scoped_message_cursor(cursor: ScopedMessageCursor) -> String {
    encode_id(&cursor.encode())
}

fn read_marker_position(cursor: ScopedMessageCursor) -> RoomScopedReadMarkerPosition {
    // The use-case cursor exposes its canonical binary position to desktop callers.
    let bytes = cursor.encode();
    let (time, operation) = bytes.split_at(8);
    RoomScopedReadMarkerPosition::new(
        u64::from_be_bytes(time.try_into().expect("cursor timestamp")),
        RoomOperationId::from_bytes(operation.try_into().expect("cursor operation ID")),
    )
}

#[cfg(test)]
thread_local! {
    static FAILED_NOTICE_MARKER_ROOM: std::cell::Cell<Option<RoomId>> = const { std::cell::Cell::new(None) };
}

pub(super) fn parse_scoped_message_cursor(
    value: &str,
) -> Result<ScopedMessageCursor, DesktopStateError> {
    if value.len() != 2 * ScopedMessageCursor::ENCODED_BYTES {
        return Err(scoped_invalid_input());
    }
    data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .ok()
        .and_then(|bytes| ScopedMessageCursor::decode(&bytes))
        .ok_or_else(scoped_invalid_input)
}

/// B5/P2: an after-read's cursor is the message position plus the channel's change counter.
pub(super) fn encode_scoped_message_after_cursor(cursor: ScopedMessageAfterCursor) -> String {
    encode_id(&cursor.encode())
}

pub(super) fn parse_scoped_message_after_cursor(
    value: &str,
) -> Result<ScopedMessageAfterCursor, DesktopStateError> {
    if value.len() != 2 * ScopedMessageAfterCursor::ENCODED_BYTES {
        return Err(scoped_invalid_input());
    }
    data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .ok()
        .and_then(|bytes| ScopedMessageAfterCursor::decode(&bytes))
        .ok_or_else(scoped_invalid_input)
}

pub(super) fn scoped_invalid_input() -> DesktopStateError {
    DesktopStateError::Scoped(ScopedErrorKind::InvalidInput)
}

/// An icon id of the app's built-in set, validated the way the wire
/// validates it (test round 1, T10): `scoped_invalid_input` unless it is
/// kebab-case ASCII within its bound.
pub(super) fn parse_scoped_icon_id(icon: String) -> Result<RoomIconId, DesktopStateError> {
    RoomIconId::new(icon).map_err(|_| scoped_invalid_input())
}

/// A device-unlock binding stopped being current between capture and use
/// (session switch, account change, or shutdown raced a platform unlock
/// prompt) - the same race `SpaceAuthorityUnavailable` guards on the legacy
/// path. Never a client-input problem, so it is not `InvalidInput`.
pub(super) fn scoped_stale_binding() -> DesktopStateError {
    DesktopStateError::Scoped(ScopedErrorKind::Internal)
}

pub(super) fn parse_scoped_room_id(value: &str) -> Result<RoomId, DesktopStateError> {
    decode_hex_32(value)
        .map(RoomId::from_bytes)
        .ok_or_else(scoped_invalid_input)
}

pub(super) fn parse_scoped_channel_id(value: &str) -> Result<RoomChannelId, DesktopStateError> {
    decode_hex_32(value)
        .map(RoomChannelId::from_bytes)
        .ok_or_else(scoped_invalid_input)
}

pub(super) fn parse_scoped_operation_id(value: &str) -> Result<RoomOperationId, DesktopStateError> {
    decode_hex_32(value)
        .map(RoomOperationId::from_bytes)
        .ok_or_else(scoped_invalid_input)
}

/// A message's `messageId`, the id every message DTO carries (ADR 0055 plan
/// slice S42d): what a reaction, pin or unpin names the message by.
fn parse_scoped_message_id(value: &str) -> Result<RoomMessageId, DesktopStateError> {
    decode_hex_32(value)
        .map(RoomMessageId::from_bytes)
        .ok_or_else(scoped_invalid_input)
}

pub(super) fn parse_scoped_account_id(value: &str) -> Result<AccountId, DesktopStateError> {
    decode_hex_32(value)
        .map(AccountId::from_bytes)
        .ok_or_else(scoped_invalid_input)
}

/// The accounts a mention picker picked for one message, text or attachment
/// send alike (P-PRESENCE-SCALE D4, FE-03): one invalid id refuses the send
/// before it does anything.
pub(super) fn parse_scoped_mentions(
    mentions: &[String],
) -> Result<Vec<AccountId>, DesktopStateError> {
    mentions
        .iter()
        .map(|account_id| parse_scoped_account_id(account_id))
        .collect()
}

impl DesktopState {
    /// Tells `mentions` of the message `operation_id` this device just sent
    /// (`ScopedRoomUseCases::notify_mentions`), best effort: the message is
    /// already sent, and a mention reached by no notice shows once the
    /// message arrives.
    pub(super) fn notify_scoped_mentions(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation_id: RoomOperationId,
        mentions: &[AccountId],
    ) {
        if !mentions.is_empty()
            && let Err(error) =
                self.app
                    .scoped_rooms()
                    .notify_mentions(room_id, channel_id, operation_id, mentions)
        {
            tracing::debug!(?error, "scoped send: the mention notices did not go out");
        }
    }
}

// -- Error mapping --

pub(super) fn map_scoped_room_error(error: ScopedRoomError) -> DesktopStateError {
    if matches!(error, ScopedRoomError::InvalidGif) {
        return DesktopStateError::GifInvalid;
    }
    let kind = scoped_room_error_kind(&error);
    if matches!(
        kind,
        ScopedErrorKind::Internal | ScopedErrorKind::StorageUnavailable | ScopedErrorKind::Rejected
    ) {
        // The UI shows one generic message for each of these kinds, which
        // fold many failures together; the log names the cause.
        tracing::warn!(?error, "scoped operation failed");
    }
    DesktopStateError::Scoped(kind)
}

pub(super) fn scoped_room_error_kind(error: &ScopedRoomError) -> ScopedErrorKind {
    use ScopedRoomError as E;
    match error {
        E::NotGroup { .. } => ScopedErrorKind::NotGroup,
        E::AlreadyInCall => ScopedErrorKind::AlreadyInCall,
        E::ClockUnavailable => ScopedErrorKind::ClockUnavailable,
        E::NoVoiceStanding { .. } => ScopedErrorKind::NoChannelAccess,
        E::NoStreamStanding { .. } => ScopedErrorKind::NoStreamAccess,
        E::SpaceLimitReached { .. } => ScopedErrorKind::SpaceLimitReached,
        E::ActionAdmissionUnavailable => ScopedErrorKind::ActionChanged,
        // A rotated channel key this device has not received yet (after a kick or ban) or a
        // channel whose first epoch has not arrived: the send waits for it; try again shortly.
        E::NoChannelKeyEpoch { .. } | E::ChannelEpochKeyUnavailable { .. } => {
            ScopedErrorKind::ActionChanged
        }
        E::HostileChainCapacity { .. } => ScopedErrorKind::StorageUnavailable,
        // Webxdc S5: a channel mini app.
        E::Webxdc(_) => ScopedErrorKind::StorageUnavailable,
        E::AppInstanceNotFound => ScopedErrorKind::NotFound,
        E::InvalidAppUpdate => ScopedErrorKind::InvalidInput,
        E::AppStorageFull => ScopedErrorKind::WebxdcStorageFull,
        E::AppBundleNotDownloaded => ScopedErrorKind::AttachmentNotDownloaded,
        // Webxdc S6: an app room's bundle that does not match its pin never runs.
        E::AppBundleMismatch => ScopedErrorKind::InvalidInput,
        E::AppBundleTooLarge => ScopedErrorKind::WebxdcBundleTooLarge,
        E::Rejected(
            hub_app::ScopedRejectReason::AppModeChangeDenied
            | hub_app::ScopedRejectReason::AppEpochMovesBack,
        ) => ScopedErrorKind::WebxdcPinRefused,
        // A serving-only app is an inactive account's, which no command reaches.
        E::AccountNotInitialized | E::AccountAuthorityUnavailable | E::ServingOnly => {
            ScopedErrorKind::Internal
        }
        // docs/design/threads.md.
        E::ThreadNotFound => ScopedErrorKind::NotFound,
        E::ThreadClosed => ScopedErrorKind::Rejected,
        E::ForumTagRequired => ScopedErrorKind::InvalidInput,
        E::SpaceNotFound { .. }
        | E::InviteNotFound { .. }
        | E::NotBanned { .. }
        | E::RoleNotFound { .. }
        | E::RoleNotAssigned { .. }
        | E::NotAdmin { .. }
        | E::ChannelAccessGrantNotFound { .. }
        | E::MessageNotFound { .. }
        | E::MessageIdNotFound { .. }
        | E::MessageNotPinned { .. }
        | E::ReactionNotFound { .. }
        | E::ChannelArchived { .. }
        | E::SpaceArchived { .. }
        | E::AttachmentOriginNotFound { .. }
        | E::HeldMessageNotFound { .. } => ScopedErrorKind::NotFound,
        E::AuthorityUnavailable { .. } | E::NotSpaceMember { .. } => ScopedErrorKind::NotMember,
        E::NoChannelAccess { .. } => ScopedErrorKind::NoChannelAccess,
        E::ChannelCatchingUp { .. } => ScopedErrorKind::ChannelCatchingUp,
        E::RoomLockUnavailable
        | E::AuthorSequenceExhausted
        | E::GrantSequenceExhausted
        | E::InviteExpiryOverflow
        | E::OrderKeyBoundReached { .. }
        | E::UnknownChannelNeighbor { .. }
        | E::ChannelNeighborWrongBucket { .. }
        | E::Publication(_)
        | E::Canonical(_)
        | E::Frontier(_)
        | E::Crypto(_)
        | E::ChannelObjectCrypto(_)
        | E::Entropy(_)
        | E::Io(_)
        | E::Join(_)
        | E::SpaceAvatarCrypto(_)
        | E::SpaceAvatarNotDownloaded { .. }
        | E::CoverNotDownloaded { .. }
        | E::ImageMismatch { .. }
        | E::Signature(_)
        | E::GovernanceDraft(_) => ScopedErrorKind::Internal,
        E::Rejected(hub_app::ScopedRejectReason::SpaceFull) => ScopedErrorKind::SpaceFull,
        E::Rejected(hub_app::ScopedRejectReason::OwnershipOfferNotOwner) => {
            ScopedErrorKind::OwnershipOfferNotOwner
        }
        E::Rejected(hub_app::ScopedRejectReason::OwnershipOfferClosed) => {
            ScopedErrorKind::OwnershipOfferClosed
        }
        E::Rejected(hub_app::ScopedRejectReason::InvalidOwnershipOfferContext) => {
            ScopedErrorKind::OwnershipOfferSelf
        }
        E::Rejected(hub_app::ScopedRejectReason::SoundPermissionDenied) => {
            ScopedErrorKind::SoundPermissionDenied
        }
        E::Rejected(hub_app::ScopedRejectReason::OnboardingSelfRoleTooWide) => {
            ScopedErrorKind::OnboardingSelfRoleTooWide
        }
        E::Rejected(hub_app::ScopedRejectReason::ChannelCreationRate) => {
            ScopedErrorKind::ChannelCreationRate
        }
        E::Rejected(hub_app::ScopedRejectReason::ClockBeforeParent) => ScopedErrorKind::ClockBehind,
        E::SoundPackFull { .. } => ScopedErrorKind::SoundPackFull,
        E::SoundNotFound { .. } => ScopedErrorKind::SoundNotFound,
        E::SoundClip(error) => sound_clip_error_kind(*error),
        E::PollNotFound { .. } => ScopedErrorKind::PollNotFound,
        E::PollClosed { .. } => ScopedErrorKind::PollClosed,
        E::PollAlreadyEnded { .. } => ScopedErrorKind::PollAlreadyEnded,
        E::PollNotAuthor { .. } => ScopedErrorKind::PollNotAuthor,
        E::PollChoices { .. } | E::Poll(_) => ScopedErrorKind::PollInvalidChoices,
        E::PollOptionOutOfRange { .. } => ScopedErrorKind::PollOptionOutOfRange,
        E::PollMessageNotEditable { .. } => ScopedErrorKind::PollMessageNotEditable,
        E::Pending { .. } => ScopedErrorKind::Busy,
        E::Rejected(_)
        | E::InvalidChannelChatTarget
        | E::NotInVoiceChannel
        | E::AccountBanned { .. }
        | E::RoleAlreadyAssigned { .. }
        | E::AlreadyAdmin { .. }
        | E::MessageAlreadyDeleted { .. }
        | E::MessageHeldBack { .. }
        | E::StagedAttachmentsStale { .. } => ScopedErrorKind::Rejected,
        E::PinStore(_)
        | E::Store(_)
        | E::PeerGovernance(_)
        | E::Manifest(_)
        | E::Admission(_)
        | E::Durable(_)
        | E::ReadMarker(_)
        | E::Delivery(_)
        | E::MemberProfile(_)
        | E::Governance(_)
        | E::RoomAccountAuthority(_)
        | E::BlobStore(_)
        | E::PhysicalBlob(_)
        | E::AttachmentPermit(_)
        | E::ContentStaging(_)
        | E::SpaceDirectoryUnavailable
        | E::StoreReopened
        | E::RoomOrigin(_)
        | E::PendingLeave(_) => ScopedErrorKind::StorageUnavailable,
        E::AttachmentPreviewTooLarge { .. } => ScopedErrorKind::AttachmentPreviewTooLarge,
        E::AttachmentSourceChanged => ScopedErrorKind::AttachmentSourceChanged,
        E::ReplyTargetOutsideChannel { .. } => ScopedErrorKind::ReplyTargetOutsideChannel,
        E::InvalidBotCommand => ScopedErrorKind::InvalidBotCommand,
        E::InvalidBotInteraction | E::BotInteractionGone | E::BotCall(_) => {
            ScopedErrorKind::InvalidBotInteraction
        }
        E::YappHostNotABot => ScopedErrorKind::YappHostNotABot,
        E::NotABot => ScopedErrorKind::NotABot,
        E::InvalidBotMessage => ScopedErrorKind::InvalidInput,
        E::InvalidGif => ScopedErrorKind::InvalidInput,
        E::OnboardingInvalid => ScopedErrorKind::InvalidInput,
        E::OnboardingChanged => ScopedErrorKind::Rejected,
        E::InvalidSticker => ScopedErrorKind::StickerInvalid,
        E::StickerTooLarge => ScopedErrorKind::StickerTooLarge,
        E::ExpressionsFull { .. } => ScopedErrorKind::ExpressionsFull,
        E::ExpressionsPermission { .. } => ScopedErrorKind::ExpressionsPermission,
        E::ExpressionsNotEnabled { .. } => ScopedErrorKind::ExpressionsNotEnabled,
        E::ExpressionsUnavailable => ScopedErrorKind::ExpressionsUnavailable,
        E::PrunePinsExceeded { .. } => ScopedErrorKind::PrunePinsExceeded,
        E::WordFilterBlocked { .. } => ScopedErrorKind::WordFilterBlocked,
        E::SendPaced { .. } => ScopedErrorKind::SendPaced,
        E::SpaceLockedDown { .. } => ScopedErrorKind::SpaceLockedDown,
        E::TimedOut { .. } => ScopedErrorKind::TimedOut,
        E::NewcomerProbation { .. } => ScopedErrorKind::NewcomerProbation,
        E::VoiceCallFull { reason, .. } => voice_call_full_kind(*reason),
        E::KeysNeedUpdate { .. } => ScopedErrorKind::KeysNeedUpdate,
        E::KeyBundle(_) => ScopedErrorKind::Internal,
        E::LossBatchTooLarge { .. } => ScopedErrorKind::ChangeTooLarge,
        E::PendingSend(_) => ScopedErrorKind::StorageUnavailable,
        E::SendRequestMismatch => ScopedErrorKind::InvalidInput,
        E::Limit(_)
        | E::ControlShape(_)
        | E::Reaction(_)
        | E::TooManyAttachments { .. }
        | E::AttachmentFileSizeInvalid { .. }
        | E::AttachmentExportDestinationInvalid { .. }
        | E::SpaceAvatarImage(_)
        | E::NoCover { .. }
        | E::WordFilterEntriesExceeded { .. }
        | E::LinkPreviewDropped => ScopedErrorKind::InvalidInput,
    }
}

/// The error kind of a clip the soundboard's audio path refused: a duration out of bounds (the
/// trim asked of a source included) is too long, a source or clip over its byte bound too large,
/// and anything else a file the clip path cannot read.
pub(super) const fn sound_clip_error_kind(error: SoundClipError) -> ScopedErrorKind {
    match error {
        SoundClipError::Duration => ScopedErrorKind::SoundClipTooLong,
        SoundClipError::TooLarge => ScopedErrorKind::SoundClipTooLarge,
        SoundClipError::Empty
        | SoundClipError::SourceFormat
        | SoundClipError::Corrupt
        | SoundClipError::Silent
        | SoundClipError::Encode
        | SoundClipError::Decode
        | SoundClipError::Resample => ScopedErrorKind::SoundClipInvalid,
    }
}

/// The error kind of a voice call that refused this device for `reason`.
const fn voice_call_full_kind(reason: ScopedVoiceCallFull) -> ScopedErrorKind {
    match reason {
        ScopedVoiceCallFull::Participants => ScopedErrorKind::VoiceCallFull,
        ScopedVoiceCallFull::Capacity => ScopedErrorKind::VoiceCallFullCapacity,
        ScopedVoiceCallFull::NeedsUpdate => ScopedErrorKind::VoiceCallNeedsUpdate,
    }
}

pub(super) fn map_scoped_projection_error(error: ScopedProjectionError) -> DesktopStateError {
    let kind = match &error {
        ScopedProjectionError::Room(inner) => scoped_room_error_kind(inner),
        ScopedProjectionError::Publication(_) | ScopedProjectionError::MissingMessageIdentity => {
            ScopedErrorKind::Internal
        }
    };
    DesktopStateError::Scoped(kind)
}

fn map_scoped_read_marker_error(error: ScopedReadMarkerError) -> DesktopStateError {
    let kind = match &error {
        ScopedReadMarkerError::Room(inner) => scoped_room_error_kind(inner),
        ScopedReadMarkerError::Store(_) => ScopedErrorKind::StorageUnavailable,
        ScopedReadMarkerError::MessageNotFound { .. } => ScopedErrorKind::NotFound,
    };
    DesktopStateError::Scoped(kind)
}

/// Every [`ScopedInviteLinkError`] reached by parsing caller-supplied text
/// is a malformed-text shape (wrong prefix, bad encoding, checksum mismatch,
/// an unusable issuer endpoint hint, ...) and folds to `InvalidInput`; a
/// critical extension field this build does not know instead says the link
/// needs a newer app. `MissingEndpointHint` and `OutputTooLong` only occur
/// building a link from a ticket this device just issued and attached its own
/// hint to (ADR 0055 plan slice S17b), never from caller input, so they are
/// `Internal` -- the same split `scoped_space_settings.rs` gives the join
/// link's own `OutputTooLong`. `RoomIdMismatch` is reachable both ways but
/// only a tampered link can produce it, so it stays with the parse shapes.
pub(super) fn map_scoped_invite_link_error(error: ScopedInviteLinkError) -> DesktopStateError {
    use ScopedInviteLinkError as E;
    let kind = match error {
        E::NonAscii
        | E::InputTooLong
        | E::InvalidPrefix
        | E::InvalidEncoding
        | E::UnsupportedVersion
        | E::ChecksumMismatch
        | E::InvalidEndpointHint
        | E::InvalidDisplayHint
        | E::ExtensionTooLarge
        | E::InvalidDescriptor
        | E::RoomIdMismatch => ScopedErrorKind::InvalidInput,
        E::UnknownCriticalExtension { .. } => ScopedErrorKind::LinkNeedsNewerApp,
        E::MissingEndpointHint | E::OutputTooLong => ScopedErrorKind::Internal,
    };
    DesktopStateError::Scoped(kind)
}

/// This device's own dialable address could not be resolved for an invite
/// or join link it is about to share (ADR 0055 plan slice S17b): no network
/// configured, a supervisor that cannot start, or a running endpoint that
/// reports no address a link could carry (or more than one can hold). Every
/// case is `NetworkUnavailable` -- this device has nothing an invitee could
/// dial, which bringing its network up fixes and no change of input would --
/// the bucket the desktop already gives every other scoped network failure.
pub(super) fn map_scoped_endpoint_hint_network_error(
    error: DesktopScopedEndpointHintNetworkError,
) -> DesktopStateError {
    use DesktopScopedEndpointHintNetworkError as E;
    let kind = match &error {
        E::Unconfigured
        | E::Supervisor(_)
        | E::Hint(
            ScopedEndpointHintError::NoAddress
            | ScopedEndpointHintError::Limit(_)
            | ScopedEndpointHintError::Malformed
            | ScopedEndpointHintError::Undialable,
        ) => ScopedErrorKind::NetworkUnavailable,
    };
    DesktopStateError::Scoped(kind)
}

fn map_scoped_invite_redemption_network_error(
    error: DesktopScopedInviteRedemptionNetworkError,
) -> DesktopStateError {
    use DesktopScopedInviteRedemptionNetworkError as E;
    let kind = match &error {
        E::Unconfigured | E::Supervisor(_) => ScopedErrorKind::NetworkUnavailable,
        E::Redemption(inner) => scoped_invite_redemption_error_kind(inner),
    };
    DesktopStateError::Scoped(kind)
}

fn scoped_invite_redemption_error_kind(error: &ScopedInviteRedemptionError) -> ScopedErrorKind {
    use ScopedInviteRedemptionError as E;
    if error.is_refusal() {
        return ScopedErrorKind::Rejected;
    }
    match error {
        E::JoinRefused(_) if error.is_transient() => ScopedErrorKind::NetworkUnavailable,
        E::SpaceLimitReached { .. } => ScopedErrorKind::SpaceLimitReached,
        E::ActionAdmissionUnavailable => ScopedErrorKind::ActionChanged,
        E::DialFailed(hub_net::ScopedLinkError::PeerLacksProtocol(_)) => {
            ScopedErrorKind::PeerNeedsUpdate
        }
        E::NoEndpointHint
        | E::DialFailed(_)
        | E::HandshakeFailed(_)
        | E::TimedOut
        | E::RuntimeShuttingDown => ScopedErrorKind::NetworkUnavailable,
        E::InvalidEndpointHint(_) => ScopedErrorKind::InvalidInput,
        E::IssuerMismatch | E::IssuerBlocked | E::JoinRefused(_) => ScopedErrorKind::Rejected,
        E::ClockUnavailable => ScopedErrorKind::Internal,
    }
}

/// The channels a new Space starts with, in creation order (plan slice T15,
/// owner 2026-09-29): a text channel and a voice channel, open to every
/// member. The names are the same in every language.
const DEFAULT_CHANNELS: [(&str, ScopedChannelType); 2] = [
    ("general-chat", ScopedChannelType::Text),
    ("general-voice", ScopedChannelType::Voice),
];

impl DesktopState {
    /// ADR 0055 plan slice S7b1a.
    pub async fn scoped_list_spaces(&self) -> Result<ScopedSpaceListResponse, DesktopStateError> {
        let mut trace = CommandTrace::start("list_spaces");
        let _operation = self.operations.read().await;
        trace.locked();
        self.ready_account()?;
        let rooms = self.app.scoped_rooms();
        let (spaces, syncing) = hub_app::run_store_work(|| {
            (
                rooms.list_spaces().map_err(map_scoped_projection_error),
                // ADR 0055 plan slice S37f: a directory this device cannot read
                // shows no placeholder rather than failing the whole list.
                rooms.syncing_spaces().unwrap_or_default(),
            )
        });
        let spaces = spaces?;
        let directory_overflow = rooms.space_directory_overflow().unwrap_or(0);
        let now = now_ms();
        let fetching: Vec<RoomId> = syncing.iter().map(|space| space.room_id).collect();
        let facts = self.syncing_spaces.observe(
            &fetching,
            spaces
                .iter()
                .filter(|space| space.is_member)
                .map(|space| space.room_id),
            now,
        );
        Ok(ScopedSpaceListResponse {
            spaces: spaces.into_iter().map(scoped_space_summary_dto).collect(),
            syncing: syncing
                .into_iter()
                .zip(facts)
                .map(|(space, facts)| scoped_syncing_space_dto(space, facts, now))
                .collect(),
            directory_overflow,
        })
    }

    /// 0.0.1 test #75: tries `space_id`, a Space this device is still
    /// fetching, again now (`ScopedRoomUseCases::retry_syncing_space`).
    pub async fn scoped_retry_syncing_space(
        &self,
        space_id: String,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .retry_syncing_space(room_id)
            .map_err(map_scoped_room_error)
    }

    /// 0.0.1 tests #75 and #185: leaves `space_id`, a Space this device is
    /// still fetching (`ScopedRoomUseCases::leave_syncing_space`), at once or
    /// as soon as its state arrives; a Space here is left through
    /// `scoped_leave_space` instead.
    pub async fn scoped_remove_syncing_space(
        &self,
        space_id: String,
    ) -> Result<ScopedSyncingSpaceLeaveResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let outcome = self
            .app
            .scoped_rooms()
            .leave_syncing_space(device.signing_device(), room_id, now)
            .map_err(map_scoped_room_error)?;
        self.syncing_spaces.forget(room_id);
        Ok(ScopedSyncingSpaceLeaveResponse {
            outcome: match outcome {
                ScopedLeaveOutcome::Left => "left",
                ScopedLeaveOutcome::Pending => "pending",
            },
        })
    }

    /// ADR 0055 plan slice S7b1a: the Space alone, with no channel in it. The
    /// create-Space command makes its Space through
    /// [`Self::scoped_create_space_with_default_channels`]; only tests and the swarm harness make one.
    #[cfg(any(test, feature = "swarm-hooks"))]
    pub async fn scoped_create_space(
        &self,
        name: String,
    ) -> Result<ScopedCreateSpaceResponse, DesktopStateError> {
        self.create_space_with_channels(name, "invite_only".to_owned(), &[])
            .await
    }

    /// Create the Space with its policy before attempting the starter channels.
    async fn create_space_with_channels(
        &self,
        name: String,
        join_policy: String,
        channels: &[(&str, ScopedChannelType)],
    ) -> Result<ScopedCreateSpaceResponse, DesktopStateError> {
        let policy = super::scoped_space_settings::parse_join_policy_wire_string(&join_policy)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().create_space_with_policy(
            device.signing_device(),
            &name,
            policy,
            now,
        );
        let created = result.map_err(map_scoped_room_error)?;
        let space_id = encode_id(created.room_id.as_bytes());
        let default_channels_error =
            parse_scoped_channel_access_choice(&ScopedChannelAccessChoice::Open)
                .and_then(|access| {
                    self.author_channels_in_order(&device, created.room_id, &access, channels)
                })
                .err()
                .map(CommandError::from);
        Ok(ScopedCreateSpaceResponse {
            space_id,
            genesis_operation_id: encode_id(created.genesis_operation_id.as_bytes()),
            default_channels_error,
        })
    }

    /// Plan slice T15: the Space, then the channels every new Space starts
    /// with ([`DEFAULT_CHANNELS`]) right after it, so every client gets the
    /// same result. A channel that cannot be made never fails the command:
    /// the Space stays, so do the channels made before it, and the response
    /// names the failure, for the user to add the rest by hand.
    pub async fn scoped_create_space_with_default_channels(
        &self,
        name: String,
        join_policy: String,
    ) -> Result<ScopedCreateSpaceResponse, DesktopStateError> {
        self.create_space_with_channels(name, join_policy, &DEFAULT_CHANNELS)
            .await
    }

    /// ADR 0055 plan slice S7b1a.
    pub async fn scoped_space_channels(
        &self,
        space_id: String,
    ) -> Result<ScopedSpaceChannelsResponse, DesktopStateError> {
        let mut trace = CommandTrace::start("space_channels");
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.read().await;
        trace.locked();
        self.ready_account()?;
        let scoped = self.app.scoped_rooms();
        let (channels, categories) = hub_app::run_store_work(|| {
            (
                scoped
                    .channels(room_id)
                    .map_err(map_scoped_projection_error),
                scoped
                    .categories(room_id)
                    .map_err(map_scoped_projection_error),
            )
        });
        let channels = channels?;
        let categories = categories?;
        Ok(ScopedSpaceChannelsResponse {
            channels: channels
                .into_iter()
                .map(scoped_channel_summary_dto)
                .collect(),
            categories: categories
                .into_iter()
                .map(scoped_category_summary_dto)
                .collect(),
        })
    }

    /// Creates the text channel with the access list `access` states --
    /// open, private or announcement, beside the creator's own read-write
    /// grant -- and opens this device's writer lane so it can post at once
    /// (ADR 0055 plan slices S7b1a and S36c; see `scoped_channel_access.rs`'s
    /// own doc). `icon`, an icon id of the app's built-in set shown before
    /// its name (test round 1, T10), is optional; one that is no kebab-case
    /// ASCII id within its bound is `scoped_invalid_input`.
    pub async fn scoped_create_channel(
        &self,
        space_id: String,
        name: String,
        access: ScopedChannelAccessChoice,
        icon: Option<String>,
    ) -> Result<ScopedCreateChannelResponse, DesktopStateError> {
        self.create_scoped_channel(space_id, name, access, icon, ScopedChannelType::Text)
            .await
    }

    /// Creates the voice channel with the access list `access` states and
    /// `icon`, by the same rules as [`Self::scoped_create_channel`] (plan
    /// slice V9). A voice channel carries no messages, so no writer lane is
    /// opened.
    pub async fn scoped_create_voice_channel(
        &self,
        space_id: String,
        name: String,
        access: ScopedChannelAccessChoice,
        icon: Option<String>,
    ) -> Result<ScopedCreateChannelResponse, DesktopStateError> {
        self.create_scoped_channel(space_id, name, access, icon, ScopedChannelType::Voice)
            .await
    }

    /// Webxdc S6: creates an app room (channel type 3) with the access list
    /// `access` states and `icon`, by the same rules as
    /// [`Self::scoped_create_channel`]. Its writer lanes carry the room's app
    /// updates and the published bundles, so a lane is opened as for text.
    pub async fn scoped_create_app_channel(
        &self,
        space_id: String,
        name: String,
        access: ScopedChannelAccessChoice,
        icon: Option<String>,
    ) -> Result<ScopedCreateChannelResponse, DesktopStateError> {
        self.create_scoped_channel(space_id, name, access, icon, ScopedChannelType::App)
            .await
    }

    /// Creates a forum channel (docs/design/threads.md) by the same rules as
    /// [`Self::scoped_create_channel`]: its posts are threads in its own
    /// writer lanes.
    pub async fn scoped_create_forum_channel(
        &self,
        space_id: String,
        name: String,
        access: ScopedChannelAccessChoice,
        icon: Option<String>,
    ) -> Result<ScopedCreateChannelResponse, DesktopStateError> {
        self.create_scoped_channel(space_id, name, access, icon, ScopedChannelType::Forum)
            .await
    }

    /// Keeps `scoped_roles.rs`'s order: input parsed first, the clock read
    /// under the lock the commit runs under.
    async fn create_scoped_channel(
        &self,
        space_id: String,
        name: String,
        access: ScopedChannelAccessChoice,
        icon: Option<String>,
        channel_type: ScopedChannelType,
    ) -> Result<ScopedCreateChannelResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let access = parse_scoped_channel_access_choice(&access)?;
        let icon = icon.map(parse_scoped_icon_id).transpose()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let icon = icon.as_ref().map(RoomIconId::as_str);
        let channel_id = self
            .author_scoped_channel(
                &device,
                room_id,
                &name,
                icon,
                &access,
                channel_type,
                now_ms(),
            )
            .map_err(map_scoped_room_error)?;
        Ok(ScopedCreateChannelResponse {
            channel_id: encode_id(channel_id.as_bytes()),
        })
    }

    /// Authors `channels`, stopping at the first that fails. Every new
    /// channel lands at the end of the uncategorised channels (hub-app's
    /// `create_channel_of_type`), so the Space lists them in the order they
    /// were made.
    fn author_channels_in_order(
        &self,
        device: &UnlockedLocalDevice,
        room_id: RoomId,
        access: &[(RoomChannelAccessGrantee, RoomChannelAccessMode)],
        channels: &[(&str, ScopedChannelType)],
    ) -> Result<(), DesktopStateError> {
        for &(name, channel_type) in channels {
            self.author_scoped_channel(device, room_id, name, None, access, channel_type, now_ms())
                .map_err(map_scoped_room_error)?;
        }
        Ok(())
    }

    /// One channel of `channel_type`, shown with `icon`, with the access list
    /// `access` states beside the creator's own grant; for a text channel,
    /// also this device's writer lane, so it can post at once. The device is
    /// unlocked and `self.operations` is held.
    #[allow(clippy::too_many_arguments)]
    fn author_scoped_channel(
        &self,
        device: &UnlockedLocalDevice,
        room_id: RoomId,
        name: &str,
        icon: Option<&str>,
        access: &[(RoomChannelAccessGrantee, RoomChannelAccessMode)],
        channel_type: ScopedChannelType,
        now: u64,
    ) -> Result<RoomChannelId, ScopedRoomError> {
        let scoped = self.app.scoped_rooms();
        let signing = device.signing_device();
        let (kind, writes) = match channel_type {
            ScopedChannelType::Text => (RoomChannelType::TEXT, true),
            ScopedChannelType::Voice => (RoomChannelType::VOICE, false),
            ScopedChannelType::App => (RoomChannelType::APP, true),
            ScopedChannelType::Forum => (RoomChannelType::FORUM, true),
        };
        let channel_id =
            scoped.create_channel_of_type(signing, room_id, name, kind, icon, access, now)?;
        if writes {
            scoped.ensure_writer_lane(signing, room_id, channel_id, now)?;
        }
        Ok(channel_id)
    }

    /// Reads decrypt with this device's key material, so this also unlocks
    /// the device (ADR 0055 plan slice S7b1a).
    pub async fn scoped_channel_messages(
        &self,
        space_id: String,
        channel_id: String,
        before: Option<String>,
        limit: usize,
    ) -> Result<ScopedMessagePageResponse, DesktopStateError> {
        self.channel_page(space_id, channel_id, before, None, limit)
            .await
    }

    /// B5/P2: only the messages newer than `after` (a page's `afterCursor`), with `gap` set when
    /// more than `limit` are newer or the channel changed at or below the cursor (an edit,
    /// delete, reaction, pin, unpin, approval, late arrival, or a message becoming readable when
    /// its key arrives) and the reader should load the newest page instead. Unlocks the device,
    /// as a page read does.
    ///
    /// S9: the channel's other view changes come through their own invalidations, not this
    /// counter: a message a word filter holds (`blockedAuthor`), a delivery tick that changes a
    /// pending attachment's state, and an attachment reference rename. The reader reloads those
    /// from the invalidation they carry.
    pub async fn scoped_channel_messages_after(
        &self,
        space_id: String,
        channel_id: String,
        after: String,
        limit: usize,
    ) -> Result<ScopedMessagePageResponse, DesktopStateError> {
        self.channel_page(space_id, channel_id, None, Some(after), limit)
            .await
    }

    async fn channel_page(
        &self,
        space_id: String,
        channel_id: String,
        before: Option<String>,
        after: Option<String>,
        limit: usize,
    ) -> Result<ScopedMessagePageResponse, DesktopStateError> {
        let mut trace = CommandTrace::start("channel_messages");
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let locked = self.chat_lock_blocks(hub_store::ChatLockTarget::room(room_id));
        let before = before
            .as_deref()
            .map(parse_scoped_message_cursor)
            .transpose()?;
        let after = after
            .as_deref()
            .map(parse_scoped_message_after_cursor)
            .transpose()?;

        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        trace.unlocked();
        let _operation = self.operations.read().await;
        trace.locked();
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        // R-DESK-1: a page reads and decrypts channel history on the store.
        let result = hub_app::run_store_work(|| match after {
            Some(after) => self.app.scoped_rooms().messages_after(
                device.signing_device(),
                room_id,
                channel_id,
                after,
                limit,
            ),
            None => self
                .app
                .scoped_rooms()
                .messages(
                    device.signing_device(),
                    room_id,
                    channel_id,
                    ScopedMessagePageRequest { before, limit },
                )
                .map(Some),
        });
        device.lock();
        let Some(page) = result.map_err(map_scoped_projection_error)? else {
            return Ok(ScopedMessagePageResponse {
                messages: Vec::new(),
                next_cursor: None,
                locked,
                after_cursor: None,
                gap: true,
            });
        };
        if let Some(newest) = page.messages.first() {
            trace.operation(newest.create_operation_id.as_bytes());
        }
        Ok(ScopedMessagePageResponse::from_page(
            self, room_id, channel_id, page, locked,
        ))
    }

    /// The page of `channel_id` that holds the message `create_operation_id`
    /// creates (test round 1, T20), for jumping to a replied-to message that
    /// is not loaded yet (`hub_app::ScopedRoomUseCases::messages_around`).
    /// `scoped_not_found` when the local account's history of the channel
    /// shows no such message here. Unlocks the device, as a page read does.
    pub async fn scoped_channel_messages_around(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        limit: usize,
    ) -> Result<ScopedMessagesAroundResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let create_operation_id = parse_scoped_operation_id(&create_operation_id)?;
        let locked = self.chat_lock_blocks(hub_store::ChatLockTarget::room(room_id));
        let device = self
            .bind_device_for_read(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().messages_around(
                device.signing_device(),
                room_id,
                channel_id,
                create_operation_id,
                limit,
            )
        });
        let around = result
            .map_err(map_scoped_projection_error)?
            .ok_or(DesktopStateError::Scoped(ScopedErrorKind::NotFound))?;
        Ok(ScopedMessagesAroundResponse {
            messages: around
                .page
                .messages
                .into_iter()
                .map(|message| {
                    if locked {
                        let plain_mention = self
                            .app
                            .scoped_rooms()
                            .message_mentions_reader(
                                room_id,
                                channel_id,
                                message.created_at_ms,
                                message.create_operation_id,
                            )
                            .unwrap_or(false);
                        scoped_message_locked_dto(message, plain_mention)
                    } else {
                        scoped_message_dto(message)
                    }
                })
                .collect(),
            next_cursor: around.page.next_cursor.map(encode_scoped_message_cursor),
            has_newer: around.has_newer,
            locked,
        })
    }

    /// Ensures the writer lane first (ADR 0055 plan slice S7b1a), and ends
    /// this device's typing in the channel once sent (plan slice S45c).
    #[cfg(test)]
    pub async fn scoped_send_message(
        &self,
        space_id: String,
        channel_id: String,
        text: String,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        self.scoped_send_text(space_id, channel_id, text, None, Vec::new(), None)
            .await
    }

    /// [`Self::scoped_send_message`] for a reply to the message the create
    /// operation `reply_to` creates in the same channel (test round 1, T20):
    /// `scoped_reply_target_outside_channel` for a target this device holds
    /// in another channel.
    #[cfg(test)]
    pub async fn scoped_send_reply(
        &self,
        space_id: String,
        channel_id: String,
        text: String,
        reply_to: String,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        self.scoped_send_text(space_id, channel_id, text, Some(reply_to), Vec::new(), None)
            .await
    }

    /// [`Self::scoped_send_message`], a reply when `reply_to` names one, whose
    /// `mentions` -- the accounts the mention picker picked -- are each told
    /// of the message, best effort (P-PRESENCE-SCALE D4,
    /// `ScopedRoomUseCases::notify_mentions`).
    #[cfg(any(test, feature = "swarm-hooks"))]
    pub async fn scoped_send_text(
        &self,
        space_id: String,
        channel_id: String,
        text: String,
        reply_to: Option<String>,
        mentions: Vec<String>,
        references: Option<Vec<ScopedTextReferenceInput>>,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        self.scoped_send_text_for_request(
            space_id, channel_id, text, reply_to, None, mentions, references, None,
        )
        .await
    }

    /// Sends text for the send request `request_id` of this
    /// device's user, when given (FE-02): the commit drops the request's
    /// unsent row and keeps the message as its receipt in one write, and a
    /// request that committed already answers with its message and commits
    /// nothing (`ScopedRoomUseCases::send_text_completing_send`).
    #[allow(clippy::too_many_arguments)]
    pub async fn scoped_send_text_for_request(
        &self,
        space_id: String,
        channel_id: String,
        text: String,
        reply_to: Option<String>,
        thread: Option<String>,
        mentions: Vec<String>,
        references: Option<Vec<ScopedTextReferenceInput>>,
        request_id: Option<String>,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        let mut trace = CommandTrace::start("send_message");
        let thread = thread
            .as_deref()
            .map(parse_scoped_operation_id)
            .transpose()?;
        let refs = text_refs_from_input(&text, references.as_deref());
        let request_id = request_id
            .as_deref()
            .map(super::pending_sends::parse_send_request_id)
            .transpose()?;
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let reply_to = reply_to
            .as_deref()
            .map(parse_scoped_operation_id)
            .transpose()?;
        let mentions = parse_scoped_mentions(&mentions)?;
        // A link preview (`state/link_previews.rs`), built through a mailbox host, never the
        // site. One with a thumbnail goes as a message with that one file.
        let preview = self.outgoing_link_preview(&text).await;
        if let Some(hub_app::OutgoingLinkPreview {
            preview,
            thumbnail: Some(thumbnail),
        }) = &preview
            && let Some(sent) = self
                .scoped_send_text_with_link_thumbnail(
                    room_id,
                    channel_id,
                    &text,
                    &refs,
                    reply_to,
                    thread,
                    &mentions,
                    request_id,
                    preview,
                    thumbnail.clone(),
                )
                .await
        {
            return sent;
        }
        let preview = preview.map(|outgoing| outgoing.preview);
        let preview = preview.as_ref();
        let now = now_ms();
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        trace.unlocked();
        let _operation = self.operations.write().await;
        trace.locked();
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        // Code review P5 #5: the store write hands the worker's other tasks on.
        let result = hub_app::run_store_work(|| {
            let scoped = self.app.scoped_rooms();
            let signing = device.signing_device();
            // A request's send tells its mentions itself, and only when it
            // authored the message: a receipt's answer tells nobody again.
            // LOW-2: it reads its receipt before it opens the writer lane, so
            // a retry of one that committed answers with its message.
            if let Some(request_id) = request_id {
                return scoped
                    .send_text_completing_send(
                        signing, room_id, channel_id, &text, &refs, reply_to, thread, &mentions,
                        request_id, now, preview,
                    )
                    .map(|done| (done.sent, true));
            }
            scoped.refuse_unsendable_text(room_id, &text)?;
            scoped.ensure_writer_lane(signing, room_id, channel_id, now)?;
            if let Some(thread) = thread {
                return scoped
                    .send_thread_text(
                        signing, room_id, channel_id, &text, &refs, reply_to, thread, now, preview,
                    )
                    .map(|sent| (sent, false));
            }
            match reply_to {
                Some(target) => scoped
                    .send_reply_with_refs(
                        signing, room_id, channel_id, &text, &refs, target, now, preview,
                    )
                    .map(|sent| (sent, false)),
                None => scoped
                    .send_text_with_refs(signing, room_id, channel_id, &text, &refs, now, preview)
                    .map(|sent| (sent, false)),
            }
        });
        device.lock();
        let (sent, mentions_told) = result.map_err(map_scoped_room_error)?;
        trace.operation(sent.operation_id.as_bytes());
        // Plan slice S45c: sending ends this device's typing there, best
        // effort.
        let _ = self
            .app
            .scoped_rooms()
            .set_typing(room_id, channel_id, false);
        if !mentions_told {
            self.notify_scoped_mentions(room_id, channel_id, sent.operation_id, &mentions);
        }
        Ok(ScopedMessageSentResponse {
            message_id: encode_id(sent.message_id.as_bytes()),
            operation_id: encode_id(sent.operation_id.as_bytes()),
        })
    }

    /// Sends `text` with its link preview, the preview's thumbnail the message's one file
    /// (`hub_app::ScopedRoomUseCases::send_text_with_link_thumbnail`), completing the send
    /// request `request_id` when given. `None` when the file could not be staged or the message
    /// committed (no content storage, no attach right, a full Space...): the caller then sends
    /// the text with the preview's text alone, as nothing was committed.
    #[allow(clippy::too_many_arguments)]
    async fn scoped_send_text_with_link_thumbnail(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        refs: &[hub_core::channel_message_payload::TextRef],
        reply_to: Option<RoomOperationId>,
        thread: Option<RoomOperationId>,
        mentions: &[AccountId],
        request_id: Option<hub_store::SendRequestId>,
        preview: &hub_core::link_preview::LinkPreview,
        thumbnail: Vec<u8>,
    ) -> Option<Result<ScopedMessageSentResponse, DesktopStateError>> {
        let _content_operation = self.app.begin_content_operation().ok()?;
        let blobs = self.content_blobs.lock().await.as_ref().cloned()?;
        let (device, _binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
            .ok()?;
        let result = self
            .app
            .scoped_rooms()
            .send_text_with_link_thumbnail(
                device.signing_device(),
                &blobs,
                room_id,
                channel_id,
                text,
                refs,
                reply_to,
                thread,
                request_id,
                preview,
                thumbnail,
                now_ms(),
            )
            .await;
        device.lock();
        let done = result.ok()?;
        let _ = self
            .app
            .scoped_rooms()
            .set_typing(room_id, channel_id, false);
        if done.authored {
            self.notify_scoped_mentions(room_id, channel_id, done.sent.operation_id, mentions);
        }
        Some(Ok(ScopedMessageSentResponse {
            message_id: encode_id(done.sent.message_id.as_bytes()),
            operation_id: encode_id(done.sent.operation_id.as_bytes()),
        }))
    }

    /// Sends `text` forwarded from another chat as a new message of this account in
    /// `channel_id` (the message menu's Forward): labelled forwarded, display only, with no
    /// reply, thread, mention or reference. Every check a normal send meets applies.
    pub async fn scoped_forward_text(
        &self,
        space_id: String,
        channel_id: String,
        text: String,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            let scoped = self.app.scoped_rooms();
            let signing = device.signing_device();
            scoped.refuse_unsendable_text(room_id, &text)?;
            scoped.ensure_writer_lane(signing, room_id, channel_id, now)?;
            scoped.send_forwarded_text(signing, room_id, channel_id, &text, now)
        });
        let sent = result.map_err(map_scoped_room_error)?;
        Ok(ScopedMessageSentResponse {
            message_id: encode_id(sent.message_id.as_bytes()),
            operation_id: encode_id(sent.operation_id.as_bytes()),
        })
    }

    /// Sends one GIPHY GIF reference as its own Space message, answering the
    /// create operation `reply_to` when given. The reference is validated
    /// before anything is signed; a failure is `gif_invalid`.
    pub async fn scoped_send_gif(
        &self,
        space_id: String,
        channel_id: String,
        gif: super::GifInput,
        reply_to: Option<String>,
        thread: Option<String>,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let thread = thread
            .as_deref()
            .map(parse_scoped_operation_id)
            .transpose()?;
        let reply_to = reply_to
            .as_deref()
            .map(parse_scoped_operation_id)
            .transpose()?;
        let gif = gif.into_gif()?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            let scoped = self.app.scoped_rooms();
            let signing = device.signing_device();
            scoped.ensure_writer_lane(signing, room_id, channel_id, now)?;
            scoped.send_gif(signing, room_id, channel_id, gif, reply_to, thread, now)
        });
        let sent = result.map_err(map_scoped_room_error)?;
        let _ = self
            .app
            .scoped_rooms()
            .set_typing(room_id, channel_id, false);
        Ok(ScopedMessageSentResponse {
            message_id: encode_id(sent.message_id.as_bytes()),
            operation_id: encode_id(sent.operation_id.as_bytes()),
        })
    }

    /// ADR 0055 plan slice S7b1a.
    pub async fn scoped_edit_message(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        text: String,
        references: Option<Vec<ScopedTextReferenceInput>>,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let create_operation_id = parse_scoped_operation_id(&create_operation_id)?;
        let refs = text_refs_from_input(&text, references.as_deref());
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().edit_text(
                device.signing_device(),
                room_id,
                channel_id,
                create_operation_id,
                &text,
                &refs,
                now,
            )
        });
        let sent = result.map_err(map_scoped_room_error)?;
        Ok(ScopedMessageSentResponse {
            message_id: encode_id(sent.message_id.as_bytes()),
            operation_id: encode_id(sent.operation_id.as_bytes()),
        })
    }

    /// ADR 0055 plan slice S7b1a.
    pub async fn scoped_delete_message(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
    ) -> Result<ScopedDeleteMessageResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let create_operation_id = parse_scoped_operation_id(&create_operation_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().delete_message(
                device.signing_device(),
                room_id,
                channel_id,
                create_operation_id,
                now,
            )
        });
        let tombstone_operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedDeleteMessageResponse {
            operation_id: encode_id(tombstone_operation_id.as_bytes()),
        })
    }

    /// Local authority only: includes own-account admitted-message read advances.
    pub async fn scoped_channel_read_marker(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<Option<String>, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        self.read_ready(|| {
            self.read_scoped_channel_marker(room_id, channel_id)
                .map(|cursor| cursor.map(encode_scoped_message_cursor))
        })
        .await
    }

    fn read_scoped_channel_marker(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<Option<ScopedMessageCursor>, DesktopStateError> {
        #[cfg(test)]
        if FAILED_NOTICE_MARKER_ROOM
            .with(|pending| pending.get() == Some(room_id) && pending.take().is_some())
        {
            return Err(DesktopStateError::StateUnavailable);
        }
        self.app
            .scoped_rooms()
            .channel_read_marker(room_id, channel_id)
            .map_err(map_scoped_read_marker_error)
    }

    #[cfg(test)]
    pub(crate) fn fail_next_notice_marker_read_for_test(room: RoomId) {
        FAILED_NOTICE_MARKER_ROOM.with(|pending| pending.set(Some(room)));
    }

    pub(crate) fn background_notice_identity(
        &self,
        account_id: AccountId,
    ) -> Option<LocalIdentity> {
        match self.ready_account().ok()? {
            StartupAccount::Ready(identity)
                if identity.account_id() == account_id
                    && !self
                        .shutting_down
                        .load(std::sync::atomic::Ordering::Acquire) =>
            {
                Some(identity)
            }
            _ => None,
        }
    }

    /// Read the active runtime's marker again after opening the channel page. The synchronous
    /// consumer posts under the same operation guard that checks the account and device generation.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) async fn with_background_channel_page(
        &self,
        account: AccountId,
        room: RoomId,
        channel: RoomChannelId,
        limit: usize,
        consume: impl FnOnce(ScopedMessagePageResponse, Option<RoomScopedReadMarkerPosition>, bool),
    ) -> Result<(), DesktopStateError> {
        let (identity, before) = self
            .read_ready(|| {
                let identity = self
                    .background_notice_identity(account)
                    .ok_or_else(scoped_stale_binding)?;
                let marker = self.read_scoped_channel_marker(room, channel)?;
                Ok((identity, marker.map(read_marker_position)))
            })
            .await?;
        let page = self
            .scoped_channel_messages(
                encode_id(room.as_bytes()),
                encode_id(channel.as_bytes()),
                None,
                limit,
            )
            .await?;
        let _operation = self.operations.read().await;
        if self.background_notice_identity(account) != Some(identity) {
            return Err(scoped_stale_binding());
        }
        let marker = hub_app::run_store_work(|| self.read_scoped_channel_marker(room, channel))?
            .map(read_marker_position);
        if marker < before {
            return Err(scoped_stale_binding());
        }
        let locked = page.locked || self.chat_lock_is_locked(ChatLockTarget::room(room));
        consume(page, marker, locked);
        Ok(())
    }

    /// The local read marker is per-device and unsigned, so this never
    /// unlocks the device (ADR 0055 plan slice S7b1a).
    pub async fn scoped_mark_channel_read(
        &self,
        space_id: String,
        channel_id: String,
        operation_id: String,
    ) -> Result<ScopedMarkChannelReadResponse, DesktopStateError> {
        let mut trace = CommandTrace::start("mark_channel_read");
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let operation_id = parse_scoped_operation_id(&operation_id)?;
        trace.operation(operation_id.as_bytes());
        let _operation = self.operations.write().await;
        trace.locked();
        self.ready_account()?;
        hub_app::run_store_work(|| {
            self.app
                .scoped_rooms()
                .mark_channel_read(room_id, channel_id, operation_id)
        })
        .map_err(map_scoped_read_marker_error)?;
        Ok(ScopedMarkChannelReadResponse {
            space_id: encode_id(room_id.as_bytes()),
            channel_id: encode_id(channel_id.as_bytes()),
        })
    }

    /// #217: "Mark all as read" for a Space: every accessible channel through its newest
    /// held message, in one local write. Local and unsigned, like a channel read.
    pub async fn scoped_mark_space_read(
        &self,
        space_id: String,
    ) -> Result<ScopedMarkSpaceReadResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let reads = self
            .write_ready(|| {
                self.app
                    .scoped_rooms()
                    .mark_space_read(room_id)
                    .map_err(map_scoped_read_marker_error)
            })
            .await?;
        Ok(ScopedMarkSpaceReadResponse {
            space_id: encode_id(room_id.as_bytes()),
            channel_ids: reads
                .into_iter()
                .map(|(channel_id, _)| encode_id(channel_id.as_bytes()))
                .collect(),
        })
    }

    /// The S17 link text plus the invite operation id (ADR 0055 plan slice
    /// S7b1a). ADR 0055 plan slice S17b: the link carries this device's own
    /// dialable address -- its running endpoint's id, direct addresses and
    /// relay URLs, resolved through the network (started first if it is not
    /// running) -- since `invite` itself reads no network and attaches
    /// none. The address is resolved before the device is unlocked or
    /// anything is signed, so a device with no shareable address is refused
    /// `scoped_network_unavailable` with no invite authored. Never holds
    /// `self.operations` across the network call, matching
    /// `scoped_redeem_invite_link`.
    pub async fn scoped_create_invite_link(
        &self,
        space_id: String,
        target_account_id: String,
    ) -> Result<ScopedInviteLinkResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let target_account_id = parse_scoped_account_id(&target_account_id)?;
        {
            let _operation = self.operations.write().await;
            self.ready_account()?;
        }
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let mut network = self.network.lock().await;
        let (issuer_endpoint_hint, display_hint) = network
            .scoped_link_hints(Arc::clone(&self.app), room_id)
            .await
            .map_err(map_scoped_endpoint_hint_network_error)?;
        drop(network);
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().invite(
            device.signing_device(),
            room_id,
            target_account_id,
            now,
        );
        let ticket = result.map_err(map_scoped_room_error)?;
        let invite_operation_id = ticket.invite_operation.unsigned.operation_id;
        let link_text = ScopedInviteLink::from_ticket(ScopedInviteTicket {
            issuer_endpoint_hint: Some(issuer_endpoint_hint),
            ..ticket
        })
        .and_then(|link| link.with_display_hint(display_hint))
        .and_then(ScopedInviteLink::into_text)
        .map_err(map_scoped_invite_link_error)?;
        Ok(ScopedInviteLinkResponse {
            link_text,
            invite_operation_id: encode_id(invite_operation_id.as_bytes()),
        })
    }

    /// ADR 0055 plan slice S7b1a.
    pub async fn scoped_cancel_invite(
        &self,
        space_id: String,
        invite_operation_id: String,
    ) -> Result<ScopedCancelInviteResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let invite_operation_id = parse_scoped_operation_id(&invite_operation_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().cancel_invite(
            device.signing_device(),
            room_id,
            invite_operation_id,
            now,
        );
        let cancellation_operation_id = result.map_err(map_scoped_room_error)?;
        // The bound device holds `self.operations`, which retiring the code takes again:
        // held across it, the cancel never ended (and every later command waited for it).
        drop(device);
        // Plan slice FF1: a code of the cancelled invite is no longer
        // republished, and is retired at once.
        if let Err(error) = self
            .app
            .short_codes()
            .forget_invite(room_id, invite_operation_id)
        {
            tracing::warn!(
                ?error,
                "the cancelled invite's short code was not forgotten"
            );
        }
        self.retire_forgotten_codes().await;
        Ok(ScopedCancelInviteResponse {
            cancellation_operation_id: encode_id(cancellation_operation_id.as_bytes()),
        })
    }

    /// Redeems an out-of-band scoped invite link over the network, returning
    /// the joined Space's id (ADR 0055 plan slice S7b1a). Never holds
    /// `self.operations` across the network call.
    pub async fn scoped_redeem_invite_link(
        &self,
        link_text: String,
    ) -> Result<ScopedRedeemInviteLinkResponse, DesktopStateError> {
        let ticket = ScopedInviteLink::parse(&link_text)
            .map(ScopedInviteLink::into_ticket)
            .map_err(map_scoped_invite_link_error)?;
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
                DesktopScopedInviteRedemptionNetworkError::Unconfigured,
            )
            .await
            .map_err(map_scoped_invite_redemption_network_error)?;
        let room_id = sessions
            .redeem_invite(ticket)
            .await
            .map_err(|error| map_scoped_invite_redemption_network_error(error.into()))?;
        Ok(ScopedRedeemInviteLinkResponse {
            space_id: encode_id(room_id.as_bytes()),
        })
    }

    /// Reacts to the message `message_id` names with `emoji`, or withdraws
    /// that reaction when `present` is false (ADR 0055 plan slice S42d). The
    /// reaction is encrypted, so this unlocks the device. A toggle that
    /// changes nothing authors nothing and answers the deciding reaction's
    /// operation id.
    pub async fn scoped_set_reaction(
        &self,
        space_id: String,
        channel_id: String,
        message_id: String,
        emoji: String,
        present: bool,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let message_id = parse_scoped_message_id(&message_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().set_reaction(
                device.signing_device(),
                room_id,
                channel_id,
                message_id,
                &emoji,
                present,
                now,
            )
        });
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse::new(operation_id))
    }

    /// Who reacted to the message `message_id` names with `emoji`, at most
    /// `limit` (clamped to 100) accounts (ADR 0055 plan slice S42d).
    /// Reactions decrypt with this device's key material, so this unlocks
    /// the device.
    pub async fn scoped_message_reactors(
        &self,
        space_id: String,
        channel_id: String,
        message_id: String,
        emoji: String,
        limit: usize,
    ) -> Result<ScopedMessageReactorsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let message_id = parse_scoped_message_id(&message_id)?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().message_reactors(
            device.signing_device(),
            room_id,
            channel_id,
            message_id,
            &emoji,
            limit,
        );
        let reactors = result.map_err(map_scoped_projection_error)?;
        Ok(ScopedMessageReactorsResponse {
            account_ids: reactors
                .iter()
                .map(|account_id| encode_id(account_id.as_bytes()))
                .collect(),
        })
    }

    /// Creates a poll in `channel_id`: the fallback message with the even
    /// marker, then its signed definition. Every bound is checked before
    /// anything is signed.
    #[allow(clippy::too_many_arguments)]
    pub async fn scoped_create_poll(
        &self,
        space_id: String,
        channel_id: String,
        question: String,
        options: Vec<String>,
        multiple: bool,
        show_voters: bool,
        ends_at_ms: Option<u64>,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().create_poll(
                device.signing_device(),
                room_id,
                channel_id,
                &question,
                &options,
                multiple,
                show_voters,
                ends_at_ms,
                now,
            )
        });
        let sent = result.map_err(map_scoped_room_error)?;
        Ok(ScopedMessageSentResponse {
            message_id: encode_id(sent.message_id.as_bytes()),
            operation_id: encode_id(sent.operation_id.as_bytes()),
        })
    }

    /// Sets this account's whole current choice set on a poll message, or
    /// withdraws it with zero.
    pub async fn scoped_set_poll_vote(
        &self,
        space_id: String,
        channel_id: String,
        message_id: String,
        choices: u16,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let message_id = parse_scoped_message_id(&message_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().set_poll_vote(
                device.signing_device(),
                room_id,
                channel_id,
                message_id,
                choices,
                now,
            )
        });
        Ok(ScopedOperationResponse::new(
            result.map_err(map_scoped_room_error)?,
        ))
    }

    /// Ends the poll message `message_id` names early, as its author.
    pub async fn scoped_end_poll(
        &self,
        space_id: String,
        channel_id: String,
        message_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let message_id = parse_scoped_message_id(&message_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            self.app.scoped_rooms().end_poll(
                device.signing_device(),
                room_id,
                channel_id,
                message_id,
                now,
            )
        });
        Ok(ScopedOperationResponse::new(
            result.map_err(map_scoped_room_error)?,
        ))
    }

    /// One page of a poll option's voters.
    pub async fn scoped_poll_voters(
        &self,
        space_id: String,
        channel_id: String,
        message_id: String,
        option: u16,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<ScopedPollVotersResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let message_id = parse_scoped_message_id(&message_id)?;
        let cursor = cursor.as_deref().map(super::parse_account_id).transpose()?;
        let result = self.app.scoped_rooms().poll_voters(
            room_id,
            channel_id,
            message_id,
            usize::from(option),
            cursor,
            limit,
        );
        let page = result.map_err(map_scoped_projection_error)?;
        Ok(ScopedPollVotersResponse {
            account_ids: page
                .voters
                .iter()
                .map(|account_id| encode_id(account_id.as_bytes()))
                .collect(),
            next: page.next.map(|account_id| encode_id(account_id.as_bytes())),
        })
    }

    /// Pins the message `message_id` names (ADR 0055 plan slice S42d).
    pub async fn scoped_pin_message(
        &self,
        space_id: String,
        channel_id: String,
        message_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let message_id = parse_scoped_message_id(&message_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().pin_message(
            device.signing_device(),
            room_id,
            channel_id,
            message_id,
            now,
        );
        let operation_id = result.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse::new(operation_id))
    }

    /// Unpins the message `message_id` names: one unpin per live pin of it,
    /// in the order they were authored (ADR 0055 plan slice S42d).
    pub async fn scoped_unpin_message(
        &self,
        space_id: String,
        channel_id: String,
        message_id: String,
    ) -> Result<ScopedOperationsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let message_id = parse_scoped_message_id(&message_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().unpin_message(
            device.signing_device(),
            room_id,
            channel_id,
            message_id,
            now,
        );
        let operation_ids = result.map_err(map_scoped_room_error)?;
        Ok(scoped_operations_response(operation_ids))
    }

    /// A page of a channel's pinned messages, newest pin first, those older
    /// than `before` (ADR 0055 plan slice S42d). Reads decrypt with this
    /// device's key material, so this unlocks the device.
    pub async fn scoped_pinned_messages(
        &self,
        space_id: String,
        channel_id: String,
        before: Option<String>,
    ) -> Result<ScopedPinnedMessagesResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let before = before
            .as_deref()
            .map(parse_scoped_message_cursor)
            .transpose()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = self.app.scoped_rooms().pinned_messages(
            device.signing_device(),
            room_id,
            channel_id,
            before,
        );
        let page = result.map_err(map_scoped_projection_error)?;
        Ok(ScopedPinnedMessagesResponse {
            messages: page.messages.into_iter().map(scoped_message_dto).collect(),
            next_cursor: page.next_cursor.map(encode_scoped_message_cursor),
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn invite_busy_is_temporary_but_denial_is_rejected() {
        use hub_app::{ScopedInviteRedemptionError, ScopedJoinError};
        let kind = |error| {
            super::scoped_invite_redemption_error_kind(&ScopedInviteRedemptionError::JoinRefused(
                error,
            ))
        };
        assert!(matches!(
            kind(ScopedJoinError::ClosedByPeer {
                code: hub_core::room_scoped_session::RoomScopedCloseCode::BUSY.code(),
                retry_after_ms: Some(1_000),
            }),
            super::ScopedErrorKind::NetworkUnavailable
        ));
        assert!(matches!(
            kind(ScopedJoinError::Unauthorized),
            super::ScopedErrorKind::Rejected
        ));
        let code = hub_core::room_scoped_session::RoomScopedCloseCode::UNAUTHORIZED.code();
        assert_eq!(
            kind(ScopedJoinError::ClosedByPeer {
                code,
                retry_after_ms: None
            }),
            super::ScopedErrorKind::Rejected
        );
        assert_eq!(
            super::scoped_invite_redemption_error_kind(
                &ScopedInviteRedemptionError::HandshakeFailed(
                    hub_app::ScopedSessionError::ClosedByPeer {
                        code,
                        retry_after_ms: None
                    }
                )
            ),
            super::ScopedErrorKind::Rejected
        );
    }

    #[test]
    fn repeated_spans_visit_each_character_once() {
        for count in [500_u32, 1_000] {
            let text = "😀#c ".repeat(count as usize);
            let inputs: Vec<_> = (0..count)
                .map(|i| super::ScopedTextReferenceInput {
                    start: i * 5 + 2,
                    end: i * 5 + 4,
                    kind: "channel".to_owned(),
                    id: "a".repeat(64),
                })
                .collect();
            let mut visits = 0;
            let refs = super::convert_text_refs(text.chars().inspect(|_| visits += 1), &inputs);
            assert_eq!(refs.len(), count as usize);
            assert_eq!(refs.last().unwrap().end, text.len() - 1);
            assert_eq!(visits, 4 * count);
        }
    }

    #[test]
    fn utf16_reference_spans_become_byte_spans() {
        let channel = "a".repeat(64);
        let text = "ş😀#chat";
        let refs = super::text_refs_from_input(
            text,
            Some(&[super::ScopedTextReferenceInput {
                start: 3,
                end: 8,
                kind: "channel".to_owned(),
                id: channel,
            }]),
        );
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].start, "ş😀".len());
        assert_eq!(refs[0].end, text.len());
    }

    #[test]
    fn a_reference_that_does_not_convert_is_dropped_and_the_message_is_sent() {
        let text = "plain";
        for input in [
            super::ScopedTextReferenceInput {
                start: 0,
                end: 99,
                kind: "channel".to_owned(),
                id: "a".repeat(64),
            },
            super::ScopedTextReferenceInput {
                start: 0,
                end: 5,
                kind: "nonsense".to_owned(),
                id: "a".repeat(64),
            },
        ] {
            assert!(super::text_refs_from_input(text, Some(&[input])).is_empty());
        }
    }

    #[test]
    fn a_shown_reference_is_returned_in_utf16_units() {
        let text = "ş #chat";
        let start = text.find('#').unwrap();
        let reference = hub_app::ScopedTextReference {
            start,
            end: text.len(),
            target: hub_app::ScopedTextReferenceTarget::Channel {
                channel_id: RoomChannelId::from_bytes([2; 32]),
                channel_type: hub_core::room_scoped_control::RoomChannelType::TEXT,
            },
        };
        let dto = super::scoped_text_reference_dto(text, &reference).unwrap();
        assert_eq!((dto.start, dto.end), (2, 7));
    }

    use super::*;

    /// Plan slice S1: an app room is a real channel the core admits, so a
    /// Space that contains one must serialize without panicking (the old
    /// mapping had no arm for it) and say what it is. The dashboard maps the
    /// type through the same function.
    #[test]
    fn an_app_room_serializes_as_an_app_channel() {
        let summary = |channel_type| ScopedChannelSummary {
            channel_id: RoomChannelId::from_bytes([7; 32]),
            name: hub_core::room_channel::RoomChannelName::new("app".to_owned()).unwrap(),
            topic: None,
            icon: None,
            pinned_count: 0,
            is_private: false,
            mode: RoomChannelAccessMode::READ_WRITE,
            channel_type,
            voice_standing: None,
            chat_channel_id: None,
            cover: None,
            unread_count: 0,
            category_id: None,
            order_key: hub_core::fractional_index::OrderKey::first(),
            removed_member_may_read: false,
        };
        for (channel_type, expected) in [
            (RoomChannelType::TEXT, "text"),
            (RoomChannelType::VOICE, "voice"),
            (RoomChannelType::APP, "app"),
        ] {
            let dto = scoped_channel_summary_dto(summary(channel_type));
            assert_eq!(serde_json::to_value(dto).unwrap()["channelType"], expected);
        }
    }

    /// A fresh password-protected test account with a temporary vault and store.
    /// The returned directory must outlive `state`.
    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state
            .create_account_with_password(Some("TEST-scoped-spaces".to_owned()))
            .await
            .unwrap();
        (directory, state)
    }

    /// A critical link extension this build does not know has its own
    /// "update to open this link" code, not a generic malformed-input one.
    #[test]
    fn an_unknown_critical_invite_link_field_needs_a_newer_app() {
        assert!(matches!(
            super::map_scoped_invite_link_error(
                hub_app::ScopedInviteLinkError::UnknownCriticalExtension { field: 5 }
            ),
            DesktopStateError::Scoped(ScopedErrorKind::LinkNeedsNewerApp)
        ));
        assert_eq!(
            ScopedErrorKind::LinkNeedsNewerApp.code(),
            "scoped_link_needs_newer_app"
        );
    }

    /// P-VOICE-FORWARDERS: a full voice call says why, each reason with its
    /// own code.
    #[test]
    fn p8_group_call_errors_keep_actionable_codes() {
        let room_id = RoomId::from_bytes([1; 32]);
        let channel_id = RoomChannelId::from_bytes([2; 32]);
        let account_id = AccountId::from_bytes([3; 32]);
        for (error, code) in [
            (ScopedRoomError::NotGroup { room_id }, "scoped_not_a_group"),
            (ScopedRoomError::AlreadyInCall, "already_in_call"),
            (ScopedRoomError::ClockUnavailable, "clock_unavailable"),
            (
                ScopedRoomError::NoVoiceStanding {
                    room_id,
                    channel_id,
                    account_id,
                },
                "scoped_no_channel_access",
            ),
            (
                ScopedRoomError::NoStreamStanding {
                    room_id,
                    channel_id,
                    account_id,
                },
                "scoped_no_stream_access",
            ),
            (
                ScopedRoomError::NotSpaceMember {
                    room_id,
                    account_id,
                },
                "scoped_not_member",
            ),
            (
                ScopedRoomError::SpaceArchived { room_id },
                "scoped_not_found",
            ),
        ] {
            assert_eq!(scoped_room_error_kind(&error).code(), code);
            assert!(
                matches!(map_scoped_room_error(error), DesktopStateError::Scoped(kind) if kind.code() == code)
            );
        }
    }

    #[test]
    fn a_full_voice_call_names_its_reason() {
        for (reason, code) in [
            (ScopedVoiceCallFull::Participants, "scoped_voice_call_full"),
            (
                ScopedVoiceCallFull::Capacity,
                "scoped_voice_call_full_capacity",
            ),
            (
                ScopedVoiceCallFull::NeedsUpdate,
                "scoped_voice_call_needs_update",
            ),
        ] {
            let error = ScopedRoomError::VoiceCallFull {
                room_id: RoomId::from_bytes([1; 32]),
                channel_id: RoomChannelId::from_bytes([2; 32]),
                reason,
            };
            assert_eq!(scoped_room_error_kind(&error).code(), code);
        }
    }

    #[test]
    fn a_full_space_has_its_own_error_code() {
        assert_eq!(
            scoped_room_error_kind(&ScopedRoomError::Rejected(
                hub_app::ScopedRejectReason::SpaceFull,
            ))
            .code(),
            "scoped_space_full"
        );
        assert_eq!(
            scoped_room_error_kind(&ScopedRoomError::Rejected(
                hub_app::ScopedRejectReason::InvitePermissionDenied,
            ))
            .code(),
            "scoped_rejected"
        );
        assert_eq!(
            scoped_room_error_kind(&ScopedRoomError::Pending { missing: 0 }).code(),
            "scoped_busy"
        );
    }

    /// ADR 0063: the three ownership commands' own refusals carry codes the
    /// UI can word instead of the generic refusal.
    #[test]
    fn ownership_offer_refusals_have_their_own_codes() {
        for (reason, code) in [
            (
                hub_app::ScopedRejectReason::OwnershipOfferNotOwner,
                "scoped_ownership_offer_not_owner",
            ),
            (
                hub_app::ScopedRejectReason::OwnershipOfferClosed,
                "scoped_ownership_offer_closed",
            ),
            (
                hub_app::ScopedRejectReason::InvalidOwnershipOfferContext,
                "scoped_ownership_offer_self",
            ),
        ] {
            assert_eq!(
                scoped_room_error_kind(&ScopedRoomError::Rejected(reason)).code(),
                code
            );
        }
    }

    #[tokio::test]
    async fn space_channel_and_message_lifecycle() {
        let (_directory, state) = ready_state().await;

        let created = state
            .scoped_create_space("Test Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        assert_eq!(created["genesisOperationId"].as_str().unwrap().len(), 64);

        let listed = state.scoped_list_spaces().await.unwrap();
        let listed = serde_json::to_value(listed).unwrap();
        let spaces = listed["spaces"].as_array().unwrap();
        assert_eq!(spaces.len(), 1);
        assert_eq!(spaces[0]["spaceId"].as_str().unwrap(), space_id);
        assert_eq!(spaces[0]["name"], "Test Space");
        assert_eq!(spaces[0]["isOwner"], true);
        assert_eq!(spaces[0]["isMember"], true);
        assert_eq!(spaces[0]["channelCount"], 0);
        assert!(spaces[0]["avatar"].is_null());

        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let created_channel = serde_json::to_value(created_channel).unwrap();
        let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();

        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        assert!(channels["categories"].as_array().unwrap().is_empty());
        let channel_list = channels["channels"].as_array().unwrap();
        assert_eq!(channel_list.len(), 1);
        assert_eq!(channel_list[0]["channelId"].as_str().unwrap(), channel_id);
        assert_eq!(channel_list[0]["name"], "general");
        assert_eq!(channel_list[0]["mode"], "read_write");
        assert_eq!(channel_list[0]["channelType"], "text");
        assert_eq!(channel_list[0]["isPrivate"], false);
        assert_eq!(channel_list[0]["unreadCount"], 0);
        assert!(channel_list[0]["categoryId"].is_null());

        let sent = state
            .scoped_send_message(
                space_id.clone(),
                channel_id.clone(),
                "hello scoped".to_owned(),
            )
            .await
            .unwrap();
        let sent = serde_json::to_value(sent).unwrap();
        let create_operation_id = sent["operationId"].as_str().unwrap().to_owned();
        assert_eq!(sent["messageId"].as_str().unwrap().len(), 64);

        let page = state
            .scoped_channel_messages(space_id.clone(), channel_id.clone(), None, 16)
            .await
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert!(page["nextCursor"].is_null());
        let messages = page["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0]["createOperationId"].as_str().unwrap(),
            create_operation_id
        );
        assert_eq!(messages[0]["edited"], false);
        assert_eq!(messages[0]["delivery"], "sent");
        assert_eq!(messages[0]["content"]["kind"], "available");
        assert_eq!(messages[0]["content"]["text"], "hello scoped");
        assert!(
            messages[0]["content"]["attachments"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        let channels_after_send = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels_after_send = serde_json::to_value(channels_after_send).unwrap();
        assert_eq!(
            channels_after_send["channels"][0]["unreadCount"], 0,
            "the local account's own message must not add unread"
        );

        let mark_read = state
            .scoped_mark_channel_read(
                space_id.clone(),
                channel_id.clone(),
                create_operation_id.clone(),
            )
            .await
            .unwrap();
        let mark_read = serde_json::to_value(mark_read).unwrap();
        assert_eq!(mark_read["spaceId"].as_str().unwrap(), space_id);
        assert_eq!(mark_read["channelId"].as_str().unwrap(), channel_id);

        let channels_after_read = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels_after_read = serde_json::to_value(channels_after_read).unwrap();
        assert_eq!(channels_after_read["channels"][0]["unreadCount"], 0);

        let edited = state
            .scoped_edit_message(
                space_id.clone(),
                channel_id.clone(),
                create_operation_id.clone(),
                "hello scoped, edited".to_owned(),
                None,
            )
            .await
            .unwrap();
        let edited = serde_json::to_value(edited).unwrap();
        assert_eq!(edited["messageId"], sent["messageId"]);

        let page = state
            .scoped_channel_messages(space_id.clone(), channel_id.clone(), None, 16)
            .await
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(page["messages"][0]["edited"], true);
        assert_eq!(
            page["messages"][0]["content"]["text"],
            "hello scoped, edited"
        );

        let deleted = state
            .scoped_delete_message(space_id.clone(), channel_id.clone(), create_operation_id)
            .await
            .unwrap();
        let deleted = serde_json::to_value(deleted).unwrap();
        assert_eq!(deleted["operationId"].as_str().unwrap().len(), 64);

        let page = state
            .scoped_channel_messages(space_id.clone(), channel_id, None, 16)
            .await
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(page["messages"][0]["content"]["kind"], "deleted");

        let members = state
            .scoped_space_members_page(space_id, None, 500)
            .await
            .unwrap();
        let members = serde_json::to_value(members).unwrap();
        let member_list = members["members"].as_array().unwrap();
        assert_eq!(member_list.len(), 1);
        assert_eq!(member_list[0]["isOwner"], true);
        assert_eq!(member_list[0]["isLocal"], true);
    }

    /// Plan slice V9: a voice channel is created through its own command and
    /// listed with its `channelType`, so the sidebar can tell it from a text
    /// channel.
    #[tokio::test]
    async fn a_voice_channel_is_created_and_listed_as_voice() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Voice Space".to_owned())
            .await
            .unwrap();
        let space_id = serde_json::to_value(created).unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();

        let lounge = state
            .scoped_create_voice_channel(
                space_id.clone(),
                "lounge".to_owned(),
                ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let lounge = serde_json::to_value(lounge).unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();

        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        let channel_list = channels["channels"].as_array().unwrap();
        assert_eq!(channel_list.len(), 1);
        assert_eq!(channel_list[0]["channelId"].as_str().unwrap(), lounge);
        assert_eq!(channel_list[0]["name"], "lounge");
        assert_eq!(channel_list[0]["channelType"], "voice");
        assert_eq!(channel_list[0]["isPrivate"], false);
    }

    /// Each channel of a Space as `name:type`, in the order the Space lists
    /// them.
    async fn listed_channels(state: &DesktopState, space_id: &str) -> Vec<String> {
        let channels = state
            .scoped_space_channels(space_id.to_owned())
            .await
            .unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        channels["channels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|channel| {
                format!(
                    "{}:{}",
                    channel["name"].as_str().unwrap(),
                    channel["channelType"].as_str().unwrap()
                )
            })
            .collect()
    }

    #[tokio::test]
    async fn initial_space_state_has_the_requested_join_policy_before_channels() {
        let (_directory, state) = ready_state().await;
        for mode in ["invite_only", "approval", "open"] {
            let made = state
                .create_space_with_channels(mode.to_owned(), mode.to_owned(), &[])
                .await
                .unwrap();
            let policy = state.scoped_join_policy(made.space_id).await.unwrap();
            assert_eq!(serde_json::to_value(policy).unwrap()["policy"], mode);
        }
    }

    #[tokio::test]
    async fn create_space_survives_unrelated_writes_during_each_core_read() {
        let (_directory, state) = ready_state().await;
        let store = state.app.store();
        let local = store.local_identity().unwrap().unwrap().account_id();
        let views = store.account_views();
        hub_store::touch_account_evidence_for_test(store, local);
        views.set_core_writes_after_read_for_test(local, 3);
        let created = state
            .scoped_create_space_with_default_channels(
                "Concurrent Space".to_owned(),
                "approval".to_owned(),
            )
            .await;
        let remaining_writes = views.take_remaining_core_writes_for_test();
        let created = created.expect("concurrent core writes must allow Space genesis");
        assert_eq!(remaining_writes, 2, "genesis uses a single core snapshot");
        let spaces = state.scoped_list_spaces().await.unwrap();
        assert_eq!(spaces.spaces.len(), 1);
        assert_eq!(spaces.spaces[0].space_id, created.space_id);
        assert!(created.default_channels_error.is_none());
        assert_eq!(
            listed_channels(&state, &created.space_id).await,
            ["general-chat:text", "general-voice:voice"]
        );
        let policy = state.scoped_join_policy(created.space_id).await.unwrap();
        assert_eq!(serde_json::to_value(policy).unwrap()["policy"], "approval");
    }

    /// Plan slice T15: a new Space lists `general-chat` (text), then
    /// `general-voice` (voice), both open to every member; the text channel
    /// takes a message at once, and the response reports no failure.
    #[tokio::test]
    async fn a_new_space_starts_with_a_text_and_a_voice_channel() {
        let (_directory, state) = ready_state().await;

        let created = state
            .scoped_create_space_with_default_channels(
                "Fresh Space".to_owned(),
                "approval".to_owned(),
            )
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let mut keys: Vec<&String> = created.as_object().unwrap().keys().collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["defaultChannelsError", "genesisOperationId", "spaceId"]
        );
        assert!(created["defaultChannelsError"].is_null());
        let space_id = created["spaceId"].as_str().unwrap().to_owned();

        // A new Space asks to join, so its invite dialog shares a code.
        let policy = state.scoped_join_policy(space_id.clone()).await.unwrap();
        assert_eq!(serde_json::to_value(policy).unwrap()["policy"], "approval");

        assert_eq!(
            listed_channels(&state, &space_id).await,
            ["general-chat:text", "general-voice:voice"]
        );
        let channels = state.scoped_space_channels(space_id.clone()).await.unwrap();
        let channels = serde_json::to_value(channels).unwrap();
        for channel in channels["channels"].as_array().unwrap() {
            assert_eq!(channel["mode"], "read_write");
            assert_eq!(channel["isPrivate"], false);
            assert!(channel["categoryId"].is_null());
        }
        let chat_id = channels["channels"][0]["channelId"]
            .as_str()
            .unwrap()
            .to_owned();
        state
            .scoped_send_message(space_id, chat_id, "welcome".to_owned())
            .await
            .unwrap();

        let listed = state.scoped_list_spaces().await.unwrap();
        let listed = serde_json::to_value(listed).unwrap();
        assert_eq!(listed["spaces"][0]["channelCount"], 2);
    }

    // Exercise the swarm's create command through the native owner, without
    // a background permission worker: its settings writes precede the readback.
    #[tokio::test]
    async fn consecutive_space_creation_settings_channels_and_roles_never_return_busy() {
        let (_directory, state) = ready_state().await;
        for round in 0..8 {
            let created = state
                .scoped_create_space_with_default_channels(
                    format!("Space {round}"),
                    "approval".to_owned(),
                )
                .await
                .unwrap();
            assert!(created.default_channels_error.is_none(), "Space {round}");
            let space_id = created.space_id;
            state
                .scoped_set_history_policy(space_id.clone(), "from_grant".to_owned())
                .await
                .unwrap();
            state
                .scoped_set_join_policy(space_id.clone(), "open".to_owned())
                .await
                .unwrap();
            assert_eq!(
                listed_channels(&state, &space_id).await,
                ["general-chat:text", "general-voice:voice"],
                "Space {round}"
            );
            state
                .scoped_create_channel(
                    space_id.clone(),
                    "extra".to_owned(),
                    ScopedChannelAccessChoice::Open,
                    None,
                )
                .await
                .unwrap();
            let role = state
                .scoped_define_role(
                    space_id.clone(),
                    "helper".to_owned(),
                    vec![],
                    None,
                    None,
                    false,
                )
                .await
                .unwrap();
            let role_id = serde_json::to_value(role).unwrap()["roleId"]
                .as_str()
                .unwrap()
                .to_owned();
            state
                .scoped_update_role(
                    space_id.clone(),
                    role_id,
                    "helper".to_owned(),
                    vec!["add_reactions".to_owned()],
                    None,
                    None,
                    false,
                )
                .await
                .unwrap();
            assert_eq!(
                listed_channels(&state, &space_id).await,
                ["general-chat:text", "general-voice:voice", "extra:text"]
            );
            let roles = state.scoped_space_roles(space_id).await.unwrap();
            let roles = serde_json::to_value(roles).unwrap();
            assert_eq!(
                roles["roles"][0]["permissions"],
                serde_json::json!(["add_reactions"])
            );
        }
    }

    /// Plan slice T15: a channel that cannot be made never undoes the Space.
    /// The response names the failure as the channel command would have, and
    /// the channels made before it stay.
    #[tokio::test]
    async fn a_channel_that_fails_leaves_the_space_and_names_the_failure() {
        let (_directory, state) = ready_state().await;
        let too_long = "x".repeat(101);

        let created = state
            .create_space_with_channels(
                "Half a start".to_owned(),
                "approval".to_owned(),
                &[
                    ("general-chat", ScopedChannelType::Text),
                    (too_long.as_str(), ScopedChannelType::Voice),
                    ("never-made", ScopedChannelType::Text),
                ],
            )
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        assert_eq!(
            created["defaultChannelsError"],
            serde_json::json!({ "code": "scoped_invalid_input" })
        );
        let space_id = created["spaceId"].as_str().unwrap().to_owned();

        let listed = state.scoped_list_spaces().await.unwrap();
        let listed = serde_json::to_value(listed).unwrap();
        assert_eq!(listed["spaces"][0]["spaceId"], created["spaceId"]);
        assert_eq!(
            listed_channels(&state, &space_id).await,
            ["general-chat:text"]
        );
    }

    /// ADR 0055 plan slices S41d and S42d: the new fields cross with exactly
    /// the keys the frontend validates; a reaction shows as its chip and
    /// lists its reactor, and a withdrawal removes both; a pin shows in the
    /// message's flag, the channel's count and the pinned list, and an
    /// unpin ends it; a bad emoji and an unknown message are refused.
    #[tokio::test]
    async fn reactions_and_pins_cross_the_message_and_channel_dtos() {
        async fn first_message(
            state: &DesktopState,
            space_id: &str,
            channel_id: &str,
        ) -> serde_json::Value {
            let page = state
                .scoped_channel_messages(space_id.to_owned(), channel_id.to_owned(), None, 16)
                .await
                .unwrap();
            serde_json::to_value(page).unwrap()["messages"][0].clone()
        }
        async fn first_channel(state: &DesktopState, space_id: &str) -> serde_json::Value {
            let channels = state
                .scoped_space_channels(space_id.to_owned())
                .await
                .unwrap();
            serde_json::to_value(channels).unwrap()["channels"][0].clone()
        }

        let (_directory, state) = ready_state().await;
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let local_account_id = encode_id(identity.account_id().as_bytes());
        let created = state
            .scoped_create_space("Marks Space".to_owned())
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
                ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let channel_id = serde_json::to_value(created_channel).unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();
        let sent = state
            .scoped_send_message(space_id.clone(), channel_id.clone(), "react".to_owned())
            .await
            .unwrap();
        let message_id = serde_json::to_value(sent).unwrap()["messageId"]
            .as_str()
            .unwrap()
            .to_owned();
        let thumbs_up = "\u{1f44d}".to_owned();

        let listed = serde_json::to_value(state.scoped_list_spaces().await.unwrap()).unwrap();
        // ADR 0055 plan slice S37f: every Space this device created is held,
        // so none is syncing.
        let mut list_keys: Vec<&String> = listed.as_object().unwrap().keys().collect();
        list_keys.sort_unstable();
        assert_eq!(list_keys, ["directoryOverflow", "spaces", "syncing"]);
        assert_eq!(listed["syncing"], serde_json::json!([]));
        assert_eq!(listed["directoryOverflow"], 0);
        let mut space_keys: Vec<&String> =
            listed["spaces"][0].as_object().unwrap().keys().collect();
        space_keys.sort_unstable();
        assert_eq!(
            space_keys,
            [
                "archived",
                "avatar",
                "channelCount",
                "isAdmin",
                "isMember",
                "isOwner",
                "keysNeedUpdate",
                "name",
                "ownerAccountId",
                "permissions",
                "spaceId",
            ]
        );
        let message = first_message(&state, &space_id, &channel_id).await;
        let mut message_keys: Vec<&String> = message.as_object().unwrap().keys().collect();
        message_keys.sort_unstable();
        assert_eq!(
            message_keys,
            [
                "authorAccountId",
                "authorDeviceId",
                "blockedAuthor",
                "content",
                "createOperationId",
                "createdAtMs",
                "delivery",
                "edited",
                "mentionsMe",
                "messageId",
                "newcomer",
                "pinned",
                "reactions",
                "receivedAtMs",
                "replyTo",
                "review",
                "roleMention",
            ]
        );
        assert_eq!(message["reactions"], serde_json::json!([]));
        assert_eq!(message["pinned"], false);
        let channel = first_channel(&state, &space_id).await;
        let mut channel_keys: Vec<&String> = channel.as_object().unwrap().keys().collect();
        channel_keys.sort_unstable();
        assert_eq!(
            channel_keys,
            [
                "categoryId",
                "channelId",
                "channelType",
                "icon",
                "isPrivate",
                "mode",
                "name",
                "pinnedCount",
                "removedMemberMayRead",
                "topic",
                "unreadCount",
            ]
        );

        let reacted = state
            .scoped_set_reaction(
                space_id.clone(),
                channel_id.clone(),
                message_id.clone(),
                thumbs_up.clone(),
                true,
            )
            .await
            .unwrap();
        let reacted = serde_json::to_value(reacted).unwrap();
        assert_eq!(reacted["operationId"].as_str().unwrap().len(), 64);
        let chip = serde_json::json!({
            "emoji": thumbs_up.as_str(),
            "count": 1,
            "reactedByMe": true,
        });
        assert_eq!(
            first_message(&state, &space_id, &channel_id).await["reactions"],
            serde_json::json!([chip])
        );
        let reactors = state
            .scoped_message_reactors(
                space_id.clone(),
                channel_id.clone(),
                message_id.clone(),
                thumbs_up.clone(),
                10,
            )
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(reactors).unwrap(),
            serde_json::json!({ "accountIds": [local_account_id] })
        );
        state
            .scoped_set_reaction(
                space_id.clone(),
                channel_id.clone(),
                message_id.clone(),
                thumbs_up,
                false,
            )
            .await
            .unwrap();
        assert_eq!(
            first_message(&state, &space_id, &channel_id).await["reactions"],
            serde_json::json!([])
        );

        state
            .scoped_pin_message(space_id.clone(), channel_id.clone(), message_id.clone())
            .await
            .unwrap();
        assert_eq!(
            first_message(&state, &space_id, &channel_id).await["pinned"],
            true
        );
        assert_eq!(first_channel(&state, &space_id).await["pinnedCount"], 1);
        let pinned = state
            .scoped_pinned_messages(space_id.clone(), channel_id.clone(), None)
            .await
            .unwrap();
        let pinned = serde_json::to_value(pinned).unwrap();
        assert_eq!(pinned["messages"].as_array().unwrap().len(), 1);
        assert_eq!(pinned["messages"][0]["messageId"], message_id.as_str());
        let unpinned = state
            .scoped_unpin_message(space_id.clone(), channel_id.clone(), message_id.clone())
            .await
            .unwrap();
        let unpinned = serde_json::to_value(unpinned).unwrap();
        assert_eq!(unpinned["operationIds"].as_array().unwrap().len(), 1);
        assert_eq!(
            first_message(&state, &space_id, &channel_id).await["pinned"],
            false
        );
        assert_eq!(first_channel(&state, &space_id).await["pinnedCount"], 0);

        assert!(matches!(
            state
                .scoped_set_reaction(
                    space_id.clone(),
                    channel_id.clone(),
                    message_id,
                    "ab".to_owned(),
                    true,
                )
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
        assert!(matches!(
            state
                .scoped_pin_message(space_id, channel_id, "0".repeat(64))
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NotFound))
        ));
    }

    /// ADR 0055 plan slice S17b: over a running local-only network, the
    /// invite link and the join link a device creates both carry its own
    /// endpoint's loopback address -- the only address a local-only peer can
    /// dial it at, with no discovery to resolve its bare id -- and the
    /// invite it authored can still be cancelled by the id the link
    /// response names.
    #[cfg(windows)]
    #[tokio::test]
    async fn invite_and_join_links_carry_the_running_endpoints_address() {
        use hub_app::{ScopedEndpointHint, ScopedJoinLink};

        use crate::network::DesktopNetworkConfig;

        fn assert_carries_loopback(hint: &ScopedEndpointHint, state: &DesktopState) {
            let identity = state.app.store().local_identity().unwrap().unwrap();
            assert_eq!(hint.iroh_endpoint_id(), identity.iroh_endpoint_id());
            assert!(
                hint.direct_addresses()
                    .as_slice()
                    .iter()
                    .any(|address| address.as_str().starts_with("127.0.0.1:")),
                "{hint:?}"
            );
        }

        /// Each step ends or fails the test by name, never hangs the run.
        async fn step<T>(name: &str, future: impl std::future::Future<Output = T>) -> T {
            tokio::time::timeout(std::time::Duration::from_secs(60), future)
                .await
                .unwrap_or_else(|_| panic!("{name} did not end within 60 s"))
        }

        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap();
        step("create_account", state.create_account())
            .await
            .unwrap();
        step("start_network", state.start_network()).await.unwrap();

        let created = step(
            "scoped_create_space",
            state.scoped_create_space("Linked Space".to_owned()),
        )
        .await
        .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();

        let invite = step(
            "scoped_create_invite_link",
            state.scoped_create_invite_link(space_id.clone(), "2".repeat(64)),
        )
        .await
        .unwrap();
        let invite = serde_json::to_value(invite).unwrap();
        let link_text = invite["linkText"].as_str().unwrap();
        assert_eq!(invite["inviteOperationId"].as_str().unwrap().len(), 64);
        assert!(link_text.starts_with(hub_app::SCOPED_INVITE_LINK_PREFIX));
        let link = ScopedInviteLink::parse(link_text).expect("the invite link parses back");
        assert_eq!(encode_id(link.room_id().as_bytes()), space_id);
        assert_carries_loopback(link.issuer_endpoint_hint(), &state);

        step(
            "scoped_set_join_policy",
            state.scoped_set_join_policy(space_id.clone(), "approval".to_owned()),
        )
        .await
        .unwrap();
        let join = step(
            "scoped_create_join_link",
            state.scoped_create_join_link(space_id.clone(), None, None, false),
        )
        .await
        .unwrap();
        let join = serde_json::to_value(join).unwrap();
        let join_link =
            ScopedJoinLink::parse(join["linkText"].as_str().unwrap()).expect("join link parses");
        assert_eq!(join_link.room_id(), link.room_id());
        assert_carries_loopback(join_link.issuer_endpoint_hint(), &state);

        // Both retire a short code after signing: neither may wait on the operation lock its
        // own signing holds.
        let cancel = step(
            "scoped_cancel_invite",
            state.scoped_cancel_invite(
                space_id.clone(),
                invite["inviteOperationId"].as_str().unwrap().to_owned(),
            ),
        )
        .await
        .unwrap();
        step(
            "scoped_revoke_join_link",
            state.scoped_revoke_join_link(
                space_id,
                join["linkOperationId"].as_str().unwrap().to_owned(),
            ),
        )
        .await
        .unwrap();
        let cancel = serde_json::to_value(cancel).unwrap();
        assert_eq!(
            cancel["cancellationOperationId"].as_str().unwrap().len(),
            64
        );

        step("shutdown_network", state.shutdown_network()).await;
    }

    /// ADR 0055 plan slice S17b: a device with no shareable address -- here
    /// no network configured at all -- is refused before anything is
    /// signed: `scoped_network_unavailable`, and the Space's scoped revision
    /// is unchanged, so no invite was authored.
    #[tokio::test]
    async fn invite_link_without_a_shareable_address_signs_nothing() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Unreachable Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let room_id = parse_scoped_room_id(&space_id).unwrap();
        let revision = state.app.store().room_scoped_revision(room_id).unwrap();

        assert!(matches!(
            state
                .scoped_create_invite_link(space_id, "2".repeat(64))
                .await,
            Err(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable
            ))
        ));
        assert_eq!(
            state.app.store().room_scoped_revision(room_id).unwrap(),
            revision,
            "nothing may be signed before the address is known"
        );
    }

    /// ADR 0055 plan slice S17b: a running endpoint that reports no address
    /// a link could carry is the same `scoped_network_unavailable` as no
    /// network at all.
    #[test]
    fn an_endpoint_with_no_shareable_address_maps_to_network_unavailable() {
        use DesktopScopedEndpointHintNetworkError as E;

        let error = E::Hint(ScopedEndpointHintError::NoAddress);
        assert!(matches!(
            map_scoped_endpoint_hint_network_error(error),
            DesktopStateError::Scoped(ScopedErrorKind::NetworkUnavailable)
        ));
    }

    /// ADR 0055 plan slice M07e2, owner decision 57: `scoped_message_dto`
    /// maps both `ScopedMessageDelivery` variants to their own wire string
    /// and no delivery (another account's message) to `null`, directly --
    /// without the async admission path
    /// `space_channel_and_message_lifecycle` already exercises above for the
    /// local account's own "sent" message.
    #[test]
    fn scoped_message_dto_maps_delivery_to_sent_delivered_or_null() {
        use hub_core::ids::{DeviceId, RoomMessageId};

        fn view_with_delivery(delivery: Option<ScopedMessageDelivery>) -> ScopedMessageView {
            ScopedMessageView {
                message_id: RoomMessageId::from_bytes([1; 32]),
                create_operation_id: RoomOperationId::from_bytes([2; 32]),
                author_account_id: AccountId::from_bytes([3; 32]),
                author_device_id: DeviceId::from_bytes([4; 32]),
                created_at_ms: 0,
                received_at_ms: None,
                arrived_after_removal: false,
                content: ScopedMessageContent::Available {
                    text: Some("hi".to_owned()),
                    attachments: Vec::new(),
                    gif: None,
                    gif_invalid: false,
                    sticker: None,
                },
                edited: false,
                delivery,
                reactions: Vec::new(),
                poll: None,
                pinned: false,
                blocked_author: false,
                reply_to: None,
                review: None,
                newcomer: false,
                role_mention: false,
                references: Vec::new(),
                thread_id: None,
                thread: None,
                bot_command: None,
                bot_rich: None,
                forwarded: false,
                link_preview: None,
                video_posters: Vec::new(),
            }
        }

        let sent = serde_json::to_value(scoped_message_dto(view_with_delivery(Some(
            ScopedMessageDelivery::Sent,
        ))))
        .unwrap();
        assert_eq!(sent["delivery"], "sent");

        let delivered = serde_json::to_value(scoped_message_dto(view_with_delivery(Some(
            ScopedMessageDelivery::Delivered,
        ))))
        .unwrap();
        assert_eq!(delivered["delivery"], "delivered");

        let not_own = serde_json::to_value(scoped_message_dto(view_with_delivery(None))).unwrap();
        assert!(not_own["delivery"].is_null());
    }

    /// Plan slice S40: the message DTO carries `blockedAuthor` beside every
    /// other field the bridge's `parseScopedMessage` reads, no more.
    #[test]
    fn scoped_message_dto_carries_the_blocked_author_flag() {
        use hub_core::ids::{DeviceId, RoomMessageId};

        let view = |blocked_author| ScopedMessageView {
            message_id: RoomMessageId::from_bytes([1; 32]),
            create_operation_id: RoomOperationId::from_bytes([2; 32]),
            author_account_id: AccountId::from_bytes([3; 32]),
            author_device_id: DeviceId::from_bytes([4; 32]),
            created_at_ms: 0,
            received_at_ms: None,
            arrived_after_removal: false,
            content: ScopedMessageContent::Deleted,
            edited: false,
            delivery: None,
            reactions: Vec::new(),
            poll: None,
            pinned: false,
            blocked_author,
            reply_to: None,
            review: None,
            newcomer: false,
            role_mention: false,
            references: Vec::new(),
            thread_id: None,
            thread: None,
            bot_command: None,
            bot_rich: None,
            forwarded: false,
            link_preview: None,
            video_posters: Vec::new(),
        };

        let blocked = serde_json::to_value(scoped_message_dto(view(true))).unwrap();
        assert_eq!(blocked["blockedAuthor"], true);
        let shown = serde_json::to_value(scoped_message_dto(view(false))).unwrap();
        assert_eq!(shown["blockedAuthor"], false);
        assert_eq!(shown["roleMention"], false);
        let mut role_view = view(false);
        role_view.role_mention = true;
        assert_eq!(
            serde_json::to_value(scoped_message_dto(role_view)).unwrap()["roleMention"],
            true
        );
        let mut keys: Vec<&String> = shown.as_object().unwrap().keys().collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "authorAccountId",
                "authorDeviceId",
                "blockedAuthor",
                "content",
                "createOperationId",
                "createdAtMs",
                "delivery",
                "edited",
                "mentionsMe",
                "messageId",
                "newcomer",
                "pinned",
                "reactions",
                "receivedAtMs",
                "replyTo",
                "review",
                "roleMention",
            ]
        );
    }

    /// #173 test 3: a locked group page keeps ids, author, times, delivery state and the
    /// host-computed mention, and none of the text, files, reply, reactions or review.
    #[test]
    fn a_locked_group_message_keeps_ids_and_mentions_but_no_content() {
        use hub_core::ids::{DeviceId, RoomMessageId, RoomOperationId};

        let mut view = ScopedMessageView {
            message_id: RoomMessageId::from_bytes([1; 32]),
            create_operation_id: RoomOperationId::from_bytes([2; 32]),
            author_account_id: AccountId::from_bytes([3; 32]),
            author_device_id: DeviceId::from_bytes([4; 32]),
            created_at_ms: 0,
            received_at_ms: Some(1),
            arrived_after_removal: false,
            content: ScopedMessageContent::Available {
                text: Some("MARKER message".to_owned()),
                attachments: Vec::new(),
                gif: None,
                gif_invalid: false,
                sticker: None,
            },
            edited: true,
            delivery: None,
            reactions: Vec::new(),
            poll: None,
            pinned: true,
            blocked_author: false,
            reply_to: Some(ScopedMessageReply {
                target_operation_id: RoomOperationId::from_bytes([5; 32]),
                state: ScopedReplyState::Available {
                    author_account_id: AccountId::from_bytes([6; 32]),
                    author_display_name: None,
                    excerpt: "MARKER reply".to_owned(),
                    has_attachments: true,
                    mentions_reader: true,
                },
                expression: None,
                command: None,
            }),
            review: None,
            newcomer: false,
            role_mention: false,
            references: Vec::new(),
            thread_id: None,
            thread: None,
            bot_command: None,
            bot_rich: None,
            forwarded: false,
            link_preview: None,
            video_posters: Vec::new(),
        };
        let json = serde_json::to_value(scoped_message_locked_dto(view.clone(), false)).unwrap();
        assert_eq!(json["content"]["kind"], "locked");
        assert_eq!(json["mentionsMe"], true);
        assert_eq!(json["edited"], true);
        assert!(json["replyTo"].is_null());
        assert_eq!(json["reactions"], serde_json::json!([]));
        assert_eq!(json["pinned"], false);
        assert!(!json.to_string().contains("MARKER"));
        // The same row in normal mode keeps its content.
        view.role_mention = false;
        let shown = serde_json::to_value(scoped_message_dto(view)).unwrap();
        assert!(shown.to_string().contains("MARKER message"));
    }

    /// Test round 1, T34: a message waiting for review carries why, and one
    /// that does not carries `null`.
    #[test]
    fn scoped_message_dto_carries_the_review() {
        use hub_core::ids::{DeviceId, RoomMessageId};

        let view = |review| ScopedMessageView {
            message_id: RoomMessageId::from_bytes([1; 32]),
            create_operation_id: RoomOperationId::from_bytes([2; 32]),
            author_account_id: AccountId::from_bytes([3; 32]),
            author_device_id: DeviceId::from_bytes([4; 32]),
            created_at_ms: 0,
            received_at_ms: None,
            arrived_after_removal: false,
            content: ScopedMessageContent::Available {
                text: Some("more *** now".to_owned()),
                attachments: Vec::new(),
                gif: None,
                gif_invalid: false,
                sticker: None,
            },
            edited: false,
            delivery: None,
            reactions: Vec::new(),
            poll: None,
            pinned: false,
            blocked_author: false,
            reply_to: None,
            review,
            newcomer: false,
            role_mention: false,
            references: Vec::new(),
            thread_id: None,
            thread: None,
            bot_command: None,
            bot_rich: None,
            forwarded: false,
            link_preview: None,
            video_posters: Vec::new(),
        };

        let held = serde_json::to_value(scoped_message_dto(view(Some(ScopedMessageReview {
            revision_operation_id: RoomOperationId::from_bytes([7; 32]),
            entries: vec!["pills".to_owned(), "salak*".to_owned()],
            reasons: vec![
                hub_app::ScopedAutoModReason::Link,
                hub_app::ScopedAutoModReason::Rate,
            ],
            expires_at_ms: 604_800_000,
        }))))
        .unwrap();
        assert_eq!(
            held["review"],
            serde_json::json!({
                "revisionOperationId": encode_id(&[7; 32]),
                "entries": ["pills", "salak*"],
                "reasons": ["link", "rate"],
                "expiresAtMs": 604_800_000_u64,
            })
        );
        let shown = serde_json::to_value(scoped_message_dto(view(None))).unwrap();
        assert!(shown["review"].is_null());
    }

    /// Test round 1, T20: a reply's target crosses the DTO in each of its
    /// three states, flat, with `null` for what a state does not carry.
    #[test]
    fn scoped_message_dto_carries_the_reply_in_each_state() {
        use hub_core::ids::{DeviceId, RoomMessageId};

        let view = |state| ScopedMessageView {
            message_id: RoomMessageId::from_bytes([1; 32]),
            create_operation_id: RoomOperationId::from_bytes([2; 32]),
            author_account_id: AccountId::from_bytes([3; 32]),
            author_device_id: DeviceId::from_bytes([4; 32]),
            created_at_ms: 0,
            received_at_ms: None,
            arrived_after_removal: false,
            content: ScopedMessageContent::Available {
                text: Some("coming".to_owned()),
                attachments: Vec::new(),
                gif: None,
                gif_invalid: false,
                sticker: None,
            },
            edited: false,
            delivery: None,
            reactions: Vec::new(),
            poll: None,
            pinned: false,
            blocked_author: false,
            reply_to: Some(ScopedMessageReply {
                target_operation_id: RoomOperationId::from_bytes([5; 32]),
                state,
                expression: None,
                command: None,
            }),
            review: None,
            newcomer: false,
            role_mention: false,
            references: Vec::new(),
            thread_id: None,
            thread: None,
            bot_command: None,
            bot_rich: None,
            forwarded: false,
            link_preview: None,
            video_posters: Vec::new(),
        };
        let reply_of = |state| {
            serde_json::to_value(scoped_message_dto(view(state))).unwrap()["replyTo"].clone()
        };

        let available = reply_of(ScopedReplyState::Available {
            author_account_id: AccountId::from_bytes([6; 32]),
            author_display_name: Some("Ada".to_owned()),
            excerpt: "lunch?".to_owned(),
            has_attachments: true,
            mentions_reader: true,
        });
        assert_eq!(
            available,
            serde_json::json!({
                "targetOperationId": encode_id(&[5; 32]),
                "state": "available",
                "authorAccountId": encode_id(&[6; 32]),
                "authorDisplayName": "Ada",
                "excerpt": "lunch?",
                "hasAttachments": true,
                "mentionsReader": true,
                "expression": null,
            })
        );

        let deleted = reply_of(ScopedReplyState::Deleted {
            author_account_id: AccountId::from_bytes([6; 32]),
            author_display_name: None,
            mentions_reader: false,
        });
        assert_eq!(deleted["state"], "deleted");
        assert_eq!(deleted["authorAccountId"], encode_id(&[6; 32]));
        assert!(deleted["authorDisplayName"].is_null());
        assert!(deleted["excerpt"].is_null());
        assert_eq!(deleted["hasAttachments"], false);

        let missing = reply_of(ScopedReplyState::Missing);
        assert_eq!(missing["state"], "missing");
        assert_eq!(missing["targetOperationId"], encode_id(&[5; 32]));
        assert!(missing["authorAccountId"].is_null());
        assert_eq!(missing["mentionsReader"], false);
    }

    /// Test round 1, T20: a reply sent through the desktop reads back with
    /// its target, one naming a message of another channel is refused with
    /// its own code, and the page around a message holds it.
    #[tokio::test]
    async fn a_reply_round_trips_and_a_page_around_holds_its_target() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Reply Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let mut channel_ids = Vec::new();
        for name in ["general", "news"] {
            let channel = state
                .scoped_create_channel(
                    space_id.clone(),
                    name.to_owned(),
                    ScopedChannelAccessChoice::Open,
                    None,
                )
                .await
                .unwrap();
            let channel = serde_json::to_value(channel).unwrap();
            channel_ids.push(channel["channelId"].as_str().unwrap().to_owned());
        }
        let (general, news) = (channel_ids[0].clone(), channel_ids[1].clone());

        let target = state
            .scoped_send_message(space_id.clone(), general.clone(), "lunch?".to_owned())
            .await
            .unwrap();
        let target = serde_json::to_value(target).unwrap()["operationId"]
            .as_str()
            .unwrap()
            .to_owned();
        let reply = state
            .scoped_send_reply(
                space_id.clone(),
                general.clone(),
                "coming".to_owned(),
                target.clone(),
            )
            .await
            .unwrap();
        let reply = serde_json::to_value(reply).unwrap()["operationId"]
            .as_str()
            .unwrap()
            .to_owned();

        let page = state
            .scoped_channel_messages(space_id.clone(), general.clone(), None, 16)
            .await
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        let messages = page["messages"].as_array().unwrap();
        let replied = messages
            .iter()
            .find(|message| message["createOperationId"] == reply.as_str())
            .unwrap();
        assert_eq!(replied["replyTo"]["targetOperationId"], target.as_str());
        assert_eq!(replied["replyTo"]["state"], "available");
        assert_eq!(replied["replyTo"]["excerpt"], "lunch?");
        assert_eq!(replied["replyTo"]["mentionsReader"], false);
        let original = messages
            .iter()
            .find(|message| message["createOperationId"] == target.as_str())
            .unwrap();
        assert!(original["replyTo"].is_null());

        assert!(matches!(
            state
                .scoped_send_reply(
                    space_id.clone(),
                    news.clone(),
                    "wrong channel".to_owned(),
                    target.clone(),
                )
                .await,
            Err(DesktopStateError::Scoped(
                ScopedErrorKind::ReplyTargetOutsideChannel
            ))
        ));
        assert!(matches!(
            state
                .scoped_send_reply(
                    space_id.clone(),
                    general.clone(),
                    "bad id".to_owned(),
                    "zz".to_owned(),
                )
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));

        let around = state
            .scoped_channel_messages_around(space_id.clone(), general.clone(), target.clone(), 10)
            .await
            .unwrap();
        let around = serde_json::to_value(around).unwrap();
        let around_ids: Vec<&str> = around["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["createOperationId"].as_str().unwrap())
            .collect();
        assert!(around_ids.contains(&target.as_str()));
        assert_eq!(around["hasNewer"], false);
        assert!(around["nextCursor"].is_null());
        assert!(matches!(
            state
                .scoped_channel_messages_around(space_id, general, "ab".repeat(32), 10)
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NotFound))
        ));
    }

    /// Plan slice S47b: a member row carries the member's display name, and
    /// `null` for a member this device holds no name of. Test round 1, T9: it
    /// also states the member's profile photo (`hasAvatar`, and the card's
    /// `profileRevision`, `null` while no card is held).
    #[test]
    fn scoped_space_member_dto_carries_the_display_name() {
        let member = |display_name: Option<&str>| ScopedSpaceMember {
            account_id: AccountId::from_bytes([3; 32]),
            is_owner: false,
            is_local: false,
            display_name: display_name.map(str::to_owned),
            membership_operation_id: RoomOperationId::from_bytes([4; 32]),
            is_admin: false,
            role_ids: Vec::new(),
            has_avatar: false,
            profile_revision: None,
            photo_hash: None,
            automated: false,
            ai_operated: false,
        };

        let named = serde_json::to_value(scoped_space_member_dto(member(Some("Ada")))).unwrap();
        assert_eq!(named["displayName"], "Ada");
        assert_eq!(named["accountId"], "03".repeat(32));
        assert_eq!(named["hasAvatar"], false);
        let unnamed = serde_json::to_value(scoped_space_member_dto(member(None))).unwrap();
        assert!(unnamed["displayName"].is_null());
        assert!(unnamed["profileRevision"].is_null());
        let mut keys: Vec<&String> = unnamed.as_object().unwrap().keys().collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "accountId",
                "aiOperated",
                "automated",
                "displayName",
                "hasAvatar",
                "isAdmin",
                "isLocal",
                "isOwner",
                "membershipOperationId",
                "photoHash",
                "profileRevision",
                "roleIds",
            ]
        );

        let with_photo = ScopedSpaceMember {
            has_avatar: true,
            profile_revision: Some(7),
            photo_hash: Some([9; 32]),
            ..member(Some("Ada"))
        };
        let with_photo = serde_json::to_value(scoped_space_member_dto(with_photo)).unwrap();
        assert_eq!(with_photo["hasAvatar"], true);
        assert_eq!(with_photo["profileRevision"], 7);
        assert_eq!(with_photo["photoHash"], "09".repeat(32));
    }

    #[tokio::test]
    async fn message_pages_follow_the_next_cursor_to_the_oldest_message() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Paging Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let created_channel = serde_json::to_value(created_channel).unwrap();
        let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();
        for text in ["first", "second", "third"] {
            state
                .scoped_send_message(space_id.clone(), channel_id.clone(), text.to_owned())
                .await
                .unwrap();
        }

        let mut texts = Vec::new();
        let mut before = None;
        loop {
            let page = state
                .scoped_channel_messages(space_id.clone(), channel_id.clone(), before, 2)
                .await
                .unwrap();
            let page = serde_json::to_value(page).unwrap();
            for message in page["messages"].as_array().unwrap() {
                texts.push(message["content"]["text"].as_str().unwrap().to_owned());
            }
            let Some(cursor) = page["nextCursor"].as_str() else {
                break;
            };
            assert_eq!(cursor.len(), 2 * ScopedMessageCursor::ENCODED_BYTES);
            before = Some(cursor.to_owned());
        }
        // Sends inside one millisecond tie on `created_at_ms` and then order
        // by operation id, so only the set is fixed: every message exactly
        // once across the pages.
        texts.sort_unstable();
        assert_eq!(texts, ["first", "second", "third"]);
    }

    #[tokio::test]
    async fn bad_ids_and_cursor_are_rejected_as_invalid_input() {
        let (_directory, state) = ready_state().await;

        assert!(matches!(
            state
                .scoped_space_channels("not-a-valid-id".to_owned())
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
        assert!(matches!(
            state
                .scoped_space_members_page("short".to_owned(), None, 500)
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));

        let created = state
            .scoped_create_space("Bad Cursor Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let created_channel = serde_json::to_value(created_channel).unwrap();
        let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();

        assert!(matches!(
            state
                .scoped_channel_messages(
                    space_id.clone(),
                    channel_id.clone(),
                    Some("not-a-real-cursor".to_owned()),
                    16,
                )
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
        assert!(matches!(
            state
                .scoped_edit_message(
                    space_id,
                    channel_id,
                    "bad-operation-id".to_owned(),
                    "x".to_owned(),
                    None,
                )
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
    }
}
