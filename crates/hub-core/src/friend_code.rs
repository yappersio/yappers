//! Permanent account lookup references with the exact published 53-byte layout.
//!
//! This codec has no network side effects and grants no account authority.
//! The lookup secret is never formatted through Debug; root-signed discovery
//! records must still be verified after resolving the reference (I27).

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use data_encoding::BASE64URL_NOPAD;

impl std::fmt::Display for FriendCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.encode())
    }
}

impl std::str::FromStr for FriendCode {
    type Err = FriendCodeError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

/// Standard permanent lookup text prefix.
pub const PERMANENT_CODE_PREFIX: &str = "yapcode1:";
/// Family byte, publisher, lookup secret and four-byte checksum.
pub const PERMANENT_CODE_BINARY_BYTES: usize = 53;
/// Exact complete ASCII representation, including the nine-character prefix.
pub const PERMANENT_CODE_TEXT_BYTES: usize = PERMANENT_CODE_PREFIX.len() + 71;
const CHECKSUM_CONTEXT: &str = "hub.permanent-code.v1.checksum";

/// Permanent discovery lookup reference, retained until explicit user rotation.
#[derive(Clone, PartialEq, Eq, zeroize::Zeroize, zeroize::ZeroizeOnDrop)]
pub struct FriendCode {
    publisher: [u8; 32],
    secret: [u8; 16],
}

impl std::fmt::Debug for FriendCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FriendCode([REDACTED])")
    }
}

impl FriendCode {
    /// Wraps a lookup publisher and random lookup secret without asserting authority.
    pub const fn new(publisher: [u8; 32], secret: [u8; 16]) -> Self {
        Self { publisher, secret }
    }

    /// Public lookup publisher; this is not an account root verification key.
    pub const fn publisher(&self) -> &[u8; 32] {
        &self.publisher
    }

    /// Secret needed by the existing lookup sealing protocol; never log it.
    pub const fn secret(&self) -> &[u8; 16] {
        &self.secret
    }

    /// Encodes exactly 53 bytes with the standard four-byte domain-separated checksum.
    pub fn binary(&self) -> [u8; PERMANENT_CODE_BINARY_BYTES] {
        let mut binary = [0; PERMANENT_CODE_BINARY_BYTES];
        for (target, value) in binary
            .iter_mut()
            .zip(std::iter::once(1).chain(self.publisher).chain(self.secret))
        {
            *target = value;
        }
        let checksum = checksum(binary.iter().copied().take(49));
        for (target, value) in binary.iter_mut().skip(49).zip(checksum) {
            *target = value;
        }
        binary
    }

    /// Reads only the standard fixed binary form; invalid family/checksum is rejected.
    pub fn from_binary(bytes: &[u8]) -> Result<Self, FriendCodeError> {
        if bytes.len() != PERMANENT_CODE_BINARY_BYTES {
            return Err(FriendCodeError::InvalidLength);
        }
        let (family, rest) = bytes.split_first().ok_or(FriendCodeError::InvalidLength)?;
        if *family != 1 {
            return Err(FriendCodeError::UnsupportedFamily);
        }
        let (publisher, rest) = rest
            .split_at_checked(32)
            .ok_or(FriendCodeError::InvalidLength)?;
        let (secret, actual_checksum) = rest
            .split_at_checked(16)
            .ok_or(FriendCodeError::InvalidLength)?;
        let expected = checksum(bytes.iter().copied().take(49));
        if actual_checksum != expected {
            return Err(FriendCodeError::ChecksumMismatch);
        }
        Ok(Self::new(
            publisher
                .try_into()
                .map_err(|_| FriendCodeError::InvalidLength)?,
            secret
                .try_into()
                .map_err(|_| FriendCodeError::InvalidLength)?,
        ))
    }

    /// Produces the prefix followed by exactly 71 unpadded Base64URL characters.
    pub fn encode(&self) -> String {
        format!(
            "{PERMANENT_CODE_PREFIX}{}",
            BASE64URL_NOPAD.encode(&self.binary())
        )
    }

    /// Reads exact ASCII standard text with no retired format or normalization fallback.
    pub fn parse(input: &str) -> Result<Self, FriendCodeError> {
        if !input.is_ascii() {
            return Err(FriendCodeError::InvalidEncoding);
        }
        if input.len() != PERMANENT_CODE_TEXT_BYTES {
            return Err(FriendCodeError::InvalidLength);
        }
        let body = input
            .strip_prefix(PERMANENT_CODE_PREFIX)
            .ok_or(FriendCodeError::InvalidPrefix)?;
        let binary = BASE64URL_NOPAD
            .decode(body.as_bytes())
            .map_err(|_| FriendCodeError::InvalidEncoding)?;
        if BASE64URL_NOPAD.encode(&binary) != body {
            return Err(FriendCodeError::InvalidEncoding);
        }
        Self::from_binary(&binary)
    }
}

fn checksum(input: impl Iterator<Item = u8>) -> [u8; 4] {
    let input = zeroize::Zeroizing::new(input.collect::<Vec<_>>());
    let hash = blake3::derive_key(CHECKSUM_CONTEXT, &input);
    let mut checksum = [0; 4];
    for (target, value) in checksum.iter_mut().zip(hash) {
        *target = value;
    }
    checksum
}

/// Typed permanent-code parse failures; none imply a valid account identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FriendCodeError {
    /// The fixed binary or visible text length is incorrect.
    #[error("permanent lookup code has invalid length")]
    InvalidLength,
    /// The standard text prefix is absent.
    #[error("permanent lookup code prefix is invalid")]
    InvalidPrefix,
    /// ASCII/Base64URL encoding is malformed or noncanonical.
    #[error("permanent lookup code encoding is invalid")]
    InvalidEncoding,
    /// The fixed binary family discriminator is not supported.
    #[error("permanent lookup code family is unsupported")]
    UnsupportedFamily,
    /// The published checksum does not match the publisher/secret binding.
    #[error("permanent lookup code checksum does not match")]
    ChecksumMismatch,
}

#[cfg(test)]
mod tests {
    //! Fixed-length and tamper-rejection vectors; no network resolution occurs.
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn debug_never_exposes_lookup_identity_or_secret() {
        let code = FriendCode::new([3; 32], [7; 16]);
        assert_eq!(format!("{code:?}"), "FriendCode([REDACTED])");
        assert!(!format!("{code:?}").contains(&code.encode()));
    }

    #[test]
    fn exact_standard_layout_and_roundtrip() {
        let code = FriendCode::new([3; 32], [7; 16]);
        let binary = code.binary();
        assert_eq!(binary.len(), 53);
        assert_eq!(binary[0], 1);
        assert_eq!(&binary[1..33], &[3; 32]);
        assert_eq!(&binary[33..49], &[7; 16]);
        let text = code.encode();
        assert_eq!(text.len(), 80);
        assert!(FriendCode::parse(&text).unwrap() == code);
        assert_eq!(
            &binary[49..],
            &blake3::derive_key(CHECKSUM_CONTEXT, &binary[..49])[..4]
        );
    }

    #[test]
    fn tamper_and_nonstandard_encoding_are_rejected() {
        let code = FriendCode::new([1; 32], [2; 16]);
        let mut binary = code.binary();
        binary[40] ^= 1;
        assert!(matches!(
            FriendCode::from_binary(&binary),
            Err(FriendCodeError::ChecksumMismatch)
        ));
        assert!(FriendCode::parse(&(code.encode() + "=")).is_err());
        assert!(FriendCode::parse(&code.encode().replace("yapcode1:", "yapcode2:")).is_err());
    }
}
