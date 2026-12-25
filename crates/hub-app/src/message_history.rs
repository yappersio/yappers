use std::collections::BTreeMap;
mod mailbox;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec, LimitError},
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_CONTENT_TYPE,
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE, DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        DIRECT_MESSAGE_GIF_CONTENT_TYPE, DIRECT_MESSAGE_PIN_CONTENT_TYPE,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE, DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE, DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessage,
        DirectMessageAttachment, DirectMessageAttachments, DirectMessageAttachmentsExt,
        DirectMessageAttachmentsText, DirectMessageDelete, DirectMessageEdit, DirectMessageExt,
        DirectMessageGif, DirectMessagePoll, DirectMessagePollEnd, DirectMessagePollVote,
        DirectMessageReaction, DirectMessageText, POLL_CHOICE_BITS, POLL_OPTIONS, PollChoices,
        PollExt, PollMarker, PollOptions, PollQuestion, poll_fallback_text, validate_poll_options,
        validate_poll_question,
    },
    dm_history::{
        DecodedDmHistoryEntry, DmHistoryDelete, DmHistoryEdit, DmHistoryEditExt, DmHistoryEntry,
        DmHistoryMessage, DmHistoryPin, DmHistoryPoll, DmHistoryPollEnd, DmHistoryPollVote,
        DmHistoryReaction, DmHistoryRead,
    },
    giphy::GiphyGif,
    ids::{AccountId, ContentId, DeliveryId, DeviceId, PacketId},
    packet::PacketEnvelope,
    sticker::{STICKER_MAX_BYTES, StickerMarker},
    wire::{ActivityDirection, ContentType, ContentTypeError, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, LocalMessageDirection, LocalMessageError, open_local_message,
    open_local_message_body,
};
use hub_store::{
    ArchivedEdit, ArchivedMessage, ArchivedMessageBody, DmPinCursor, MessageArchiveCursor,
    MessageArchiveHistoryEntry, MessageArchivePage, MessageArchiveStoreError, MessageArchiveUsage,
    OutboxStoreError, ParkedUnknownCategory,
};

use crate::{
    HubApp, SharedContentKind,
    dm_attachments::direct_message_attachment_is_local,
    shared_content::{
        MAX_SHARED_CONTENT_PAGE, MAX_SHARED_CONTENT_SCAN, SHARED_CONTENT_SCAN_PAGE, message_links,
    },
    supported_friend_content::shows_placeholder,
};

pub(crate) fn is_direct_message_packet(envelope: &PacketEnvelope) -> bool {
    envelope.kind == hub_core::wire::PacketKind::GENERIC
        && matches!(
            envelope.content_type.as_str(),
            DIRECT_MESSAGE_CONTENT_TYPE
                | DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
                | DIRECT_MESSAGE_GIF_CONTENT_TYPE
                | DIRECT_MESSAGE_EDIT_CONTENT_TYPE
                | DIRECT_MESSAGE_DELETE_CONTENT_TYPE
                | DIRECT_MESSAGE_REACTION_CONTENT_TYPE
                | DIRECT_MESSAGE_PIN_CONTENT_TYPE
                | DIRECT_MESSAGE_POLL_CONTENT_TYPE
                | DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE
                | DIRECT_MESSAGE_POLL_END_CONTENT_TYPE
        )
        || envelope.content_type.as_str() == hub_core::webxdc::WEBXDC_UPDATE_CONTENT_TYPE
}

/// How many characters of the replied-to message's first line a reply's
/// excerpt keeps (test round 1, T20), in Space channels and DMs alike.
pub(crate) const REPLY_EXCERPT_CHARS: usize = 120;

/// The excerpt a reply shows of the message it answers (test round 1, T20):
/// the text's first non-blank line, trimmed, cut to [`REPLY_EXCERPT_CHARS`]
/// characters. Empty for a text that is blank.
#[must_use]
pub(crate) fn reply_excerpt(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(REPLY_EXCERPT_CHARS)
        .collect()
}

/// Decrypted device-local message body and its authenticated visible selectors.
#[derive(Clone, PartialEq, Eq)]
pub struct ConversationMessage {
    pub peer_account_id: AccountId,
    pub direction: LocalMessageDirection,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub created_at_ms: u64,
    pub admitted_at_ms: u64,
    pub archive_seq: u64,
    /// The opaque cursor of the page just older than this message
    /// (P-MULTI-DEVICE-DM, D3), for a reader that keeps only part of what it
    /// loaded and pages on from its oldest kept message.
    pub page_cursor: String,
    /// The DM's text, or a DM with files its caption: as its author last
    /// edited it (P-MULTI-DEVICE-DM, D4).
    pub text: String,
    /// When its author last edited the DM, `None` for one never edited.
    pub edited_at_ms: Option<u64>,
    /// This device cannot open the DM: `text` and `attachments` are empty, and it shows as a
    /// placeholder (code review app-sync-dm #4).
    pub unreadable: bool,
    /// The DM this one answers (test round 1, T20), `None` for one that
    /// answers nothing.
    pub reply_to: Option<ConversationReply>,
    /// The files the DM carries (test round 1, T29h), in the order its
    /// sender picked them; empty for a DM that carries none.
    pub attachments: Vec<ConversationAttachment>,
    /// The GIPHY reference a GIF DM carries, `None` for every other DM and
    /// for a GIF whose reference does not validate.
    pub gif: Option<ConversationGif>,
    /// A GIF reference that does not validate: the row shows "GIF
    /// unavailable" and never an image or a URL.
    pub gif_invalid: bool,
    /// The sticker a DM's one file is (review M4), `None` for every other DM
    /// and for a marker whose file cannot be a sticker.
    pub sticker: Option<ConversationSticker>,
    pub reactions: Vec<ConversationReaction>,
    /// A poll this DM carries, `None` for a message that is not one or whose
    /// definition this device does not hold; the fallback text always shows.
    pub poll: Option<ConversationPoll>,
    /// #142: whether the shared pin register says this DM is pinned.
    pub pinned: bool,
    /// #142: when the newest pin action on this DM was stamped, 0 when it is not pinned.
    pub pinned_at_ms: u64,
    /// #142: whether this account made the newest pin action, false when it is not pinned.
    pub pinned_by_me: bool,
    /// #182: a friend's shared copy, never counted as unread.
    pub friend_copy: bool,
    /// The author forwarded this DM from another chat (its even field 32): a label only, which
    /// names neither the original author nor the chat.
    pub forwarded: bool,
    /// The link preview its sender embedded (`hub_core::link_preview`), only when it passes
    /// every reader check against the text as last edited; its thumbnail names one of
    /// `attachments` by index, which a reader shows in the card and not as a file.
    pub link_preview: Option<hub_core::link_preview::LinkPreview>,
    /// The video posters its sender embedded (`hub_core::video_poster`), only when every pair
    /// passes the reader check against `attachments`; each names a video and its poster file by
    /// index, and a reader shows the poster on the video and not as a file.
    pub video_posters: Vec<hub_core::video_poster::VideoPoster>,
    /// Its author's AI agent wrote it for them through one of their bots (the DM's even field
    /// 38, signed with it): a reader shows "sent by <bot> for <author>".
    pub ai_sent: Option<hub_core::direct_message::AiSentMark>,
}

/// One message of the shared pinned list (#142), with when it was pinned and
/// whether this account made the newest pin action.
#[derive(Clone, PartialEq, Eq)]
pub struct PinnedConversationMessage {
    pub message: ConversationMessage,
    pub pinned_at_ms: u64,
    pub pinned_by_me: bool,
}

/// Opened present winners only. Actor ids identify the two participants;
/// no device-local key or sealed row binding leaves the App.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationReaction {
    pub emoji: String,
    pub reactors: Vec<AccountId>,
}

/// A DM poll's decoded read model: the definition, the maintained tally and
/// the reader's own latest vote, in one point-read shape for the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationPoll {
    pub question: String,
    pub options: Vec<String>,
    pub multiple: bool,
    pub show_voters: bool,
    /// The author's scheduled end, `None` for a poll with no scheduled end.
    pub ends_at_ms: Option<u64>,
    /// The author's early end, `None` while it is live.
    pub ended_at_ms: Option<u64>,
    /// One count per option, in the definition's order.
    pub counts: Vec<u32>,
    /// Voters with at least one choice, not total selections.
    pub total_votes: u32,
    /// This account's whole current choice set; bit `i` means option `i`.
    pub my_choices: PollChoices,
    /// Whether this account may still vote or change its vote.
    pub can_vote: bool,
    /// Whether this account wrote the poll message and may still end it.
    pub can_end: bool,
}

/// One file a DM carries (test round 1, T29h): what its sender claims about
/// it -- name, media type, size -- and whether this device holds its
/// ciphertext, the sender's own copy or one this device downloaded. The key
/// that opens it never leaves hub-app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationAttachment {
    pub content_id: ContentId,
    pub file_name: String,
    pub media_type: String,
    pub plaintext_bytes: u64,
    pub available: bool,
    /// It waits for a holder and is fetched again without anyone asking
    /// (`crate::dm_attachment_retries`); never set on an `available` one.
    pub wait: Option<crate::ScopedAttachmentWait>,
}

/// One validated GIPHY reference a DM GIF carries: plain display strings, no
/// key and no bytes. The title is third-party text and is never linkified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationGif {
    pub id: String,
    pub title: String,
    pub animated_url: String,
    pub still_url: String,
    pub width: u16,
    pub height: u16,
}

impl From<GiphyGif> for ConversationGif {
    fn from(gif: GiphyGif) -> Self {
        Self {
            id: gif.id.as_str().to_owned(),
            title: gif.title.as_str().to_owned(),
            animated_url: gif.animated_url.as_str().to_owned(),
            still_url: gif.still_url.as_str().to_owned(),
            width: gif.width,
            height: gif.height,
        }
    }
}

/// A DM sticker's marker as a conversation shows it (review M4): the title,
/// the dimensions and the id its bytes must hash to before they show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationSticker {
    pub title: String,
    pub width: u16,
    pub height: u16,
    pub sticker_id: [u8; 32],
    /// The public pack the sender sent it from, when they attached one.
    pub pack: Option<hub_core::sticker::StickerPackRef>,
}

impl From<StickerMarker> for ConversationSticker {
    fn from(marker: StickerMarker) -> Self {
        Self {
            title: marker.title.as_str().to_owned(),
            width: marker.width,
            height: marker.height,
            sticker_id: marker.sticker_id,
            pack: marker.ext.pack,
        }
    }
}

/// Whether `marker` may stand for `attachments` (review M4): a valid marker
/// on exactly one WebP within the sticker bound. The bytes themselves are
/// checked against the id where they are read.
pub(crate) fn sticker_fits(
    marker: &StickerMarker,
    attachments: &[DirectMessageAttachment],
) -> bool {
    marker.validate().is_ok()
        && matches!(attachments, [file]
            if file.media_type.as_str() == "image/webp" && file.plaintext_bytes <= STICKER_MAX_BYTES)
}

