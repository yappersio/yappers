//! Device-local sealing for bounded message history: a DM's UTF-8 text, or
//! (test round 1, T29h) the canonical body of a DM that carries files, each
//! kind under domains of its own.

use std::{fmt, str};

use hub_core::{
    bounded::BoundedBytes,
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    limits::PAYLOAD_AEAD_TAG_BYTES,
    wire::{HpkeEncapsulation, PacketNonce, WireVersion, WrappedKeyCiphertext},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{
    CryptoError, DeviceKeyBundle, EntropySource,
    provider::{open_payload, seal_payload, unwrap_key_with_info, wrap_key_with_info},
};

/// Opaque device-local keyed index; the derivation key is never exported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalReactionEmojiIndex([u8; 32]);

impl LocalReactionEmojiIndex {
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Q5.1: an emoji is indexed with a device-key-derived keyed BLAKE3 digest.
/// Callers persist only this opaque index and a device-sealed emoji body.
pub fn local_reaction_emoji_index(
    device: &DeviceKeyBundle,
    emoji: &hub_core::channel_reaction::ChannelReactionEmoji,
) -> Result<LocalReactionEmojiIndex, LocalMessageError> {
    hub_core::channel_reaction::validate_reaction_emoji(emoji.as_str())
        .map_err(|_| LocalMessageError::InvalidEncoding)?;
    let secret = device.encryption_key().recipient_secret().secret_bytes();
    let key = Zeroizing::new(blake3::derive_key(
        "hub.message-archive-reaction-key.v1",
        &secret[..],
    ));
    let mut hasher = Zeroizing::new(blake3::Hasher::new_keyed(&key));
    hasher.update(emoji.as_str().as_bytes());
    Ok(LocalReactionEmojiIndex(*hasher.finalize().as_bytes()))
}

/// Internal-at-rest identifier only: never a network PacketId, receipt,
/// outbox identity, or evidence of an original sender packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalReactionSealId([u8; 32]);

impl LocalReactionSealId {
    pub fn from_stored_bytes(bytes: [u8; 32]) -> Result<Self, LocalMessageError> {
        if bytes == [0; 32] {
            return Err(LocalMessageError::InvalidBinding);
        }
        Ok(Self(bytes))
    }
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Visible local selectors. Admission time binds this local ciphertext but is
/// deliberately excluded from the stable logical sealing identifier.
#[derive(Clone, Copy)]
pub struct LocalReactionSealScope {
    pub account: AccountId,
    pub peer: AccountId,
    pub reactor: AccountId,
    pub target: DeliveryId,
    pub delivery: DeliveryId,
    pub reacted_at_ms: u64,
    pub admitted_at_ms: u64,
}

/// Purpose-specific wrapper: generic local-message binding and its synthetic
/// internal slot are private to Crypto, so no network packet identity escapes.
pub struct LocalReactionSealBinding {
    scope: LocalReactionSealScope,
    id: LocalReactionSealId,
    inner: LocalMessageBinding,
}

impl LocalReactionSealBinding {
    pub fn for_body(
        device: &DeviceKeyBundle,
        scope: LocalReactionSealScope,
        body: &hub_core::direct_message::DirectMessageReaction,
    ) -> Result<Self, LocalMessageError> {
        let id = reaction_seal_id(device, scope, body)?;
        Self::from_stored(device, scope, id)
    }

    pub fn from_stored(
        device: &DeviceKeyBundle,
        scope: LocalReactionSealScope,
        id: LocalReactionSealId,
    ) -> Result<Self, LocalMessageError> {
        let direction = if scope.reactor == scope.account {
            LocalMessageDirection::Outgoing
        } else if scope.reactor == scope.peer {
            LocalMessageDirection::Incoming
        } else {
            return Err(LocalMessageError::InvalidBinding);
        };
        if scope.account == scope.peer
            || scope.account.as_bytes() == &[0; 32]
            || scope.peer.as_bytes() == &[0; 32]
            || scope.target.as_bytes() == &[0; 16]
            || scope.delivery.as_bytes() == &[0; 16]
            || scope.delivery == scope.target
            || scope.reacted_at_ms == 0
            || scope.admitted_at_ms == 0
        {
            return Err(LocalMessageError::InvalidBinding);
        }
        let inner = LocalMessageBinding::new(
            device,
            scope.account,
            scope.peer,
            direction,
            scope.delivery,
            // Purpose-separated local slot, NEVER an original network packet.
            PacketId::from_bytes(*id.as_bytes()),
            scope.reacted_at_ms,
            scope.admitted_at_ms,
            u64::MAX - 1,
        );
        inner.validate()?;
        Ok(Self { scope, id, inner })
    }

    pub const fn identifier(&self) -> LocalReactionSealId {
        self.id
    }
}

fn reaction_seal_id(
    device: &DeviceKeyBundle,
    scope: LocalReactionSealScope,
    body: &hub_core::direct_message::DirectMessageReaction,
) -> Result<LocalReactionSealId, LocalMessageError> {
    body.validate_shape()
        .map_err(|_| LocalMessageError::InvalidEncoding)?;
    if body.target != scope.target {
        return Err(LocalMessageError::InvalidBinding);
    }
    let canonical = hub_core::codec::encode_canonical_body(body)
        .map_err(|_| LocalMessageError::InvalidEncoding)?;
    let secret = device.encryption_key().recipient_secret().secret_bytes();
    let key = Zeroizing::new(blake3::derive_key(
        "hub.local-reaction-seal-id-key.v1",
        &secret[..],
    ));
    let mut hash = Zeroizing::new(blake3::Hasher::new_keyed(&key));
    hash.update(b"hub.local-reaction-seal-id.v1");
    for bytes in [
        scope.account.as_bytes().as_slice(),
        scope.peer.as_bytes().as_slice(),
        scope.reactor.as_bytes().as_slice(),
        scope.target.as_bytes().as_slice(),
        scope.delivery.as_bytes().as_slice(),
    ] {
        hash.update(bytes);
    }
    hash.update(&scope.reacted_at_ms.to_be_bytes());
    hash.update(&(canonical.len() as u64).to_be_bytes());
    hash.update(&canonical);
    LocalReactionSealId::from_stored_bytes(*hash.finalize().as_bytes())
}

pub fn seal_local_reaction(
    device: &DeviceKeyBundle,
    binding: &LocalReactionSealBinding,
    body: &hub_core::direct_message::DirectMessageReaction,
    entropy: &mut impl EntropySource,
) -> Result<SealedLocalMessage, LocalMessageError> {
    if reaction_seal_id(device, binding.scope, body)? != binding.id {
        return Err(LocalMessageError::InvalidBinding);
    }
    let bytes = hub_core::codec::encode_canonical_body(body)
        .map_err(|_| LocalMessageError::InvalidEncoding)?;
    seal_local_message_body(device, &binding.inner, &bytes, entropy)
}

pub fn open_local_reaction(
    device: &DeviceKeyBundle,
    binding: &LocalReactionSealBinding,
    sealed: &SealedLocalMessage,
) -> Result<hub_core::direct_message::DirectMessageReaction, LocalMessageError> {
    let bytes = open_local_message_body(device, &binding.inner, sealed)?;
    let body = hub_core::codec::decode_canonical_body(&bytes)
        .map_err(|_| LocalMessageError::InvalidEncoding)?;
    if reaction_seal_id(device, binding.scope, &body)? != binding.id {
        return Err(LocalMessageError::InvalidBinding);
    }
    Ok(body)
}

const RECORD_MAGIC: &[u8; 8] = b"HUBMSG\0\0";
const KEY_WRAP_INFO_DOMAIN: &[u8] = b"hub.local-message-key-wrap.v1";
const KEY_AAD_DOMAIN: &[u8] = b"hub.local-message-key-aad.v1";
const PAYLOAD_AAD_DOMAIN: &[u8] = b"hub.local-message-payload-aad.v1";
const BODY_KEY_WRAP_INFO_DOMAIN: &[u8] = b"hub.local-message-body-key-wrap.v1";
const BODY_KEY_AAD_DOMAIN: &[u8] = b"hub.local-message-body-key-aad.v1";
const BODY_PAYLOAD_AAD_DOMAIN: &[u8] = b"hub.local-message-body-payload-aad.v1";
const BINDING_BYTES: usize = AccountId::BYTE_LEN
    + DeviceId::BYTE_LEN
    + size_of::<u32>()
    + AccountId::BYTE_LEN
    + size_of::<u8>()
    + DeliveryId::BYTE_LEN
    + PacketId::BYTE_LEN
    + size_of::<u64>()
    + size_of::<u64>()
    + size_of::<u64>();

/// Exact maximum byte length of one archived local message: its UTF-8 text,
/// or its structured body.
pub const MAX_LOCAL_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_LOCAL_MESSAGE_CIPHERTEXT_BYTES: usize = MAX_LOCAL_MESSAGE_BYTES + PAYLOAD_AEAD_TAG_BYTES;

/// Maximum durable encoding accepted by [`SealedLocalMessage::decode`].
pub const MAX_SEALED_LOCAL_MESSAGE_BYTES: usize =
    RECORD_MAGIC.len() + MAX_LOCAL_MESSAGE_CIPHERTEXT_BYTES + 128;

/// The three domains one kind of sealed local message is bound under.
struct SealDomains {
    key_wrap_info: &'static [u8],
    key_aad: &'static [u8],
    payload_aad: &'static [u8],
}

const TEXT_DOMAINS: SealDomains = SealDomains {
    key_wrap_info: KEY_WRAP_INFO_DOMAIN,
    key_aad: KEY_AAD_DOMAIN,
    payload_aad: PAYLOAD_AAD_DOMAIN,
};

const BODY_DOMAINS: SealDomains = SealDomains {
    key_wrap_info: BODY_KEY_WRAP_INFO_DOMAIN,
    key_aad: BODY_KEY_AAD_DOMAIN,
    payload_aad: BODY_PAYLOAD_AAD_DOMAIN,
};

/// Direction of one message relative to this local account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LocalMessageDirection {
    Incoming = 1,
    Outgoing = 2,
}

impl LocalMessageDirection {
    const fn code(self) -> u8 {
        self as u8
    }
}

/// Visible selectors authenticated to one device-local encrypted message body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalMessageBinding {
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    peer_account_id: AccountId,
    direction: LocalMessageDirection,
    delivery_id: DeliveryId,
    packet_id: PacketId,
    created_at_ms: u64,
    admitted_at_ms: u64,
    archive_seq: u64,
}

impl LocalMessageBinding {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        device: &DeviceKeyBundle,
        account_id: AccountId,
        peer_account_id: AccountId,
        direction: LocalMessageDirection,
        delivery_id: DeliveryId,
        packet_id: PacketId,
        created_at_ms: u64,
        admitted_at_ms: u64,
        archive_seq: u64,
    ) -> Self {
        Self {
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            peer_account_id,
            direction,
            delivery_id,
            packet_id,
            created_at_ms,
            admitted_at_ms,
            archive_seq,
        }
    }

    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub const fn device_id(&self) -> DeviceId {
        self.device_id
    }

    #[must_use]
    pub const fn device_generation(&self) -> u32 {
        self.device_generation
    }

    #[must_use]
    pub const fn peer_account_id(&self) -> AccountId {
        self.peer_account_id
    }

    #[must_use]
    pub const fn direction(&self) -> LocalMessageDirection {
        self.direction
    }

    #[must_use]
    pub const fn delivery_id(&self) -> DeliveryId {
        self.delivery_id
    }

    #[must_use]
    pub const fn packet_id(&self) -> PacketId {
        self.packet_id
    }

    #[must_use]
    pub const fn created_at_ms(&self) -> u64 {
        self.created_at_ms
    }

    #[must_use]
    pub const fn admitted_at_ms(&self) -> u64 {
        self.admitted_at_ms
    }

    #[must_use]
    pub const fn archive_seq(&self) -> u64 {
        self.archive_seq
    }

    fn matches_device(&self, device: &DeviceKeyBundle) -> bool {
        self.device_id == device.device_id() && self.device_generation == device.generation()
    }

    fn validate(&self) -> Result<(), LocalMessageError> {
        if self.device_generation == 0
            || self.archive_seq == 0
            || self.created_at_ms == 0
            || self.admitted_at_ms == 0
            || self.account_id == self.peer_account_id
        {
            return Err(LocalMessageError::InvalidBinding);
        }
        Ok(())
    }
}

