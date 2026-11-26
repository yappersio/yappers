//! Yapps 0.0.2 formats (`_notes` contract sections 4.1 to 4.3): the carried state of a
//! compaction, the mode of an instance message, the slash-command references of ordinary
//! channel messages, and the five app records a channel lane carries beside `APP_UPDATE`.
//!
//! Every type here is a wire format frozen at the 0.0.2 tag. Behaviour comes from the lanes
//! that read them: the carry reader (core-durability), requests and responses (host mode), the
//! keeper's sequence and checkpoints (ledger mode). A reader that does not use a record still
//! stores it with its lane and serves it, so nothing a newer build writes is lost.
//!
//! # The three modes
//!
//! - **shared**: every member who may write in the chat writes state.
//! - **ledger** (app rooms only): every writer appends entries; the keeper -- the pin's
//!   author and its delegates -- orders them ([`AppSequence`]) and checkpoints the state
//!   ([`AppCheckpoint`]).
//! - **host**: only the host writes state; every other member sends sealed requests
//!   ([`AppRequest`]) and gets sealed responses ([`AppResponse`]).
//!
//! The host is always the account that put the instance into the chat: the sender of the app
//! message, or the author of the current pin. Never the bundle's developer.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{OpaqueExtensions, canonical_body},
    ids::{AccountId, ContentId, DeviceId, RoomChannelId, RoomOperationId},
    limits::SMALL_EXTENSION_BYTES,
    room_app_controls::RoomChannelAppFlags,
    wire::WireVersion,
};

/// The most bytes one carried state blob may hold (compaction): a phone holds it whole, and
/// it travels as one attachment.
pub const APP_CARRY_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The bound of a request's sealed body: the request JSON (16 KiB) and its seal.
pub const APP_REQUEST_SEALED_BYTES: usize = 16_384 + 64;

/// The bound of a response's sealed reply: the reply JSON (16 KiB) and its seal.
///
/// The contract's draft named 64 KiB; one channel object holds at most 32 KiB of plaintext
/// (`CHANNEL_OBJECT_PLAINTEXT_BYTES`), so a reply is 16 KiB and the journal 8 KiB.
pub const APP_RESPONSE_REPLY_BYTES: usize = 16_384 + 64;

/// The bound of a response's journal: the host's own sealed note of the exchange, read by its
/// other devices and its delegates.
pub const APP_RESPONSE_JOURNAL_BYTES: usize = 8_192 + 64;

/// The most devices one host-key record wraps the secret for: every active device of the host
/// and of four delegates.
pub const APP_HOST_KEY_WRAPS: usize = 160;

/// The bound of one wrapped host secret: an X25519 sealed box of a 32-byte secret (ephemeral
/// key, ciphertext and tag) with room for its framing.
pub const APP_HOST_KEY_WRAP_BYTES: usize = 96;

/// The most ledger entries one sequence record orders.
pub const APP_SEQUENCE_ENTRIES: usize = 64;

/// The longest result line the keeper's reducer gives one entry.
pub const APP_RESULT_LINE_BYTES: usize = 280;

/// The length of a request id.
pub const APP_REQUEST_ID_BYTES: usize = 16;

/// A state blob a compaction starts an epoch or instance from, as an app-room pin names it
/// (pin ext field 4): an attachment of the message `message`, `size` bytes whose BLAKE3 is
/// `hash`. Yappers never parses it beyond size and hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppCarry {
    pub message: RoomOperationId,
    pub hash: [u8; 32],
    pub size: u64,
}

impl AppCarry {
    pub fn validate_shape(&self) -> Result<(), AppRecordShapeError> {
        if all_zero(self.message.as_bytes()) || !valid_blob(&self.hash, self.size) {
            return Err(AppRecordShapeError::InvalidCarry);
        }
        Ok(())
    }
}

