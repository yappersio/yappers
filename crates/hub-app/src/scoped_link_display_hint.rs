//! Test round 1, T8: the Space-name display hint a scoped invite or join link
//! carries, so a card showing the link can name the Space while nobody who
//! could answer a preview is reachable.
//!
//! The hint is signed by the link device's own endpoint key -- the key whose
//! id the link's [`crate::ScopedEndpointHint`] names and a preview or join
//! dials -- over a domain tag, the link's room id, the name and the hint's
//! own length-prefixed extension region. Both link codecs verify it against
//! that id as they parse, so a link whose name or extension was changed in
//! transit fails to parse, and a hint copied from another link does not
//! verify. It says only what the link device called the Space when it made
//! the link: nothing about the Space itself, which a preview or the join
//! reads from a member.
//!
//! Layout inside a link, after the endpoint hint: one presence byte (0 for
//! none, 2 for a hint with an extension region; 1 and every other value are
//! refused, and version 1 of this layout is not kept); for a hint, one byte
//! of name length (1 to [`ROOM_NAME_BYTES`]), the name's UTF-8 bytes, the
//! length-prefixed extension region ([`SCOPED_LINK_HINT_EXTENSION_BYTES`])
//! and the 64-byte Ed25519 signature over all of it.

use hub_core::{
    domains::{SignatureDomain, signature_preimage},
    ids::{IrohEndpointId, RoomId},
    limits::ROOM_NAME_BYTES,
    room::RoomName,
};
use serde::Serialize;

use crate::scoped_link_extension::{
    SCOPED_LINK_HINT_EXTENSION_BYTES, ScopedLinkExtension, ScopedLinkExtensionError, varint_len,
};

const SIGNATURE_BYTES: usize = 64;
/// Presence `2`: a hint with a signed, length-prefixed extension region.
const PRESENCE_HINT_WITH_EXTENSION: u8 = 2;

/// A link's signed Space-name display hint (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedLinkDisplayHint {
    space_name: RoomName,
    extension: ScopedLinkExtension,
    signature: [u8; SIGNATURE_BYTES],
}

impl ScopedLinkDisplayHint {
    /// The most bytes a link spends on an optional hint: the presence byte,
    /// the name length, the longest name, the extension's longest
    /// length-prefixed region and the signature.
    pub(crate) const MAX_ENCODED_BYTES: usize = 1
        + 1
        + ROOM_NAME_BYTES
        + varint_len(SCOPED_LINK_HINT_EXTENSION_BYTES)
        + SCOPED_LINK_HINT_EXTENSION_BYTES
        + SIGNATURE_BYTES;

    /// Signs `space_name` as the name of `room_id` with `secret`, the key of
    /// the endpoint the link names. `None` for an empty name, which no link
    /// carries.
    #[must_use]
    pub fn sign(secret: &iroh::SecretKey, room_id: RoomId, space_name: RoomName) -> Option<Self> {
        Self::sign_with_extension(secret, room_id, space_name, ScopedLinkExtension::default())
    }

    /// Signs `space_name` and `extension` together, so the signature covers
    /// the region (future fields such as an icon).
    #[must_use]
    pub(crate) fn sign_with_extension(
        secret: &iroh::SecretKey,
        room_id: RoomId,
        space_name: RoomName,
        extension: ScopedLinkExtension,
    ) -> Option<Self> {
        if space_name.is_empty() {
            return None;
        }
        let extension_bytes = prefixed(&extension).ok()?;
        let signature = secret
            .sign(&signed_message(room_id, &space_name, &extension_bytes))
            .to_bytes();
        Some(Self {
            space_name,
            extension,
            signature,
        })
    }

    #[must_use]
    pub fn space_name(&self) -> &str {
        self.space_name.as_str()
    }

    /// Whether the key of `endpoint_id` signed this hint for `room_id`.
    pub(crate) fn verifies(&self, room_id: RoomId, endpoint_id: IrohEndpointId) -> bool {
        let Ok(key) = iroh::PublicKey::from_bytes(endpoint_id.as_bytes()) else {
            return false;
        };
        let Ok(extension_bytes) = prefixed(&self.extension) else {
            return false;
        };
        let signature = iroh::Signature::from_bytes(&self.signature);
        key.verify(
            &signed_message(room_id, &self.space_name, &extension_bytes),
            &signature,
        )
        .is_ok()
    }