/// Opaque device-local encrypted text suitable for bounded durable storage.
#[derive(Clone, PartialEq, Eq)]
pub struct SealedLocalMessage {
    version: WireVersion,
    nonce: PacketNonce,
    encapsulated_key: HpkeEncapsulation,
    wrapped_key: WrappedKeyCiphertext,
    ciphertext: BoundedBytes<MAX_LOCAL_MESSAGE_CIPHERTEXT_BYTES>,
}

#[derive(Serialize, Deserialize)]
struct SealedLocalMessageWire {
    version: WireVersion,
    nonce: PacketNonce,
    encapsulated_key: HpkeEncapsulation,
    wrapped_key: WrappedKeyCiphertext,
    ciphertext: BoundedBytes<MAX_LOCAL_MESSAGE_CIPHERTEXT_BYTES>,
}

impl SealedLocalMessage {
    /// Encodes one canonical, bounded durable record.
    pub fn encode(&self) -> Result<Vec<u8>, LocalMessageError> {
        self.validate()?;
        let body = postcard::to_allocvec(&SealedLocalMessageWire::from(self))
            .map_err(|_| LocalMessageError::InvalidEncoding)?;
        let total = RECORD_MAGIC
            .len()
            .checked_add(body.len())
            .ok_or(LocalMessageError::InvalidEncoding)?;
        if total > MAX_SEALED_LOCAL_MESSAGE_BYTES {
            return Err(LocalMessageError::InvalidEncoding);
        }

        let mut encoded = Vec::with_capacity(total);
        encoded.extend_from_slice(RECORD_MAGIC);
        encoded.extend_from_slice(&body);
        Ok(encoded)
    }

