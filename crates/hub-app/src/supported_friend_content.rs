//! Closed application registry for generic friend-packet content.

use hub_core::{
    audio::{
        AUDIO_ACCEPT_CONTENT_TYPE, AUDIO_OFFER_CONTENT_TYPE, AUDIO_REJECT_CONTENT_TYPE,
        AUDIO_STOP_CONTENT_TYPE,
    },
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
        DIRECT_MESSAGE_EDIT_CONTENT_TYPE, DIRECT_MESSAGE_REPLY_CONTENT_TYPE,
    },
    profile_card::PROFILE_CARD_CONTENT_TYPE,
    stream::{
        STREAM_ACCEPT_CONTENT_TYPE, STREAM_OFFER_CONTENT_TYPE, STREAM_REJECT_CONTENT_TYPE,
        STREAM_STOP_CONTENT_TYPE,
    },
    wire::PayloadClass,
};
use hub_store::MESSAGE_ARCHIVE_CONTENT_TYPE;

const OPAQUE_CONTENT_TYPE: &str = "application/octet-stream";
const CURRENT_SCHEMA_VERSION: u16 = 1;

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
    ProfileCard,
    StreamOffer,
    StreamAccept,
    StreamReject,
    StreamStop,
    AudioOffer,
    AudioAccept,
    AudioReject,
    AudioStop,
    Opaque,
}

impl SupportedFriendPacketContent {
    pub(crate) fn validate(
        content_type: &str,
        schema_version: u16,
        payload_class: PayloadClass,
    ) -> Result<Self, UnsupportedFriendPacketContent> {
        let content = Self::from_content_type(content_type)?;
        if schema_version != CURRENT_SCHEMA_VERSION {
            return Err(UnsupportedFriendPacketContent::SchemaVersion);
        }
        if payload_class != content.payload_class() {
            return Err(UnsupportedFriendPacketContent::PayloadClass);
        }
        Ok(content)
    }

    fn from_content_type(content_type: &str) -> Result<Self, UnsupportedFriendPacketContent> {
        match content_type {
            MESSAGE_ARCHIVE_CONTENT_TYPE => Ok(Self::TextPlain),
            DIRECT_MESSAGE_REPLY_CONTENT_TYPE => Ok(Self::DirectMessageReply),
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => Ok(Self::DirectMessageAttachments),
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE => Ok(Self::DirectMessageEdit),
            DIRECT_MESSAGE_DELETE_CONTENT_TYPE => Ok(Self::DirectMessageDelete),
            PROFILE_CARD_CONTENT_TYPE => Ok(Self::ProfileCard),
            STREAM_OFFER_CONTENT_TYPE => Ok(Self::StreamOffer),
            STREAM_ACCEPT_CONTENT_TYPE => Ok(Self::StreamAccept),
            STREAM_REJECT_CONTENT_TYPE => Ok(Self::StreamReject),
            STREAM_STOP_CONTENT_TYPE => Ok(Self::StreamStop),
            AUDIO_OFFER_CONTENT_TYPE => Ok(Self::AudioOffer),
            AUDIO_ACCEPT_CONTENT_TYPE => Ok(Self::AudioAccept),
            AUDIO_REJECT_CONTENT_TYPE => Ok(Self::AudioReject),
            AUDIO_STOP_CONTENT_TYPE => Ok(Self::AudioStop),
            OPAQUE_CONTENT_TYPE => Ok(Self::Opaque),
            _ => Err(UnsupportedFriendPacketContent::ContentType),
        }
    }

    const fn payload_class(self) -> PayloadClass {
        match self {
            Self::TextPlain
            | Self::DirectMessageReply
            | Self::DirectMessageAttachments
            | Self::DirectMessageEdit
            | Self::DirectMessageDelete
            | Self::ProfileCard
            | Self::Opaque => PayloadClass::INLINE,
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
    #[error("friend packet content type is unsupported")]
    ContentType,
    #[error("friend packet schema version is unsupported")]
    SchemaVersion,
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
                    Err(UnsupportedFriendPacketContent::ContentType)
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

    #[test]
    fn registry_rejects_unknown_labels_and_schema_versions() {
        assert_eq!(
            SupportedFriendPacketContent::validate(
                "application/vnd.hub.unknown.v1",
                CURRENT_SCHEMA_VERSION,
                PayloadClass::INLINE,
            ),
            Err(UnsupportedFriendPacketContent::ContentType)
        );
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
                Err(UnsupportedFriendPacketContent::ContentType)
            );
        }
        assert_eq!(
            SupportedFriendPacketContent::validate(
                MESSAGE_ARCHIVE_CONTENT_TYPE,
                CURRENT_SCHEMA_VERSION + 1,
                PayloadClass::INLINE,
            ),
            Err(UnsupportedFriendPacketContent::SchemaVersion)
        );
    }
}
