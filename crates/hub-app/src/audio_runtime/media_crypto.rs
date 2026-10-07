//! Per-recipient live-audio media-frame encryption for one pairwise
//! live-audio session (`docs/mvp-plan.md` section 3.7).
//!
//! [`AudioMediaCipher`] owns this session's outgoing [`MediaFrameSealer`]
//! and the incoming [`MediaFrameOpener`]s for the session's one peer
//! device, plus the media-frame key grants that install them. It is built
//! once per session and outlives any transport-level reconnection within
//! it: nothing here ever reconstructs the sealer, so a path change never
//! resets its nonce counter or the opener's replay window. Key epochs
//! rotate through [`AudioMediaCipher::begin_rotation`]: the new sealer only
//! becomes active once the peer's matching grant proves it is ready (an
//! implicit acknowledgement carried by the ordinary reciprocal grant, not a
//! separate wire message), or [`AudioMediaCipher::activate_due_rotation`]'s
//! bounded deadline elapses, and the immediately-previous epoch's opener is
//! kept briefly so frames already in flight under the old key still decrypt.
//!
//! `room_id`/`channel_id` here are a deliberate stand-in. Today's live-audio
//! session (`hub_core::audio::AudioSessionContext`/`AudioScope`) carries an
//! optional room and no channel at all, while the already-shipped AAD
//! shapes ([`MediaKeyGrantAad`]/[`MediaFrameAad`]) require both non-zero.
//! Both peers derive the same values deterministically from
//! `context.session_id` (and the real `room_id` when the call is
//! room-scoped), so the AAD still binds correctly without hub-core needing
//! a new channel concept for this slice; see the V2 report for follow-up.
//!
//! A Space voice link (plan slice V5b) needs no stand-in: its cipher is
//! bound to the link's media session id and the room and voice channel its
//! hellos name ([`AudioMediaCipher::bootstrap_in`]).

use std::sync::Arc;

use hub_core::{
    audio::AudioSessionContext,
    audio_media::{EncryptedMediaDatagram, MediaFrameAad, MediaKeyGrantAad, SignedMediaKeyGrant},
    ids::{AccountId, AudioSessionId, DeviceId, EncryptionKeyId, RoomChannelId, RoomId},
    limits::MEDIA_KEY_GRANT_LIFETIME_MS,
    wire::{
        AudioCodecProfile, Ed25519PublicKey, WireVersion, X25519PublicKey, derive_encryption_key_id,
    },
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, MediaFrameError, MediaFrameKey,
    MediaFrameOpener, MediaFrameSealer, open_media_key_grant, seal_media_key_grant,
};

/// How long the immediately-previous key epoch's opener stays installed
/// after a rotation, so frames already in flight under the old key still
/// decrypt instead of being dropped as [`AudioMediaCipherError::NoMatchingOpener`].
const PREVIOUS_OPENER_GRACE_MS: u64 = 5_000;
/// How long [`AudioMediaCipher::begin_rotation`] waits for the peer's
/// matching grant before switching to the new sealer unacknowledged.
const ROTATION_ACK_DEADLINE_MS: u64 = 5_000;
const MEDIA_SCOPE_ROOM_DOMAIN: &str = "hub.live-audio-media-scope-room.v1";
const MEDIA_SCOPE_CHANNEL_DOMAIN: &str = "hub.live-audio-media-scope-channel.v1";

/// The pairwise session's one peer device, as known from the session's
/// negotiated parameters and active-device manifest entry.
#[derive(Clone, Copy)]
pub(super) struct MediaPeer {
    pub(super) account_id: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    pub(super) signing_public_key: Ed25519PublicKey,
    pub(super) encryption_public_key: X25519PublicKey,
}

/// What one cipher's grants and frames are bound to: its session, the room
/// and channel of their AAD and the codec its frames carry.
#[derive(Clone, Copy)]
pub(super) struct MediaScope {
    pub(super) session_id: AudioSessionId,
    pub(super) room_id: RoomId,
    pub(super) channel_id: RoomChannelId,
    pub(super) codec: AudioCodecProfile,
}