    /// Decodes one canonical record without accepting oversized or trailing data.
    pub fn decode(encoded: &[u8]) -> Result<Self, LocalMessageError> {
        if encoded.len() > MAX_SEALED_LOCAL_MESSAGE_BYTES || !encoded.starts_with(RECORD_MAGIC) {
            return Err(LocalMessageError::InvalidEncoding);
        }
        let body = &encoded[RECORD_MAGIC.len()..];
        let (wire, trailing) = postcard::take_from_bytes::<SealedLocalMessageWire>(body)
            .map_err(|_| LocalMessageError::InvalidEncoding)?;
        if !trailing.is_empty()
            || postcard::to_allocvec(&wire).map_err(|_| LocalMessageError::InvalidEncoding)? != body
        {
            return Err(LocalMessageError::InvalidEncoding);
        }

        let message = Self::from(wire);
        message.validate()?;
        Ok(message)
    }

    /// Encrypted message length, including the XChaCha20-Poly1305 tag.
    #[must_use]
    pub fn ciphertext_len(&self) -> usize {
        self.ciphertext.len()
    }

    fn validate(&self) -> Result<(), LocalMessageError> {
        if !(PAYLOAD_AEAD_TAG_BYTES..=MAX_LOCAL_MESSAGE_CIPHERTEXT_BYTES)
            .contains(&self.ciphertext.len())
        {
            return Err(LocalMessageError::InvalidEncoding);
        }
        Ok(())
    }
}

