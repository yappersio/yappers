//! Drawing on a shared screen: the sharer device's signature over each stroke
//! batch it relays down its share's tree, which every viewer checks before
//! drawing it, so a relaying viewer can drop strokes but never change or
//! forge them.

use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    video_media::DrawRelayOrigin,
    wire::{Ed25519PublicKey, Ed25519Signature},
};

pub(crate) fn sign_draw_relay(
    key: &SigningSecret,
    origin: &DrawRelayOrigin,
) -> Result<Ed25519Signature, CryptoError> {
    origin
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::sign_canonical(key, SignatureDomain::DrawRelay, origin)
}

/// Checks `origin`'s shape and the supplied device key's signature only; that
/// the key is the sharer device's is the receiver's.
pub fn verify_draw_relay_signature(
    public_key: Ed25519PublicKey,
    origin: &DrawRelayOrigin,
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    origin
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(public_key, SignatureDomain::DrawRelay, origin, signature)
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedVec,
        ids::{AccountId, DeviceId, RoomChannelId, RoomId},
        video_media::{DrawPoint, DrawRelayOrigin, DrawStroke, StreamPeer, TrackKind},
    };

    use super::verify_draw_relay_signature;
    use crate::{CryptoError, DeviceKeyBundle, EntropyError, EntropySource};

    struct FixedEntropy(u8);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            Ok(())
        }
    }

    fn device(seed: u8) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut FixedEntropy(seed)).unwrap()
    }

    fn origin(sharer: &DeviceKeyBundle) -> DrawRelayOrigin {
        DrawRelayOrigin::new(
            RoomId::from_bytes([0x21; 32]),
            RoomChannelId::from_bytes([0x22; 32]),
            sharer.device_id(),
            TrackKind::SCREEN,
            StreamPeer {
                account_id: AccountId::from_bytes([0x23; 32]),
                device_id: DeviceId::from_bytes([0x24; 32]),
            },
            2,
            DrawStroke {
                generation: 7,
                stroke: 1,
                width: 4,
                end: false,
                points: BoundedVec::new(vec![DrawPoint { x: 1, y: 2 }]).unwrap(),
            },
        )
    }

    #[test]
    fn a_draw_relay_signature_binds_its_publication_drawer_colour_and_stroke() {
        let sharer = device(5);
        let origin = origin(&sharer);
        let signature = sharer.sign_draw_relay(&origin).unwrap();
        let public_key = sharer.signing_key().public_key();
        verify_draw_relay_signature(public_key, &origin, signature).unwrap();

        let mut other_drawer = origin.clone();
        other_drawer.drawer.account_id = AccountId::from_bytes([0x33; 32]);
        let mut other_stroke = origin.clone();
        other_stroke.stroke.points = BoundedVec::new(vec![DrawPoint { x: 9, y: 9 }]).unwrap();
        let mut other_generation = origin.clone();
        other_generation.stroke.generation = 8;
        for changed in [
            DrawRelayOrigin {
                color: 3,
                ..origin.clone()
            },
            DrawRelayOrigin {
                track: TrackKind::CAMERA,
                ..origin.clone()
            },
            DrawRelayOrigin {
                room_id: RoomId::from_bytes([0x31; 32]),
                ..origin.clone()
            },
            other_drawer,
            other_stroke,
            other_generation,
        ] {
            assert!(verify_draw_relay_signature(public_key, &changed, signature).is_err());
        }
        // Another device's key does not verify it, and no device signs for
        // another sharer.
        let other = device(6);
        assert!(
            verify_draw_relay_signature(other.signing_key().public_key(), &origin, signature)
                .is_err()
        );
        assert_eq!(
            other.sign_draw_relay(&origin),
            Err(CryptoError::SigningIdentityMismatch)
        );
    }
}