/// What an expression reply quotes instead of a third-party title: the UI
/// localizes `GIF` and `Sticker`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversationExpression {
    Gif,
    Sticker,
}

/// One file or link shared in a DM conversation (test round 1, T23), with
/// the DM that shares it: `delivery_id` is the id its conversation message
/// carries, which [`MessageHistoryUseCases::page_around`] jumps to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectMessageSharedEntry {
    pub delivery_id: DeliveryId,
    pub direction: LocalMessageDirection,
    pub created_at_ms: u64,
    pub item: DirectMessageSharedItem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectMessageSharedItem {
    Attachment(ConversationAttachment),
    Link(String),
}

/// One page of a DM conversation's shared content (test round 1, T23),
/// newest first; `next_before` resumes older messages as a conversation
/// page's does, `None` once the oldest was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectMessageSharedContentPage {
    pub entries: Vec<DirectMessageSharedEntry>,
    pub next_before: Option<String>,
}

/// An archived DM opened (test round 1, T29h): its text, and the files it
/// carries with the keys that open them.
pub(crate) struct OpenedDirectMessage {
    pub(crate) text: String,
    pub(crate) attachments: Vec<DirectMessageAttachment>,
    /// The message carries a poll marker: its definition travels as its own
    /// packet and may not have arrived yet.
    pub(crate) poll: bool,
    pub(crate) gif: Option<ConversationGif>,
    pub(crate) gif_invalid: bool,
    /// The DM's sticker marker, kept only when [`sticker_fits`] its file.
    pub(crate) sticker: Option<StickerMarker>,
    /// The DM carries the forwarded label.
    pub(crate) forwarded: bool,
    /// The DM's AI-sent mark (a text DM only).
    pub(crate) ai_sent: Option<hub_core::direct_message::AiSentMark>,
    /// The link preview its sender embedded, unchecked: a reader takes it only through
    /// [`crate::readable_link_preview`] against the text as last edited.
    pub(crate) link_preview: Option<hub_core::link_preview::LinkPreview>,
    /// The video posters its sender embedded, unchecked: a reader takes them only through
    /// [`hub_core::video_poster::readable_video_posters`].
    pub(crate) video_posters: Option<hub_core::video_poster::VideoPosters>,
}

impl OpenedDirectMessage {
    /// What a reply to this DM quotes: its text, or for a DM that carries
    /// files and says nothing, its first file's name. A GIF quotes nothing
    /// here; [`Self::reply_expression`] names it.
    fn excerpt_source(&self) -> &str {
        if self.gif.is_some() || self.gif_invalid || self.sticker.is_some() {
            return "";
        }
        match self.attachments.first() {
            Some(attachment) if self.text.trim().is_empty() => attachment.file_name.as_str(),
            _ => &self.text,
        }
    }

    /// The expression a reply to this DM quotes, when it is one.
    fn reply_expression(&self) -> Option<ConversationExpression> {
        if self.gif.is_some() || self.gif_invalid {
            return Some(ConversationExpression::Gif);
        }
        self.sticker
            .is_some()
            .then_some(ConversationExpression::Sticker)
    }
}

/// The DM a conversation message answers (test round 1, T20), resolved from
/// what this device's archive holds when the page is read, so an answered
/// DM of a cleared conversation reads as missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationReply {
    /// The answered DM's delivery id, the id its conversation message
    /// carries.
    pub delivery_id: DeliveryId,
    pub state: ConversationReplyState,
    /// `Some` when the answered DM is an expression: the reply strip shows
    /// the localized word instead of a third-party title.
    pub expression: Option<ConversationExpression>,
}

/// Whether a reply's target is at hand (test round 1, T20): archived here,
/// or missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConversationReplyState {
    /// The answered DM is archived in this conversation: who wrote it --
    /// the local account for an outgoing one, the peer for an incoming one --
    /// its excerpt ([`reply_excerpt`]), and whether the reply mentions the
    /// local account: an incoming reply to one of its own DMs does, as a
    /// Discord reply pings the author it answers.
    Available {
        author_account_id: AccountId,
        excerpt: String,
        mentions_reader: bool,
    },
    /// No DM of this conversation is archived under the id: never received,
    /// removed by clearing, deleted by its author (P-MULTI-DEVICE-DM, D4), or
    /// named from another conversation, which reads exactly the same.
    Missing,
}

/// One bounded newest-first device-local conversation page, ordered by when
/// each message was written (P-MULTI-DEVICE-DM, D3). `next_before` is the
/// opaque cursor the next older page starts from, `None` once the oldest was
/// read; `read_through_seq` is in archive sequence, which unread counting
/// keeps.
#[derive(Clone, PartialEq, Eq)]
pub struct ConversationHistoryPage {
    pub messages: Vec<ConversationMessage>,
    pub next_before: Option<String>,
    pub read_through_seq: Option<u64>,
    pub read_through_created_at_ms: Option<u64>,
}

/// The conversation page that holds one DM (test round 1, T20), for jumping
/// to a replied-to DM that is not loaded yet: at most half the page newer
/// than it, then it and older ones, and whether messages newer than the page
/// remain.
#[derive(Clone, PartialEq, Eq)]
pub struct ConversationAroundPage {
    pub page: ConversationHistoryPage,
    pub has_newer: bool,
}

/// P-FORWARD-COMPAT: a DM a newer build sent that this one parked, shown as
/// a row saying it needs a newer version (`crate::supported_friend_content`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationPlaceholder {
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub content_type: String,
    pub created_at_ms: u64,
}

/// What one outgoing DM carries: its content type and canonical plaintext.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectMessageDraft {
    pub content_type: ContentType,
    pub payload: Vec<u8>,
}

impl DirectMessageDraft {
    /// This draft labelled as forwarded from another chat: the DM's even extension field 32, a
    /// display-only label that names neither the original author nor the chat (an older build
    /// shows the DM without it). Only a DM with text or with files is forwarded; a poll's
    /// fallback, a mini app and every other content type are
    /// [`MessageHistoryError::NotForwardable`]. The id salt, and so the delivery id, stays.
    pub fn into_forwarded(self) -> Result<Self, MessageHistoryError> {
        let payload = match self.content_type.as_str() {
            DIRECT_MESSAGE_CONTENT_TYPE => {
                let mut body = decode_canonical_body::<DirectMessage>(&self.payload)?;
                if body.ext.poll.is_some() {
                    return Err(MessageHistoryError::NotForwardable);
                }
                body.ext.forwarded = Some(());
                encode_canonical_body(&body)?
            }
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => {
                let mut body = decode_canonical_body::<DirectMessageAttachments>(&self.payload)?;
                if body.ext.app.is_some() {
                    return Err(MessageHistoryError::NotForwardable);
                }
                body.ext.forwarded = Some(());
                encode_canonical_body(&body)?
            }
            _ => return Err(MessageHistoryError::NotForwardable),
        };
        Ok(Self {
            content_type: self.content_type,
            payload,
        })
    }

    /// This text DM marked as written by the author's AI agent through `mark`'s bot: the DM's
    /// even extension field 38, signed with it (an older build shows the text alone). A
    /// marked DM carries no link preview; only a plain text DM is marked, anything else is
    /// [`MessageHistoryError::NotForwardable`]. The delivery id stays.
    pub fn into_ai_sent(
        self,
        mark: hub_core::direct_message::AiSentMark,
    ) -> Result<Self, MessageHistoryError> {
        if self.content_type.as_str() != DIRECT_MESSAGE_CONTENT_TYPE {
            return Err(MessageHistoryError::NotForwardable);
        }
        let mut body = decode_canonical_body::<DirectMessage>(&self.payload)?;
        if body.ext.poll.is_some() {
            return Err(MessageHistoryError::NotForwardable);
        }
        body.ext.link_preview = None;
        body.ext.ai_sent = Some(mark);
        Ok(Self {
            content_type: self.content_type,
            payload: encode_canonical_body(&body)?,
        })
    }
}

impl DirectMessageDraft {
    /// This draft carrying `preview`, the preview of a link in its text that its sender built
    /// (the DM's even extension field 34): a DM with text, or one with files whose thumbnail
    /// `preview.thumbnail` names. A preview that would not pass a reader's checks against this
    /// draft's own text and files, or a draft of any other content type, is
    /// [`MessageHistoryError::InvalidLinkPreview`].
    pub fn with_link_preview(
        self,
        preview: hub_core::link_preview::LinkPreview,
    ) -> Result<Self, MessageHistoryError> {
        let payload = match self.content_type.as_str() {
            DIRECT_MESSAGE_CONTENT_TYPE => {
                let mut body = decode_canonical_body::<DirectMessage>(&self.payload)?;
                if body.ext.poll.is_some()
                    || preview.thumbnail.is_some()
                    || preview.for_message(body.text.as_str(), &[]).is_err()
                {
                    return Err(MessageHistoryError::InvalidLinkPreview);
                }
                body.ext.link_preview = Some(preview);
                encode_canonical_body(&body)?
            }
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => {
                let mut body = decode_canonical_body::<DirectMessageAttachments>(&self.payload)?;
                let files =
                    crate::link_preview::dm_preview_attachments(body.attachments.as_slice());
                if body.ext.app.is_some()
                    || body.ext.sticker.is_some()
                    || preview.for_message(body.text.as_str(), &files).is_err()
                {
                    return Err(MessageHistoryError::InvalidLinkPreview);
                }
                body.ext.link_preview = Some(preview);
                encode_canonical_body(&body)?
            }
            _ => return Err(MessageHistoryError::InvalidLinkPreview),
        };
        Ok(Self {
            content_type: self.content_type,
            payload,
        })
    }
}

impl DirectMessageDraft {
    /// This draft carrying `posters` (the DM's even extension field 36): pairs of file indexes,
    /// a video and its poster, a JPEG the sender drew. Only a DM with files takes them, and only
    /// when every pair passes a reader's check against this draft's own files; an empty list
    /// leaves the draft as it is. Anything else is [`MessageHistoryError::InvalidVideoPosters`].
    pub fn with_video_posters(
        self,
        posters: &[hub_core::video_poster::VideoPoster],
    ) -> Result<Self, MessageHistoryError> {
        if posters.is_empty() {
            return Ok(self);
        }
        if self.content_type.as_str() != DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE {
            return Err(MessageHistoryError::InvalidVideoPosters);
        }
        let mut body = decode_canonical_body::<DirectMessageAttachments>(&self.payload)?;
        let files = crate::link_preview::dm_preview_attachments(body.attachments.as_slice());
        if body.ext.app.is_some()
            || body.ext.sticker.is_some()
            || hub_core::video_poster::validate_video_posters(posters, &files).is_err()
        {
            return Err(MessageHistoryError::InvalidVideoPosters);
        }
        body.ext.video_posters = Some(
            hub_core::video_poster::VideoPosters::new(posters.to_vec())
                .map_err(|_| MessageHistoryError::InvalidVideoPosters)?,
        );
        Ok(Self {
            content_type: self.content_type,
            payload: encode_canonical_body(&body)?,
        })
    }
}

