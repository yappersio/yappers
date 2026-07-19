//! Device-local sealing for bounded UTF-8 message history.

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

const RECORD_MAGIC: &[u8; 8] = b"HUBMSG\0\0";
const KEY_WRAP_INFO_DOMAIN: &[u8] = b"hub.local-message-key-wrap.v1";
const KEY_AAD_DOMAIN: &[u8] = b"hub.local-message-key-aad.v1";
const PAYLOAD_AAD_DOMAIN: &[u8] = b"hub.local-message-payload-aad.v1";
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

/// Exact maximum UTF-8 byte length of one archived local message.
pub const MAX_LOCAL_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_LOCAL_MESSAGE_CIPHERTEXT_BYTES: usize = MAX_LOCAL_MESSAGE_BYTES + PAYLOAD_AEAD_TAG_BYTES;

/// Maximum durable encoding accepted by [`SealedLocalMessage::decode`].
pub const MAX_SEALED_LOCAL_MESSAGE_BYTES: usize =
    RECORD_MAGIC.len() + MAX_LOCAL_MESSAGE_CIPHERTEXT_BYTES + 128;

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
        if self.version != WireVersion::new()
            || !(PAYLOAD_AEAD_TAG_BYTES..=MAX_LOCAL_MESSAGE_CIPHERTEXT_BYTES)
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
    binding.validate()?;
    if !binding.matches_device(device) {
        return Err(LocalMessageError::SelectorMismatch);
    }
    message.validate()?;

    let key_aad = binding_aad(KEY_AAD_DOMAIN, binding);
    let content_key = unwrap_key_with_info(
        device.encryption_key().recipient_secret(),
        message.encapsulated_key.as_bytes(),
        message.wrapped_key.as_bytes(),
        KEY_WRAP_INFO_DOMAIN,
        &key_aad,
    )
    .map_err(|_| LocalMessageError::OpenFailed)?;
    let payload_aad = binding_aad(PAYLOAD_AAD_DOMAIN, binding);
    let plaintext = open_payload(
        &content_key,
        message.nonce.as_bytes(),
        message.ciphertext.as_slice(),
        &payload_aad,
    )
    .map_err(|_| LocalMessageError::OpenFailed)?;
    validate_plaintext(&plaintext)?;
    String::from_utf8(plaintext).map_err(|_| LocalMessageError::InvalidUtf8)
}

