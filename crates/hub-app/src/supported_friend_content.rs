//! Application registry for generic friend-packet content.
//!
//! P-FORWARD-COMPAT: a content type this build does not know, or a schema
//! version of a known one it does not know, is
//! [`SupportedFriendPacketContent::Unknown`] -- receipted and parked, never
//! refused -- while the retired protocols' types stay refused: they are
//! known, and no build accepts them again. A known type in another payload
//! class stays a hard reject.

use hub_core::{
    audio::{
        AUDIO_ACCEPT_CONTENT_TYPE, AUDIO_OFFER_CONTENT_TYPE, AUDIO_REJECT_CONTENT_TYPE,
        AUDIO_STOP_CONTENT_TYPE,
    },
    bot_owner::{
        BOT_CONTROL_CONTENT_TYPE, BOT_CONTROL_REPLY_CONTENT_TYPE, BOT_OWNER_GRANT_CONTENT_TYPE,
        BOT_PAIR_CONTENT_TYPE,
    },
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_CONTENT_TYPE,
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE, DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        DIRECT_MESSAGE_GIF_CONTENT_TYPE, DIRECT_MESSAGE_PIN_CONTENT_TYPE,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE, DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE, DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
    },
    dm_history_share::{
        DM_HISTORY_SHARE_GRANT_CONTENT_TYPE, DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE,
    },
    friend::RETIRED_FRIEND_CONTENT_TYPES,
    profile_card::{PROFILE_CARD_CONTENT_TYPE, PROFILE_CARD_REQUEST_CONTENT_TYPE},
    push::PushWakeClass,
    relationship_freeze_evidence::RELATIONSHIP_FREEZE_EVIDENCE_CONTENT_TYPE,
    restore_locator::RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE,
    webxdc::WEBXDC_UPDATE_CONTENT_TYPE,
    wire::{PacketKind, PayloadClass},
};

const OPAQUE_CONTENT_TYPE: &str = "application/octet-stream";
const CURRENT_SCHEMA_VERSION: u16 = 1;

/// Content types that travel only between one account's own devices (P-SIBLING-MAILBOX-CARRIER):
/// known to this build, and never friend-packet content.
const OWN_ACCOUNT_CONTENT_TYPES: [&str; 1] = [hub_core::dm_history::DM_SIBLING_COPY_CONTENT_TYPE];

/// P-FORWARD-COMPAT: an unknown content type under this prefix is a DM a
/// newer build shows, so this one shows a row saying it needs a newer
/// version; any other unknown type stays silent.
const VISIBLE_UNKNOWN_PREFIX: &str = "application/vnd.hub.direct-message.";

/// Whether an unknown DM of `content_type` shows a placeholder row.
pub(crate) fn shows_placeholder(content_type: &str) -> bool {
    content_type.starts_with(VISIBLE_UNKNOWN_PREFIX)
}

