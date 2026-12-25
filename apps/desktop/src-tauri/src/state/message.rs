use std::sync::{Arc, atomic::Ordering};

use hub_app::{
    ConversationAroundPage, ConversationExpression, ConversationGif, ConversationHistoryPage,
    ConversationMessage, ConversationPlaceholder, ConversationReply, ConversationReplyState,
    ConversationSticker, MessageHistoryError,
};
use hub_core::giphy::{GiphyGif, GiphyGifId, GiphyMediaUrl, GiphyTitle};
use hub_crypto::{LocalMessageDirection, OsEntropy};
use serde::{Deserialize, Serialize};

use super::dm_attachments::{DmAttachmentSnapshot, DmAttachmentTransfers};
use super::{
    DesktopState, DesktopStateError, StartupAccount, encode_id, now_ms,
    packet::PacketDeliveryResponse, parse_account_id, parse_delivery_id,
};

const CONVERSATION_PAGE_MESSAGES: usize = 50;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationPageResponse {
    revision: u64,
    /// The chat is locked and the Locked chats session is closed: the rows carry no content.
    locked: bool,
    messages: Vec<ConversationMessageSnapshot>,
    next_before_seq: Option<String>,
    read_through_seq: Option<String>,
    read_through_created_at_ms: Option<u64>,
}

/// P-FORWARD-COMPAT slice 3: a DM the peer sent with a content type this
/// build parked, which the timeline shows as a row needing a newer version.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationPlaceholderSnapshot {
    delivery_id: String,
    packet_id: String,
    content_type: String,
    created_at_ms: u64,
}

impl ConversationPlaceholderSnapshot {
    fn of(placeholder: ConversationPlaceholder) -> Self {
        Self {
            delivery_id: encode_id(placeholder.delivery_id.as_bytes()),
            packet_id: encode_id(placeholder.packet_id.as_bytes()),
            content_type: placeholder.content_type,
            created_at_ms: placeholder.created_at_ms,
        }
    }
}

/// Polls: what sending one DM poll did.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectPollResponse {
    message: PacketDeliveryResponse,
    definition_delivery_id: Option<String>,
    setup_failed: bool,
}

/// The page of a conversation that holds one DM (test round 1, T20), for
/// jumping to a replied-to DM that is not loaded yet: newest first,
/// `next_before_seq` paging older messages as a page's does, and `has_newer`
/// whether messages newer than the page remain.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationAroundResponse {
    revision: u64,
    /// The chat is locked and the Locked chats session is closed: the rows carry no content.
    locked: bool,
    messages: Vec<ConversationMessageSnapshot>,
    next_before_seq: Option<String>,
    read_through_seq: Option<String>,
    read_through_created_at_ms: Option<u64>,
    has_newer: bool,
}

impl ConversationPageResponse {
    /// The page's newest unread incoming DM, as when it was admitted and its text, for a
    /// background notice (code review P5 #9): past both read marks, so one another device of
    /// the account already read is never told of (D4-02).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn newest_unread_incoming(&self) -> Option<(u64, &str)> {
        self.unread_incoming()
            .max_by_key(|message| message.admitted_at_ms)
            .map(|message| {
                // A GIF or an invalid GIF has no text; a notice never carries
                // the third-party GIPHY title.
                let text = if message.gif.is_some() || message.gif_invalid {
                    "GIF"
                } else {
                    message.text.as_str()
                };
                (message.admitted_at_ms, text)
            })
    }

    /// Snapshot the page's admission times so a later queued display can
    /// exclude messages confirmed while the page was in flight.
    #[cfg(target_os = "android")]
    pub(crate) fn unread_admission_times(&self, from_ms: u64) -> Vec<u64> {
        self.unread_incoming()
            .map(|message| message.admitted_at_ms)
            .filter(|time| *time >= from_ms)
            .collect()
    }

    /// How many unread incoming DMs of the page reached this device from `from_ms` on: the
    /// count a background summary tells (m12, "3 new messages").
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn unread_incoming_since(&self, from_ms: u64) -> usize {
        self.unread_incoming()
            .filter(|message| message.admitted_at_ms >= from_ms)
            .count()
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    fn unread_incoming(&self) -> impl Iterator<Item = &ConversationMessageSnapshot> {
        self.messages
            .iter()
            .filter(move |message| self.is_unread_incoming(message))
    }

    /// An incoming DM past both read marks (D4-02).
    fn is_unread_incoming(&self, message: &ConversationMessageSnapshot) -> bool {
        matches!(message.direction, ConversationDirectionSnapshot::Incoming)
            && !message.friend_copy
            && self
                .read_through_seq
                .as_deref()
                .and_then(|seq| seq.parse::<u64>().ok())
                .is_none_or(|through| {
                    message
                        .archive_seq
                        .parse::<u64>()
                        .is_ok_and(|seq| seq > through)
                })
            && self
                .read_through_created_at_ms
                .is_none_or(|through| message.created_at_ms > through)
    }
}

/// `reply_to` is the DM this one answers (test round 1, T20), `null` for
/// one that answers nothing; `attachments` the files it carries (test round
/// 1, T29h, `state/dm_attachments.rs`), empty for one that carries none.
/// `text` is as its author last edited it, and `edited_at_ms` when, `null`
/// for a DM never edited (P-MULTI-DEVICE-DM, D4).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationMessageSnapshot {
    direction: ConversationDirectionSnapshot,
    peer_account_id: String,
    delivery_id: String,
    packet_id: String,
    created_at_ms: u64,
    admitted_at_ms: u64,
    archive_seq: String,
    page_cursor: String,
    text: String,
    edited_at_ms: Option<u64>,
    /// This message mentions the local account (a reply to one of its own DMs); kept on a
    /// locked page so the notification engine can still count it.
    mentions_me: bool,
    /// This device cannot open the DM; the timeline shows a placeholder.
    unreadable: bool,
    reply_to: Option<ConversationReplySnapshot>,
    attachments: Vec<DmAttachmentSnapshot>,
    /// The GIPHY reference when this DM is a GIF, null otherwise.
    gif: Option<ConversationGifSnapshot>,
    /// A GIF reference that does not validate: "GIF unavailable", no image.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    gif_invalid: bool,
    /// Review M4: the sticker this DM's one file is; sent only for one.
    #[serde(skip_serializing_if = "Option::is_none")]
    sticker: Option<ConversationStickerSnapshot>,
    reactions: Vec<ConversationReactionSnapshot>,
    /// Polls: the card for a marked DM whose definition this device holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    poll: Option<ConversationPollSnapshot>,
    /// #142: whether the shared register pins this DM; sent only when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pinned: bool,
    /// #142: on a pinned-list row, when the newest pin action was stamped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pinned_at_ms: Option<u64>,
    /// #142: on a pinned-list row, whether this account made that action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pinned_by_me: Option<bool>,
    /// #182: whether this message is a friend's shared copy, for the message info line.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    friend_copy: bool,
    /// The author forwarded this DM from another chat; sent only when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    forwarded: bool,
    /// The link preview its sender embedded, when it passed every reader check; sent only then.
    #[serde(skip_serializing_if = "Option::is_none")]
    link_preview: Option<super::LinkPreviewSnapshot>,
    /// The video posters its sender embedded, when they passed every reader check; sent only then.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    video_posters: Vec<super::VideoPosterSnapshot>,
    /// The author's AI agent wrote this DM through one of their bots (the signed mark); sent
    /// only then. The row shows "sent by <bot> for <author>".
    #[serde(skip_serializing_if = "Option::is_none")]
    ai_sent_by: Option<AiSentSnapshot>,
}