    /// Appends `hint`, or its absence, in a link's layout (see the module
    /// doc).
    pub(crate) fn encode_optional(
        hint: Option<&Self>,
        out: &mut Vec<u8>,
    ) -> Result<(), ScopedLinkDisplayHintError> {
        let Some(hint) = hint else {
            out.push(0);
            return Ok(());
        };
        let name = hint.space_name.as_str().as_bytes();
        out.push(PRESENCE_HINT_WITH_EXTENSION);
        // A `RoomName` holds at most `ROOM_NAME_BYTES` (128) bytes.
        out.push(u8::try_from(name.len()).map_err(|_| ScopedLinkDisplayHintError::Malformed)?);
        out.extend_from_slice(name);
        let mut extension = Vec::new();
        hint.extension
            .write_prefixed(&mut extension, SCOPED_LINK_HINT_EXTENSION_BYTES)
            .map_err(ScopedLinkDisplayHintError::from)?;
        out.extend_from_slice(&extension);
        out.extend_from_slice(&hint.signature);
        Ok(())
    }

    /// Decodes an optional hint from the front of `bytes`, returning it and
    /// every byte after it. Fails closed on an unknown presence byte, an
    /// empty, over-long or non-UTF-8 name, a malformed or over-long
    /// extension, or a truncated hint; the signature is the caller's to
    /// verify.
    pub(crate) fn decode_optional(
        bytes: &[u8],
    ) -> Result<(Option<Self>, &[u8]), ScopedLinkDisplayHintError> {
        let (&presence, rest) = bytes
            .split_first()
            .ok_or(ScopedLinkDisplayHintError::Malformed)?;
        match presence {
            0 => return Ok((None, rest)),
            PRESENCE_HINT_WITH_EXTENSION => {}
            _ => return Err(ScopedLinkDisplayHintError::Malformed),
        }
        let (&name_len, rest) = rest
            .split_first()
            .ok_or(ScopedLinkDisplayHintError::Malformed)?;
        let name_len = usize::from(name_len);
        if name_len == 0 || name_len > ROOM_NAME_BYTES {
            return Err(ScopedLinkDisplayHintError::Malformed);
        }
        let (name, rest) = rest
            .split_at_checked(name_len)
            .ok_or(ScopedLinkDisplayHintError::Malformed)?;
        let (extension, rest) =
            ScopedLinkExtension::read_prefixed(rest, SCOPED_LINK_HINT_EXTENSION_BYTES)
                .map_err(ScopedLinkDisplayHintError::from)?;
        let (signature, rest) = rest
            .split_at_checked(SIGNATURE_BYTES)
            .ok_or(ScopedLinkDisplayHintError::Malformed)?;
        let name = std::str::from_utf8(name).map_err(|_| ScopedLinkDisplayHintError::Malformed)?;
        let space_name =
            RoomName::new(name.to_owned()).map_err(|_| ScopedLinkDisplayHintError::Malformed)?;
        let mut signature_bytes = [0_u8; SIGNATURE_BYTES];
        signature_bytes.copy_from_slice(signature);
        Ok((
            Some(Self {
                space_name,
                extension,
                signature: signature_bytes,
            }),
            rest,
        ))
    }
}

fn prefixed(extension: &ScopedLinkExtension) -> Result<Vec<u8>, ScopedLinkExtensionError> {
    let mut encoded = Vec::new();
    extension.write_prefixed(&mut encoded, SCOPED_LINK_HINT_EXTENSION_BYTES)?;
    Ok(encoded)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScopedLinkDisplayHintError {
    Malformed,
    UnknownCritical(u16),
}

impl From<ScopedLinkExtensionError> for ScopedLinkDisplayHintError {
    fn from(error: ScopedLinkExtensionError) -> Self {
        match error {
            ScopedLinkExtensionError::UnknownCritical(field) => Self::UnknownCritical(field),
            ScopedLinkExtensionError::Malformed | ScopedLinkExtensionError::TooLarge => {
                Self::Malformed
            }
        }
    }
}

#[derive(Serialize)]
struct HintBody<'a> {
    room_id: RoomId,
    space_name: &'a str,
    extension: &'a [u8],
}

