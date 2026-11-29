//! Replies in Space channels (test round 1, T20): a message may answer an
//! earlier message of its own channel, as on Discord.
//!
//! # Where the reference lives
//!
//! The reply reference -- the target's create operation id -- rides inside
//! the reply's encrypted body, after its payload
//! (`hub_core::channel_message_payload::ChannelMessageBody`), so nobody
//! outside the channel's key learns which message answers which, and a
//! message that answers nothing keeps exactly the bytes it always had.
//! Admission never decrypts a body, so it never sees the reference either:
//! its rules are kept where the body is at hand.
//!
//! # Authoring
//!
//! [`ScopedRoomUseCases::send_reply`] and a reply sent with attachments
//! check the target before anything is signed
//! ([`ScopedRoomUseCases::require_reply_target`]): one this device stores in
//! another channel, or stores as anything but a message's create, is refused
//! with [`ScopedRoomError::ReplyTargetOutsideChannel`]. One it does not store
//! at all is let through -- the reply is kept, and reads as missing until the
//! target arrives. An edit keeps the reply its message had, as it keeps its
//! attachments ([`ScopedRoomUseCases::shown_message_body`]), and a reader
//! takes both from the create whatever an edit carries
//! ([`ScopedRoomUseCases::open_shown_message_body`]), so the reference never
//! changes under a message.
//!
//! # Reading
//!
//! Every read of a message resolves its reference afresh against what this
//! device holds ([`ScopedRoomUseCases::mark_replies`]), so a reply shows its
//! target's current text, and an edit or delete of the target shows on the
//! reply's next read: [`ScopedReplyState::Available`] with the target's
//! author, name, excerpt and attachment flag, [`ScopedReplyState::Deleted`],
//! or [`ScopedReplyState::Missing`] for anything the reader may not see or
//! does not hold -- including a target in another channel, which reads
//! exactly like one never synced, so a reply tells nobody anything about a
//! channel they cannot read. A reply mentions the target's author, as a
//! Discord reply pings it: the view says so for the local account
//! (`mentions_reader`), and a notification rule reads that flag.

use std::collections::BTreeMap;