/// The signed "sent by <bot> for <author>" mark of a DM, as the timeline shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSentSnapshot {
    /// The bot's account id, lowercase hex.
    bot: String,
    /// The bot's name as the author's app called it, without control characters.
    bot_name: String,
}

impl AiSentSnapshot {
    fn of(mark: &hub_core::direct_message::AiSentMark) -> Self {
        let name: String = mark
            .bot_name
            .as_str()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        Self {
            bot: encode_id(mark.bot.as_bytes()),
            bot_name: name.trim().to_owned(),
        }
    }
}

/// #142: one page of a conversation's shared pinned list, newest change
/// first.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectPinnedMessagesResponse {
    messages: Vec<ConversationMessageSnapshot>,
    next_cursor: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationReactionSnapshot {
    emoji: String,
    count: usize,
    reacted_by_me: bool,
}

/// Polls: one option of a DM poll card.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationPollOptionSnapshot {
    text: String,
    count: u32,
    chosen: bool,
}

/// Polls: a DM's card, with this reader's own choice and standing.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationPollSnapshot {
    question: String,
    options: Vec<ConversationPollOptionSnapshot>,
    multiple: bool,
    show_voters: bool,
    ends_at_ms: Option<u64>,
    ended_at_ms: Option<u64>,
    total_votes: u32,
    my_choices: u16,
    can_vote: bool,
    can_end: bool,
}

impl ConversationPollSnapshot {
    fn of(poll: hub_app::ConversationPoll) -> Self {
        let options = poll
            .options
            .into_iter()
            .enumerate()
            .map(|(index, text)| ConversationPollOptionSnapshot {
                text,
                count: poll.counts.get(index).copied().unwrap_or_default(),
                chosen: poll.my_choices & (1 << index) != 0,
            })
            .collect();
        Self {
            question: poll.question,
            options,
            multiple: poll.multiple,
            show_voters: poll.show_voters,
            ends_at_ms: poll.ends_at_ms,
            ended_at_ms: poll.ended_at_ms,
            total_votes: poll.total_votes,
            my_choices: poll.my_choices,
            can_vote: poll.can_vote,
            can_end: poll.can_end,
        }
    }
}

/// The DM a reply answers (test round 1, T20), resolved from this device's
/// archive on every read: `delivery_id` is its id, the one its own message
/// snapshot carries, and `state` is `available` or `missing` ("Original
/// message unavailable": never received here, removed by retention or
/// clearing). `author_account_id` -- the local account for an outgoing DM,
/// the peer for an incoming one -- and `excerpt`, the first line of its text
/// cut to 120 characters, are set only while it is available;
/// `mentions_reader` is whether the reply mentions the local account: the
/// peer answered one of the local account's own DMs.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationReplySnapshot {
    delivery_id: String,
    state: ConversationReplyStateSnapshot,
    author_account_id: Option<String>,
    excerpt: Option<String>,
    mentions_reader: bool,
    /// `gif` or `sticker`: the UI localizes the quoted line.
    expression: Option<ConversationExpressionSnapshot>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ConversationExpressionSnapshot {
    Gif,
    Sticker,
}

/// One validated GIPHY reference, as the webview shows it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationGifSnapshot {
    id: String,
    title: String,
    animated_url: String,
    still_url: String,
    width: u16,
    height: u16,
}

impl From<ConversationGif> for ConversationGifSnapshot {
    fn from(gif: ConversationGif) -> Self {
        Self {
            id: gif.id,
            title: gif.title,
            animated_url: gif.animated_url,
            still_url: gif.still_url,
            width: gif.width,
            height: gif.height,
        }
    }
}

/// One DM sticker's marker, as the webview shows it (review M4).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationStickerSnapshot {
    title: String,
    width: u16,
    height: u16,
    sticker_id: String,
    pack: Option<super::scoped_expressions::StickerPackRefDto>,
}

impl From<ConversationSticker> for ConversationStickerSnapshot {
    fn from(sticker: ConversationSticker) -> Self {
        Self {
            title: sticker.title,
            width: sticker.width,
            height: sticker.height,
            sticker_id: encode_id(&sticker.sticker_id),
            pack: sticker.pack.map(Into::into),
        }
    }
}

/// One GIF a composer picked, as the webview read it from GIPHY: the id, a
/// plain title and the two `fixed_height` rendition URLs. Every field is
/// validated before a DM is framed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GifInput {
    id: String,
    title: String,
    animated_url: String,
    still_url: String,
    width: u16,
    height: u16,
}

