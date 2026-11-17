//! One link's video keys (`docs/design/screen-share.md`, "Media keys"): a
//! random key per link and direction, sealed to the receiving device (HPKE)
//! and signed by the sending one, granted on the link's control stream and
//! rotated every 60 seconds, built from the same primitives as the audio
//! cipher but kept apart from it: its own key, epochs, sequence and nonce
//! counter, under the link's video session id.
//!
//! A new key's epoch follows the link's last, so a receiver takes a grant
//! only for an epoch above the one it holds. A frame that arrives before its
//! key's grant -- the grant and the frame travel on different streams -- is
//! held, a few at most, until the grant comes.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use hub_core::{
    audio_media::{MediaFrameAad, MediaKeyGrantAad, SignedMediaKeyGrant},
    ids::{AccountId, AudioSessionId, EncryptionKeyId, RoomChannelId, RoomId},
    limits::MEDIA_KEY_GRANT_LIFETIME_MS,
    video_media::{EncryptedVideoFrame, VideoFrameError, VideoFrameHeader},
    wire::{WireVersion, derive_encryption_key_id},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, MediaFrameError, MediaFrameKey, MediaFrameOpener,
    MediaFrameSealer, OsEntropy, open_media_key_grant, seal_media_key_grant,
};
use tokio::time::Instant;

use super::{carrier::CarrierPeer, frame::ShareFrame};

/// How long a rotated-out key still opens frames in flight.
const PREVIOUS_KEY_GRACE: Duration = Duration::from_secs(5);
/// How long a sender waits after granting a new key before sealing with it,
/// so the grant, on the control stream, arrives first.
pub(super) const KEY_SWITCH_DELAY: Duration = Duration::from_secs(2);
/// Frames held for a key whose grant has not arrived, at most.
const HELD_FRAMES: usize = 8;
/// Bytes of held frames, at most.
const HELD_BYTES: usize = 8 * 1024 * 1024;

/// What one link's video keys bind: its video session, the frames' scope,
/// this device and the peer at the other end.
#[derive(Clone)]
pub(super) struct LinkKeys {
    pub(super) local_device: Arc<DeviceKeyBundle>,
    pub(super) local_account_id: AccountId,
    pub(super) peer: CarrierPeer,
    pub(super) session_id: AudioSessionId,
    pub(super) room_id: RoomId,
    pub(super) channel_id: RoomChannelId,
}

/// Seals frames for one link in this device's direction.
pub(super) struct VideoSealer {
    keys: LinkKeys,
    peer_encryption_key_id: EncryptionKeyId,
    sealer: MediaFrameSealer,
    next_sequence: u64,
    next_grant_sequence: u64,
    /// A rotated key, sealing from when the switch is due.
    pending: Option<(MediaFrameSealer, Instant)>,
}

impl VideoSealer {
    /// A fresh key at `epoch`, and its grant to send before any frame.
    pub(super) fn new(
        keys: LinkKeys,
        epoch: u32,
        now_ms: u64,
    ) -> Result<(Self, SignedMediaKeyGrant), VideoKeyError> {
        let peer_encryption_key_id = derive_encryption_key_id(&keys.peer.encryption_public_key);
        let key = MediaFrameKey::generate(&mut OsEntropy)?;
        let grant = grant(&keys, peer_encryption_key_id, epoch, 1, now_ms, &key)?;
        let sealer = MediaFrameSealer::new(key, epoch)?;
        Ok((
            Self {
                keys,
                peer_encryption_key_id,
                sealer,
                next_sequence: 0,
                next_grant_sequence: 2,
                pending: None,
            },
            grant,
        ))
    }

    /// A new key at `epoch`, sealing from `switch_at` on, and its grant.
    pub(super) fn rotate(
        &mut self,
        epoch: u32,
        now_ms: u64,
        switch_at: Instant,
    ) -> Result<SignedMediaKeyGrant, VideoKeyError> {
        let key = MediaFrameKey::generate(&mut OsEntropy)?;
        let sequence = self.next_grant_sequence;
        self.next_grant_sequence = sequence.saturating_add(1);
        let grant = grant(
            &self.keys,
            self.peer_encryption_key_id,
            epoch,
            sequence,
            now_ms,
            &key,
        )?;
        self.pending = Some((MediaFrameSealer::new(key, epoch)?, switch_at));
        Ok(grant)
    }

    /// Drops a rotated key whose grant never left this device, so it never
    /// seals a frame the peer cannot open.
    pub(super) fn abort_rotation(&mut self) {
        self.pending = None;
    }