/// R5: what the mailbox's push wake for a packet of `kind` and `content_type` to a friend is for.
/// A new DM or a friend request is new mail and a call offer rings; everything else (edits,
/// deletes, reactions, the rest of a call's controls, profile cards, friend decisions) is sync
/// the device fetches when it next opens, and wakes nobody.
pub(crate) fn mailbox_wake_class(kind: PacketKind, content_type: &str) -> PushWakeClass {
    match kind {
        PacketKind::GENERIC => SupportedFriendPacketContent::from_content_type(content_type)
            .map_or(
                PushWakeClass::NONE,
                SupportedFriendPacketContent::wake_class,
            ),
        _ => PushWakeClass::NONE,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SupportedFriendPacketContent {
    /// A DM with text, answering an earlier one or not: archived with its
    /// whole body.
    DirectMessage,
    /// A DM that carries files (test round 1, T29h), archived like
    /// [`Self::DirectMessage`].
    DirectMessageAttachments,
    /// A DM carrying one GIPHY reference, archived like
    /// [`Self::DirectMessage`] and waking as new mail.
    DirectMessageGif,
    /// An edit of an earlier DM (P-MULTI-DEVICE-DM, D4): accepted and receipted, applied from
    /// slice MD6 on.
    DirectMessageEdit,
    /// A delete for everyone of an earlier DM (P-MULTI-DEVICE-DM, D4): accepted and receipted,
    /// applied from slice MD6 on.
    DirectMessageDelete,
    DirectMessageReaction,
    /// #142: a pin or unpin of one DM, shared by both people.
    DirectMessagePin,
    /// Note 33, S3: one mini app state update; kept in the instance store, never a DM row.
    DirectMessageAppUpdate,
    /// Polls: the definition behind a marked fallback message.
    DirectMessagePoll,
    /// Polls: one voter's whole current choice set.
    DirectMessagePollVote,
    /// Polls: the author's early end.
    DirectMessagePollEnd,
    ProfileCard,
    /// A friend asking for this account's profile card (#58): receipted, kept nowhere, and
    /// answered with the card.
    ProfileCardRequest,
    /// A friend's restore rendezvous grant (P-ACCOUNT-BACKUP restore locators), kept as the
    /// packet is stored.
    RestoreRendezvousGrant,
    /// The lane cutoffs a device removal of the sending account committed for this pair:
    /// admitted on its proof alone, before the sender is an accepted contact again
    /// (`crate::relationship_freeze_evidence`).
    RelationshipFreezeEvidence,
    /// #182: a friend asks this account for a range of their conversation.
    DmHistoryShareRequest,
    /// #182: a friend's device approved one share with a signed grant.
    DmHistoryShareGrant,
    /// Bot owners (`crate::bot_owner`): a pairing proof, an owner grant, a control command or
    /// its reply. Kept nowhere as a DM; handed to the bot host or the owner's "My bots" once
    /// the receipt is committed.
    BotPair,
    BotOwnerGrant,
    BotControl,
    BotControlReply,
    AudioOffer,
    AudioAccept,
    AudioReject,
    AudioStop,
    Opaque,
    /// A content type, or a schema version of a known one, this build does
    /// not know: receipted and parked (P-FORWARD-COMPAT D9).
    Unknown,
}

impl SupportedFriendPacketContent {
    pub(crate) fn validate(
        content_type: &str,
        schema_version: u16,
        payload_class: PayloadClass,
    ) -> Result<Self, UnsupportedFriendPacketContent> {
        if RETIRED_FRIEND_CONTENT_TYPES.contains(&content_type) {
            return Err(UnsupportedFriendPacketContent::Retired);
        }
        if OWN_ACCOUNT_CONTENT_TYPES.contains(&content_type) {
            return Err(UnsupportedFriendPacketContent::OwnAccountOnly);
        }
        let Some(content) = Self::from_content_type(content_type) else {
            return Ok(Self::Unknown);
        };
        if payload_class != content.payload_class() {
            return Err(UnsupportedFriendPacketContent::PayloadClass);
        }
        if schema_version != CURRENT_SCHEMA_VERSION {
            return Ok(Self::Unknown);
        }
        Ok(content)
    }

    /// [`Self::validate`] for content this build sends: it sends only what
    /// it knows.
    pub(crate) fn validate_outgoing(
        content_type: &str,
        schema_version: u16,
        payload_class: PayloadClass,
    ) -> Result<Self, UnsupportedFriendPacketContent> {
        match Self::validate(content_type, schema_version, payload_class)? {
            Self::Unknown => Err(UnsupportedFriendPacketContent::UnknownToThisBuild),
            content => Ok(content),
        }
    }

    /// The known content `content_type` names.
    fn from_content_type(content_type: &str) -> Option<Self> {
        Some(match content_type {
            DIRECT_MESSAGE_CONTENT_TYPE => Self::DirectMessage,
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => Self::DirectMessageAttachments,
            DIRECT_MESSAGE_GIF_CONTENT_TYPE => Self::DirectMessageGif,
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE => Self::DirectMessageEdit,
            DIRECT_MESSAGE_DELETE_CONTENT_TYPE => Self::DirectMessageDelete,
            DIRECT_MESSAGE_REACTION_CONTENT_TYPE => Self::DirectMessageReaction,
            DIRECT_MESSAGE_PIN_CONTENT_TYPE => Self::DirectMessagePin,
            WEBXDC_UPDATE_CONTENT_TYPE => Self::DirectMessageAppUpdate,
            DIRECT_MESSAGE_POLL_CONTENT_TYPE => Self::DirectMessagePoll,
            DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE => Self::DirectMessagePollVote,
            DIRECT_MESSAGE_POLL_END_CONTENT_TYPE => Self::DirectMessagePollEnd,
            PROFILE_CARD_CONTENT_TYPE => Self::ProfileCard,
            PROFILE_CARD_REQUEST_CONTENT_TYPE => Self::ProfileCardRequest,
            RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE => Self::RestoreRendezvousGrant,
            RELATIONSHIP_FREEZE_EVIDENCE_CONTENT_TYPE => Self::RelationshipFreezeEvidence,
            DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE => Self::DmHistoryShareRequest,
            DM_HISTORY_SHARE_GRANT_CONTENT_TYPE => Self::DmHistoryShareGrant,
            BOT_PAIR_CONTENT_TYPE => Self::BotPair,
            BOT_OWNER_GRANT_CONTENT_TYPE => Self::BotOwnerGrant,
            BOT_CONTROL_CONTENT_TYPE => Self::BotControl,
            BOT_CONTROL_REPLY_CONTENT_TYPE => Self::BotControlReply,
            AUDIO_OFFER_CONTENT_TYPE => Self::AudioOffer,
            AUDIO_ACCEPT_CONTENT_TYPE => Self::AudioAccept,
            AUDIO_REJECT_CONTENT_TYPE => Self::AudioReject,
            AUDIO_STOP_CONTENT_TYPE => Self::AudioStop,
            OPAQUE_CONTENT_TYPE => Self::Opaque,
            _ => return None,
        })
    }

    /// Whether this is something its sender wrote on the DM side -- a DM (text, files or a
    /// GIF), an edit, a reaction, a pin, a delete for everyone, a poll, a vote, a poll's end or
    /// a mini app update -- which the DM archive applies, the live DM pace counts and a block
    /// keeps from ever taking effect (PM-16, review H1). Every variant is named, so a new kind
    /// cannot slip past either (external findings 5, A3: a GIF did). A call, a stream or a
    /// profile card written during a block has expired or been replaced since.
    pub(crate) const fn is_peer_authored_dm_item(self) -> bool {
        match self {
            Self::DirectMessage
            | Self::DirectMessageAttachments
            | Self::DirectMessageGif
            | Self::DirectMessageEdit
            | Self::DirectMessageDelete
            | Self::DirectMessageReaction
            | Self::DirectMessagePin
            | Self::DirectMessageAppUpdate
            | Self::DirectMessagePoll
            | Self::DirectMessagePollVote
            | Self::DirectMessagePollEnd => true,
            Self::ProfileCard
            | Self::ProfileCardRequest
            | Self::RestoreRendezvousGrant
            | Self::RelationshipFreezeEvidence
            | Self::DmHistoryShareRequest
            | Self::DmHistoryShareGrant
            | Self::BotPair
            | Self::BotOwnerGrant
            | Self::BotControl
            | Self::BotControlReply
            | Self::AudioOffer
            | Self::AudioAccept
            | Self::AudioReject
            | Self::AudioStop
            | Self::Opaque
            | Self::Unknown => false,
        }
    }

    /// Whether this content changes a row of the conversation's timeline: a message (text,
    /// files or a GIF), an edit, a delete or a reaction.
    pub(crate) const fn shows_row(self) -> bool {
        matches!(
            self,
            Self::DirectMessage
                | Self::DirectMessageAttachments
                | Self::DirectMessageGif
                | Self::DirectMessageEdit
                | Self::DirectMessageDelete
                | Self::DirectMessageReaction
        )
    }

    /// What a mailbox wake for this content is for ([`mailbox_wake_class`]).
    const fn wake_class(self) -> PushWakeClass {
        match self {
            Self::DirectMessage
            | Self::DirectMessageAttachments
            | Self::DirectMessageGif
            | Self::DmHistoryShareRequest => PushWakeClass::MESSAGE,
            Self::AudioOffer => PushWakeClass::CALL,
            Self::DirectMessageEdit
            | Self::DirectMessageDelete
            | Self::DirectMessageReaction
            | Self::DirectMessagePin
            | Self::DirectMessageAppUpdate
            | Self::DirectMessagePoll
            | Self::DirectMessagePollVote
            | Self::DirectMessagePollEnd
            | Self::ProfileCard
            | Self::ProfileCardRequest
            | Self::RestoreRendezvousGrant
            | Self::RelationshipFreezeEvidence
            | Self::DmHistoryShareGrant
            | Self::BotPair
            | Self::BotOwnerGrant
            | Self::BotControl
            | Self::BotControlReply
            | Self::AudioAccept
            | Self::AudioReject
            | Self::AudioStop
            | Self::Opaque
            | Self::Unknown => PushWakeClass::NONE,
        }
    }

    /// The payload class a known type travels in; an unknown one may come
    /// in any, so validation never asks it.
    const fn payload_class(self) -> PayloadClass {
        match self {
            Self::DirectMessage
            | Self::DirectMessageAttachments
            | Self::DirectMessageGif
            | Self::DirectMessageEdit
            | Self::DirectMessageDelete
            | Self::DirectMessageReaction
            | Self::DirectMessagePin
            | Self::DirectMessageAppUpdate
            | Self::DirectMessagePoll
            | Self::DirectMessagePollVote
            | Self::DirectMessagePollEnd
            | Self::ProfileCard
            | Self::ProfileCardRequest
            | Self::RestoreRendezvousGrant
            | Self::RelationshipFreezeEvidence
            | Self::DmHistoryShareRequest
            | Self::DmHistoryShareGrant
            | Self::BotPair
            | Self::BotOwnerGrant
            | Self::BotControl
            | Self::BotControlReply
            | Self::Opaque
            | Self::Unknown => PayloadClass::INLINE,
            Self::AudioOffer | Self::AudioAccept | Self::AudioReject | Self::AudioStop => {
                PayloadClass::SESSION_CONTROL
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum UnsupportedFriendPacketContent {
    #[error("friend packet content type belongs to a retired protocol")]
    Retired,
    #[error("friend packet content is unknown to this build, which never sends it")]
    UnknownToThisBuild,
    #[error("friend packet content type travels only between one account's own devices")]
    OwnAccountOnly,
    #[error("friend packet payload class is unsupported for content type")]
    PayloadClass,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The retired protocols' content types are reserved: refused in every payload class and
    /// schema version, never parked as unknown.
    #[test]
    fn retired_content_types_are_reserved_and_refused_in_every_build() {
        for label in [
            "application/vnd.hub.content-provider-claim.v1",
            "application/vnd.hub.friend-request.v1",
        ] {
            assert!(RETIRED_FRIEND_CONTENT_TYPES.contains(&label));
        }
        for label in RETIRED_FRIEND_CONTENT_TYPES {
            assert_eq!(SupportedFriendPacketContent::from_content_type(label), None);
            assert!(!OWN_ACCOUNT_CONTENT_TYPES.contains(&label));
            for class in [
                PayloadClass::INLINE,
                PayloadClass::CONTENT_REF,
                PayloadClass::SESSION_CONTROL,
            ] {
                for schema_version in [CURRENT_SCHEMA_VERSION, CURRENT_SCHEMA_VERSION + 1] {
                    assert_eq!(
                        SupportedFriendPacketContent::validate(label, schema_version, class),
                        Err(UnsupportedFriendPacketContent::Retired)
                    );
                }
            }
        }
    }

    /// #173 L2: a wake carries only its [`PushWakeClass`], never a sender or content, so a
    /// locked chat's push path has no plaintext to hide.
    #[test]
    fn a_wake_carries_only_its_class() {
        for (content_type, expected) in [
            (DIRECT_MESSAGE_CONTENT_TYPE, PushWakeClass::MESSAGE),
            (AUDIO_OFFER_CONTENT_TYPE, PushWakeClass::CALL),
        ] {
            let class = mailbox_wake_class(PacketKind::GENERIC, content_type);
            assert_eq!(class, expected);
            let encoded = postcard::to_allocvec(&class).unwrap();
            assert_eq!(encoded, [expected.0]);
        }
        assert_eq!(
            mailbox_wake_class(PacketKind::GENERIC, DIRECT_MESSAGE_EDIT_CONTENT_TYPE),
            PushWakeClass::NONE
        );
    }

    #[test]
    fn registry_matrix_covers_every_supported_label_and_payload_class() {
        let cases = [
            (
                SupportedFriendPacketContent::DirectMessage,
                DIRECT_MESSAGE_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::DirectMessageAttachments,
                DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::DirectMessageGif,
                DIRECT_MESSAGE_GIF_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::DirectMessageEdit,
                DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::DirectMessageDelete,
                DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::DirectMessagePoll,
                DIRECT_MESSAGE_POLL_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::DirectMessagePollVote,
                DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::DirectMessagePollEnd,
                DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::ProfileCard,
                PROFILE_CARD_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::ProfileCardRequest,
                PROFILE_CARD_REQUEST_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::RestoreRendezvousGrant,
                RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::RelationshipFreezeEvidence,
                RELATIONSHIP_FREEZE_EVIDENCE_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::AudioOffer,
                AUDIO_OFFER_CONTENT_TYPE,
                PayloadClass::SESSION_CONTROL,
            ),
            (
                SupportedFriendPacketContent::AudioAccept,
                AUDIO_ACCEPT_CONTENT_TYPE,
                PayloadClass::SESSION_CONTROL,
            ),
            (
                SupportedFriendPacketContent::AudioReject,
                AUDIO_REJECT_CONTENT_TYPE,
                PayloadClass::SESSION_CONTROL,
            ),
            (
                SupportedFriendPacketContent::AudioStop,
                AUDIO_STOP_CONTENT_TYPE,
                PayloadClass::SESSION_CONTROL,
            ),
            (
                SupportedFriendPacketContent::Opaque,
                OPAQUE_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
        ];

        for (expected, label, payload_class) in cases {
            assert_eq!(
                SupportedFriendPacketContent::validate(
                    label,
                    CURRENT_SCHEMA_VERSION,
                    payload_class
                ),
                Ok(expected)
            );
            let wrong_class = if payload_class == PayloadClass::INLINE {
                PayloadClass::CONTENT_REF
            } else if payload_class == PayloadClass::CONTENT_REF
                || payload_class == PayloadClass::SESSION_CONTROL
            {
                PayloadClass::INLINE
            } else {
                continue;
            };
            assert_eq!(
                SupportedFriendPacketContent::validate(label, CURRENT_SCHEMA_VERSION, wrong_class),
                Err(UnsupportedFriendPacketContent::PayloadClass)
            );
        }
    }

    /// Every parked DM decoder and the format level it first shipped at. A new decoder needs an
    /// entry at a level above every earlier one, and [`hub_core::FORMAT_LEVEL`] must rise to it.
    const PARKED_CONTENT_DECODERS: &[(&str, u32)] = &[
        (DIRECT_MESSAGE_CONTENT_TYPE, 1),
        (DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, 1),
        (DIRECT_MESSAGE_GIF_CONTENT_TYPE, 1),
        (DIRECT_MESSAGE_EDIT_CONTENT_TYPE, 1),
        (DIRECT_MESSAGE_DELETE_CONTENT_TYPE, 1),
        (DIRECT_MESSAGE_REACTION_CONTENT_TYPE, 1),
        (DIRECT_MESSAGE_PIN_CONTENT_TYPE, 1),
        (DIRECT_MESSAGE_POLL_CONTENT_TYPE, 1),
        (DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE, 1),
        (DIRECT_MESSAGE_POLL_END_CONTENT_TYPE, 1),
    ];

    /// Every variant, so a new one cannot slip past the registry check.
    fn every_content() -> [SupportedFriendPacketContent; 27] {
        use SupportedFriendPacketContent as Content;
        let all = [
            Content::DirectMessage,
            Content::DirectMessageAttachments,
            Content::DirectMessageGif,
            Content::DirectMessageEdit,
            Content::DirectMessageDelete,
            Content::DirectMessageReaction,
            Content::DirectMessagePin,
            Content::DirectMessageAppUpdate,
            Content::DirectMessagePoll,
            Content::DirectMessagePollVote,
            Content::DirectMessagePollEnd,
            Content::ProfileCard,
            Content::ProfileCardRequest,
            Content::RestoreRendezvousGrant,
            Content::RelationshipFreezeEvidence,
            Content::DmHistoryShareRequest,
            Content::DmHistoryShareGrant,
            Content::AudioOffer,
            Content::AudioAccept,
            Content::AudioReject,
            Content::AudioStop,
            Content::BotPair,
            Content::BotOwnerGrant,
            Content::BotControl,
            Content::BotControlReply,
            Content::Opaque,
            Content::Unknown,
        ];
        for content in all {
            match content {
                Content::DirectMessage
                | Content::DirectMessageAttachments
                | Content::DirectMessageGif
                | Content::DirectMessageEdit
                | Content::DirectMessageDelete
                | Content::DirectMessageReaction
                | Content::DirectMessagePin
                | Content::DirectMessageAppUpdate
                | Content::DirectMessagePoll
                | Content::DirectMessagePollVote
                | Content::DirectMessagePollEnd
                | Content::ProfileCard
                | Content::ProfileCardRequest
                | Content::RestoreRendezvousGrant
                | Content::RelationshipFreezeEvidence
                | Content::DmHistoryShareRequest
                | Content::DmHistoryShareGrant
                | Content::AudioOffer
                | Content::AudioAccept
                | Content::AudioReject
                | Content::AudioStop
                | Content::BotPair
                | Content::BotOwnerGrant
                | Content::BotControl
                | Content::BotControlReply
                | Content::Opaque
                | Content::Unknown => {}
            }
        }
        all
    }

    /// Whether parked replay applies this content to the archive. This is deliberately narrow:
    /// the other known types are removed without effect, never decoded as a parked message.
    fn applied_by_parked_replay(content: SupportedFriendPacketContent) -> bool {
        matches!(
            content,
            SupportedFriendPacketContent::DirectMessage
                | SupportedFriendPacketContent::DirectMessageAttachments
                | SupportedFriendPacketContent::DirectMessageGif
                | SupportedFriendPacketContent::DirectMessageEdit
                | SupportedFriendPacketContent::DirectMessageDelete
                | SupportedFriendPacketContent::DirectMessageReaction
                | SupportedFriendPacketContent::DirectMessagePin
                | SupportedFriendPacketContent::DirectMessagePoll
                | SupportedFriendPacketContent::DirectMessagePollVote
                | SupportedFriendPacketContent::DirectMessagePollEnd
        )
    }

    /// FC-08 / test 12: adding a parked-content decoder without raising `FORMAT_LEVEL` fails.
    #[test]
    fn every_parked_decoder_is_part_of_the_current_format_level() {
        let applied: Vec<_> = every_content()
            .into_iter()
            .filter(|content| applied_by_parked_replay(*content))
            .collect();
        for content in &applied {
            assert!(
                PARKED_CONTENT_DECODERS.iter().any(|(label, _)| {
                    SupportedFriendPacketContent::from_content_type(label) == Some(*content)
                }),
                "a new parked-content decoder needs a PARKED_CONTENT_DECODERS entry"
            );
        }
        for (label, _) in PARKED_CONTENT_DECODERS {
            let content = SupportedFriendPacketContent::from_content_type(label)
                .expect("a parked decoder is a known type");
            assert!(applied.contains(&content));
        }
        let level = PARKED_CONTENT_DECODERS
            .iter()
            .map(|(_, level)| *level)
            .max()
            .unwrap_or(0);
        assert_eq!(
            level,
            hub_core::FORMAT_LEVEL,
            "raise FORMAT_LEVEL when a parked-content decoder is added"
        );
    }

    /// #142: the pin type is hyphenated, not under the direct-message type
    /// prefix, so a reader without it parks it and shows no placeholder row.
    #[test]
    fn the_pin_content_type_shows_no_placeholder_on_a_reader_without_it() {
        let pin = hub_core::direct_message::DIRECT_MESSAGE_PIN_CONTENT_TYPE;
        assert!(!shows_placeholder(pin));
        assert!(!pin.starts_with(VISIBLE_UNKNOWN_PREFIX));
    }

    /// A DM GIF carries the dotted direct-message type, so a reader without
    /// it parks the DM with the visible "needs a newer version" row, and a
    /// reader with it wakes the recipient as new mail.
    #[test]
    fn the_gif_content_type_is_visible_unknown_to_an_older_reader_and_wakes_as_mail() {
        let gif = hub_core::direct_message::DIRECT_MESSAGE_GIF_CONTENT_TYPE;
        assert!(shows_placeholder(gif));
        assert_eq!(
            mailbox_wake_class(PacketKind::GENERIC, gif),
            PushWakeClass::MESSAGE
        );
        assert_eq!(
            SupportedFriendPacketContent::from_content_type(gif),
            Some(SupportedFriendPacketContent::DirectMessageGif)
        );
    }

    /// #142: a pin is a silent state change, like an edit or a reaction.
    #[test]
    fn a_pin_wakes_nobody() {
        assert_eq!(
            mailbox_wake_class(
                PacketKind::GENERIC,
                hub_core::direct_message::DIRECT_MESSAGE_PIN_CONTENT_TYPE
            ),
            PushWakeClass::NONE
        );
    }

    /// R5: a new DM and a friend request wake as mail, a call offer rings, and every other packet
    /// (edits, reactions, call controls, friend decisions, profile cards) wakes nobody.
    #[test]
    fn mailbox_wake_class_rings_calls_alerts_new_mail_and_silences_the_rest() {
        for content_type in [
            DIRECT_MESSAGE_CONTENT_TYPE,
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
        ] {
            assert_eq!(
                mailbox_wake_class(PacketKind::GENERIC, content_type),
                PushWakeClass::MESSAGE,
                "{content_type}"
            );
        }
        assert_eq!(
            mailbox_wake_class(PacketKind::GENERIC, AUDIO_OFFER_CONTENT_TYPE),
            PushWakeClass::CALL
        );
        for content_type in [
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
            DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
            DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
            PROFILE_CARD_CONTENT_TYPE,
            PROFILE_CARD_REQUEST_CONTENT_TYPE,
            RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE,
            AUDIO_ACCEPT_CONTENT_TYPE,
            AUDIO_REJECT_CONTENT_TYPE,
            AUDIO_STOP_CONTENT_TYPE,
            OPAQUE_CONTENT_TYPE,
            hub_core::dm_history::DM_SIBLING_COPY_CONTENT_TYPE,
            "application/vnd.hub.unknown.v1",
        ] {
            assert_eq!(
                mailbox_wake_class(PacketKind::GENERIC, content_type),
                PushWakeClass::NONE,
                "{content_type}"
            );
        }
        assert_eq!(
            mailbox_wake_class(
                PacketKind::FRIEND_DECISION,
                hub_core::friend::FRIEND_DECISION_CONTENT_TYPE
            ),
            PushWakeClass::NONE
        );
    }

    /// P-FORWARD-COMPAT: an unknown type, or an unknown schema version of a
    /// known one, is parked in any payload class.
    #[test]
    fn registry_parks_unknown_labels_and_schema_versions() {
        for class in [
            PayloadClass::INLINE,
            PayloadClass::CONTENT_REF,
            PayloadClass::SESSION_CONTROL,
        ] {
            assert_eq!(
                SupportedFriendPacketContent::validate(
                    "application/vnd.hub.direct-message.poll.v1",
                    CURRENT_SCHEMA_VERSION,
                    class,
                ),
                Ok(SupportedFriendPacketContent::Unknown)
            );
        }
        assert_eq!(
            SupportedFriendPacketContent::validate(
                DIRECT_MESSAGE_CONTENT_TYPE,
                CURRENT_SCHEMA_VERSION + 1,
                PayloadClass::INLINE,
            ),
            Ok(SupportedFriendPacketContent::Unknown)
        );
        assert!(shows_placeholder(
            "application/vnd.hub.direct-message.poll.v1"
        ));
        assert!(!shows_placeholder(
            "application/vnd.hub.direct-message-reply.v1"
        ));
        assert!(!shows_placeholder("application/vnd.hub.sticker.v1"));
        assert_eq!(
            SupportedFriendPacketContent::validate_outgoing(
                "application/vnd.hub.direct-message.poll.v1",
                CURRENT_SCHEMA_VERSION,
                PayloadClass::INLINE,
            ),
            Err(UnsupportedFriendPacketContent::UnknownToThisBuild),
            "this build never sends what it does not know"
        );
    }
}