impl GifInput {
    pub(crate) fn into_gif(self) -> Result<GiphyGif, DesktopStateError> {
        Ok(GiphyGif {
            id: GiphyGifId::parse(&self.id).map_err(|_| DesktopStateError::GifInvalid)?,
            title: GiphyTitle::sanitized(&self.title),
            animated_url: GiphyMediaUrl::parse(&self.animated_url)
                .map_err(|_| DesktopStateError::GifInvalid)?,
            still_url: GiphyMediaUrl::parse(&self.still_url)
                .map_err(|_| DesktopStateError::GifInvalid)?,
            width: self.width,
            height: self.height,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ConversationReplyStateSnapshot {
    Available,
    Missing,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ConversationDirectionSnapshot {
    Incoming,
    Outgoing,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkConversationReadResponse {
    revision: u64,
    read_through_seq: String,
}

impl MarkConversationReadResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearConversationHistoryResponse {
    revision: u64,
    removed: u64,
}

impl ClearConversationHistoryResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

impl DesktopState {
    pub async fn conversation_page(
        &self,
        peer_account_id: String,
        before_seq: Option<String>,
    ) -> Result<ConversationPageResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        let device = self
            .bind_device_for_read(DesktopStateError::FriendNetworkUnavailable, || {
                DesktopStateError::MessageHistory
            })
            .await?;
        let local_account = device.identity().account_id();
        if before_seq.is_none() {
            // #58: the DM opened; a friend whose profile card is missing is asked for it.
            #[cfg(test)]
            self.dm_open_profile_card_asks
                .fetch_add(1, Ordering::Relaxed);
            self.app
                .ask_profile_card_on_dm_open(local_account, peer_account_id);
        }
        self.read_conversation_page(
            &device,
            local_account,
            peer_account_id,
            before_seq.as_deref(),
        )
    }

    /// The DM list's rows for `peer_account_ids`, in one call: one device unlock for the whole
    /// list, then per peer its newest page cut to what a row shows -- its newest DM and its
    /// unread incoming ones, chosen before any is opened (H24, [`Self::read_conversation_summary`])
    /// -- or the error its page read gave. Listing
    /// never asks for a profile card; only opening the DM does (see [`Self::conversation_page`]).
    pub async fn dm_summary_pages(
        &self,
        peer_account_ids: Vec<String>,
    ) -> Result<Vec<(String, Result<ConversationPageResponse, DesktopStateError>)>, DesktopStateError>
    {
        let mut peers = Vec::with_capacity(peer_account_ids.len());
        let mut valid = 0_usize;
        for peer_account_id in peer_account_ids {
            let peer = parse_account_id(&peer_account_id);
            valid += usize::from(peer.is_ok());
            peers.push((peer_account_id, peer));
        }
        // A list of malformed ids still reads nothing, so it does not unlock the vault.
        if valid == 0 {
            return Ok(peers
                .into_iter()
                .map(|(peer_account_id, peer)| {
                    let page = match peer {
                        Ok(_) => unreachable!("a valid peer made the list unlock"),
                        Err(error) => Err(error),
                    };
                    (peer_account_id, page)
                })
                .collect());
        }
        let device = self
            .bind_device_for_read(DesktopStateError::FriendNetworkUnavailable, || {
                DesktopStateError::MessageHistory
            })
            .await?;
        let local_account = device.identity().account_id();
        Ok(peers
            .into_iter()
            .map(|(peer_account_id, peer)| {
                let page = peer
                    .and_then(|peer| self.read_conversation_summary(&device, local_account, peer));
                (peer_account_id, page)
            })
            .collect())
    }

    /// One DM page read through an already unlocked device: the store work of
    /// [`Self::conversation_page`], shared with the list so both unlock once.
    pub(super) fn read_conversation_page(
        &self,
        device: &hub_app::UnlockedLocalDevice,
        local_account: hub_core::ids::AccountId,
        peer_account_id: hub_core::ids::AccountId,
        before_seq: Option<&str>,
    ) -> Result<ConversationPageResponse, DesktopStateError> {
        // R-DESK-1: a page opens and decrypts archived DMs on the store.
        let page = hub_app::run_store_work(|| {
            self.app.message_history().page(
                device.signing_device(),
                local_account,
                peer_account_id,
                before_seq,
                CONVERSATION_PAGE_MESSAGES,
            )
        });
        self.conversation_response(local_account, peer_account_id, page)
    }

    /// The newest page of the conversation with `peer_account_id` cut to what a DM list row
    /// shows, its newest DM and its unread incoming ones, through an already unlocked device:
    /// only those are opened (H24, `hub_app::MessageHistoryUseCases::summary_page`).
    pub(super) fn read_conversation_summary(
        &self,
        device: &hub_app::UnlockedLocalDevice,
        local_account: hub_core::ids::AccountId,
        peer_account_id: hub_core::ids::AccountId,
    ) -> Result<ConversationPageResponse, DesktopStateError> {
        let page = hub_app::run_store_work(|| {
            self.app.message_history().summary_page(
                device.signing_device(),
                local_account,
                peer_account_id,
                CONVERSATION_PAGE_MESSAGES,
            )
        });
        self.conversation_response(local_account, peer_account_id, page)
    }

    fn conversation_response(
        &self,
        local_account: hub_core::ids::AccountId,
        peer_account_id: hub_core::ids::AccountId,
        page: Result<hub_app::ConversationHistoryPage, MessageHistoryError>,
    ) -> Result<ConversationPageResponse, DesktopStateError> {
        let page = page.map_err(|error| match error {
            MessageHistoryError::InvalidCursor => DesktopStateError::InvalidArchiveSequence,
            _ => DesktopStateError::MessageHistory,
        })?;
        let transfers = self
            .dm_attachment_transfers
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        Ok(ConversationPageResponse::new(
            self.revision(),
            page,
            &transfers,
            local_account,
            self.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer_account_id)),
        ))
    }

    /// The page of the conversation with `peer_account_id` that holds the
    /// DM delivered as `delivery_id` (test round 1, T20). `message_history_failed`
    /// when no DM of this conversation is archived under it.
    pub async fn conversation_page_around(
        &self,
        peer_account_id: String,
        delivery_id: String,
    ) -> Result<ConversationAroundResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        let delivery_id = parse_delivery_id(&delivery_id)?;
        let device = self
            .bind_device_for_read(DesktopStateError::FriendNetworkUnavailable, || {
                DesktopStateError::MessageHistory
            })
            .await?;
        let local_account = device.identity().account_id();
        let around = hub_app::run_store_work(|| {
            self.app.message_history().page_around(
                device.signing_device(),
                device.identity().account_id(),
                peer_account_id,
                delivery_id,
                CONVERSATION_PAGE_MESSAGES,
            )
        });
        let around = around
            .map_err(|_| DesktopStateError::MessageHistory)?
            .ok_or(DesktopStateError::MessageHistory)?;
        let transfers = self
            .dm_attachment_transfers
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        Ok(ConversationAroundResponse::new(
            self.revision(),
            around,
            &transfers,
            local_account,
            self.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer_account_id)),
        ))
    }

    /// Sends a DM saying `text` to `peer_account_id` (test round 1, T20),
    /// answering the DM delivered as `reply_to` when given, as one
    /// `hub_core::direct_message::DirectMessage`. A reply to a DM of
    /// another conversation is `direct_message_reply_outside_conversation`;
    /// one too long is `packet_payload_too_large`.
    ///
    /// FE-02: `request_id`, when given, names the send request of this
    /// device's user that the DM commits; see `send_packet_for_request`.
    pub async fn send_direct_message_for_request(
        &self,
        peer_account_id: String,
        text: String,
        reply_to: Option<String>,
        request_id: Option<String>,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        self.send_direct_message_labelled(peer_account_id, text, reply_to, request_id, false)
            .await
    }

    /// [`Self::send_direct_message_for_request`], labelled forwarded from another chat when
    /// `forwarded` (the DM's even field 32, display only).
    pub async fn send_direct_message_labelled(
        &self,
        peer_account_id: String,
        text: String,
        reply_to: Option<String>,
        request_id: Option<String>,
        forwarded: bool,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let reply_to = reply_to.as_deref().map(parse_delivery_id).transpose()?;
        let request_id = request_id
            .as_deref()
            .map(super::pending_sends::parse_send_request_id)
            .transpose()?;
        // A link preview (`state/link_previews.rs`): built through a mailbox host, never the
        // site; a forwarded DM carries none. One with a thumbnail goes as a DM with that file.
        let preview = if forwarded {
            None
        } else {
            self.outgoing_link_preview(&text).await
        };
        if let Some(hub_app::OutgoingLinkPreview {
            preview,
            thumbnail: Some(thumbnail),
        }) = &preview
            && let Some(sent) = self
                .send_direct_message_with_link_thumbnail(
                    peer_account,
                    &text,
                    reply_to,
                    request_id,
                    preview,
                    thumbnail.clone(),
                )
                .await
        {
            return sent;
        }
        let draft = {
            let _operation = self.operations.write().await;
            let StartupAccount::Ready(identity) = self.ready_account()? else {
                unreachable!("ready_account returned a non-ready account")
            };
            self.app
                .message_history()
                .direct_message(identity.account_id(), peer_account, &text, reply_to)
                .map_err(|error| match error {
                    MessageHistoryError::ReplyTargetOutsideConversation => {
                        DesktopStateError::DirectMessageReplyOutsideConversation
                    }
                    MessageHistoryError::Limit(_) => DesktopStateError::PacketPayloadTooLarge,
                    _ => DesktopStateError::MessageHistory,
                })?
        };
        let draft = if forwarded {
            draft
                .into_forwarded()
                .map_err(|_| DesktopStateError::MessageHistory)?
        } else {
            draft
        };
        // A text DM's preview has no thumbnail; one that does not fit goes without it.
        let draft = match preview {
            Some(outgoing) => {
                let text_only = hub_core::link_preview::LinkPreview {
                    thumbnail: None,
                    ..outgoing.preview
                };
                match draft.clone().with_link_preview(text_only) {
                    Ok(previewed) => previewed,
                    Err(_) => draft,
                }
            }
            None => draft,
        };
        self.send_packet_for_request(peer_account, draft, request_id)
            .await
    }

