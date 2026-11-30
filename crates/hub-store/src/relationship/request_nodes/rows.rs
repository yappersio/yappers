//! Exact signed node rows are the durable source for document repair, like lane events.
//! No secondary consent format, sequence, lane slot or capability is introduced.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use crate::schema;
use hub_core::{codec::decode_canonical_body_preserving_unknown, mailbox::request::RequestPlain};
use redb::ReadableTable;

fn key(local: AccountId, peer: AccountId, node: &[u8; 32]) -> Vec<u8> {
    [
        local.as_bytes().as_slice(),
        peer.as_bytes().as_slice(),
        node.as_slice(),
    ]
    .concat()
}

/// Bounded point lookup of opaque request evidence with exact key/pair identity.
pub(super) fn get<T: ReadableTable<&'static [u8], &'static [u8]>>(
    local: AccountId,
    peer: AccountId,
    node: hub_core::ids::RelationshipEventId,
    table: &T,
) -> Result<Option<hub_core::codec::CanonicalBytes<RequestPlain, 3672>>, RelationshipStoreError> {
    let key = key(local, peer, node.as_bytes());
    let Some(value) = table.get(key.as_slice())? else {
        return Ok(None);
    };
    if value.value().len() > 3672 {
        return Err(RelationshipStoreError::Corrupt(
            "relationship request row length",
        ));
    }
    let bytes =
        hub_core::codec::CanonicalBytes::<RequestPlain, 3672>::from_bytes_preserving_unknown(
            value.value().to_vec(),
        )
        .map_err(|_| RelationshipStoreError::Corrupt("relationship request row encoding"))?;
    let (request, _) = bytes
        .decode_preserving_unknown()
        .map_err(|_| RelationshipStoreError::Corrupt("relationship request row encoding"))?;
    if !((request.sender == local && request.recipient == peer)
        || (request.sender == peer && request.recipient == local))
        || hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request).ok()
            != Some(node)
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship request row identity",
        ));
    }
    Ok(Some(bytes))
}

/// Point-checks exact already admitted evidence; this grants no new authority.
pub(crate) fn contains_exact(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
    node: hub_core::ids::RelationshipEventId,
    value: &[u8],
) -> Result<bool, RelationshipStoreError> {
    let key = key(local, peer, node.as_bytes());
    let table = write.open_table(schema::RELATIONSHIP_REQUEST_NODES)?;
    let old = table.get(key.as_slice())?;
    match old {
        Some(old) if old.value() == value => Ok(true),
        Some(_) => Err(RelationshipStoreError::PublicationConflict),
        None => Ok(false),
    }
}

/// Reads one bounded document's exact request records and verifies every key/value binding.
/// Future critical fields are retained without being interpreted as consent.
pub(crate) fn records<T: ReadableTable<&'static [u8], &'static [u8]>>(
    local: AccountId,
    peer: AccountId,
    table: &T,
) -> Result<Vec<RelationshipDocumentRecord>, RelationshipStoreError> {
    let descriptor = descriptor(local, peer)?;
    let start = key(local, peer, &[0; 32]);
    let end = key(local, peer, &[255; 32]);
    let mut records = Vec::new();
    let mut bytes = 0_u64;
    for row in table.range(start.as_slice()..=end.as_slice())? {
        let (stored_key, value) = row?;
        if records.len() >= repository::MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT as usize {
            return Err(RelationshipStoreError::EventCountQuotaExceeded);
        }
        bytes = bytes
            .checked_add(
                u64::try_from(value.value().len())
                    .map_err(|_| RelationshipStoreError::EventByteQuotaExceeded)?,
            )
            .filter(|bytes| *bytes <= repository::MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT)
            .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?;
        let (request, _) = decode_canonical_body_preserving_unknown::<RequestPlain>(value.value())
            .map_err(|_| RelationshipStoreError::Corrupt("invalid relationship request row"))?;
        let record = RelationshipDocumentRecord::mailbox_request(&request).map_err(|_| {
            RelationshipStoreError::Corrupt("invalid relationship request row identity")
        })?;
        record
            .validate_for_descriptor(&descriptor.id_body)
            .map_err(|_| RelationshipStoreError::Corrupt("relationship request row pair"))?;
        let node = record
            .event_id
            .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
        if stored_key.value() != key(local, peer, node.as_bytes())
            || record.value.as_slice() != value.value()
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship request row key or bytes",
            ));
        }
        records.push(record);
    }
    Ok(records)
}

/// Makes the pair's rows exactly the document's request records: a restarted stranger pair
/// drops the rows of the requests its latest one replaced, and every other document only adds.
pub(crate) fn replace(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
    records: &[RelationshipDocumentRecord],
) -> Result<(), RelationshipStoreError> {
    let kept = records
        .iter()
        .filter_map(|record| record.event_id)
        .collect::<std::collections::BTreeSet<_>>();
    let dropped = {
        let table = write.open_table(schema::RELATIONSHIP_REQUEST_NODES)?;
        self::records(local, peer, &table)?
            .into_iter()
            .filter_map(|record| record.event_id)
            .filter(|node| !kept.contains(node))
            .collect::<Vec<_>>()
    };
    if !dropped.is_empty() {
        let mut table = write.open_table(schema::RELATIONSHIP_REQUEST_NODES)?;
        for node in dropped {
            table.remove(key(local, peer, node.as_bytes()).as_slice())?;
        }
    }
    put(write, local, peer, records)?;
    // Re-review 2: request nodes count against their sender's share of the document.
    super::super::direction_usage::set_nodes(write, local, peer, &by_sender(records)?)
}

/// The request nodes among `records` by sender: count and exact signed bytes.
pub(crate) fn by_sender(
    records: &[RelationshipDocumentRecord],
) -> Result<Vec<(AccountId, u64, u64)>, RelationshipStoreError> {
    let mut senders = std::collections::BTreeMap::<AccountId, (u64, u64)>::new();
    for record in records
        .iter()
        .filter(|record| record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST)
    {
        let (request, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
            hub_core::mailbox::request::RequestPlain,
        >(record.value.as_slice())
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        let entry = senders.entry(request.sender).or_default();
        entry.0 += 1;
        entry.1 += record.value.as_slice().len() as u64;
    }
    Ok(senders
        .into_iter()
        .map(|(sender, (count, bytes))| (sender, count, bytes))
        .collect())
}

/// Stores only document-validated exact R values in the existing durable transaction.
/// Caller enforces current-authority admission and shared usage deltas before commit.
pub(crate) fn put(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
    records: &[RelationshipDocumentRecord],
) -> Result<(), RelationshipStoreError> {
    let descriptor = descriptor(local, peer)?;
    let mut table = write.open_table(schema::RELATIONSHIP_REQUEST_NODES)?;
    for record in records
        .iter()
        .filter(|record| record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST)
    {
        record
            .validate_for_descriptor(&descriptor.id_body)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        let node = record
            .event_id
            .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
        let key = key(local, peer, node.as_bytes());
        let old = table
            .get(key.as_slice())?
            .map(|value| value.value().to_vec());
        if old
            .as_ref()
            .is_some_and(|value| value.as_slice() != record.value.as_slice())
        {
            return Err(RelationshipStoreError::PublicationConflict);
        }
        if old.is_none() {
            table.insert(key.as_slice(), record.value.as_slice())?;
        }
    }
    Ok(())
}
