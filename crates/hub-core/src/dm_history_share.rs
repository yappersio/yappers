//! #182: an approved copy of one DM conversation from a friend.
//!
//! A requester asks one accepted contact for a range of their conversation
//! ([`DmHistoryShareRequest`]). The friend's device answers with a signed
//! [`DmHistoryShareGrantPacket`] only when the friend approves; a decline
//! never appears on the wire. The approved pull runs over
//! [`crate::ALPN_DM_HISTORY_SHARE`] in one bidirectional stream of
//! [`DmHistoryShareFrame`]s.
//!
//! Every body ends with one extension region (P-FORWARD-COMPAT). The frame
//! kinds are all odd because a peer cannot continue past one it does not
//! understand; a later optional frame takes an even code. The
//! `SHARE_DECISION` history-log kind is even so an older sibling moves its
//! cursor past it, and a message's `origin` field is even so an older reader
//! keeps it verbatim and ignores it.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalShapeError, CanonicalWireError, OpaqueExtensions, UnknownPart, canonical_body,
        decode_canonical_body, encode_canonical_body, extensions, validate_nested_body,
    },
    dm_history::{DM_HISTORY_ENTRY_PAYLOAD_BYTES, DmHistoryEntry},
    ids::{AccountId, DeviceId},
    limits::{
        ABSOLUTE_FRAME_BODY_BYTES, DM_HISTORY_PAGE_ENTRIES, DM_HISTORY_SHARE_CLOSE_BYTES,
        DM_HISTORY_SHARE_CURSOR_BYTES, DM_HISTORY_SHARE_DECISION_BYTES,
        DM_HISTORY_SHARE_FRAME_BYTES, DM_HISTORY_SHARE_GRANT_BYTES,
        DM_HISTORY_SHARE_GRANT_LIFETIME_MS, DM_HISTORY_SHARE_GRANT_PACKET_BYTES,
        DM_HISTORY_SHARE_GRANT_UNSIGNED_BYTES, DM_HISTORY_SHARE_HELLO_BYTES,
        DM_HISTORY_SHARE_PAGE_BYTES, DM_HISTORY_SHARE_PAYLOAD_BYTES,
        DM_HISTORY_SHARE_REQUEST_BYTES, DM_HISTORY_SHARE_WANT_BYTES, FRAME_EXTENSION_BYTES,
        INLINE_PLAINTEXT_PAYLOAD_BYTES, SMALL_EXTENSION_BYTES,
    },
    wire::{Ed25519Signature, WireVersion},
};

/// #182: the friend-packet content type of one DM-history request.
pub const DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE: &str = "application/vnd.hub.dm-history-request.v1";

/// #182: the friend-packet content type of one signed DM-history grant.
pub const DM_HISTORY_SHARE_GRANT_CONTENT_TYPE: &str = "application/vnd.hub.dm-history-grant.v1";

/// #182: the longest range a request may name in days; zero means everything.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const DM_HISTORY_SHARE_MAX_DAYS: u32 = 3_650;

/// #182: `DmHistoryMessage.ext` field 2 value for a copy a friend shared.
pub const DM_HISTORY_SHARE_ORIGIN_FRIEND_COPY: u16 = 1;

const _: () = assert!(DM_HISTORY_SHARE_REQUEST_BYTES <= INLINE_PLAINTEXT_PAYLOAD_BYTES);
const _: () = assert!(DM_HISTORY_SHARE_GRANT_PACKET_BYTES <= INLINE_PLAINTEXT_PAYLOAD_BYTES);
const _: () = assert!(DM_HISTORY_SHARE_GRANT_BYTES <= ABSOLUTE_FRAME_BODY_BYTES);
const _: () = assert!(DM_HISTORY_SHARE_FRAME_BYTES == ABSOLUTE_FRAME_BODY_BYTES);
const _: () = assert!(DM_HISTORY_SHARE_PAGE_BYTES < DM_HISTORY_SHARE_FRAME_BYTES);
const _: () = assert!(
    10 + 32
        + 3
        + 3
        + DM_HISTORY_ENTRY_PAYLOAD_BYTES
        + 1
        + 1
        + DM_HISTORY_SHARE_CURSOR_BYTES
        + 1
        + SMALL_EXTENSION_BYTES
        <= DM_HISTORY_SHARE_PAYLOAD_BYTES,
    "one maximal DM history entry does not fit one share page"
);

