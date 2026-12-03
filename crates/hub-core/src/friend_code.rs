//! The shareable lookup code: `YAPPERS:` and 26 uppercase base32 characters.
//!
//! One format stands for a permanent friend code, a Space join code and a
//! Space invite code. Its 16 bytes are the code's fingerprint: the first 16
//! bytes of BLAKE3 `derive_key("yappers.code.v1.fingerprint", publisher ||
//! secret)`, computed by `hub_crypto::PermanentCode::bind`. The fingerprint is
//! the lookup secret (record addresses and the seal key derive from it) and
//! the commitment to the publisher key and secret the sealed ticket carries.
//!
//! The text is the prefix [`PERMANENT_CODE_PREFIX`] followed by RFC 4648
//! base32 (`A-Z`, `2-7`), uppercase, unpadded, exactly 26 characters, 34 in
//! all: one line in any messenger, and QR alphanumeric mode. The link
//! spelling `https://yappers.io/#<26>` carries the same fingerprint in the URL
//! fragment only, so no server ever receives it. Parsing is forgiving about
//! case and whitespace and strict about everything else: no checksum (a
//! corrupted code names no record), the fixed length catches a cut or padded
//! paste, and the unused trailing bits must be zero.
//!
//! This codec has no network side effects and grants no account authority.
//! The fingerprint is never formatted through Debug; root-signed discovery
//! records must still be verified after resolving the reference (I27).

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use data_encoding::BASE32_NOPAD;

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

/// What the code text starts with; the prefix is the format's version.
pub const PERMANENT_CODE_PREFIX: &str = "YAPPERS:";
/// The link spelling's prefix: the fingerprint follows in the URL fragment.
pub const PERMANENT_CODE_LINK_PREFIX: &str = "https://yappers.io/#";
/// The fingerprint's length.
pub const PERMANENT_CODE_BINARY_BYTES: usize = 16;
/// The base32 body's length.
pub const PERMANENT_CODE_BODY_CHARS: usize = 26;
/// The complete code text, prefix included.
pub const PERMANENT_CODE_TEXT_BYTES: usize =
    PERMANENT_CODE_PREFIX.len() + PERMANENT_CODE_BODY_CHARS;
/// The longest input [`FriendCode::parse`] looks at, whitespace included.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const PERMANENT_CODE_MAX_INPUT_CHARS: usize = 128;

/// A lookup code's fingerprint, kept until its publisher rotates it.
#[derive(Clone, PartialEq, Eq, Hash, zeroize::Zeroize, zeroize::ZeroizeOnDrop)]
pub struct FriendCode {
    fingerprint: [u8; PERMANENT_CODE_BINARY_BYTES],
}

impl std::fmt::Debug for FriendCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FriendCode([REDACTED])")
    }
}

impl FriendCode {
    /// Wraps a fingerprint without asserting any authority.
    pub const fn new(fingerprint: [u8; PERMANENT_CODE_BINARY_BYTES]) -> Self {
        Self { fingerprint }
    }

    /// The fingerprint: a bearer read-secret, never log it.
    pub const fn fingerprint(&self) -> &[u8; PERMANENT_CODE_BINARY_BYTES] {
        &self.fingerprint
    }

    /// The code text: the prefix and 26 uppercase base32 characters.
    pub fn encode(&self) -> String {
        format!(
            "{PERMANENT_CODE_PREFIX}{}",
            BASE32_NOPAD.encode(&self.fingerprint)
        )
    }

    /// The link spelling, `https://yappers.io/#` and the same 26 characters.
    pub fn link(&self) -> String {
        format!(
            "{PERMANENT_CODE_LINK_PREFIX}{}",
            BASE32_NOPAD.encode(&self.fingerprint)
        )
    }

    /// Whether `input` is spelled as a code or a code link, valid or not:
    /// the text a resolver reads as this format rather than a short code.
    pub fn is_code_text(input: &str) -> bool {
        spelling(input).is_some()
    }

    /// Reads the code text or its link spelling, in any letter case, with
    /// whitespace anywhere ignored; anything else is refused.
    pub fn parse(input: &str) -> Result<Self, FriendCodeError> {
        if input.len() > PERMANENT_CODE_MAX_INPUT_CHARS {
            return Err(FriendCodeError::InvalidLength);
        }
        if !input.is_ascii() {
            return Err(FriendCodeError::InvalidEncoding);
        }
        let body = match spelling(input).ok_or(FriendCodeError::InvalidPrefix)? {
            Spelling::Current(body) => body,
            Spelling::Newer => return Err(FriendCodeError::Unsupported),
        };
        if body.len() != PERMANENT_CODE_BODY_CHARS {
            return Err(FriendCodeError::InvalidLength);
        }
        let mut fingerprint = [0_u8; PERMANENT_CODE_BINARY_BYTES];
        let written = BASE32_NOPAD
            .decode_mut(body.as_bytes(), &mut fingerprint)
            .map_err(|_| FriendCodeError::InvalidEncoding)?;
        if written != PERMANENT_CODE_BINARY_BYTES || BASE32_NOPAD.encode(&fingerprint) != body {
            return Err(FriendCodeError::InvalidEncoding);
        }
        Ok(Self::new(fingerprint))
    }
}

