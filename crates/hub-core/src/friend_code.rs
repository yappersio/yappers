//! Human-safe V1 friend-code text and binary codec.

use std::{fmt, str::FromStr, sync::OnceLock};

use data_encoding::{DecodeKind, Encoding, Specification};

use crate::{
    limits::{
        FRIEND_CODE_BINARY_BYTES, FRIEND_CODE_CHECKSUM_BYTES, FRIEND_CODE_SECRET_BYTES,
        FRIEND_CODE_VISIBLE_CHARS, FRIEND_CODE_ZBASE32_CHARS,
    },
    wire::FriendSubmissionSecretV1,
};

const FRIEND_CODE_VERSION: u8 = 1;
const COMPACT_PREFIX: &[u8; 4] = b"hub1";
const DISPLAY_PREFIX: &str = "hub1-";
const ZBASE32_ALPHABET: &str = "ybndrfg8ejkmcpqxot1uwisza345h769";
const CHECKSUM_CONTEXT: &str = "hub.friend-code-checksum.v1";
const MAX_NORMALIZED_INPUT_BYTES: usize = FRIEND_CODE_VISIBLE_CHARS * 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FriendCodeV1 {
    secret: FriendSubmissionSecretV1,
}

impl FriendCodeV1 {
    #[must_use]
    pub const fn new(secret: FriendSubmissionSecretV1) -> Self {
        Self { secret }
    }

    #[must_use]
    pub const fn secret(self) -> FriendSubmissionSecretV1 {
        self.secret
    }

    #[must_use]
    pub fn binary(self) -> [u8; FRIEND_CODE_BINARY_BYTES] {
        let mut binary = [0_u8; FRIEND_CODE_BINARY_BYTES];
        binary[0] = FRIEND_CODE_VERSION;
        binary[1..1 + FRIEND_CODE_SECRET_BYTES].copy_from_slice(self.secret.as_bytes());
        binary[1 + FRIEND_CODE_SECRET_BYTES..]
            .copy_from_slice(&checksum(FRIEND_CODE_VERSION, self.secret.as_bytes()));
        binary
    }

    pub fn from_binary(binary: &[u8]) -> Result<Self, FriendCodeError> {
        if binary.len() != FRIEND_CODE_BINARY_BYTES {
            return Err(FriendCodeError::InvalidBinaryLength {
                actual: binary.len(),
            });
        }
        if binary[0] != FRIEND_CODE_VERSION {
            return Err(FriendCodeError::UnsupportedVersion(binary[0]));
        }

        let mut secret = [0_u8; FRIEND_CODE_SECRET_BYTES];
        secret.copy_from_slice(&binary[1..1 + FRIEND_CODE_SECRET_BYTES]);
        let expected = checksum(FRIEND_CODE_VERSION, &secret);
        if binary[1 + FRIEND_CODE_SECRET_BYTES..] != expected {
            return Err(FriendCodeError::ChecksumMismatch);
        }
        Ok(Self::new(FriendSubmissionSecretV1::from_bytes(secret)))
    }

    #[must_use]
    pub fn encode(self) -> String {
        let payload = zbase32().encode(&self.binary());
        debug_assert_eq!(payload.len(), FRIEND_CODE_ZBASE32_CHARS);

        let mut visible = String::with_capacity(FRIEND_CODE_VISIBLE_CHARS);
        visible.push_str(DISPLAY_PREFIX);
        for (index, chunk) in payload.as_bytes().chunks(4).enumerate() {
            if index > 0 {
                visible.push('-');
            }
            visible.push_str(std::str::from_utf8(chunk).expect("z-base-32 alphabet is ASCII"));
        }
        debug_assert_eq!(visible.len(), FRIEND_CODE_VISIBLE_CHARS);
        visible
    }

    pub fn parse(input: &str) -> Result<Self, FriendCodeError> {
        if input.len() > MAX_NORMALIZED_INPUT_BYTES {
            return Err(FriendCodeError::InputTooLong);
        }
        if !input.is_ascii() {
            return Err(FriendCodeError::NonAscii);
        }

        let mut compact = Vec::with_capacity(COMPACT_PREFIX.len() + FRIEND_CODE_ZBASE32_CHARS);
        for byte in input.bytes() {
            if byte == b' ' || byte == b'-' {
                continue;
            }
            if compact.len() == COMPACT_PREFIX.len() + FRIEND_CODE_ZBASE32_CHARS {
                return Err(FriendCodeError::InvalidTextLength {
                    actual: compact.len() + 1,
                });
            }
            compact.push(byte.to_ascii_lowercase());
        }

        let expected_len = COMPACT_PREFIX.len() + FRIEND_CODE_ZBASE32_CHARS;
        if compact.len() != expected_len {
            return Err(FriendCodeError::InvalidTextLength {
                actual: compact.len(),
            });
        }
        if &compact[..COMPACT_PREFIX.len()] != COMPACT_PREFIX {
            return Err(FriendCodeError::InvalidPrefix);
        }

        let payload = &compact[COMPACT_PREFIX.len()..];
        let binary = zbase32()
            .decode(payload)
            .map_err(|error| match error.kind {
                DecodeKind::Trailing => FriendCodeError::NonCanonicalEncoding,
                _ => FriendCodeError::InvalidAlphabet,
            })?;
        if binary.len() != FRIEND_CODE_BINARY_BYTES {
            return Err(FriendCodeError::InvalidBinaryLength {
                actual: binary.len(),
            });
        }
        if zbase32().encode(&binary).as_bytes() != payload {
            return Err(FriendCodeError::NonCanonicalEncoding);
        }
        Self::from_binary(&binary)
    }
}

impl fmt::Display for FriendCodeV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.encode())
    }
}

impl FromStr for FriendCodeV1 {
    type Err = FriendCodeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

fn checksum(
    version: u8,
    secret: &[u8; FRIEND_CODE_SECRET_BYTES],
) -> [u8; FRIEND_CODE_CHECKSUM_BYTES] {
    let mut input = [0_u8; 1 + FRIEND_CODE_SECRET_BYTES];
    input[0] = version;
    input[1..].copy_from_slice(secret);
    let derived = blake3::derive_key(CHECKSUM_CONTEXT, &input);
    [derived[0], derived[1]]
}

fn zbase32() -> &'static Encoding {
    static ENCODING: OnceLock<Encoding> = OnceLock::new();
    ENCODING.get_or_init(|| {
        let mut specification = Specification::new();
        specification.symbols.push_str(ZBASE32_ALPHABET);
        specification.check_trailing_bits = true;
        specification
            .encoding()
            .expect("frozen z-base-32 specification is valid")
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FriendCodeError {
    #[error("friend-code input exceeds normalization scan limit")]
    InputTooLong,
    #[error("friend code must contain only ASCII characters")]
    NonAscii,
    #[error("friend-code text length is invalid after normalization: {actual}")]
    InvalidTextLength { actual: usize },
    #[error("friend-code prefix is invalid")]
    InvalidPrefix,
    #[error("friend code contains a non-z-base-32 character")]
    InvalidAlphabet,
    #[error("friend code uses a non-canonical z-base-32 encoding")]
    NonCanonicalEncoding,
    #[error("friend-code binary length is invalid: {actual}")]
    InvalidBinaryLength { actual: usize },
    #[error("friend-code version is unsupported: {0}")]
    UnsupportedVersion(u8),
    #[error("friend-code checksum does not match")]
    ChecksumMismatch,
}
