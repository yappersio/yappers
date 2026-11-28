//! Bot interactions (docs/design/bot-accounts.md, "Interactions" and "Yapp host calls").
//!
//! A member's press of a bot message's button, a choice from its select menu, or a Yapp's call
//! to the bot that deployed it travels as one [`BotInteraction`] (scoped session frame 76) over
//! the authenticated member session with the bot's device, and nowhere else: never gossiped,
//! never stored. The clicker's device signs it under
//! [`crate::domains::SignatureDomain::BotInteraction`], bound to the Space, the channel, the bot
//! and a random 128-bit call id with the signing time; the bot verifies the signature against
//! the clicker's current account authority, its membership and its read access when the frame
//! arrives.
//!
//! The bot answers with one [`BotInteractionReply`] (frame 77) on the same session: an
//! acknowledgement (it answers through the normal message path, an edit or a reply), an
//! ephemeral message only the clicker sees, a Yapp call's result, or one error of the closed
//! set [`BotReplyError`]. The session is end-to-end encrypted to the clicker's device, so the
//! reply is sealed to it; neither side stores it.

use serde::{Deserialize, Serialize};

use crate::{
    bot_messages::{BOT_CUSTOM_ID_BYTES, BOT_SELECT_OPTIONS, BOT_SELECT_TEXT_BYTES, BotEmbeds},
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::OpaqueExtensions,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    webxdc::WebxdcInstanceId,
    wire::{Ed25519Signature, WireVersion},
};

/// A call id's bytes: random, 128 bits.
pub const BOT_CALL_ID_BYTES: usize = 16;
/// How far an interaction's signed time may lie from the receiver's clock, either way.
pub const BOT_INTERACTION_SKEW_MS: u64 = 60_000;
/// The longest Yapp method name, of `[a-z0-9_.-]`.
pub const YAPP_METHOD_BYTES: usize = 32;
/// The most bytes of a Yapp call's params ([`crate::bot_host_value::HostValue`]).
pub const YAPP_PARAMS_BYTES: usize = 8 * 1_024;
/// The most bytes of a Yapp call's result.
pub const YAPP_RESULT_BYTES: usize = 64 * 1_024;
/// The longest text of an ephemeral reply.
pub const BOT_EPHEMERAL_TEXT_BYTES: usize = 4_000;
/// The extension region cap of an interaction, a reply and an ephemeral message.
pub const BOT_INTERACTION_EXTENSION_BYTES: usize = 128;

/// One interaction's call id.
pub type BotCallId = [u8; BOT_CALL_ID_BYTES];

/// A Yapp method's name.
pub type YappMethod = BoundedString<YAPP_METHOD_BYTES>;

/// Whether `method` is a well-formed Yapp method name: 1 to 32 bytes of `[a-z0-9_.-]`.
#[must_use]
pub fn valid_yapp_method(method: &str) -> bool {
    !method.is_empty()
        && method.len() <= YAPP_METHOD_BYTES
        && method.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'.' | b'-')
        })
}

/// What an interaction asks of the bot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BotInteractionTarget {
    /// A press of a button (`values` empty) or a choice from a select menu of the bot's message
    /// `message` (its create).
    Component {
        message: RoomOperationId,
        custom_id: BoundedString<BOT_CUSTOM_ID_BYTES>,
        values: BoundedVec<BoundedString<BOT_SELECT_TEXT_BYTES>, BOT_SELECT_OPTIONS>,
    },
    /// A Yapp's call to its deployer: the message that starts the instance (its create), the
    /// instance, a method and its canonical params.
    YappCall {
        message: RoomOperationId,
        instance: WebxdcInstanceId,
        method: YappMethod,
        params: BoundedBytes<YAPP_PARAMS_BYTES>,
    },
}

/// What the clicker's device signs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotInteractionUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    /// The bot the interaction is for: the message's author or the instance's deployer.
    pub bot_account_id: AccountId,
    pub sender_account_id: AccountId,
    pub sender_device_id: DeviceId,
    pub sender_device_generation: u32,
    pub call_id: BotCallId,
    /// The signing time, milliseconds since the Unix epoch.
    pub sent_at_ms: u64,
    pub target: BotInteractionTarget,
    pub ext: OpaqueExtensions,
}

/// The bound of one encoded [`BotInteractionUnsigned`]: the version (3), four ids (4 x 32), the
/// generation (5), the call id (16), the time (10), the target (its tag, the 32-byte message,
/// and its widest content: a 16-byte instance, a 32-byte method and 8 KiB of params, or a
/// custom id and 25 values) and the region.
pub const BOT_INTERACTION_UNSIGNED_BYTES: usize = 3
    + 4 * 32
    + 5
    + BOT_CALL_ID_BYTES
    + 10
    + 1
    + 32
    + {
        let call = 16 + 1 + YAPP_METHOD_BYTES + 2 + YAPP_PARAMS_BYTES;
        let component =
            1 + BOT_CUSTOM_ID_BYTES + 1 + BOT_SELECT_OPTIONS * (1 + BOT_SELECT_TEXT_BYTES);
        if call > component { call } else { component }
    }
    + BOT_INTERACTION_EXTENSION_BYTES;

