//! Channel epoch keys and per-message key derivation (ADR 0055 owner
//! decision 20): the channel access issuer seals one symmetric key per
//! epoch to every currently authorized device (see
//! [`crate::channel_epoch_key_grant`]); every message then derives its own
//! content key from that epoch key plus its own canonical
//! [`ChannelObjectIdentity`], so the ciphertext itself is written once and
//! any holder of the epoch key can recompute the same per-message key.
//!
//! Reuses the existing S2 channel-object container/AEAD from
//! [`crate::channel_object`] rather than inventing new crypto; only the key
//! comes from a different place.
//!
//! [`encrypt_channel_attachment_with_epoch`]/[`open_channel_attachment_with_epoch`]
//! (ADR 0055 plan slice S23, owner decision 21) are this same epoch-keyed
//! derivation applied to an ATTACHMENT object's plaintext through a
//! streaming reader/writer pair instead of an in-memory slice, since
//! decision 21 carries attachment bytes as a blob up to the content
//! container's own much larger bound rather than the 32 KiB inline ceiling
//! [`encrypt_channel_object_with_epoch`]/[`open_channel_object_with_epoch`]
//! keep enforcing for message/metadata objects.

use std::{
    fmt,
    io::{self, Cursor, Read, Seek, SeekFrom, Write},
};

use hub_core::{
    bounded::BoundedBytes,
    channel_object::{ChannelObjectCommitment, ChannelObjectIdentity, derive_channel_object_id},
    codec::{CanonicalWireError, encode_canonical_body},
    content::{
        CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_VERSION, ContentDescriptorBinding,
        ContentFormatError, ContentKind,
    },
    ids::{ChannelKeyEpochId, CiphertextBlobHash, ContentId},
    room_scoped_poll::{
        POLL_DEFINITION_PAYLOAD_BYTES, POLL_SEAL_NONCE_BYTES, POLL_VOTE_PAYLOAD_BYTES,
        PollDefinitionSealHeader, PollVoteSealHeader, RoomScopedPollDefinitionStateUnsigned,
        RoomScopedPollVoteStateUnsigned, SealedPollDefinition, SealedPollVote,
    },
    room_scoped_reaction::{
        REACTION_SET_NONCE_BYTES, REACTION_SET_PAYLOAD_BYTES, ReactionSealHeader,
        RoomScopedReactionStateUnsigned, SealedReactionSet,
    },
    wire::{ChannelKeyHistoryLink, KeyWrapSuite, WireVersion},
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{
    ContentCryptoError, ContentKey, CryptoError, EntropySource,
    channel_object::{
        ChannelObjectCryptoError, EncryptedChannelObject, MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES,
        open_channel_object,
    },
    content::{
        decrypt_content_container_to_staging, encrypt_content_container_stream_with_key,
        encrypt_content_container_with_key,
    },
    provider::{open_payload, seal_payload},
};

const CHANNEL_MESSAGE_KEY_DOMAIN: &str = "hub.channel-message-key.v1";
const CHANNEL_EPOCH_KEY_COMMITMENT_DOMAIN: &str = "hub.channel-epoch-key-commitment.v1";
const CHANNEL_HISTORY_KEY_COMMITMENT_DOMAIN: &str = "hub.channel-history-key-commitment.v1";
const CHANNEL_HISTORY_LINK_DOMAIN: &str = "hub.channel-history-link.v1";
const CHANNEL_REACTION_SET_KEY_DOMAIN: &str = "hub.channel-reaction-set-key.v1";
const CHANNEL_POLL_DEFINITION_KEY_DOMAIN: &str = "hub.channel-poll-definition-key.v1";
const CHANNEL_POLL_VOTE_KEY_DOMAIN: &str = "hub.channel-poll-vote-key.v1";

/// A channel's current-epoch symmetric key. Sealed once per currently
/// authorized device by [`crate::seal_compact_key_grant`]; every
/// message's own content key is derived from this key plus that message's
/// identity by [`derive_channel_message_key`], so no per-message grant is
/// sealed at all.
#[derive(PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct ChannelEpochKey([u8; 32]);

impl ChannelEpochKey {
    pub fn try_from_bytes(bytes: [u8; 32]) -> Result<Self, CryptoError> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(CryptoError::InvalidProtocolBody);
        }
        Ok(Self(bytes))
    }

    /// Generates a fresh epoch key. Callers mint one per new epoch (initial,
    /// membership change or rotation) and seal it to every currently
    /// authorized device.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut bytes[..])?;
        Self::try_from_bytes(*bytes)
    }

    pub(crate) const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for ChannelEpochKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ChannelEpochKey([REDACTED])")
    }
}

/// An epoch's history key (P-SPACE-SCALE R-SPACE-1 C): sealed, beside the
/// epoch key, only to readers of the channel's whole history, it opens the
/// epoch's link to the previous epoch's key and history key
/// ([`open_channel_history_link`]), and so every earlier epoch of the chain.
#[derive(PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct ChannelHistoryKey([u8; 32]);

impl ChannelHistoryKey {
    pub fn try_from_bytes(bytes: [u8; 32]) -> Result<Self, CryptoError> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(CryptoError::InvalidProtocolBody);
        }
        Ok(Self(bytes))
    }

    /// Generates a fresh history key, one per new epoch.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut bytes[..])?;
        Self::try_from_bytes(*bytes)
    }

    pub(crate) const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for ChannelHistoryKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ChannelHistoryKey([REDACTED])")
    }
}

