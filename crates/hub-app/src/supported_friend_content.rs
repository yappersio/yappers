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
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
        DIRECT_MESSAGE_EDIT_CONTENT_TYPE, DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
        DIRECT_MESSAGE_REPLY_CONTENT_TYPE,
    },
    profile_card::PROFILE_CARD_CONTENT_TYPE,
    restore_locator::RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE,
    stream::{
        STREAM_ACCEPT_CONTENT_TYPE, STREAM_OFFER_CONTENT_TYPE, STREAM_REJECT_CONTENT_TYPE,
        STREAM_STOP_CONTENT_TYPE,
    },
    wire::PayloadClass,
};
use hub_store::MESSAGE_ARCHIVE_CONTENT_TYPE;

const OPAQUE_CONTENT_TYPE: &str = "application/octet-stream";
const CURRENT_SCHEMA_VERSION: u16 = 1;

/// The content types of retired protocols, refused in every build.
const RETIRED_CONTENT_TYPES: [&str; 6] = [
    hub_core::content::CONTENT_OFFER_CONTENT_TYPE,
    hub_core::content_provider::CONTENT_PROVIDER_CLAIM_CONTENT_TYPE,
    hub_core::content::CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE,
    hub_core::room_join::ROOM_INVITE_CONTENT_TYPE,
    hub_core::room_join::ROOM_JOIN_REQUEST_CONTENT_TYPE,
    hub_core::room_join::ROOM_JOIN_GRANTED_CONTENT_TYPE,
];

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SupportedFriendPacketContent {
    TextPlain,
    /// A DM that answers an earlier one (test round 1, T20), archived like
    /// [`Self::TextPlain`].
    DirectMessageReply,
    /// A DM that carries files (test round 1, T29h), archived like
    /// [`Self::TextPlain`] with its whole body.
    DirectMessageAttachments,
    /// An edit of an earlier DM (P-MULTI-DEVICE-DM, D4): accepted and receipted, applied from
    /// slice MD6 on.
    DirectMessageEdit,
    /// A delete for everyone of an earlier DM (P-MULTI-DEVICE-DM, D4): accepted and receipted,
    /// applied from slice MD6 on.
    DirectMessageDelete,
    DirectMessageReaction,
    ProfileCard,
    /// A friend's restore rendezvous grant (P-ACCOUNT-BACKUP restore locators), kept as the
    /// packet is stored.
    RestoreRendezvousGrant,
    StreamOffer,
    StreamAccept,
    StreamReject,
    StreamStop,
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
        if RETIRED_CONTENT_TYPES.contains(&content_type) {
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
            MESSAGE_ARCHIVE_CONTENT_TYPE => Self::TextPlain,
            DIRECT_MESSAGE_REPLY_CONTENT_TYPE => Self::DirectMessageReply,
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => Self::DirectMessageAttachments,
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE => Self::DirectMessageEdit,
            DIRECT_MESSAGE_DELETE_CONTENT_TYPE => Self::DirectMessageDelete,
            DIRECT_MESSAGE_REACTION_CONTENT_TYPE => Self::DirectMessageReaction,
            PROFILE_CARD_CONTENT_TYPE => Self::ProfileCard,
            RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE => Self::RestoreRendezvousGrant,
            STREAM_OFFER_CONTENT_TYPE => Self::StreamOffer,
            STREAM_ACCEPT_CONTENT_TYPE => Self::StreamAccept,
            STREAM_REJECT_CONTENT_TYPE => Self::StreamReject,
            STREAM_STOP_CONTENT_TYPE => Self::StreamStop,
            AUDIO_OFFER_CONTENT_TYPE => Self::AudioOffer,
            AUDIO_ACCEPT_CONTENT_TYPE => Self::AudioAccept,
            AUDIO_REJECT_CONTENT_TYPE => Self::AudioReject,
            AUDIO_STOP_CONTENT_TYPE => Self::AudioStop,
            OPAQUE_CONTENT_TYPE => Self::Opaque,
            _ => return None,
        })
    }

    /// The payload class a known type travels in; an unknown one may come
    /// in any, so validation never asks it.
    const fn payload_class(self) -> PayloadClass {
        match self {
            Self::TextPlain
            | Self::DirectMessageReply
            | Self::DirectMessageAttachments
            | Self::DirectMessageEdit
            | Self::DirectMessageDelete
            | Self::DirectMessageReaction
            | Self::ProfileCard
            | Self::RestoreRendezvousGrant
            | Self::Opaque
            | Self::Unknown => PayloadClass::INLINE,
            Self::StreamOffer
            | Self::StreamAccept
            | Self::StreamReject
            | Self::StreamStop
            | Self::AudioOffer
            | Self::AudioAccept
            | Self::AudioReject
            | Self::AudioStop => PayloadClass::SESSION_CONTROL,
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

    #[test]
    fn retired_dm_offer_provider_claim_and_finalize_labels_are_rejected_in_every_build() {
        for label in [
            hub_core::content::CONTENT_OFFER_CONTENT_TYPE,
            hub_core::content_provider::CONTENT_PROVIDER_CLAIM_CONTENT_TYPE,
            hub_core::content::CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE,
        ] {
            for class in [
                PayloadClass::INLINE,
                PayloadClass::CONTENT_REF,
                PayloadClass::SESSION_CONTROL,
            ] {
                assert_eq!(
                    SupportedFriendPacketContent::validate(label, 1, class),
                    Err(UnsupportedFriendPacketContent::Retired)
                );
            }
        }
    }

    #[test]
    fn registry_matrix_covers_every_supported_label_and_payload_class() {
        let cases = [
            (
                SupportedFriendPacketContent::TextPlain,
                MESSAGE_ARCHIVE_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::DirectMessageReply,
                DIRECT_MESSAGE_REPLY_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::DirectMessageAttachments,
                DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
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
                SupportedFriendPacketContent::ProfileCard,
                PROFILE_CARD_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::RestoreRendezvousGrant,
                RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE,
                PayloadClass::INLINE,
            ),
            (
                SupportedFriendPacketContent::StreamOffer,
                STREAM_OFFER_CONTENT_TYPE,
                PayloadClass::SESSION_CONTROL,
            ),
            (
                SupportedFriendPacketContent::StreamAccept,
                STREAM_ACCEPT_CONTENT_TYPE,
                PayloadClass::SESSION_CONTROL,
            ),
            (
                SupportedFriendPacketContent::StreamReject,
                STREAM_REJECT_CONTENT_TYPE,
                PayloadClass::SESSION_CONTROL,
            ),
            (
                SupportedFriendPacketContent::StreamStop,
                STREAM_STOP_CONTENT_TYPE,
                PayloadClass::SESSION_CONTROL,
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

    /// P-FORWARD-COMPAT: an unknown type, or an unknown schema version of a
    /// known one, is parked in any payload class; the retired types stay
    /// refused.
    #[test]
    fn registry_parks_unknown_labels_and_schema_versions_and_refuses_retired_ones() {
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
        for retired in [
            hub_core::room_join::ROOM_INVITE_CONTENT_TYPE,
            hub_core::room_join::ROOM_JOIN_REQUEST_CONTENT_TYPE,
            hub_core::room_join::ROOM_JOIN_GRANTED_CONTENT_TYPE,
        ] {
            assert_eq!(
                SupportedFriendPacketContent::validate(
                    retired,
                    CURRENT_SCHEMA_VERSION,
                    PayloadClass::INLINE,
                ),
                Err(UnsupportedFriendPacketContent::Retired)
            );
        }
        assert_eq!(
            SupportedFriendPacketContent::validate(
                MESSAGE_ARCHIVE_CONTENT_TYPE,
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