fn seal_validated_bytes(
    device: &DeviceKeyBundle,
    binding: &LocalMessageBinding,
    plaintext: &[u8],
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

    let key_aad = binding_aad(KEY_AAD_DOMAIN, binding);
    let (encapsulated_key, wrapped_key) = wrap_key_with_info(
        device.encryption_key().public_key(),
        &content_key,
        KEY_WRAP_INFO_DOMAIN,
        &key_aad,
        entropy,
    )
    .map_err(map_seal_error)?;
    let payload_aad = binding_aad(PAYLOAD_AAD_DOMAIN, binding);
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
    str::from_utf8(plaintext).map_err(|_| LocalMessageError::InvalidUtf8)?;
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
    #[error("local message exceeds the 16 KiB UTF-8 limit")]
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
mod tests {
    use hub_core::ids::{AccountId, DeliveryId, PacketId};

    use super::*;
    use crate::{EntropyError, provider::unwrap_content_key};

    #[test]
    fn local_message_roundtrip_encoding_and_debug_are_bounded_and_redacted() {
        let (device, binding) = fixture(1);
        assert_eq!(binding.admitted_at_ms(), 1_784_153_600_100);
        let mut entropy = FillEntropy(10);
        let message =
            seal_local_message(&device, &binding, b"private message body", &mut entropy).unwrap();
        let encoded = message.encode().unwrap();
        assert!(encoded.len() <= MAX_SEALED_LOCAL_MESSAGE_BYTES);
        let decoded = SealedLocalMessage::decode(&encoded).unwrap();
        assert_eq!(decoded, message);
        assert_eq!(
            open_local_message(&device, &binding, &decoded).unwrap(),
            "private message body"
        );

        let debug = format!("{message:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("private message body"));

        let mut trailing = encoded.clone();
        trailing.push(0);
        assert_eq!(
            SealedLocalMessage::decode(&trailing).unwrap_err(),
            LocalMessageError::InvalidEncoding
        );
        assert_eq!(
            SealedLocalMessage::decode(&vec![0; MAX_SEALED_LOCAL_MESSAGE_BYTES + 1]).unwrap_err(),
            LocalMessageError::InvalidEncoding
        );
    }

    #[test]
    fn local_message_tamper_is_rejected() {
        let (device, binding) = fixture(2);
        let mut message =
            seal_local_message(&device, &binding, b"authenticated", &mut FillEntropy(20)).unwrap();
        let mut ciphertext = message.ciphertext.clone().into_inner();
        ciphertext[0] ^= 1;
        message.ciphertext = BoundedBytes::new(ciphertext).unwrap();
        assert_eq!(
            open_local_message(&device, &binding, &message).unwrap_err(),
            LocalMessageError::OpenFailed
        );
    }

    #[test]
    fn local_message_every_metadata_binding_is_authenticated() {
        let (device, binding) = fixture(3);
        let message =
            seal_local_message(&device, &binding, b"bound", &mut FillEntropy(30)).unwrap();

        let mut wrong_bindings = Vec::new();
        let mut wrong = binding;
        wrong.account_id = AccountId::from_bytes([9; 32]);
        wrong_bindings.push(wrong);
        wrong = binding;
        wrong.device_id = DeviceId::from_bytes([9; 32]);
        wrong_bindings.push(wrong);
        wrong = binding;
        wrong.device_generation += 1;
        wrong_bindings.push(wrong);
        wrong = binding;
        wrong.peer_account_id = AccountId::from_bytes([9; 32]);
        wrong_bindings.push(wrong);
        wrong = binding;
        wrong.direction = LocalMessageDirection::Outgoing;
        wrong_bindings.push(wrong);
        wrong = binding;
        wrong.delivery_id = DeliveryId::from_bytes([9; 16]);
        wrong_bindings.push(wrong);
        wrong = binding;
        wrong.packet_id = PacketId::from_bytes([9; 32]);
        wrong_bindings.push(wrong);
        wrong = binding;
        wrong.created_at_ms += 1;
        wrong_bindings.push(wrong);
        wrong = binding;
        wrong.admitted_at_ms += 1;
        wrong_bindings.push(wrong);
        wrong = binding;
        wrong.archive_seq += 1;
        wrong_bindings.push(wrong);

        for wrong in wrong_bindings {
            assert!(open_local_message(&device, &wrong, &message).is_err());
        }
    }

    #[test]
    fn local_message_invalid_bindings_are_rejected_before_seal_and_open() {
        let (device, binding) = fixture(8);
        let message =
            seal_local_message(&device, &binding, b"valid", &mut FillEntropy(110)).unwrap();

        let mut invalid_bindings = Vec::new();
        let mut invalid = binding;
        invalid.device_generation = 0;
        invalid_bindings.push(invalid);
        invalid = binding;
        invalid.archive_seq = 0;
        invalid_bindings.push(invalid);
        invalid = binding;
        invalid.created_at_ms = 0;
        invalid_bindings.push(invalid);
        invalid = binding;
        invalid.admitted_at_ms = 0;
        invalid_bindings.push(invalid);
        invalid = binding;
        invalid.peer_account_id = invalid.account_id;
        invalid_bindings.push(invalid);

        for invalid in invalid_bindings {
            assert_eq!(
                seal_local_message(&device, &invalid, b"valid", &mut FillEntropy(120)).unwrap_err(),
                LocalMessageError::InvalidBinding
            );
            assert_eq!(
                open_local_message(&device, &invalid, &message).unwrap_err(),
                LocalMessageError::InvalidBinding
            );
        }
    }

    #[test]
    fn local_message_wrong_device_and_generation_are_rejected() {
        let (device, binding) = fixture(4);
        let message =
            seal_local_message(&device, &binding, b"local", &mut FillEntropy(40)).unwrap();

        let other = DeviceKeyBundle::generate(1, &mut FillEntropy(70)).unwrap();
        assert_eq!(
            open_local_message(&other, &binding, &message).unwrap_err(),
            LocalMessageError::SelectorMismatch
        );

        let (signing_seed, encryption_secret) = device.secret_parts();
        let next_generation = DeviceKeyBundle::from_secret_parts(
            device.device_id(),
            device.generation() + 1,
            signing_seed,
            encryption_secret,
        )
        .unwrap();
        assert_eq!(
            open_local_message(&next_generation, &binding, &message).unwrap_err(),
            LocalMessageError::SelectorMismatch
        );
    }

    #[test]
    fn local_message_accepts_exactly_sixteen_kibibytes() {
        let (device, binding) = fixture(5);
        let maximum = vec![b'x'; MAX_LOCAL_MESSAGE_BYTES];
        let message =
            seal_local_message(&device, &binding, &maximum, &mut FillEntropy(50)).unwrap();
        assert_eq!(
            open_local_message(&device, &binding, &message)
                .unwrap()
                .len(),
            MAX_LOCAL_MESSAGE_BYTES
        );
        assert_eq!(
            seal_local_message(
                &device,
                &binding,
                &vec![b'x'; MAX_LOCAL_MESSAGE_BYTES + 1],
                &mut FillEntropy(60),
            )
            .unwrap_err(),
            LocalMessageError::MessageTooLarge
        );
    }

    #[test]
    fn local_message_invalid_utf8_is_rejected_before_and_after_sealing() {
        let (device, binding) = fixture(6);
        let invalid = [0xff];
        assert_eq!(
            seal_local_message(&device, &binding, &invalid, &mut FillEntropy(80)).unwrap_err(),
            LocalMessageError::InvalidUtf8
        );

        let message =
            seal_validated_bytes(&device, &binding, &invalid, &mut FillEntropy(90)).unwrap();
        assert_eq!(
            open_local_message(&device, &binding, &message).unwrap_err(),
            LocalMessageError::InvalidUtf8
        );
    }

    #[test]
    fn local_message_domains_are_not_interchangeable() {
        let (device, binding) = fixture(7);
        let message =
            seal_local_message(&device, &binding, b"domains", &mut FillEntropy(100)).unwrap();
        let key_aad = binding_aad(KEY_AAD_DOMAIN, &binding);
        let payload_aad = binding_aad(PAYLOAD_AAD_DOMAIN, &binding);

        assert_ne!(KEY_WRAP_INFO_DOMAIN, KEY_AAD_DOMAIN);
        assert_ne!(KEY_WRAP_INFO_DOMAIN, PAYLOAD_AAD_DOMAIN);
        assert_ne!(KEY_AAD_DOMAIN, PAYLOAD_AAD_DOMAIN);
        assert!(
            unwrap_key_with_info(
                device.encryption_key().recipient_secret(),
                message.encapsulated_key.as_bytes(),
                message.wrapped_key.as_bytes(),
                PAYLOAD_AAD_DOMAIN,
                &key_aad,
            )
            .is_err()
        );
        assert!(
            unwrap_key_with_info(
                device.encryption_key().recipient_secret(),
                message.encapsulated_key.as_bytes(),
                message.wrapped_key.as_bytes(),
                KEY_WRAP_INFO_DOMAIN,
                &payload_aad,
            )
            .is_err()
        );
        assert!(
            unwrap_content_key(
                device.encryption_key().recipient_secret(),
                message.encapsulated_key.as_bytes(),
                message.wrapped_key.as_bytes(),
                &key_aad,
            )
            .is_err()
        );

        let content_key = unwrap_key_with_info(
            device.encryption_key().recipient_secret(),
            message.encapsulated_key.as_bytes(),
            message.wrapped_key.as_bytes(),
            KEY_WRAP_INFO_DOMAIN,
            &key_aad,
        )
        .unwrap();
        assert!(
            open_payload(
                &content_key,
                message.nonce.as_bytes(),
                message.ciphertext.as_slice(),
                &key_aad,
            )
            .is_err()
        );
    }

    fn fixture(marker: u8) -> (DeviceKeyBundle, LocalMessageBinding) {
        let device = DeviceKeyBundle::generate(1, &mut FillEntropy(marker)).unwrap();
        let binding = LocalMessageBinding::new(
            &device,
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            LocalMessageDirection::Incoming,
            DeliveryId::from_bytes([3; 16]),
            PacketId::from_bytes([4; 32]),
            1_784_153_600_000,
            1_784_153_600_100,
            5,
        );
        (device, binding)
    }

    struct FillEntropy(u8);

    impl EntropySource for FillEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }
}