/// #182: a requester's explicit range: `days` 0 means everything, else 1..=3650.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryShareRequest {
    pub version: WireVersion,
    pub request_id: [u8; 16],
    pub days: u32,
    pub ext: OpaqueExtensions,
}

impl DmHistoryShareRequest {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShareShapeError> {
        if all_zero(&self.request_id) {
            return Err(DmHistoryShareShapeError::InvalidRequestId);
        }
        if self.days > DM_HISTORY_SHARE_MAX_DAYS {
            return Err(DmHistoryShareShapeError::InvalidDays);
        }
        Ok(())
    }
}

/// #182: the exact terms a friend's device signed at approval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryShareGrantUnsigned {
    pub version: WireVersion,
    pub grant_id: [u8; 16],
    pub owner_account_id: AccountId,
    pub signer_device_id: DeviceId,
    pub signer_device_generation: u32,
    pub requester_account_id: AccountId,
    pub requester_device_id: DeviceId,
    pub requester_device_generation: u32,
    /// The oldest creation time covered; 0 means everything.
    pub since_ms: u64,
    /// The approval time; nothing newer is covered.
    pub until_ms: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub ext: OpaqueExtensions,
}

impl DmHistoryShareGrantUnsigned {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShareShapeError> {
        if all_zero(&self.grant_id)
            || all_zero(self.owner_account_id.as_bytes())
            || all_zero(self.signer_device_id.as_bytes())
            || all_zero(self.requester_account_id.as_bytes())
            || all_zero(self.requester_device_id.as_bytes())
        {
            return Err(DmHistoryShareShapeError::InvalidGrant);
        }
        if self.signer_device_generation == 0 || self.requester_device_generation == 0 {
            return Err(DmHistoryShareShapeError::InvalidGeneration);
        }
        if self.owner_account_id == self.requester_account_id {
            return Err(DmHistoryShareShapeError::InvalidAccounts);
        }
        if self.since_ms >= self.until_ms || self.until_ms != self.issued_at_ms {
            return Err(DmHistoryShareShapeError::InvalidRange);
        }
        if self.expires_at_ms.checked_sub(self.issued_at_ms)
            != Some(DM_HISTORY_SHARE_GRANT_LIFETIME_MS)
        {
            return Err(DmHistoryShareShapeError::InvalidLifetime);
        }
        Ok(())
    }
}

/// #182: the friend device's signed grant. `unsigned` is last, so its region ends the body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedDmHistoryShareGrant {
    pub version: WireVersion,
    pub device_signature: Ed25519Signature,
    pub unsigned: DmHistoryShareGrantUnsigned,
}

impl SignedDmHistoryShareGrant {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShareShapeError> {
        self.unsigned.validate_shape()
    }
}

/// #182: the only friend-to-requester packet: the grant and the signer's message count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryShareGrantPacket {
    pub version: WireVersion,
    pub grant: SignedDmHistoryShareGrant,
    /// Messages in range on the signing device; 0 means unknown.
    pub estimated_entries: u32,
    pub ext: OpaqueExtensions,
}

impl DmHistoryShareGrantPacket {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShareShapeError> {
        self.grant.validate_shape()
    }
}

crate::wire::open_u16_registry!(
    /// #182: the frame kinds of one share transfer. All current kinds are odd: a peer cannot go
    /// on without understanding them. A later optional frame takes an even code.
    DmHistoryShareKind {
        HELLO = 1,
        WANT = 3,
        PAGE = 5,
        CLOSE = 7,
    }
);

/// #182: one frame of an approved share transfer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryShareFrame {
    pub version: WireVersion,
    pub kind: DmHistoryShareKind,
    pub grant_id: [u8; 16],
    /// The canonical body of `kind`, read by [`Self::payload`].
    pub payload: BoundedBytes<DM_HISTORY_SHARE_PAYLOAD_BYTES>,
    pub ext: OpaqueExtensions,
}

/// #182: the canonical body a known frame kind carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DmHistorySharePayload {
    Hello(Box<DmHistoryShareHello>),
    Want(DmHistoryShareWant),
    Page(DmHistorySharePage),
    Close(DmHistoryShareClose),
}