/// A state blob an instance message carries as a second attachment (DM body ext field 8,
/// channel message ext field 18): the attachment `content_id`, checked against `hash` and
/// `size` before the host hands it to the app as the instance's first update.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppCarryRef {
    pub content_id: ContentId,
    pub hash: [u8; 32],
    pub size: u64,
}

impl AppCarryRef {
    pub fn validate_shape(&self) -> Result<(), AppRecordShapeError> {
        if all_zero(self.content_id.as_bytes()) || !valid_blob(&self.hash, self.size) {
            return Err(AppRecordShapeError::InvalidCarry);
        }
        Ok(())
    }
}

/// The mode of an instance message (DM body ext field 6, channel message ext field 16). Only
/// [`RoomChannelAppFlags::HOST`] may be set: ledger mode lives in app rooms only. A channel
/// host instance names its `host_key`; a DM needs none (the request travels in a friend
/// packet, already sealed to the peer). Bits this build does not know are kept: the instance
/// then needs a newer Yappers ([`Self::is_known`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppModeMeta {
    pub flags: RoomChannelAppFlags,
    pub host_key: Option<[u8; 32]>,
}

impl AppModeMeta {
    pub fn validate_shape(&self) -> Result<(), AppRecordShapeError> {
        if self.flags.is_ledger()
            || !self.flags.is_valid()
            || self.host_key.is_some_and(|key| key == [0; 32])
            || (self.host_key.is_some() && !self.flags.is_host())
        {
            return Err(AppRecordShapeError::InvalidMode);
        }
        Ok(())
    }

    /// Whether this build knows every flag bit set.
    #[must_use]
    pub const fn is_known(&self) -> bool {
        self.flags.is_known()
    }
}

/// An ordinary channel message that is a slash command (channel message ext field 20): its
/// ledger entry is the `APP_UPDATE` `update` in the app room `channel`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppCommandRef {
    pub channel: RoomChannelId,
    pub update: RoomOperationId,
}

impl AppCommandRef {
    pub fn validate_shape(&self) -> Result<(), AppRecordShapeError> {
        if all_zero(self.channel.as_bytes()) || all_zero(self.update.as_bytes()) {
            return Err(AppRecordShapeError::InvalidReference);
        }
        Ok(())
    }
}

/// An ordinary channel message that is the keeper's answer to a command (channel message ext
/// field 22): the entry `update` of the app room `channel` is at `index` of the keeper's
/// order, and the reducer `accepted` it or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppResultRef {
    pub channel: RoomChannelId,
    pub update: RoomOperationId,
    pub index: u64,
    pub accepted: bool,
}

impl AppResultRef {
    pub fn validate_shape(&self) -> Result<(), AppRecordShapeError> {
        if all_zero(self.channel.as_bytes()) || all_zero(self.update.as_bytes()) || self.index == 0
        {
            return Err(AppRecordShapeError::InvalidReference);
        }
        Ok(())
    }
}

/// An app record's extension region. No field is defined in 0.0.2.
pub type AppRecordExt = OpaqueExtensions;

/// `APP_REQUEST`: a client's private request to the host of `instance` (the app message's
/// create, or the app room's epoch lane id). `sealed` is the request sealed to the instance's
/// host key; the response is sealed to `reply_key`, a one-time X25519 key of the requester.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRequest {
    pub version: WireVersion,
    pub instance: RoomOperationId,
    pub request_id: [u8; APP_REQUEST_ID_BYTES],
    pub reply_key: [u8; 32],
    pub sealed: BoundedBytes<APP_REQUEST_SEALED_BYTES>,
    pub ext: AppRecordExt,
}

impl AppRequest {
    pub fn validate_shape(&self) -> Result<(), AppRecordShapeError> {
        if all_zero(self.instance.as_bytes())
            || all_zero(&self.request_id)
            || all_zero(&self.reply_key)
            || self.sealed.as_slice().is_empty()
        {
            return Err(AppRecordShapeError::InvalidRecord);
        }
        Ok(())
    }
}

