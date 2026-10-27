//! Current friend discovery text codec with the retained house checksum domain.
//!
//! This bounded codec preserves exact signed discovery bytes and performs no
//! network effects. Parsing establishes canonical shape, not root or service
//! signature authority; callers must verify discovery before using its routes.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crate::codec::CanonicalBytes;
use crate::codec::CanonicalWireError;
use crate::mailbox_next::request::FriendDiscovery;
use data_encoding::BASE64URL_NOPAD;

/// Explicit approved current discovery-code prefix; no retired prefix is read.
pub const FRIEND_INVITE_PREFIX: &str = "hubfriend1:";
/// Maximum canonical discovery payload including all extension reservations.
pub const FRIEND_INVITE_PAYLOAD_BYTES: usize = 2_105;
/// Family byte, complete canonical discovery and four checksum bytes.
pub const FRIEND_INVITE_BINARY_BYTES: usize = 1 + FRIEND_INVITE_PAYLOAD_BYTES + 4;
/// Maximum complete ASCII representation; it need not fit one QR code.
pub const FRIEND_INVITE_VISIBLE_CHARS: usize =
    FRIEND_INVITE_PREFIX.len() + (FRIEND_INVITE_BINARY_BYTES * 4).div_ceil(3);
const CHECKSUM_CONTEXT: &str = "hub.friend-invite-checksum.v2";

/// Exact current discovery value wrapped for sharing; contains public invitation access.
///
/// Debug redacts invitation and authority-read material.
#[derive(Clone, PartialEq, Eq)]
pub struct FriendInvite {
    discovery: CanonicalBytes<FriendDiscovery, FRIEND_INVITE_PAYLOAD_BYTES>,
}

impl std::fmt::Debug for FriendInvite {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output.write_str("FriendInvite([REDACTED])")
    }
}

impl FriendInvite {
    /// Checks current canonical shape and preserves its exact signed child bytes.
    ///
    /// This does not verify root or service signatures. Unknown critical fields
    /// return the original typed canonical Unknown error for feature-local handling.
    pub fn new(discovery: &FriendDiscovery) -> Result<Self, FriendInviteError> {
        Ok(Self {
            discovery: CanonicalBytes::from_value(discovery)?,
        })
    }

    /// Returns a validated typed discovery while retaining its original canonical bytes.
    pub fn discovery(&self) -> Result<FriendDiscovery, CanonicalWireError> {
        self.discovery.decode()
    }

    /// Borrows exact canonical discovery bytes for root/service verification or storage.
    pub fn discovery_bytes(&self) -> &[u8] {
        self.discovery.as_bytes()
    }

    /// Encodes current-family discovery with the existing four-byte checksum framing.
    pub fn encode(&self) -> String {
        let mut binary = Vec::with_capacity(1 + self.discovery.as_bytes().len() + 4);
        binary.push(1);
        binary.extend_from_slice(self.discovery.as_bytes());
        binary.extend_from_slice(&checksum(&binary));
        format!("{FRIEND_INVITE_PREFIX}{}", BASE64URL_NOPAD.encode(&binary))
    }

    /// Reads only the current prefix/family and bounded canonical discovery payload.
    ///
    /// Checks checksum before decoding. Future semantics remain typed Unknown;
    /// malformed framing, noncanonical text and exceeded bounds are separate errors.
    pub fn parse(input: &str) -> Result<Self, FriendInviteError> {
        if !input.is_ascii() {
            return Err(FriendInviteError::NonAscii);
        }
        if input.len() > FRIEND_INVITE_VISIBLE_CHARS {
            return Err(FriendInviteError::InputTooLong);
        }
        let body = input
            .strip_prefix(FRIEND_INVITE_PREFIX)
            .ok_or(FriendInviteError::InvalidPrefix)?;
        let binary = BASE64URL_NOPAD
            .decode(body.as_bytes())
            .map_err(|_| FriendInviteError::InvalidEncoding)?;
        if !(5..=FRIEND_INVITE_BINARY_BYTES).contains(&binary.len())
            || BASE64URL_NOPAD.encode(&binary) != body
        {
            return Err(FriendInviteError::InvalidEncoding);
        }
        let checksum_start = binary
            .len()
            .checked_sub(4)
            .ok_or(FriendInviteError::InvalidEncoding)?;
        let (content, actual_checksum) = binary
            .split_at_checked(checksum_start)
            .ok_or(FriendInviteError::InvalidEncoding)?;
        let (family, discovery) = content
            .split_first()
            .ok_or(FriendInviteError::InvalidEncoding)?;
        if *family != 1 {
            return Err(FriendInviteError::UnsupportedFamily(*family));
        }
        if actual_checksum != checksum(content) {
            return Err(FriendInviteError::ChecksumMismatch);
        }
        Ok(Self {
            discovery: CanonicalBytes::from_bytes(discovery.to_vec())?,
        })
    }
}

fn checksum(input: &[u8]) -> [u8; 4] {
    let digest = blake3::derive_key(CHECKSUM_CONTEXT, input);
    let mut result = [0; 4];
    for (target, value) in result.iter_mut().zip(digest) {
        *target = value;
    }
    result
}

/// Current friend-discovery parse failures, with forward-format errors preserved.
#[derive(Debug, thiserror::Error)]
pub enum FriendInviteError {
    /// Text contains characters outside the ASCII code alphabet.
    #[error("friend discovery code must contain ASCII characters only")]
    NonAscii,
    /// Text exceeds the full current discovery envelope limit.
    #[error("friend discovery code exceeds the encoded length limit")]
    InputTooLong,
    /// The explicit current-family prefix is absent.
    #[error("friend discovery code prefix is invalid")]
    InvalidPrefix,
    /// Base64URL, binary framing or canonical spelling is invalid.
    #[error("friend discovery code encoding is invalid")]
    InvalidEncoding,
    /// The binary family byte is not supported; no older reader is attempted.
    #[error("friend discovery code family is unsupported: {0}")]
    UnsupportedFamily(u8),
    /// Family and discovery bytes do not match the four-byte checksum.
    #[error("friend discovery code checksum does not match")]
    ChecksumMismatch,
    /// Canonical shape, size or Unknown error from the exact contained discovery.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}

#[cfg(test)]
#[path = "friend_invite_tests.rs"]
mod tests;
