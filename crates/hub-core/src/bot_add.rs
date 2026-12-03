//! "Add this bot" by code: the code's ticket and the request an admin sends the
//! bot over `/hub/bot-add/1`.
//!
//! A bot shows a permanent lookup code and a 24 hour short code. Both stand
//! for a [`BotAddTicket`] under the short-code mechanism's own record format
//! and abuse limits, but under a distinct subject and ticket kind: a bot add
//! code never opens as a friend code, and a friend code never opens as a bot
//! add code.
//!
//! The ticket carries the bot's own friend-discovery invite (so the app can
//! reach the bot's endpoint) and the add policy the bot had when it made the
//! code. The app shows the bot's card first, then, only after the person
//! confirms, sends [`BotAddRequest`] with a fresh targeted invite for the
//! Space or group. The bot verifies the request against its own synced copy
//! after joining: the request's device key must be one of the requester's
//! current devices in that room, and the requester must hold the room's
//! invite right. Refusals are the closed [`BotAddOutcome`] set.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, WireBody, private,
    },
    friend_invite::FRIEND_INVITE_VISIBLE_CHARS,
    ids::{AccountId, DeviceId, RoomId},
    limits::{FRAME_EXTENSION_BYTES, PROFILE_SMALL_AVATAR_BYTES},
    message::MessageType,
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

/// The bot's friend invite inside its add ticket.
pub const BOT_ADD_INVITE_BYTES: usize = FRIEND_INVITE_VISIBLE_CHARS;
/// The targeted room invite link inside an add request: the longest
/// `yapinvite1:` link text (hub-app's `SCOPED_INVITE_LINK_VISIBLE_CHARS`, which
/// a hub-app test holds equal to this).
pub const BOT_ADD_ROOM_INVITE_BYTES: usize = 8_970;
/// The add code text a request carries (a permanent or short code).
pub const BOT_ADD_CODE_BYTES: usize = 128;
/// One request's human-readable refusal detail.
pub const BOT_ADD_DETAIL_BYTES: usize = 256;
/// The commands a bot card lists: the profile's own list is bounded by this.
pub const BOT_ADD_CARD_COMMANDS: usize = 50;
/// One command's name and description on the card (the profile's text bound).
pub const BOT_ADD_COMMAND_BYTES: usize = crate::bot_commands::BOT_COMMAND_DESCRIPTION_BYTES;

/// Whether any admin may add the bot, or only its paired owners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum BotAddPolicy {
    /// Only a paired owner may add the bot.
    #[default]
    Owners = 0,
    /// Any Space or group admin holding the invite right may add it.
    Public = 1,
}

impl BotAddPolicy {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Owners),
            1 => Some(Self::Public),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owners => "owners",
            Self::Public => "public",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "owners" => Some(Self::Owners),
            "public" => Some(Self::Public),
            _ => None,
        }
    }
}

/// The mode the bot joins in. The add flow defaults to standard; mirror is
/// accepted only from an owner the bot proved by device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum BotAddMode {
    Standard = 0,
    Mirror = 1,
}

impl BotAddMode {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Standard),
            1 => Some(Self::Mirror),
            _ => None,
        }
    }
}

/// What the bot answers. A closed set: the app shows the matching sentence,
/// never the bot's prose alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum BotAddOutcome {
    Joined = 0,
    AlreadyMember = 1,
    /// The requester is not a current member holding the room's invite right.
    NotAllowed = 2,
    /// The bot is owners-only and the requester is no owner.
    OwnersOnly = 3,
    /// The requester's device is not one of its current devices in the room, or
    /// the request's signature did not match it.
    Unverified = 4,
    RateLimited = 5,
    Expired = 6,
    Invalid = 7,
    /// The bot could not join with the invite (a full room, an expired or
    /// spent invite, a pending approval).
    JoinFailed = 8,
    MirrorNotAllowed = 9,
    /// The add code is no longer one this bot issued, or it belongs to another
    /// bot.
    UnknownCode = 10,
    /// The account answers no add requests now (not a running bot, or busy).
    Unavailable = 11,
}