/// A poll's fallback message and the definition it owes, which the
/// message's own commit keeps until the definition is held.
pub struct PollMessageDraft {
    pub message: DirectMessageDraft,
    pub owed: DirectMessagePoll,
}

pub struct MessageHistoryUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> MessageHistoryUseCases<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    /// The newest-first page of the conversation with `peer` older than the
    /// opaque cursor `before`, a previous page's `next_before`; the newest
    /// page without one. A cursor this module did not hand out is
    /// [`MessageHistoryError::InvalidCursor`].
    pub fn page(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        before: Option<&str>,
        limit: usize,
    ) -> Result<ConversationHistoryPage, MessageHistoryError> {
        let before = before.map(decode_page_cursor).transpose()?;
        let page = self
            .app
            .store()
            .message_archive()
            .page(local_account, peer, before, limit)?;
        self.open_page(device, local_account, peer, page, true)
    }

    /// The newest page of the conversation with `peer` cut to what a DM list row shows: its
    /// newest DM and the unread incoming DMs past both read marks (D4-02).
    pub fn summary_page(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        limit: usize,
    ) -> Result<ConversationHistoryPage, MessageHistoryError> {
        let mut page = self
            .app
            .store()
            .message_archive()
            .page(local_account, peer, None, limit)?;
        // A device none of the whole page was sealed for opens no row, as it opens no page;
        // told from the rows' device binding, which opens nothing.
        let for_this_device = page
            .messages
            .iter()
            .any(|message| message.binding(device).is_ok());
        // H24: chosen from the sealed rows' own metadata, so a read DM is never opened.
        let (seq, created) = (page.read_through_seq, page.read_through_created_at_ms);
        let mut newest = true;
        page.messages.retain(|message| {
            let keep = newest || unread_incoming(message, seq, created);
            newest = false;
            keep
        });
        page.edits.retain(|edit| {
            page.messages
                .iter()
                .any(|message| message.delivery_id() == edit.target())
        });
        self.open_page(device, local_account, peer, page, !for_this_device)
    }

    /// The DMs `peer` sent `local_account` that this build parked and a
    /// newer one shows (see [`ConversationPlaceholder`]), oldest parked
    /// first, deduplicated across live and mailbox custody. Each retained carrier
    /// category contributes at most [`hub_store::MAX_PARKED_UNKNOWN_PER_PEER`].
    pub fn placeholders(
        &self,
        local_account: AccountId,
        peer: AccountId,
    ) -> Result<Vec<ConversationPlaceholder>, MessageHistoryError> {
        mailbox::placeholders(self.app, local_account, peer)
    }

    /// The page of the conversation with `peer` that holds the DM archived
    /// under `delivery_id` (test round 1, T20;
    /// [`hub_store::MessageArchiveRepository::page_around`]). `None` when no
    /// DM of this conversation is archived under it.
    pub fn page_around(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        delivery_id: DeliveryId,
        limit: usize,
    ) -> Result<Option<ConversationAroundPage>, MessageHistoryError> {
        let Some((page, has_newer)) = self.app.store().message_archive().page_around(
            local_account,
            peer,
            delivery_id,
            limit,
        )?
        else {
            return Ok(None);
        };
        Ok(Some(ConversationAroundPage {
            page: self.open_page(device, local_account, peer, page, true)?,
            has_newer,
        }))
    }

    /// #142: one newest-first page of the shared pinned list of `peer`, by
    /// `(changed_at_ms, pin_delivery_id)` descending.
    pub fn pinned_messages(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        before: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<PinnedConversationMessage>, Option<String>), MessageHistoryError> {
        let before = before.map(decode_pin_cursor).transpose()?;
        let page =
            self.app
                .store()
                .message_archive()
                .pinned_page(local_account, peer, before, limit)?;
        let next = page.next.map(encode_pin_cursor);
        let mut messages = Vec::new();
        let mut edits = Vec::new();
        for (target, changed_at_ms, pin_delivery_id, actor) in page.pins {
            let Some(message) = self
                .app
                .store()
                .message_archive()
                .message(local_account, target)?
                .filter(|message| message.peer_account_id() == peer)
            else {
                continue;
            };
            if let Some(edit) = self
                .app
                .store()
                .message_archive()
                .edit(local_account, target)?
            {
                edits.push(edit);
            }
            messages.push((message, (changed_at_ms, pin_delivery_id, actor)));
        }
        let opened = self.open_page(
            device,
            local_account,
            peer,
            MessageArchivePage {
                messages: messages
                    .iter()
                    .map(|(message, _)| message.clone())
                    .collect(),
                edits,
                next_before: None,
                read_through_seq: None,
                read_through_created_at_ms: None,
            },
            true,
        )?;
        let pinned = opened
            .messages
            .into_iter()
            .zip(messages)
            .map(
                |(message, (_, (changed_at_ms, _, actor)))| PinnedConversationMessage {
                    message,
                    pinned_at_ms: changed_at_ms,
                    pinned_by_me: actor == local_account,
                },
            )
            .collect();
        Ok((pinned, next))
    }

    /// Frames one outgoing DM to `peer` (test round 1, T20): `text` alone,
    /// or a reply to the DM delivered as `reply_to`. A reply to a DM this
    /// device archived in another conversation is refused
    /// ([`MessageHistoryError::ReplyTargetOutsideConversation`]); one to a DM
    /// it does not hold at all is framed anyway, and reads as missing.
    pub fn direct_message(
        &self,
        local_account: AccountId,
        peer: AccountId,
        text: &str,
        reply_to: Option<DeliveryId>,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        hub_core::bounded::check_characters(text, hub_core::limits::MESSAGE_TEXT_CHARS)?;
        if let Some(reply_to) = reply_to {
            self.require_reply_target_in_conversation(local_account, peer, reply_to)?;
        }
        let message = DirectMessage {
            version: WireVersion::new(),
            id_salt: fresh_id_salt()?,
            reply_to,
            text: DirectMessageText::new(text.to_owned())?,
            ext: Default::default(),
        };
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&message)?,
        })
    }

    /// Frames one outgoing DM to `peer` that carries `gif`, answering the DM
    /// delivered as `reply_to` as [`Self::direct_message`] does. The GIF's
    /// id, title and both URLs are validated here, before anything is
    /// encrypted; a failure is [`MessageHistoryError::InvalidGif`].
    pub fn direct_message_gif(
        &self,
        local_account: AccountId,
        peer: AccountId,
        gif: GiphyGif,
        reply_to: Option<DeliveryId>,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        gif.validate()
            .map_err(|_| MessageHistoryError::InvalidGif)?;
        if let Some(reply_to) = reply_to {
            self.require_reply_target_in_conversation(local_account, peer, reply_to)?;
        }
        let message = DirectMessageGif {
            version: WireVersion::new(),
            id_salt: fresh_id_salt()?,
            reply_to,
            gif,
            ext: Default::default(),
        };
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_GIF_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&message)?,
        })
    }

    /// Frames one outgoing DM to `peer` that carries `attachments` (test
    /// round 1, T29h) -- files `crate::stage_direct_message_attachments`
    /// staged -- with `text` as its caption, possibly empty, answering the DM
    /// delivered as `reply_to` as [`Self::direct_message`] does. A caption
    /// longer than a DM with files may carry, or than
    /// [`hub_core::limits::MESSAGE_TEXT_CHARS`] characters, is
    /// [`MessageHistoryError::Limit`].
    pub fn direct_message_with_attachments(
        &self,
        local_account: AccountId,
        peer: AccountId,
        text: &str,
        reply_to: Option<DeliveryId>,
        attachments: Vec<DirectMessageAttachment>,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        hub_core::bounded::check_characters(text, hub_core::limits::MESSAGE_TEXT_CHARS)?;
        if let Some(reply_to) = reply_to {
            self.require_reply_target_in_conversation(local_account, peer, reply_to)?;
        }
        let body = DirectMessageAttachments {
            version: WireVersion::new(),
            id_salt: fresh_id_salt()?,
            reply_to,
            text: DirectMessageAttachmentsText::new(text.to_owned())?,
            attachments: BoundedVec::new(attachments)?,
            ext: Default::default(),
        };
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&body)?,
        })
    }

    /// Frames one outgoing DM to `peer` that carries `attachments`, with `app`
    /// naming one of them as a mini app bundle (note 33, S3). The DM is an
    /// ordinary DM with files, so a build that does not know the extension
    /// shows the bundle as a plain attachment.
    pub fn direct_message_with_app(
        &self,
        local_account: AccountId,
        peer: AccountId,
        text: &str,
        reply_to: Option<DeliveryId>,
        attachments: Vec<DirectMessageAttachment>,
        app: hub_core::webxdc::WebxdcAppMeta,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        hub_core::bounded::check_characters(text, hub_core::limits::MESSAGE_TEXT_CHARS)?;
        if let Some(reply_to) = reply_to {
            self.require_reply_target_in_conversation(local_account, peer, reply_to)?;
        }
        let body = DirectMessageAttachments {
            version: WireVersion::new(),
            id_salt: fresh_id_salt()?,
            reply_to,
            text: DirectMessageAttachmentsText::new(text.to_owned())?,
            attachments: BoundedVec::new(attachments)?,
            ext: hub_core::direct_message::DirectMessageAttachmentsExt {
                app: Some(app),
                ..Default::default()
            },
        };
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&body)?,
        })
    }

    /// Frames one outgoing DM to `peer` that is one sticker (review M4):
    /// `attachment`, the sticker's one WebP that
    /// `crate::stage_direct_message_sticker` staged or reused, carrying
    /// `marker` in the DM's even extension field 2, with no caption,
    /// answering the DM delivered as `reply_to` as [`Self::direct_message`]
    /// does. A marker that does not fit its file is
    /// [`MessageHistoryError::InvalidSticker`].
    pub fn direct_message_sticker(
        &self,
        local_account: AccountId,
        peer: AccountId,
        attachment: DirectMessageAttachment,
        marker: StickerMarker,
        reply_to: Option<DeliveryId>,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        if !sticker_fits(&marker, std::slice::from_ref(&attachment)) {
            return Err(MessageHistoryError::InvalidSticker);
        }
        if let Some(reply_to) = reply_to {
            self.require_reply_target_in_conversation(local_account, peer, reply_to)?;
        }
        let body = DirectMessageAttachments {
            version: WireVersion::new(),
            id_salt: fresh_id_salt()?,
            reply_to,
            text: DirectMessageAttachmentsText::new(String::new())?,
            attachments: BoundedVec::new(vec![attachment])?,
            ext: DirectMessageAttachmentsExt {
                sticker: Some(marker),
                ..Default::default()
            },
        };
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&body)?,
        })
    }

    pub fn reaction_draft(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        emoji: &str,
        present: bool,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        let message = self
            .app
            .store()
            .message_archive()
            .message(local_account, target)?
            .filter(|message| message.peer_account_id() == peer)
            .ok_or(MessageHistoryError::ReactionTargetUnavailable)?;
        message.binding(device)?;
        let emoji = hub_core::channel_reaction::ChannelReactionEmoji::new(emoji.to_owned())?;
        // D1-01: the record is this account's whole set on the target, the one this device
        // holds with `emoji` added or withdrawn, one revision past it.
        let held = self
            .app
            .store()
            .message_archive()
            .reactions(local_account, peer, target)?
            .into_iter()
            .find(|row| row.reactor() == local_account)
            .map(|row| row.open(device))
            .transpose()?;
        let mut emojis = held
            .as_ref()
            .map(|held| held.emojis.as_slice().to_vec())
            .unwrap_or_default();
        match (emojis.iter().position(|held| *held == emoji), present) {
            (None, true) => {
                if emojis.len() >= hub_core::direct_message::MAX_DM_REACTION_EMOJI {
                    return Err(MessageHistoryError::ReactionAtCapacity);
                }
                emojis.push(emoji);
                emojis.sort_by(|first, second| first.as_str().cmp(second.as_str()));
            }
            (Some(at), false) => {
                emojis.remove(at);
            }
            (Some(_), true) | (None, false) => {}
        }
        let body = DirectMessageReaction {
            version: WireVersion::new(),
            target,
            emojis: BoundedVec::new(emojis)?,
            revision: held.map_or(1, |held| {
                held.revision
                    .saturating_add(1)
                    .min(hub_core::direct_message::MAX_REACTION_REVISION)
            }),
            ext: Default::default(),
        };
        let payload = encode_canonical_body(&body)?;
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_REACTION_CONTENT_TYPE.to_owned())?,
            payload,
        })
    }

    /// Frames the fallback message of a new poll: a normal DM whose text is
    /// exactly `Poll: <question> (update to vote)` and whose even extension
    /// field 8 marks it for this build, with the definition it owes. Every
    /// bound is checked here, before anything is sent; the definition's
    /// target is set when the message's delivery is allocated.
    #[allow(clippy::too_many_arguments)]
    pub fn poll_message_draft(
        &self,
        local_account: AccountId,
        peer: AccountId,
        question: &str,
        options: Vec<String>,
        multiple: bool,
        show_voters: bool,
        ends_at_ms: Option<u64>,
    ) -> Result<PollMessageDraft, MessageHistoryError> {
        let _ = (local_account, peer);
        let question = PollQuestion::new(question.to_owned())?;
        validate_poll_question(&question)?;
        let mut options_bounded = Vec::with_capacity(options.len());
        for option in options {
            options_bounded.push(hub_core::bounded::BoundedString::new(option)?);
        }
        let options: PollOptions = BoundedVec::new(options_bounded)?;
        validate_poll_options(&options)?;
        let message = DirectMessage {
            version: WireVersion::new(),
            id_salt: fresh_id_salt()?,
            reply_to: None,
            text: DirectMessageText::new(poll_fallback_text(question.as_str()))?,
            ext: DirectMessageExt {
                poll: Some(PollMarker {
                    version: WireVersion::new(),
                }),
                ..Default::default()
            },
        };
        Ok(PollMessageDraft {
            message: DirectMessageDraft {
                content_type: ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned())?,
                payload: encode_canonical_body(&message)?,
            },
            owed: DirectMessagePoll {
                version: WireVersion::new(),
                target: DeliveryId::from_bytes([0; 16]),
                question,
                options,
                multiple,
                show_voters,
                ends_at_ms,
                ext: PollExt::default(),
            },
        })
    }

    /// Frames the definition the own poll message `target` still owes: only
    /// a message this device sent with an owed definition has one, and a
    /// message that holds a definition owes nothing.
    pub fn poll_definition_draft(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        let archive = self.app.store().message_archive();
        if archive
            .poll_definition(local_account, peer, target)?
            .is_some()
        {
            return Err(MessageHistoryError::PollAlreadyDefined);
        }
        let body = archive
            .owed_poll_definition(device, local_account, peer, target)?
            .ok_or(MessageHistoryError::PollTargetUnavailable)?;
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_POLL_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&body)?,
        })
    }

    /// The (peer, poll message) pairs whose definition this device still
    /// owes, for a start that finishes them.
    pub fn owed_poll_targets(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
    ) -> Result<Vec<(AccountId, DeliveryId)>, MessageHistoryError> {
        Ok(self
            .app
            .store()
            .message_archive()
            .owed_poll_definitions(device, local_account)?
            .into_iter()
            .map(|owed| (owed.peer_account_id, owed.poll.target))
            .collect())
    }

    /// Frames this account's whole current choice set for the poll message
    /// `target`, checked against the held definition and the effective end.
    pub fn poll_vote_draft(
        &self,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        choices: PollChoices,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        let archive = self.app.store().message_archive();
        let definition = archive
            .poll_definition(local_account, peer, target)?
            .ok_or(MessageHistoryError::PollTargetUnavailable)?;
        if choices & !POLL_CHOICE_BITS != 0 {
            return Err(MessageHistoryError::PollInvalidChoices);
        }
        let option_count = definition.options().as_slice().len();
        if (0..POLL_OPTIONS).any(|option| option >= option_count && choices & (1 << option) != 0) {
            return Err(MessageHistoryError::PollInvalidChoices);
        }
        if !definition.multiple() && choices.count_ones() > 1 {
            return Err(MessageHistoryError::PollInvalidChoices);
        }
        let now = message_history_now_ms()?;
        let tally = archive.poll_tally(local_account, peer, target)?;
        let author_end = tally
            .as_ref()
            .map(|tally| tally.ended_at_ms())
            .filter(|ended| *ended != 0);
        if poll_is_closed(definition.ends_at_ms(), author_end, now) {
            return Err(MessageHistoryError::PollClosed);
        }
        let body = DirectMessagePollVote {
            version: WireVersion::new(),
            target,
            choices,
            ext: Default::default(),
        };
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&body)?,
        })
    }

    /// Frames the author's early end of the poll message `target`.
    pub fn poll_end_draft(
        &self,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        let message = self
            .app
            .store()
            .message_archive()
            .message(local_account, target)?
            .filter(|message| message.peer_account_id() == peer)
            .ok_or(MessageHistoryError::PollTargetUnavailable)?;
        if message.direction() != LocalMessageDirection::Outgoing {
            return Err(MessageHistoryError::PollNotAuthor);
        }
        let archive = self.app.store().message_archive();
        let definition = archive
            .poll_definition(local_account, peer, target)?
            .ok_or(MessageHistoryError::PollTargetUnavailable)?;
        if archive.poll_end(local_account, peer, target)?.is_some() {
            return Err(MessageHistoryError::PollAlreadyEnded);
        }
        let now = message_history_now_ms()?;
        if poll_is_closed(definition.ends_at_ms(), None, now) {
            return Err(MessageHistoryError::PollClosed);
        }
        let body = DirectMessagePollEnd {
            version: WireVersion::new(),
            target,
            ext: Default::default(),
        };
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_POLL_END_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&body)?,
        })
    }

    /// Polls: the accounts whose latest choices on the DM poll `target`
    /// include `option`, at most `limit`, empty when the poll hides voters.
    pub fn poll_voters(
        &self,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        option: usize,
        limit: usize,
    ) -> Result<Vec<AccountId>, MessageHistoryError> {
        let archive = self.app.store().message_archive();
        let definition = archive
            .poll_definition(local_account, peer, target)?
            .ok_or(MessageHistoryError::PollTargetUnavailable)?;
        if !definition.show_voters() {
            return Ok(Vec::new());
        }
        if option >= definition.options().as_slice().len() {
            return Err(MessageHistoryError::PollInvalidChoices);
        }
        Ok(archive
            .poll_votes(local_account, peer, target)?
            .into_iter()
            .filter(|vote| vote.choices() & (1 << option) != 0)
            .map(|vote| vote.voter())
            .take(limit.clamp(1, 50))
            .collect())
    }

    fn opened_reactions(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<Vec<ConversationReaction>, MessageHistoryError> {
        let mut opened: BTreeMap<String, Vec<AccountId>> = BTreeMap::new();
        for row in self
            .app
            .store()
            .message_archive()
            .reactions(local_account, peer, target)?
        {
            let body = match row.open(device) {
                Ok(body) => body,
                Err(error) => {
                    tracing::warn!(%error, "message history: an unreadable reaction was skipped");
                    continue;
                }
            };
            for emoji in body.emojis.as_slice() {
                let actors = opened.entry(emoji.as_str().to_owned()).or_default();
                if !actors.contains(&row.reactor()) {
                    actors.push(row.reactor());
                }
            }
        }
        Ok(opened
            .into_iter()
            .map(|(emoji, mut reactors)| {
                reactors.sort();
                ConversationReaction { emoji, reactors }
            })
            .collect())
    }

    /// The poll read model of one marked message: the definition, the tally and
    /// this account's own vote, three point reads and no voter scan.
    fn opened_poll(
        &self,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        direction: LocalMessageDirection,
    ) -> Result<Option<ConversationPoll>, MessageHistoryError> {
        let archive = self.app.store().message_archive();
        let Some(definition) = archive.poll_definition(local_account, peer, target)? else {
            return Ok(None);
        };
        let tally = archive.poll_tally(local_account, peer, target)?;
        let my_choices = archive
            .poll_vote(local_account, peer, target, local_account)?
            .map_or(0, |vote| vote.choices());
        let option_count = definition.options().as_slice().len();
        let mut counts = Vec::with_capacity(option_count);
        for option in 0..option_count {
            counts.push(
                tally
                    .as_ref()
                    .and_then(|tally| tally.count(option))
                    .unwrap_or(0),
            );
        }
        let ended_at_ms = tally
            .as_ref()
            .map(|tally| tally.ended_at_ms())
            .filter(|ended| *ended != 0);
        let now = hub_core::time::unix_now_ms().unwrap_or(0);
        let scheduled_open = definition
            .ends_at_ms()
            .is_none_or(|end| now <= end.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS));
        let live = ended_at_ms.is_none() && scheduled_open;
        let blocked = self
            .app
            .store()
            .account_block(local_account, peer)
            .map_err(hub_store::MessageArchiveStoreError::from)?
            .is_some();
        Ok(Some(ConversationPoll {
            question: definition.question().to_owned(),
            options: definition
                .options()
                .as_slice()
                .iter()
                .map(|option| option.as_str().to_owned())
                .collect(),
            multiple: definition.multiple(),
            show_voters: definition.show_voters(),
            ends_at_ms: definition.ends_at_ms(),
            ended_at_ms,
            counts,
            total_votes: tally.as_ref().map_or(0, |tally| tally.total_votes()),
            my_choices,
            can_vote: live && !blocked,
            can_end: live && direction == LocalMessageDirection::Outgoing,
        }))
    }

    /// Frames an edit (P-MULTI-DEVICE-DM, D4) of the DM delivered as `target`:
    /// one of the local account's own DMs in the conversation with `peer`,
    /// which this device archives, else
    /// [`MessageHistoryError::ChangeTargetUnavailable`]. `text` replaces its
    /// text, or for a DM that carries files its caption; it may not be blank
    /// ([`MessageHistoryError::EmptyEdit`]) or longer than the DM may carry
    /// ([`MessageHistoryError::Limit`]).
    pub fn edit_draft(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        text: &str,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        let message = self.own_message(local_account, peer, target)?;
        if open_archived(device, &message)?.poll {
            return Err(MessageHistoryError::PollMessageNotEditable);
        }
        if text.trim().is_empty() {
            return Err(MessageHistoryError::EmptyEdit);
        }
        hub_core::bounded::check_characters(text, hub_core::limits::MESSAGE_TEXT_CHARS)?;
        // CLK-A17: one revision above the edit that wins here, so this edit outranks it
        // whatever clock either was signed on.
        let revision = self
            .app
            .store()
            .message_archive()
            .edit(local_account, target)?
            .map_or(0, |winner| winner.revision())
            .saturating_add(1)
            .min(hub_core::direct_message::MAX_EDIT_REVISION);
        let edit = DirectMessageEdit {
            version: WireVersion::new(),
            target,
            text: DirectMessageText::new(text.to_owned())?,
            ext: hub_core::direct_message::DirectMessageEditExt {
                revision: Some(revision),
                ..Default::default()
            },
        };
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_EDIT_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&edit)?,
        })
    }

    /// Frames a delete for everyone of an own archived DM without changing delivery state.
    pub fn prepare_delete_draft(
        &self,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        self.own_message(local_account, peer, target)?;
        let delete = DirectMessageDelete {
            version: WireVersion::new(),
            target,
            ext: Default::default(),
        };
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_DELETE_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&delete)?,
        })
    }

    /// Frames an own DM's delete and durably cancels a still-pending original delivery.
    /// Serializes with retries; callers with a mailbox transport should run its cancellation
    /// path first so it can capture and remove the original's mailbox copy.
    pub async fn delete_draft(
        &self,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<DirectMessageDraft, MessageHistoryError> {
        let lock = self
            .app
            .delivery_lock(target)
            .ok_or(MessageHistoryError::CoordinationUnavailable)?;
        let _guard = lock.lock().await;
        let draft = self.prepare_delete_draft(local_account, peer, target)?;
        let cancelled_at_ms = message_history_now_ms()?;
        self.app.store().outbox().cancel_pending_for_route(
            local_account,
            peer,
            target,
            cancelled_at_ms,
        )?;
        self.app.dm_delivery_settled(target);
        Ok(draft)
    }

    /// The media, files or links shared in the conversation with `peer` (test
    /// round 1, T23), newest first, paged as `crate::shared_content`'s doc
    /// says: `before` resumes where a previous page's `next_before` stopped,
    /// an opaque cursor as a conversation page's. A link counts once per DM;
    /// a file is listed with whether this device holds it. `limit` is between
    /// 1 and
    /// [`MAX_SHARED_CONTENT_PAGE`], else [`MessageHistoryError::InvalidPage`].
    pub fn shared_content(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        kind: SharedContentKind,
        before: Option<&str>,
        limit: usize,
    ) -> Result<DirectMessageSharedContentPage, MessageHistoryError> {
        if !(1..=MAX_SHARED_CONTENT_PAGE).contains(&limit) {
            return Err(MessageHistoryError::InvalidPage);
        }
        let mut entries = Vec::new();
        let mut before = before.map(decode_page_cursor).transpose()?;
        let mut scanned = 0_usize;
        loop {
            let page = self.app.store().message_archive().page(
                local_account,
                peer,
                before,
                limit.min(SHARED_CONTENT_SCAN_PAGE),
            )?;
            scanned += page.messages.len();
            for message in &page.messages {
                // Only a DM that carries files holds a file; skip opening the
                // rest unless their text is wanted.
                if kind != SharedContentKind::Links
                    && message.body() != ArchivedMessageBody::Attachments
                {
                    continue;
                }
                let opened = match open_archived(device, message) {
                    Ok(opened) => opened,
                    Err(error) => {
                        tracing::warn!(%error, "shared content: an unreadable DM was skipped");
                        continue;
                    }
                };
                let entry = |item| DirectMessageSharedEntry {
                    delivery_id: message.delivery_id(),
                    direction: message.direction(),
                    created_at_ms: message.created_at_ms(),
                    item,
                };
                if kind == SharedContentKind::Links {
                    entries.extend(
                        message_links(&opened.text)
                            .into_iter()
                            .map(|link| entry(DirectMessageSharedItem::Link(link))),
                    );
                } else {
                    entries.extend(
                        opened
                            .attachments
                            .iter()
                            .filter(|attachment| kind.holds_file(attachment.media_type.as_str()))
                            .map(|attachment| {
                                entry(DirectMessageSharedItem::Attachment(
                                    conversation_attachment(self.app, attachment),
                                ))
                            }),
                    );
                }
            }
            before = page.next_before;
            if before.is_none() || entries.len() >= limit || scanned >= MAX_SHARED_CONTENT_SCAN {
                break;
            }
        }
        Ok(DirectMessageSharedContentPage {
            entries,
            next_before: before.map(encode_page_cursor),
        })
    }

    /// The DM history log entry (P-MULTI-DEVICE-DM, D2) of `message`, a DM
    /// this device archived, at `history_seq` of its log: the record opened
    /// with this device's key, its body exactly the plaintext of its
    /// original content type, extension region included: the whole
    /// [`DirectMessage`], or the whole [`DirectMessageAttachments`] of one
    /// that carries files.
    pub fn history_message_entry(
        &self,
        device: &DeviceKeyBundle,
        history_seq: u64,
        message: &ArchivedMessage,
    ) -> Result<DmHistoryEntry, MessageHistoryError> {
        let binding = message.binding(device)?;
        let content_type = match message.body() {
            ArchivedMessageBody::Text => DIRECT_MESSAGE_CONTENT_TYPE,
            ArchivedMessageBody::Attachments => DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            ArchivedMessageBody::Gif => DIRECT_MESSAGE_GIF_CONTENT_TYPE,
        };
        let body = open_local_message_body(device, &binding, message.sealed())?;
        let entry = DmHistoryMessage {
            direction: match message.direction() {
                LocalMessageDirection::Outgoing => ActivityDirection::SENT,
                LocalMessageDirection::Incoming => ActivityDirection::RECEIVED,
            },
            delivery_id: message.delivery_id(),
            packet_id: message.packet_id(),
            created_at_ms: message.created_at_ms(),
            content_type: ContentType::new(content_type.to_owned())?,
            body: BoundedBytes::new(body)?,
            ext: hub_core::dm_history_share::DmHistoryMessageExt {
                origin: message
                    .is_friend_copy()
                    .then_some(hub_core::dm_history_share::DM_HISTORY_SHARE_ORIGIN_FRIEND_COPY),
                ..Default::default()
            },
        };
        Ok(DmHistoryEntry::encode(
            history_seq,
            message.peer_account_id(),
            &DecodedDmHistoryEntry::Message(entry),
        )?)
    }

    pub(crate) fn history_entry(
        &self,
        device: &DeviceKeyBundle,
        entry: &MessageArchiveHistoryEntry,
    ) -> Result<DmHistoryEntry, MessageHistoryError> {
        match entry {
            MessageArchiveHistoryEntry::Reaction {
                history_seq,
                reaction,
            } => {
                let body = reaction.open(device)?;
                Ok(DmHistoryEntry::encode(
                    *history_seq,
                    reaction.peer_account_id(),
                    &DecodedDmHistoryEntry::Reaction(DmHistoryReaction {
                        target: reaction.target(),
                        reaction_delivery_id: reaction.delivery_id(),
                        reactor: reaction.reactor(),
                        emojis: body.emojis,
                        revision: body.revision,
                        reacted_at_ms: reaction.reacted_at_ms(),
                        ext: body.ext,
                    }),
                )?)
            }
            MessageArchiveHistoryEntry::Poll {
                history_seq,
                definition,
            } => {
                let body = definition.open(device)?;
                Ok(DmHistoryEntry::encode(
                    *history_seq,
                    definition.peer_account_id(),
                    &DecodedDmHistoryEntry::Poll(DmHistoryPoll {
                        target: definition.target(),
                        definition_delivery_id: definition.delivery_id(),
                        author: definition.author(),
                        question: body.question,
                        options: body.options,
                        multiple: body.multiple,
                        show_voters: body.show_voters,
                        ends_at_ms: body.ends_at_ms,
                        created_at_ms: definition.created_at_ms(),
                        ext: Default::default(),
                    }),
                )?)
            }
            MessageArchiveHistoryEntry::PollVote { history_seq, vote } => {
                let body = vote.open(device)?;
                Ok(DmHistoryEntry::encode(
                    *history_seq,
                    vote.peer_account_id(),
                    &DecodedDmHistoryEntry::PollVote(DmHistoryPollVote {
                        target: vote.target(),
                        vote_delivery_id: vote.delivery_id(),
                        voter: vote.voter(),
                        choices: body.choices,
                        voted_at_ms: vote.voted_at_ms(),
                        ext: body.ext,
                    }),
                )?)
            }
            MessageArchiveHistoryEntry::PollEnd { history_seq, end } => Ok(DmHistoryEntry::encode(
                *history_seq,
                end.peer_account_id(),
                &DecodedDmHistoryEntry::PollEnd(DmHistoryPollEnd {
                    target: end.target(),
                    end_delivery_id: end.delivery_id(),
                    author: end.author(),
                    ended_at_ms: end.ended_at_ms(),
                    ext: Default::default(),
                }),
            )?),
            MessageArchiveHistoryEntry::Message {
                history_seq,
                message,
            } => self.history_message_entry(device, *history_seq, message),
            MessageArchiveHistoryEntry::Edit { history_seq, edit } => {
                let text = open_local_message(device, &edit.binding(device)?, edit.sealed())?;
                let body = DmHistoryEdit {
                    target: edit.target(),
                    edit_delivery_id: edit.edit_delivery_id(),
                    edit_packet_id: edit.edit_packet_id(),
                    edited_at_ms: edit.edited_at_ms(),
                    text: DirectMessageText::new(text)?,
                    ext: DmHistoryEditExt {
                        direction: Some(match edit.direction() {
                            LocalMessageDirection::Outgoing => ActivityDirection::SENT,
                            LocalMessageDirection::Incoming => ActivityDirection::RECEIVED,
                        }),
                        revision: (edit.revision() > 0).then_some(edit.revision()),
                        ..Default::default()
                    },
                };
                Ok(DmHistoryEntry::encode(
                    *history_seq,
                    edit.peer_account_id(),
                    &DecodedDmHistoryEntry::Edit(body),
                )?)
            }
            MessageArchiveHistoryEntry::Delete {
                history_seq,
                peer_account_id,
                author_account_id,
                target,
                deleted_at_ms,
            } => Ok(DmHistoryEntry::encode(
                *history_seq,
                *peer_account_id,
                &DecodedDmHistoryEntry::Delete(DmHistoryDelete {
                    target: *target,
                    direction: if author_account_id == peer_account_id {
                        ActivityDirection::RECEIVED
                    } else {
                        ActivityDirection::SENT
                    },
                    deleted_at_ms: *deleted_at_ms,
                    ext: Default::default(),
                }),
            )?),
            MessageArchiveHistoryEntry::Read {
                history_seq,
                peer_account_id,
                through_created_at_ms,
            } => Ok(DmHistoryEntry::encode(
                *history_seq,
                *peer_account_id,
                &DecodedDmHistoryEntry::Read(DmHistoryRead {
                    through_created_at_ms: *through_created_at_ms,
                    ext: Default::default(),
                }),
            )?),
            MessageArchiveHistoryEntry::Pin {
                history_seq,
                peer_account_id,
                target,
                pin_delivery_id,
                actor,
                pinned,
                changed_at_ms,
            } => Ok(DmHistoryEntry::encode(
                *history_seq,
                *peer_account_id,
                &DecodedDmHistoryEntry::Pin(DmHistoryPin {
                    target: *target,
                    pin_delivery_id: *pin_delivery_id,
                    actor: *actor,
                    pinned: *pinned,
                    changed_at_ms: *changed_at_ms,
                    ext: Default::default(),
                }),
            )?),
            MessageArchiveHistoryEntry::ShareDecision {
                history_seq,
                peer_account_id,
                decision,
            } => Ok(DmHistoryEntry::encode(
                *history_seq,
                *peer_account_id,
                &DecodedDmHistoryEntry::ShareDecision(decision.clone()),
            )?),
            MessageArchiveHistoryEntry::AppUpdate {
                history_seq,
                peer_account_id,
                update,
            } => Ok(DmHistoryEntry::encode(
                *history_seq,
                *peer_account_id,
                &DecodedDmHistoryEntry::AppUpdate(update.open(device)?),
            )?),
            // About no conversation: the row names the account itself.
            MessageArchiveHistoryEntry::SpaceReads {
                history_seq,
                account_id,
                reads,
            } => Ok(DmHistoryEntry::encode(
                *history_seq,
                *account_id,
                &DecodedDmHistoryEntry::SpaceReads(reads.clone()),
            )?),
        }
    }

    pub fn mark_read_through(
        &self,
        local_account: AccountId,
        peer: AccountId,
        archive_seq: u64,
    ) -> Result<u64, MessageHistoryError> {
        let (read_through_seq, changed) = self
            .app
            .store()
            .message_archive()
            .mark_read_through_with_outcome_at(
                local_account,
                peer,
                archive_seq,
                message_history_now_ms()?,
                crate::dm_history::carries_to_siblings(self.app, local_account),
            )?;
        if changed {
            self.app.notify_dm_history_changed(local_account);
            self.app.signal_mailbox_work(local_account);
        }
        tracing::info!(
            local = %crate::latency_trace::Short(local_account.as_bytes()),
            peer = %crate::latency_trace::Short(peer.as_bytes()),
            read_through_seq,
            "dm read marker: applied locally"
        );
        Ok(read_through_seq)
    }

    pub fn clear_conversation(
        &self,
        local_account: AccountId,
        peer: AccountId,
    ) -> Result<u64, MessageHistoryError> {
        let (removed, changed) = self
            .app
            .store()
            .message_archive()
            .clear_conversation_with_outcome_at(local_account, peer, message_history_now_ms()?)?;
        self.app
            .dm_sticker_reuse
            .forget_conversation(local_account, peer);
        self.app.request_dm_pin_cleanup();
        if changed {
            let _ = self.app.publish_state_invalidation(
                local_account,
                [crate::StateInvalidationScope::Conversation {
                    peer_account_id: peer,
                }],
            );
        }
        Ok(removed)
    }

    pub fn usage(
        &self,
        local_account: AccountId,
        peer: AccountId,
    ) -> Result<MessageArchiveUsage, MessageHistoryError> {
        self.app
            .store()
            .message_archive()
            .usage(local_account, peer)
            .map_err(Into::into)
    }

    /// ADR 0062: the local account's own DMs `device_id` at `device_generation` sent at or
    /// after `since_ms` that this device still archives undeleted, as (peer, delivery), newest
    /// first. Read from this device's packet activity -- its own sends and the DM history its
    /// siblings' logs copied here -- down to `since_ms`, a page at a time.
    pub fn device_messages_since(
        &self,
        local_account: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        since_ms: u64,
    ) -> Result<Vec<(AccountId, DeliveryId)>, MessageHistoryError> {
        let activity = self.app.store().packet_activity();
        let mut messages = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut after = None;
        loop {
            let page = activity.page(local_account, after, hub_store::MAX_PACKET_ACTIVITY_PAGE)?;
            for record in &page.records {
                if record.created_at_ms < since_ms {
                    return Ok(messages);
                }
                let sent_by_device = record.direction == ActivityDirection::SENT
                    && record.author_device_id == device_id
                    && record.author_device_generation == device_generation;
                if sent_by_device
                    && seen.insert(record.delivery_id)
                    && self
                        .own_message(local_account, record.peer_account, record.delivery_id)
                        .is_ok()
                {
                    messages.push((record.peer_account, record.delivery_id));
                }
            }
            let Some(last) = page.records.last() else {
                return Ok(messages);
            };
            if !page.has_more {
                return Ok(messages);
            }
            after = Some(hub_store::PacketActivityCursor {
                created_at_ms: last.created_at_ms,
                delivery_id: last.delivery_id,
            });
        }
    }

    /// The local account's own DM `target` of the conversation with `peer`.
    fn own_message(
        &self,
        local_account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<ArchivedMessage, MessageHistoryError> {
        self.app
            .store()
            .message_archive()
            .message(local_account, target)?
            .filter(|message| {
                message.peer_account_id() == peer
                    && message.direction() == LocalMessageDirection::Outgoing
            })
            .ok_or(MessageHistoryError::ChangeTargetUnavailable)
    }

    /// Refuses a reply to a DM this device archived in another conversation
    /// (test round 1, T20); one it does not hold at all passes.
    fn require_reply_target_in_conversation(
        &self,
        local_account: AccountId,
        peer: AccountId,
        reply_to: DeliveryId,
    ) -> Result<(), MessageHistoryError> {
        let target = self
            .app
            .store()
            .message_archive()
            .message(local_account, reply_to)?;
        if target.is_some_and(|target| target.peer_account_id() != peer) {
            return Err(MessageHistoryError::ReplyTargetOutsideConversation);
        }
        Ok(())
    }

    /// Opens every message of `page` with its newest edit, then resolves
    /// each reply's target: from the page itself when it is there, else with
    /// one archive read and one open per target. With `refuse_wrong_device`, a page none of
    /// which was sealed for `device` is [`MessageArchiveStoreError::WrongDevice`]; without, its
    /// rows are unreadable placeholders.
    fn open_page(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        page: MessageArchivePage,
        refuse_wrong_device: bool,
    ) -> Result<ConversationHistoryPage, MessageHistoryError> {
        let mut edits: BTreeMap<DeliveryId, ArchivedEdit> = page
            .edits
            .into_iter()
            .map(|edit| (edit.target(), edit))
            .collect();
        let mut opened = Vec::with_capacity(page.messages.len());
        let mut wrong_device = false;
        for message in page.messages {
            let edit = edits.remove(&message.delivery_id());
            // Code review app-sync-dm #4: a DM this device cannot open is one placeholder.
            let body = match open_edited(device, &message, edit.as_ref()) {
                Ok(body) => Some(body),
                Err(error) => {
                    wrong_device |= matches!(
                        error,
                        MessageHistoryError::Store(MessageArchiveStoreError::WrongDevice)
                    );
                    tracing::warn!(%error, "message history: an archived DM cannot be opened");
                    None
                }
            };
            opened.push((message, body, edit.map(|edit| edit.edited_at_ms())));
        }
        // A device none of the page was sealed for opens no page at all.
        if refuse_wrong_device && wrong_device && opened.iter().all(|(_, body, _)| body.is_none()) {
            return Err(MessageArchiveStoreError::WrongDevice.into());
        }
        let mut targets: BTreeMap<
            DeliveryId,
            (
                LocalMessageDirection,
                String,
                Option<ConversationExpression>,
            ),
        > = opened
            .iter()
            .filter_map(|(message, body, _)| {
                body.as_ref().map(|body| {
                    (
                        message.delivery_id(),
                        (
                            message.direction(),
                            body.excerpt_source().to_owned(),
                            body.reply_expression(),
                        ),
                    )
                })
            })
            .collect();
        let mut messages = Vec::with_capacity(opened.len());
        for (message, body, edited_at_ms) in opened {
            let unreadable = body.is_none();
            let body = body.unwrap_or(OpenedDirectMessage {
                text: String::new(),
                attachments: Vec::new(),
                poll: false,
                gif: None,
                gif_invalid: false,
                sticker: None,
                forwarded: false,
                ai_sent: None,
                link_preview: None,
                video_posters: None,
            });
            let poll_marker = body.poll;
            let link_preview = {
                let files = crate::link_preview::dm_preview_attachments(&body.attachments);
                crate::readable_link_preview(body.link_preview.as_ref(), &body.text, &files)
            };
            let video_posters = hub_core::video_poster::readable_video_posters(
                body.video_posters.as_ref(),
                &crate::link_preview::dm_preview_attachments(&body.attachments),
            );
            let direction = message.direction();
            let reply_to = match message.reply_to() {
                Some(target) => Some(self.resolve_reply(
                    device,
                    local_account,
                    peer,
                    &message,
                    target,
                    &mut targets,
                )?),
                None => None,
            };
            let pin = self.app.store().message_archive().pin(
                local_account,
                peer,
                message.delivery_id(),
            )?;
            let pinned = pin.is_some_and(|pin| pin.pinned);
            messages.push(ConversationMessage {
                peer_account_id: message.peer_account_id(),
                direction: message.direction(),
                delivery_id: message.delivery_id(),
                packet_id: message.packet_id(),
                created_at_ms: message.created_at_ms(),
                admitted_at_ms: message.admitted_at_ms(),
                archive_seq: message.archive_seq(),
                page_cursor: encode_page_cursor(message.cursor()),
                attachments: body
                    .attachments
                    .iter()
                    .map(|attachment| conversation_attachment(self.app, attachment))
                    .collect(),
                gif: body.gif,
                gif_invalid: body.gif_invalid,
                sticker: body.sticker.map(ConversationSticker::from),
                text: body.text,
                unreadable,
                edited_at_ms,
                reply_to,
                reactions: self.opened_reactions(
                    device,
                    local_account,
                    peer,
                    message.delivery_id(),
                )?,
                poll: if poll_marker {
                    self.opened_poll(local_account, peer, message.delivery_id(), direction)?
                } else {
                    None
                },
                pinned,
                pinned_at_ms: pin
                    .filter(|pin| pin.pinned)
                    .map_or(0, |pin| pin.changed_at_ms),
                pinned_by_me: pin.is_some_and(|pin| pin.pinned && pin.actor == local_account),
                friend_copy: message.is_friend_copy(),
                forwarded: body.forwarded,
                link_preview,
                video_posters,
                ai_sent: body.ai_sent,
            });
        }
        Ok(ConversationHistoryPage {
            messages,
            next_before: page.next_before.map(encode_page_cursor),
            read_through_seq: page.read_through_seq,
            read_through_created_at_ms: page.read_through_created_at_ms,
        })
    }

    /// `reply`'s answered DM `target`, from `known` -- the page's own
    /// messages and every target already resolved -- or the archive.
    fn resolve_reply(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        reply: &ArchivedMessage,
        target: DeliveryId,
        known: &mut BTreeMap<
            DeliveryId,
            (
                LocalMessageDirection,
                String,
                Option<ConversationExpression>,
            ),
        >,
    ) -> Result<ConversationReply, MessageHistoryError> {
        if let std::collections::btree_map::Entry::Vacant(entry) = known.entry(target) {
            let archived = self
                .app
                .store()
                .message_archive()
                .message(local_account, target)?
                .filter(|archived| archived.peer_account_id() == peer);
            let Some(archived) = archived else {
                return Ok(ConversationReply {
                    delivery_id: target,
                    state: ConversationReplyState::Missing,
                    expression: None,
                });
            };
            let edit = self
                .app
                .store()
                .message_archive()
                .edit(local_account, target)?;
            let Ok(body) = open_edited(device, &archived, edit.as_ref()) else {
                return Ok(ConversationReply {
                    delivery_id: target,
                    state: ConversationReplyState::Missing,
                    expression: None,
                });
            };
            entry.insert((
                archived.direction(),
                body.excerpt_source().to_owned(),
                body.reply_expression(),
            ));
        }
        let (direction, text, expression) = &known[&target];
        let author_account_id = match direction {
            LocalMessageDirection::Outgoing => local_account,
            LocalMessageDirection::Incoming => peer,
        };
        Ok(ConversationReply {
            delivery_id: target,
            state: ConversationReplyState::Available {
                author_account_id,
                excerpt: reply_excerpt(text),
                mentions_reader: *direction == LocalMessageDirection::Outgoing
                    && reply.direction() == LocalMessageDirection::Incoming,
            },
            expression: *expression,
        })
    }
}

/// The opaque string of a page cursor (P-MULTI-DEVICE-DM, D3): the creation
/// time in the high 64 bits and the archive sequence in the low 64 bits of
/// one decimal number, so it stays a plain sequence-like string at the UI
/// boundary.
fn encode_page_cursor(cursor: MessageArchiveCursor) -> String {
    ((u128::from(cursor.created_at_ms) << 64) | u128::from(cursor.archive_seq)).to_string()
}

fn encode_pin_cursor(cursor: DmPinCursor) -> String {
    let delivery = cursor
        .pin_delivery_id
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("{}:{delivery}", cursor.changed_at_ms)
}

fn decode_pin_cursor(value: &str) -> Result<DmPinCursor, MessageHistoryError> {
    let (changed, delivery) = value
        .split_once(':')
        .ok_or(MessageHistoryError::InvalidCursor)?;
    let changed_at_ms = changed
        .parse::<u64>()
        .map_err(|_| MessageHistoryError::InvalidCursor)?;
    if changed_at_ms == 0
        || delivery.len() != 32
        || !delivery.as_bytes().iter().all(u8::is_ascii_hexdigit)
    {
        return Err(MessageHistoryError::InvalidCursor);
    }
    let mut bytes = [0_u8; 16];
    for (index, byte) in delivery.as_bytes().chunks_exact(2).enumerate() {
        *bytes
            .get_mut(index)
            .ok_or(MessageHistoryError::InvalidCursor)? = u8::from_str_radix(
            std::str::from_utf8(byte).map_err(|_| MessageHistoryError::InvalidCursor)?,
            16,
        )
        .map_err(|_| MessageHistoryError::InvalidCursor)?;
    }
    let pin_delivery_id = DeliveryId::from_bytes(bytes);
    if pin_delivery_id.as_bytes() == &[0; 16] {
        return Err(MessageHistoryError::InvalidCursor);
    }
    Ok(DmPinCursor {
        changed_at_ms,
        pin_delivery_id,
    })
}

fn decode_page_cursor(value: &str) -> Result<MessageArchiveCursor, MessageHistoryError> {
    if value.is_empty()
        || value.starts_with('0')
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(MessageHistoryError::InvalidCursor);
    }
    let combined = value
        .parse::<u128>()
        .map_err(|_| MessageHistoryError::InvalidCursor)?;
    let cursor = MessageArchiveCursor {
        created_at_ms: u64::try_from(combined >> 64)
            .map_err(|_| MessageHistoryError::InvalidCursor)?,
        archive_seq: u64::try_from(combined & u128::from(u64::MAX))
            .map_err(|_| MessageHistoryError::InvalidCursor)?,
    };
    if cursor.created_at_ms == 0 || cursor.archive_seq == 0 {
        return Err(MessageHistoryError::InvalidCursor);
    }
    Ok(cursor)
}