/// The bound of one encoded [`BotInteraction`]: the version, the body and the signature.
pub const BOT_INTERACTION_BYTES: usize = 3 + BOT_INTERACTION_UNSIGNED_BYTES + 64;

impl BotInteractionUnsigned {
    pub fn validate_shape(&self) -> Result<(), BotInteractionShapeError> {
        if all_zero(self.room_id.as_bytes())
            || all_zero(self.channel_id.as_bytes())
            || all_zero(self.bot_account_id.as_bytes())
            || all_zero(self.sender_account_id.as_bytes())
            || all_zero(self.sender_device_id.as_bytes())
            || self.sender_device_generation == 0
            || all_zero(&self.call_id)
            || self.sent_at_ms == 0
        {
            return Err(BotInteractionShapeError::ZeroIdentifier);
        }
        if self.bot_account_id == self.sender_account_id {
            return Err(BotInteractionShapeError::SelfInteraction);
        }
        match &self.target {
            BotInteractionTarget::Component {
                message,
                custom_id,
                values,
            } => {
                if all_zero(message.as_bytes())
                    || !line(custom_id.as_str())
                    || !values.as_slice().iter().all(|value| line(value.as_str()))
                {
                    return Err(BotInteractionShapeError::InvalidComponent);
                }
                let mut unique = std::collections::BTreeSet::new();
                if !values
                    .as_slice()
                    .iter()
                    .all(|value| unique.insert(value.as_str()))
                {
                    return Err(BotInteractionShapeError::InvalidComponent);
                }
            }
            BotInteractionTarget::YappCall {
                message,
                instance,
                method,
                ..
            } => {
                if all_zero(message.as_bytes())
                    || all_zero(instance)
                    || !valid_yapp_method(method.as_str())
                {
                    return Err(BotInteractionShapeError::InvalidYappCall);
                }
            }
        }
        Ok(())
    }
}

/// One signed interaction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotInteraction {
    pub version: WireVersion,
    pub unsigned: BotInteractionUnsigned,
    pub device_signature: Ed25519Signature,
}

impl BotInteraction {
    pub fn validate_shape(&self) -> Result<(), BotInteractionShapeError> {
        self.unsigned.validate_shape()?;
        if self.device_signature.as_bytes() == &[0; 64] {
            return Err(BotInteractionShapeError::Signature);
        }
        Ok(())
    }
}

/// The closed set of errors a bot or its host answers with; a caller shows each as its own
/// copy and never a bot's free text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BotReplyError(u8);

impl BotReplyError {
    pub const UNKNOWN_METHOD: Self = Self(1);
    pub const INVALID_PARAMS: Self = Self(2);
    pub const FORBIDDEN: Self = Self(3);
    pub const RATE_LIMITED: Self = Self(4);
    pub const HOST_UNAVAILABLE: Self = Self(5);
    pub const TIMEOUT: Self = Self(6);
    pub const INTERNAL: Self = Self(7);
    /// Every code, in order.
    pub const ALL: [Self; 7] = [
        Self::UNKNOWN_METHOD,
        Self::INVALID_PARAMS,
        Self::FORBIDDEN,
        Self::RATE_LIMITED,
        Self::HOST_UNAVAILABLE,
        Self::TIMEOUT,
        Self::INTERNAL,
    ];

    /// The code's byte.
    #[must_use]
    pub const fn code(self) -> u8 {
        self.0
    }

    /// The code `byte` names, if it is one of the set.
    #[must_use]
    pub const fn from_code(byte: u8) -> Option<Self> {
        if byte >= 1 && byte <= 7 {
            Some(Self(byte))
        } else {
            None
        }
    }

    /// The code's stable name, as a bot script and a Yapp read it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self.0 {
            1 => "unknown_method",
            2 => "invalid_params",
            3 => "forbidden",
            4 => "rate_limited",
            5 => "host_unavailable",
            6 => "timeout",
            _ => "internal",
        }
    }
}

crate::codec::extensions! {
    /// An ephemeral reply's extension region (P-FORWARD-COMPAT).
    pub struct BotEphemeralExt {}
}

/// A message only the clicker sees: text, embeds or both. Its embeds have no thumbnail, since
/// it carries no attachments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotEphemeral {
    pub text: Option<BoundedString<BOT_EPHEMERAL_TEXT_BYTES>>,
    pub embeds: BotEmbeds,
    pub ext: BotEphemeralExt,
}

