//! Per-recipient live-audio media-frame encryption (`docs/mvp-plan.md` 3.7).
//!
//! [`hub_core::audio_media`] defines the canonical key-grant and per-frame
//! associated-data shapes. This module adds the cryptography: sealing a
//! random [`MediaFrameKey`] to one exact receiver device over the existing
//! HPKE channel, and sealing/opening individual XChaCha20-Poly1305 media
//! frames with a session-random nonce prefix plus a monotonic counter so the
//! 24-byte nonce never repeats for one key. An untrusted application relay
//! forwarding the resulting ciphertext learns nothing about its contents.

use std::fmt;

use hub_core::{
    audio_media::{
        MEDIA_KEY_GRANT_INFO, MediaFrameAad, MediaKeyGrantAad, MediaKeyGrantUnsigned,
        SignedMediaKeyGrant,
    },
    codec::encode_canonical_body,
    domains::{AadDomain, aad_transcript},
    limits::{ALLOWED_CLOCK_SKEW_MS, MEDIA_FRAME_REPLAY_WINDOW_FRAMES},
    wire::{
        ContentKeyCiphertext, Ed25519PublicKey, HpkeEncapsulation, WireVersion, X25519PublicKey,
        derive_encryption_key_id,
    },
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{
    CryptoError, DeviceKeyBundle, EntropySource,
    provider::{unwrap_key_with_info, wrap_key_with_info},
    signing::verify_media_key_grant_signature,
};

const MEDIA_FRAME_NONCE_PREFIX_DOMAIN: &str = "hub.media-frame-nonce-prefix.v1";
const REPLAY_WINDOW_BITS: u64 = MEDIA_FRAME_REPLAY_WINDOW_FRAMES as u64;
const REPLAY_WINDOW_BYTES: usize = MEDIA_FRAME_REPLAY_WINDOW_FRAMES / 8;

/// A random 32-byte live-audio media-frame key, scoped to one receiver
/// device and one session by the [`SignedMediaKeyGrant`] that carries it.
#[derive(PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct MediaFrameKey([u8; 32]);

impl MediaFrameKey {
    pub fn try_from_bytes(bytes: [u8; 32]) -> Result<Self, CryptoError> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(CryptoError::InvalidProtocolBody);
        }
        Ok(Self(bytes))
    }

    /// Generates a fresh key. Callers mint one per receiver device per session/epoch.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut bytes[..])?;
        Self::try_from_bytes(*bytes)
    }

    const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for MediaFrameKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("MediaFrameKey([REDACTED])")
    }
}

/// Wraps a fresh media-frame key to one exact receiver device and signs the grant.
///
/// Room/channel membership, speak permission, block state and any earlier grant's
/// causal ordering must be checked by the caller immediately before sealing.
pub fn seal_media_key_grant(
    sender: &DeviceKeyBundle,
    receiver_encryption_public_key: X25519PublicKey,
    aad: MediaKeyGrantAad,
    key: &MediaFrameKey,
    entropy: &mut impl EntropySource,
) -> Result<SignedMediaKeyGrant, CryptoError> {
    aad.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if aad.sender_device_id != sender.device_id()
        || aad.sender_device_generation != sender.generation()
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    if aad.receiver_encryption_key_id != derive_encryption_key_id(&receiver_encryption_public_key) {
        return Err(CryptoError::SelectorMismatch);
    }

    let hpke_aad = canonical_grant_aad(&aad)?;
    let (hpke_enc, wrapped_key) = wrap_key_with_info(
        receiver_encryption_public_key,
        key.as_bytes(),
        MEDIA_KEY_GRANT_INFO,
        &hpke_aad,
        entropy,
    )?;
    sender.sign_media_key_grant(MediaKeyGrantUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        aad,
        hpke_enc: HpkeEncapsulation::from_bytes(hpke_enc),
        wrapped_key: ContentKeyCiphertext::from_bytes(wrapped_key),
    })
}