use hub_core::{
    channel_message_payload::{ChannelMessageBody, ChannelMessageReplyReference},
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{GovernanceState, ScopedChannelHistory};

use super::{
    ScopedRoomError, ScopedRoomUseCases, index, member_profiles,
    projection::{MessageBodyRead, ScopedMessageExpression, ScopedMessageView, ScopedReplyState},
    word_filter::HeldReader,
};
use crate::message_history::reply_excerpt;

/// What one reply target is on this device, before it is named for a
/// particular reply: whether the reply mentions the reader depends on who
/// wrote the reply too.
enum ReplyTarget {
    Available {
        author_account_id: AccountId,
        excerpt: String,
        has_attachments: bool,
        expression: Option<ScopedMessageExpression>,
        /// The slash command the target runs: the bot it names and the command's name.
        command: Option<(AccountId, String)>,
    },
    Deleted {
        author_account_id: AccountId,
    },
    Missing,
}

impl ScopedRoomUseCases {
    /// The reference a reply to `target_operation_id` in `channel_id`
    /// carries, refused with [`ScopedRoomError::ReplyTargetOutsideChannel`]
    /// when this device stores that operation in another channel or as
    /// anything but a message's create (see the module doc). One this device
    /// does not store is referenced all the same.
    pub(super) fn require_reply_target(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        target_operation_id: RoomOperationId,
    ) -> Result<ChannelMessageReplyReference, ScopedRoomError> {
        let stored = index::indexed_content_channel(self.app.store(), target_operation_id)?;
        if stored
            .is_some_and(|(stored_channel, is_create)| stored_channel != channel_id || !is_create)
        {
            return Err(ScopedRoomError::ReplyTargetOutsideChannel {
                room_id,
                channel_id,
                target_operation_id,
            });
        }
        Ok(ChannelMessageReplyReference {
            ext: Default::default(),
            version: WireVersion::new(),
            target_operation_id,
        })
    }

    /// The body the message `create_operation_id` creates in `channel_id`
    /// shows ([`Self::open_shown_message_body`]): its current revision's
    /// text, its create's attachments and reply. What an edit of it carries
    /// on besides its new text. `None` for a message this device does not
    /// hold or cannot open -- the edit then carries nothing on, and readers
    /// still show the create's.
    pub(super) fn shown_message_body(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
    ) -> Result<Option<ChannelMessageBody>, ScopedRoomError> {
        let Some(message) = self.resolve_message(room_id, channel_id, create_operation_id)? else {
            return Ok(None);
        };
        let current = message.current.as_ref().unwrap_or(&message.create);
        Ok(
            match self.open_shown_message_body(
                device,
                room_id,
                channel_id,
                &message.create,
                current,
            )? {
                MessageBodyRead::Opened(body) => Some(*body),
                MessageBodyRead::ContentPending
                | MessageBodyRead::KeyPending
                | MessageBodyRead::Malformed
                | MessageBodyRead::NeedsNewerVersion => None,
            },
        )
    }

    /// Resolves the target of every reply among `views`, all of
    /// `channel_id` and read with `state` (see the module doc's "Reading"):
    /// each target once, however many replies name it, with the names the
    /// member list shows.
    pub(super) fn mark_replies(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &GovernanceState,
        views: &mut [ScopedMessageView],
    ) -> Result<(), ScopedRoomError> {
        if views.iter().all(|view| view.reply_to.is_none()) {
            return Ok(());
        }
        let local_account_id = self.local_account_id()?;
        let history = state.channel_history(local_account_id, channel_id);
        let reader = self.held_reader(state)?;
        let mut names = BTreeMap::new();
        let mut targets: BTreeMap<RoomOperationId, ReplyTarget> = BTreeMap::new();
        for view in views.iter_mut() {
            let reply_author = view.author_account_id;
            let Some(reply) = view.reply_to.as_mut() else {
                continue;
            };
            let target_operation_id = reply.target_operation_id;
            if let std::collections::btree_map::Entry::Vacant(entry) =
                targets.entry(target_operation_id)
            {
                let target = self.reply_target(
                    device,
                    room_id,
                    channel_id,
                    history,
                    state,
                    &reader,
                    target_operation_id,
                )?;
                entry.insert(target);
            }
            let mentions = |author_account_id: AccountId| {
                author_account_id == local_account_id && reply_author != local_account_id
            };
            reply.expression = match &targets[&target_operation_id] {
                ReplyTarget::Available { expression, .. } => *expression,
                ReplyTarget::Deleted { .. } | ReplyTarget::Missing => None,
            };
            // Only the bot a command names answers it: anyone else's reply quotes the
            // command's text, never a "used /<command>" line that reads as the bot's answer.
            reply.command = match &targets[&target_operation_id] {
                ReplyTarget::Available {
                    command: Some((bot, name)),
                    ..
                } if *bot == reply_author => Some(name.clone()),
                ReplyTarget::Available { .. }
                | ReplyTarget::Deleted { .. }
                | ReplyTarget::Missing => None,
            };
            reply.state = match &targets[&target_operation_id] {
                ReplyTarget::Available {
                    author_account_id,
                    excerpt,
                    has_attachments,
                    ..
                } => ScopedReplyState::Available {
                    author_account_id: *author_account_id,
                    author_display_name: names
                        .entry(*author_account_id)
                        .or_insert_with(|| {
                            member_profiles::member_display_name(
                                &self.app,
                                room_id,
                                state,
                                local_account_id,
                                *author_account_id,
                            )
                        })
                        .clone(),
                    excerpt: excerpt.clone(),
                    has_attachments: *has_attachments,
                    mentions_reader: mentions(*author_account_id),
                },
                ReplyTarget::Deleted { author_account_id } => ScopedReplyState::Deleted {
                    author_account_id: *author_account_id,
                    author_display_name: names
                        .entry(*author_account_id)
                        .or_insert_with(|| {
                            member_profiles::member_display_name(
                                &self.app,
                                room_id,
                                state,
                                local_account_id,
                                *author_account_id,
                            )
                        })
                        .clone(),
                    mentions_reader: mentions(*author_account_id),
                },
                ReplyTarget::Missing => ScopedReplyState::Missing,
            };
        }
        Ok(())
    }

    /// What the message `target_operation_id` creates in `channel_id` is
    /// to a reader whose history of the channel is `history`: the same
    /// resolution a page gives the message itself, reduced to what a reply
    /// shows of it -- the Space's word filter, in `state`, masking its
    /// excerpt, and a target that waits for review missing for a reader the
    /// page would not show it to, `reader` (test round 1, T34).
    #[allow(clippy::too_many_arguments)]
    fn reply_target(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        history: Option<ScopedChannelHistory>,
        state: &GovernanceState,
        reader: &HeldReader,
        target_operation_id: RoomOperationId,
    ) -> Result<ReplyTarget, ScopedRoomError> {
        let Some(history) = history else {
            return Ok(ReplyTarget::Missing);
        };
        let Some(message) = self.resolve_message(room_id, channel_id, target_operation_id)? else {
            return Ok(ReplyTarget::Missing);
        };
        let create = &message.create.unsigned.id_body;
        if !history.shows(create.created_at_ms) {
            return Ok(ReplyTarget::Missing);
        }
        let author_account_id = create.author_account_id;
        if message.deleted {
            return Ok(ReplyTarget::Deleted { author_account_id });
        }
        let Some(current) = &message.current else {
            return Ok(ReplyTarget::Missing);
        };
        let body = match self.open_shown_message_body(
            device,
            room_id,
            channel_id,
            &message.create,
            current,
        )? {
            MessageBodyRead::Opened(body) => *body,
            MessageBodyRead::ContentPending
            | MessageBodyRead::KeyPending
            | MessageBodyRead::Malformed
            | MessageBodyRead::NeedsNewerVersion => return Ok(ReplyTarget::Missing),
        };
        // #220: the excerpt reads the text as this reader shows it, its
        // references resolved (`super::text_refs`).
        let text = body.payload.text.map(|text| text.into_inner());
        let refs = self.local_shown_refs(state, room_id, text.as_deref(), &body.payload.ext)?;
        let filtered = self.filter_revision(state, channel_id, current, text, &refs)?;
        if !reader.shows_review(author_account_id, filtered.review.as_ref()) {
            return Ok(ReplyTarget::Missing);
        }
        let expression = if body.payload.ext.gif.is_some() {
            Some(ScopedMessageExpression::Gif)
        } else if body.payload.ext.sticker.is_some() {
            Some(ScopedMessageExpression::Sticker)
        } else {
            None
        };
        let command = body
            .payload
            .ext
            .bot_command
            .as_ref()
            .filter(|invocation| invocation.validate_shape().is_ok())
            .map(|invocation| (invocation.bot, invocation.name.as_str().to_owned()));
        Ok(ReplyTarget::Available {
            command,
            author_account_id,
            excerpt: filtered
                .text
                .map(|text| reply_excerpt(&text))
                .unwrap_or_default(),
            has_attachments: !body.payload.attachments.is_empty(),
            expression,
        })
    }
}
