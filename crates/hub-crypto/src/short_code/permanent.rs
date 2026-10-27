//! Permanent lookup key material delegates all text/binary parsing to the core codec.
//! Existing lookup record/signing/sealing derivation inputs and labels are unchanged.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::{
    PERMANENT_SEAL_CONTEXT, PERMANENT_SIGN_CONTEXT, PUBLIC_KEY_BYTES, SHORT_CODE_SECRET_BYTES,
    ShortCodeError, ShortCodeSecret,
};
use hub_core::{
    friend_code::{FriendCode, FriendCodeError},
    wire::Ed25519PublicKey,
};
use zeroize::Zeroizing;

/// Publisher-bound permanent lookup key material, with secret-redacted Debug output.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PermanentCode {
    pub(super) publisher: Ed25519PublicKey,
    pub(super) secret: ShortCodeSecret,
}
impl PermanentCode {
    /// Wraps existing lookup key material; this does not validate a discovery payload.
    #[must_use]
    pub const fn new(publisher: Ed25519PublicKey, secret: ShortCodeSecret) -> Self {
        Self { publisher, secret }
    }
    /// Public key that must authenticate every opened lookup ticket.
    #[must_use]
    pub const fn publisher(&self) -> Ed25519PublicKey {
        self.publisher
    }

    /// Encodes the standard 53-byte, 80-character reference using the sole core codec.
    #[must_use]
    pub fn encode(&self) -> String {
        FriendCode::new(self.publisher.into_bytes(), self.secret).encode()
    }
    /// Parses exact standard text with typed future-family refusal and no normalization.
    pub fn parse(input: &str) -> Result<Self, ShortCodeError> {
        let code = FriendCode::parse(input).map_err(|error| match error {
            FriendCodeError::UnsupportedFamily => ShortCodeError::UnsupportedCodeFamily,
            _ => ShortCodeError::Malformed,
        })?;
        Ok(Self::new(
            Ed25519PublicKey::from_bytes(*code.publisher()),
            *code.secret(),
        ))
    }

    /// Existing per-record lookup signing seed; the visible code framing does not change it.
    #[must_use]
    pub fn record_seed(&self, index: u8) -> Zeroizing<[u8; 32]> {
        let mut input = self.key_input();
        input.push(index);
        Zeroizing::new(blake3::derive_key(PERMANENT_SIGN_CONTEXT, &input))
    }
    pub(super) fn seal_key(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(blake3::derive_key(
            PERMANENT_SEAL_CONTEXT,
            &self.key_input(),
        ))
    }
    fn key_input(&self) -> Zeroizing<Vec<u8>> {
        let mut input = Zeroizing::new(Vec::with_capacity(
            PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES + 1,
        ));
        input.extend_from_slice(self.publisher.as_bytes());
        input.extend_from_slice(&self.secret);
        input
    }
}
impl std::fmt::Debug for PermanentCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PermanentCode")
            .field("publisher", &self.publisher)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    //! Scalar visible-code and unchanged lookup-derivation vectors.
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    #[test]
    fn text_uses_the_core_family_and_existing_lookup_signing_input() {
        let code = PermanentCode::new(Ed25519PublicKey::from_bytes([0x22; 32]), [0x11; 16]);
        let expected = FriendCode::new([0x22; 32], [0x11; 16]);
        assert_eq!(code.encode(), expected.encode());
        assert_eq!(code.encode().len(), 80);
        // Independently computed from publisher || secret || index with Python BLAKE3.
        assert_eq!(
            data_encoding::HEXLOWER.encode(code.record_seed(7).as_ref()),
            "e226eb3ac31d763880d8c29ea75825c4d18a97893eec58754af37519c40868b3"
        );
    }
    #[test]
    fn a_future_family_is_typed_unsupported_and_a_retired_binary_is_not_read() {
        let code = FriendCode::new([0x22; 32], [0x11; 16]);
        let mut future = code.binary();
        future[0] = 2;
        let text = format!(
            "{}{}",
            hub_core::friend_code::PERMANENT_CODE_PREFIX,
            data_encoding::BASE64URL_NOPAD.encode(&future)
        );
        assert_eq!(
            PermanentCode::parse(&text),
            Err(ShortCodeError::UnsupportedCodeFamily)
        );
        let material = [vec![0x22; 32], vec![0x11; 16]].concat();
        let hash = blake3::derive_key("hub.permanent-code.v1.checksum", &material);
        let retired = [material, hash[..4].to_vec()].concat();
        let text = format!(
            "{}{}",
            hub_core::friend_code::PERMANENT_CODE_PREFIX,
            data_encoding::BASE64URL_NOPAD.encode(&retired)
        );
        assert_eq!(PermanentCode::parse(&text), Err(ShortCodeError::Malformed));
    }
}