/// Opens `message` by what its record says it seals (test round 1, T29h):
/// the whole body of a DM with text, or of one that carries files.
pub(crate) fn open_archived(
    device: &DeviceKeyBundle,
    message: &ArchivedMessage,
) -> Result<OpenedDirectMessage, MessageHistoryError> {
    let binding = message.binding(device)?;
    let body = open_local_message_body(device, &binding, message.sealed())?;
    Ok(match message.body() {
        ArchivedMessageBody::Text => {
            let body = decode_canonical_body::<DirectMessage>(&body)?;
            OpenedDirectMessage {
                poll: body.ext.poll.is_some(),
                forwarded: body.ext.forwarded.is_some(),
                ai_sent: body.ext.ai_sent,
                // A text DM carries no file, so no thumbnail.
                link_preview: body
                    .ext
                    .link_preview
                    .filter(|preview| preview.thumbnail.is_none()),
                video_posters: None,
                text: body.text.into_inner(),
                attachments: Vec::new(),
                gif: None,
                gif_invalid: false,
                sticker: None,
            }
        }
        ArchivedMessageBody::Attachments => {
            let body = decode_canonical_body::<DirectMessageAttachments>(&body)?;
            let attachments = body.attachments.into_inner();
            let sticker = body
                .ext
                .sticker
                .filter(|marker| sticker_fits(marker, &attachments));
            OpenedDirectMessage {
                poll: false,
                forwarded: body.ext.forwarded.is_some(),
                ai_sent: None,
                link_preview: body.ext.link_preview,
                video_posters: body.ext.video_posters,
                text: body.text.into_inner(),
                attachments,
                gif: None,
                gif_invalid: false,
                sticker,
            }
        }
        ArchivedMessageBody::Gif => {
            let body = decode_canonical_body::<DirectMessageGif>(&body)?;
            let valid = body.gif.validate().is_ok();
            OpenedDirectMessage {
                poll: false,
                text: String::new(),
                attachments: Vec::new(),
                gif: valid.then(|| body.gif.into()),
                gif_invalid: !valid,
                sticker: None,
                forwarded: false,
                ai_sent: None,
                link_preview: None,
                video_posters: None,
            }
        }
    })
}

