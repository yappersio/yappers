//! Strict text codec for canonical pairing QR payloads.

use std::sync::OnceLock;

use data_encoding::{DecodeKind, Encoding, Specification};

use crate::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    limits::{PAIRING_QR_PAYLOAD_BYTES, PAIRING_QR_VISIBLE_CHARS},
    pairing::PairingQrPayload,
};

pub const PAIRING_QR_PREFIX: &str = "hubpair:";

const ZBASE32_ALPHABET: &str = "ybndrfg8ejkmcpqxot1uwisza345h769";

pub fn encode_pairing_qr(payload: &PairingQrPayload) -> Result<String, PairingCodeError> {
    payload
        .validate_shape()
        .map_err(|_| PairingCodeError::InvalidPayload)?;
    let canonical = encode_canonical_body(payload).map_err(|_| PairingCodeError::InvalidPayload)?;
    if canonical.len() > PAIRING_QR_PAYLOAD_BYTES {
        return Err(PairingCodeError::InvalidPayload);
    }

    let body = zbase32().encode(&canonical);
    let visible_len = PAIRING_QR_PREFIX.len() + body.len();
    if visible_len > PAIRING_QR_VISIBLE_CHARS {
        return Err(PairingCodeError::InputTooLong);
    }

    let mut text = String::with_capacity(visible_len);
    text.push_str(PAIRING_QR_PREFIX);
    text.push_str(&body);
    Ok(text)
}

pub fn decode_pairing_qr(input: &str) -> Result<PairingQrPayload, PairingCodeError> {
    if !input.is_ascii() {
        return Err(PairingCodeError::NonAscii);
    }
    if input.len() > PAIRING_QR_VISIBLE_CHARS {
        return Err(PairingCodeError::InputTooLong);
    }

    let body = input
        .strip_prefix(PAIRING_QR_PREFIX)
        .ok_or(PairingCodeError::InvalidPrefix)?;
    let canonical = zbase32()
        .decode(body.as_bytes())
        .map_err(|error| match error.kind {
            DecodeKind::Symbol => PairingCodeError::InvalidAlphabet,
            DecodeKind::Length | DecodeKind::Trailing | DecodeKind::Padding => {
                PairingCodeError::NonCanonicalEncoding
            }
        })?;
    if canonical.len() > PAIRING_QR_PAYLOAD_BYTES {
        return Err(PairingCodeError::InvalidPayload);
    }
    if zbase32().encode(&canonical) != body {
        return Err(PairingCodeError::NonCanonicalEncoding);
    }

    let payload =
        decode_canonical_body::<PairingQrPayload>(&canonical).map_err(|error| match error {
            CanonicalWireError::Unknown(_) => PairingCodeError::Unsupported,
            _ => PairingCodeError::InvalidPayload,
        })?;
    payload
        .validate_shape()
        .map_err(|_| PairingCodeError::InvalidPayload)?;
    Ok(payload)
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
pub enum PairingCodeError {
    #[error("pairing QR text must contain only ASCII characters")]
    NonAscii,
    #[error("pairing QR text exceeds the visible character limit")]
    InputTooLong,
    #[error("pairing QR prefix is invalid")]
    InvalidPrefix,
    #[error("pairing QR body contains an invalid z-base-32 character")]
    InvalidAlphabet,
    #[error("pairing QR body uses a non-canonical z-base-32 encoding")]
    NonCanonicalEncoding,
    #[error("pairing QR payload is oversized or invalid")]
    InvalidPayload,
    /// The payload names a kind or holds a critical field this build does not know: a newer
    /// version of the app made the code.
    #[error("pairing QR code was made by a newer version of the app")]
    Unsupported,
}