impl DmHistoryShareFrame {
    fn with_payload(
        kind: DmHistoryShareKind,
        grant_id: [u8; 16],
        payload: Vec<u8>,
    ) -> Result<Self, CanonicalWireError> {
        let actual = payload.len();
        Ok(Self {
            version: WireVersion::new(),
            kind,
            grant_id,
            payload: BoundedBytes::new(payload).map_err(|_| CanonicalWireError::BodyTooLarge {
                body_name: "dm-history-share-frame-v1",
                actual,
                max: DM_HISTORY_SHARE_PAYLOAD_BYTES,
            })?,
            ext: OpaqueExtensions::empty(),
        })
    }

    /// The first frame: the requester shows the signed grant.
    pub fn hello(
        grant_id: [u8; 16],
        hello: &DmHistoryShareHello,
    ) -> Result<Self, CanonicalWireError> {
        Self::with_payload(
            DmHistoryShareKind::HELLO,
            grant_id,
            encode_canonical_body(hello)?,
        )
    }

    /// One pull request.
    pub fn want(grant_id: [u8; 16], want: &DmHistoryShareWant) -> Result<Self, CanonicalWireError> {
        Self::with_payload(
            DmHistoryShareKind::WANT,
            grant_id,
            encode_canonical_body(want)?,
        )
    }

    /// One page of entries.
    pub fn page(grant_id: [u8; 16], page: &DmHistorySharePage) -> Result<Self, CanonicalWireError> {
        Self::with_payload(
            DmHistoryShareKind::PAGE,
            grant_id,
            encode_canonical_body(page)?,
        )
    }

    /// A refusal or the end of the serving side.
    pub fn close(
        grant_id: [u8; 16],
        close: &DmHistoryShareClose,
    ) -> Result<Self, CanonicalWireError> {
        Self::with_payload(
            DmHistoryShareKind::CLOSE,
            grant_id,
            encode_canonical_body(close)?,
        )
    }

    /// The payload `kind` names. An unknown kind is reported with its parity so the caller can
    /// skip an even one or end an odd one.
    pub fn payload(&self) -> Result<DmHistorySharePayload, CanonicalWireError> {
        match self.kind {
            DmHistoryShareKind::HELLO => decode_canonical_body(self.payload.as_slice())
                .map(|hello| DmHistorySharePayload::Hello(Box::new(hello))),
            DmHistoryShareKind::WANT => {
                decode_canonical_body(self.payload.as_slice()).map(DmHistorySharePayload::Want)
            }
            DmHistoryShareKind::PAGE => {
                decode_canonical_body(self.payload.as_slice()).map(DmHistorySharePayload::Page)
            }
            DmHistoryShareKind::CLOSE => {
                decode_canonical_body(self.payload.as_slice()).map(DmHistorySharePayload::Close)
            }
            kind => Err(CanonicalWireError::Unknown(UnknownPart::Kind(kind.code()))),
        }
    }

    pub fn validate_shape(&self) -> Result<(), DmHistoryShareShapeError> {
        if all_zero(&self.grant_id) {
            return Err(DmHistoryShareShapeError::InvalidGrantId);
        }
        match self.payload() {
            Ok(_) => Ok(()),
            Err(CanonicalWireError::Unknown(part)) => Err(DmHistoryShareShapeError::Unknown {
                reason: "unknown frame kind",
                part,
            }),
            Err(_) => Err(DmHistoryShareShapeError::InvalidFrame),
        }
    }
}

/// #182: the requester's first payload: the grant it was given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryShareHello {
    pub grant: SignedDmHistoryShareGrant,
    pub ext: OpaqueExtensions,
}

impl DmHistoryShareHello {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShareShapeError> {
        self.grant.validate_shape()
    }
}

/// #182: one pull request: rows strictly before `after` in timeline order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryShareWant {
    pub after: Option<DmHistoryShareCursor>,
    pub max_entries: u16,
    pub ext: OpaqueExtensions,
}

impl DmHistoryShareWant {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShareShapeError> {
        if self.max_entries == 0 || usize::from(self.max_entries) > DM_HISTORY_PAGE_ENTRIES {
            return Err(DmHistoryShareShapeError::InvalidMaxEntries);
        }
        Ok(())
    }
}

