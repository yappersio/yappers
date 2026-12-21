//! Test round 1, T8: the Space-name display hint a scoped invite or join link
//! carries, so a card showing the link can name the Space while nobody who
//! could answer a preview is reachable.
//!
//! The hint is signed by the link device's own endpoint key -- the key whose
//! id the link's [`crate::ScopedEndpointHint`] names and a preview or join
//! dials -- over a domain tag, the link's room id, the name and the hint's
//! own length-prefixed extension region. Both links verify it against that id
//! as they parse, so a link whose name or extension was changed in transit
//! fails to parse, and a hint copied from another link does not verify. It
//! says only what the link device called the Space when it made the link:
//! nothing about the Space itself, which a preview or the join reads from a
//! member.
//!
//! Its layout inside a link is [`LinkDisplayHint`]'s; this module signs and
//! verifies it.

use hub_core::{
    ids::{IrohEndpointId, RoomId},
    room::RoomName,
    scoped_link::LinkDisplayHint,
    scoped_link_extension::ScopedLinkHintExtension,
};

/// A link's signed Space-name display hint (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedLinkDisplayHint(LinkDisplayHint);

impl ScopedLinkDisplayHint {
    /// Signs `space_name` as the name of `room_id` with `secret`, the key of
    /// the endpoint the link names. `None` for an empty name, which no link
    /// carries.
    #[must_use]
    pub fn sign(secret: &iroh::SecretKey, room_id: RoomId, space_name: RoomName) -> Option<Self> {
        Self::sign_with_extension(
            secret,
            room_id,
            space_name,
            ScopedLinkHintExtension::default(),
        )
    }

    /// Signs `space_name` and `extension` together, so the signature covers
    /// the region (future fields such as an icon).
    #[must_use]
    pub(crate) fn sign_with_extension(
        secret: &iroh::SecretKey,
        room_id: RoomId,
        space_name: RoomName,
        extension: ScopedLinkHintExtension,
    ) -> Option<Self> {
        let sign = |message: &[u8]| secret.sign(message).to_bytes();
        LinkDisplayHint::signed_with(room_id, space_name, extension, sign).map(Self)
    }

    #[must_use]
    pub fn space_name(&self) -> &str {
        self.0.space_name()
    }

    /// The hint as a link carries it.
    pub(crate) const fn wire(&self) -> &LinkDisplayHint {
        &self.0
    }

    /// `hint` from a link for `room_id`, when the key of `endpoint_id` signed
    /// it for that room.
    pub(crate) fn verified(
        hint: LinkDisplayHint,
        room_id: RoomId,
        endpoint_id: IrohEndpointId,
    ) -> Option<Self> {
        let hint = Self(hint);
        hint.verifies(room_id, endpoint_id).then_some(hint)
    }

    /// Whether the key of `endpoint_id` signed this hint for `room_id`.
    pub(crate) fn verifies(&self, room_id: RoomId, endpoint_id: IrohEndpointId) -> bool {
        let Ok(key) = iroh::PublicKey::from_bytes(endpoint_id.as_bytes()) else {
            return false;
        };
        let Some(message) = self.0.signed_message(room_id) else {
            return false;
        };
        key.verify(&message, &iroh::Signature::from_bytes(self.0.signature()))
            .is_ok()
    }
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

    fn encoded(hint: &ScopedLinkDisplayHint) -> Vec<u8> {
        let mut bytes = Vec::new();
        LinkDisplayHint::encode_optional(Some(hint.wire()), &mut bytes).unwrap();
        bytes
    }

    fn decoded(bytes: &[u8]) -> ScopedLinkDisplayHint {
        let (hint, _) = LinkDisplayHint::decode_optional(bytes).unwrap();
        ScopedLinkDisplayHint(hint.expect("a well-formed hint"))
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

        let mut encoded = encoded(&hint);
        encoded.push(0xAA);
        let (decoded, rest) = LinkDisplayHint::decode_optional(&encoded).expect("decode the hint");
        assert_eq!(decoded.as_ref(), Some(hint.wire()));
        assert_eq!(rest, &[0xAA]);

        let mut absent = Vec::new();
        LinkDisplayHint::encode_optional(None, &mut absent).unwrap();
        assert_eq!(absent, [0]);
        assert_eq!(
            LinkDisplayHint::decode_optional(&absent),
            Ok((None, &[][..]))
        );
    }

    #[test]
    fn the_signature_covers_the_extension_region() {
        let room_id = RoomId::from_bytes([0x11; 32]);
        let extension: ScopedLinkHintExtension =
            postcard::from_bytes(&[4, 2, 2, 0xAA, 0xBB]).unwrap();
        let hint = ScopedLinkDisplayHint::sign_with_extension(
            &secret(),
            room_id,
            name("Book club"),
            extension,
        )
        .expect("a named Space signs");
        let mut encoded = encoded(&hint);
        assert!(decoded(&encoded).verifies(room_id, endpoint_id(&secret())));

        // The extension value changed behind a still well-formed hint.
        let value_at = encoded
            .windows(2)
            .position(|window| window == [0xAA, 0xBB])
            .expect("the extension value");
        encoded[value_at] ^= 1;
        assert!(!decoded(&encoded).verifies(room_id, endpoint_id(&secret())));
    }

    #[test]
    fn a_changed_name_no_longer_verifies() {
        let room_id = RoomId::from_bytes([0x11; 32]);
        let hint = ScopedLinkDisplayHint::sign(&secret(), room_id, name("Book club")).unwrap();
        let mut encoded = encoded(&hint);
        // The name's first byte: 'B' becomes 'C'.
        encoded[2] = b'C';
        let tampered = decoded(&encoded);
        assert_eq!(tampered.space_name(), "Cook club");
        assert!(!tampered.verifies(room_id, endpoint_id(&secret())));
    }
}