/// Verifies a grant and opens it for the exact receiver device.
///
/// Checks signature authenticity, exact-device receiver binding and the lease
/// against the receiver's `now_ms`, within [`ALLOWED_CLOCK_SKEW_MS`] either
/// way, like a voice link's hello (`VoiceLinkHello::is_current_at`). The
/// sender stamps the grant with its own clock, and two devices' clocks differ:
/// with no allowance, a grant from a sender only seconds ahead looked expired
/// on arrival and every link closed and redialed (the owner's Windows and Mac,
/// 2026-09-28). Current room/channel/session authority and any known revoke
/// or block must be checked separately before the returned key is used.
pub fn open_media_key_grant(
    receiver: &DeviceKeyBundle,
    sender_signing_public_key: Ed25519PublicKey,
    grant: &SignedMediaKeyGrant,
    now_ms: u64,
) -> Result<MediaFrameKey, CryptoError> {
    grant
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let aad = grant.unsigned.aad;
    if aad.receiver_device_id != receiver.device_id()
        || aad.receiver_device_generation != receiver.generation()
        || aad.receiver_encryption_key_id != receiver.encryption_key().key_id()
    {
        return Err(CryptoError::SelectorMismatch);
    }
    verify_media_key_grant_signature(sender_signing_public_key, grant)?;
    if aad.issued_at_ms > now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
        || now_ms >= aad.expires_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
    {
        return Err(CryptoError::MediaKeyGrantExpired);
    }

    let hpke_aad = canonical_grant_aad(&aad)?;
    let key_bytes = unwrap_key_with_info(
        receiver.encryption_key().recipient_secret(),
        grant.unsigned.hpke_enc.as_bytes(),
        grant.unsigned.wrapped_key.as_bytes(),
        MEDIA_KEY_GRANT_INFO,
        &hpke_aad,
    )?;
    MediaFrameKey::try_from_bytes(*key_bytes)
}

fn canonical_grant_aad(aad: &MediaKeyGrantAad) -> Result<Vec<u8>, CryptoError> {
    let canonical =
        encode_canonical_body(aad).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    aad_transcript(AadDomain::MediaKeyGrant, &canonical)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

/// Errors sealing or opening one encrypted live-audio media frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MediaFrameError {
    #[error("live-audio media-frame key epoch cannot be zero")]
    InvalidEpoch,
    #[error("live-audio media-frame associated data is invalid")]
    InvalidAad,
    #[error("live-audio media frame belongs to a different key epoch")]
    WrongEpoch,
    #[error("live-audio media frame sequence differs from its associated data")]
    SequenceMismatch,
    #[error("live-audio media frame sequence has already been accepted")]
    DuplicateSequence,
    #[error("live-audio media frame sequence is older than the replay window")]
    SequenceTooOld,
    #[error("live-audio media frame encryption failed")]
    EncryptionFailed,
    #[error("live-audio media frame authentication failed")]
    AuthenticationFailed,
    #[error("live-audio media-frame sequence counter is exhausted")]
    CounterOverflow,
}

/// Seals successive frames for one receiver device under one media-frame key and epoch.
///
/// The nonce is `derive(key) || big-endian counter`, so it never repeats for this key;
/// a key rotation or session restart requires a new [`MediaFrameKey`] and a new sealer.
pub struct MediaFrameSealer {
    key: MediaFrameKey,
    epoch: u32,
    nonce_prefix: [u8; 16],
    counter: u64,
}

impl MediaFrameSealer {
    pub fn new(key: MediaFrameKey, epoch: u32) -> Result<Self, MediaFrameError> {
        if epoch == 0 {
            return Err(MediaFrameError::InvalidEpoch);
        }
        let nonce_prefix = derive_nonce_prefix(&key);
        Ok(Self {
            key,
            epoch,
            nonce_prefix,
            counter: 0,
        })
    }

    #[must_use]
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// Seals `plaintext` under `aad`, which must already carry this sealer's epoch and
    /// the next expected sequence. Returns the sequence just used and the ciphertext.
    pub fn seal(
        &mut self,
        aad: &MediaFrameAad,
        plaintext: &[u8],
    ) -> Result<(u64, Vec<u8>), MediaFrameError> {
        aad.validate_shape()
            .map_err(|_| MediaFrameError::InvalidAad)?;
        if aad.key_epoch != self.epoch {
            return Err(MediaFrameError::WrongEpoch);
        }
        if aad.sequence != self.counter {
            return Err(MediaFrameError::SequenceMismatch);
        }
        let sequence = self.counter;
        let next_counter = sequence
            .checked_add(1)
            .ok_or(MediaFrameError::CounterOverflow)?;

        let nonce = build_nonce(&self.nonce_prefix, sequence);
        let canonical_aad = canonical_frame_aad(aad)?;
        let ciphertext =
            crate::provider::seal_payload(self.key.as_bytes(), &nonce, plaintext, &canonical_aad)
                .map_err(|_| MediaFrameError::EncryptionFailed)?;

        self.counter = next_counter;
        Ok((sequence, ciphertext))
    }
}

/// Opens frames for one sender device under one media-frame key and epoch, dropping
/// duplicates and frames older than [`MEDIA_FRAME_REPLAY_WINDOW_FRAMES`].
pub struct MediaFrameOpener {
    key: MediaFrameKey,
    epoch: u32,
    nonce_prefix: [u8; 16],
    replay: ReplayWindow,
}

impl MediaFrameOpener {
    pub fn new(key: MediaFrameKey, epoch: u32) -> Result<Self, MediaFrameError> {
        if epoch == 0 {
            return Err(MediaFrameError::InvalidEpoch);
        }
        let nonce_prefix = derive_nonce_prefix(&key);
        Ok(Self {
            key,
            epoch,
            nonce_prefix,
            replay: ReplayWindow::new(),
        })
    }