    /// Sends `text` to `peer_account_id` for this device's user, written by their AI agent
    /// through a local bot: the DM carries the signed AI-sent `mark` (its even field 38) and no
    /// link preview, so the recipient sees "sent by <bot> for <user>" (docs/bots-ai-agent.md,
    /// "Reply for me"). Only for the user's own friends, like every DM.
    pub async fn send_direct_message_ai(
        &self,
        peer_account_id: String,
        text: String,
        mark: hub_core::direct_message::AiSentMark,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let draft = {
            let _operation = self.operations.write().await;
            let StartupAccount::Ready(identity) = self.ready_account()? else {
                unreachable!("ready_account returned a non-ready account")
            };
            self.app
                .message_history()
                .direct_message(identity.account_id(), peer_account, &text, None)
                .and_then(|draft| draft.into_ai_sent(mark))
                .map_err(|error| match error {
                    MessageHistoryError::Limit(_) => DesktopStateError::PacketPayloadTooLarge,
                    _ => DesktopStateError::MessageHistory,
                })?
        };
        self.send_packet_for_request(peer_account, draft, None)
            .await
    }

    /// Sends `text` with its link preview, the preview's thumbnail the DM's one file. `None`
    /// when the thumbnail could not be staged or the DM framed: the caller then sends the text
    /// with the preview's text alone. A failed send releases the staged file.
    async fn send_direct_message_with_link_thumbnail(
        &self,
        peer_account: hub_core::ids::AccountId,
        text: &str,
        reply_to: Option<hub_core::ids::DeliveryId>,
        request_id: Option<hub_store::SendRequestId>,
        preview: &hub_core::link_preview::LinkPreview,
        thumbnail: Vec<u8>,
    ) -> Option<Result<PacketDeliveryResponse, DesktopStateError>> {
        let now = super::now_ms();
        let _content_operation = self.app.begin_content_operation().ok()?;
        let blobs = self.content_blobs.lock().await.as_ref().cloned()?;
        let (device, _binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
            .ok()?;
        let local_account = device.identity().account_id();
        let staged = hub_app::stage_direct_message_link_thumbnail(
            &self.app,
            &blobs,
            device.signing_device(),
            local_account,
            peer_account,
            thumbnail,
            now,
        )
        .await;
        device.lock();
        let staged = staged.ok()?;
        let draft = {
            let _operation = self.operations.write().await;
            match self.ready_account() {
                Ok(StartupAccount::Ready(identity)) if identity.account_id() == local_account => {
                    self.app
                        .message_history()
                        .direct_message_with_attachments(
                            local_account,
                            peer_account,
                            text,
                            reply_to,
                            vec![staged.clone()],
                        )
                        .and_then(|draft| {
                            draft.with_link_preview(hub_core::link_preview::LinkPreview {
                                thumbnail: Some(0),
                                ..preview.clone()
                            })
                        })
                        .ok()
                }
                _ => None,
            }
        };
        let Some(draft) = draft else {
            hub_app::release_direct_message_attachments(
                &self.app,
                std::slice::from_ref(&staged),
                super::now_ms(),
            );
            return None;
        };
        let sent = self
            .send_packet_for_request(peer_account, draft, request_id)
            .await;
        if sent.is_err() {
            hub_app::release_direct_message_attachments(
                &self.app,
                std::slice::from_ref(&staged),
                super::now_ms(),
            );
        }
        Some(sent)
    }

    /// Sends one GIPHY GIF reference to `peer_account_id`, answering the DM
    /// delivered as `reply_to` when given. A reference that fails the GIPHY
    /// media grammar is `gif_invalid` and sends nothing.
    pub async fn send_direct_gif(
        &self,
        peer_account_id: String,
        gif: GifInput,
        reply_to: Option<String>,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let reply_to = reply_to.as_deref().map(parse_delivery_id).transpose()?;
        let gif = gif.into_gif()?;
        let draft = {
            let _operation = self.operations.write().await;
            let StartupAccount::Ready(identity) = self.ready_account()? else {
                unreachable!("ready_account returned a non-ready account")
            };
            self.app
                .message_history()
                .direct_message_gif(identity.account_id(), peer_account, gif, reply_to)
                .map_err(|error| match error {
                    MessageHistoryError::ReplyTargetOutsideConversation => {
                        DesktopStateError::DirectMessageReplyOutsideConversation
                    }
                    MessageHistoryError::InvalidGif => DesktopStateError::GifInvalid,
                    MessageHistoryError::Limit(_) => DesktopStateError::PacketPayloadTooLarge,
                    _ => DesktopStateError::MessageHistory,
                })?
        };
        self.send_packet_for_request(peer_account, draft, None)
            .await
    }

    /// Build a local authenticated draft, then use the encrypted send/outbox path.
    pub async fn react_to_direct_message(
        &self,
        peer_account_id: String,
        delivery_id: String,
        emoji: String,
        present: bool,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer = parse_account_id(&peer_account_id)?;
        let target = parse_delivery_id(&delivery_id)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let draft = {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(DesktopStateError::MessageHistory);
            }
            let draft = hub_app::run_store_work(|| {
                self.app.message_history().reaction_draft(
                    device.signing_device(),
                    device.identity().account_id(),
                    peer,
                    target,
                    &emoji,
                    present,
                )
            });
            device.lock();
            draft.map_err(map_change_error)?
        };
        self.send_packet_for_request(peer, draft, None).await
    }

    /// Polls: sends a poll's fallback message, which keeps the definition it
    /// owes in the same commit, then the definition; or, when
    /// `target_delivery_id` names a fallback this device sent, only the owed
    /// definition again. A definition that does not go out after the message
    /// did answers `setup_failed` with the message: the owed definition stays
    /// and goes out on a retry or on the next start
    /// ([`Self::resume_owed_poll_definitions`]).
    #[allow(clippy::too_many_arguments)]
    pub async fn send_direct_poll(
        &self,
        peer_account_id: String,
        question: String,
        options: Vec<String>,
        multiple: bool,
        show_voters: bool,
        ends_at_ms: Option<u64>,
        target_delivery_id: Option<String>,
    ) -> Result<DirectPollResponse, DesktopStateError> {
        let peer = parse_account_id(&peer_account_id)?;
        let target = target_delivery_id
            .as_deref()
            .map(parse_delivery_id)
            .transpose()?;
        let (message, delivery) = match target {
            Some(target) => (self.sent_poll_message(peer, target)?, target),
            None => {
                let ready = self.ready_account()?;
                let StartupAccount::Ready(identity) = ready else {
                    unreachable!("ready_account returned a non-ready account")
                };
                let draft = hub_app::run_store_work(|| {
                    self.app.message_history().poll_message_draft(
                        identity.account_id(),
                        peer,
                        &question,
                        options,
                        multiple,
                        show_voters,
                        ends_at_ms,
                    )
                })
                .map_err(map_change_error)?;
                let sent = self
                    .send_packet_owing_poll(peer, draft.message, None, Some(&draft.owed))
                    .await?;
                let delivery = parse_delivery_id(&sent.delivery_id)?;
                (sent, delivery)
            }
        };
        match self.send_owed_poll_definition(peer, delivery).await {
            Ok(definition) => Ok(DirectPollResponse {
                message,
                definition_delivery_id: Some(definition.delivery_id),
                setup_failed: false,
            }),
            Err(error) => {
                tracing::warn!(?error, "dm poll: the owed definition did not go out");
                Ok(DirectPollResponse {
                    message,
                    definition_delivery_id: None,
                    setup_failed: true,
                })
            }
        }
    }

    /// The delivery of the poll message `target` this device sent to `peer`.
    fn sent_poll_message(
        &self,
        peer: hub_core::ids::AccountId,
        target: hub_core::ids::DeliveryId,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let account = identity.account_id();
        let message =
            hub_app::run_store_work(|| self.app.store().message_archive().message(account, target))
                .map_err(|_| DesktopStateError::MessageHistory)?
                .filter(|message| {
                    message.peer_account_id() == peer
                        && message.direction() == hub_crypto::LocalMessageDirection::Outgoing
                })
                .ok_or(DesktopStateError::MessageHistory)?;
        Ok(hub_app::run_store_work(|| {
            self.packet_delivery_response(
                account,
                hub_app::FriendPacketDelivery {
                    peer_account: peer,
                    delivery_id: target,
                    packet_id: message.packet_id(),
                    path: hub_app::FriendDeliveryPath::Deferred,
                    delivery_state_degraded: false,
                },
            )
        }))
    }