/// `APP_RESPONSE`: the host's (or a delegate's) answer to the request `request_id` of
/// `instance`: `reply` sealed to the request's reply key, `journal` sealed to the host key so
/// the authority's other devices learn what was answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppResponse {
    pub version: WireVersion,
    pub instance: RoomOperationId,
    pub request_id: [u8; APP_REQUEST_ID_BYTES],
    pub reply: BoundedBytes<APP_RESPONSE_REPLY_BYTES>,
    pub journal: BoundedBytes<APP_RESPONSE_JOURNAL_BYTES>,
    pub ext: AppRecordExt,
}

impl AppResponse {
    pub fn validate_shape(&self) -> Result<(), AppRecordShapeError> {
        if all_zero(self.instance.as_bytes())
            || all_zero(&self.request_id)
            || self.reply.as_slice().is_empty()
        {
            return Err(AppRecordShapeError::InvalidRecord);
        }
        Ok(())
    }
}

/// One device's copy of the host secret in an [`AppHostKey`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppHostKeyWrap {
    pub account: AccountId,
    pub device: DeviceId,
    pub sealed_secret: BoundedBytes<APP_HOST_KEY_WRAP_BYTES>,
}

/// `APP_HOST_KEY`: the secret of `instance`'s `host_key`, wrapped for each device of the
/// authority that may serve (the host's devices and its delegates').
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppHostKey {
    pub version: WireVersion,
    pub instance: RoomOperationId,
    pub host_key: [u8; 32],
    pub wraps: BoundedVec<AppHostKeyWrap, APP_HOST_KEY_WRAPS>,
    pub ext: AppRecordExt,
}

impl AppHostKey {
    pub fn validate_shape(&self) -> Result<(), AppRecordShapeError> {
        let wraps = self.wraps.as_slice();
        if all_zero(self.instance.as_bytes()) || all_zero(&self.host_key) || wraps.is_empty() {
            return Err(AppRecordShapeError::InvalidRecord);
        }
        for (index, wrap) in wraps.iter().enumerate() {
            if all_zero(wrap.account.as_bytes())
                || all_zero(wrap.device.as_bytes())
                || wrap.sealed_secret.as_slice().is_empty()
                || wraps[..index]
                    .iter()
                    .any(|earlier| earlier.account == wrap.account && earlier.device == wrap.device)
            {
                return Err(AppRecordShapeError::InvalidRecord);
            }
        }
        Ok(())
    }
}

/// One entry of the keeper's order: the `APP_UPDATE` `update`, the reducer's `verdict`
/// (0 refused, 1 accepted; other values reserved) and its result line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSequenceEntry {
    pub update: RoomOperationId,
    pub verdict: u8,
    pub result: BoundedString<APP_RESULT_LINE_BYTES>,
}

/// `APP_SEQUENCE`: the keeper's signed order of `entries`, the first at `first_index` (from
/// 1), chained to the record before it by `previous` (its BLAKE3 hash, zero for the first)
/// and ending in `state_hash`, the reducer's state after the last entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSequence {
    pub version: WireVersion,
    pub instance: RoomOperationId,
    pub first_index: u64,
    pub previous: [u8; 32],
    pub entries: BoundedVec<AppSequenceEntry, APP_SEQUENCE_ENTRIES>,
    pub state_hash: [u8; 32],
    pub ext: AppRecordExt,
}

impl AppSequence {
    pub fn validate_shape(&self) -> Result<(), AppRecordShapeError> {
        let entries = self.entries.as_slice();
        if all_zero(self.instance.as_bytes())
            || self.first_index == 0
            || entries.is_empty()
            || (self.first_index == 1) != all_zero(&self.previous)
            || self.first_index.checked_add(entries.len() as u64).is_none()
        {
            return Err(AppRecordShapeError::InvalidRecord);
        }
        for (index, entry) in entries.iter().enumerate() {
            if all_zero(entry.update.as_bytes())
                || entry.result.as_str().chars().any(char::is_control)
                || entries[..index]
                    .iter()
                    .any(|earlier| earlier.update == entry.update)
            {
                return Err(AppRecordShapeError::InvalidRecord);
            }
        }
        Ok(())
    }
}

