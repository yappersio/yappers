use std::collections::HashSet;

use hub_core::{
    audio_media::{MediaFrameAad, MediaKeyGrantAad},
    ids::{AccountId, AudioSessionId, RoomChannelId, RoomId},
    limits::{ALLOWED_CLOCK_SKEW_MS, MEDIA_KEY_GRANT_LIFETIME_MS},
    wire::{AudioCodecProfile, Ed25519Signature, WireVersion},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, MediaFrameError, MediaFrameKey,
    MediaFrameOpener, MediaFrameSealer, open_media_key_grant, seal_media_key_grant,
};

struct Entropy(u8);

impl EntropySource for Entropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

fn device(seed: u8, generation: u32) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(generation, &mut Entropy(seed)).unwrap()
}

fn key(seed: u8) -> MediaFrameKey {
    MediaFrameKey::try_from_bytes([seed; 32]).unwrap()
}

fn grant_aad(sender: &DeviceKeyBundle, receiver: &DeviceKeyBundle) -> MediaKeyGrantAad {
    MediaKeyGrantAad {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        session_id: AudioSessionId::from_bytes([3; 16]),
        sender_account_id: AccountId::from_bytes([4; 32]),
        sender_device_id: sender.device_id(),
        sender_device_generation: sender.generation(),
        receiver_account_id: AccountId::from_bytes([6; 32]),
        receiver_device_id: receiver.device_id(),
        receiver_device_generation: receiver.generation(),
        receiver_encryption_key_id: receiver.encryption_key().key_id(),
        key_epoch: 1,
        grant_sequence: 1,
        // Far enough from zero that a receiver clock more than
        // `ALLOWED_CLOCK_SKEW_MS` behind the issue time is representable.
        issued_at_ms: 1_000_000,
        expires_at_ms: 1_000_000 + MEDIA_KEY_GRANT_LIFETIME_MS,
    }
}

fn frame_aad(
    sender: &DeviceKeyBundle,
    receiver: &DeviceKeyBundle,
    epoch: u32,
    sequence: u64,
) -> MediaFrameAad {
    MediaFrameAad {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        session_id: AudioSessionId::from_bytes([3; 16]),
        sender_device_id: sender.device_id(),
        receiver_device_id: receiver.device_id(),
        key_epoch: epoch,
        sequence,
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
    }
}

fn seal_frame(
    sealer: &mut MediaFrameSealer,
    sender: &DeviceKeyBundle,
    receiver: &DeviceKeyBundle,
    epoch: u32,
    sequence: u64,
) -> (MediaFrameAad, u64, Vec<u8>) {
    let aad = frame_aad(sender, receiver, epoch, sequence);
    let (sealed_sequence, ciphertext) = sealer.seal(&aad, b"opus-frame-payload").unwrap();
    (aad, sealed_sequence, ciphertext)
}

#[test]
fn media_frame_round_trips() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let mut sealer = MediaFrameSealer::new(key(20), 1).unwrap();
    let mut opener = MediaFrameOpener::new(key(20), 1).unwrap();

    for i in 0..5_u64 {
        let aad = frame_aad(&sender, &receiver, 1, i);
        let plaintext = format!("frame-{i}").into_bytes();
        let (sequence, ciphertext) = sealer.seal(&aad, &plaintext).unwrap();
        assert_eq!(sequence, i);
        let opened = opener.open(&aad, sequence, &ciphertext).unwrap();
        assert_eq!(opened, plaintext);
    }
}

#[test]
fn media_frame_round_trips_an_aad_of_an_unknown_codec() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let mut sealer = MediaFrameSealer::new(key(26), 1).unwrap();
    let mut opener = MediaFrameOpener::new(key(26), 1).unwrap();

    // The AAD's codec binds the frame; it is not a decode decision, so a
    // later build's codec travels like any other.
    let mut aad = frame_aad(&sender, &receiver, 1, 0);
    aad.codec = AudioCodecProfile::from_code(77).unwrap();
    let (sequence, ciphertext) = sealer.seal(&aad, b"future-codec-frame").unwrap();
    assert_eq!(
        opener.open(&aad, sequence, &ciphertext).unwrap(),
        b"future-codec-frame"
    );
}