    /// Sends the definition the own poll message `target` owes `peer`.
    async fn send_owed_poll_definition(
        &self,
        peer: hub_core::ids::AccountId,
        target: hub_core::ids::DeliveryId,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let draft = {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(DesktopStateError::MessageHistory);
            }
            let account = device.identity().account_id();
            let draft = hub_app::run_store_work(|| {
                self.app.message_history().poll_definition_draft(
                    device.signing_device(),
                    account,
                    peer,
                    target,
                )
            });
            device.lock();
            draft.map_err(map_change_error)?
        };
        self.send_packet_for_request(peer, draft, None).await
    }

    /// Polls: sends every definition this device's own poll messages still
    /// owe, as a start does after a quit or crash between the two packets.
    /// A definition that fails stays owed for the next start or a retry.
    pub async fn resume_owed_poll_definitions(&self) {
        let owed = match self
            .unlock_device_outside_operations(DesktopStateError::FriendNetworkUnavailable)
            .await
        {
            Ok((device, _binding)) => {
                let account = device.identity().account_id();
                let owed = hub_app::run_store_work(|| {
                    self.app
                        .message_history()
                        .owed_poll_targets(device.signing_device(), account)
                });
                device.lock();
                owed
            }
            Err(error) => {
                tracing::debug!(?error, "dm poll: no device to resume owed definitions");
                return;
            }
        };
        let owed = match owed {
            Ok(owed) => owed,
            Err(error) => {
                tracing::warn!(?error, "dm poll: reading the owed definitions failed");
                return;
            }
        };
        for (peer, target) in owed {
            if let Err(error) = self.send_owed_poll_definition(peer, target).await {
                tracing::warn!(?error, "dm poll: an owed definition stays owed");
            }
        }
    }

    /// Polls: the accounts whose latest choices on a DM poll include
    /// `option`, at most 50; empty when the poll hides voters.
    pub async fn direct_poll_voters(
        &self,
        peer_account_id: String,
        delivery_id: String,
        option: u16,
        limit: usize,
    ) -> Result<crate::state::ScopedPollVotersResponse, DesktopStateError> {
        let peer = parse_account_id(&peer_account_id)?;
        let target = parse_delivery_id(&delivery_id)?;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let account = identity.account_id();
        let voters = self
            .app
            .message_history()
            .poll_voters(account, peer, target, usize::from(option), limit)
            .map_err(map_change_error)?;
        Ok(crate::state::ScopedPollVotersResponse {
            account_ids: voters
                .iter()
                .map(|account_id| crate::state::encode_id(account_id.as_bytes()))
                .collect(),
            next: None,
        })
    }

    /// Polls: sets this account's whole current choice set on a DM poll, or
    /// withdraws it with zero.
    pub async fn set_direct_poll_vote(
        &self,
        peer_account_id: String,
        delivery_id: String,
        choices: u16,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer = parse_account_id(&peer_account_id)?;
        let target = parse_delivery_id(&delivery_id)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let draft = {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(DesktopStateError::MessageHistory);
            }
            let draft = hub_app::run_store_work(|| {
                self.app.message_history().poll_vote_draft(
                    device.identity().account_id(),
                    peer,
                    target,
                    choices,
                )
            });
            device.lock();
            draft.map_err(map_change_error)?
        };
        self.send_packet_for_request(peer, draft, None).await
    }

    /// Polls: ends the author's DM poll early.
    pub async fn end_direct_poll(
        &self,
        peer_account_id: String,
        delivery_id: String,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer = parse_account_id(&peer_account_id)?;
        let target = parse_delivery_id(&delivery_id)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let draft = {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(DesktopStateError::MessageHistory);
            }
            let draft = hub_app::run_store_work(|| {
                self.app.message_history().poll_end_draft(
                    device.identity().account_id(),
                    peer,
                    target,
                )
            });
            device.lock();
            draft.map_err(map_change_error)?
        };
        self.send_packet_for_request(peer, draft, None).await
    }

    /// #142: pins or unpins one DM of the conversation. A target this device
    /// does not hold is `dm_pin_target_missing`; one already in the asked
    /// state changes nothing and queues nothing.
    pub async fn pin_direct_message(
        &self,
        peer_account_id: String,
        delivery_id: String,
        pinned: bool,
    ) -> Result<(), DesktopStateError> {
        let peer = parse_account_id(&peer_account_id)?;
        let target = parse_delivery_id(&delivery_id)?;
        let authored_at_ms = now_ms();
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let result = {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(DesktopStateError::MessageHistory);
            }
            let account = device.identity().account_id();
            let result = hub_app::run_store_work(|| {
                let authority = self
                    .app
                    .current_manifest_authority(account)
                    .map_err(|_| DesktopStateError::MessageHistory)?;
                self.app
                    .friend_packet_authoring()
                    .pin_direct_message(
                        device.signing_device(),
                        authority,
                        peer,
                        target,
                        pinned,
                        authored_at_ms,
                        &mut OsEntropy,
                    )
                    .map_err(|error| match error {
                        hub_app::FriendPacketAuthoringError::PinTargetUnavailable => {
                            DesktopStateError::DmPinTargetMissing
                        }
                        _ => DesktopStateError::MessageHistory,
                    })
            });
            device.lock();
            result
        };
        result.map(|_| ())
    }

    /// #142: one page of the conversation's shared pinned list, newest change
    /// first.
    pub async fn pinned_direct_messages(
        &self,
        peer_account_id: String,
        before: Option<String>,
    ) -> Result<DirectPinnedMessagesResponse, DesktopStateError> {
        let peer = parse_account_id(&peer_account_id)?;
        let device = self
            .bind_device_for_read(DesktopStateError::FriendNetworkUnavailable, || {
                DesktopStateError::MessageHistory
            })
            .await?;
        let local_account = device.identity().account_id();
        let (messages, next_cursor) = hub_app::run_store_work(|| {
            self.app.message_history().pinned_messages(
                device.signing_device(),
                local_account,
                peer,
                before.as_deref(),
                CONVERSATION_PAGE_MESSAGES,
            )
        })
        .map_err(|error| match error {
            MessageHistoryError::InvalidCursor => DesktopStateError::InvalidArchiveSequence,
            _ => DesktopStateError::MessageHistory,
        })?;
        let transfers = self
            .dm_attachment_transfers
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let messages = messages
            .into_iter()
            .map(|pinned| {
                let mut snapshot = ConversationMessageSnapshot::new(
                    pinned.message,
                    &transfers,
                    local_account,
                    self.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer)),
                );
                snapshot.pinned_at_ms = Some(pinned.pinned_at_ms);
                snapshot.pinned_by_me = Some(pinned.pinned_by_me);
                snapshot
            })
            .collect();
        Ok(DirectPinnedMessagesResponse {
            messages,
            next_cursor,
        })
    }

    /// P-MULTI-DEVICE-DM, D4: edits the local account's own DM delivered as
    /// `delivery_id` in the conversation with `peer_account_id` to say `text`
    /// (for a DM with files, its caption), for every device of both accounts.
    pub async fn edit_direct_message(
        &self,
        peer_account_id: String,
        delivery_id: String,
        text: String,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let target = parse_delivery_id(&delivery_id)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let draft = {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(DesktopStateError::MessageHistory);
            }
            let draft = hub_app::run_store_work(|| {
                self.app.message_history().edit_draft(
                    device.signing_device(),
                    device.identity().account_id(),
                    peer_account,
                    target,
                    &text,
                )
            });
            device.lock();
            draft.map_err(map_change_error)?
        };
        self.send_packet_for_request(peer_account, draft, None)
            .await
    }

    /// P-MULTI-DEVICE-DM, D4: deletes the local account's own DM delivered as
    /// `delivery_id` in the conversation with `peer_account_id` for everyone.
    pub async fn delete_direct_message(
        &self,
        peer_account_id: String,
        delivery_id: String,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let target = parse_delivery_id(&delivery_id)?;
        let (local_account, pending) = {
            let _operation = self.operations.write().await;
            let StartupAccount::Ready(identity) = self.ready_account()? else {
                unreachable!("ready_account returned a non-ready account")
            };
            let local_account = identity.account_id();
            self.app
                .message_history()
                .prepare_delete_draft(local_account, peer_account, target)
                .map_err(map_change_error)?;
            let pending = self
                .app
                .store()
                .outbox()
                .get(target)
                .map_err(|_| DesktopStateError::DeliveryAction)?;
            if pending.as_ref().is_some_and(|delivery| {
                delivery.envelope.from_account != local_account
                    || delivery.envelope.to_account != peer_account
            }) {
                return Err(DesktopStateError::DeliveryAction);
            }
            (local_account, pending.is_some())
        };
        if pending {
            // This path captures the mailbox copy under the retry lock before cancelling it.
            if let Err(error) = self.cancel_delivery_typed(peer_account, target).await {
                let status = self
                    .app
                    .store()
                    .outbox()
                    .status(target)
                    .map_err(|_| DesktopStateError::DeliveryAction)?;
                // A receipt can settle the original while cancellation waits for the lock.
                // A still-pending or absent delivery must not hide a cancellation error.
                if !status.is_some_and(|status| status.state != hub_store::OutboxState::Pending) {
                    return Err(error);
                }
            }
        }
        let draft = {
            let _operation = self.operations.write().await;
            let StartupAccount::Ready(identity) = self.ready_account()? else {
                unreachable!("ready_account returned a non-ready account")
            };
            if identity.account_id() != local_account {
                return Err(DesktopStateError::PacketNetworkUnavailable);
            }
            self.app
                .message_history()
                .delete_draft(local_account, peer_account, target)
                .await
                .map_err(map_change_error)?
        };
        self.send_packet_for_request(peer_account, draft, None)
            .await
    }

    pub async fn mark_conversation_read(
        &self,
        peer_account_id: String,
        archive_seq: String,
    ) -> Result<MarkConversationReadResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        let archive_seq = parse_archive_sequence(&archive_seq)?;
        let _operation = self.operations.write().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let read_through_seq = self
            .app
            .message_history()
            .mark_read_through(identity.account_id(), peer_account_id, archive_seq)
            .map_err(|_| DesktopStateError::MessageHistory)?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(MarkConversationReadResponse {
            revision,
            read_through_seq: read_through_seq.to_string(),
        })
    }

    /// P-FORWARD-COMPAT slice 3: the DMs `peer_account_id` sent that this
    /// build parked and a newer one shows, oldest first.
    pub async fn conversation_placeholders(
        &self,
        peer_account_id: String,
    ) -> Result<Vec<ConversationPlaceholderSnapshot>, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        if self.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer_account_id)) {
            return Ok(Vec::new());
        }
        let _operation = self.operations.write().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let placeholders = hub_app::run_store_work(|| {
            self.app
                .message_history()
                .placeholders(identity.account_id(), peer_account_id)
        })
        .map_err(|_| DesktopStateError::MessageHistory)?;
        Ok(placeholders
            .into_iter()
            .map(ConversationPlaceholderSnapshot::of)
            .collect())
    }

    pub async fn clear_conversation_history(
        &self,
        peer_account_id: String,
    ) -> Result<ClearConversationHistoryResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        let _operation = self.operations.write().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        // R-DESK-1: clearing removes every archived DM of the conversation.
        let removed = hub_app::run_store_work(|| {
            self.app
                .message_history()
                .clear_conversation(identity.account_id(), peer_account_id)
        })
        .map_err(|_| DesktopStateError::MessageHistory)?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        drop(_operation);
        if let Ok((device, binding)) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
        {
            let guard = self.operations.write().await;
            let current = self.device_binding_is_current(&binding, &device)
                && device.identity().account_id() == identity.account_id();
            drop(guard);
            if current {
                let app = Arc::clone(&self.app);
                let account = identity.account_id();
                let _ = tokio::task::spawn_blocking(move || {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .and_then(|time| u64::try_from(time.as_millis()).ok());
                    if let Some(now) = now {
                        let _ = app.reconcile_direct_message_attachment_pins(
                            device.signing_device(),
                            account,
                            now,
                        );
                    }
                    device.lock();
                })
                .await;
            } else {
                device.lock();
            }
        }
        Ok(ClearConversationHistoryResponse { revision, removed })
    }
}

