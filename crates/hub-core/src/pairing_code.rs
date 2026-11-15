//! Strict text codec for canonical pairing codes: `hubpair:` offers and `hubjoin:` invitations.

use std::sync::OnceLock;

use data_encoding::{DecodeKind, Encoding, Specification};

use crate::{
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body, encode_canonical_body},
    limits::{
        PAIRING_INVITATION_BYTES, PAIRING_QR_PAYLOAD_BYTES, PAIRING_QR_VISIBLE_CHARS,
    },
    pairing::{PairingInvitation, PairingQrPayload},
};

pub const PAIRING_QR_PREFIX: &str = "hubpair:";
pub const PAIRING_INVITATION_PREFIX: &str = "hubjoin:";

const ZBASE32_ALPHABET: &str = "ybndrfg8ejkmcpqxot1uwisza345h769";

/// One pairing text code, dispatched on its prefix so a host can say "wrong kind of code".
#[derive(PartialEq, Eq)]
pub enum PairingCode {
    Offer(PairingQrPayload),
    Invitation(PairingInvitation),
}

impl std::fmt::Debug for PairingCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Offer(_) => formatter.write_str("PairingCode::Offer([REDACTED])"),
            Self::Invitation(_) => formatter.write_str("PairingCode::Invitation([REDACTED])"),
        }
    }
}

pub fn encode_pairing_qr(payload: &PairingQrPayload) -> Result<String, PairingCodeError> {
    encode_pairing_text(PAIRING_QR_PREFIX, PAIRING_QR_PAYLOAD_BYTES, payload)
}

pub fn decode_pairing_qr(input: &str) -> Result<PairingQrPayload, PairingCodeError> {
    decode_pairing_text(PAIRING_QR_PREFIX, PAIRING_QR_PAYLOAD_BYTES, input)
}

pub fn encode_pairing_invitation(
    invitation: &PairingInvitation,
) -> Result<String, PairingCodeError> {
    encode_pairing_text(
        PAIRING_INVITATION_PREFIX,
        PAIRING_INVITATION_BYTES,
        invitation,
    )
}

pub fn decode_pairing_invitation(input: &str) -> Result<PairingInvitation, PairingCodeError> {
    decode_pairing_text(
        PAIRING_INVITATION_PREFIX,
        PAIRING_INVITATION_BYTES,
        input,
    )
}

/// Decodes either kind by its prefix. A text with neither prefix is an invalid prefix; each
/// kind's own payload rules still apply.
pub fn decode_pairing_code(input: &str) -> Result<PairingCode, PairingCodeError> {
    if !input.is_ascii() {
        return Err(PairingCodeError::NonAscii);
    }
    if input.len() > PAIRING_QR_VISIBLE_CHARS {
        return Err(PairingCodeError::InputTooLong);
    }
    if input.starts_with(PAIRING_QR_PREFIX) {
        decode_pairing_qr(input).map(PairingCode::Offer)
    } else if input.starts_with(PAIRING_INVITATION_PREFIX) {
        decode_pairing_invitation(input).map(PairingCode::Invitation)
    } else {
        Err(PairingCodeError::InvalidPrefix)
    }
}

fn encode_pairing_text<T: CanonicalBody>(
    prefix: &'static str,
    max_payload: usize,
    payload: &T,
) -> Result<String, PairingCodeError> {
    payload
        .validate_shape()
        .map_err(|_| PairingCodeError::InvalidPayload)?;
    let canonical = encode_canonical_body(payload).map_err(|_| PairingCodeError::InvalidPayload)?;
    if canonical.len() > max_payload {
        return Err(PairingCodeError::InvalidPayload);
    }

    let body = zbase32().encode(&canonical);
    let visible_len = prefix.len() + body.len();
    if visible_len > PAIRING_QR_VISIBLE_CHARS {
        return Err(PairingCodeError::InputTooLong);
    }

    let mut text = String::with_capacity(visible_len);
    text.push_str(prefix);
    text.push_str(&body);
    Ok(text)
}

fn decode_pairing_text<T: CanonicalBody>(
    prefix: &'static str,
    max_payload: usize,
    input: &str,
) -> Result<T, PairingCodeError> {
    if !input.is_ascii() {
        return Err(PairingCodeError::NonAscii);
    }
    if input.len() > PAIRING_QR_VISIBLE_CHARS {
        return Err(PairingCodeError::InputTooLong);
    }

    let body = input
        .strip_prefix(prefix)
        .ok_or(PairingCodeError::InvalidPrefix)?;
    let canonical = zbase32()
        .decode(body.as_bytes())
        .map_err(|error| match error.kind {
            DecodeKind::Symbol => PairingCodeError::InvalidAlphabet,
            DecodeKind::Length | DecodeKind::Trailing | DecodeKind::Padding => {
                PairingCodeError::NonCanonicalEncoding
            }
        })?;
    if canonical.len() > max_payload {
        return Err(PairingCodeError::InvalidPayload);
    }
    if zbase32().encode(&canonical) != body {
        return Err(PairingCodeError::NonCanonicalEncoding);
    }

    let payload = decode_canonical_body::<T>(&canonical).map_err(|error| match error {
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
    #[error("pairing code text must contain only ASCII characters")]
    NonAscii,
    #[error("pairing code text exceeds the visible character limit")]
    InputTooLong,
    #[error("pairing code prefix is invalid")]
    InvalidPrefix,
    #[error("pairing code body contains an invalid z-base-32 character")]
    InvalidAlphabet,
    #[error("pairing code body uses a non-canonical z-base-32 encoding")]
    NonCanonicalEncoding,
    #[error("pairing code payload is oversized or invalid")]
    InvalidPayload,
    /// The payload names a kind or holds a critical field this build does not know: a newer
    /// version of the app made the code.
    #[error("pairing code was made by a newer version of the app")]
    Unsupported,
}