struct PendingRotation {
    sealer: MediaFrameSealer,
    target_epoch: u32,
    deadline_ms: u64,
}

/// Per-session encrypted live-audio media-frame state for one peer device.
///
/// Construct once with [`Self::bootstrap`] and keep it alive for the
/// session's whole life, independent of any one transport connection.
pub(super) struct AudioMediaCipher {
    local_device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    peer: MediaPeer,
    peer_encryption_key_id: EncryptionKeyId,
    session_id: AudioSessionId,
    room_id: RoomId,
    channel_id: RoomChannelId,
    codec: AudioCodecProfile,

    next_grant_sequence: u64,
    next_send_sequence: u64,
    sealer: MediaFrameSealer,
    pending_rotation: Option<PendingRotation>,

    opener: Option<MediaFrameOpener>,
    previous_opener: Option<MediaFrameOpener>,
    previous_opener_deadline_ms: u64,
}

impl AudioMediaCipher {
    /// Builds this session's cipher and mints the epoch-1 grant to send to
    /// the peer on the reliable control stream. The cipher cannot open
    /// incoming frames until [`Self::install_peer_grant`] processes the
    /// peer's own epoch-1 grant; [`Self::open_frame`] returns
    /// [`AudioMediaCipherError::NoMatchingOpener`] until then.
    pub(super) fn bootstrap(
        local_device: Arc<DeviceKeyBundle>,
        local_account_id: AccountId,
        peer: MediaPeer,
        context: AudioSessionContext,
        entropy: &mut impl EntropySource,
        now_ms: u64,
    ) -> Result<(Self, SignedMediaKeyGrant), AudioMediaCipherError> {
        let (room_id, channel_id) = derive_media_scope(context);
        let scope = MediaScope {
            session_id: context.session_id,
            room_id,
            channel_id,
            codec: context.codec_profile,
        };
        Self::bootstrap_in(local_device, local_account_id, peer, scope, entropy, now_ms)
    }

    /// [`Self::bootstrap`] for a cipher bound to `scope` as given: a Space
    /// voice link's media session id, room and voice channel.
    pub(super) fn bootstrap_in(
        local_device: Arc<DeviceKeyBundle>,
        local_account_id: AccountId,
        peer: MediaPeer,
        scope: MediaScope,
        entropy: &mut impl EntropySource,
        now_ms: u64,
    ) -> Result<(Self, SignedMediaKeyGrant), AudioMediaCipherError> {
        let MediaScope {
            session_id,
            room_id,
            channel_id,
            codec,
        } = scope;
        let peer_encryption_key_id = derive_encryption_key_id(&peer.encryption_public_key);
        let key = MediaFrameKey::generate(entropy)?;
        // Built directly rather than through `Self::grant_aad`: no `Self`
        // exists yet, since `key` still has to seal this very grant before
        // it moves into the sealer below.
        let expires_at_ms = now_ms
            .checked_add(MEDIA_KEY_GRANT_LIFETIME_MS)
            .ok_or(AudioMediaCipherError::ClockOverflow)?;
        let aad = MediaKeyGrantAad {
            version: WireVersion::new(),
            room_id,
            channel_id,
            session_id,
            sender_account_id: local_account_id,
            sender_device_id: local_device.device_id(),
            sender_device_generation: local_device.generation(),
            receiver_account_id: peer.account_id,
            receiver_device_id: peer.device_id,
            receiver_device_generation: peer.device_generation,
            receiver_encryption_key_id: peer_encryption_key_id,
            key_epoch: 1,
            grant_sequence: 1,
            issued_at_ms: now_ms,
            expires_at_ms,
        };
        let grant = seal_media_key_grant(
            &local_device,
            peer.encryption_public_key,
            aad,
            &key,
            entropy,
        )?;
        let sealer = MediaFrameSealer::new(key, 1)?;
        let cipher = Self {
            local_device,
            local_account_id,
            peer,
            peer_encryption_key_id,
            session_id,
            room_id,
            channel_id,
            codec,
            next_grant_sequence: 2,
            next_send_sequence: 0,
            sealer,
            pending_rotation: None,
            opener: None,
            previous_opener: None,
            previous_opener_deadline_ms: 0,
        };
        Ok((cipher, grant))
    }