#[test]
fn media_frame_rejects_aad_mismatch_for_each_field() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let other_device = device(3, 1);
    let mut sealer = MediaFrameSealer::new(key(21), 1).unwrap();
    let (aad, sequence, ciphertext) = seal_frame(&mut sealer, &sender, &receiver, 1, 0);

    // space/channel, sender, receiver, session, epoch, sequence: each mutated field
    // must break AEAD authentication (or the sealer/opener's own selector checks).
    for field in 0..6 {
        let mut mutated = aad;
        match field {
            0 => mutated.room_id = RoomId::from_bytes([9; 32]),
            1 => mutated.channel_id = RoomChannelId::from_bytes([9; 32]),
            2 => mutated.sender_device_id = other_device.device_id(),
            3 => mutated.receiver_device_id = other_device.device_id(),
            4 => mutated.session_id = AudioSessionId::from_bytes([9; 16]),
            _ => mutated.key_epoch = 2,
        }
        let mut opener = MediaFrameOpener::new(key(21), 1).unwrap();
        assert!(
            opener.open(&mutated, sequence, &ciphertext).is_err(),
            "field {field}"
        );
    }

    // sequence: the AAD's own `sequence` must match the nonce-driving `sequence`
    // argument, and both must match what was authenticated at seal time.
    let mut opener = MediaFrameOpener::new(key(21), 1).unwrap();
    let mut mutated_sequence = aad;
    mutated_sequence.sequence = sequence + 1;
    assert!(
        opener
            .open(&mutated_sequence, sequence, &ciphertext)
            .is_err()
    );

    // codec: a frame sealed as Opus does not open as a screen share's video.
    let mut opener = MediaFrameOpener::new(key(21), 1).unwrap();
    let mut mutated_codec = aad;
    mutated_codec.codec = AudioCodecProfile::H264_ANNEXB;
    assert!(opener.open(&mutated_codec, sequence, &ciphertext).is_err());
}

#[test]
fn media_frame_replay_window_drops_duplicates_and_old() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let mut sealer = MediaFrameSealer::new(key(22), 1).unwrap();
    let mut opener = MediaFrameOpener::new(key(22), 1).unwrap();

    let (aad0, seq0, cipher0) = seal_frame(&mut sealer, &sender, &receiver, 1, 0);
    opener.open(&aad0, seq0, &cipher0).unwrap();

    assert_eq!(
        opener.open(&aad0, seq0, &cipher0),
        Err(MediaFrameError::DuplicateSequence)
    );

    for i in 1..=300_u64 {
        let (aad, sequence, ciphertext) = seal_frame(&mut sealer, &sender, &receiver, 1, i);
        opener.open(&aad, sequence, &ciphertext).unwrap();
    }

    assert_eq!(
        opener.open(&aad0, seq0, &cipher0),
        Err(MediaFrameError::SequenceTooOld)
    );
}

#[test]
fn media_frame_accepts_reordering_within_window() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let mut sealer = MediaFrameSealer::new(key(23), 1).unwrap();
    let mut opener = MediaFrameOpener::new(key(23), 1).unwrap();

    let frames: Vec<(MediaFrameAad, u64, Vec<u8>)> = (0..5_u64)
        .map(|i| seal_frame(&mut sealer, &sender, &receiver, 1, i))
        .collect();

    for &index in &[4_usize, 2, 3, 0, 1] {
        let (aad, sequence, ciphertext) = &frames[index];
        opener.open(aad, *sequence, ciphertext).unwrap();
    }
}

#[test]
fn media_frame_rejects_other_epoch() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let mut sealer_epoch_one = MediaFrameSealer::new(key(24), 1).unwrap();
    let mut opener_epoch_two = MediaFrameOpener::new(key(24), 2).unwrap();

    let (aad, sequence, ciphertext) = seal_frame(&mut sealer_epoch_one, &sender, &receiver, 1, 0);
    assert_eq!(
        opener_epoch_two.open(&aad, sequence, &ciphertext),
        Err(MediaFrameError::WrongEpoch)
    );

    // A same-epoch opener still accepts it.
    let mut opener_epoch_one = MediaFrameOpener::new(key(24), 1).unwrap();
    opener_epoch_one.open(&aad, sequence, &ciphertext).unwrap();
}

#[test]
fn media_frame_nonce_never_repeats() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let mut sealer = MediaFrameSealer::new(key(25), 1).unwrap();

    let mut ciphertexts = HashSet::new();
    let mut last_sequence = None;
    for i in 0..1_000_u64 {
        let (aad, sequence, ciphertext) = seal_frame(&mut sealer, &sender, &receiver, 1, i);
        assert_eq!(sequence, i);
        assert_eq!(aad.sequence, i);
        assert!(
            ciphertexts.insert(ciphertext),
            "sequence {i} reused a nonce and produced a duplicate ciphertext"
        );
        if let Some(previous) = last_sequence {
            assert!(sequence > previous);
        }
        last_sequence = Some(sequence);
    }
}