/// How the text spells a code.
enum Spelling {
    /// This format: the uppercased body after the code or link prefix.
    Current(String),
    /// A later format, whose prefix names its version: `YAPPERS2:` and the like.
    Newer,
}

/// The text's spelling, whitespace dropped; `None` when no code prefix
/// leads, or for the app's own `yappers://` open-intent scheme.
fn spelling(input: &str) -> Option<Spelling> {
    let compact: String = input
        .chars()
        .filter(|character| !character.is_whitespace())
        .map(|character| character.to_ascii_uppercase())
        .collect();
    if compact.starts_with("YAPPERS://") {
        return None;
    }
    let current = [
        PERMANENT_CODE_PREFIX,
        PERMANENT_CODE_LINK_PREFIX,
        "HTTP://YAPPERS.IO/#",
        "YAPPERS.IO/#",
    ]
    .iter()
    .find_map(|prefix| {
        compact
            .strip_prefix(prefix.to_ascii_uppercase().as_str())
            .map(str::to_owned)
    });
    if let Some(body) = current {
        return Some(Spelling::Current(body));
    }
    let (version, _) = compact.strip_prefix("YAPPERS")?.split_once(':')?;
    ((1..=3).contains(&version.len()) && version.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then_some(Spelling::Newer)
}

/// Typed code parse failures; none imply a valid account identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FriendCodeError {
    /// The body is not 26 characters, or the input is too long to be a code.
    #[error("the code has an invalid length")]
    InvalidLength,
    /// Neither the code prefix nor the link prefix leads the text.
    #[error("the code prefix is invalid")]
    InvalidPrefix,
    /// A character outside base32, or nonzero unused trailing bits.
    #[error("the code encoding is invalid")]
    InvalidEncoding,
    /// A later code format, whose prefix names a newer version: a newer
    /// version of the app made it.
    #[error("the code was made by a newer version of the app")]
    Unsupported,
}

#[cfg(test)]
mod tests {
    //! Fixed-length and spelling vectors; no network resolution occurs.
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn debug_never_exposes_the_fingerprint() {
        let code = FriendCode::new([7; 16]);
        assert_eq!(format!("{code:?}"), "FriendCode([REDACTED])");
    }

    #[test]
    fn exact_layout_round_trip_and_link() {
        let code = FriendCode::new([0xab; 16]);
        let text = code.encode();
        assert_eq!(text.len(), 34);
        assert!(text.starts_with("YAPPERS:"));
        assert_eq!(FriendCode::parse(&text).unwrap(), code);
        assert_eq!(FriendCode::parse(&code.link()).unwrap(), code);
        assert!(FriendCode::is_code_text(&code.link()));
        assert!(!FriendCode::is_code_text("4XH2K-9MQ7R"));
    }

    #[test]
    fn a_later_code_format_is_unsupported_and_a_broken_one_stays_invalid() {
        let body = FriendCode::new([0xab; 16]).encode()["YAPPERS:".len()..].to_owned();
        assert_eq!(
            FriendCode::parse(&format!("YAPPERS2:{body}")),
            Err(FriendCodeError::Unsupported)
        );
        assert!(FriendCode::is_code_text(&format!("yappers2:{body}")));
        assert_eq!(
            FriendCode::parse(&format!("YAPPERS:{body}A")),
            Err(FriendCodeError::InvalidLength)
        );
        assert_eq!(
            FriendCode::parse(&format!("YAPPERS:{}", &body[..20])),
            Err(FriendCodeError::InvalidLength)
        );
        assert_eq!(
            FriendCode::parse(&format!("YAPPERS:{body}{body}=")),
            Err(FriendCodeError::InvalidLength)
        );
        assert_eq!(
            FriendCode::parse(&format!("YAPPERSXXXX:{body}")),
            Err(FriendCodeError::InvalidPrefix)
        );
        assert_eq!(
            FriendCode::parse(&format!("yappers://{body}")),
            Err(FriendCodeError::InvalidPrefix)
        );
    }
}
