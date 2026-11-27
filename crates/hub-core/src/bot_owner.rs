//! Bot owners: pairing an app account to a bot account, the owner grant, and the control
//! commands an owner sends its bot (docs/bots.md, "Owners").
//!
//! Every body below travels as a friend packet between the bot and its owner: the packet layer
//! already proves which account and device sent it and keeps it end to end encrypted. These
//! bodies add what pairing and control need on top:
//!
//! - **[`BotPairCode`]**: the one-time code one side shows and the other enters, as text
//!   ([`BOT_PAIR_CODE_PREFIX`]). It names the issuer's account and friend invite (so the other
//!   side can become its friend), a random code id and secret, and its expiry.
//! - **[`BotPairProof`]** (`application/vnd.hub.bot-pair.v1`): sent by the side that entered the
//!   code to the code's issuer. Its proof is a keyed hash of the code's secret over the code id,
//!   both accounts and the issue time ([`bot_pair_proof`]); only a holder of the code can make it,
//!   and it is bound to the exact pair of accounts.
//! - **[`BotOwnerGrant`]** (`application/vnd.hub.bot-owner-grant.v1`): sent by the bot to its
//!   owner: the latest state of that owner's standing (granted, or revoked).
//! - **[`BotControlRequest`]** (`application/vnd.hub.bot-control.v1`): one command, owner to
//!   bot, with a request id, a sequence number that only grows per owner, and its issue time;
//!   the bot drops anything not from a current owner, not fresh, or replayed.
//! - **[`BotControlReply`]** (`application/vnd.hub.bot-control-reply.v1`): the bot's answer.
//!
//! Command kinds are numbers; the bot host defines them (`hub_bot_host::control`). Kinds
//! `0x100..=0x1ff` are reserved for automations (0.0.3) and answered `unsupported` today. A body's
//! fields are a small JSON object, bounded by [`BOT_CONTROL_BODY_BYTES`].
use serde::{Deserialize, Serialize};

use crate::codec::canonical_body;

use crate::{
    bounded::{BoundedBytes, BoundedString},
    codec::{CanonicalShapeError, OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    friend_invite::FRIEND_INVITE_VISIBLE_CHARS,
    ids::AccountId,
    limits::SMALL_EXTENSION_BYTES,
    wire::WireVersion,
};

pub const BOT_PAIR_CONTENT_TYPE: &str = "application/vnd.hub.bot-pair.v1";
pub const BOT_OWNER_GRANT_CONTENT_TYPE: &str = "application/vnd.hub.bot-owner-grant.v1";
pub const BOT_CONTROL_CONTENT_TYPE: &str = "application/vnd.hub.bot-control.v1";
pub const BOT_CONTROL_REPLY_CONTENT_TYPE: &str = "application/vnd.hub.bot-control-reply.v1";

/// The text prefix of a pairing code.
pub const BOT_PAIR_CODE_PREFIX: &str = "yappers-bot-pair:";
/// How long a pairing code is valid.
pub const BOT_PAIR_CODE_LIFETIME_MS: u64 = 10 * 60 * 1000;
/// A control command's JSON fields.
pub const BOT_CONTROL_BODY_BYTES: usize = 16 * 1024;
/// A control reply's JSON result.
pub const BOT_CONTROL_REPLY_BODY_BYTES: usize = 64 * 1024;
/// A refusal code.
pub const BOT_CONTROL_CODE_CHARS: usize = 64;
/// The command kinds reserved for automations (0.0.3).
pub const BOT_CONTROL_AUTOMATION_KINDS: std::ops::RangeInclusive<u16> = 0x100..=0x1ff;
/// The longest a control command may wait in transit: older (or this far in the future) is
/// dropped as stale.
pub const BOT_CONTROL_FRESH_MS: u64 = crate::limits::ALLOWED_CLOCK_SKEW_MS;

const PROOF_CONTEXT: &str = "hub.bot-pair-proof.v1";
const WORDS_CONTEXT: &str = "hub.bot-pair-words.v1";
const REDEEMER_WORDS_CONTEXT: &str = "hub.bot-pair-redeemer-words.v1";

/// Which side issued a pairing code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotPairRole(pub u8);

impl BotPairRole {
    /// `yappers-server bot owner pair`: the bot shows it, the owner's app enters it.
    pub const BOT: Self = Self(1);
    /// The owner's app shows it; the bot's operator enters it (`bot owner add`).
    pub const OWNER: Self = Self(2);
}

/// The one-time pairing code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotPairCode {
    pub version: WireVersion,
    pub role: BotPairRole,
    pub issuer: AccountId,
    pub code_id: [u8; 16],
    pub secret: [u8; 32],
    pub expires_at_ms: u64,
    /// The issuer's friend invite (`hubfriend1:…`), so the other side can ask for friendship.
    pub friend_invite: BoundedString<FRIEND_INVITE_VISIBLE_CHARS>,
    pub ext: OpaqueExtensions,
}