impl BotAddOutcome {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Joined),
            1 => Some(Self::AlreadyMember),
            2 => Some(Self::NotAllowed),
            3 => Some(Self::OwnersOnly),
            4 => Some(Self::Unverified),
            5 => Some(Self::RateLimited),
            6 => Some(Self::Expired),
            7 => Some(Self::Invalid),
            8 => Some(Self::JoinFailed),
            9 => Some(Self::MirrorNotAllowed),
            10 => Some(Self::UnknownCode),
            11 => Some(Self::Unavailable),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Joined => "joined",
            Self::AlreadyMember => "already_member",
            Self::NotAllowed => "not_allowed",
            Self::OwnersOnly => "owners_only",
            Self::Unverified => "unverified",
            Self::RateLimited => "rate_limited",
            Self::Expired => "expired",
            Self::Invalid => "invalid",
            Self::JoinFailed => "join_failed",
            Self::MirrorNotAllowed => "mirror_not_allowed",
            Self::UnknownCode => "unknown_code",
            Self::Unavailable => "unavailable",
        }
    }

    /// The outcome named `text` (its [`Self::as_str`]).
    pub fn parse(text: &str) -> Option<Self> {
        (0..=u8::MAX)
            .map_while(Self::from_u8)
            .find(|outcome| outcome.as_str() == text)
    }

    #[must_use]
    pub const fn is_success(self) -> bool {
        matches!(self, Self::Joined | Self::AlreadyMember)
    }
}

/// The binary body of a bot add code's ticket: what one code stands for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAddTicket {
    pub version: WireVersion,
    pub bot: AccountId,
    pub policy: BotAddPolicy,
    /// The bot's friend invite: where its endpoint and account meet.
    pub invite: BoundedString<BOT_ADD_INVITE_BYTES>,
    pub ext: OpaqueExtensions,
}

/// The ticket's worst case: version, account, policy, the invite and the
/// extension region.
pub const BOT_ADD_TICKET_BYTES: usize =
    1 + 32 + 1 + 3 + BOT_ADD_INVITE_BYTES + FRAME_EXTENSION_BYTES;

impl private::Sealed for BotAddTicket {}
impl CanonicalBody for BotAddTicket {
    const BODY_NAME: &'static str = "bot-add-ticket-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = BOT_ADD_TICKET_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.bot.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new("bot add ticket names no bot"));
        }
        if self.invite.as_str().is_empty() {
            return Err(CanonicalShapeError::new("bot add ticket has no invite"));
        }
        Ok(())
    }
}

/// A read-only card request, sent before anything is added. It names the add
/// code it was resolved from: the bot answers only for a live code of its
/// own, so knowing the bot's account alone never yields its card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAddPreviewRequest {
    pub version: WireVersion,
    pub request_id: [u8; 16],
    pub bot: AccountId,
    pub requester: AccountId,
    pub code: BoundedString<BOT_ADD_CODE_BYTES>,
    pub ext: OpaqueExtensions,
}

pub const BOT_ADD_PREVIEW_REQUEST_BYTES: usize =
    1 + 16 + 32 + 32 + 3 + BOT_ADD_CODE_BYTES + FRAME_EXTENSION_BYTES;

impl private::Sealed for BotAddPreviewRequest {}
impl CanonicalBody for BotAddPreviewRequest {
    const BODY_NAME: &'static str = "bot-add-preview-request-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = BOT_ADD_PREVIEW_REQUEST_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.request_id == [0; 16]
            || self.bot.as_bytes() == &[0; 32]
            || self.requester.as_bytes() == &[0; 32]
            || self.code.as_str().is_empty()
        {
            return Err(CanonicalShapeError::new("bot add preview request is empty"));
        }
        Ok(())
    }
}

impl WireBody for BotAddPreviewRequest {
    const MESSAGE_TYPE: MessageType = MessageType::BotAddPreviewRequest;
}

/// One command shown on a bot's card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAddCardCommand {
    pub name: BoundedString<BOT_ADD_COMMAND_BYTES>,
    pub description: BoundedString<BOT_ADD_COMMAND_BYTES>,
}

/// The card the app shows before the person confirms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAddPreviewResponse {
    pub version: WireVersion,
    pub request_id: [u8; 16],
    pub bot: AccountId,
    pub name: BoundedString<{ crate::limits::DISPLAY_NAME_BYTES }>,
    pub about: Option<BoundedString<{ crate::limits::ABOUT_STATUS_BYTES }>>,
    pub automated: bool,
    pub avatar: Option<BoundedBytes<PROFILE_SMALL_AVATAR_BYTES>>,
    pub commands: BoundedVec<BotAddCardCommand, BOT_ADD_CARD_COMMANDS>,
    pub policy: BotAddPolicy,
    pub ext: OpaqueExtensions,
}

const BOT_ADD_PREVIEW_COMMAND_BYTES: usize = 3 + 2 * BOT_ADD_COMMAND_BYTES;
pub const BOT_ADD_PREVIEW_RESPONSE_BYTES: usize = 1
    + 16
    + 32
    + 3
    + crate::limits::DISPLAY_NAME_BYTES
    + 3
    + crate::limits::ABOUT_STATUS_BYTES
    + 1
    + 3
    + PROFILE_SMALL_AVATAR_BYTES
    + 3
    + BOT_ADD_CARD_COMMANDS * BOT_ADD_PREVIEW_COMMAND_BYTES
    + 1
    + FRAME_EXTENSION_BYTES;

