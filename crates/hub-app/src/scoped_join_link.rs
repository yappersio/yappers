//! Opaque, canonical text codec for a scoped join link (ADR 0055 plan slice
//! S25b1, owner decision 23): the room id plus a device's own endpoint,
//! shareable so a non-member can dial in and, while the Space's join policy
//! allows it, ask to join. Structured exactly like
//! [`crate::scoped_invite_link::ScopedInviteLink`] gives `ScopedInviteTicket`
//! its own text form -- an ASCII, prefixed, single-token string carrying its
//! own version and checksum that either parses back to the exact value that
//! was encoded or fails closed -- but under its own distinct prefix, so a
//! join link and an invite link can never be confused for one another, and
//! with none of that module's descriptor machinery: a join link has no
//! signed operation inside it to encode, only two fixed-width fields.
//!
//! **This link carries no secret** (owner decision 23): the room id is
//! already unguessable, and it is approval -- not possession of this text --
//! that admits a requester. Switching the Space's join policy back to
//! `INVITE_ONLY` disables every outstanding link at once, since the device a
//! link names simply stops accepting requests from a non-member. Unlike
//! [`crate::scoped_invite_link::ScopedInviteLink`], this module therefore has
//! no defensive-zeroizing buffers: there is nothing here whose exposure
//! would matter.
//!
//! Layout, before `BASE64URL_NOPAD`: a version byte, `room_id` (fixed
//! width), `issuer_endpoint_id` (fixed width, always present -- unlike the
//! invite link's optional hint, a join link is meaningless without a device
//! to dial), and a trailing checksum. Every field is fixed width, so the
//! encoded text has one exact length; `parse` still bounds its input first,
//! the same defensive posture every other link parser in this codebase
//! takes against attacker-supplied text.
//!
//! What this module deliberately does **not** do: resolve
//! `issuer_endpoint_id` to a live network address, decide whether a Space's
//! join policy currently allows building one, or dial anything. Building a
//! link from a running account (which needs the local endpoint id and a
//! policy check) and acting on one once parsed are both S25b2's job; this
//! module is only ever the text codec in between.

use data_encoding::BASE64URL_NOPAD;
use hub_core::ids::{IrohEndpointId, RoomId};

pub const SCOPED_JOIN_LINK_PREFIX: &str = "hubjoin1:";
const SCOPED_JOIN_LINK_VERSION: u8 = 1;
const CHECKSUM_BYTES: usize = 4;
const CHECKSUM_CONTEXT: &str = "hub.scoped-join-link-checksum.v1";
const BINARY_BYTES: usize = 1 + RoomId::BYTE_LEN + IrohEndpointId::BYTE_LEN + CHECKSUM_BYTES;
/// This link's payload is entirely fixed width (no descriptor, no optional
/// hint), so its encoded text has exactly one length today:
/// `SCOPED_JOIN_LINK_PREFIX.len()` plus the base64url (no pad) expansion of
/// [`BINARY_BYTES`]. Kept as its own named, generously rounded bound --
/// rather than that exact computed number -- so `parse`'s early length guard
/// and the `OutputTooLong` preflight share one definition without either
/// depending on the other's arithmetic, the same shape
/// `scoped_invite_link::SCOPED_INVITE_LINK_VISIBLE_CHARS` uses despite that
/// one being a true variable-payload ceiling.
pub const SCOPED_JOIN_LINK_VISIBLE_CHARS: usize = 256;

/// Shareable scoped-join locator (ADR 0055 plan slice S25b1, owner decision
/// 23): the room a non-member should dial into, and the device to dial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedJoinLink {
    room_id: RoomId,
    issuer_endpoint_id: IrohEndpointId,
}

impl ScopedJoinLink {
    #[must_use]
    pub const fn new(room_id: RoomId, issuer_endpoint_id: IrohEndpointId) -> Self {
        Self {
            room_id,
            issuer_endpoint_id,
        }
    }