/// What a bot answers one interaction with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BotReplyBody {
    /// The bot took the interaction and answers, if at all, through the normal message path.
    Ack,
    /// A message only the clicker sees.
    Ephemeral(BotEphemeral),
    /// A Yapp call's result: canonical [`crate::bot_host_value::HostValue`] bytes.
    YappResult(BoundedBytes<YAPP_RESULT_BYTES>),
    Error(BotReplyError),
}

/// One reply, on the session the interaction came in on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotInteractionReply {
    pub version: WireVersion,
    pub call_id: BotCallId,
    pub body: BotReplyBody,
    pub ext: OpaqueExtensions,
}

/// The bound of one encoded [`BotInteractionReply`]: the version, the call id, the body's tag,
/// its widest content (a 64 KiB result) and the region.
pub const BOT_INTERACTION_REPLY_BYTES: usize = 3
    + BOT_CALL_ID_BYTES
    + 1
    + {
        let result = 3 + YAPP_RESULT_BYTES;
        let ephemeral = 3
            + BOT_EPHEMERAL_TEXT_BYTES
            + crate::bot_messages::BOT_EMBEDS_BYTES
            + BOT_INTERACTION_EXTENSION_BYTES;
        if result > ephemeral {
            result
        } else {
            ephemeral
        }
    }
    + BOT_INTERACTION_EXTENSION_BYTES;

const _: () = assert!(
    BOT_INTERACTION_REPLY_BYTES + 64 <= crate::limits::ROOM_SCOPED_SESSION_FRAME_KIND_BYTES
        && BOT_INTERACTION_BYTES + 64 <= crate::limits::ROOM_SCOPED_SESSION_FRAME_KIND_BYTES,
    "an interaction and its reply each fit one scoped frame"
);

impl BotInteractionReply {
    pub fn validate_shape(&self) -> Result<(), BotInteractionShapeError> {
        if all_zero(&self.call_id) {
            return Err(BotInteractionShapeError::ZeroIdentifier);
        }
        match &self.body {
            BotReplyBody::Ack | BotReplyBody::YappResult(_) => {}
            BotReplyBody::Error(code) => {
                if BotReplyError::from_code(code.code()).is_none() {
                    return Err(BotInteractionShapeError::InvalidReply);
                }
            }
            BotReplyBody::Ephemeral(message) => {
                let text_valid = message.text.as_ref().is_none_or(|text| {
                    !text.as_str().trim().is_empty()
                        && !text.as_str().chars().any(|character| {
                            character.is_control() && character != '\n' && character != '\t'
                        })
                });
                if !text_valid
                    || (message.text.is_none() && message.embeds.is_empty())
                    || crate::bot_messages::validate_embeds(&message.embeds, 0).is_err()
                {
                    return Err(BotInteractionShapeError::InvalidReply);
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BotInteractionShapeError {
    #[error("bot interaction names no room, channel, bot, sender, call or time")]
    ZeroIdentifier,
    #[error("bot interaction is from the bot itself")]
    SelfInteraction,
    #[error("bot interaction names an invalid component")]
    InvalidComponent,
    #[error("bot interaction names an invalid Yapp call")]
    InvalidYappCall,
    #[error("bot interaction carries no signature")]
    Signature,
    #[error("bot interaction reply is invalid")]
    InvalidReply,
}

fn line(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

fn validate_ephemeral_region(
    reply: &BotInteractionReply,
) -> Result<(), crate::codec::CanonicalWireError> {
    if let BotReplyBody::Ephemeral(message) = &reply.body {
        crate::codec::validate_nested_region(
            &message.ext,
            BOT_INTERACTION_EXTENSION_BYTES,
            "bot-ephemeral-v1",
        )?;
        crate::bot_messages::validate_bot_message_regions(Some(&message.embeds), None)?;
    }
    Ok(())
}

crate::codec::canonical_body!(
    BotInteractionUnsigned,
    "bot-interaction-unsigned-v1",
    BOT_INTERACTION_UNSIGNED_BYTES,
    BotInteractionUnsigned::validate_shape;
    ext = BOT_INTERACTION_EXTENSION_BYTES
);
crate::codec::canonical_body!(
    BotInteraction,
    "bot-interaction-v1",
    BOT_INTERACTION_BYTES,
    BotInteraction::validate_shape;
    nested = |value: &BotInteraction| crate::codec::validate_nested_body(&value.unsigned)
);
crate::codec::canonical_body!(
    BotInteractionReply,
    "bot-interaction-reply-v1",
    BOT_INTERACTION_REPLY_BYTES,
    BotInteractionReply::validate_shape;
    ext = BOT_INTERACTION_EXTENSION_BYTES;
    nested = validate_ephemeral_region
);