impl private::Sealed for BotAddPreviewResponse {}
impl CanonicalBody for BotAddPreviewResponse {
    const BODY_NAME: &'static str = "bot-add-preview-response-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = BOT_ADD_PREVIEW_RESPONSE_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.request_id == [0; 16] || self.bot.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new(
                "bot add preview response is empty",
            ));
        }
        Ok(())
    }
}

impl WireBody for BotAddPreviewResponse {
    const MESSAGE_TYPE: MessageType = MessageType::BotAddPreviewResponse;
}

/// What one requester's device signs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAddRequestUnsigned {
    pub version: WireVersion,
    pub request_id: [u8; 16],
    pub bot: AccountId,
    pub requester: AccountId,
    pub requester_device_id: DeviceId,
    pub requester_device_generation: u32,
    pub requester_public_key: Ed25519PublicKey,
    pub room_id: RoomId,
    /// The fresh targeted invite the app made for this bot.
    pub invite: BoundedString<BOT_ADD_ROOM_INVITE_BYTES>,
    pub mode: BotAddMode,
    /// The add code the requester typed, so the bot answers only for a live
    /// code of its own.
    pub code: BoundedString<BOT_ADD_CODE_BYTES>,
    pub issued_at_ms: u64,
    pub ext: OpaqueExtensions,
}

pub const BOT_ADD_REQUEST_UNSIGNED_BYTES: usize = 1
    + 16
    + 32
    + 32
    + 32
    + 5
    + 32
    + 32
    + 3
    + BOT_ADD_ROOM_INVITE_BYTES
    + 1
    + 3
    + BOT_ADD_CODE_BYTES
    + 10
    + FRAME_EXTENSION_BYTES;

impl private::Sealed for BotAddRequestUnsigned {}
impl CanonicalBody for BotAddRequestUnsigned {
    const BODY_NAME: &'static str = "bot-add-request-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = BOT_ADD_REQUEST_UNSIGNED_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.request_id == [0; 16]
            || self.bot.as_bytes() == &[0; 32]
            || self.requester.as_bytes() == &[0; 32]
            || self.bot == self.requester
            || self.requester_device_id.as_bytes() == &[0; 32]
            || self.requester_device_generation == 0
            || self.requester_public_key.as_bytes() == &[0; 32]
            || self.room_id.as_bytes() == &[0; 32]
            || self.invite.as_str().is_empty()
            || self.code.as_str().is_empty()
            || self.issued_at_ms == 0
        {
            return Err(CanonicalShapeError::new("bot add request is malformed"));
        }
        Ok(())
    }
}

/// One signed add request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAddRequest {
    pub version: WireVersion,
    pub unsigned: BotAddRequestUnsigned,
    pub device_signature: Ed25519Signature,
}

pub const BOT_ADD_REQUEST_BYTES: usize = 1 + BOT_ADD_REQUEST_UNSIGNED_BYTES + 64;

impl private::Sealed for BotAddRequest {}
impl CanonicalBody for BotAddRequest {
    const BODY_NAME: &'static str = "bot-add-request-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = BOT_ADD_REQUEST_BYTES;

    // The signed body's region is nested: it does not end this encoding (the
    // signature does), so it is never the region an empty one is left off.
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        crate::codec::validate_nested_body(&self.unsigned)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.unsigned.validate_shape()
    }
}

impl WireBody for BotAddRequest {
    const MESSAGE_TYPE: MessageType = MessageType::BotAddRequest;
}

/// The bot's answer to one request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAddResponse {
    pub version: WireVersion,
    pub request_id: [u8; 16],
    pub outcome: BotAddOutcome,
    /// A short, human-readable note; the app keys its copy off `outcome`.
    pub detail: BoundedString<BOT_ADD_DETAIL_BYTES>,
    pub ext: OpaqueExtensions,
}

pub const BOT_ADD_RESPONSE_BYTES: usize =
    1 + 16 + 1 + 3 + BOT_ADD_DETAIL_BYTES + FRAME_EXTENSION_BYTES;

impl private::Sealed for BotAddResponse {}
impl CanonicalBody for BotAddResponse {
    const BODY_NAME: &'static str = "bot-add-response-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = BOT_ADD_RESPONSE_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.request_id == [0; 16] {
            return Err(CanonicalShapeError::new("bot add response is empty"));
        }
        Ok(())
    }
}

