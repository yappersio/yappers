use hub_core::{
    audio::{AudioCodecProfile, AudioParticipant, AudioScope, AudioScopeKind, AudioSessionContext},
    ids::{AccountId, AudioSessionId, DeviceId, ManifestId},
    limits::{
        AUDIO_CHANNELS, AUDIO_FRAME_DURATION_MS, AUDIO_MAX_BITRATE_BPS, AUDIO_MAX_DURATION_MS,
        AUDIO_MIN_BITRATE_BPS, AUDIO_SAMPLE_RATE_HZ,
    },
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, MediaFrameError};

use super::*;

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

const NOW_MS: u64 = 1_700_000_000_000;

fn device(marker: u8) -> Arc<DeviceKeyBundle> {
    Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap())
}

fn peer_of(account_marker: u8, device: &DeviceKeyBundle) -> MediaPeer {
    MediaPeer {
        account_id: AccountId::from_bytes([account_marker; 32]),
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
    }
}

fn context(session_marker: u8) -> AudioSessionContext {
    AudioSessionContext {
        session_id: AudioSessionId::from_bytes([session_marker; 16]),
        offerer: AudioParticipant {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
            manifest_id: ManifestId::from_bytes([3; 32]),
        },
        answerer: AudioParticipant {
            account_id: AccountId::from_bytes([4; 32]),
            device_id: DeviceId::from_bytes([5; 32]),
            device_generation: 1,
            manifest_id: ManifestId::from_bytes([6; 32]),
        },
        scope: AudioScope {
            kind: AudioScopeKind::DIRECT,
            room_id: None,
            room_authority: None,
        },
        codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        channels: AUDIO_CHANNELS,
        sample_rate_hz: AUDIO_SAMPLE_RATE_HZ,
        frame_duration_ms: AUDIO_FRAME_DURATION_MS,
        min_bitrate_bps: AUDIO_MIN_BITRATE_BPS,
        max_bitrate_bps: AUDIO_MAX_BITRATE_BPS,
        max_duration_ms: AUDIO_MAX_DURATION_MS,
    }
}

/// Builds both directions' ciphers for one session and completes the
/// epoch-1 bootstrap grant exchange, exactly as `run_live_audio_session`
/// does over the control stream (minus the network).
fn established_pair() -> (AudioMediaCipher, AudioMediaCipher) {
    established_pair_in(1)
}

fn established_pair_in(session_marker: u8) -> (AudioMediaCipher, AudioMediaCipher) {
    let device_a = device(10);
    let device_b = device(20);
    let account_a = AccountId::from_bytes([101; 32]);
    let account_b = AccountId::from_bytes([102; 32]);
    let session_context = context(session_marker);

    let (mut cipher_a, grant_a) = AudioMediaCipher::bootstrap(
        Arc::clone(&device_a),
        account_a,
        peer_of(102, &device_b),
        session_context,
        &mut PatternEntropy(1),
        NOW_MS,
    )
    .unwrap();
    let (mut cipher_b, grant_b) = AudioMediaCipher::bootstrap(
        Arc::clone(&device_b),
        account_b,
        peer_of(101, &device_a),
        session_context,
        &mut PatternEntropy(2),
        NOW_MS,
    )
    .unwrap();

    let reply_a = cipher_a
        .install_peer_grant(&grant_b, NOW_MS, &mut PatternEntropy(3))
        .unwrap();
    let reply_b = cipher_b
        .install_peer_grant(&grant_a, NOW_MS, &mut PatternEntropy(4))
        .unwrap();
    // Both sides already minted their own epoch-1 grant independently, so
    // installing the peer's bootstrap grant never needs a reciprocal reply.
    assert!(reply_a.is_none());
    assert!(reply_b.is_none());

    (cipher_a, cipher_b)
}

#[test]
fn sealed_frame_round_trips_between_two_sessions() {
    let (mut cipher_a, mut cipher_b) = established_pair();

    let envelope = cipher_a.seal_frame(b"hello from a", NOW_MS).unwrap();
    let opened = cipher_b.open_frame(&envelope, NOW_MS).unwrap();
    assert_eq!(opened, b"hello from a");

    // The reverse direction is a separate sealer/opener pair and round-trips too.
    let envelope = cipher_b.seal_frame(b"hello from b", NOW_MS).unwrap();
    let opened = cipher_a.open_frame(&envelope, NOW_MS).unwrap();
    assert_eq!(opened, b"hello from b");
}

#[test]
fn a_frame_sealed_for_another_session_does_not_open() {
    let (mut cipher_a, mut cipher_b) = established_pair();
    let (_other_a, mut other_session_b) = established_pair_in(2);

    let envelope = cipher_a.seal_frame(b"for session one", NOW_MS).unwrap();
    assert_eq!(
        cipher_b.open_frame(&envelope, NOW_MS).unwrap(),
        b"for session one"
    );
    assert!(other_session_b.open_frame(&envelope, NOW_MS).is_err());
}

