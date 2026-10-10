//! Join link keys (6e E1): the per-link Ed25519 key a link carries, the
//! possession proof a requester signs with it, and the device-local sealed
//! copy of a link's seed that lets its creating device show the link again.
//!
//! The seed never enters a signed record: the link's record carries its
//! public key alone, so members learn no link's secret. The device that
//! created a link keeps the seed sealed to its own encryption key, bound to
//! the owner account, room, link and device, so a copy moved to any other
//! selector does not open.

use std::fmt;

use hub_core::{
    domains::SignatureDomain,
    ids::{AccountId, DeviceId, RoomId, RoomOperationId},
    room_join_link::RoomJoinLinkPossession,
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use zeroize::Zeroizing;

use crate::{
    CryptoError, DeviceKeyBundle, EntropySource,
    provider::{SigningSecret, unwrap_key_with_info, wrap_key_with_info},
};

/// HPKE info of a sealed link seed.
const LOCAL_LINK_KEY_INFO: &[u8] = b"hub.local-room-link-key.v1";
/// Domain of a sealed link seed's associated data.
const LOCAL_LINK_KEY_AAD: &[u8] = b"hub.local-room-link-key-aad.v1";

/// One join link's key (see the module doc). Its `Debug` shows only the
/// public key.
pub struct RoomJoinLinkKey(SigningSecret);

impl RoomJoinLinkKey {
    /// A fresh random link key.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
        let mut seed = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut seed[..])?;
        Ok(Self::from_seed(seed))
    }

    /// The link key `seed` makes, as [`Self::seed`] returned it.
    #[must_use]
    pub fn from_seed(seed: Zeroizing<[u8; 32]>) -> Self {
        Self(SigningSecret::from_seed(seed))
    }

    /// The seed the link's text carries.
    #[must_use]
    pub fn seed(&self) -> Zeroizing<[u8; 32]> {
        self.0.seed_bytes()
    }

    /// The key the link's record names.
    #[must_use]
    pub fn public_key(&self) -> Ed25519PublicKey {
        self.0.public_key()
    }

    /// Proves possession of this key for one session: the signature a join
    /// request carries.
    pub fn prove(
        &self,
        possession: &RoomJoinLinkPossession,
    ) -> Result<Ed25519Signature, CryptoError> {
        possession
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        crate::signing::sign_canonical(&self.0, SignatureDomain::RoomJoinLinkPossession, possession)
    }
}

impl Clone for RoomJoinLinkKey {
    fn clone(&self) -> Self {
        Self::from_seed(self.seed())
    }
}

impl PartialEq for RoomJoinLinkKey {
    fn eq(&self, other: &Self) -> bool {
        self.public_key() == other.public_key()
    }
}

impl Eq for RoomJoinLinkKey {}

impl fmt::Debug for RoomJoinLinkKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RoomJoinLinkKey")
            .field("public_key", &self.public_key())
            .finish_non_exhaustive()
    }
}

/// Checks that `signature` is `link_key`'s over `possession`. Whether the key
/// is a live link's of the room, and the possession this session's, are the
/// caller's checks.
pub fn verify_join_link_possession(
    link_key: Ed25519PublicKey,
    possession: &RoomJoinLinkPossession,
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    possession
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    crate::signing::verify_canonical(
        link_key,
        SignatureDomain::RoomJoinLinkPossession,
        possession,
        signature,
    )
}

/// What a sealed link seed is bound to: the account and device that keep
/// it, and the room and link it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomJoinLinkSealScope {
    pub owner: AccountId,
    pub room_id: RoomId,
    pub link_operation_id: RoomOperationId,
    pub link_key: Ed25519PublicKey,
}

/// A link seed sealed to one device's own encryption key.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RoomJoinLinkSeal {
    pub encapsulated_key: [u8; 32],
    pub ciphertext: [u8; 48],
}

impl fmt::Debug for RoomJoinLinkSeal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RoomJoinLinkSeal([REDACTED])")
    }
}

/// Seals `key`'s seed to `device` for `scope` (see the module doc).
pub fn seal_join_link_key(
    device: &DeviceKeyBundle,
    scope: &RoomJoinLinkSealScope,
    key: &RoomJoinLinkKey,
    entropy: &mut impl EntropySource,
) -> Result<RoomJoinLinkSeal, CryptoError> {
    if key.public_key() != scope.link_key {
        return Err(CryptoError::SelectorMismatch);
    }
    let aad = seal_aad(device.device_id(), device.generation(), scope);
    let (encapsulated_key, ciphertext) = wrap_key_with_info(
        device.encryption_key().public_key(),
        &key.seed(),
        LOCAL_LINK_KEY_INFO,
        &aad,
        entropy,
    )?;
    Ok(RoomJoinLinkSeal {
        encapsulated_key,
        ciphertext,
    })
}