    /// Parses a string previously produced by [`Self::into_text`].
    pub fn parse(input: &str) -> Result<Self, ScopedJoinLinkError> {
        if input.len() > SCOPED_JOIN_LINK_VISIBLE_CHARS {
            return Err(ScopedJoinLinkError::InputTooLong);
        }
        if !input.is_ascii() {
            return Err(ScopedJoinLinkError::NonAscii);
        }
        let body = input
            .strip_prefix(SCOPED_JOIN_LINK_PREFIX)
            .ok_or(ScopedJoinLinkError::InvalidPrefix)?;
        let binary = decode_base64url(body)?;
        if binary.len() != BINARY_BYTES {
            return Err(ScopedJoinLinkError::InvalidEncoding);
        }
        let canonical = BASE64URL_NOPAD.encode(binary.as_slice());
        if canonical != body {
            return Err(ScopedJoinLinkError::InvalidEncoding);
        }
        if binary[0] != SCOPED_JOIN_LINK_VERSION {
            return Err(ScopedJoinLinkError::UnsupportedVersion);
        }
        let checksum_start = BINARY_BYTES - CHECKSUM_BYTES;
        if binary[checksum_start..] != checksum(&binary[..checksum_start]) {
            return Err(ScopedJoinLinkError::ChecksumMismatch);
        }

        let room_id_end = 1 + RoomId::BYTE_LEN;
        let mut room_id_bytes = [0_u8; RoomId::BYTE_LEN];
        room_id_bytes.copy_from_slice(&binary[1..room_id_end]);
        let room_id = RoomId::from_bytes(room_id_bytes);

        let endpoint_end = room_id_end + IrohEndpointId::BYTE_LEN;
        let mut endpoint_bytes = [0_u8; IrohEndpointId::BYTE_LEN];
        endpoint_bytes.copy_from_slice(&binary[room_id_end..endpoint_end]);
        let issuer_endpoint_id = IrohEndpointId::from_bytes(endpoint_bytes);

        Ok(Self {
            room_id,
            issuer_endpoint_id,
        })
    }

    pub fn into_text(self) -> Result<String, ScopedJoinLinkError> {
        self.encode_text_with_limit(SCOPED_JOIN_LINK_VISIBLE_CHARS)
    }

    #[must_use]
    pub const fn room_id(&self) -> RoomId {
        self.room_id
    }

    #[must_use]
    pub const fn issuer_endpoint_id(&self) -> IrohEndpointId {
        self.issuer_endpoint_id
    }

    /// `into_text` with an injectable visible-character ceiling, so the
    /// [`ScopedJoinLinkError::OutputTooLong`] path can be exercised in tests
    /// without needing a pathological input -- mirrors
    /// `scoped_invite_link::ScopedInviteLink`'s own test seam of the same
    /// shape.
    fn encode_text_with_limit(
        &self,
        visible_chars_limit: usize,
    ) -> Result<String, ScopedJoinLinkError> {
        let mut binary = Vec::with_capacity(BINARY_BYTES);
        binary.push(SCOPED_JOIN_LINK_VERSION);
        binary.extend_from_slice(self.room_id.as_bytes());
        binary.extend_from_slice(self.issuer_endpoint_id.as_bytes());
        let checksum = checksum(&binary);
        binary.extend_from_slice(&checksum);

        let encoded = BASE64URL_NOPAD.encode(&binary);
        let mut visible = String::with_capacity(SCOPED_JOIN_LINK_PREFIX.len() + encoded.len());
        visible.push_str(SCOPED_JOIN_LINK_PREFIX);
        visible.push_str(&encoded);
        if visible.len() > visible_chars_limit {
            return Err(ScopedJoinLinkError::OutputTooLong);
        }
        Ok(visible)
    }
}

fn checksum(input: &[u8]) -> [u8; CHECKSUM_BYTES] {
    let derived = blake3::derive_key(CHECKSUM_CONTEXT, input);
    [derived[0], derived[1], derived[2], derived[3]]
}