/// The commitment an epoch's announcement carries to its history key: BLAKE3
/// derive-key `hub.channel-history-key-commitment.v1` over the epoch id and
/// the key. It reveals nothing of the key.
#[must_use]
pub fn derive_channel_history_key_commitment(
    epoch_id: ChannelKeyEpochId,
    history_key: &ChannelHistoryKey,
) -> [u8; 32] {
    let mut material = Zeroizing::new([0_u8; 64]);
    material[..32].copy_from_slice(epoch_id.as_bytes());
    material[32..].copy_from_slice(history_key.as_bytes());
    blake3::derive_key(CHANNEL_HISTORY_KEY_COMMITMENT_DOMAIN, &material[..])
}

/// The key of epoch `epoch_id`'s history link: BLAKE3 derive-key
/// `hub.channel-history-link.v1` over the epoch's history key and id.
fn history_link_key(
    epoch_id: ChannelKeyEpochId,
    history_key: &ChannelHistoryKey,
) -> Zeroizing<[u8; 32]> {
    let mut material = Zeroizing::new([0_u8; 64]);
    material[..32].copy_from_slice(history_key.as_bytes());
    material[32..].copy_from_slice(epoch_id.as_bytes());
    Zeroizing::new(blake3::derive_key(
        CHANNEL_HISTORY_LINK_DOMAIN,
        &material[..],
    ))
}

/// Seals epoch `epoch_id`'s history link (P-SPACE-SCALE R-SPACE-1 C): the
/// previous epoch's key and history key -- zero when the previous epoch has
/// none, as the first epoch of a chain after older ones -- under a key only
/// `history_key` derives. A fresh nonce prefixes each ciphertext; the epoch id is the AAD.
pub fn seal_channel_history_link(
    epoch_id: ChannelKeyEpochId,
    history_key: &ChannelHistoryKey,
    previous_key: &ChannelEpochKey,
    previous_history_key: Option<&ChannelHistoryKey>,
    entropy: &mut impl EntropySource,
) -> Result<ChannelKeyHistoryLink, CryptoError> {
    let mut plaintext = Zeroizing::new([0_u8; 64]);
    plaintext[..32].copy_from_slice(previous_key.as_bytes());
    if let Some(previous_history_key) = previous_history_key {
        plaintext[32..].copy_from_slice(previous_history_key.as_bytes());
    }
    let key = history_link_key(epoch_id, history_key);
    let mut nonce = [0; 24];
    entropy.fill(&mut nonce)?;
    let sealed = seal_payload(&key, &nonce, &plaintext[..], epoch_id.as_bytes())?;
    let sealed: [u8; ChannelKeyHistoryLink::BYTE_LEN - 24] = sealed
        .try_into()
        .map_err(|_| CryptoError::PayloadEncryptionFailed)?;
    let mut link = [0; ChannelKeyHistoryLink::BYTE_LEN];
    link[..24].copy_from_slice(&nonce);
    link[24..].copy_from_slice(&sealed);
    Ok(ChannelKeyHistoryLink::from_bytes(link))
}

/// Opens epoch `epoch_id`'s history link with its `history_key`: the previous
/// epoch's key, and its history key unless the link names none. The caller
/// checks both against the previous epoch's announced commitments.
pub fn open_channel_history_link(
    epoch_id: ChannelKeyEpochId,
    history_key: &ChannelHistoryKey,
    link: &ChannelKeyHistoryLink,
) -> Result<(ChannelEpochKey, Option<ChannelHistoryKey>), CryptoError> {
    let key = history_link_key(epoch_id, history_key);
    let opened = Zeroizing::new(open_payload(
        &key,
        link.as_bytes()[..24]
            .try_into()
            .map_err(|_| CryptoError::PayloadDecryptionFailed)?,
        &link.as_bytes()[24..],
        epoch_id.as_bytes(),
    )?);
    if opened.len() != 64 {
        return Err(CryptoError::PayloadDecryptionFailed);
    }
    let mut previous_key = [0_u8; 32];
    previous_key.copy_from_slice(&opened[..32]);
    let mut previous_history_key = [0_u8; 32];
    previous_history_key.copy_from_slice(&opened[32..]);
    let previous_history_key = if previous_history_key == [0; 32] {
        None
    } else {
        Some(ChannelHistoryKey::try_from_bytes(previous_history_key)?)
    };
    Ok((
        ChannelEpochKey::try_from_bytes(previous_key)?,
        previous_history_key,
    ))
}

