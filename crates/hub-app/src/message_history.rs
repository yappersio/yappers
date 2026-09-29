use std::collections::BTreeMap;

use hub_core::{
    bounded::LimitError,
    codec::{CanonicalWireError, encode_canonical_body},
    direct_message::{DIRECT_MESSAGE_REPLY_CONTENT_TYPE, DirectMessageReply, DirectMessageText},
    ids::{AccountId, DeliveryId, PacketId},
    wire::{ContentType, ContentTypeError, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection, LocalMessageError, open_local_message};
use hub_store::{
    ArchivedMessage, MESSAGE_ARCHIVE_CONTENT_TYPE, MessageArchivePage, MessageArchiveStoreError,
    MessageArchiveUsage,
};

use crate::HubApp;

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
    pub text: String,
    /// The DM this one answers (test round 1, T20), `None` for one that
    /// answers nothing.
    pub reply_to: Option<ConversationReply>,
}

/// The DM a conversation message answers (test round 1, T20), resolved from
/// what this device's archive holds when the page is read, so an answered
/// DM retention removed, or a cleared conversation, reads as missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationReply {
    /// The answered DM's delivery id, the id its conversation message
    /// carries.
    pub delivery_id: DeliveryId,
    pub state: ConversationReplyState,
}

/// Whether a reply's target is at hand (test round 1, T20). DMs have no
/// deletion of their own, so a target is either archived here or missing.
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
    /// removed by retention or clearing, or named from another conversation,
    /// which reads exactly the same.
    Missing,
}

/// One bounded newest-first device-local conversation page.
#[derive(Clone, PartialEq, Eq)]
pub struct ConversationHistoryPage {
    pub messages: Vec<ConversationMessage>,
    pub next_before_seq: Option<u64>,
    pub read_through_seq: Option<u64>,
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

/// What one outgoing DM carries (test round 1, T20): a plain DM's bare UTF-8
/// text under `text/plain`, byte for byte what it always was, or a reply's
/// [`DirectMessageReply`] under its own content type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectMessageDraft {
    pub content_type: ContentType,
    pub payload: Vec<u8>,
}

pub struct MessageHistoryUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> MessageHistoryUseCases<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    pub fn page(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        before_seq: Option<u64>,
        limit: usize,
    ) -> Result<ConversationHistoryPage, MessageHistoryError> {
        let page =
            self.app
                .store()
                .message_archive()
                .page(local_account, peer, before_seq, limit)?;
        self.open_page(device, local_account, peer, page)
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
            page: self.open_page(device, local_account, peer, page)?,
            has_newer,
        }))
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
        let Some(reply_to) = reply_to else {
            return Ok(DirectMessageDraft {
                content_type: ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned())?,
                payload: text.as_bytes().to_vec(),
            });
        };
        let target = self
            .app
            .store()
            .message_archive()
            .message(local_account, reply_to)?;
        if target.is_some_and(|target| target.peer_account_id() != peer) {
            return Err(MessageHistoryError::ReplyTargetOutsideConversation);
        }
        let reply = DirectMessageReply {
            version: WireVersion::new(),
            reply_to,
            text: DirectMessageText::new(text.to_owned())?,
        };
        Ok(DirectMessageDraft {
            content_type: ContentType::new(DIRECT_MESSAGE_REPLY_CONTENT_TYPE.to_owned())?,
            payload: encode_canonical_body(&reply)?,
        })
    }

    pub fn mark_read_through(
        &self,
        local_account: AccountId,
        peer: AccountId,
        archive_seq: u64,
    ) -> Result<u64, MessageHistoryError> {
        self.app
            .store()
            .message_archive()
            .mark_read_through(local_account, peer, archive_seq)
            .map_err(Into::into)
    }

    pub fn clear_conversation(
        &self,
        local_account: AccountId,
        peer: AccountId,
    ) -> Result<u64, MessageHistoryError> {
        self.app
            .store()
            .message_archive()
            .clear_conversation(local_account, peer)
            .map_err(Into::into)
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

    /// Opens every message of `page`, then resolves each reply's target:
    /// from the page itself when it is there, else with one archive read
    /// and one open per target.
    fn open_page(
        &self,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer: AccountId,
        page: MessageArchivePage,
    ) -> Result<ConversationHistoryPage, MessageHistoryError> {
        let mut opened = Vec::with_capacity(page.messages.len());
        for message in page.messages {
            let text = open_archived(device, &message)?;
            opened.push((message, text));
        }
        let mut targets: BTreeMap<DeliveryId, (LocalMessageDirection, String)> = opened
            .iter()
            .map(|(message, text)| (message.delivery_id(), (message.direction(), text.clone())))
            .collect();
        let mut messages = Vec::with_capacity(opened.len());
        for (message, text) in opened {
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
            messages.push(ConversationMessage {
                peer_account_id: message.peer_account_id(),
                direction: message.direction(),
                delivery_id: message.delivery_id(),
                packet_id: message.packet_id(),
                created_at_ms: message.created_at_ms(),
                admitted_at_ms: message.admitted_at_ms(),
                archive_seq: message.archive_seq(),
                text,
                reply_to,
            });
        }
        Ok(ConversationHistoryPage {
            messages,
            next_before_seq: page.next_before_seq,
            read_through_seq: page.read_through_seq,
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
        known: &mut BTreeMap<DeliveryId, (LocalMessageDirection, String)>,
    ) -> Result<ConversationReply, MessageHistoryError> {
        if !known.contains_key(&target) {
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
                });
            };
            let text = open_archived(device, &archived)?;
            known.insert(target, (archived.direction(), text));
        }
        let (direction, text) = &known[&target];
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
        })
    }
}

fn open_archived(
    device: &DeviceKeyBundle,
    message: &ArchivedMessage,
) -> Result<String, MessageHistoryError> {
    let binding = message.binding(device)?;
    Ok(open_local_message(device, &binding, message.sealed())?)
}

#[derive(Debug, thiserror::Error)]
pub enum MessageHistoryError {
    #[error(transparent)]
    Store(#[from] MessageArchiveStoreError),
    #[error(transparent)]
    LocalMessage(#[from] LocalMessageError),
    /// Test round 1, T20: a reply names a DM this device archived in
    /// another conversation.
    #[error("a reply may answer only a message of its own conversation")]
    ReplyTargetOutsideConversation,
    /// Test round 1, T20: a reply's text is longer than a DM may be.
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    ContentType(#[from] ContentTypeError),
}
