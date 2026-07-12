use hub_core::ids::{AccountId, DeviceId, DocumentId, PacketId, RelationshipEventId};
use hub_viewbase::RelationshipLaneSelector;

use super::RelationshipStoreError;

pub(super) const EVENT_KEY_BYTES: usize = 64;
pub(super) const SELECTOR_QUARANTINE_KEY_BYTES: usize = 96;
pub(super) const LANE_SELECTOR_KEY_BYTES: usize = 132;
pub(super) const LANE_INDEX_KEY_BYTES: usize = 166;
const DOCUMENT_PREFIX_BYTES: usize = 96;

pub(super) fn event_key(
    local_account: AccountId,
    event_id: RelationshipEventId,
) -> [u8; EVENT_KEY_BYTES] {
    let mut key = [0_u8; EVENT_KEY_BYTES];
    key[..32].copy_from_slice(local_account.as_bytes());
    key[32..].copy_from_slice(event_id.as_bytes());
    key
}

pub(crate) fn publication_key(
    local_account: AccountId,
    packet_id: PacketId,
) -> [u8; EVENT_KEY_BYTES] {
    let mut key = [0_u8; EVENT_KEY_BYTES];
    key[..32].copy_from_slice(local_account.as_bytes());
    key[32..].copy_from_slice(packet_id.as_bytes());
    key
}

pub(super) fn decode_publication_key(
    key: &[u8],
) -> Result<(AccountId, PacketId), RelationshipStoreError> {
    if key.len() != EVENT_KEY_BYTES {
        return Err(RelationshipStoreError::Corrupt(
            "relationship publication key length is invalid",
        ));
    }
    Ok((
        AccountId::from_bytes(key[..32].try_into().expect("publication account")),
        PacketId::from_bytes(key[32..].try_into().expect("publication packet")),
    ))
}

pub(crate) fn reservation_key(
    local_account: AccountId,
    document_id: DocumentId,
) -> [u8; EVENT_KEY_BYTES] {
    let mut key = [0_u8; EVENT_KEY_BYTES];
    key[..32].copy_from_slice(local_account.as_bytes());
    key[32..].copy_from_slice(document_id.as_bytes());
    key
}

pub(super) fn reservation_account_range(
    local_account: AccountId,
) -> ([u8; EVENT_KEY_BYTES], [u8; EVENT_KEY_BYTES]) {
    let mut start = [0_u8; EVENT_KEY_BYTES];
    let mut end = [0xff_u8; EVENT_KEY_BYTES];
    start[..32].copy_from_slice(local_account.as_bytes());
    end[..32].copy_from_slice(local_account.as_bytes());
    (start, end)
}

pub(super) fn decode_reservation_key(
    key: &[u8],
) -> Result<(AccountId, DocumentId), RelationshipStoreError> {
    if key.len() != EVENT_KEY_BYTES {
        return Err(RelationshipStoreError::Corrupt(
            "relationship peer reservation key length is invalid",
        ));
    }
    Ok((
        AccountId::from_bytes(key[..32].try_into().expect("reservation account")),
        DocumentId::from_bytes(key[32..].try_into().expect("reservation document")),
    ))
}

pub(super) fn decode_event_key(
    key: &[u8],
) -> Result<(AccountId, RelationshipEventId), RelationshipStoreError> {
    if key.len() != EVENT_KEY_BYTES {
        return Err(RelationshipStoreError::Corrupt(
            "relationship event key length is invalid",
        ));
    }
    Ok((
        AccountId::from_bytes(key[..32].try_into().expect("event local account")),
        RelationshipEventId::from_bytes(key[32..].try_into().expect("event id")),
    ))
}

pub(super) fn lane_selector_key(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
) -> [u8; LANE_SELECTOR_KEY_BYTES] {
    let mut key = [0_u8; LANE_SELECTOR_KEY_BYTES];
    key[..32].copy_from_slice(local_account.as_bytes());
    key[32..64].copy_from_slice(selector.event_account.as_bytes());
    key[64..96].copy_from_slice(selector.peer_account.as_bytes());
    key[96..128].copy_from_slice(selector.device_id.as_bytes());
    key[128..].copy_from_slice(&selector.device_generation.to_be_bytes());
    key
}

pub(super) fn lane_quarantine_account_range(
    local_account: AccountId,
) -> ([u8; LANE_SELECTOR_KEY_BYTES], [u8; LANE_SELECTOR_KEY_BYTES]) {
    let mut start = [0_u8; LANE_SELECTOR_KEY_BYTES];
    let mut end = [0xff_u8; LANE_SELECTOR_KEY_BYTES];
    start[..32].copy_from_slice(local_account.as_bytes());
    end[..32].copy_from_slice(local_account.as_bytes());
    (start, end)
}

pub(super) fn lane_quarantine_direction_range(
    local_account: AccountId,
    event_account: AccountId,
    peer_account: AccountId,
) -> ([u8; LANE_SELECTOR_KEY_BYTES], [u8; LANE_SELECTOR_KEY_BYTES]) {
    let mut start = [0_u8; LANE_SELECTOR_KEY_BYTES];
    let mut end = [0xff_u8; LANE_SELECTOR_KEY_BYTES];
    start[..32].copy_from_slice(local_account.as_bytes());
    start[32..64].copy_from_slice(event_account.as_bytes());
    start[64..96].copy_from_slice(peer_account.as_bytes());
    end[..96].copy_from_slice(&start[..96]);
    (start, end)
}

