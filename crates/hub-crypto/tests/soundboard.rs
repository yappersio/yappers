//! One device's soundboard play signature: it verifies, tampering fails and
//! the domain is separate from voice and video frames.

use hub_core::{
    domains::SignatureDomain,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    soundboard::{
        SoundPackRef, SoundRef, SoundboardPlay, SoundboardPlayUnsigned, SoundboardRunId,
        SoundboardScope,
    },
    wire::WireVersion,
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, verify_soundboard_play_signature,
};

struct Entropy(u8);

impl EntropySource for Entropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap()
}

fn play(device: &DeviceKeyBundle) -> SoundboardPlayUnsigned {
    SoundboardPlayUnsigned {
        version: WireVersion::new(),
        scope: SoundboardScope::space(
            RoomId::from_bytes([1; 32]),
            RoomChannelId::from_bytes([2; 32]),
        ),
        sender_account_id: AccountId::from_bytes([3; 32]),
        sender_device_id: device.device_id(),
        sender_device_generation: device.generation(),
        run_id: SoundboardRunId::from_bytes([4; 16]),
        sequence: 7,
        created_at_ms: 1_790_000_000_000,
        pack: SoundPackRef::space(RoomId::from_bytes([1; 32])),
        sound: SoundRef::space(RoomOperationId::from_bytes([5; 32])),
        ext: Default::default(),
    }
}

#[test]
fn soundboard_play_signature_verifies_and_fails_on_any_changed_field() {
    let sender = device(5);
    let unsigned = play(&sender);
    let signed = sender.sign_soundboard_play(unsigned.clone()).unwrap();
    let public_key = sender.signing_key().public_key();
    verify_soundboard_play_signature(public_key, &signed).unwrap();

    for changed in [
        SoundboardPlayUnsigned {
            scope: SoundboardScope::space(
                RoomId::from_bytes([9; 32]),
                RoomChannelId::from_bytes([2; 32]),
            ),
            ..unsigned.clone()
        },
        SoundboardPlayUnsigned {
            scope: SoundboardScope::direct(hub_core::ids::AudioSessionId::from_bytes([9; 16])),
            ..unsigned.clone()
        },
        SoundboardPlayUnsigned {
            sender_account_id: AccountId::from_bytes([9; 32]),
            ..unsigned.clone()
        },
        SoundboardPlayUnsigned {
            sender_device_id: DeviceId::from_bytes([9; 32]),
            ..unsigned.clone()
        },
        SoundboardPlayUnsigned {
            sender_device_generation: 2,
            ..unsigned.clone()
        },
        SoundboardPlayUnsigned {
            run_id: SoundboardRunId::from_bytes([9; 16]),
            ..unsigned.clone()
        },
        SoundboardPlayUnsigned {
            sequence: 8,
            ..unsigned.clone()
        },
        SoundboardPlayUnsigned {
            created_at_ms: 1_790_000_000_001,
            ..unsigned.clone()
        },
        SoundboardPlayUnsigned {
            pack: SoundPackRef::DEFAULT,
            sound: SoundRef::default_pack(1),
            ..unsigned.clone()
        },
        SoundboardPlayUnsigned {
            sound: SoundRef::space(RoomOperationId::from_bytes([9; 32])),
            ..unsigned.clone()
        },
    ] {
        let tampered = SoundboardPlay {
            unsigned: changed,
            ..signed.clone()
        };
        assert!(
            verify_soundboard_play_signature(public_key, &tampered).is_err(),
            "{tampered:?}"
        );
    }

    assert!(
        verify_soundboard_play_signature(device(6).signing_key().public_key(), &signed).is_err()
    );
    assert!(matches!(
        device(6).sign_soundboard_play(unsigned.clone()),
        Err(CryptoError::SigningIdentityMismatch)
    ));
    assert!(matches!(
        sender.sign_soundboard_play(SoundboardPlayUnsigned {
            sequence: 0,
            ..unsigned
        }),
        Err(CryptoError::InvalidProtocolBody)
    ));
}

#[test]
fn soundboard_play_signature_is_domain_separated_from_voice_frames() {
    let sender = device(5);
    let signed = sender.sign_soundboard_play(play(&sender)).unwrap();
    assert_eq!(
        SignatureDomain::SoundboardPlay.as_bytes(),
        b"hub.soundboard-play-signature.v1"
    );
    verify_soundboard_play_signature(sender.signing_key().public_key(), &signed).unwrap();
}
