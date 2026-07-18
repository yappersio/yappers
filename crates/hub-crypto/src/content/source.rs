use std::fmt;

use hub_core::{
    ids::{AccountId, ContentId, DeviceId},
    wire::{ContentKeyCiphertext, HpkeEncapsulation, WireVersion},
};
use serde::{Deserialize, Serialize};

use crate::{
    DeviceKeyBundle, EntropySource,
    provider::{unwrap_key_with_info, wrap_key_with_info},
};

use super::ContentKey;

const RECORD_MAGIC: &[u8; 8] = b"HUBCSRC\0";
const CONTENT_SOURCE_INFO: &[u8] = b"hub.local-content-source.v1";
const AAD_BYTES: usize = AccountId::BYTE_LEN + ContentId::BYTE_LEN + DeviceId::BYTE_LEN + 4;
pub const MAX_SEALED_CONTENT_SOURCE_BYTES: usize = 256;

#[derive(Clone, PartialEq, Eq)]
pub struct SealedContentSource {
    version: WireVersion,
    account_id: AccountId,
    content_id: ContentId,
    device_id: DeviceId,
    device_generation: u32,
    encapsulated_key: HpkeEncapsulation,
    wrapped_content_key: ContentKeyCiphertext,
}

#[derive(Serialize, Deserialize)]
struct SealedContentSourceWire {
    version: WireVersion,
    account_id: AccountId,
    content_id: ContentId,
    device_id: DeviceId,
    device_generation: u32,
    encapsulated_key: HpkeEncapsulation,
    wrapped_content_key: ContentKeyCiphertext,
}

impl SealedContentSource {
    pub fn encode(&self) -> Result<Vec<u8>, SealedContentSourceError> {
        self.validate()?;
        let body = postcard::to_allocvec(&SealedContentSourceWire::from(self))
            .map_err(|_| SealedContentSourceError::InvalidEncoding)?;
        let total = RECORD_MAGIC
            .len()
            .checked_add(body.len())
            .ok_or(SealedContentSourceError::InvalidEncoding)?;
        if total > MAX_SEALED_CONTENT_SOURCE_BYTES {
            return Err(SealedContentSourceError::InvalidEncoding);
        }
        let mut encoded = Vec::with_capacity(total);
        encoded.extend_from_slice(RECORD_MAGIC);
        encoded.extend_from_slice(&body);
        Ok(encoded)
    }

    pub fn decode(encoded: &[u8]) -> Result<Self, SealedContentSourceError> {
        if encoded.len() > MAX_SEALED_CONTENT_SOURCE_BYTES || !encoded.starts_with(RECORD_MAGIC) {
            return Err(SealedContentSourceError::InvalidEncoding);
        }
        let body = &encoded[RECORD_MAGIC.len()..];
        let (wire, trailing) = postcard::take_from_bytes::<SealedContentSourceWire>(body)
            .map_err(|_| SealedContentSourceError::InvalidEncoding)?;
        if !trailing.is_empty()
            || postcard::to_allocvec(&wire)
                .map_err(|_| SealedContentSourceError::InvalidEncoding)?
                != body
        {
            return Err(SealedContentSourceError::InvalidEncoding);
        }
        let source = Self::from(wire);
        source.validate()?;
        Ok(source)
    }

    #[must_use]
    pub const fn content_id(&self) -> ContentId {
        self.content_id
    }

    fn validate(&self) -> Result<(), SealedContentSourceError> {
        if self.version != WireVersion::new() || self.device_generation == 0 {
            return Err(SealedContentSourceError::InvalidEncoding);
        }
        Ok(())
    }
}

impl fmt::Debug for SealedContentSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SealedContentSource")
            .field("version", &self.version)
            .field("account_id", &self.account_id)
            .field("content_id", &self.content_id)
            .field("device_id", &self.device_id)
            .field("device_generation", &self.device_generation)
            .field("protected_material", &"[REDACTED]")
            .finish()
    }
}

impl From<&SealedContentSource> for SealedContentSourceWire {
    fn from(source: &SealedContentSource) -> Self {
        Self {
            version: source.version,
            account_id: source.account_id,
            content_id: source.content_id,
            device_id: source.device_id,
            device_generation: source.device_generation,
            encapsulated_key: source.encapsulated_key,
            wrapped_content_key: source.wrapped_content_key,
        }
    }
}

impl From<SealedContentSourceWire> for SealedContentSource {
    fn from(source: SealedContentSourceWire) -> Self {
        Self {
            version: source.version,
            account_id: source.account_id,
            content_id: source.content_id,
            device_id: source.device_id,
            device_generation: source.device_generation,
            encapsulated_key: source.encapsulated_key,
            wrapped_content_key: source.wrapped_content_key,
        }
    }
}

pub fn seal_content_source(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    content_id: ContentId,
    content_key: &ContentKey,
    entropy: &mut impl EntropySource,
) -> Result<SealedContentSource, SealedContentSourceError> {
    let aad = binding_aad(device, account_id, content_id);
    let (encapsulated_key, wrapped_content_key) = wrap_key_with_info(
        device.encryption_key().public_key(),
        content_key.as_bytes(),
        CONTENT_SOURCE_INFO,
        &aad,
        entropy,
    )
    .map_err(|_| SealedContentSourceError::SealFailed)?;
    Ok(SealedContentSource {
        version: WireVersion::new(),
        account_id,
        content_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
        encapsulated_key: HpkeEncapsulation::from_bytes(encapsulated_key),
        wrapped_content_key: ContentKeyCiphertext::from_bytes(wrapped_content_key),
    })
}

pub fn open_content_source(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    content_id: ContentId,
    source: &SealedContentSource,
) -> Result<ContentKey, SealedContentSourceError> {
    source.validate()?;
    if source.account_id != account_id
        || source.content_id != content_id
        || source.device_id != device.device_id()
        || source.device_generation != device.generation()
    {
        return Err(SealedContentSourceError::SelectorMismatch);
    }
    let aad = binding_aad(device, account_id, content_id);
    let key = unwrap_key_with_info(
        device.encryption_key().recipient_secret(),
        source.encapsulated_key.as_bytes(),
        source.wrapped_content_key.as_bytes(),
        CONTENT_SOURCE_INFO,
        &aad,
    )
    .map_err(|_| SealedContentSourceError::OpenFailed)?;
    Ok(ContentKey::from_secret_bytes(key))
}

fn binding_aad(device: &DeviceKeyBundle, account_id: AccountId, content_id: ContentId) -> Vec<u8> {
    let mut aad = Vec::with_capacity(CONTENT_SOURCE_INFO.len() + AAD_BYTES);
    aad.extend_from_slice(CONTENT_SOURCE_INFO);
    aad.extend_from_slice(account_id.as_bytes());
    aad.extend_from_slice(content_id.as_bytes());
    aad.extend_from_slice(device.device_id().as_bytes());
    aad.extend_from_slice(&device.generation().to_be_bytes());
    aad
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SealedContentSourceError {
    #[error("sealed content source encoding is invalid")]
    InvalidEncoding,
    #[error("sealed content source selector does not match local device")]
    SelectorMismatch,
    #[error("content source sealing failed")]
    SealFailed,
    #[error("content source opening failed")]
    OpenFailed,
}