impl ConversationPageResponse {
    fn new(
        revision: u64,
        page: ConversationHistoryPage,
        transfers: &DmAttachmentTransfers,
        local_account: hub_core::ids::AccountId,
        locked: bool,
    ) -> Self {
        Self {
            revision,
            locked,
            messages: page
                .messages
                .into_iter()
                .map(|message| {
                    ConversationMessageSnapshot::new(message, transfers, local_account, locked)
                })
                .collect(),
            next_before_seq: page.next_before,
            read_through_seq: page.read_through_seq.map(|value| value.to_string()),
            read_through_created_at_ms: page.read_through_created_at_ms,
        }
    }
}

impl ConversationAroundResponse {
    fn new(
        revision: u64,
        around: ConversationAroundPage,
        transfers: &DmAttachmentTransfers,
        local_account: hub_core::ids::AccountId,
        locked: bool,
    ) -> Self {
        let page =
            ConversationPageResponse::new(revision, around.page, transfers, local_account, locked);
        Self {
            revision,
            locked,
            messages: page.messages,
            next_before_seq: page.next_before_seq,
            read_through_seq: page.read_through_seq,
            read_through_created_at_ms: page.read_through_created_at_ms,
            has_newer: around.has_newer,
        }
    }
}

/// The code of an edit or delete the message history refused.
fn map_change_error(error: MessageHistoryError) -> DesktopStateError {
    match error {
        MessageHistoryError::ChangeTargetUnavailable => {
            DesktopStateError::DirectMessageChangeUnavailable
        }
        MessageHistoryError::EmptyEdit => DesktopStateError::DirectMessageEditEmpty,
        MessageHistoryError::ReactionTargetUnavailable => {
            DesktopStateError::DirectMessageReactionUnavailable
        }
        MessageHistoryError::ReactionAtCapacity => {
            DesktopStateError::DirectMessageReactionAtCapacity
        }
        MessageHistoryError::PollTargetUnavailable => DesktopStateError::PollNotFound,
        MessageHistoryError::PollAlreadyDefined => DesktopStateError::PollSetupFailed,
        MessageHistoryError::PollMessageNotEditable => DesktopStateError::PollMessageNotEditable,
        MessageHistoryError::PollNotAuthor => DesktopStateError::PollNotAuthor,
        MessageHistoryError::PollClosed => DesktopStateError::PollClosed,
        MessageHistoryError::PollAlreadyEnded => DesktopStateError::PollAlreadyEnded,
        MessageHistoryError::PollInvalidChoices => DesktopStateError::PollInvalidChoices,
        MessageHistoryError::PollShape(_) => DesktopStateError::PollInvalidChoices,
        MessageHistoryError::Limit(_) => DesktopStateError::PacketPayloadTooLarge,
        _ => DesktopStateError::MessageHistory,
    }
}