/// `APP_CHECKPOINT`: the keeper's state of `instance` after entry `index`, the sequence chain
/// hash at that entry, and the state blob itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppCheckpoint {
    pub version: WireVersion,
    pub instance: RoomOperationId,
    pub index: u64,
    pub chain: [u8; 32],
    pub state: AppCarry,
    pub ext: AppRecordExt,
}

impl AppCheckpoint {
    pub fn validate_shape(&self) -> Result<(), AppRecordShapeError> {
        if all_zero(self.instance.as_bytes()) || self.index == 0 || all_zero(&self.chain) {
            return Err(AppRecordShapeError::InvalidRecord);
        }
        self.state.validate_shape()
    }
}

/// Exact maximum canonical [`AppRequest`]: version (1) + instance (32) + request id (16) +
/// reply key (32) + sealed (3 + 16,448), then the extension region.
pub const APP_REQUEST_BODY_BYTES: usize =
    1 + 32 + APP_REQUEST_ID_BYTES + 32 + 3 + APP_REQUEST_SEALED_BYTES + SMALL_EXTENSION_BYTES;
/// Exact maximum canonical [`AppResponse`]: version (1) + instance (32) + request id (16) +
/// reply (3 + 16,448) + journal (2 + 8,256), then the extension region.
pub const APP_RESPONSE_BODY_BYTES: usize = 1
    + 32
    + APP_REQUEST_ID_BYTES
    + 3
    + APP_RESPONSE_REPLY_BYTES
    + 2
    + APP_RESPONSE_JOURNAL_BYTES
    + SMALL_EXTENSION_BYTES;
/// Exact maximum canonical [`AppHostKey`]: version (1) + instance (32) + key (32) + wrap
/// count (2) + 160 wraps of account, device and secret (32 + 32 + 1 + 96), then the region.
pub const APP_HOST_KEY_BODY_BYTES: usize = 1
    + 32
    + 32
    + 2
    + APP_HOST_KEY_WRAPS * (32 + 32 + 1 + APP_HOST_KEY_WRAP_BYTES)
    + SMALL_EXTENSION_BYTES;
/// Exact maximum canonical [`AppSequence`]: version (1) + instance (32) + first index (10) +
/// previous (32) + entry count (1) + 64 entries of update, verdict and result
/// (32 + 1 + 2 + 280) + state hash (32), then the region.
pub const APP_SEQUENCE_BODY_BYTES: usize = 1
    + 32
    + 10
    + 32
    + 1
    + APP_SEQUENCE_ENTRIES * (32 + 1 + 2 + APP_RESULT_LINE_BYTES)
    + 32
    + SMALL_EXTENSION_BYTES;
/// Exact maximum canonical [`AppCheckpoint`]: version (1) + instance (32) + index (10) +
/// chain (32) + carry (32 + 32 + 10), then the region.
pub const APP_CHECKPOINT_BODY_BYTES: usize = 1 + 32 + 10 + 32 + 74 + SMALL_EXTENSION_BYTES;

const _: () = assert!(
    APP_REQUEST_BODY_BYTES <= crate::limits::CHANNEL_OBJECT_PLAINTEXT_BYTES
        && APP_RESPONSE_BODY_BYTES <= crate::limits::CHANNEL_OBJECT_PLAINTEXT_BYTES
        && APP_HOST_KEY_BODY_BYTES <= crate::limits::CHANNEL_OBJECT_PLAINTEXT_BYTES
        && APP_SEQUENCE_BODY_BYTES <= crate::limits::CHANNEL_OBJECT_PLAINTEXT_BYTES
        && APP_CHECKPOINT_BODY_BYTES <= crate::limits::CHANNEL_OBJECT_PLAINTEXT_BYTES,
    "every app record must fit one channel object"
);