/// What a hint's signature covers: the house transcript over the canonical
/// room id, name and length-prefixed extension body.
fn signed_message(room_id: RoomId, space_name: &RoomName, extension: &[u8]) -> Vec<u8> {
    let body = postcard::to_allocvec(&HintBody {
        room_id,
        space_name: space_name.as_str(),
        extension,
    })
    .expect("a bounded Space name and extension fit their hint body");
    signature_preimage(SignatureDomain::ScopedLinkDisplayHint, &body)
        .expect("a bounded Space name and extension fit their signature transcript")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret() -> iroh::SecretKey {
        iroh::SecretKey::from_bytes(&[0x42; 32])
    }

    fn endpoint_id(secret: &iroh::SecretKey) -> IrohEndpointId {
        IrohEndpointId::from_bytes(*secret.public().as_bytes())
    }

    fn name(value: &str) -> RoomName {
        RoomName::new(value.to_owned()).unwrap()
    }

    #[test]
    fn a_signed_hint_round_trips_and_verifies_only_for_its_room_and_key() {
        let room_id = RoomId::from_bytes([0x11; 32]);
        let hint = ScopedLinkDisplayHint::sign(&secret(), room_id, name("Book club"))
            .expect("a named Space signs");
        assert_eq!(hint.space_name(), "Book club");
        assert!(hint.verifies(room_id, endpoint_id(&secret())));
        assert!(!hint.verifies(RoomId::from_bytes([0x12; 32]), endpoint_id(&secret())));
        let other = iroh::SecretKey::from_bytes(&[0x43; 32]);
        assert!(!hint.verifies(room_id, endpoint_id(&other)));

        let mut encoded = Vec::new();
        ScopedLinkDisplayHint::encode_optional(Some(&hint), &mut encoded).unwrap();
        encoded.push(0xAA);
        let (decoded, rest) =
            ScopedLinkDisplayHint::decode_optional(&encoded).expect("decode the hint");
        assert_eq!(decoded.as_ref(), Some(&hint));
        assert_eq!(rest, &[0xAA]);

        let mut absent = Vec::new();
        ScopedLinkDisplayHint::encode_optional(None, &mut absent).unwrap();
        assert_eq!(absent, [0]);
        assert_eq!(
            ScopedLinkDisplayHint::decode_optional(&absent),
            Ok((None, &[][..]))
        );
    }

    #[test]
    fn the_signature_covers_the_extension_region() {
        let room_id = RoomId::from_bytes([0x11; 32]);
        let extension = ScopedLinkExtension::with_field(2, vec![0xAA, 0xBB]);
        let hint = ScopedLinkDisplayHint::sign_with_extension(
            &secret(),
            room_id,
            name("Book club"),
            extension,
        )
        .expect("a named Space signs");
        let mut encoded = Vec::new();
        ScopedLinkDisplayHint::encode_optional(Some(&hint), &mut encoded).unwrap();
        let (decoded, _) = ScopedLinkDisplayHint::decode_optional(&encoded).unwrap();
        assert!(
            decoded
                .as_ref()
                .unwrap()
                .verifies(room_id, endpoint_id(&secret()))
        );

        // The extension value changed behind a still well-formed hint.
        let value_at = encoded
            .windows(2)
            .position(|window| window == [0xAA, 0xBB])
            .expect("the extension value");
        encoded[value_at] ^= 1;
        let (tampered, _) = ScopedLinkDisplayHint::decode_optional(&encoded).unwrap();
        assert!(!tampered.unwrap().verifies(room_id, endpoint_id(&secret())));
    }

    #[test]
    fn a_changed_name_no_longer_verifies() {
        let room_id = RoomId::from_bytes([0x11; 32]);
        let hint = ScopedLinkDisplayHint::sign(&secret(), room_id, name("Book club")).unwrap();
        let mut encoded = Vec::new();
        ScopedLinkDisplayHint::encode_optional(Some(&hint), &mut encoded).unwrap();
        // The name's first byte: 'B' becomes 'C'.
        encoded[2] = b'C';
        let (tampered, _) = ScopedLinkDisplayHint::decode_optional(&encoded).unwrap();
        let tampered = tampered.expect("still a well-formed hint");
        assert_eq!(tampered.space_name(), "Cook club");
        assert!(!tampered.verifies(room_id, endpoint_id(&secret())));
    }

    #[test]
    fn malformed_hints_do_not_decode() {
        let unnamed = ScopedLinkDisplayHint::sign(&secret(), RoomId::from_bytes([1; 32]), name(""));
        assert!(unnamed.is_none());
        let signature = [7_u8; SIGNATURE_BYTES];
        let with = |presence: u8, name: &[u8], extension: &[u8], signature: &[u8]| {
            let mut bytes = vec![presence, u8::try_from(name.len()).unwrap()];
            bytes.extend_from_slice(name);
            bytes.extend_from_slice(extension);
            bytes.extend_from_slice(signature);
            bytes
        };
        for bytes in [
            Vec::new(),
            vec![1],
            vec![3],
            with(2, b"", &[0], &signature),
            with(2, &[0xFF, 0xFE], &[0], &signature),
            with(2, &[b'n'; ROOM_NAME_BYTES + 1], &[0], &signature),
            with(2, b"Space", &[2, 6], &signature),
            with(2, b"Space", &[0], &signature[..SIGNATURE_BYTES - 1]),
        ] {
            assert_eq!(
                ScopedLinkDisplayHint::decode_optional(&bytes),
                Err(ScopedLinkDisplayHintError::Malformed),
                "{bytes:?}"
            );
        }
        assert_eq!(
            ScopedLinkDisplayHint::decode_optional(&with(2, b"Space", &[3, 5, 1, 0], &signature)),
            Err(ScopedLinkDisplayHintError::UnknownCritical(5))
        );
    }
}