impl ConversationMessageSnapshot {
    /// `transfers` tells a file this session is fetching, or failed to, from
    /// one it has not tried.
    fn new(
        message: ConversationMessage,
        transfers: &DmAttachmentTransfers,
        local_account: hub_core::ids::AccountId,
        locked: bool,
    ) -> Self {
        let mentions_me = message.reply_to.as_ref().is_some_and(|reply| {
            matches!(
                &reply.state,
                ConversationReplyState::Available {
                    mentions_reader: true,
                    ..
                }
            )
        });
        if locked {
            // #173: ids, direction, times and delivery state stay; content does not.
            return Self {
                direction: message.direction.into(),
                peer_account_id: encode_id(message.peer_account_id.as_bytes()),
                delivery_id: encode_id(message.delivery_id.as_bytes()),
                packet_id: encode_id(message.packet_id.as_bytes()),
                created_at_ms: message.created_at_ms,
                admitted_at_ms: message.admitted_at_ms,
                archive_seq: message.archive_seq.to_string(),
                page_cursor: message.page_cursor,
                text: String::new(),
                edited_at_ms: None,
                mentions_me,
                unreadable: message.unreadable,
                reactions: Vec::new(),
                poll: None,
                reply_to: None,
                pinned: false,
                pinned_at_ms: None,
                pinned_by_me: None,
                friend_copy: message.friend_copy,
                attachments: Vec::new(),
                gif: None,
                gif_invalid: false,
                sticker: None,
                forwarded: false,
                link_preview: None,
                video_posters: Vec::new(),
                ai_sent_by: None,
            };
        }
        Self {
            direction: message.direction.into(),
            peer_account_id: encode_id(message.peer_account_id.as_bytes()),
            delivery_id: encode_id(message.delivery_id.as_bytes()),
            packet_id: encode_id(message.packet_id.as_bytes()),
            created_at_ms: message.created_at_ms,
            admitted_at_ms: message.admitted_at_ms,
            archive_seq: message.archive_seq.to_string(),
            page_cursor: message.page_cursor,
            text: message.text,
            edited_at_ms: message.edited_at_ms,
            mentions_me,
            unreadable: message.unreadable,
            reactions: message
                .reactions
                .into_iter()
                .map(|reaction| ConversationReactionSnapshot {
                    emoji: reaction.emoji,
                    count: reaction.reactors.len(),
                    reacted_by_me: reaction.reactors.contains(&local_account),
                })
                .collect(),
            poll: message.poll.map(ConversationPollSnapshot::of),
            reply_to: message.reply_to.map(ConversationReplySnapshot::from),
            pinned: message.pinned,
            pinned_at_ms: message.pinned.then_some(message.pinned_at_ms),
            pinned_by_me: message.pinned.then_some(message.pinned_by_me),
            friend_copy: message.friend_copy,
            attachments: message
                .attachments
                .into_iter()
                .map(|attachment| DmAttachmentSnapshot::new(attachment, transfers))
                .collect(),
            gif: message.gif.map(ConversationGifSnapshot::from),
            gif_invalid: message.gif_invalid,
            sticker: message.sticker.map(ConversationStickerSnapshot::from),
            forwarded: message.forwarded,
            link_preview: message
                .link_preview
                .as_ref()
                .map(super::LinkPreviewSnapshot::from),
            video_posters: message
                .video_posters
                .iter()
                .map(super::VideoPosterSnapshot::from)
                .collect(),
            ai_sent_by: message.ai_sent.as_ref().map(AiSentSnapshot::of),
        }
    }
}

impl From<ConversationReply> for ConversationReplySnapshot {
    fn from(reply: ConversationReply) -> Self {
        let delivery_id = encode_id(reply.delivery_id.as_bytes());
        let expression = reply.expression.map(ConversationExpressionSnapshot::from);
        match reply.state {
            ConversationReplyState::Available {
                author_account_id,
                excerpt,
                mentions_reader,
            } => Self {
                delivery_id,
                state: ConversationReplyStateSnapshot::Available,
                author_account_id: Some(encode_id(author_account_id.as_bytes())),
                excerpt: Some(excerpt),
                mentions_reader,
                expression,
            },
            ConversationReplyState::Missing => Self {
                delivery_id,
                state: ConversationReplyStateSnapshot::Missing,
                author_account_id: None,
                excerpt: None,
                mentions_reader: false,
                expression,
            },
        }
    }
}

impl From<ConversationExpression> for ConversationExpressionSnapshot {
    fn from(expression: ConversationExpression) -> Self {
        match expression {
            ConversationExpression::Gif => Self::Gif,
            ConversationExpression::Sticker => Self::Sticker,
        }
    }
}

impl From<LocalMessageDirection> for ConversationDirectionSnapshot {
    fn from(direction: LocalMessageDirection) -> Self {
        match direction {
            LocalMessageDirection::Incoming => Self::Incoming,
            LocalMessageDirection::Outgoing => Self::Outgoing,
        }
    }
}

fn parse_archive_sequence(value: &str) -> Result<u64, DesktopStateError> {
    if value.is_empty()
        || value.starts_with('0')
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(DesktopStateError::InvalidArchiveSequence);
    }
    value
        .parse()
        .map_err(|_| DesktopStateError::InvalidArchiveSequence)
}

#[cfg(test)]
mod tests {
    use hub_app::ConversationAttachment;
    use hub_core::ids::{AccountId, ContentId, DeliveryId, PacketId};

    use super::*;

    fn message(reply_to: Option<ConversationReply>) -> ConversationMessage {
        ConversationMessage {
            peer_account_id: AccountId::from_bytes([1; 32]),
            direction: LocalMessageDirection::Incoming,
            delivery_id: DeliveryId::from_bytes([2; 16]),
            packet_id: PacketId::from_bytes([3; 32]),
            created_at_ms: 10,
            admitted_at_ms: 11,
            archive_seq: 4,
            page_cursor: "184467440737095516164".to_owned(),
            text: "coming".to_owned(),
            edited_at_ms: None,
            unreadable: false,
            reply_to,
            attachments: Vec::new(),
            gif: None,
            gif_invalid: false,
            sticker: None,
            reactions: Vec::new(),
            poll: None,
            pinned: false,
            pinned_at_ms: 0,
            pinned_by_me: false,
            friend_copy: false,
            forwarded: false,
            link_preview: None,
            video_posters: Vec::new(),
            ai_sent: None,
        }
    }

    /// #182: a friend's shared copy is never counted as unread, even past both read marks.
    #[test]
    fn a_friend_copy_is_never_unread() {
        let row = |friend_copy| {
            ConversationMessageSnapshot::new(
                ConversationMessage {
                    friend_copy,
                    ..message(None)
                },
                &DmAttachmentTransfers::default(),
                AccountId::from_bytes([8; 32]),
                false,
            )
        };
        let page = ConversationPageResponse {
            revision: 1,
            locked: false,
            messages: vec![
                ConversationMessageSnapshot::new(
                    ConversationMessage {
                        friend_copy: true,
                        archive_seq: 2,
                        ..message(None)
                    },
                    &DmAttachmentTransfers::default(),
                    AccountId::from_bytes([8; 32]),
                    false,
                ),
                row(false),
            ],
            next_before_seq: None,
            read_through_seq: Some("0".to_owned()),
            read_through_created_at_ms: Some(0),
        };
        assert_eq!(
            page.unread_incoming_since(0),
            1,
            "only the delivered copy is unread"
        );
    }

