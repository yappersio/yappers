//! Seals and authenticates the member-side Space push registration: HPKE to the
//! waker device's encryption key, signed by the member device under its own
//! domain. A blob moved to another Space or opened by another waker does not open.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    ids::{DeviceId, RoomId},
    space_wake::{
        SealedSpaceWakeRegistration, SealedSpaceWakeRegistrationExt, SpaceWakeEnvelopeExt,
        SpaceWakeRegistration, SpaceWakeRegistrationEnvelope,
    },
    wire::{Ed25519PublicKey, WireVersion, X25519PublicKey},
};

use crate::{
    CryptoError, DeviceKeyBundle, EntropySource,
    provider::{open_pairing_recovery_payload, seal_pairing_recovery_payload, verify_strict},
};

const REGISTRATION_INFO: &[u8] = b"hub.space-wake-registration.v1";
const REGISTRATION_AAD_CONTEXT: &[u8] = b"hub.space-wake-registration-aad.v1";

fn registration_aad(room: RoomId, member_device: DeviceId, waker_device: DeviceId) -> Vec<u8> {
    [
        REGISTRATION_AAD_CONTEXT,
        room.as_bytes(),
        member_device.as_bytes(),
        waker_device.as_bytes(),
    ]
    .concat()
}

/// Seals `registration` to the waker device `recipient` and signs it with `device`.
pub fn seal_space_wake_registration(
    recipient: X25519PublicKey,
    room: RoomId,
    member_device: DeviceId,
    waker_device: DeviceId,
    registration: &SpaceWakeRegistration,
    device: &DeviceKeyBundle,
    entropy: &mut impl EntropySource,
) -> Result<SealedSpaceWakeRegistration, CryptoError> {
    if registration.room != room {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let plaintext =
        encode_canonical_body(registration).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let (hpke_enc, ciphertext) =
        seal_pairing_recovery_payload(recipient, REGISTRATION_INFO, &plaintext, entropy, |_| {
            Ok(registration_aad(room, member_device, waker_device))
        })
        .map_err(|_| CryptoError::KeyWrapFailed)?;
    let envelope = SpaceWakeRegistrationEnvelope {
        version: WireVersion::new(),
        hpke_enc,
        ciphertext: hub_core::bounded::BoundedBytes::new(ciphertext)
            .map_err(|_| CryptoError::InvalidProtocolBody)?,
        ext: SpaceWakeEnvelopeExt::default(),
    };
    let unsigned =
        encode_canonical_body(&envelope).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let signature = device
        .signing_key()
        .sign_bytes(&space_wake_signing_message(&unsigned)?);
    Ok(SealedSpaceWakeRegistration {
        version: envelope.version,
        hpke_enc: envelope.hpke_enc,
        ciphertext: envelope.ciphertext,
        signature,
        ext: SealedSpaceWakeRegistrationExt::default(),
    })
}

/// Opens the registration sealed by `member_device` to `device` for `room`;
/// the caller must still verify the member device's signature over the same
/// sealed bytes.
pub fn open_space_wake_registration(
    device: &DeviceKeyBundle,
    room: RoomId,
    member_device: DeviceId,
    waker_device: DeviceId,
    sealed: &SealedSpaceWakeRegistration,
) -> Result<SpaceWakeRegistration, CryptoError> {
    if sealed.ciphertext.is_empty() {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let plaintext = open_pairing_recovery_payload(
        device.encryption_key().recipient_secret(),
        REGISTRATION_INFO,
        &sealed.hpke_enc,
        sealed.ciphertext.as_slice(),
        &registration_aad(room, member_device, waker_device),
    )
    .map_err(|_| CryptoError::KeyUnwrapFailed)?;
    decode_canonical_body(plaintext.as_slice()).map_err(|_| CryptoError::InvalidProtocolBody)
}

/// Verifies `sealed` against the member device's signing key.
pub fn verify_space_wake_registration(
    signer: Ed25519PublicKey,
    sealed: &SealedSpaceWakeRegistration,
) -> Result<(), CryptoError> {
    let unsigned =
        encode_canonical_body(&sealed.unsigned()).map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_strict(
        signer,
        &space_wake_signing_message(&unsigned)?,
        sealed.signature,
    )
}

fn space_wake_signing_message(unsigned: &[u8]) -> Result<Vec<u8>, CryptoError> {
    signature_preimage(SignatureDomain::SpaceWakeRegistration, unsigned)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::BoundedVec,
        ids::RoomChannelId,
        mailbox::ids::{GrantId, SlotId},
        space_wake::{
            SpaceWakeChannel, SpaceWakeChannelState, SpaceWakeLevel, SpaceWakeMailboxRoute,
            SpaceWakeRegistrationExt, SpaceWakeStore,
        },
    };

    struct Counter(u8);

    impl EntropySource for Counter {
        fn fill(&mut self, output: &mut [u8]) -> Result<(), crate::EntropyError> {
            for byte in output {
                self.0 = self.0.wrapping_add(1);
                *byte = self.0;
            }
            Ok(())
        }
    }

    fn device(seed: u8) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut Counter(seed)).unwrap()
    }

    fn room() -> RoomId {
        RoomId::from_bytes([4; 32])
    }

    fn registration() -> SpaceWakeRegistration {
        SpaceWakeRegistration {
            version: WireVersion::new(),
            room: room(),
            stores: BoundedVec::new(vec![SpaceWakeStore {
                mailbox: SpaceWakeMailboxRoute {
                    store: hub_core::mailbox::ids::StoreId::from_bytes([4; 16]),
                    endpoint: [5; 32],
                    relay_hint: hub_core::bounded::BoundedBytes::new(Vec::new()).unwrap(),
                },
                grant_id: GrantId::from_bytes([6; 16]),
                slot: SlotId::from_bytes([7; 16]),
            }])
            .unwrap(),
            level: SpaceWakeLevel::ALL,
            channels: BoundedVec::new(vec![SpaceWakeChannel {
                channel: RoomChannelId::from_bytes([8; 32]),
                state: SpaceWakeChannelState::MUTED,
            }])
            .unwrap(),
            revision: 9,
            issued_at_ms: 1_800_000_000_000,
            not_after_ms: 1_802_592_000_000,
            ext: SpaceWakeRegistrationExt::default(),
        }
    }

    #[test]
    fn only_its_waker_opens_the_registration_and_the_member_signature_holds() {
        let member = device(1);
        let waker = device(30);
        let other = device(60);
        let value = registration();
        let sealed = seal_space_wake_registration(
            waker.encryption_key().public_key(),
            room(),
            member.device_id(),
            waker.device_id(),
            &value,
            &member,
            &mut Counter(70),
        )
        .unwrap();
        assert_eq!(
            open_space_wake_registration(
                &waker,
                room(),
                member.device_id(),
                waker.device_id(),
                &sealed
            )
            .unwrap(),
            value
        );
        assert!(
            open_space_wake_registration(
                &other,
                room(),
                member.device_id(),
                waker.device_id(),
                &sealed
            )
            .is_err()
        );
        assert!(
            open_space_wake_registration(
                &waker,
                RoomId::from_bytes([9; 32]),
                member.device_id(),
                waker.device_id(),
                &sealed
            )
            .is_err()
        );
        // The AAD binds the sender and recipient devices, not just the room.
        assert!(
            open_space_wake_registration(
                &waker,
                room(),
                DeviceId::from_bytes([99; 32]),
                waker.device_id(),
                &sealed
            )
            .is_err()
        );
        assert!(
            open_space_wake_registration(
                &waker,
                room(),
                member.device_id(),
                DeviceId::from_bytes([98; 32]),
                &sealed
            )
            .is_err()
        );
        verify_space_wake_registration(member.signing_key().public_key(), &sealed).unwrap();
        verify_space_wake_registration(other.signing_key().public_key(), &sealed).unwrap_err();
    }

    #[test]
    fn changed_ciphertext_or_signature_never_verifies() {
        let member = device(2);
        let waker = device(40);
        let sealed = seal_space_wake_registration(
            waker.encryption_key().public_key(),
            room(),
            member.device_id(),
            waker.device_id(),
            &registration(),
            &member,
            &mut Counter(80),
        )
        .unwrap();
        let mut changed = sealed.clone();
        changed.ciphertext = hub_core::bounded::BoundedBytes::new(vec![1; 64]).unwrap();
        verify_space_wake_registration(member.signing_key().public_key(), &changed).unwrap_err();
        let mut changed = sealed;
        changed.signature = hub_core::wire::Ed25519Signature::from_bytes([1; 64]);
        verify_space_wake_registration(member.signing_key().public_key(), &changed).unwrap_err();
    }

    #[test]
    fn a_clear_registration_seals_and_opens_without_stores() {
        let member = device(3);
        let waker = device(50);
        let mut value = registration();
        value.stores = BoundedVec::new(Vec::new()).unwrap();
        value.channels = BoundedVec::new(Vec::new()).unwrap();
        value.level = SpaceWakeLevel::MENTIONS;
        value.not_after_ms = 0;
        value.revision = 10;
        let sealed = seal_space_wake_registration(
            waker.encryption_key().public_key(),
            room(),
            member.device_id(),
            waker.device_id(),
            &value,
            &member,
            &mut Counter(90),
        )
        .unwrap();
        assert_eq!(
            open_space_wake_registration(
                &waker,
                room(),
                member.device_id(),
                waker.device_id(),
                &sealed
            )
            .unwrap(),
            value
        );
    }
}