/// Opens `message` as [`open_archived`] does, its text or caption replaced
/// by `edit`'s, its newest edit (P-MULTI-DEVICE-DM, D4).
/// An edit this device cannot open leaves the original text (code review app-sync-dm #4).
/// An incoming DM past both read marks (D4-02); a friend's copy is never unread.
fn unread_incoming(
    message: &ArchivedMessage,
    read_through_seq: Option<u64>,
    read_through_created_at_ms: Option<u64>,
) -> bool {
    message.direction() == LocalMessageDirection::Incoming
        && !message.is_friend_copy()
        && read_through_seq.is_none_or(|through| message.archive_seq() > through)
        && read_through_created_at_ms.is_none_or(|through| message.created_at_ms() > through)
}

#[cfg(test)]
thread_local! {
    static OPENED_MESSAGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn open_edited(
    device: &DeviceKeyBundle,
    message: &ArchivedMessage,
    edit: Option<&ArchivedEdit>,
) -> Result<OpenedDirectMessage, MessageHistoryError> {
    #[cfg(test)]
    OPENED_MESSAGES.with(|opened| opened.set(opened.get() + 1));
    let mut opened = open_archived(device, message)?;
    if let Some(edit) = edit {
        match edit.binding(device).and_then(|binding| {
            open_local_message(device, &binding, edit.sealed())
                .map_err(hub_store::MessageArchiveStoreError::from)
        }) {
            Ok(text) => opened.text = text,
            Err(error) => {
                tracing::warn!(%error, "message history: an edit cannot be opened; original shown");
            }
        }
    }
    Ok(opened)
}

pub(crate) fn conversation_attachment(
    app: &HubApp,
    attachment: &DirectMessageAttachment,
) -> ConversationAttachment {
    let available = direct_message_attachment_is_local(app, attachment);
    ConversationAttachment {
        content_id: attachment.content_id,
        file_name: attachment.file_name.as_str().to_owned(),
        media_type: attachment.media_type.as_str().to_owned(),
        plaintext_bytes: attachment.plaintext_bytes,
        available,
        wait: (!available)
            .then(|| app.dm_attachment_wait(attachment.content_id))
            .flatten(),
    }
}

fn message_history_now_ms() -> Result<u64, MessageHistoryError> {
    hub_core::time::unix_now_ms().map_err(|_| MessageHistoryError::Clock)
}

/// Whether `now` is past the poll's effective end plus the accepted clock
/// skew: the scheduled end or the author's early end, whichever is earlier.
fn poll_is_closed(scheduled: Option<u64>, author_end: Option<u64>, now: u64) -> bool {
    let effective_end = match (scheduled, author_end) {
        (Some(scheduled), Some(author_end)) => Some(scheduled.min(author_end)),
        (scheduled, author_end) => scheduled.or(author_end),
    };
    effective_end
        .is_some_and(|end| now > end.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS))
}