impl WireBody for BotAddResponse {
    const MESSAGE_TYPE: MessageType = MessageType::BotAddResponse;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    #[test]
    fn policies_and_modes_round_trip_their_wire_bytes() {
        for policy in [BotAddPolicy::Owners, BotAddPolicy::Public] {
            assert_eq!(BotAddPolicy::from_u8(policy.as_u8()), Some(policy));
            assert_eq!(BotAddPolicy::parse(policy.as_str()), Some(policy));
        }
        for mode in [BotAddMode::Standard, BotAddMode::Mirror] {
            assert_eq!(BotAddMode::from_u8(mode.as_u8()), Some(mode));
        }
        assert_eq!(BotAddPolicy::from_u8(2), None);
        assert_eq!(BotAddMode::from_u8(2), None);
    }

    #[test]
    fn every_outcome_has_one_closed_number() {
        for value in 0..=11 {
            let outcome = BotAddOutcome::from_u8(value).unwrap();
            assert_eq!(outcome.as_u8(), value);
            assert_eq!(BotAddOutcome::parse(outcome.as_str()), Some(outcome));
        }
        assert_eq!(BotAddOutcome::from_u8(12), None);
        assert!(BotAddOutcome::Joined.is_success());
        assert!(!BotAddOutcome::NotAllowed.is_success());
    }

    #[test]
    fn the_ticket_round_trips_and_refuses_an_empty_invite() {
        let ticket = BotAddTicket {
            version: WireVersion::new(),
            bot: account(1),
            policy: BotAddPolicy::Public,
            invite: BoundedString::new("hubfriend1:abc".to_owned()).unwrap(),
            ext: OpaqueExtensions::default(),
        };
        assert_eq!(
            encode_canonical_body(&ticket).unwrap(),
            encode_canonical_body(&ticket).unwrap()
        );
        let bytes = encode_canonical_body(&ticket).unwrap();
        assert_eq!(
            decode_canonical_body::<BotAddTicket>(&bytes).unwrap(),
            ticket
        );
        let empty = BotAddTicket {
            invite: BoundedString::new(String::new()).unwrap(),
            ..ticket
        };
        assert!(encode_canonical_body(&empty).is_err());
    }

    /// The signed request's encoding ends with its signature, not with the
    /// signed body's region: it reads back exactly as written.
    #[test]
    fn a_signed_request_reads_back_exactly() {
        let request = BotAddRequest {
            version: WireVersion::new(),
            unsigned: BotAddRequestUnsigned {
                version: WireVersion::new(),
                request_id: [1; 16],
                bot: account(1),
                requester: account(2),
                requester_device_id: DeviceId::from_bytes([3; 32]),
                requester_device_generation: 1,
                requester_public_key: Ed25519PublicKey::from_bytes([4; 32]),
                room_id: RoomId::from_bytes([5; 32]),
                invite: BoundedString::new("yapinvite1:x".to_owned()).unwrap(),
                mode: BotAddMode::Standard,
                code: BoundedString::new("ABCDE-FGHJK".to_owned()).unwrap(),
                issued_at_ms: 1,
                ext: OpaqueExtensions::default(),
            },
            device_signature: Ed25519Signature::from_bytes([0xab; 64]),
        };
        let bytes = encode_canonical_body(&request).unwrap();
        assert_eq!(
            decode_canonical_body::<BotAddRequest>(&bytes).unwrap(),
            request
        );
    }

    #[test]
    fn an_unsigned_request_refuses_empty_selectors() {
        let invite = BoundedString::new("yapinvite1:x".to_owned()).unwrap();
        let code = BoundedString::new("ABCDE-FGHJK".to_owned()).unwrap();
        let valid = BotAddRequestUnsigned {
            version: WireVersion::new(),
            request_id: [1; 16],
            bot: account(1),
            requester: account(2),
            requester_device_id: DeviceId::from_bytes([3; 32]),
            requester_device_generation: 1,
            requester_public_key: Ed25519PublicKey::from_bytes([4; 32]),
            room_id: RoomId::from_bytes([5; 32]),
            invite: invite.clone(),
            mode: BotAddMode::Standard,
            code: code.clone(),
            issued_at_ms: 1,
            ext: OpaqueExtensions::default(),
        };
        assert!(encode_canonical_body(&valid).is_ok());
        let same = BotAddRequestUnsigned {
            bot: account(2),
            requester: account(2),
            ..valid.clone()
        };
        assert!(encode_canonical_body(&same).is_err());
        let no_code = BotAddRequestUnsigned {
            code: BoundedString::new(String::new()).unwrap(),
            ..valid
        };
        assert!(encode_canonical_body(&no_code).is_err());
    }
}