    /// Seals `frame` for this link under the current key.
    pub(super) fn seal(
        &mut self,
        frame: &ShareFrame,
        now: Instant,
    ) -> Result<EncryptedVideoFrame, VideoKeyError> {
        if self.pending.as_ref().is_some_and(|(_, at)| now >= *at)
            && let Some((sealer, _)) = self.pending.take()
        {
            self.sealer = sealer;
            self.next_sequence = 0;
        }
        let origin = &frame.origin;
        let aad = MediaFrameAad {
            version: WireVersion::new(),
            room_id: self.keys.room_id,
            channel_id: self.keys.channel_id,
            session_id: self.keys.session_id,
            sender_device_id: self.keys.local_device.device_id(),
            receiver_device_id: self.keys.peer.peer.device_id,
            key_epoch: self.sealer.epoch(),
            sequence: self.next_sequence,
            codec: origin.codec,
        };
        let (sequence, ciphertext) = self.sealer.seal(&aad, &frame.plaintext)?;
        self.next_sequence = sequence.saturating_add(1);
        let header = VideoFrameHeader {
            codec: origin.codec,
            flags: origin.flags,
            track: origin.track.code(),
            encoding: origin.encoding,
            generation: origin.generation,
            key_epoch: aad.key_epoch,
            sequence,
            capture_timestamp_us: origin.capture_timestamp_us,
            ciphertext_len: 0,
        };
        Ok(EncryptedVideoFrame::new(header, ciphertext)?)
    }
}

fn grant(
    keys: &LinkKeys,
    peer_encryption_key_id: EncryptionKeyId,
    epoch: u32,
    grant_sequence: u64,
    now_ms: u64,
    key: &MediaFrameKey,
) -> Result<SignedMediaKeyGrant, VideoKeyError> {
    let aad = MediaKeyGrantAad {
        version: WireVersion::new(),
        room_id: keys.room_id,
        channel_id: keys.channel_id,
        session_id: keys.session_id,
        sender_account_id: keys.local_account_id,
        sender_device_id: keys.local_device.device_id(),
        sender_device_generation: keys.local_device.generation(),
        receiver_account_id: keys.peer.peer.account_id,
        receiver_device_id: keys.peer.peer.device_id,
        receiver_device_generation: keys.peer.device_generation,
        receiver_encryption_key_id: peer_encryption_key_id,
        key_epoch: epoch,
        grant_sequence,
        issued_at_ms: now_ms,
        expires_at_ms: now_ms.saturating_add(MEDIA_KEY_GRANT_LIFETIME_MS),
    };
    Ok(seal_media_key_grant(
        &keys.local_device,
        keys.peer.encryption_public_key,
        aad,
        key,
        &mut OsEntropy,
    )?)
}

/// What became of one frame handed to [`VideoOpeners::open`].
pub(super) enum Opened {
    Plaintext(VideoFrameHeader, Vec<u8>),
    /// Kept until its key's grant arrives.
    Held,
    Dropped,
}

/// Opens the frames one link carries in the peer's direction.
pub(super) struct VideoOpeners {
    keys: LinkKeys,
    current: Option<MediaFrameOpener>,
    previous: Option<(MediaFrameOpener, Instant)>,
    held: VecDeque<EncryptedVideoFrame>,
    held_bytes: usize,
}

impl VideoOpeners {
    /// `keys`' `local_device` receives; its `peer` sends.
    pub(super) fn new(keys: LinkKeys) -> Self {
        Self {
            keys,
            current: None,
            previous: None,
            held: VecDeque::new(),
            held_bytes: 0,
        }
    }

    /// Takes the peer's grant for a new epoch; returns the held frames it
    /// opens. A grant for an epoch not above the current one changes
    /// nothing.
    pub(super) fn install(
        &mut self,
        grant: &SignedMediaKeyGrant,
        now_ms: u64,
        now: Instant,
    ) -> Result<Vec<(VideoFrameHeader, Vec<u8>)>, VideoKeyError> {
        let aad = grant.unsigned.aad;
        let local = &self.keys.local_device;
        let peer = &self.keys.peer;
        if aad.session_id != self.keys.session_id
            || aad.room_id != self.keys.room_id
            || aad.channel_id != self.keys.channel_id
            || aad.sender_account_id != peer.peer.account_id
            || aad.sender_device_id != peer.peer.device_id
            || aad.sender_device_generation != peer.device_generation
            || aad.receiver_account_id != self.keys.local_account_id
            || aad.receiver_device_id != local.device_id()
            || aad.receiver_device_generation != local.generation()
        {
            return Err(VideoKeyError::GrantMismatch);
        }
        if self
            .current
            .as_ref()
            .is_some_and(|opener| aad.key_epoch <= opener.epoch())
        {
            return Ok(Vec::new());
        }
        let key = open_media_key_grant(local, peer.signing_public_key, grant, now_ms)?;
        let opener = MediaFrameOpener::new(key, aad.key_epoch)?;
        if let Some(previous) = self.current.replace(opener) {
            self.previous = Some((previous, now + PREVIOUS_KEY_GRACE));
        }
        let held: Vec<EncryptedVideoFrame> = self.held.drain(..).collect();
        self.held_bytes = 0;
        let mut opened = Vec::new();
        for frame in held {
            if let Opened::Plaintext(header, plaintext) = self.open(frame, now) {
                opened.push((header, plaintext));
            }
        }
        Ok(opened)
    }