pub(super) fn selector_quarantine_key(
    local_account: AccountId,
    event_account: AccountId,
    peer_account: AccountId,
) -> [u8; SELECTOR_QUARANTINE_KEY_BYTES] {
    let mut key = [0_u8; SELECTOR_QUARANTINE_KEY_BYTES];
    key[..32].copy_from_slice(local_account.as_bytes());
    key[32..64].copy_from_slice(event_account.as_bytes());
    key[64..].copy_from_slice(peer_account.as_bytes());
    key
}

pub(super) fn decode_selector_quarantine_key(
    key: &[u8],
) -> Result<(AccountId, AccountId, AccountId), RelationshipStoreError> {
    if key.len() != SELECTOR_QUARANTINE_KEY_BYTES {
        return Err(RelationshipStoreError::Corrupt(
            "relationship selector quarantine key length is invalid",
        ));
    }
    let local_account = AccountId::from_bytes(key[..32].try_into().expect("local account"));
    let event_account = AccountId::from_bytes(key[32..64].try_into().expect("event account"));
    let peer_account = AccountId::from_bytes(key[64..].try_into().expect("peer account"));
    if event_account == peer_account
        || (local_account != event_account && local_account != peer_account)
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship selector quarantine key is invalid",
        ));
    }
    Ok((local_account, event_account, peer_account))
}

pub(super) fn selector_quarantine_account_range(
    local_account: AccountId,
) -> (
    [u8; SELECTOR_QUARANTINE_KEY_BYTES],
    [u8; SELECTOR_QUARANTINE_KEY_BYTES],
) {
    let mut start = [0_u8; SELECTOR_QUARANTINE_KEY_BYTES];
    let mut end = [0xff_u8; SELECTOR_QUARANTINE_KEY_BYTES];
    start[..32].copy_from_slice(local_account.as_bytes());
    end[..32].copy_from_slice(local_account.as_bytes());
    (start, end)
}

pub(super) fn decode_lane_selector_key(
    key: &[u8],
) -> Result<(AccountId, RelationshipLaneSelector), RelationshipStoreError> {
    if key.len() != LANE_SELECTOR_KEY_BYTES {
        return Err(RelationshipStoreError::Corrupt(
            "relationship lane selector key length is invalid",
        ));
    }
    let selector = RelationshipLaneSelector {
        event_account: AccountId::from_bytes(key[32..64].try_into().expect("event account")),
        peer_account: AccountId::from_bytes(key[64..96].try_into().expect("peer account")),
        device_id: DeviceId::from_bytes(key[96..128].try_into().expect("device id")),
        device_generation: u32::from_be_bytes(key[128..].try_into().expect("generation")),
    };
    if !selector.is_valid() {
        return Err(RelationshipStoreError::Corrupt(
            "relationship lane selector key is invalid",
        ));
    }
    Ok((
        AccountId::from_bytes(key[..32].try_into().expect("local account")),
        selector,
    ))
}

pub(super) fn lane_index_key(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
    lane_seq: u16,
    event_id: RelationshipEventId,
) -> [u8; LANE_INDEX_KEY_BYTES] {
    let selector_key = lane_selector_key(local_account, selector);
    let mut key = [0_u8; LANE_INDEX_KEY_BYTES];
    key[..LANE_SELECTOR_KEY_BYTES].copy_from_slice(&selector_key);
    key[132..134].copy_from_slice(&lane_seq.to_be_bytes());
    key[134..].copy_from_slice(event_id.as_bytes());
    key
}

pub(super) fn decode_lane_index_key(
    key: &[u8],
) -> Result<
    (
        AccountId,
        RelationshipLaneSelector,
        u16,
        RelationshipEventId,
    ),
    RelationshipStoreError,
> {
    if key.len() != LANE_INDEX_KEY_BYTES {
        return Err(RelationshipStoreError::Corrupt(
            "relationship lane index key length is invalid",
        ));
    }
    let (local_account, selector) = decode_lane_selector_key(&key[..LANE_SELECTOR_KEY_BYTES])?;
    let lane_seq = u16::from_be_bytes(key[132..134].try_into().expect("lane sequence"));
    if lane_seq == 0 {
        return Err(RelationshipStoreError::Corrupt(
            "relationship lane index sequence is zero",
        ));
    }
    Ok((
        local_account,
        selector,
        lane_seq,
        RelationshipEventId::from_bytes(key[134..].try_into().expect("event id")),
    ))
}

pub(super) fn lane_range(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
) -> ([u8; LANE_INDEX_KEY_BYTES], [u8; LANE_INDEX_KEY_BYTES]) {
    let prefix = lane_selector_key(local_account, selector);
    let mut start = [0_u8; LANE_INDEX_KEY_BYTES];
    let mut end = [0xff_u8; LANE_INDEX_KEY_BYTES];
    start[..LANE_SELECTOR_KEY_BYTES].copy_from_slice(&prefix);
    end[..LANE_SELECTOR_KEY_BYTES].copy_from_slice(&prefix);
    (start, end)
}

pub(super) fn document_range(
    local_account: AccountId,
    event_account: AccountId,
    peer_account: AccountId,
) -> ([u8; LANE_INDEX_KEY_BYTES], [u8; LANE_INDEX_KEY_BYTES]) {
    let mut prefix = [0_u8; DOCUMENT_PREFIX_BYTES];
    prefix[..32].copy_from_slice(local_account.as_bytes());
    prefix[32..64].copy_from_slice(event_account.as_bytes());
    prefix[64..].copy_from_slice(peer_account.as_bytes());
    let mut start = [0_u8; LANE_INDEX_KEY_BYTES];
    let mut end = [0xff_u8; LANE_INDEX_KEY_BYTES];
    start[..DOCUMENT_PREFIX_BYTES].copy_from_slice(&prefix);
    end[..DOCUMENT_PREFIX_BYTES].copy_from_slice(&prefix);
    (start, end)
}