/// Derives one message's content key from its channel's current epoch key
/// and its own canonical [`ChannelObjectIdentity`]: BLAKE3 `derive_key`
/// under a domain new to this slice, over the epoch key followed by the
/// message's canonical identity bytes. Every identity carries a fresh
/// object nonce (and, for a revision, a fresh message nonce), so distinct
/// messages always derive distinct keys; any device holding the epoch key
/// recomputes the same key from the published identity alone.
/// The commitment a channel's epoch announcement carries to its key (ADR 0055
/// plan slice S46a, decision 95): BLAKE3 derive-key
/// `hub.channel-epoch-key-commitment.v1` over the epoch id and the key. A
/// reader keeps a key a sealed grant opens to only when it matches, so a
/// grant sealing any other key -- a member sealing garbage to others -- is
/// skipped for the next, never used. It reveals nothing of the key.
#[must_use]
pub fn derive_channel_epoch_key_commitment(
    epoch_id: ChannelKeyEpochId,
    epoch_key: &ChannelEpochKey,
) -> [u8; 32] {
    let mut material = Zeroizing::new([0_u8; 64]);
    material[..32].copy_from_slice(epoch_id.as_bytes());
    material[32..].copy_from_slice(epoch_key.as_bytes());
    blake3::derive_key(CHANNEL_EPOCH_KEY_COMMITMENT_DOMAIN, &material[..])
}

pub fn derive_channel_message_key(
    epoch_key: &ChannelEpochKey,
    identity: &ChannelObjectIdentity,
) -> Result<ContentKey, CanonicalWireError> {
    let identity_bytes = encode_canonical_body(identity)?;
    let mut key_material = Zeroizing::new(Vec::with_capacity(32 + identity_bytes.len()));
    key_material.extend_from_slice(epoch_key.as_bytes());
    key_material.extend_from_slice(&identity_bytes);
    let derived = blake3::derive_key(CHANNEL_MESSAGE_KEY_DOMAIN, &key_material[..]);
    Ok(ContentKey::from_secret_bytes(Zeroizing::new(derived)))
}