    /// Opens `frame`, holds it for a key still to come, or drops it: a
    /// duplicate, one reordered too far, one under an epoch already passed,
    /// or a forgery.
    pub(super) fn open(&mut self, frame: EncryptedVideoFrame, now: Instant) -> Opened {
        if self
            .previous
            .as_ref()
            .is_some_and(|(_, until)| now >= *until)
        {
            self.previous = None;
        }
        let header = frame.header;
        let aad = MediaFrameAad {
            version: WireVersion::new(),
            room_id: self.keys.room_id,
            channel_id: self.keys.channel_id,
            session_id: self.keys.session_id,
            sender_device_id: self.keys.peer.peer.device_id,
            receiver_device_id: self.keys.local_device.device_id(),
            key_epoch: header.key_epoch,
            sequence: header.sequence,
            codec: header.codec,
        };
        let opener = match (&mut self.current, &mut self.previous) {
            (Some(current), _) if current.epoch() == header.key_epoch => Some(current),
            (_, Some((previous, _))) if previous.epoch() == header.key_epoch => Some(previous),
            _ => None,
        };
        if let Some(opener) = opener {
            return match opener.open(&aad, header.sequence, &frame.ciphertext) {
                Ok(plaintext) => Opened::Plaintext(header, plaintext),
                Err(_) => Opened::Dropped,
            };
        }
        let ahead = self
            .current
            .as_ref()
            .is_none_or(|current| header.key_epoch > current.epoch());
        if !ahead {
            return Opened::Dropped;
        }
        self.held_bytes = self.held_bytes.saturating_add(frame.ciphertext.len());
        self.held.push_back(frame);
        while self.held.len() > HELD_FRAMES || self.held_bytes > HELD_BYTES {
            let Some(oldest) = self.held.pop_front() else {
                break;
            };
            self.held_bytes = self.held_bytes.saturating_sub(oldest.ciphertext.len());
        }
        Opened::Held
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum VideoKeyError {
    #[error("the video key grant does not key this link's peer direction")]
    GrantMismatch,
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Frame(#[from] MediaFrameError),
    #[error(transparent)]
    Carrier(#[from] VideoFrameError),
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use hub_core::{
        ids::{AccountId, AudioSessionId, DeviceId, RoomChannelId, RoomId},
        video_media::{
            SignedVideoFrame, StreamPeer, VideoFrameFlags, VideoFrameOrigin, video_payload_digest,
        },
        wire::{AudioCodecProfile, Ed25519Signature, WireVersion},
    };
    use hub_crypto::{DeviceKeyBundle, OsEntropy};
    use tokio::time::Instant;

    use super::{KEY_SWITCH_DELAY, LinkKeys, Opened, VideoOpeners, VideoSealer};
    use crate::audio_runtime::{
        runtime_time_ms,
        screen_share::{carrier::CarrierPeer, frame::ShareFrame},
    };

    struct Device {
        account_id: AccountId,
        keys: Arc<DeviceKeyBundle>,
    }

    fn device(account: u8) -> Device {
        Device {
            account_id: AccountId::from_bytes([account; 32]),
            keys: Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap()),
        }
    }

    fn carrier_peer(device: &Device) -> CarrierPeer {
        CarrierPeer {
            peer: StreamPeer {
                account_id: device.account_id,
                device_id: device.keys.device_id(),
            },
            device_generation: device.keys.generation(),
            signing_public_key: device.keys.signing_key().public_key(),
            encryption_public_key: device.keys.encryption_key().public_key(),
        }
    }

    /// The keys of `local`'s link to `peer` in session `session`.
    fn link(local: &Device, peer: &Device, session: u8) -> LinkKeys {
        LinkKeys {
            local_device: Arc::clone(&local.keys),
            local_account_id: local.account_id,
            peer: carrier_peer(peer),
            session_id: AudioSessionId::from_bytes([session; 16]),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
        }
    }

    fn frame(sequence: u64) -> ShareFrame {
        let payload = vec![0x42; 64];
        let origin = VideoFrameOrigin {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            sharer_device_id: DeviceId::from_bytes([3; 32]),
            generation: 7,
            track: hub_core::video_media::TrackKind::SCREEN,
            encoding: 0,
            temporal: 0,
            sequence,
            depends_on: if sequence == 0 { 0 } else { sequence - 1 },
            capture_timestamp_us: sequence,
            capture_unix_us: 1,
            flags: if sequence == 0 {
                VideoFrameFlags::KEYFRAME
            } else {
                VideoFrameFlags::NONE
            },
            codec: AudioCodecProfile::VP8,
            payload_digest: video_payload_digest(&payload),
        };
        let signed = SignedVideoFrame {
            origin,
            signature: Ed25519Signature::from_bytes([9; 64]),
            payload,
        };
        ShareFrame::parse(signed.encode().unwrap()).unwrap()
    }

    fn now_ms() -> u64 {
        runtime_time_ms().unwrap()
    }

    #[test]
    fn a_frame_opens_only_on_its_own_link_in_its_own_direction() {
        let (alice, bob, carol) = (device(0x11), device(0x12), device(0x13));
        let now = Instant::now();
        let (mut sealer, grant) = VideoSealer::new(link(&alice, &bob, 7), 1, now_ms()).unwrap();
        let mut openers = VideoOpeners::new(link(&bob, &alice, 7));
        assert!(openers.install(&grant, now_ms(), now).unwrap().is_empty());

        let original = frame(0);
        let sealed = sealer.seal(&original, now).unwrap();
        assert_eq!(sealed.header.key_epoch, 1);
        assert_eq!(sealed.header.codec, AudioCodecProfile::VP8);
        match openers.open(sealed.clone(), now) {
            Opened::Plaintext(header, plaintext) => {
                assert_eq!(header, sealed.header);
                assert_eq!(plaintext, original.plaintext);
            }
            _ => panic!("the frame did not open"),
        }
        // Not twice, and not with a flipped bit.
        assert!(matches!(openers.open(sealed.clone(), now), Opened::Dropped));
        let mut flipped = sealer.seal(&frame(1), now).unwrap();
        flipped.ciphertext[0] ^= 1;
        assert!(matches!(openers.open(flipped, now), Opened::Dropped));

        // The grant keys Bob's side of this link only: not Carol's, not
        // another session's, and not the other direction.
        let mut carol_openers = VideoOpeners::new(link(&carol, &alice, 7));
        assert!(carol_openers.install(&grant, now_ms(), now).is_err());
        let mut other_session = VideoOpeners::new(link(&bob, &alice, 8));
        assert!(other_session.install(&grant, now_ms(), now).is_err());
        let mut reverse = VideoOpeners::new(link(&alice, &bob, 7));
        assert!(reverse.install(&grant, now_ms(), now).is_err());
    }

    #[test]
    fn a_frame_of_a_codec_this_build_does_not_know_opens() {
        // MD-1: the AAD's codec binds the frame to its selector; it is not a
        // decode decision, so a later codec's frame reaches the viewer.
        let (alice, bob) = (device(0x61), device(0x62));
        let now = Instant::now();
        let (mut sealer, grant) = VideoSealer::new(link(&alice, &bob, 7), 1, now_ms()).unwrap();
        let mut openers = VideoOpeners::new(link(&bob, &alice, 7));
        assert!(openers.install(&grant, now_ms(), now).unwrap().is_empty());

        let mut original = frame(0);
        original.origin.codec = AudioCodecProfile::from_code(77).unwrap();
        let sealed = sealer.seal(&original, now).unwrap();
        match openers.open(sealed, now) {
            Opened::Plaintext(header, plaintext) => {
                assert_eq!(header.codec, original.origin.codec);
                assert_eq!(plaintext, original.plaintext);
            }
            _ => panic!("a frame of a codec this build does not know did not open"),
        }
    }

    #[test]
    fn a_frame_ahead_of_its_grant_waits_for_it() {
        let (alice, bob) = (device(0x21), device(0x22));
        let now = Instant::now();
        let (mut sealer, grant) = VideoSealer::new(link(&alice, &bob, 7), 1, now_ms()).unwrap();
        let mut openers = VideoOpeners::new(link(&bob, &alice, 7));
        for sequence in 0..10 {
            let sealed = sealer.seal(&frame(sequence), now).unwrap();
            assert!(matches!(openers.open(sealed, now), Opened::Held));
        }
        // Eight at most wait: the newest.
        let opened = openers.install(&grant, now_ms(), now).unwrap();
        let sequences: Vec<u64> = opened.iter().map(|(header, _)| header.sequence).collect();
        assert_eq!(sequences, (2..10).collect::<Vec<u64>>());
    }

    #[test]
    fn a_rotated_key_takes_over_at_its_switch_and_the_old_one_opens_what_is_in_flight() {
        let (alice, bob) = (device(0x31), device(0x32));
        let now = Instant::now();
        let (mut sealer, first) = VideoSealer::new(link(&alice, &bob, 7), 1, now_ms()).unwrap();
        let mut openers = VideoOpeners::new(link(&bob, &alice, 7));
        openers.install(&first, now_ms(), now).unwrap();

        let second = sealer.rotate(2, now_ms(), now + KEY_SWITCH_DELAY).unwrap();
        let before_switch = sealer.seal(&frame(0), now).unwrap();
        assert_eq!(before_switch.header.key_epoch, 1);
        let after_switch = sealer.seal(&frame(1), now + KEY_SWITCH_DELAY).unwrap();
        assert_eq!(after_switch.header.key_epoch, 2);
        assert_eq!(after_switch.header.sequence, 0);

        // The new key's frame waits for its grant; the old key still opens.
        assert!(matches!(openers.open(after_switch, now), Opened::Held));
        assert_eq!(openers.install(&second, now_ms(), now).unwrap().len(), 1);
        assert!(matches!(
            openers.open(before_switch.clone(), now),
            Opened::Plaintext(..)
        ));
        let late = sealer.seal(&frame(2), now + KEY_SWITCH_DELAY).unwrap();
        assert!(matches!(openers.open(late, now), Opened::Plaintext(..)));
        // An older grant changes nothing.
        assert!(openers.install(&first, now_ms(), now).unwrap().is_empty());

        // Past its grace, the old key opens nothing more.
        let (mut old_sealer, old_grant) =
            VideoSealer::new(link(&alice, &bob, 9), 1, now_ms()).unwrap();
        let mut old_openers = VideoOpeners::new(link(&bob, &alice, 9));
        old_openers.install(&old_grant, now_ms(), now).unwrap();
        let in_flight = old_sealer.seal(&frame(0), now).unwrap();
        let newer = old_sealer.rotate(2, now_ms(), now).unwrap();
        old_openers.install(&newer, now_ms(), now).unwrap();
        let much_later = now + Duration::from_secs(10);
        assert!(matches!(
            old_openers.open(in_flight, much_later),
            Opened::Dropped
        ));
    }

    #[test]
    fn one_sealer_counts_every_lane_of_a_link_direction() {
        // SEC-9: one sealer per link direction owns the hop sequence, so two
        // interleaving lanes never repeat a nonce.
        let (alice, bob) = (device(0x51), device(0x52));
        let now = Instant::now();
        let (mut sealer, _grant) = VideoSealer::new(link(&alice, &bob, 7), 1, now_ms()).unwrap();
        let mut sequences = Vec::new();
        for (index, (track, encoding)) in [
            (hub_core::video_media::TrackKind::SCREEN, 0),
            (hub_core::video_media::TrackKind::CAMERA, 0),
            (hub_core::video_media::TrackKind::CAMERA, 1),
            (hub_core::video_media::TrackKind::SCREEN, 0),
        ]
        .into_iter()
        .enumerate()
        {
            let mut frame = frame(index as u64);
            frame.origin.track = track;
            frame.origin.encoding = encoding;
            let sealed = sealer.seal(&frame, now).unwrap();
            sequences.push(sealed.header.sequence);
        }
        assert_eq!(sequences, [0, 1, 2, 3]);
    }

    #[test]
    fn a_rotation_whose_grant_never_left_never_seals() {
        let (alice, bob) = (device(0x41), device(0x42));
        let now = Instant::now();
        let (mut sealer, _) = VideoSealer::new(link(&alice, &bob, 7), 1, now_ms()).unwrap();
        sealer.rotate(2, now_ms(), now).unwrap();
        sealer.abort_rotation();
        let sealed = sealer.seal(&frame(0), now + KEY_SWITCH_DELAY).unwrap();
        assert_eq!(sealed.header.key_epoch, 1);
    }
}