/// Opens a seed [`seal_join_link_key`] sealed for `scope` on `device`; the
/// key it makes must be the one `scope` names.
pub fn open_join_link_key(
    device: &DeviceKeyBundle,
    scope: &RoomJoinLinkSealScope,
    seal: &RoomJoinLinkSeal,
) -> Result<RoomJoinLinkKey, CryptoError> {
    let aad = seal_aad(device.device_id(), device.generation(), scope);
    let seed = unwrap_key_with_info(
        device.encryption_key().recipient_secret(),
        &seal.encapsulated_key,
        &seal.ciphertext,
        LOCAL_LINK_KEY_INFO,
        &aad,
    )?;
    let key = RoomJoinLinkKey::from_seed(seed);
    if key.public_key() != scope.link_key {
        return Err(CryptoError::SelectorMismatch);
    }
    Ok(key)
}

fn seal_aad(device_id: DeviceId, generation: u32, scope: &RoomJoinLinkSealScope) -> Vec<u8> {
    let mut aad = Vec::with_capacity(LOCAL_LINK_KEY_AAD.len() + 32 * 5 + 4);
    aad.extend_from_slice(LOCAL_LINK_KEY_AAD);
    aad.extend_from_slice(scope.owner.as_bytes());
    aad.extend_from_slice(scope.room_id.as_bytes());
    aad.extend_from_slice(scope.link_operation_id.as_bytes());
    aad.extend_from_slice(scope.link_key.as_bytes());
    aad.extend_from_slice(device_id.as_bytes());
    aad.extend_from_slice(&generation.to_be_bytes());
    aad
}

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::{AccountId, RoomId, RoomOperationId},
        room_join_link::RoomJoinLinkPossession,
        wire::{RoomScopedSessionTranscriptDigest, WireVersion},
    };

    use super::*;
    use crate::{EntropyError, EntropySource};

    struct FixedEntropy(u8);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, output: &mut [u8]) -> Result<(), EntropyError> {
            for byte in output {
                *byte = self.0;
                self.0 = self.0.wrapping_add(1);
            }
            Ok(())
        }
    }

    fn device(byte: u8) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut FixedEntropy(byte)).unwrap()
    }

    fn possession(digest: u8) -> RoomJoinLinkPossession {
        RoomJoinLinkPossession {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            link_operation_id: RoomOperationId::from_bytes([2; 32]),
            transcript_digest: RoomScopedSessionTranscriptDigest::from_bytes([digest; 32]),
        }
    }

    #[test]
    fn a_possession_proof_verifies_for_its_session_and_link_key_only() {
        let key = RoomJoinLinkKey::generate(&mut FixedEntropy(9)).unwrap();
        let signature = key.prove(&possession(3)).unwrap();
        assert!(verify_join_link_possession(key.public_key(), &possession(3), signature).is_ok());
        // Another session's transcript, the same link.
        assert!(verify_join_link_possession(key.public_key(), &possession(4), signature).is_err());
        let other = RoomJoinLinkKey::generate(&mut FixedEntropy(77)).unwrap();
        assert!(
            verify_join_link_possession(other.public_key(), &possession(3), signature).is_err()
        );
        // Another link of the same key.
        let mut moved = possession(3);
        moved.link_operation_id = RoomOperationId::from_bytes([5; 32]);
        assert!(verify_join_link_possession(key.public_key(), &moved, signature).is_err());
        assert_eq!(RoomJoinLinkKey::from_seed(key.seed()), key);
        assert!(!format!("{key:?}").contains(&format!("{:?}", &key.seed()[..])));
    }

    #[test]
    fn a_sealed_link_seed_opens_only_for_its_device_and_scope() {
        let owner_device = device(11);
        let key = RoomJoinLinkKey::generate(&mut FixedEntropy(21)).unwrap();
        let scope = RoomJoinLinkSealScope {
            owner: AccountId::from_bytes([7; 32]),
            room_id: RoomId::from_bytes([1; 32]),
            link_operation_id: RoomOperationId::from_bytes([2; 32]),
            link_key: key.public_key(),
        };
        let seal = seal_join_link_key(&owner_device, &scope, &key, &mut FixedEntropy(31)).unwrap();
        assert_eq!(
            open_join_link_key(&owner_device, &scope, &seal).unwrap(),
            key
        );

        assert!(open_join_link_key(&device(41), &scope, &seal).is_err());
        for moved in [
            RoomJoinLinkSealScope {
                owner: AccountId::from_bytes([8; 32]),
                ..scope
            },
            RoomJoinLinkSealScope {
                room_id: RoomId::from_bytes([9; 32]),
                ..scope
            },
            RoomJoinLinkSealScope {
                link_operation_id: RoomOperationId::from_bytes([3; 32]),
                ..scope
            },
        ] {
            assert!(open_join_link_key(&owner_device, &moved, &seal).is_err());
        }
        let stranger = RoomJoinLinkKey::generate(&mut FixedEntropy(51)).unwrap();
        assert_eq!(
            seal_join_link_key(&owner_device, &scope, &stranger, &mut FixedEntropy(61)),
            Err(CryptoError::SelectorMismatch)
        );
    }
}
