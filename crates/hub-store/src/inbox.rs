mod audit;
mod codec;
pub(crate) mod compaction_index;
mod persistence;
pub(crate) mod processing_index;
pub(crate) mod replay_usage;
mod repository;
pub(crate) mod usage;

pub use repository::{
    InboxProcessingClaim, InboxReceiveContext, InboxReceiveKind, InboxReceiveOutcome,
    InboxRepository, InboxStoreError, ReplaySnapshot,
};

pub(crate) use audit::{
    audit_first_packet_receipt, audit_inbox, audit_relationship_receipt_reference,
};
pub(crate) use repository::require_sender_authority_guard;

pub(crate) fn audit_room_join_grant_provenance(
    read: &redb::ReadTransaction,
    grant: &crate::RoomJoinGrantRecord,
) -> Result<(), crate::StoreError> {
    let inbox = read.open_table(crate::schema::INBOX)?;
    let packet_key = persistence::packet_key(grant.packet_id);
    let stored = inbox
        .get(packet_key.as_slice())?
        .ok_or(crate::StoreError::Corrupt(
            "incoming room join grant inbox packet is missing",
        ))?;
    let record = codec::decode_inbox_record(stored.value())
        .map_err(|_| crate::StoreError::Corrupt("incoming room join grant inbox is invalid"))?;
    let envelope = record.envelope;
    if envelope.packet_id != grant.packet_id
        || envelope.delivery_id != grant.delivery_id
        || envelope.from_account != grant.grant.bootstrap_membership.provider_account_id
        || envelope.to_account != grant.local_account_id
        || envelope.from_device != grant.sender_device_id
        || envelope.from_device_generation != grant.sender_device_generation
        || envelope.sender_manifest_id != grant.sender_manifest_id
        || envelope.created_at_ms != grant.recorded_at_ms
        || envelope.content_type.as_str() != hub_core::room_join::ROOM_JOIN_GRANTED_CONTENT_TYPE
    {
        return Err(crate::StoreError::Corrupt(
            "incoming room join grant inbox provenance mismatches",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod replay_tests;
