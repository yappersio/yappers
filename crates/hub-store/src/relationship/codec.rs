//! The relationship store's rows: each canonical body (a signed event, a lane reduction, a
//! publication marker or its staging) under the checked row frame (`crate::canonical_value`,
//! version [`ROW_VERSION`]). Quotas count the canonical bodies, the bytes a relationship
//! document counts, never the frame.
use hub_core::{
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RelationshipEventId},
    relationship::SignedRelationshipEvent,
    relationship_store::StoredRelationshipLaneReduction,
};

use super::RelationshipStoreError;

/// The row frame version of every relationship row.
const ROW_VERSION: u16 = 1;

/// A relationship row that does not frame, or whose frame or canonical body is malformed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowError;

/// Frames `value`'s canonical body.
pub(crate) fn encode_row<T: CanonicalBody>(value: &T) -> Result<Vec<u8>, RowError> {
    let body = encode_canonical_body(value).map_err(|_| RowError)?;
    crate::canonical_value::frame(ROW_VERSION, &body, T::MAX_BODY_BYTES).map_err(|_| RowError)
}

/// The canonical body of one framed `T` row.
fn row_body<T: CanonicalBody>(row: &[u8]) -> Result<&[u8], RowError> {
    crate::canonical_value::body(row, ROW_VERSION, T::MAX_BODY_BYTES).map_err(|_| RowError)
}

/// Decodes one framed `T` row.
pub(crate) fn decode_row<T: CanonicalBody>(row: &[u8]) -> Result<T, RowError> {
    decode_canonical_body(row_body::<T>(row)?).map_err(|_| RowError)
}

/// The quota bytes of one stored event row: its canonical body.
pub(super) fn stored_event_bytes(row: &[u8]) -> Result<u64, RelationshipStoreError> {
    row_body::<SignedRelationshipEvent>(row)
        .ok()
        .and_then(|body| u64::try_from(body.len()).ok())
        .ok_or(RelationshipStoreError::Corrupt(
            "relationship event value is invalid",
        ))
}

pub(super) fn encode_event(
    event: &SignedRelationshipEvent,
) -> Result<Vec<u8>, RelationshipStoreError> {
    event
        .validate_integrity()
        .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)?;
    encode_row(event).map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)
}

pub(super) fn encode_reduction(
    reduction: &StoredRelationshipLaneReduction,
) -> Result<Vec<u8>, RelationshipStoreError> {
    encode_row(reduction)
        .map_err(|_| RelationshipStoreError::Corrupt("relationship reduction is invalid"))
}

pub(super) fn decode_reduction(
    bytes: &[u8],
) -> Result<StoredRelationshipLaneReduction, RelationshipStoreError> {
    decode_row(bytes)
        .map_err(|_| RelationshipStoreError::Corrupt("relationship reduction is invalid"))
}

pub(super) fn decode_event(
    local_account: AccountId,
    event_id: RelationshipEventId,
    bytes: &[u8],
) -> Result<SignedRelationshipEvent, RelationshipStoreError> {
    let event = decode_row::<SignedRelationshipEvent>(bytes)
        .map_err(|_| RelationshipStoreError::Corrupt("relationship event value is invalid"))?;
    let body = &event.unsigned.id_body;
    if event.unsigned.event_id != event_id
        || (body.account_id == local_account) == (body.peer_account == local_account)
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship event key or local provenance mismatches value",
        ));
    }
    Ok(event)
}

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::{DeliveryId, DocumentId, PacketId},
        relationship_publication::{
            RelationshipProofHash, RelationshipPublication, RelationshipPublicationState,
        },
        wire::WireVersion,
    };

    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The publication marker row, byte for byte: the frame (version 1, body length) and the
    /// marker's canonical body.
    #[test]
    fn publication_marker_row_golden_vector() {
        let marker = RelationshipPublication {
            version: WireVersion::new(),
            local_account: AccountId::from_bytes([1; 32]),
            packet_id: PacketId::from_bytes([2; 32]),
            delivery_id: DeliveryId::from_bytes([3; 16]),
            delivery_revision: 4,
            target_event_id: RelationshipEventId::from_bytes([5; 32]),
            document_id: DocumentId::from_bytes([6; 32]),
            proof_hash: RelationshipProofHash::from_bytes([7; 32]),
            state: RelationshipPublicationState::PUBLISHED,
            published_document_revision: 8,
            first_waited_at_ms: 0,
            completed_refresh_attempts: 0,
            last_counted_refresh_day: 0,
        };
        let row = encode_row(&marker).unwrap();
        assert_eq!(
            hex(&row),
            "0001000000b7010101010101010101010101010101010101010101010101010101010101010101020202020202020202020202020202020202020202020202020202020202020203030303030303030303030303030303040505050505050505050505050505050505050505050505050505050505050505060606060606060606060606060606060606060606060606060606060606060607070707070707070707070707070707070707070707070707070707070707070208000000"
        );
        assert_eq!(decode_row::<RelationshipPublication>(&row).unwrap(), marker);
        let body = encode_canonical_body(&marker).unwrap();
        assert_eq!(row[..2], [0, 1]);
        assert_eq!(row[2..6], (body.len() as u32).to_be_bytes());
        assert_eq!(row[6..], body[..]);
        assert!(decode_row::<RelationshipPublication>(&body).is_err());
        let mut newer = row.clone();
        newer[1] = 2;
        assert!(decode_row::<RelationshipPublication>(&newer).is_err());
    }
}