    /// N1: a DM list reads every row under one device unlock, and never fires
    /// the "DM opened" profile-card ask; opening one DM still does both.
    #[tokio::test]
    async fn listing_two_hundred_peers_unlocks_once_and_asks_no_profile_card() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let unlocks = state.device_unlocks.load(Ordering::Relaxed);
        let asks = state.dm_open_profile_card_asks.load(Ordering::Relaxed);
        let peers: Vec<String> = (1..=200).map(|index| format!("{index:064x}")).collect();

        let rows = state.dm_summary_pages(peers.clone()).await.unwrap();

        assert_eq!(rows.len(), 200);
        assert!(rows.iter().all(|(_, page)| page.is_ok()));
        assert_eq!(
            state.device_unlocks.load(Ordering::Relaxed) - unlocks,
            1,
            "the whole list takes one device unlock"
        );
        assert_eq!(
            state.dm_open_profile_card_asks.load(Ordering::Relaxed) - asks,
            0,
            "listing DMs must not ask for profile cards"
        );

        state
            .conversation_page(peers[0].clone(), None)
            .await
            .unwrap();
        assert_eq!(
            state.device_unlocks.load(Ordering::Relaxed) - unlocks,
            2,
            "opening a DM unlocks its own page"
        );
        assert_eq!(
            state.dm_open_profile_card_asks.load(Ordering::Relaxed) - asks,
            1,
            "opening a DM still asks for its profile card"
        );
    }

    /// Test round 1, T20: a DM's reply crosses the snapshot flat, in both of
    /// its states, and a DM that answers nothing carries `null`.
    #[test]
    fn a_conversation_message_carries_its_reply() {
        let snapshot = |reply_to| {
            serde_json::to_value(ConversationMessageSnapshot::new(
                message(reply_to),
                &DmAttachmentTransfers::default(),
                AccountId::from_bytes([8; 32]),
                false,
            ))
            .unwrap()
        };

        assert!(snapshot(None)["replyTo"].is_null());

        let available = snapshot(Some(ConversationReply {
            delivery_id: DeliveryId::from_bytes([5; 16]),
            state: ConversationReplyState::Available {
                author_account_id: AccountId::from_bytes([6; 32]),
                excerpt: "lunch?".to_owned(),
                mentions_reader: true,
            },
            expression: None,
        }));
        assert_eq!(
            available["replyTo"],
            serde_json::json!({
                "deliveryId": encode_id(&[5; 16]),
                "state": "available",
                "authorAccountId": encode_id(&[6; 32]),
                "excerpt": "lunch?",
                "mentionsReader": true,
                "expression": null,
            })
        );

        let missing = snapshot(Some(ConversationReply {
            delivery_id: DeliveryId::from_bytes([5; 16]),
            state: ConversationReplyState::Missing,
            expression: None,
        }));
        assert_eq!(missing["replyTo"]["state"], "missing");
        assert!(missing["replyTo"]["authorAccountId"].is_null());
        assert!(missing["replyTo"]["excerpt"].is_null());
        assert_eq!(missing["replyTo"]["mentionsReader"], false);
        assert!(missing["replyTo"]["expression"].is_null());
    }

    /// A GIF DM crosses the snapshot with its validated reference and a
    /// reply to it names the localized expression instead of a title.
    #[test]
    fn a_gif_message_snapshot_carries_its_reference_and_localized_expression() {
        let mut gif = message(Some(ConversationReply {
            delivery_id: DeliveryId::from_bytes([5; 16]),
            state: ConversationReplyState::Available {
                author_account_id: AccountId::from_bytes([6; 32]),
                excerpt: String::new(),
                mentions_reader: false,
            },
            expression: Some(ConversationExpression::Gif),
        }));
        gif.text = String::new();
        gif.gif = Some(ConversationGif {
            id: "abc123".to_owned(),
            title: "A waving crab".to_owned(),
            animated_url: "https://media.giphy.com/media/abc123/giphy.gif".to_owned(),
            still_url: "https://media.giphy.com/media/abc123/giphy_s.gif".to_owned(),
            width: 480,
            height: 270,
        });
        let snapshot = serde_json::to_value(ConversationMessageSnapshot::new(
            gif,
            &DmAttachmentTransfers::default(),
            AccountId::from_bytes([8; 32]),
            false,
        ))
        .unwrap();
        assert_eq!(snapshot["text"], "");
        assert_eq!(snapshot["gif"]["id"], "abc123");
        assert_eq!(
            snapshot["gif"]["animatedUrl"],
            "https://media.giphy.com/media/abc123/giphy.gif"
        );
        assert_eq!(snapshot["replyTo"]["expression"], "gif");
    }

    /// Test round 1, T29h: a DM's files cross the snapshot with their state,
    /// and a DM that carries none has an empty list.
    /// #173 test 3: a locked page keeps ids, direction, times and the mention, and nothing of
    /// the text, files, reply or reactions.
    #[test]
    fn a_locked_message_keeps_ids_and_mentions_but_no_content() {
        let mut message = message(Some(ConversationReply {
            delivery_id: DeliveryId::from_bytes([5; 16]),
            state: ConversationReplyState::Available {
                author_account_id: AccountId::from_bytes([6; 32]),
                excerpt: "MARKER reply".to_owned(),
                mentions_reader: true,
            },
            expression: None,
        }));
        message.text = "MARKER message".to_owned();
        message.attachments = vec![ConversationAttachment {
            content_id: ContentId::from_bytes([7; 32]),
            file_name: "MARKER.png".to_owned(),
            media_type: "image/png".to_owned(),
            plaintext_bytes: 12,
            available: true,
            wait: None,
        }];
        let snapshot = serde_json::to_value(ConversationMessageSnapshot::new(
            message,
            &DmAttachmentTransfers::default(),
            AccountId::from_bytes([8; 32]),
            true,
        ))
        .unwrap();
        assert_eq!(snapshot["text"], "");
        assert_eq!(snapshot["editedAtMs"], serde_json::Value::Null);
        assert_eq!(snapshot["replyTo"], serde_json::Value::Null);
        assert_eq!(snapshot["attachments"], serde_json::json!([]));
        assert_eq!(snapshot["reactions"], serde_json::json!([]));
        assert_eq!(snapshot["mentionsMe"], true);
        assert!(!serde_json::to_string(&snapshot).unwrap().contains("MARKER"));
    }

    #[test]
    fn a_conversation_message_carries_its_files() {
        let mut with_files = message(None);
        with_files.attachments = vec![ConversationAttachment {
            content_id: ContentId::from_bytes([7; 32]),
            file_name: "photo.png".to_owned(),
            media_type: "image/png".to_owned(),
            plaintext_bytes: 12,
            available: false,
            wait: None,
        }];
        let snapshot = serde_json::to_value(ConversationMessageSnapshot::new(
            with_files,
            &DmAttachmentTransfers::default(),
            AccountId::from_bytes([8; 32]),
            false,
        ))
        .unwrap();
        assert_eq!(
            snapshot["attachments"],
            serde_json::json!([{
                "contentId": encode_id(&[7; 32]),
                "fileName": "photo.png",
                "mediaType": "image/png",
                "plaintextBytes": 12,
                "state": "not_downloaded",
                "failure": null,
                "fetchCancelId": null,
                "wait": null,
            }])
        );
        let plain = serde_json::to_value(ConversationMessageSnapshot::new(
            message(None),
            &DmAttachmentTransfers::default(),
            AccountId::from_bytes([8; 32]),
            false,
        ))
        .unwrap();
        assert_eq!(plain["attachments"], serde_json::json!([]));
    }
}