/// Encrypts `plaintext` as one immutable channel object keyed by
/// `epoch_key` and `identity` rather than a freshly drawn key, so any
/// device holding the epoch key can reopen it without a per-message grant.
///
/// Otherwise identical to [`crate::encrypt_channel_object`]: same 32 KiB
/// inline plaintext ceiling, same canonical-identity-prefixed authenticated
/// plaintext, same derived content ID.
pub fn encrypt_channel_object_with_epoch(
    epoch_key: &ChannelEpochKey,
    identity: &ChannelObjectIdentity,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<EncryptedChannelObject, ChannelObjectCryptoError> {
    if plaintext.len() > MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES {
        return Err(ChannelObjectCryptoError::PlaintextTooLarge);
    }
    let content_id = derive_channel_object_id(identity)?;
    let content_key = derive_channel_message_key(epoch_key, identity)?;
    let identity_bytes = encode_canonical_body(identity)?;

    let mut container_plaintext =
        Zeroizing::new(Vec::with_capacity(identity_bytes.len() + plaintext.len()));
    container_plaintext.extend_from_slice(&identity_bytes);
    container_plaintext.extend_from_slice(plaintext);

    let mut writer = Cursor::new(Vec::new());
    let encrypted = encrypt_content_container_with_key(
        &mut Cursor::new(&container_plaintext[..]),
        container_plaintext.len() as u64,
        &mut writer,
        content_id,
        content_key,
        entropy,
    )?;
    let ciphertext = writer.into_inner();
    let ciphertext_blob_hash =
        CiphertextBlobHash::from_bytes(*blake3::hash(&ciphertext).as_bytes());

    let commitment = ChannelObjectCommitment {
        version: WireVersion::new(),
        identity: *identity,
        binding: ContentDescriptorBinding {
            version: WireVersion::new(),
            content_id,
            content_kind: ContentKind::FILE,
            container_version: CONTENT_CONTAINER_VERSION,
            cipher_suite: CONTENT_CIPHER_SUITE,
            key_wrap_suite: KeyWrapSuite::new(),
            revision: 1,
            ciphertext_blob_hash,
            ciphertext_bytes: encrypted.ciphertext_bytes,
            expires_at_ms: None,
        },
    };
    commitment.validate_shape()?;

    Ok(EncryptedChannelObject::from_parts(
        ciphertext,
        commitment,
        encrypted.into_content_key(),
    ))
}

/// Opens one channel object by recomputing its content key from `epoch_key`
/// and the commitment's own identity, then delegating to
/// [`crate::open_channel_object`] for the existing S2 verification and
/// decryption.
pub fn open_channel_object_with_epoch(
    epoch_key: &ChannelEpochKey,
    commitment: &ChannelObjectCommitment,
    ciphertext: &[u8],
) -> Result<Vec<u8>, ChannelObjectCryptoError> {
    let content_key = derive_channel_message_key(epoch_key, &commitment.identity)?;
    open_channel_object(commitment, ciphertext, &content_key)
}

/// #51: the key one reactor's emoji set on one message seals under:
/// BLAKE3 derive-key over the target message's epoch key and the clear
/// (room, channel, target, reactor) the state names.
fn reaction_set_key(
    epoch_key: &ChannelEpochKey,
    header: &ReactionSealHeader,
) -> Zeroizing<[u8; 32]> {
    let mut material = Zeroizing::new([0_u8; 32 + 128]);
    material[..32].copy_from_slice(epoch_key.as_bytes());
    material[32..].copy_from_slice(&header.key_material());
    Zeroizing::new(blake3::derive_key(
        CHANNEL_REACTION_SET_KEY_DOMAIN,
        &material[..],
    ))
}

/// #51: seals `plaintext`, a canonical reaction set, for the state `aad`
/// binds ([`hub_core::room_scoped_reaction::seal_aad`]), under its target's
/// epoch key, with a fresh nonce.
pub fn seal_reaction_set(
    epoch_key: &ChannelEpochKey,
    header: &ReactionSealHeader,
    aad: &[u8],
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<SealedReactionSet, CryptoError> {
    if plaintext.len() > REACTION_SET_PAYLOAD_BYTES {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut nonce = [0_u8; REACTION_SET_NONCE_BYTES];
    entropy.fill(&mut nonce)?;
    let key = reaction_set_key(epoch_key, header);
    let ciphertext = seal_payload(&key, &nonce, plaintext, aad)?;
    Ok(SealedReactionSet {
        nonce,
        ciphertext: BoundedBytes::new(ciphertext).map_err(|_| CryptoError::InvalidProtocolBody)?,
    })
}

/// #51: opens the set `unsigned` seals under its target's epoch key.
pub fn open_reaction_set(
    epoch_key: &ChannelEpochKey,
    unsigned: &RoomScopedReactionStateUnsigned,
) -> Result<Vec<u8>, CryptoError> {
    let header = ReactionSealHeader {
        room_id: unsigned.room_id,
        channel_id: unsigned.channel_id,
        target_create_operation_id: unsigned.target_create_operation_id,
        reactor_account_id: unsigned.reactor_account_id,
    };
    let key = reaction_set_key(epoch_key, &header);
    open_payload(
        &key,
        &unsigned.sealed.nonce,
        unsigned.sealed.ciphertext.as_slice(),
        &unsigned.seal_aad(),
    )
}

/// Polls: the key one poll definition seals under: BLAKE3 derive-key over the
/// target message's epoch key and the clear (room, channel, target, author)
/// the state names.
fn poll_definition_key(
    epoch_key: &ChannelEpochKey,
    header: &PollDefinitionSealHeader,
) -> Zeroizing<[u8; 32]> {
    poll_key(
        epoch_key,
        &header.key_material(),
        CHANNEL_POLL_DEFINITION_KEY_DOMAIN,
    )
}

/// Polls: the key one poll vote seals under: BLAKE3 derive-key over the
/// target message's epoch key and the clear (room, channel, target, voter)
/// the state names.
fn poll_vote_key(epoch_key: &ChannelEpochKey, header: &PollVoteSealHeader) -> Zeroizing<[u8; 32]> {
    poll_key(
        epoch_key,
        &header.key_material(),
        CHANNEL_POLL_VOTE_KEY_DOMAIN,
    )
}

fn poll_key(epoch_key: &ChannelEpochKey, header: &[u8; 128], domain: &str) -> Zeroizing<[u8; 32]> {
    let mut material = Zeroizing::new([0_u8; 32 + 128]);
    material[..32].copy_from_slice(epoch_key.as_bytes());
    material[32..].copy_from_slice(header);
    Zeroizing::new(blake3::derive_key(domain, &material[..]))
}

/// Polls: seals `plaintext`, a canonical poll definition payload, for the
/// state `aad` binds ([`hub_core::room_scoped_poll::definition_seal_aad`]),
/// under its target's epoch key, with a fresh nonce.
pub fn seal_poll_definition(
    epoch_key: &ChannelEpochKey,
    header: &PollDefinitionSealHeader,
    aad: &[u8],
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<SealedPollDefinition, CryptoError> {
    if plaintext.len() > POLL_DEFINITION_PAYLOAD_BYTES {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut nonce = [0_u8; POLL_SEAL_NONCE_BYTES];
    entropy.fill(&mut nonce)?;
    let key = poll_definition_key(epoch_key, header);
    let ciphertext = seal_payload(&key, &nonce, plaintext, aad)?;
    Ok(SealedPollDefinition {
        nonce,
        ciphertext: BoundedBytes::new(ciphertext).map_err(|_| CryptoError::InvalidProtocolBody)?,
    })
}

/// Polls: opens the definition `unsigned` seals under its target's epoch key.
pub fn open_poll_definition(
    epoch_key: &ChannelEpochKey,
    unsigned: &RoomScopedPollDefinitionStateUnsigned,
) -> Result<Vec<u8>, CryptoError> {
    let header = PollDefinitionSealHeader {
        room_id: unsigned.room_id,
        channel_id: unsigned.channel_id,
        target_create_operation_id: unsigned.target_create_operation_id,
        author_account_id: unsigned.author_account_id,
    };
    let key = poll_definition_key(epoch_key, &header);
    open_payload(
        &key,
        &unsigned.sealed.nonce,
        unsigned.sealed.ciphertext.as_slice(),
        &unsigned.seal_aad(),
    )
}

/// Polls: seals `plaintext`, a canonical poll vote payload, for the state
/// `aad` binds ([`hub_core::room_scoped_poll::vote_seal_aad`]), under its
/// target's epoch key, with a fresh nonce.
pub fn seal_poll_vote(
    epoch_key: &ChannelEpochKey,
    header: &PollVoteSealHeader,
    aad: &[u8],
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<SealedPollVote, CryptoError> {
    if plaintext.len() > POLL_VOTE_PAYLOAD_BYTES {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut nonce = [0_u8; POLL_SEAL_NONCE_BYTES];
    entropy.fill(&mut nonce)?;
    let key = poll_vote_key(epoch_key, header);
    let ciphertext = seal_payload(&key, &nonce, plaintext, aad)?;
    Ok(SealedPollVote {
        nonce,
        ciphertext: BoundedBytes::new(ciphertext).map_err(|_| CryptoError::InvalidProtocolBody)?,
    })
}

/// Polls: opens the vote `unsigned` seals under its target's epoch key.
pub fn open_poll_vote(
    epoch_key: &ChannelEpochKey,
    unsigned: &RoomScopedPollVoteStateUnsigned,
) -> Result<Vec<u8>, CryptoError> {
    let header = PollVoteSealHeader {
        room_id: unsigned.room_id,
        channel_id: unsigned.channel_id,
        target_create_operation_id: unsigned.target_create_operation_id,
        voter_account_id: unsigned.voter_account_id,
    };
    let key = poll_vote_key(epoch_key, &header);
    open_payload(
        &key,
        &unsigned.sealed.nonce,
        unsigned.sealed.ciphertext.as_slice(),
        &unsigned.seal_aad(),
    )
}

/// A locally decrypted, size-verified ATTACHMENT (ADR 0055 plan slice S23,
/// owner decision 21): the attachment file's own byte count, with the
/// canonical identity prefix [`open_channel_attachment_with_epoch`] verified
/// and stripped already excluded. See that function's own doc comment for
/// exactly how this relates to the object's wire-level `plaintext_bytes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedChannelAttachment {
    file_bytes: u64,
}

impl VerifiedChannelAttachment {
    /// The attachment file's own byte count -- never the canonical identity
    /// prefix every channel object's authenticated plaintext starts with.
    /// This is the number a UI should show as "file size": exactly the same
    /// `file_bytes` a caller passed into
    /// [`encrypt_channel_attachment_with_epoch`] to produce the object this
    /// verified.
    #[must_use]
    pub const fn file_bytes(&self) -> u64 {
        self.file_bytes
    }
}

/// Streams one ATTACHMENT's plaintext -- the canonical identity prefix
/// followed by `file_bytes` bytes read from `reader` -- into `writer` as one
/// immutable channel object, keyed by `epoch_key` and `identity` exactly as
/// [`encrypt_channel_object_with_epoch`] keys a message (ADR 0055 plan slice
/// S23, owner decision 21): same [`derive_channel_message_key`] derivation,
/// same canonical-identity-prefixed authenticated plaintext, same derived
/// content ID. The difference is only how the plaintext reaches the
/// container. [`encrypt_channel_object_with_epoch`] builds the whole
/// prefixed plaintext in memory and is capped at
/// [`crate::channel_object::MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES`] (32 KiB);
/// this function never holds more than one content-container chunk in
/// memory, chaining the identity prefix ahead of `reader` with
/// [`Read::chain`] and handing the result straight to
/// [`crate::content::encrypt_content_container_with_key`], which streams up
/// to its own much larger bound (`hub_core::content::CONTENT_MAX_PLAINTEXT_BYTES`)
/// -- decision 21's "the existing content container already streams up to
/// its own bound" rule.
///
/// `writer` must support `Read` as well as `Write + Seek`: once the
/// container is fully written, this function seeks back to its start and
/// streams it back out through a hasher to compute `ciphertext_blob_hash`
/// (the same BLAKE3-of-ciphertext iroh-blobs itself already uses to address
/// a blob) without ever buffering the full ciphertext in memory either.
/// `writer` is left positioned at the exact end of the completed container
/// again afterward, matching every other encrypt function in this crate.
///
/// `file_bytes` is the exact number of bytes this function reads from
/// `reader` -- the caller's own file size, never including the identity
/// prefix. The returned commitment's own `binding.ciphertext_bytes` (and the
/// content container's internal `plaintext_bytes`) both count the prefix
/// too: a caller that wants to show a human this file's size must keep
/// `file_bytes` itself (or, symmetrically on open,
/// [`VerifiedChannelAttachment::file_bytes`]), never derive it from either
/// of those wire-level counts.
pub fn encrypt_channel_attachment_with_epoch(
    epoch_key: &ChannelEpochKey,
    identity: &ChannelObjectIdentity,
    file_bytes: u64,
    reader: &mut impl Read,
    writer: &mut (impl Read + Write + Seek),
    entropy: &mut impl EntropySource,
) -> Result<ChannelObjectCommitment, ChannelObjectCryptoError> {
    let content_id = derive_channel_object_id(identity)?;
    let content_key = derive_channel_message_key(epoch_key, identity)?;
    let identity_bytes = encode_canonical_body(identity)?;
    let too_large = ContentCryptoError::Format(ContentFormatError::PlaintextTooLarge);
    let total_plaintext_bytes = (identity_bytes.len() as u64)
        .checked_add(file_bytes)
        .ok_or(ChannelObjectCryptoError::Content(too_large))?;

    let mut chained = Cursor::new(identity_bytes).chain(reader);
    let encrypted = encrypt_content_container_with_key(
        &mut chained,
        total_plaintext_bytes,
        writer,
        content_id,
        content_key,
        entropy,
    )?;
    let ciphertext_bytes = encrypted.ciphertext_bytes;
    let ciphertext_blob_hash = hash_written_ciphertext(writer, ciphertext_bytes)?;

    let commitment = ChannelObjectCommitment {
        version: WireVersion::new(),
        identity: *identity,
        binding: ContentDescriptorBinding {
            version: WireVersion::new(),
            content_id,
            content_kind: ContentKind::FILE,
            container_version: CONTENT_CONTAINER_VERSION,
            cipher_suite: CONTENT_CIPHER_SUITE,
            key_wrap_suite: KeyWrapSuite::new(),
            revision: 1,
            ciphertext_blob_hash,
            ciphertext_bytes,
            expires_at_ms: None,
        },
    };
    commitment.validate_shape()?;
    Ok(commitment)
}

/// Reads exactly `ciphertext_bytes` back from the start of `writer` --
/// which [`encrypt_channel_attachment_with_epoch`] has just finished writing
/// a completed content container to -- and returns their BLAKE3 hash,
/// without ever holding the full ciphertext in memory. Leaves `writer`
/// positioned at the exact end of the container again, matching every
/// encrypt function in this crate.
fn hash_written_ciphertext(
    writer: &mut (impl Read + Seek),
    ciphertext_bytes: u64,
) -> Result<CiphertextBlobHash, ChannelObjectCryptoError> {
    writer
        .seek(SeekFrom::Start(0))
        .map_err(ContentCryptoError::from)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0_u8; 65_536];
    let mut remaining = ciphertext_bytes;
    while remaining > 0 {
        let want = usize::try_from(remaining.min(buffer.len() as u64))
            .expect("chunk read length is bounded by a small fixed buffer");
        writer
            .read_exact(&mut buffer[..want])
            .map_err(ContentCryptoError::from)?;
        hasher.update(&buffer[..want]);
        remaining -= want as u64;
    }
    writer
        .seek(SeekFrom::Start(ciphertext_bytes))
        .map_err(ContentCryptoError::from)?;
    Ok(CiphertextBlobHash::from_bytes(
        *hasher.finalize().as_bytes(),
    ))
}

/// One attachment encrypted straight into a plain `Write` (P7 5.6): the
/// content id and ciphertext byte count, with the ciphertext hash to come from
/// the blob import that consumed the stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamedChannelObject {
    pub content_id: ContentId,
    pub ciphertext_bytes: u64,
}

impl StreamedChannelObject {
    /// The commitment this streamed object needs, given the hash the blob
    /// import computed over the exact bytes written.
    pub fn commitment(
        &self,
        identity: &ChannelObjectIdentity,
        ciphertext_blob_hash: CiphertextBlobHash,
    ) -> Result<ChannelObjectCommitment, ChannelObjectCryptoError> {
        let commitment = ChannelObjectCommitment {
            version: WireVersion::new(),
            identity: *identity,
            binding: ContentDescriptorBinding {
                version: WireVersion::new(),
                content_id: self.content_id,
                content_kind: ContentKind::FILE,
                container_version: CONTENT_CONTAINER_VERSION,
                cipher_suite: CONTENT_CIPHER_SUITE,
                key_wrap_suite: KeyWrapSuite::new(),
                revision: 1,
                ciphertext_blob_hash,
                ciphertext_bytes: self.ciphertext_bytes,
                expires_at_ms: None,
            },
        };
        commitment.validate_shape()?;
        Ok(commitment)
    }
}

/// The BLAKE3 hash of one attachment's full container plaintext: the
/// canonical identity prefix followed by exactly `file_bytes` from `reader`.
/// A streaming encryptor writes the manifest from this before it streams the
/// ciphertext into a sink that cannot seek back.
pub fn channel_attachment_plaintext_hash(
    identity: &ChannelObjectIdentity,
    reader: &mut impl Read,
    file_bytes: u64,
) -> Result<[u8; 32], ChannelObjectCryptoError> {
    let identity_bytes = encode_canonical_body(identity)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&identity_bytes);
    let mut buffer = [0_u8; 65_536];
    let mut remaining = file_bytes;
    while remaining > 0 {
        let want = usize::try_from(remaining.min(buffer.len() as u64))
            .expect("chunk read length is bounded by a small fixed buffer");
        reader
            .read_exact(&mut buffer[..want])
            .map_err(ContentCryptoError::from)?;
        hasher.update(&buffer[..want]);
        remaining -= want as u64;
    }
    Ok(*hasher.finalize().as_bytes())
}

/// [`encrypt_channel_attachment_with_epoch`] for a non-seekable writer: the
/// caller hashes the plaintext ahead of it with
/// [`channel_attachment_plaintext_hash`], and takes the ciphertext hash from
/// the blob store's import. Same container, same identity-bound key.
pub fn encrypt_channel_attachment_stream_with_epoch(
    epoch_key: &ChannelEpochKey,
    identity: &ChannelObjectIdentity,
    file_bytes: u64,
    plaintext_blake3: [u8; 32],
    reader: &mut impl Read,
    writer: &mut impl Write,
    entropy: &mut impl EntropySource,
) -> Result<StreamedChannelObject, ChannelObjectCryptoError> {
    let content_id = derive_channel_object_id(identity)?;
    let content_key = derive_channel_message_key(epoch_key, identity)?;
    let identity_bytes = encode_canonical_body(identity)?;
    let too_large = ContentCryptoError::Format(ContentFormatError::PlaintextTooLarge);
    let total_plaintext_bytes = (identity_bytes.len() as u64)
        .checked_add(file_bytes)
        .ok_or(ChannelObjectCryptoError::Content(too_large))?;

    let mut chained = Cursor::new(identity_bytes).chain(reader);
    let encrypted = encrypt_content_container_stream_with_key(
        &mut chained,
        total_plaintext_bytes,
        writer,
        content_id,
        content_key,
        plaintext_blake3,
        entropy,
    )?;
    Ok(StreamedChannelObject {
        content_id,
        ciphertext_bytes: encrypted.ciphertext_bytes,
    })
}

/// Opens one streamed ATTACHMENT channel object (ADR 0055 plan slice S23,
/// owner decision 21): recomputes the content key from `epoch_key` and
/// `commitment`'s own identity exactly as [`open_channel_object_with_epoch`]
/// does for a message, decrypts `ciphertext` chunk by chunk -- never holding
/// the whole plaintext in memory -- verifies it begins with `commitment`'s
/// own canonical identity bytes, and streams only the file bytes that follow
/// into `writer`.
///
/// Also verifies that the exact number of bytes read from `ciphertext`
/// equals `commitment.binding.ciphertext_bytes`, the same length check
/// [`crate::channel_object::open_channel_object`] makes upfront from an
/// in-memory slice's own `len()`; a `Read` has no such upfront length, so
/// this function counts bytes consumed instead and checks once the inner
/// container decode has finished with them. A content-ID mismatch (the
/// in-memory function's other upfront check) has no separate check here: it
/// is instead caught by AEAD authentication failing, since the container's
/// own per-chunk key is derived from whatever content ID the ciphertext
/// itself embeds, and only a ciphertext genuinely encrypted under this exact
/// derived content key -- which requires knowing `epoch_key` and `identity`
/// -- can ever authenticate.
///
/// **On any error** -- including a content-key/AEAD failure the inner
/// container decrypt already reports, a ciphertext-length mismatch, or an
/// identity-prefix mismatch this function alone checks -- `writer` may
/// contain unauthenticated or mismatched partial bytes and must be
/// discarded, exactly as
/// [`crate::content::decrypt_content_container_to_staging`] already
/// documents for its own `writer` parameter: file bytes are forwarded to
/// `writer` as they stream past the identity prefix, before the container's
/// own trailing authentication and this function's own checks can complete.
/// Every caller decrypts into hidden staging and publishes only after this
/// call returns `Ok`.
pub fn open_channel_attachment_with_epoch(
    epoch_key: &ChannelEpochKey,
    commitment: &ChannelObjectCommitment,
    ciphertext: &mut impl Read,
    writer: &mut impl Write,
) -> Result<VerifiedChannelAttachment, ChannelObjectCryptoError> {
    commitment.validate_shape()?;
    let content_key = derive_channel_message_key(epoch_key, &commitment.identity)?;
    let identity_bytes = encode_canonical_body(&commitment.identity)?;

    let mut counted = CountingReader::new(ciphertext);
    let mut capture = PrefixCapturingWriter::new(writer, identity_bytes.len());
    let verified = decrypt_content_container_to_staging(&mut counted, &mut capture, &content_key)?;
    if counted.count() != commitment.binding.ciphertext_bytes {
        return Err(ChannelObjectCryptoError::CiphertextLengthMismatch);
    }
    let prefix_len = identity_bytes.len() as u64;
    let prefix_matches =
        verified.plaintext_bytes() >= prefix_len && capture.captured() == identity_bytes.as_slice();
    if !prefix_matches {
        return Err(ChannelObjectCryptoError::IdentityPrefixMismatch);
    }
    Ok(VerifiedChannelAttachment {
        file_bytes: verified.plaintext_bytes() - prefix_len,
    })
}

/// Counts bytes read through an inner [`Read`], so
/// [`open_channel_attachment_with_epoch`] can check the exact ciphertext
/// length a caller-supplied stream carried, matching what an in-memory
/// slice's own `len()` already gives
/// [`crate::channel_object::open_channel_object`] for free.
struct CountingReader<'a, R> {
    inner: &'a mut R,
    count: u64,
}
impl<'a, R> CountingReader<'a, R> {
    fn new(inner: &'a mut R) -> Self {
        Self { inner, count: 0 }
    }
    const fn count(&self) -> u64 {
        self.count
    }
}
impl<R: Read> Read for CountingReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.count += read as u64;
        Ok(read)
    }
}