impl fmt::Debug for SealedLocalMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SealedLocalMessage")
            .field("version", &self.version)
            .field("ciphertext_bytes", &self.ciphertext.len())
            .field("protected_material", &"[REDACTED]")
            .finish()
    }
}

impl From<&SealedLocalMessage> for SealedLocalMessageWire {
    fn from(message: &SealedLocalMessage) -> Self {
        Self {
            version: message.version,
            nonce: message.nonce,
            encapsulated_key: message.encapsulated_key,
            wrapped_key: message.wrapped_key,
            ciphertext: message.ciphertext.clone(),
        }
    }
}

impl From<SealedLocalMessageWire> for SealedLocalMessage {
    fn from(message: SealedLocalMessageWire) -> Self {
        Self {
            version: message.version,
            nonce: message.nonce,
            encapsulated_key: message.encapsulated_key,
            wrapped_key: message.wrapped_key,
            ciphertext: message.ciphertext,
        }
    }
}

/// Seals one validated UTF-8 message to the bound local device.
pub fn seal_local_message(
    device: &DeviceKeyBundle,
    binding: &LocalMessageBinding,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<SealedLocalMessage, LocalMessageError> {
    binding.validate()?;
    if !binding.matches_device(device) {
        return Err(LocalMessageError::SelectorMismatch);
    }
    validate_plaintext(plaintext)?;
    seal_validated_bytes(device, binding, plaintext, entropy)
}

/// Opens one message only under its exact device and metadata binding.
pub fn open_local_message(
    device: &DeviceKeyBundle,
    binding: &LocalMessageBinding,
    message: &SealedLocalMessage,
) -> Result<String, LocalMessageError> {
    let plaintext = open_with_domains(device, binding, message, &TEXT_DOMAINS)?;
    validate_plaintext(&plaintext)?;
    String::from_utf8(plaintext).map_err(|_| LocalMessageError::InvalidUtf8)
}

/// Seals one structured message body -- a canonical encoding rather than
/// bare text, the body of a DM that carries files (test round 1, T29h) -- to
/// the bound local device, under domains of its own, so a body never opens as
/// text and text never opens as a body.
pub fn seal_local_message_body(
    device: &DeviceKeyBundle,
    binding: &LocalMessageBinding,
    body: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<SealedLocalMessage, LocalMessageError> {
    binding.validate()?;
    if !binding.matches_device(device) {
        return Err(LocalMessageError::SelectorMismatch);
    }
    if body.len() > MAX_LOCAL_MESSAGE_BYTES {
        return Err(LocalMessageError::MessageTooLarge);
    }
    seal_with_domains(device, binding, body, &BODY_DOMAINS, entropy)
}

/// Opens one structured message body [`seal_local_message_body`] sealed, only
/// under its exact device and metadata binding.
pub fn open_local_message_body(
    device: &DeviceKeyBundle,
    binding: &LocalMessageBinding,
    message: &SealedLocalMessage,
) -> Result<Vec<u8>, LocalMessageError> {
    let body = open_with_domains(device, binding, message, &BODY_DOMAINS)?;
    if body.len() > MAX_LOCAL_MESSAGE_BYTES {
        return Err(LocalMessageError::MessageTooLarge);
    }
    Ok(body)
}

fn open_with_domains(
    device: &DeviceKeyBundle,
    binding: &LocalMessageBinding,
    message: &SealedLocalMessage,
    domains: &SealDomains,
) -> Result<Vec<u8>, LocalMessageError> {
    binding.validate()?;
    if !binding.matches_device(device) {
        return Err(LocalMessageError::SelectorMismatch);
    }
    message.validate()?;

    let key_aad = binding_aad(domains.key_aad, binding);
    let content_key = unwrap_key_with_info(
        device.encryption_key().recipient_secret(),
        message.encapsulated_key.as_bytes(),
        message.wrapped_key.as_bytes(),
        domains.key_wrap_info,
        &key_aad,
    )
    .map_err(|_| LocalMessageError::OpenFailed)?;
    let payload_aad = binding_aad(domains.payload_aad, binding);
    open_payload(
        &content_key,
        message.nonce.as_bytes(),
        message.ciphertext.as_slice(),
        &payload_aad,
    )
    .map_err(|_| LocalMessageError::OpenFailed)
}

fn seal_validated_bytes(
    device: &DeviceKeyBundle,
    binding: &LocalMessageBinding,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<SealedLocalMessage, LocalMessageError> {
    seal_with_domains(device, binding, plaintext, &TEXT_DOMAINS, entropy)
}

fn seal_with_domains(
    device: &DeviceKeyBundle,
    binding: &LocalMessageBinding,
    plaintext: &[u8],
    domains: &SealDomains,
    entropy: &mut impl EntropySource,
) -> Result<SealedLocalMessage, LocalMessageError> {
    let mut nonce = [0_u8; 24];
    entropy
        .fill(&mut nonce)
        .map_err(|_| LocalMessageError::EntropyUnavailable)?;
    let mut content_key = Zeroizing::new([0_u8; 32]);
    entropy
        .fill(&mut content_key[..])
        .map_err(|_| LocalMessageError::EntropyUnavailable)?;

    let key_aad = binding_aad(domains.key_aad, binding);
    let (encapsulated_key, wrapped_key) = wrap_key_with_info(
        device.encryption_key().public_key(),
        &content_key,
        domains.key_wrap_info,
        &key_aad,
        entropy,
    )
    .map_err(map_seal_error)?;
    let payload_aad = binding_aad(domains.payload_aad, binding);
    let ciphertext = seal_payload(&content_key, &nonce, plaintext, &payload_aad)
        .map_err(|_| LocalMessageError::SealFailed)?;

    Ok(SealedLocalMessage {
        version: WireVersion::new(),
        nonce: PacketNonce::from_bytes(nonce),
        encapsulated_key: HpkeEncapsulation::from_bytes(encapsulated_key),
        wrapped_key: WrappedKeyCiphertext::from_bytes(wrapped_key),
        ciphertext: BoundedBytes::new(ciphertext).map_err(|_| LocalMessageError::SealFailed)?,
    })
}

fn validate_plaintext(plaintext: &[u8]) -> Result<(), LocalMessageError> {
    if plaintext.len() > MAX_LOCAL_MESSAGE_BYTES {
        return Err(LocalMessageError::MessageTooLarge);
    }
    let text = str::from_utf8(plaintext).map_err(|_| LocalMessageError::InvalidUtf8)?;
    hub_core::bounded::check_characters(text, hub_core::limits::MESSAGE_TEXT_CHARS)
        .map_err(|_| LocalMessageError::MessageTooLarge)?;
    Ok(())
}

fn binding_aad(domain: &[u8], binding: &LocalMessageBinding) -> Vec<u8> {
    let mut aad = Vec::with_capacity(domain.len() + BINDING_BYTES);
    aad.extend_from_slice(domain);
    aad.extend_from_slice(binding.account_id.as_bytes());
    aad.extend_from_slice(binding.device_id.as_bytes());
    aad.extend_from_slice(&binding.device_generation.to_be_bytes());
    aad.extend_from_slice(binding.peer_account_id.as_bytes());
    aad.push(binding.direction.code());
    aad.extend_from_slice(binding.delivery_id.as_bytes());
    aad.extend_from_slice(binding.packet_id.as_bytes());
    aad.extend_from_slice(&binding.created_at_ms.to_be_bytes());
    aad.extend_from_slice(&binding.admitted_at_ms.to_be_bytes());
    aad.extend_from_slice(&binding.archive_seq.to_be_bytes());
    debug_assert_eq!(aad.len(), domain.len() + BINDING_BYTES);
    aad
}

fn map_seal_error(error: CryptoError) -> LocalMessageError {
    match error {
        CryptoError::EntropyUnavailable => LocalMessageError::EntropyUnavailable,
        _ => LocalMessageError::SealFailed,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LocalMessageError {
    #[error("local message binding is invalid")]
    InvalidBinding,
    #[error("local message exceeds the 16 KiB limit")]
    MessageTooLarge,
    #[error("local message is not valid UTF-8")]
    InvalidUtf8,
    #[error("local message selector does not match the local device")]
    SelectorMismatch,
    #[error("operating-system entropy is unavailable")]
    EntropyUnavailable,
    #[error("local message sealing failed")]
    SealFailed,
    #[error("local message opening failed")]
    OpenFailed,
    #[error("sealed local message encoding is invalid")]
    InvalidEncoding,
}

#[cfg(test)]
#[path = "local_message/tests.rs"]
mod tests;

#[cfg(test)]
mod reaction_index_tests {
    use super::*;
    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), crate::EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    #[test]
    fn reaction_index_is_stable_but_device_and_emoji_specific() {
        let mut entropy = Entropy(61);
        let one = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let two = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let emoji = hub_core::channel_reaction::ChannelReactionEmoji::new("👍".to_owned()).unwrap();
        let other = hub_core::channel_reaction::ChannelReactionEmoji::new("👎".to_owned()).unwrap();
        let index = local_reaction_emoji_index(&one, &emoji).unwrap();
        assert_eq!(index, local_reaction_emoji_index(&one, &emoji).unwrap());
        assert_ne!(index, local_reaction_emoji_index(&two, &emoji).unwrap());
        assert_ne!(index, local_reaction_emoji_index(&one, &other).unwrap());
        assert_eq!(index.as_bytes().len(), 32);
    }

    #[test]
    fn reaction_index_refuses_non_grapheme_input() {
        let device = DeviceKeyBundle::generate(1, &mut Entropy(91)).unwrap();
        let invalid =
            hub_core::channel_reaction::ChannelReactionEmoji::new("two".to_owned()).unwrap();
        assert_eq!(
            local_reaction_emoji_index(&device, &invalid),
            Err(LocalMessageError::InvalidEncoding)
        );
    }
}

#[cfg(test)]
mod reaction_seal_tests {
    use super::*;
    use hub_core::{
        channel_reaction::ChannelReactionEmoji, direct_message::DirectMessageReaction,
        wire::WireVersion,
    };
    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), crate::EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }
    #[test]
    fn local_dm_text_accepts_four_thousand_scalars_within_its_byte_bound() {
        let device = DeviceKeyBundle::generate(1, &mut Entropy(31)).unwrap();
        let binding = LocalMessageBinding::new(
            &device,
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            LocalMessageDirection::Outgoing,
            DeliveryId::from_bytes([3; 16]),
            PacketId::from_bytes([4; 32]),
            1,
            2,
            1,
        );
        let text = "\u{1f980}".repeat(hub_core::limits::MESSAGE_TEXT_CHARS);
        assert_eq!(text.len(), 16_000);
        let sealed =
            seal_local_message(&device, &binding, text.as_bytes(), &mut Entropy(41)).unwrap();
        assert_eq!(
            open_local_message(&device, &binding, &sealed).unwrap(),
            text
        );
        assert!(hub_core::direct_message::DirectMessageText::new(text.clone()).is_ok());
        let over = text + "a";
        assert!(
            hub_core::direct_message::DirectMessageText::new(
                "x".repeat(MAX_LOCAL_MESSAGE_BYTES + 1)
            )
            .is_err()
        );
        assert!(matches!(
            seal_local_message(&device, &binding, over.as_bytes(), &mut Entropy(51)),
            Err(LocalMessageError::MessageTooLarge)
        ));
    }
    fn fixture() -> (
        DeviceKeyBundle,
        LocalReactionSealScope,
        DirectMessageReaction,
    ) {
        let device = DeviceKeyBundle::generate(1, &mut Entropy(51)).unwrap();
        let scope = LocalReactionSealScope {
            account: AccountId::from_bytes([1; 32]),
            peer: AccountId::from_bytes([2; 32]),
            reactor: AccountId::from_bytes([2; 32]),
            target: DeliveryId::from_bytes([3; 16]),
            delivery: DeliveryId::from_bytes([4; 16]),
            reacted_at_ms: 100,
            admitted_at_ms: 200,
        };
        let body = DirectMessageReaction {
            version: WireVersion::new(),
            target: scope.target,
            emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
            present: true,
            ext: Default::default(),
        };
        (device, scope, body)
    }
    #[test]
    fn logical_local_id_excludes_arrival_but_corroborates_ciphertext_selectors() {
        let (device, scope, body) = fixture();
        let one = LocalReactionSealBinding::for_body(&device, scope, &body).unwrap();
        let later = LocalReactionSealBinding::for_body(
            &device,
            LocalReactionSealScope {
                admitted_at_ms: 300,
                ..scope
            },
            &body,
        )
        .unwrap();
        assert_eq!(one.identifier(), later.identifier());
        let sealed = seal_local_reaction(&device, &one, &body, &mut Entropy(71)).unwrap();
        assert_eq!(open_local_reaction(&device, &one, &sealed).unwrap(), body);
        assert!(open_local_reaction(&device, &later, &sealed).is_err());
        let wrong = LocalReactionSealBinding::from_stored(
            &device,
            LocalReactionSealScope {
                delivery: DeliveryId::from_bytes([5; 16]),
                ..scope
            },
            one.identifier(),
        )
        .unwrap();
        assert!(open_local_reaction(&device, &wrong, &sealed).is_err());
    }
    #[test]
    fn logical_local_id_is_secret_keyed_and_body_time_reactor_specific() {
        let (device, scope, body) = fixture();
        let id = LocalReactionSealBinding::for_body(&device, scope, &body)
            .unwrap()
            .identifier();
        let other = DeviceKeyBundle::generate(1, &mut Entropy(82)).unwrap();
        assert_ne!(
            id,
            LocalReactionSealBinding::for_body(&other, scope, &body)
                .unwrap()
                .identifier()
        );
        for changed in [
            LocalReactionSealScope {
                reacted_at_ms: 101,
                ..scope
            },
            LocalReactionSealScope {
                reactor: scope.account,
                ..scope
            },
        ] {
            assert_ne!(
                id,
                LocalReactionSealBinding::for_body(&device, changed, &body)
                    .unwrap()
                    .identifier()
            );
        }
        let mut changed = body.clone();
        changed.present = false;
        assert_ne!(
            id,
            LocalReactionSealBinding::for_body(&device, scope, &changed)
                .unwrap()
                .identifier()
        );
        let binding = LocalReactionSealBinding::for_body(&device, scope, &body).unwrap();
        assert!(seal_local_reaction(&device, &binding, &changed, &mut Entropy(13)).is_err());
    }
}