#[test]
fn media_key_grant_round_trips_for_exact_receiver() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let aad = grant_aad(&sender, &receiver);
    let media_key = key(30);

    let grant = seal_media_key_grant(
        &sender,
        receiver.encryption_key().public_key(),
        aad,
        &media_key,
        &mut Entropy(50),
    )
    .unwrap();

    let opened = open_media_key_grant(
        &receiver,
        sender.signing_key().public_key(),
        &grant,
        aad.issued_at_ms,
    )
    .unwrap();
    assert_eq!(opened, media_key);
}

#[test]
fn media_key_grant_rejects_other_receiver_device() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let outsider = device(3, 1);
    let aad = grant_aad(&sender, &receiver);
    let media_key = key(31);

    let grant = seal_media_key_grant(
        &sender,
        receiver.encryption_key().public_key(),
        aad,
        &media_key,
        &mut Entropy(51),
    )
    .unwrap();

    assert_eq!(
        open_media_key_grant(
            &outsider,
            sender.signing_key().public_key(),
            &grant,
            aad.issued_at_ms
        ),
        Err(CryptoError::SelectorMismatch)
    );

    // Sealing to a device other than the exact receiver bound by the AAD is refused too.
    assert_eq!(
        seal_media_key_grant(
            &sender,
            outsider.encryption_key().public_key(),
            aad,
            &media_key,
            &mut Entropy(52),
        ),
        Err(CryptoError::SelectorMismatch)
    );
}

#[test]
fn media_key_grant_rejects_expired_and_tampered() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let aad = grant_aad(&sender, &receiver);
    let media_key = key(32);

    let grant = seal_media_key_grant(
        &sender,
        receiver.encryption_key().public_key(),
        aad,
        &media_key,
        &mut Entropy(53),
    )
    .unwrap();

    open_media_key_grant(
        &receiver,
        sender.signing_key().public_key(),
        &grant,
        aad.issued_at_ms,
    )
    .unwrap();

    assert_eq!(
        open_media_key_grant(
            &receiver,
            sender.signing_key().public_key(),
            &grant,
            aad.issued_at_ms - ALLOWED_CLOCK_SKEW_MS - 1
        ),
        Err(CryptoError::MediaKeyGrantExpired)
    );
    assert_eq!(
        open_media_key_grant(
            &receiver,
            sender.signing_key().public_key(),
            &grant,
            aad.expires_at_ms + ALLOWED_CLOCK_SKEW_MS
        ),
        Err(CryptoError::MediaKeyGrantExpired)
    );

    let mut tampered_selector = grant.clone();
    tampered_selector.unsigned.aad.grant_sequence += 1;
    assert_eq!(
        open_media_key_grant(
            &receiver,
            sender.signing_key().public_key(),
            &tampered_selector,
            aad.issued_at_ms
        ),
        Err(CryptoError::InvalidSignature)
    );

    let mut tampered_signature = grant.clone();
    tampered_signature.device_signature = Ed25519Signature::from_bytes([7; 64]);
    assert_eq!(
        open_media_key_grant(
            &receiver,
            sender.signing_key().public_key(),
            &tampered_signature,
            aad.issued_at_ms
        ),
        Err(CryptoError::InvalidSignature)
    );
}

/// Two devices' clocks differ. A receiver seconds behind the sender (the
/// owner's Windows ran two seconds behind its Mac on 2026-09-28) or ahead of
/// it still opens a current grant, up to `ALLOWED_CLOCK_SKEW_MS` either way.
#[test]
fn media_key_grant_tolerates_clock_skew_between_devices() {
    let sender = device(1, 1);
    let receiver = device(2, 1);
    let aad = grant_aad(&sender, &receiver);
    let media_key = key(33);
    let grant = seal_media_key_grant(
        &sender,
        receiver.encryption_key().public_key(),
        aad,
        &media_key,
        &mut Entropy(54),
    )
    .unwrap();

    for now_ms in [
        aad.issued_at_ms - 2_000,
        aad.issued_at_ms - ALLOWED_CLOCK_SKEW_MS,
        aad.expires_at_ms,
        aad.expires_at_ms + ALLOWED_CLOCK_SKEW_MS - 1,
    ] {
        assert!(
            open_media_key_grant(&receiver, sender.signing_key().public_key(), &grant, now_ms)
                .is_ok(),
            "a grant must open at {now_ms}"
        );
    }
}