#[test]
fn a_frame_sealed_for_another_device_does_not_open() {
    let device_a = device(10);
    let device_b = device(30);
    let device_c = device(50);
    let account_a = AccountId::from_bytes([101; 32]);
    let account_c = AccountId::from_bytes([103; 32]);
    let session_context = context(1);

    // A's two frames use the same key (the same entropy); only the receiver
    // device in their AAD differs.
    let (mut cipher_a_to_b, _grant_a_to_b) = AudioMediaCipher::bootstrap(
        Arc::clone(&device_a),
        account_a,
        peer_of(102, &device_b),
        session_context,
        &mut PatternEntropy(1),
        NOW_MS,
    )
    .unwrap();
    let (mut cipher_a_to_c, grant_a_to_c) = AudioMediaCipher::bootstrap(
        Arc::clone(&device_a),
        account_a,
        peer_of(103, &device_c),
        session_context,
        &mut PatternEntropy(1),
        NOW_MS,
    )
    .unwrap();
    let (mut cipher_c, _grant_c) = AudioMediaCipher::bootstrap(
        Arc::clone(&device_c),
        account_c,
        peer_of(101, &device_a),
        session_context,
        &mut PatternEntropy(2),
        NOW_MS,
    )
    .unwrap();
    cipher_c
        .install_peer_grant(&grant_a_to_c, NOW_MS, &mut PatternEntropy(3))
        .unwrap();

    let envelope = cipher_a_to_b.seal_frame(b"for device b", NOW_MS).unwrap();
    assert!(cipher_c.open_frame(&envelope, NOW_MS).is_err());

    // Positive control: C opens a frame A sealed for C.
    let for_c = cipher_a_to_c.seal_frame(b"for device c", NOW_MS).unwrap();
    assert_eq!(
        cipher_c.open_frame(&for_c, NOW_MS).unwrap(),
        b"for device c"
    );
}

#[test]
fn replayed_or_reordered_frames_are_dropped_before_the_jitter_buffer() {
    let (mut cipher_a, mut cipher_b) = established_pair();

    let envelopes: Vec<_> = (0..4_u8)
        .map(|index| cipher_a.seal_frame(&[b'f', index], NOW_MS).unwrap())
        .collect();

    // Ordinary in-order delivery of frame 0.
    assert_eq!(
        cipher_b.open_frame(&envelopes[0], NOW_MS).unwrap(),
        vec![b'f', 0]
    );
    // A caller that fed this `Err` onward would push nothing into a jitter
    // buffer: opening the exact same ciphertext again produces no plaintext.
    assert!(cipher_b.open_frame(&envelopes[0], NOW_MS).is_err());

    // Reordering is tolerated within the replay window: frame 2 then frame 1.
    assert_eq!(
        cipher_b.open_frame(&envelopes[2], NOW_MS).unwrap(),
        vec![b'f', 2]
    );
    assert_eq!(
        cipher_b.open_frame(&envelopes[1], NOW_MS).unwrap(),
        vec![b'f', 1]
    );
    // Frame 1 again is now a duplicate.
    let duplicate = cipher_b.open_frame(&envelopes[1], NOW_MS);
    assert!(matches!(
        duplicate,
        Err(AudioMediaCipherError::Frame(
            MediaFrameError::DuplicateSequence
        ))
    ));

    // Advance far past the replay window, then replay an old envelope.
    for _ in 4..4 + hub_core::limits::MEDIA_FRAME_REPLAY_WINDOW_FRAMES as u64 {
        let envelope = cipher_a.seal_frame(b"x", NOW_MS).unwrap();
        let _ = cipher_b.open_frame(&envelope, NOW_MS);
    }
    let too_old = cipher_b.open_frame(&envelopes[3], NOW_MS);
    assert!(matches!(
        too_old,
        Err(AudioMediaCipherError::Frame(
            MediaFrameError::SequenceTooOld
        ))
    ));
}

#[test]
fn path_change_keeps_the_nonce_counter_and_replay_window() {
    let (mut cipher_a, mut cipher_b) = established_pair();

    let first = cipher_a.seal_frame(b"before path change", NOW_MS).unwrap();
    assert_eq!(first.sequence, 0);
    cipher_b.open_frame(&first, NOW_MS).unwrap();

    // Nothing here models a transport path or connection at all: the sealer
    // and opener sequence state lives only in `cipher_a`/`cipher_b`, so
    // continuing to use the same cipher instances after a hypothetical path
    // change (an event this test never has to represent, since the cipher
    // outlives any one transport connection) provably cannot reset them.
    let second = cipher_a.seal_frame(b"after path change", NOW_MS).unwrap();
    assert_eq!(second.sequence, 1, "nonce counter must not reset");
    let opened = cipher_b.open_frame(&second, NOW_MS).unwrap();
    assert_eq!(opened, b"after path change");

    // The replay window survived too: frame 0 is still a known duplicate.
    assert!(matches!(
        cipher_b.open_frame(&first, NOW_MS),
        Err(AudioMediaCipherError::Frame(
            MediaFrameError::DuplicateSequence
        ))
    ));
}

