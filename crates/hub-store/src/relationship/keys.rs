use hub_core::ids::{AccountId, DeviceId, DocumentId, PacketId, RelationshipEventId};
use hub_viewbase::RelationshipLaneSelector;

use super::RelationshipStoreError;

pub(super) const EVENT_KEY_BYTES: usize = 64;
/// local, event account, peer, device, generation, then the L11 incarnation: the incarnations
/// of one device's lanes toward one peer sit side by side, after the document prefix.
pub(super) const LANE_SELECTOR_KEY_BYTES: usize = 164;
/// ADR 0065: one lane epoch, the unit every stored lane bound and reduction cache covers.
pub(super) const EPOCH_LANE_KEY_BYTES: usize = LANE_SELECTOR_KEY_BYTES + 4;
pub(super) const LANE_INDEX_KEY_BYTES: usize = EPOCH_LANE_KEY_BYTES + 4 + 32;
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

pub(crate) fn decode_event_key(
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
    key[128..132].copy_from_slice(&selector.device_generation.to_be_bytes());
    key[132..].copy_from_slice(selector.incarnation.as_bytes());
    key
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
        device_generation: u32::from_be_bytes(key[128..132].try_into().expect("generation")),
        incarnation: RelationshipEventId::from_bytes(key[132..].try_into().expect("incarnation")),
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

/// The key of one lane epoch: the lane selector, then the epoch (ADR 0065).
pub(super) fn epoch_lane_key(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
    epoch: u32,
) -> [u8; EPOCH_LANE_KEY_BYTES] {
    let mut key = [0_u8; EPOCH_LANE_KEY_BYTES];
    key[..LANE_SELECTOR_KEY_BYTES].copy_from_slice(&lane_selector_key(local_account, selector));
    key[LANE_SELECTOR_KEY_BYTES..].copy_from_slice(&epoch.to_be_bytes());
    key
}

pub(super) fn decode_epoch_lane_key(
    key: &[u8],
) -> Result<(AccountId, RelationshipLaneSelector, u32), RelationshipStoreError> {
    if key.len() != EPOCH_LANE_KEY_BYTES {
        return Err(RelationshipStoreError::Corrupt(
            "relationship lane epoch key length is invalid",
        ));
    }
    let (local_account, selector) = decode_lane_selector_key(&key[..LANE_SELECTOR_KEY_BYTES])?;
    let epoch = u32::from_be_bytes(
        key[LANE_SELECTOR_KEY_BYTES..]
            .try_into()
            .expect("lane epoch"),
    );
    Ok((local_account, selector, epoch))
}

/// The lane epoch keys of one lane selector from epoch `from_epoch` on.
pub(super) fn epoch_lane_range(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
    from_epoch: u32,
) -> ([u8; EPOCH_LANE_KEY_BYTES], [u8; EPOCH_LANE_KEY_BYTES]) {
    (
        epoch_lane_key(local_account, selector, from_epoch),
        epoch_lane_key(local_account, selector, u32::MAX),
    )
}

pub(super) fn lane_index_key(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
    lane_epoch: u32,
    lane_seq: u32,
    event_id: RelationshipEventId,
) -> [u8; LANE_INDEX_KEY_BYTES] {
    let mut key = [0_u8; LANE_INDEX_KEY_BYTES];
    key[..EPOCH_LANE_KEY_BYTES].copy_from_slice(&epoch_lane_key(
        local_account,
        selector,
        lane_epoch,
    ));
    key[EPOCH_LANE_KEY_BYTES..EPOCH_LANE_KEY_BYTES + 4].copy_from_slice(&lane_seq.to_be_bytes());
    key[EPOCH_LANE_KEY_BYTES + 4..].copy_from_slice(event_id.as_bytes());
    key
}

/// A decoded lane index key: local account, lane selector, epoch, sequence and event id.
pub(super) type LaneIndexKey = (
    AccountId,
    RelationshipLaneSelector,
    u32,
    u32,
    RelationshipEventId,
);

pub(super) fn decode_lane_index_key(key: &[u8]) -> Result<LaneIndexKey, RelationshipStoreError> {
    if key.len() != LANE_INDEX_KEY_BYTES {
        return Err(RelationshipStoreError::Corrupt(
            "relationship lane index key length is invalid",
        ));
    }
    let (local_account, selector, lane_epoch) =
        decode_epoch_lane_key(&key[..EPOCH_LANE_KEY_BYTES])?;
    let lane_seq = u32::from_be_bytes(
        key[EPOCH_LANE_KEY_BYTES..EPOCH_LANE_KEY_BYTES + 4]
            .try_into()
            .expect("lane sequence"),
    );
    if lane_seq == 0 {
        return Err(RelationshipStoreError::Corrupt(
            "relationship lane index sequence is zero",
        ));
    }
    Ok((
        local_account,
        selector,
        lane_epoch,
        lane_seq,
        RelationshipEventId::from_bytes(
            key[EPOCH_LANE_KEY_BYTES + 4..]
                .try_into()
                .expect("event id"),
        ),
    ))
}

/// The lane index rows of one lane selector from epoch `from_epoch` on.
pub(super) fn lane_range(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
    from_epoch: u32,
) -> ([u8; LANE_INDEX_KEY_BYTES], [u8; LANE_INDEX_KEY_BYTES]) {
    let prefix = lane_selector_key(local_account, selector);
    let mut start = [0_u8; LANE_INDEX_KEY_BYTES];
    let mut end = [0xff_u8; LANE_INDEX_KEY_BYTES];
    start[..LANE_SELECTOR_KEY_BYTES].copy_from_slice(&prefix);
    start[LANE_SELECTOR_KEY_BYTES..EPOCH_LANE_KEY_BYTES].copy_from_slice(&from_epoch.to_be_bytes());
    end[..LANE_SELECTOR_KEY_BYTES].copy_from_slice(&prefix);
    (start, end)
}

/// The lane reduction keys (one per lane epoch) of `event_account`'s lanes in the document of
/// `local_account` and `peer_account`: [`epoch_lane_key`]s share [`document_range`]'s prefix.
pub(super) fn document_epoch_range(
    local_account: AccountId,
    event_account: AccountId,
    peer_account: AccountId,
) -> ([u8; EPOCH_LANE_KEY_BYTES], [u8; EPOCH_LANE_KEY_BYTES]) {
    let (start, end) = document_range(local_account, event_account, peer_account);
    let mut epoch_start = [0_u8; EPOCH_LANE_KEY_BYTES];
    let mut epoch_end = [0xff_u8; EPOCH_LANE_KEY_BYTES];
    epoch_start[..DOCUMENT_PREFIX_BYTES].copy_from_slice(&start[..DOCUMENT_PREFIX_BYTES]);
    epoch_end[..DOCUMENT_PREFIX_BYTES].copy_from_slice(&end[..DOCUMENT_PREFIX_BYTES]);
    (epoch_start, epoch_end)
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