    #[must_use]
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// Opens one frame at `sequence` under `aad`, which must carry this opener's epoch
    /// and the same `sequence`. The replay window only advances after authentication
    /// succeeds, so a forged frame cannot be used to reject a later legitimate one.
    pub fn open(
        &mut self,
        aad: &MediaFrameAad,
        sequence: u64,
        ciphertext: &[u8],
    ) -> Result<Vec<u8>, MediaFrameError> {
        aad.validate_shape()
            .map_err(|_| MediaFrameError::InvalidAad)?;
        if aad.key_epoch != self.epoch {
            return Err(MediaFrameError::WrongEpoch);
        }
        if aad.sequence != sequence {
            return Err(MediaFrameError::SequenceMismatch);
        }
        self.replay.check(sequence)?;

        let nonce = build_nonce(&self.nonce_prefix, sequence);
        let canonical_aad = canonical_frame_aad(aad)?;
        let plaintext =
            crate::provider::open_payload(self.key.as_bytes(), &nonce, ciphertext, &canonical_aad)
                .map_err(|_| MediaFrameError::AuthenticationFailed)?;

        self.replay.commit(sequence);
        Ok(plaintext)
    }
}

fn canonical_frame_aad(aad: &MediaFrameAad) -> Result<Vec<u8>, MediaFrameError> {
    let canonical = encode_canonical_body(aad).map_err(|_| MediaFrameError::InvalidAad)?;
    aad_transcript(AadDomain::MediaFrame, &canonical).map_err(|_| MediaFrameError::InvalidAad)
}

fn derive_nonce_prefix(key: &MediaFrameKey) -> [u8; 16] {
    let derived = blake3::derive_key(MEDIA_FRAME_NONCE_PREFIX_DOMAIN, key.as_bytes());
    let mut prefix = [0_u8; 16];
    prefix.copy_from_slice(&derived[..16]);
    prefix
}

fn build_nonce(prefix: &[u8; 16], counter: u64) -> [u8; 24] {
    let mut nonce = [0_u8; 24];
    nonce[..16].copy_from_slice(prefix);
    nonce[16..].copy_from_slice(&counter.to_be_bytes());
    nonce
}

/// Fixed-width sliding replay window over the last [`MEDIA_FRAME_REPLAY_WINDOW_FRAMES`]
/// accepted sequences, keyed relative to the highest sequence seen so far.
struct ReplayWindow {
    highest: Option<u64>,
    seen: [u8; REPLAY_WINDOW_BYTES],
}

impl ReplayWindow {
    fn new() -> Self {
        Self {
            highest: None,
            seen: [0; REPLAY_WINDOW_BYTES],
        }
    }

    /// Non-mutating check: does not mark `sequence` as seen.
    fn check(&self, sequence: u64) -> Result<(), MediaFrameError> {
        let Some(highest) = self.highest else {
            return Ok(());
        };
        if sequence > highest {
            return Ok(());
        }
        let age = highest - sequence;
        if age >= REPLAY_WINDOW_BITS {
            return Err(MediaFrameError::SequenceTooOld);
        }
        if Self::bit_at(&self.seen, age as usize) {
            return Err(MediaFrameError::DuplicateSequence);
        }
        Ok(())
    }

    /// Marks `sequence` as seen. Callers must only commit a sequence that just passed
    /// [`Self::check`] and was successfully authenticated.
    fn commit(&mut self, sequence: u64) {
        match self.highest {
            None => {
                self.highest = Some(sequence);
                Self::set_bit(&mut self.seen, 0);
            }
            Some(highest) if sequence > highest => {
                self.advance(sequence - highest);
                self.highest = Some(sequence);
                Self::set_bit(&mut self.seen, 0);
            }
            Some(highest) => {
                Self::set_bit(&mut self.seen, (highest - sequence) as usize);
            }
        }
    }

    fn advance(&mut self, shift: u64) {
        if shift >= REPLAY_WINDOW_BITS {
            self.seen = [0; REPLAY_WINDOW_BYTES];
            return;
        }
        let shift = shift as usize;
        let mut next = [0_u8; REPLAY_WINDOW_BYTES];
        for bit in 0..(MEDIA_FRAME_REPLAY_WINDOW_FRAMES - shift) {
            if Self::bit_at(&self.seen, bit) {
                Self::set_bit(&mut next, bit + shift);
            }
        }
        self.seen = next;
    }

    fn bit_at(seen: &[u8; REPLAY_WINDOW_BYTES], bit: usize) -> bool {
        (seen[bit / 8] >> (bit % 8)) & 1 == 1
    }

    fn set_bit(seen: &mut [u8; REPLAY_WINDOW_BYTES], bit: usize) {
        seen[bit / 8] |= 1 << (bit % 8);
    }
}