/// Buffers the first `prefix_len` bytes ever written to it, forwarding every
/// byte after that straight to `inner`, so
/// [`open_channel_attachment_with_epoch`] can verify the decrypted
/// plaintext's identity prefix while still streaming only the file bytes
/// that follow it into `inner` -- never buffering the file itself. Correct
/// even when a single `write` call straddles the prefix/file boundary:
/// [`Write::write`] here always reports the full input buffer consumed
/// (buffered, forwarded, or split across both), so the content container's
/// own internal `write_all` calls never retry a short write against it.
struct PrefixCapturingWriter<'a, W> {
    inner: &'a mut W,
    prefix_len: usize,
    captured: Vec<u8>,
}
impl<'a, W: Write> PrefixCapturingWriter<'a, W> {
    fn new(inner: &'a mut W, prefix_len: usize) -> Self {
        Self {
            inner,
            prefix_len,
            captured: Vec::with_capacity(prefix_len),
        }
    }
    fn captured(&self) -> &[u8] {
        &self.captured
    }
}
impl<W: Write> Write for PrefixCapturingWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.captured.len() < self.prefix_len {
            let remaining_prefix = self.prefix_len - self.captured.len();
            let take = remaining_prefix.min(buf.len());
            self.captured.extend_from_slice(&buf[..take]);
            if take < buf.len() {
                self.inner.write_all(&buf[take..])?;
            }
        } else {
            self.inner.write_all(buf)?;
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

// The round-trip / wrong-key / tampered-ciphertext coverage for this
// module's streaming pair lives in `hub-crypto/tests/channel_key_epoch.rs`
// alongside the in-memory pair's own tests, using only this crate's public
// API. The identity-prefix-mismatch case cannot be reached that way: content
// key and content ID are both derived from `identity`
// (`derive_channel_message_key`/`derive_channel_object_id`), so any stream an
// external caller can honestly produce through the public
// `encrypt_channel_attachment_with_epoch` already starts with the right
// prefix by construction, and one that does not (a different identity, or
// tampered bytes) fails AEAD authentication first -- exactly the same reason
// `hub-crypto/tests/channel_object.rs`'s own "identity prefix mismatch" test
// actually exercises `ContentIdMismatch` instead. Reaching the real check
// needs the crate-internal container primitive directly (what an authorized
// but dishonest signer's own client could still do -- see
// `hub_app::scoped_room::projection::ScopedMessageContent::Malformed`'s doc
// comment for the message-side analogue of this exact class of input), so
// this one case is a crate-internal unit test instead.
#[cfg(test)]
mod tests {
    use hub_core::{
        channel_object::ChannelObjectKind,
        ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
        room_scope::{RoomScopeIdBody, RoomScopeKind},
    };

    use super::*;
    use crate::{OsEntropy, content::encrypt_content_container_with_key};

    fn attachment_identity(object_nonce: u8) -> ChannelObjectIdentity {
        ChannelObjectIdentity {
            version: WireVersion::new(),
            scope: RoomScopeIdBody {
                version: WireVersion::new(),
                kind: RoomScopeKind::WRITER_LANE,
                room_id: RoomId::from_bytes([1; 32]),
                channel_id: Some(RoomChannelId::from_bytes([2; 32])),
                subject_account_id: Some(AccountId::from_bytes([3; 32])),
                authority_grant_id: Some(RoomOperationId::from_bytes([5; 32])),
            },
            kind: ChannelObjectKind::ATTACHMENT,
            author_account_id: AccountId::from_bytes([3; 32]),
            author_device_id: DeviceId::from_bytes([4; 32]),
            author_device_generation: 1,
            object_nonce: [object_nonce; 32],
            message: None,
        }
    }

    #[test]
    fn open_rejects_a_stream_whose_identity_prefix_does_not_match() {
        let epoch_key = ChannelEpochKey::generate(&mut OsEntropy).unwrap();
        let identity = attachment_identity(9);
        let content_id = derive_channel_object_id(&identity).unwrap();
        let content_key = derive_channel_message_key(&epoch_key, &identity).unwrap();

        // Encrypted directly through the crate-internal container primitive,
        // bypassing this module's own identity-prefixing: the exact content
        // ID and content key `identity` derives to, but a plaintext that
        // never starts with `identity`'s own canonical bytes. Deliberately
        // longer than `hub_core::limits::CHANNEL_OBJECT_IDENTITY_BYTES`
        // (366, this type's own worst-case ceiling) so the commitment's own
        // `ciphertext_bytes >= minimum` shape check can never be what
        // rejects this input instead of the identity-prefix check this test
        // means to exercise.
        let plaintext: Vec<u8> = (0..400_u32).map(|index| (index % 250) as u8).collect();
        let mut staged = Cursor::new(Vec::new());
        let encrypted = encrypt_content_container_with_key(
            &mut Cursor::new(plaintext.as_slice()),
            plaintext.len() as u64,
            &mut staged,
            content_id,
            content_key,
            &mut OsEntropy,
        )
        .unwrap();
        let ciphertext = staged.into_inner();
        let ciphertext_blob_hash =
            CiphertextBlobHash::from_bytes(*blake3::hash(&ciphertext).as_bytes());

        let commitment = ChannelObjectCommitment {
            version: WireVersion::new(),
            identity,
            binding: ContentDescriptorBinding {
                version: WireVersion::new(),
                content_id,
                content_kind: ContentKind::FILE,
                container_version: CONTENT_CONTAINER_VERSION,
                cipher_suite: CONTENT_CIPHER_SUITE,
                key_wrap_suite: KeyWrapSuite::new(),
                revision: 1,
                ciphertext_blob_hash,
                ciphertext_bytes: encrypted.ciphertext_bytes,
                expires_at_ms: None,
            },
        };
        commitment.validate_shape().unwrap();

        let mut ciphertext_reader = Cursor::new(ciphertext);
        let mut destination = Vec::new();
        let result = open_channel_attachment_with_epoch(
            &epoch_key,
            &commitment,
            &mut ciphertext_reader,
            &mut destination,
        );
        assert!(matches!(
            result,
            Err(ChannelObjectCryptoError::IdentityPrefixMismatch)
        ));
        // No matter how far the mismatch is detected, a caller must treat
        // any bytes already forwarded as unusable -- this only confirms
        // this test did not accidentally pass by writing nothing at all.
        assert!(destination.len() <= plaintext.len());
    }
}