#[derive(Debug, thiserror::Error)]
pub enum MessageHistoryError {
    #[error("reaction target is unavailable in this conversation")]
    ReactionTargetUnavailable,
    #[error("this actor's emoji limit for the target is reached")]
    ReactionAtCapacity,
    #[error(transparent)]
    Outbox(#[from] OutboxStoreError),
    #[error("system clock is invalid")]
    Clock,
    #[error("delivery coordination is unavailable")]
    CoordinationUnavailable,
    #[error(transparent)]
    Store(MessageArchiveStoreError),
    #[error(transparent)]
    LocalMessage(#[from] LocalMessageError),
    /// Test round 1, T20: a reply names a DM this device archived in
    /// another conversation.
    #[error("a reply may answer only a message of its own conversation")]
    ReplyTargetOutsideConversation,
    /// Test round 1, T20: a reply's text is longer than a DM may be; test
    /// round 1, T29h: a caption longer than a DM with files may carry, or
    /// more files than one DM carries.
    #[error(transparent)]
    Limit(#[from] LimitError),
    /// Test round 1, T23: a shared content page asked for no entry or more
    /// than it may hold.
    #[error("shared content page request is invalid")]
    InvalidPage,
    /// P-MULTI-DEVICE-DM, D4: an edit or delete names no own DM of the
    /// conversation this device archives.
    #[error("only an own message of the conversation can be changed")]
    ChangeTargetUnavailable,
    /// P-MULTI-DEVICE-DM, D4: an edit's text is blank.
    #[error("an edit's text may not be blank")]
    EmptyEdit,
    /// P-MULTI-DEVICE-DM, D3: a page cursor this module did not hand out.
    #[error("conversation page cursor is invalid")]
    InvalidCursor,
    /// Polls: the target is not a poll message of this conversation that this
    /// device holds, or its definition has not arrived.
    #[error("poll target is unavailable in this conversation")]
    PollTargetUnavailable,
    /// Polls: the target message already carries a final definition.
    #[error("this poll already has a definition")]
    PollAlreadyDefined,
    /// Polls: a marked poll message is not editable; its fallback text is fixed.
    #[error("a poll message is not editable")]
    PollMessageNotEditable,
    /// Polls: only the poll message's author may define or end it.
    #[error("only the poll's author may change it")]
    PollNotAuthor,
    /// Polls: the vote or end arrived after the effective end.
    #[error("this poll has ended")]
    PollClosed,
    /// Polls: the author already ended this poll.
    #[error("this poll was already ended")]
    PollAlreadyEnded,
    /// Polls: the choices name no option of this poll or break its mode.
    #[error("poll choices are invalid for this poll")]
    PollInvalidChoices,
    /// Polls: the question, options or ends violate their wire bounds.
    #[error(transparent)]
    PollShape(#[from] hub_core::direct_message::DirectMessagePollError),
    /// A GIF reference fails the GIPHY media grammar.
    #[error("the GIF reference is not a valid GIPHY media reference")]
    InvalidGif,
    /// A sticker marker does not fit its file: no single WebP within the
    /// sticker bound, or an invalid marker.
    #[error("the sticker does not fit its file")]
    InvalidSticker,
    /// Only a DM with text or with files can be labelled forwarded.
    #[error("this message cannot be forwarded")]
    NotForwardable,
    /// A link preview that does not fit its draft (`DirectMessageDraft::with_link_preview`).
    #[error("the link preview does not fit this message")]
    InvalidLinkPreview,
    /// Video posters that do not fit their draft (`DirectMessageDraft::with_video_posters`).
    #[error("the video posters do not fit this message")]
    InvalidVideoPosters,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    ContentType(#[from] ContentTypeError),
    #[error(transparent)]
    Activity(#[from] hub_store::PacketActivityStoreError),
}

impl From<MessageArchiveStoreError> for MessageHistoryError {
    fn from(error: MessageArchiveStoreError) -> Self {
        match error {
            MessageArchiveStoreError::ReactionTargetUnavailable => Self::ReactionTargetUnavailable,
            error => Self::Store(error),
        }
    }
}

/// A1: the random part of a new message-creating DM's delivery id.
fn fresh_id_salt() -> Result<hub_core::direct_message::DeliveryIdSalt, MessageHistoryError> {
    hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy)
        .map_err(|error| MessageHistoryError::Outbox(OutboxStoreError::from(error)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_crypto::{EntropyError, EntropySource};
    use hub_store::CopiedArchiveMessage;

    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    /// Archives one DM of the conversation `account`/`peer` as `direction`, created at
    /// `1_000 + marker`, and returns its archive sequence.
    fn archive(
        app: &HubApp,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        marker: u8,
        direction: LocalMessageDirection,
    ) -> u64 {
        let author = if direction == LocalMessageDirection::Outgoing {
            account
        } else {
            peer
        };
        let outcome = app
            .store()
            .message_archive()
            .admit_copied(
                device,
                account,
                CopiedArchiveMessage {
                    sibling_device_id: device.device_id(),
                    sibling_device_generation: 1,
                    peer_account_id: peer,
                    direction,
                    delivery_id: hub_store::dm_id_fixtures::bound_id(author, marker),
                    packet_id: PacketId::from_bytes([marker; 32]),
                    created_at_ms: 1_000 + u64::from(marker),
                    content_type: DIRECT_MESSAGE_CONTENT_TYPE,
                    body: &DirectMessage::encode_text(
                        "summary test message",
                        None,
                        hub_store::dm_id_fixtures::fixture_salt(marker),
                    )
                    .unwrap(),
                },
                2_000,
                &mut Entropy(marker),
            )
            .unwrap();
        match outcome {
            hub_store::MessageArchiveInsertOutcome::Inserted { archive_seq } => archive_seq,
            other => panic!("archived {other:?}"),
        }
    }

    /// H24: a DM list row opens only the DMs it shows -- the newest and the unread incoming
    /// ones -- never the whole newest page of read history.
    #[test]
    fn a_summary_page_opens_only_the_newest_and_the_unread_dms() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let device = DeviceKeyBundle::generate(1, &mut Entropy(10)).unwrap();
        let account = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let mut newest_incoming = 0;
        for marker in 1..=50_u8 {
            let direction = if marker.is_multiple_of(5) {
                LocalMessageDirection::Outgoing
            } else {
                LocalMessageDirection::Incoming
            };
            let seq = archive(&app, &device, account, peer, marker, direction);
            if direction == LocalMessageDirection::Incoming {
                newest_incoming = seq;
            }
        }
        let read_through = app
            .store()
            .message_archive()
            .mark_read_through(account, peer, newest_incoming)
            .unwrap();
        let history = app.message_history();

        OPENED_MESSAGES.with(|opened| opened.set(0));
        let read = history.summary_page(&device, account, peer, 50).unwrap();
        let opened = OPENED_MESSAGES.with(std::cell::Cell::get);
        assert_eq!(
            read.messages.len(),
            1,
            "a read conversation shows its newest DM"
        );
        assert_eq!(read.messages[0].created_at_ms, 1_050);
        assert_eq!(read.messages[0].text, "summary test message");
        // The newest own DM (seq 50) is a read floor past the incoming mark.
        assert!(read.read_through_seq >= Some(read_through));
        assert!(
            read.next_before.is_none(),
            "the whole conversation fits one page"
        );
        assert_eq!(opened, 1, "a read conversation opens its newest DM alone");

        // Three DMs arrive unread: the row shows them and opens nothing else.
        for marker in 51..=53_u8 {
            archive(
                &app,
                &device,
                account,
                peer,
                marker,
                LocalMessageDirection::Incoming,
            );
        }
        OPENED_MESSAGES.with(|opened| opened.set(0));
        let unread = history.summary_page(&device, account, peer, 50).unwrap();
        let opened = OPENED_MESSAGES.with(std::cell::Cell::get);
        let shown: Vec<u64> = unread
            .messages
            .iter()
            .map(|message| message.created_at_ms)
            .collect();
        assert_eq!(shown, [1_053, 1_052, 1_051]);
        assert!(unread.next_before.is_some(), "the page's cursor is kept");
        assert_eq!(opened, 3);
    }

    /// H24 follow-up: a read conversation whose newest DM was sealed for another device shows
    /// it as an unreadable row, as the whole page did, never an error for the row.
    #[test]
    fn a_summary_whose_newest_dm_is_for_another_device_shows_a_placeholder() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let device = DeviceKeyBundle::generate(1, &mut Entropy(10)).unwrap();
        let other = DeviceKeyBundle::generate(1, &mut Entropy(40)).unwrap();
        assert_ne!(device.device_id(), other.device_id());
        let account = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        for marker in 1..=4_u8 {
            archive(
                &app,
                &device,
                account,
                peer,
                marker,
                LocalMessageDirection::Incoming,
            );
        }
        let newest = archive(
            &app,
            &other,
            account,
            peer,
            5,
            LocalMessageDirection::Incoming,
        );
        app.store()
            .message_archive()
            .mark_read_through(account, peer, newest)
            .unwrap();
        // The whole page opens: the older DMs read, the newest is a placeholder.
        let page = app
            .message_history()
            .page(&device, account, peer, None, 50)
            .unwrap();
        assert!(page.messages[0].unreadable);

        let summary = app
            .message_history()
            .summary_page(&device, account, peer, 50)
            .expect("the row is a placeholder, not an error");
        assert_eq!(summary.messages.len(), 1);
        assert!(summary.messages[0].unreadable);
        assert_eq!(summary.messages[0].created_at_ms, 1_005);

        // A device none of the conversation was sealed for is still refused, as its page is.
        let stranger = DeviceKeyBundle::generate(1, &mut Entropy(70)).unwrap();
        assert!(matches!(
            app.message_history()
                .summary_page(&stranger, account, peer, 50),
            Err(MessageHistoryError::Store(
                MessageArchiveStoreError::WrongDevice
            ))
        ));
    }

    /// M26: the cursor comes from IPC input; a 32-byte non-ASCII string is invalid, never a
    /// slicing panic on a character boundary.
    #[test]
    fn a_non_ascii_pin_cursor_is_invalid_not_a_panic() {
        let cursor = format!("1:{}aa", "€".repeat(10));
        assert!(matches!(
            decode_pin_cursor(&cursor),
            Err(MessageHistoryError::InvalidCursor)
        ));
    }
}
