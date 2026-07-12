use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RelationshipEventId},
    relationship::SignedRelationshipEvent,
    relationship_store::StoredRelationshipLaneReduction,
};

use super::RelationshipStoreError;

pub(super) fn encode_event(
    event: &SignedRelationshipEvent,
) -> Result<Vec<u8>, RelationshipStoreError> {
    event
        .validate_integrity()
        .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)?;
    encode_canonical_body(event).map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)
}

pub(super) fn encode_reduction(
    reduction: &StoredRelationshipLaneReduction,
) -> Result<Vec<u8>, RelationshipStoreError> {
    encode_canonical_body(reduction)
        .map_err(|_| RelationshipStoreError::Corrupt("relationship reduction is invalid"))
}

pub(super) fn decode_reduction(
    bytes: &[u8],
) -> Result<StoredRelationshipLaneReduction, RelationshipStoreError> {
    decode_canonical_body(bytes)
        .map_err(|_| RelationshipStoreError::Corrupt("relationship reduction is invalid"))
}

pub(super) fn decode_event(
    local_account: AccountId,
    event_id: RelationshipEventId,
    bytes: &[u8],
) -> Result<SignedRelationshipEvent, RelationshipStoreError> {
    let event = decode_canonical_body::<SignedRelationshipEvent>(bytes)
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