pub const BOT_PAIR_CODE_BYTES: usize =
    3 + 2 + 32 + 16 + 32 + 10 + 3 + FRIEND_INVITE_VISIBLE_CHARS + SMALL_EXTENSION_BYTES;

impl BotPairCode {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.role != BotPairRole::BOT && self.role != BotPairRole::OWNER {
            return Err(CanonicalShapeError::new("bot pair code role is unknown"));
        }
        if self.code_id == [0; 16] || self.secret == [0; 32] || self.expires_at_ms == 0 {
            return Err(CanonicalShapeError::new("bot pair code is empty"));
        }
        Ok(())
    }

    /// The code as text: the prefix and the canonical body in unpadded base64url.
    pub fn encode(&self) -> Result<String, crate::codec::CanonicalWireError> {
        let body = encode_canonical_body(self)?;
        Ok(format!(
            "{BOT_PAIR_CODE_PREFIX}{}",
            data_encoding::BASE64URL_NOPAD.encode(&body)
        ))
    }

    /// Reads a code; whitespace around it is ignored.
    pub fn decode(text: &str) -> Result<Self, BotPairCodeError> {
        let body = text
            .trim()
            .strip_prefix(BOT_PAIR_CODE_PREFIX)
            .ok_or(BotPairCodeError::NotACode)?;
        let bytes = data_encoding::BASE64URL_NOPAD
            .decode(body.as_bytes())
            .map_err(|_| BotPairCodeError::NotACode)?;
        decode_canonical_body(&bytes).map_err(|_| BotPairCodeError::Malformed)
    }

    /// The seed of the four words both sides show, to check the code entered is the code shown.
    #[must_use]
    pub fn words(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new_derive_key(WORDS_CONTEXT);
        hasher.update(self.issuer.as_bytes());
        hasher.update(&self.code_id);
        hasher.update(&self.secret);
        *hasher.finalize().as_bytes()
    }

    /// The bytes of the words both sides show once `redeemer` proved the code: they bind who
    /// redeemed it, so a code that leaked to someone else shows different words.
    #[must_use]
    pub fn redeemer_words(&self, redeemer: AccountId) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new_derive_key(REDEEMER_WORDS_CONTEXT);
        hasher.update(&self.words());
        hasher.update(redeemer.as_bytes());
        *hasher.finalize().as_bytes()
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BotPairCodeError {
    #[error("this is not a bot pairing code")]
    NotACode,
    #[error("the bot pairing code is damaged")]
    Malformed,
}

/// The proof the side that entered a code sends its issuer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotPairProof {
    pub version: WireVersion,
    pub code_id: [u8; 16],
    pub issued_at_ms: u64,
    pub proof: [u8; 32],
    pub ext: OpaqueExtensions,
}

pub const BOT_PAIR_PROOF_BYTES: usize = 3 + 16 + 10 + 32 + SMALL_EXTENSION_BYTES;

impl BotPairProof {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.code_id == [0; 16] || self.issued_at_ms == 0 {
            return Err(CanonicalShapeError::new("bot pair proof is empty"));
        }
        Ok(())
    }
}