    /// Verifies and opens a media-frame key grant received from the peer on
    /// the control stream, installing a new opener for its epoch. Returns
    /// this cipher's own reciprocal grant when the peer's epoch is new to
    /// us and we had not already started rotating to it; receiving that
    /// reciprocal grant back is this protocol's acknowledgement, so the
    /// caller only has to send whatever this returns.
    pub(super) fn install_peer_grant(
        &mut self,
        grant: &SignedMediaKeyGrant,
        now_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<Option<SignedMediaKeyGrant>, AudioMediaCipherError> {
        let aad = grant.unsigned.aad;
        if aad.session_id != self.session_id
            || aad.room_id != self.room_id
            || aad.channel_id != self.channel_id
            || aad.sender_account_id != self.peer.account_id
            || aad.sender_device_id != self.peer.device_id
            || aad.sender_device_generation != self.peer.device_generation
            || aad.receiver_account_id != self.local_account_id
            || aad.receiver_device_id != self.local_device.device_id()
            || aad.receiver_device_generation != self.local_device.generation()
        {
            return Err(AudioMediaCipherError::GrantSelectorMismatch);
        }
        let epoch = aad.key_epoch;
        let already_installed = self
            .opener
            .as_ref()
            .is_some_and(|opener| epoch <= opener.epoch());
        if already_installed {
            return Ok(None);
        }

        let key = open_media_key_grant(
            &self.local_device,
            self.peer.signing_public_key,
            grant,
            now_ms,
        )?;
        let new_opener = MediaFrameOpener::new(key, epoch)?;
        self.previous_opener = self.opener.replace(new_opener);
        self.previous_opener_deadline_ms = now_ms.saturating_add(PREVIOUS_OPENER_GRACE_MS);

        let completes_our_rotation = self
            .pending_rotation
            .as_ref()
            .is_some_and(|pending| pending.target_epoch == epoch);
        if completes_our_rotation {
            if let Some(pending) = self.pending_rotation.take() {
                self.sealer = pending.sealer;
                self.next_send_sequence = 0;
            }
            return Ok(None);
        }

        let is_new_peer_initiated_epoch =
            epoch > self.sealer.epoch() && self.pending_rotation.is_none();
        if !is_new_peer_initiated_epoch {
            return Ok(None);
        }
        let new_key = MediaFrameKey::generate(entropy)?;
        let grant_sequence = self.next_grant_sequence;
        self.next_grant_sequence = grant_sequence
            .checked_add(1)
            .ok_or(AudioMediaCipherError::GrantSequenceExhausted)?;
        let reply_aad = self.grant_aad(epoch, grant_sequence, now_ms)?;
        let reply = seal_media_key_grant(
            &self.local_device,
            self.peer.encryption_public_key,
            reply_aad,
            &new_key,
            entropy,
        )?;
        let new_sealer = MediaFrameSealer::new(new_key, epoch)?;
        self.pending_rotation = Some(PendingRotation {
            sealer: new_sealer,
            target_epoch: epoch,
            deadline_ms: now_ms.saturating_add(ROTATION_ACK_DEADLINE_MS),
        });
        Ok(Some(reply))
    }

    /// Starts rotating to the next key epoch: mints a new key and returns
    /// the grant to send. The new sealer stays pending (frames keep sealing
    /// under the current epoch) until the peer's matching grant arrives, or
    /// [`Self::activate_due_rotation`]'s deadline elapses.
    pub(super) fn begin_rotation(
        &mut self,
        entropy: &mut impl EntropySource,
        now_ms: u64,
    ) -> Result<SignedMediaKeyGrant, AudioMediaCipherError> {
        if self.pending_rotation.is_some() {
            return Err(AudioMediaCipherError::RotationInProgress);
        }
        let target_epoch = self
            .sealer
            .epoch()
            .checked_add(1)
            .ok_or(AudioMediaCipherError::EpochExhausted)?;
        let key = MediaFrameKey::generate(entropy)?;
        let grant_sequence = self.next_grant_sequence;
        self.next_grant_sequence = grant_sequence
            .checked_add(1)
            .ok_or(AudioMediaCipherError::GrantSequenceExhausted)?;
        let aad = self.grant_aad(target_epoch, grant_sequence, now_ms)?;
        let grant = seal_media_key_grant(
            &self.local_device,
            self.peer.encryption_public_key,
            aad,
            &key,
            entropy,
        )?;
        let sealer = MediaFrameSealer::new(key, target_epoch)?;
        self.pending_rotation = Some(PendingRotation {
            sealer,
            target_epoch,
            deadline_ms: now_ms.saturating_add(ROTATION_ACK_DEADLINE_MS),
        });
        Ok(grant)
    }

    /// Drops a pending rotation whose grant never left this device (a full
    /// control queue), so its deadline cannot switch frames to a key the peer
    /// was never granted; the next rotation mints a fresh key and grant.
    pub(super) fn abort_rotation(&mut self) {
        self.pending_rotation = None;
    }

    /// Switches to the pending rotation's sealer once its bounded deadline
    /// has elapsed without the peer's acknowledging grant. A no-op when no
    /// rotation is pending or the deadline has not yet passed. Returns
    /// whether a switch happened.
    pub(super) fn activate_due_rotation(&mut self, now_ms: u64) -> bool {
        let due = self
            .pending_rotation
            .as_ref()
            .is_some_and(|pending| now_ms >= pending.deadline_ms);
        if !due {
            return false;
        }
        if let Some(pending) = self.pending_rotation.take() {
            self.sealer = pending.sealer;
            self.next_send_sequence = 0;
        }
        true
    }

    /// Seals one outgoing plaintext media frame under the active sealer.
    pub(super) fn seal_frame(
        &mut self,
        plaintext: &[u8],
        now_ms: u64,
    ) -> Result<EncryptedMediaDatagram, AudioMediaCipherError> {
        self.seal_frame_as(plaintext, self.codec, now_ms)
    }

    /// [`Self::seal_frame`] for a frame of `codec`, which its AAD binds: a
    /// Space voice link carries a large call's voice bundles
    /// (P-VOICE-FORWARDERS) beside its own frames, in one sequence.
    pub(super) fn seal_frame_as(
        &mut self,
        plaintext: &[u8],
        codec: AudioCodecProfile,
        now_ms: u64,
    ) -> Result<EncryptedMediaDatagram, AudioMediaCipherError> {
        self.activate_due_rotation(now_ms);
        let aad = MediaFrameAad {
            version: WireVersion::new(),
            room_id: self.room_id,
            channel_id: self.channel_id,
            session_id: self.session_id,
            sender_device_id: self.local_device.device_id(),
            receiver_device_id: self.peer.device_id,
            key_epoch: self.sealer.epoch(),
            sequence: self.next_send_sequence,
            codec,
        };
        let (sequence, ciphertext) = self.sealer.seal(&aad, plaintext)?;
        self.next_send_sequence = sequence
            .checked_add(1)
            .ok_or(AudioMediaCipherError::SequenceExhausted)?;
        Ok(EncryptedMediaDatagram {
            session_id: self.session_id,
            receiver_device_id: self.peer.device_id,
            key_epoch: aad.key_epoch,
            sequence,
            codec,
            ciphertext,
        })
    }

    /// Opens one incoming encrypted media frame addressed to this device,
    /// trying the active epoch's opener and then the immediately-previous
    /// one. Drops (returns `Err`, never `Ok`) duplicates, reordered-too-far
    /// and unknown-epoch frames without producing any plaintext, so a
    /// caller can never feed a replayed or forged frame onward to a jitter
    /// buffer or decoder.
    pub(super) fn open_frame(
        &mut self,
        envelope: &EncryptedMediaDatagram,
        now_ms: u64,
    ) -> Result<Vec<u8>, AudioMediaCipherError> {
        if envelope.session_id != self.session_id
            || envelope.receiver_device_id != self.local_device.device_id()
        {
            return Err(AudioMediaCipherError::WrongRecipient);
        }
        if self.previous_opener_deadline_ms != 0 && now_ms >= self.previous_opener_deadline_ms {
            self.previous_opener = None;
            self.previous_opener_deadline_ms = 0;
        }
        let aad = MediaFrameAad {
            version: WireVersion::new(),
            room_id: self.room_id,
            channel_id: self.channel_id,
            session_id: self.session_id,
            sender_device_id: self.peer.device_id,
            receiver_device_id: self.local_device.device_id(),
            key_epoch: envelope.key_epoch,
            sequence: envelope.sequence,
            codec: envelope.codec,
        };
        if let Some(opener) = &mut self.opener
            && opener.epoch() == envelope.key_epoch
        {
            return Ok(opener.open(&aad, envelope.sequence, &envelope.ciphertext)?);
        }
        if let Some(previous) = &mut self.previous_opener
            && previous.epoch() == envelope.key_epoch
        {
            return Ok(previous.open(&aad, envelope.sequence, &envelope.ciphertext)?);
        }
        Err(AudioMediaCipherError::NoMatchingOpener)
    }

    /// Builds the signed selectors for a grant this cipher mints for its
    /// own peer and scope, varying only by epoch, sequence and issue time.
    fn grant_aad(
        &self,
        key_epoch: u32,
        grant_sequence: u64,
        issued_at_ms: u64,
    ) -> Result<MediaKeyGrantAad, AudioMediaCipherError> {
        let expires_at_ms = issued_at_ms
            .checked_add(MEDIA_KEY_GRANT_LIFETIME_MS)
            .ok_or(AudioMediaCipherError::ClockOverflow)?;
        Ok(MediaKeyGrantAad {
            version: WireVersion::new(),
            room_id: self.room_id,
            channel_id: self.channel_id,
            session_id: self.session_id,
            sender_account_id: self.local_account_id,
            sender_device_id: self.local_device.device_id(),
            sender_device_generation: self.local_device.generation(),
            receiver_account_id: self.peer.account_id,
            receiver_device_id: self.peer.device_id,
            receiver_device_generation: self.peer.device_generation,
            receiver_encryption_key_id: self.peer_encryption_key_id,
            key_epoch,
            grant_sequence,
            issued_at_ms,
            expires_at_ms,
        })
    }
}

/// The room and channel a DIRECT call's media is bound to: its own, or
/// stand-ins derived from its session (see the module doc). A screen share
/// in the call (T13) names the same.
pub(super) fn derive_media_scope(context: AudioSessionContext) -> (RoomId, RoomChannelId) {
    let channel_id = RoomChannelId::from_bytes(blake3::derive_key(
        MEDIA_SCOPE_CHANNEL_DOMAIN,
        context.session_id.as_bytes(),
    ));
    let room_id = context.scope.room_id.unwrap_or_else(|| {
        RoomId::from_bytes(blake3::derive_key(
            MEDIA_SCOPE_ROOM_DOMAIN,
            context.session_id.as_bytes(),
        ))
    });
    (room_id, channel_id)
}

/// Errors from [`AudioMediaCipher`]'s key-grant and media-frame wiring.
#[derive(Debug, thiserror::Error)]
pub enum AudioMediaCipherError {
    #[error("live-audio media-frame sequence counter is exhausted")]
    SequenceExhausted,
    #[error("live-audio media-frame key epoch counter is exhausted")]
    EpochExhausted,
    #[error("live-audio media-frame grant sequence counter is exhausted")]
    GrantSequenceExhausted,
    #[error("live-audio media-frame clock overflowed while building a lease")]
    ClockOverflow,
    #[error("live-audio media key grant does not match this session's peer or scope")]
    GrantSelectorMismatch,
    #[error("live-audio media-frame key rotation is already in progress")]
    RotationInProgress,
    #[error("live-audio encrypted media frame is not addressed to this device or session")]
    WrongRecipient,
    #[error("live-audio media-frame opener is not installed for this frame's key epoch")]
    NoMatchingOpener,
    #[error(transparent)]
    Frame(#[from] MediaFrameError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
}

#[cfg(test)]
mod tests;
