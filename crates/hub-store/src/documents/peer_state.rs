use hub_core::ids::{AccountId, DeviceId, DocumentId};

use super::DocumentStoreError;

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 2 + 8 + 4;
pub(super) const KEY_BYTES: usize = 32 + 32 + 32 + 4;
/// bound: live -- bounded by live state; rows of finished or removed items are deleted.
pub const MAX_PEER_SYNC_STATES_PER_DOCUMENT: usize = 32;
// A merge retires the states of devices outside the account's active set, so the states held
// are at most the active siblings: lifetime device churn never fills the bound.
const _: () = assert!(hub_core::limits::ACTIVE_DEVICES <= MAX_PEER_SYNC_STATES_PER_DOCUMENT);
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_PEER_SYNC_STATE_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PeerSyncKey {
    pub account_id: AccountId,
    pub document_id: DocumentId,
    pub peer_device_id: DeviceId,
    pub peer_generation: u32,
}

impl PeerSyncKey {
    pub fn new(
        account_id: AccountId,
        document_id: DocumentId,
        peer_device_id: DeviceId,
        peer_generation: u32,
    ) -> Result<Self, DocumentStoreError> {
        if peer_generation == 0 {
            return Err(DocumentStoreError::InvalidPeerSyncKey);
        }
        Ok(Self {
            account_id,
            document_id,
            peer_device_id,
            peer_generation,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerSyncStateSnapshot {
    pub key: PeerSyncKey,
    pub revision: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerSyncStateUpdate {
    pub key: PeerSyncKey,
    pub expected_revision: Option<u64>,
    pub bytes: Vec<u8>,
}

pub(super) fn encode_key(key: PeerSyncKey) -> [u8; KEY_BYTES] {
    let mut encoded = [0_u8; KEY_BYTES];
    encoded[..32].copy_from_slice(key.account_id.as_bytes());
    encoded[32..64].copy_from_slice(key.document_id.as_bytes());
    encoded[64..96].copy_from_slice(key.peer_device_id.as_bytes());
    encoded[96..].copy_from_slice(&key.peer_generation.to_be_bytes());
    encoded
}

pub(super) fn decode_key(encoded: &[u8]) -> Result<PeerSyncKey, DocumentStoreError> {
    if encoded.len() != KEY_BYTES {
        return Err(DocumentStoreError::Corrupt(
            "peer sync key length is invalid",
        ));
    }
    PeerSyncKey::new(
        AccountId::from_bytes(encoded[..32].try_into().expect("account id")),
        DocumentId::from_bytes(encoded[32..64].try_into().expect("document id")),
        DeviceId::from_bytes(encoded[64..96].try_into().expect("device id")),
        u32::from_be_bytes(encoded[96..].try_into().expect("peer generation")),
    )
    .map_err(|_| DocumentStoreError::Corrupt("peer sync generation is zero"))
}

pub(super) fn encode_value(revision: u64, bytes: &[u8]) -> Result<Vec<u8>, DocumentStoreError> {
    if revision == 0 {
        return Err(DocumentStoreError::RevisionExhausted);
    }
    if bytes.len() > MAX_PEER_SYNC_STATE_BYTES {
        return Err(DocumentStoreError::PeerSyncStateTooLarge);
    }
    let length =
        u32::try_from(bytes.len()).map_err(|_| DocumentStoreError::PeerSyncStateTooLarge)?;
    let mut encoded = Vec::with_capacity(VALUE_HEADER_BYTES + bytes.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&revision.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(bytes);
    Ok(encoded)
}

pub(super) fn decode_value(
    key: PeerSyncKey,
    encoded: &[u8],
) -> Result<PeerSyncStateSnapshot, DocumentStoreError> {
    if encoded.len() < VALUE_HEADER_BYTES {
        return Err(DocumentStoreError::Corrupt("peer sync value is truncated"));
    }
    let version = u16::from_be_bytes(encoded[..2].try_into().expect("version"));
    let revision = u64::from_be_bytes(encoded[2..10].try_into().expect("revision"));
    let length = u32::from_be_bytes(encoded[10..14].try_into().expect("length")) as usize;
    if version != VALUE_VERSION || revision == 0 {
        return Err(DocumentStoreError::Corrupt(
            "peer sync value header is invalid",
        ));
    }
    if length > MAX_PEER_SYNC_STATE_BYTES || encoded.len() != VALUE_HEADER_BYTES + length {
        return Err(DocumentStoreError::Corrupt(
            "peer sync value length is invalid",
        ));
    }
    Ok(PeerSyncStateSnapshot {
        key,
        revision,
        bytes: encoded[VALUE_HEADER_BYTES..].to_vec(),
    })
}

pub(super) fn document_range(
    account_id: AccountId,
    document_id: DocumentId,
) -> ([u8; KEY_BYTES], [u8; KEY_BYTES]) {
    let mut start = [0_u8; KEY_BYTES];
    start[..32].copy_from_slice(account_id.as_bytes());
    start[32..64].copy_from_slice(document_id.as_bytes());
    let mut end = start;
    end[64..].fill(0xff);
    (start, end)
}