/// The keyed hash a pairing proof carries: the code's secret over the code id, the sender
/// (who entered the code), the issuer (who showed it) and the issue time.
#[must_use]
pub fn bot_pair_proof(
    secret: &[u8; 32],
    code_id: &[u8; 16],
    sender: AccountId,
    issuer: AccountId,
    issued_at_ms: u64,
) -> [u8; 32] {
    let key = blake3::derive_key(PROOF_CONTEXT, secret);
    let mut hasher = blake3::Hasher::new_keyed(&key);
    hasher.update(code_id);
    hasher.update(sender.as_bytes());
    hasher.update(issuer.as_bytes());
    hasher.update(&issued_at_ms.to_be_bytes());
    *hasher.finalize().as_bytes()
}

/// Constant-time comparison of two proofs.
#[must_use]
pub fn proofs_match(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0_u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The bot's statement to an owner: granted (or revoked) at `granted_at_ms`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotOwnerGrant {
    pub version: WireVersion,
    pub bot: AccountId,
    pub owner: AccountId,
    pub granted_at_ms: u64,
    pub revoked: bool,
    pub ext: OpaqueExtensions,
}

pub const BOT_OWNER_GRANT_BYTES: usize = 3 + 32 + 32 + 10 + 1 + SMALL_EXTENSION_BYTES;

impl BotOwnerGrant {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.bot == self.owner || self.granted_at_ms == 0 {
            return Err(CanonicalShapeError::new("bot owner grant is malformed"));
        }
        Ok(())
    }
}

/// One control command, owner to bot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotControlRequest {
    pub version: WireVersion,
    pub request_id: [u8; 16],
    /// Grows by at least one with every command an owner sends this bot.
    pub seq: u64,
    pub issued_at_ms: u64,
    pub kind: u16,
    /// The command's fields: a JSON object, or empty.
    pub body: BoundedBytes<BOT_CONTROL_BODY_BYTES>,
    pub ext: OpaqueExtensions,
}

pub const BOT_CONTROL_REQUEST_BYTES: usize =
    3 + 16 + 10 + 10 + 3 + 3 + BOT_CONTROL_BODY_BYTES + SMALL_EXTENSION_BYTES;

impl BotControlRequest {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.request_id == [0; 16] || self.seq == 0 || self.issued_at_ms == 0 || self.kind == 0 {
            return Err(CanonicalShapeError::new("bot control request is malformed"));
        }
        Ok(())
    }

    /// Whether the bot takes this command now: issued within [`BOT_CONTROL_FRESH_MS`] of
    /// `now_ms` either way, with a sequence above the last one taken from this owner.
    #[must_use]
    pub fn is_fresh(&self, last_seq: u64, now_ms: u64) -> bool {
        self.seq > last_seq && self.issued_at_ms.abs_diff(now_ms) <= BOT_CONTROL_FRESH_MS
    }
}

/// The bot's answer to one command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotControlReply {
    pub version: WireVersion,
    pub request_id: [u8; 16],
    pub ok: bool,
    /// The refusal code when not `ok`; empty otherwise.
    pub code: BoundedString<BOT_CONTROL_CODE_CHARS>,
    /// The result (`ok`) or the message (refused), JSON.
    pub body: BoundedBytes<BOT_CONTROL_REPLY_BODY_BYTES>,
    pub ext: OpaqueExtensions,
}

pub const BOT_CONTROL_REPLY_BYTES: usize = 3
    + 16
    + 1
    + 2
    + BOT_CONTROL_CODE_CHARS * 4
    + 4
    + BOT_CONTROL_REPLY_BODY_BYTES
    + SMALL_EXTENSION_BYTES;

impl BotControlReply {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.request_id == [0; 16] || self.ok != self.code.as_str().is_empty() {
            return Err(CanonicalShapeError::new("bot control reply is malformed"));
        }
        Ok(())
    }
}

canonical_body!(
    BotPairCode,
    "bot-pair-code-v1",
    BOT_PAIR_CODE_BYTES,
    BotPairCode::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    BotPairProof,
    "bot-pair-proof-v1",
    BOT_PAIR_PROOF_BYTES,
    BotPairProof::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    BotOwnerGrant,
    "bot-owner-grant-v1",
    BOT_OWNER_GRANT_BYTES,
    BotOwnerGrant::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    BotControlRequest,
    "bot-control-request-v1",
    BOT_CONTROL_REQUEST_BYTES,
    BotControlRequest::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    BotControlReply,
    "bot-control-reply-v1",
    BOT_CONTROL_REPLY_BYTES,
    BotControlReply::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