fn decode_base64url(body: &str) -> Result<Vec<u8>, ScopedJoinLinkError> {
    let decoded_len = BASE64URL_NOPAD
        .decode_len(body.len())
        .map_err(|_| ScopedJoinLinkError::InvalidEncoding)?;
    let mut decoded = vec![0_u8; decoded_len];
    let written = BASE64URL_NOPAD
        .decode_mut(body.as_bytes(), decoded.as_mut_slice())
        .map_err(|_| ScopedJoinLinkError::InvalidEncoding)?;
    if written != decoded_len {
        return Err(ScopedJoinLinkError::InvalidEncoding);
    }
    Ok(decoded)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedJoinLinkError {
    #[error("Scoped join link must contain only ASCII characters")]
    NonAscii,
    #[error("Scoped join link exceeds the visible character limit")]
    InputTooLong,
    #[error("Scoped join link prefix is invalid")]
    InvalidPrefix,
    #[error("Scoped join link encoding is invalid or non-canonical")]
    InvalidEncoding,
    #[error("Scoped join link version is unsupported")]
    UnsupportedVersion,
    #[error("Scoped join link checksum does not match")]
    ChecksumMismatch,
    #[error("Scoped join link exceeds the visible character limit")]
    OutputTooLong,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_link() -> ScopedJoinLink {
        ScopedJoinLink::new(
            RoomId::from_bytes([0x11; 32]),
            IrohEndpointId::from_bytes([0x22; 32]),
        )
    }

    #[test]
    fn link_round_trips_through_text() {
        let link = sample_link();
        let encoded = link.into_text().expect("encode text");
        assert!(encoded.starts_with(SCOPED_JOIN_LINK_PREFIX));

        let parsed = ScopedJoinLink::parse(&encoded).expect("parse text");
        assert_eq!(parsed, link);
        assert_eq!(parsed.room_id(), link.room_id());
        assert_eq!(parsed.issuer_endpoint_id(), link.issuer_endpoint_id());
    }

    #[test]
    fn encode_rejects_output_exceeding_visible_limit() {
        let link = sample_link();
        assert_eq!(
            link.encode_text_with_limit(0),
            Err(ScopedJoinLinkError::OutputTooLong)
        );
    }

    #[test]
    fn parser_rejects_malformed_and_tampered_text() {
        let encoded = sample_link().into_text().expect("encode text");

        assert_eq!(
            ScopedJoinLink::parse("hubjoin1:\u{015f}"),
            Err(ScopedJoinLinkError::NonAscii)
        );
        assert_eq!(
            ScopedJoinLink::parse("hubjoin2:AAAA"),
            Err(ScopedJoinLinkError::InvalidPrefix)
        );
        assert_eq!(
            ScopedJoinLink::parse(&"a".repeat(SCOPED_JOIN_LINK_VISIBLE_CHARS + 1)),
            Err(ScopedJoinLinkError::InputTooLong)
        );
        assert_eq!(
            ScopedJoinLink::parse(&(encoded.clone() + "=")),
            Err(ScopedJoinLinkError::InvalidEncoding)
        );

        // Truncated text: chopping visible characters off the end changes
        // the decoded byte length away from the one fixed `BINARY_BYTES`
        // this link always encodes to.
        let truncated = &encoded[..encoded.len() - 4];
        assert_eq!(
            ScopedJoinLink::parse(truncated),
            Err(ScopedJoinLinkError::InvalidEncoding)
        );

        let body = encoded.strip_prefix(SCOPED_JOIN_LINK_PREFIX).unwrap();
        let mut binary = BASE64URL_NOPAD.decode(body.as_bytes()).unwrap();

        let corrupt_index = binary.len() - CHECKSUM_BYTES - 1;
        binary[corrupt_index] ^= 1;
        let tampered = format!(
            "{SCOPED_JOIN_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary)
        );
        assert_eq!(
            ScopedJoinLink::parse(&tampered),
            Err(ScopedJoinLinkError::ChecksumMismatch)
        );
        binary[corrupt_index] ^= 1;

        // An unsupported version is rejected before the checksum is even
        // consulted, so it does not need recomputing here (mirrors
        // `scoped_invite_link`'s own `bad_version` case).
        binary[0] = SCOPED_JOIN_LINK_VERSION + 1;
        let bad_version = format!(
            "{SCOPED_JOIN_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary)
        );
        assert_eq!(
            ScopedJoinLink::parse(&bad_version),
            Err(ScopedJoinLinkError::UnsupportedVersion)
        );
    }
}
