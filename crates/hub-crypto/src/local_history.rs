//! LOCAL-only parking of exact sibling history entries. No packet or delivery ids
//! are manufactured; this purpose never supplies network identity or authority.
use crate::{
    DeviceKeyBundle, EntropySource,
    local_message::LocalMessageError,
    provider::{open_payload, seal_payload},
};
use hub_core::{
    dm_history::{DM_HISTORY_ENTRY_PAYLOAD_BYTES, DmHistoryEntry, DmHistoryLogId},
    ids::{AccountId, DeviceId, IrohEndpointId},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub const MAX_SEALED_HISTORY_BYTES: usize = DM_HISTORY_ENTRY_PAYLOAD_BYTES + 512;
const MAX_ENTRY_BYTES: usize = DM_HISTORY_ENTRY_PAYLOAD_BYTES + 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalHistoryScope {
    pub account: AccountId,
    pub local_device: DeviceId,
    pub local_generation: u32,
    pub sibling_device: DeviceId,
    pub sibling_generation: u32,
    pub sibling_endpoint: IrohEndpointId,
    pub log_id: DmHistoryLogId,
    pub seq: u64,
    pub peer: AccountId,
}

impl LocalHistoryScope {
    fn aad(&self, device: &DeviceKeyBundle) -> Result<Vec<u8>, LocalMessageError> {
        if self.local_device != device.device_id() || self.local_generation != device.generation() {
            return Err(LocalMessageError::SelectorMismatch);
        }
        if self.account == self.peer
            || self.account.as_bytes() == &[0; 32]
            || self.peer.as_bytes() == &[0; 32]
            || self.sibling_generation == 0
            || self.sibling_device == self.local_device
            || self.sibling_device.as_bytes() == &[0; 32]
            || self.sibling_endpoint.as_bytes() == &[0; 32]
            || self.log_id == [0; 16]
            || self.seq == 0
        {
            return Err(LocalMessageError::InvalidBinding);
        }
        let mut aad = b"hub.local-history-entry-aad.v1".to_vec();
        aad.extend(postcard::to_allocvec(self).map_err(|_| LocalMessageError::InvalidEncoding)?);
        Ok(aad)
    }
}

/// Opaque ciphertext with an authenticated local/source scope. Metadata does not
/// authorize replay; the App must revalidate current local and sibling authority.
#[derive(Clone, Serialize, Deserialize)]
pub struct SealedLocalHistory {
    scope: LocalHistoryScope,
    nonce: [u8; 24],
    item: [u8; 32],
    ciphertext: hub_core::bounded::BoundedBytes<MAX_SEALED_HISTORY_BYTES>,
}

fn key(device: &DeviceKeyBundle) -> Zeroizing<[u8; 32]> {
    let secret = device.encryption_key().recipient_secret().secret_bytes();
    Zeroizing::new(blake3::derive_key(
        "hub.local-history-entry-key.v1",
        &secret[..],
    ))
}

impl SealedLocalHistory {
    pub const fn scope(&self) -> LocalHistoryScope {
        self.scope
    }
    /// Opaque LOCAL parking key, never a packet/delivery id.
    pub const fn item(&self) -> &[u8; 32] {
        &self.item
    }
    pub fn seal(
        device: &DeviceKeyBundle,
        scope: LocalHistoryScope,
        entry: &DmHistoryEntry,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, LocalMessageError> {
        entry
            .validate_shape()
            .map_err(|_| LocalMessageError::InvalidEncoding)?;
        if entry.seq != scope.seq || entry.peer != scope.peer {
            return Err(LocalMessageError::InvalidBinding);
        }
        let aad = scope.aad(device)?;
        let bytes = Zeroizing::new(
            postcard::to_allocvec(entry).map_err(|_| LocalMessageError::InvalidEncoding)?,
        );
        if bytes.len() > MAX_ENTRY_BYTES {
            return Err(LocalMessageError::MessageTooLarge);
        }
        let item = local_item(device, &aad, &bytes);
        let mut nonce = [0; 24];
        entropy
            .fill(&mut nonce)
            .map_err(|_| LocalMessageError::EntropyUnavailable)?;
        let ciphertext = seal_payload(&key(device), &nonce, &bytes, &aad)
            .map_err(|_| LocalMessageError::SealFailed)?;
        Ok(Self {
            scope,
            nonce,
            item,
            ciphertext: hub_core::bounded::BoundedBytes::new(ciphertext)
                .map_err(|_| LocalMessageError::MessageTooLarge)?,
        })
    }
    pub fn open(&self, device: &DeviceKeyBundle) -> Result<DmHistoryEntry, LocalMessageError> {
        let aad = self.scope.aad(device)?;
        let bytes = Zeroizing::new(
            open_payload(&key(device), &self.nonce, self.ciphertext.as_slice(), &aad)
                .map_err(|_| LocalMessageError::OpenFailed)?,
        );
        if bytes.len() > MAX_ENTRY_BYTES {
            return Err(LocalMessageError::MessageTooLarge);
        }
        if local_item(device, &aad, &bytes) != self.item {
            return Err(LocalMessageError::InvalidBinding);
        }
        let (entry, trailing): (DmHistoryEntry, &[u8]) =
            postcard::take_from_bytes(&bytes).map_err(|_| LocalMessageError::InvalidEncoding)?;
        if !trailing.is_empty()
            || postcard::to_allocvec(&entry)
                .map_err(|_| LocalMessageError::InvalidEncoding)?
                .as_slice()
                != bytes.as_slice()
            || entry.seq != self.scope.seq
            || entry.peer != self.scope.peer
        {
            return Err(LocalMessageError::InvalidEncoding);
        }
        entry
            .validate_shape()
            .map_err(|_| LocalMessageError::InvalidEncoding)?;
        Ok(entry)
    }
    pub fn encode(&self) -> Result<Vec<u8>, LocalMessageError> {
        let bytes = postcard::to_allocvec(self).map_err(|_| LocalMessageError::InvalidEncoding)?;
        if bytes.len() > MAX_SEALED_HISTORY_BYTES {
            return Err(LocalMessageError::MessageTooLarge);
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, LocalMessageError> {
        if bytes.len() > MAX_SEALED_HISTORY_BYTES {
            return Err(LocalMessageError::MessageTooLarge);
        }
        let (sealed, trailing): (Self, &[u8]) =
            postcard::take_from_bytes(bytes).map_err(|_| LocalMessageError::InvalidEncoding)?;
        if !trailing.is_empty() || sealed.encode()?.as_slice() != bytes {
            return Err(LocalMessageError::InvalidEncoding);
        }
        Ok(sealed)
    }
}

fn local_item(device: &DeviceKeyBundle, aad: &[u8], bytes: &[u8]) -> [u8; 32] {
    let secret = device.encryption_key().recipient_secret().secret_bytes();
    let key = Zeroizing::new(blake3::derive_key(
        "hub.local-history-parking-key.v1",
        &secret[..],
    ));
    let mut hash = Zeroizing::new(blake3::Hasher::new_keyed(&key));
    hash.update(aad);
    hash.update(bytes);
    *hash.finalize().as_bytes()
}