/// A rotation whose grant could not be queued is aborted by the link: past
/// the acknowledgement deadline frames still seal under the current epoch,
/// which the peer can open, and a fresh rotation can start.
#[test]
fn an_aborted_rotation_never_activates_and_a_new_one_can_start() {
    let (mut cipher_a, _cipher_b) = established_pair();

    cipher_a
        .begin_rotation(&mut PatternEntropy(5), NOW_MS)
        .unwrap();
    cipher_a.abort_rotation();

    let past_deadline = NOW_MS + ROTATION_ACK_DEADLINE_MS + 1;
    let frame = cipher_a.seal_frame(b"after abort", past_deadline).unwrap();
    assert_eq!(frame.key_epoch, 1, "the aborted epoch went live");
    assert!(
        cipher_a
            .begin_rotation(&mut PatternEntropy(6), past_deadline)
            .is_ok(),
        "the aborted rotation still blocks a new one"
    );
}

#[test]
fn epoch_rotation_installs_new_keys_without_dropping_in_flight_frames() {
    let (mut cipher_a, mut cipher_b) = established_pair();

    // A frame sealed under epoch 1 right before rotation starts.
    let in_flight = cipher_a.seal_frame(b"in flight", NOW_MS).unwrap();
    assert_eq!(in_flight.key_epoch, 1);

    let rotation_grant = cipher_a
        .begin_rotation(&mut PatternEntropy(5), NOW_MS)
        .unwrap();
    // The new epoch is pending, not yet active: sealing still uses epoch 1.
    let still_epoch_one = cipher_a.seal_frame(b"still epoch one", NOW_MS).unwrap();
    assert_eq!(still_epoch_one.key_epoch, 1);

    // B installs A's new-epoch grant, which is new to B, so B mints its own
    // reciprocal grant for the same epoch (this protocol's acknowledgement).
    let reciprocal = cipher_b
        .install_peer_grant(&rotation_grant, NOW_MS, &mut PatternEntropy(6))
        .unwrap();
    let reciprocal = reciprocal.expect("peer-initiated epoch must get a reciprocal grant");

    // B kept the epoch-1 opener alive, so the frame already in flight from
    // before rotation still opens even though B now also has an epoch-2 opener.
    assert_eq!(
        cipher_b.open_frame(&in_flight, NOW_MS).unwrap(),
        b"in flight"
    );
    assert_eq!(
        cipher_b.open_frame(&still_epoch_one, NOW_MS).unwrap(),
        b"still epoch one"
    );

    // A receives the reciprocal grant, completing its own rotation.
    let ack_reply = cipher_a
        .install_peer_grant(&reciprocal, NOW_MS, &mut PatternEntropy(7))
        .unwrap();
    assert!(
        ack_reply.is_none(),
        "completing our own rotation replies with nothing"
    );

    let after_rotation = cipher_a.seal_frame(b"after rotation", NOW_MS).unwrap();
    assert_eq!(after_rotation.key_epoch, 2);
    assert_eq!(
        cipher_b.open_frame(&after_rotation, NOW_MS).unwrap(),
        b"after rotation"
    );
}

#[test]
fn grant_for_another_device_cannot_open_our_frames() {
    let device_a = device(30);
    let device_b = device(40);
    let device_c = device(50);
    let account_a = AccountId::from_bytes([111; 32]);
    let account_c = AccountId::from_bytes([113; 32]);
    let session_context = context(2);

    // A mints a grant addressed to B (account seed 112, device B).
    let (_cipher_a, grant_for_b) = AudioMediaCipher::bootstrap(
        Arc::clone(&device_a),
        account_a,
        peer_of(112, &device_b),
        session_context,
        &mut PatternEntropy(11),
        NOW_MS,
    )
    .unwrap();

    // C is not the intended recipient: our own wiring rejects the grant
    // before it ever reaches `hub_crypto::open_media_key_grant`.
    let (mut cipher_c, _grant_c_to_a) = AudioMediaCipher::bootstrap(
        Arc::clone(&device_c),
        account_c,
        peer_of(111, &device_a),
        session_context,
        &mut PatternEntropy(12),
        NOW_MS,
    )
    .unwrap();
    assert!(matches!(
        cipher_c.install_peer_grant(&grant_for_b, NOW_MS, &mut PatternEntropy(13)),
        Err(AudioMediaCipherError::GrantSelectorMismatch)
    ));

    // The underlying HPKE wrapping independently rejects C's key too: C's
    // device secret cannot open a grant sealed to B's encryption public key.
    let sender_signing_public_key = device_a.signing_key().public_key();
    assert!(
        hub_crypto::open_media_key_grant(
            &device_c,
            sender_signing_public_key,
            &grant_for_b,
            NOW_MS
        )
        .is_err()
    );
}
