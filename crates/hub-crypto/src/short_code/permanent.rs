//! The lookup code's key material: a 16-byte fingerprint of the publisher
//! key and the code secret (see the `short_code` module doc, "The lookup
//! code"). Text parsing is the core codec's (`hub_core::friend_code`).

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::{
    CodeSubject, PERMANENT_FINGERPRINT_CONTEXT, PERMANENT_SEAL_CONTEXT, PERMANENT_SIGN_CONTEXT,
    PUBLIC_KEY_BYTES, SHORT_CODE_SECRET_BYTES, ShortCodeError, ShortCodeSecret,
};
use hub_core::{
    friend_code::{FriendCode, PERMANENT_CODE_BINARY_BYTES},
    wire::Ed25519PublicKey,
};
use zeroize::Zeroizing;

/// A lookup code: the fingerprint that names, seals and binds its ticket.
/// Its `Debug` hides it: a code is a bearer read-secret.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PermanentCode {
    fingerprint: [u8; PERMANENT_CODE_BINARY_BYTES],
}

impl PermanentCode {
    /// The code `publisher` makes with `secret` for `subject`: the first 16 bytes of
    /// BLAKE3 `derive_key("yappers.code.v1.fingerprint", publisher || secret || subject)`.
    #[must_use]
    pub fn bind(
        publisher: &Ed25519PublicKey,
        secret: &ShortCodeSecret,
        subject: CodeSubject,
    ) -> Self {
        let mut input =
            Zeroizing::new([0_u8; PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES + CodeSubject::BYTES]);
        for (target, value) in input.iter_mut().zip(
            publisher
                .as_bytes()
                .iter()
                .chain(secret.iter())
                .chain(subject.to_bytes().iter()),
        ) {
            *target = *value;
        }
        let hash = Zeroizing::new(blake3::derive_key(
            PERMANENT_FINGERPRINT_CONTEXT,
            &input[..],
        ));
        let mut fingerprint = [0_u8; PERMANENT_CODE_BINARY_BYTES];
        for (target, value) in fingerprint.iter_mut().zip(hash.iter()) {
            *target = *value;
        }
        Self { fingerprint }
    }

    /// The code a parsed fingerprint names.
    #[must_use]
    pub const fn from_fingerprint(fingerprint: [u8; PERMANENT_CODE_BINARY_BYTES]) -> Self {
        Self { fingerprint }
    }

    /// The fingerprint: a bearer read-secret, never log it.
    #[must_use]
    pub const fn fingerprint(&self) -> &[u8; PERMANENT_CODE_BINARY_BYTES] {
        &self.fingerprint
    }

    /// The code text, `YAPPERS:` and 26 base32 characters.
    #[must_use]
    pub fn encode(&self) -> String {
        FriendCode::new(self.fingerprint).encode()
    }

    /// Reads the code text or its link spelling (see `hub_core::friend_code`).
    pub fn parse(input: &str) -> Result<Self, ShortCodeError> {
        let code = FriendCode::parse(input).map_err(|error| match error {
            hub_core::friend_code::FriendCodeError::Unsupported => ShortCodeError::Unsupported,
            _ => ShortCodeError::Malformed,
        })?;
        Ok(Self {
            fingerprint: *code.fingerprint(),
        })
    }

    /// Whether `input` is spelled as a lookup code, valid or not.
    #[must_use]
    pub fn is_code_text(input: &str) -> bool {
        FriendCode::is_code_text(input)
    }

    /// Record `index`'s Ed25519 signing seed: its public key is where the
    /// record lives.
    #[must_use]
    pub fn record_seed(&self, index: u8) -> Zeroizing<[u8; 32]> {
        let mut input = Zeroizing::new([0_u8; PERMANENT_CODE_BINARY_BYTES + 1]);
        for (target, value) in input
            .iter_mut()
            .zip(self.fingerprint.iter().chain(std::iter::once(&index)))
        {
            *target = *value;
        }
        Zeroizing::new(blake3::derive_key(PERMANENT_SIGN_CONTEXT, &input[..]))
    }

    pub(super) fn seal_key(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(blake3::derive_key(
            PERMANENT_SEAL_CONTEXT,
            &self.fingerprint,
        ))
    }
}

impl std::fmt::Debug for PermanentCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PermanentCode")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    //! Fingerprint and derivation vectors, independently computed.
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn fingerprint_text_and_record_seed_vectors() {
        let code = PermanentCode::bind(
            &Ed25519PublicKey::from_bytes([0x22; 32]),
            &[0x11; 16],
            CodeSubject::None,
        );
        // Independently computed with Python BLAKE3 derive_key and base64.b32encode.
        assert_eq!(code.encode(), "YAPPERS:RJJDFBPJIJVAQQV5ZQ22MMAH2E");
        assert_eq!(
            data_encoding::HEXLOWER.encode(code.record_seed(7).as_ref()),
            "228ce71b14028481f1866e905bf24f6865e608f251166e621d82f0339f83cad1"
        );
        assert_eq!(
            data_encoding::HEXLOWER.encode(code.seal_key().as_ref()),
            "587ab0bd968802082bfd19f09f241e1e04d040d3580d594ae740790d68730ed7"
        );
        assert_eq!(PermanentCode::parse(&code.encode()), Ok(code));
        assert!(!format!("{code:?}").contains("HRGRGG"));
    }

    #[test]
    fn another_key_or_secret_makes_another_code() {
        let publisher = Ed25519PublicKey::from_bytes([0x22; 32]);
        let code = PermanentCode::bind(&publisher, &[0x11; 16], CodeSubject::None);
        assert_ne!(
            PermanentCode::bind(&publisher, &[0x12; 16], CodeSubject::None),
            code
        );
        assert_ne!(
            PermanentCode::bind(
                &Ed25519PublicKey::from_bytes([0x23; 32]),
                &[0x11; 16],
                CodeSubject::None
            ),
            code
        );
    }
}