canonical_body!(
    AppRequest, "app-request-v1", APP_REQUEST_BODY_BYTES, AppRequest::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    AppResponse, "app-response-v1", APP_RESPONSE_BODY_BYTES, AppResponse::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    AppHostKey, "app-host-key-v1", APP_HOST_KEY_BODY_BYTES, AppHostKey::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    AppSequence, "app-sequence-v1", APP_SEQUENCE_BODY_BYTES, AppSequence::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    AppCheckpoint, "app-checkpoint-v1", APP_CHECKPOINT_BODY_BYTES, AppCheckpoint::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AppRecordShapeError {
    #[error("app carry names no message, content or hash, or its size is out of bounds")]
    InvalidCarry,
    #[error("app mode sets ledger, both modes, or a host key without host mode")]
    InvalidMode,
    #[error("app command or result names no channel, update or index")]
    InvalidReference,
    #[error("app record names no instance or is malformed")]
    InvalidRecord,
}

fn valid_blob(hash: &[u8; 32], size: u64) -> bool {
    !all_zero(hash) && size > 0 && size <= APP_CARRY_MAX_BYTES
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

/// One pace class of contract 4.5: a record has no effect when its author already has
/// `burst` effective records of the class signed within `burst * spacing_ms` before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppPace {
    pub burst: usize,
    pub spacing_ms: u64,
}

impl AppPace {
    /// The window the burst is counted over.
    #[must_use]
    pub const fn window_ms(self) -> u64 {
        self.burst as u64 * self.spacing_ms
    }

    /// Whether a record signed at `signed_at_ms` has no effect, given the signed times of
    /// its author's earlier effective records of the class, newest first.
    #[must_use]
    pub fn paced(self, signed_at_ms: u64, previous: &[u64]) -> bool {
        self.free_at(previous)
            .is_some_and(|free_at| signed_at_ms < free_at)
    }

    /// When the author's next record of the class has effect again: once the oldest of its
    /// last `burst` effective records leaves the window. `None` while it has fewer.
    #[must_use]
    pub fn free_at(self, previous: &[u64]) -> Option<u64> {
        previous
            .get(self.burst.checked_sub(1)?)
            .map(|oldest| oldest.saturating_add(self.window_ms()))
    }
}

/// `APP_UPDATE`: a burst of 60, then one a second.
pub const APP_UPDATE_PACE: AppPace = AppPace {
    burst: 60,
    spacing_ms: 1_000,
};
/// `APP_REQUEST`: a burst of 20, then one every two seconds.
pub const APP_REQUEST_PACE: AppPace = AppPace {
    burst: 20,
    spacing_ms: 2_000,
};
/// The host's and keeper's records (`APP_RESPONSE`, `APP_HOST_KEY`, `APP_SEQUENCE`,
/// `APP_CHECKPOINT`): a burst of 600, then ten a second.
pub const APP_AUTHORITY_PACE: AppPace = AppPace {
    burst: 600,
    spacing_ms: 100,
};

/// The pace class of publication `kind` (0 updates, 1 requests, 2 authority records) and its
/// pace; `None` for a publication that is no app object.
#[must_use]
pub fn app_pace_class(
    kind: crate::channel_publication::ChannelPublicationKind,
) -> Option<(u8, AppPace)> {
    use crate::channel_publication::ChannelPublicationKind as Kind;
    match kind {
        Kind::APP_UPDATE => Some((0, APP_UPDATE_PACE)),
        Kind::APP_REQUEST => Some((1, APP_REQUEST_PACE)),
        Kind::APP_RESPONSE | Kind::APP_HOST_KEY | Kind::APP_SEQUENCE | Kind::APP_CHECKPOINT => {
            Some((2, APP_AUTHORITY_PACE))
        }
        _ => None,
    }
}