/// #182: one page of a share, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistorySharePage {
    pub entries: BoundedVec<DmHistoryEntry, DM_HISTORY_PAGE_ENTRIES>,
    pub next: Option<DmHistoryShareCursor>,
    pub done: bool,
    pub ext: OpaqueExtensions,
}

impl DmHistorySharePage {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShareShapeError> {
        for entry in self.entries.as_slice() {
            entry
                .validate_shape()
                .map_err(|_| DmHistoryShareShapeError::InvalidFrame)?;
        }
        if self.done != self.next.is_none() {
            return Err(DmHistoryShareShapeError::InvalidCursor);
        }
        Ok(())
    }
}

/// #182: why the serving device ended the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryShareClose {
    pub code: DmHistoryShareCloseCode,
    pub ext: OpaqueExtensions,
}

crate::wire::open_u16_registry!(
    /// #182: a share session's close code. An unknown code is read as `RETRY_LATER`.
    DmHistoryShareCloseCode {
        GONE = 1,
        RETRY_LATER = 2,
        UNSUPPORTED = 3,
    }
);

/// #182: the exclusive, descending position of a share page: the last message served, and,
/// while that message is a mini app's, how far its updates went (Yapps lane 2). After an app
/// message the server pages its app's updates under `app`, oldest first, before any older
/// message, so the message paging never cuts an app's updates off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryShareCursor {
    pub created_at_ms: u64,
    pub seq: u64,
    pub app: Option<DmHistoryShareAppCursor>,
}

/// Yapps lane 2: how far a share went in the updates of the app the cursor's message carries:
/// the instance, and the serving device's last local serial sent (0 before the first). A
/// serial means something only on the device that served it; another device starts the
/// app's updates over, and the receiver dedupes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryShareAppCursor {
    pub instance: [u8; 16],
    pub after_serial: u64,
}

impl DmHistoryShareCursor {
    /// Whether `self`, a page's next cursor, is strictly further than `after`, the cursor the
    /// page was asked from: an older message, or the same app message further on in its
    /// updates (its updates done, or a higher serial of the same app).
    #[must_use]
    pub fn moves_past(self, after: Self) -> bool {
        let (next, before) = (
            (self.created_at_ms, self.seq),
            (after.created_at_ms, after.seq),
        );
        if next != before {
            return next < before;
        }
        match (after.app, self.app) {
            (Some(_), None) => true,
            (Some(asked), Some(next)) => {
                asked.instance == next.instance && next.after_serial > asked.after_serial
            }
            _ => false,
        }
    }
}

/// #182: the history-log entry a friend device writes when it decides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryShareDecision {
    pub request_id: [u8; 16],
    pub decision: DmHistoryShareDecisionCode,
    pub decided_at_ms: u64,
    pub ext: OpaqueExtensions,
}

impl DmHistoryShareDecision {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShareShapeError> {
        if all_zero(&self.request_id) || self.decided_at_ms == 0 {
            return Err(DmHistoryShareShapeError::InvalidDecision);
        }
        Ok(())
    }
}

crate::wire::open_u16_registry!(
    /// #182: an approval decision, local to the friend's devices.
    DmHistoryShareDecisionCode {
        APPROVED = 1,
        DECLINED = 2,
        STOPPED = 3,
    }
);

extensions! {
    /// #182: optional fields of one copied DM. Field 2 is even: an older reader keeps it and
    /// ignores it, so the byte layout of a message without it is unchanged.
    pub struct DmHistoryMessageExt {
        /// `1` marks a copy a friend shared; absent means delivered.
        2 => origin: u16,
    }
}

impl DmHistoryMessageExt {
    /// Whether this message is a friend's shared copy.
    #[must_use]
    pub fn is_friend_copy(&self) -> bool {
        self.origin == Some(DM_HISTORY_SHARE_ORIGIN_FRIEND_COPY)
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

canonical_body!(
    DmHistoryShareRequest,
    "dm-history-share-request-v1",
    DM_HISTORY_SHARE_REQUEST_BYTES,
    DmHistoryShareRequest::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryShareGrantUnsigned,
    "dm-history-share-grant-unsigned-v1",
    DM_HISTORY_SHARE_GRANT_UNSIGNED_BYTES,
    DmHistoryShareGrantUnsigned::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    SignedDmHistoryShareGrant,
    "dm-history-share-grant-v1",
    DM_HISTORY_SHARE_GRANT_BYTES,
    SignedDmHistoryShareGrant::validate_shape;
    forward_ext = unsigned, SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryShareGrantPacket,
    "dm-history-share-grant-packet-v1",
    DM_HISTORY_SHARE_GRANT_PACKET_BYTES,
    DmHistoryShareGrantPacket::validate_shape;
    ext = SMALL_EXTENSION_BYTES;
    nested = |packet: &DmHistoryShareGrantPacket| validate_nested_body(&packet.grant)
);
canonical_body!(
    DmHistoryShareFrame,
    "dm-history-share-frame-v1",
    DM_HISTORY_SHARE_FRAME_BYTES,
    DmHistoryShareFrame::validate_shape => frame_shape_error;
    ext = FRAME_EXTENSION_BYTES;
    wire = crate::message::MessageType::DmHistoryShare
);
canonical_body!(
    DmHistoryShareHello,
    "dm-history-share-hello-v1",
    DM_HISTORY_SHARE_HELLO_BYTES,
    DmHistoryShareHello::validate_shape;
    ext = SMALL_EXTENSION_BYTES;
    nested = |hello: &DmHistoryShareHello| validate_nested_body(&hello.grant)
);
canonical_body!(
    DmHistoryShareWant,
    "dm-history-share-want-v1",
    DM_HISTORY_SHARE_WANT_BYTES,
    DmHistoryShareWant::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistorySharePage,
    "dm-history-share-page-v1",
    DM_HISTORY_SHARE_PAGE_BYTES,
    DmHistorySharePage::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryShareClose,
    "dm-history-share-close-v1",
    DM_HISTORY_SHARE_CLOSE_BYTES,
    DmHistoryShareClose::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryShareDecision,
    "dm-history-share-decision-v1",
    DM_HISTORY_SHARE_DECISION_BYTES,
    DmHistoryShareDecision::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);

impl DmHistoryShareClose {
    fn validate_shape(&self) -> Result<(), DmHistoryShareShapeError> {
        Ok(())
    }
}

/// Keeps an unknown open frame kind's parity visible to the codec instead of flattening it to a
/// malformed body.
fn frame_shape_error(error: DmHistoryShareShapeError) -> CanonicalShapeError {
    match error.unknown_part() {
        Some(part) => CanonicalShapeError::from_unknown(part),
        None => CanonicalShapeError::new("invalid dm-history-share-frame-v1"),
    }
}

/// #182: a share body's shape failure. A form this build cannot read at all stays malformed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DmHistoryShareShapeError {
    #[error("DM history share request id is zero")]
    InvalidRequestId,
    #[error("DM history share range is longer than 3650 days")]
    InvalidDays,
    #[error("DM history share grant id or account is zero")]
    InvalidGrant,
    #[error("DM history share grant generation is zero")]
    InvalidGeneration,
    #[error("DM history share grant names the same account on both sides")]
    InvalidAccounts,
    #[error("DM history share grant range or issue time is inconsistent")]
    InvalidRange,
    #[error("DM history share grant lifetime is not seven days")]
    InvalidLifetime,
    #[error("DM history share frame id is zero")]
    InvalidGrantId,
    #[error("DM history share frame body is invalid")]
    InvalidFrame,
    #[error("DM history share wants no entries or more than a page")]
    InvalidMaxEntries,
    #[error("DM history share page cursor and done disagree")]
    InvalidCursor,
    #[error("DM history share decision names no request or time")]
    InvalidDecision,
    #[error("DM history share body is unknown to this build: {reason}")]
    Unknown {
        reason: &'static str,
        part: UnknownPart,
    },
}

impl DmHistoryShareShapeError {
    /// The unknown part when the shape failure is an open code this build does not know.
    #[must_use]
    pub const fn unknown_part(self) -> Option<UnknownPart> {
        match self {
            Self::Unknown { part, .. } => Some(part),
            _ => None,
        }
    }
}
