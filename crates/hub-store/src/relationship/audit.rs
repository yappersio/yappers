use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    ids::{AccountId, DocumentId, RelationshipEventId},
    relationship::SignedRelationshipEventV1,
};
use hub_viewbase::RelationshipLaneSelector;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{
    StoreError,
    documents::{account_v1_document_count, relationship_document_inventory},
    schema, v12_usage,
};

use super::{
    RelationshipStoreError,
    codec::{decode_event, decode_reduction},
    keys, reduction,
    repository::{
        MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT, MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY,
        MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT, MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT,
        MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY, MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT,
        MAX_RELATIONSHIP_LANE_SELECTORS_PER_DIRECTION, MAX_RELATIONSHIP_PEERS_PER_ACCOUNT,
        MAX_RELATIONSHIP_PEERS_PER_DIRECTORY, relationship_document,
    },
    reservation::{self, RESERVATION_QUOTA_BYTES},
};

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    audit_inner(database).map_err(|error| match error {
        RelationshipStoreError::Store(error) => error,
        _ => StoreError::Corrupt("relationship repository audit failed"),
    })
}

fn audit_inner(database: &redb::Database) -> Result<(), RelationshipStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let events_table = read
        .open_table(schema::RELATIONSHIP_EVENTS)
        .map_err(StoreError::from)?;
    let index_table = read
        .open_table(schema::RELATIONSHIP_LANE_INDEX)
        .map_err(StoreError::from)?;
    let reduction_table = read
        .open_table(schema::RELATIONSHIP_LANE_REDUCTION)
        .map_err(StoreError::from)?;
    let reservation_table = read
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
        .map_err(StoreError::from)?;
    let usage_table = read
        .open_table(schema::RELATIONSHIP_USAGE)
        .map_err(StoreError::from)?;

    if events_table.len().map_err(StoreError::from)? > MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY
        || index_table.len().map_err(StoreError::from)? > MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY
        || reservation_table.len().map_err(StoreError::from)? > MAX_RELATIONSHIP_PEERS_PER_DIRECTORY
        || reduction_table.len().map_err(StoreError::from)?
            > MAX_RELATIONSHIP_PEERS_PER_DIRECTORY
                * 2
                * u64::try_from(MAX_RELATIONSHIP_LANE_SELECTORS_PER_DIRECTION)
                    .expect("selector limit fits u64")
        || usage_table.len().map_err(StoreError::from)? > MAX_RELATIONSHIP_PEERS_PER_DIRECTORY
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship directory row quota exceeded",
        ));
    }

    let mut account_usage = BTreeMap::<AccountId, v12_usage::RelationshipUsageV1>::new();
    let mut document_usage = BTreeMap::<(AccountId, DocumentId), (u64, u64)>::new();
    let mut event_documents = BTreeSet::new();
    let mut directory_event_count = 0_u64;
    let mut directory_event_bytes = 0_u64;

    for entry in events_table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (local_account, event_id) = keys::decode_event_key(key.value())?;
        let event = decode_event(local_account, event_id, value.value())?;
        let body = &event.unsigned.id_body;
        let selector = RelationshipLaneSelector {
            event_account: body.account_id,
            peer_account: body.peer_account,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
        };
        let (_, document_id) = relationship_document(local_account, selector)?;
        event_documents.insert((local_account, document_id));
        let index_key = keys::lane_index_key(local_account, selector, body.lane_seq, event_id);
        let marker = index_table
            .get(index_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(RelationshipStoreError::Corrupt(
                "relationship event is missing its lane index",
            ))?;
        if !marker.value().is_empty() {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index marker is not empty",
            ));
        }
        let bytes = u64::try_from(value.value().len()).map_err(|_| {
            RelationshipStoreError::Corrupt("relationship event byte count overflows")
        })?;
        directory_event_count = directory_event_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
        directory_event_bytes = directory_event_bytes
            .checked_add(bytes)
            .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?;
        let usage = account_usage
            .entry(local_account)
            .or_insert_with(|| v12_usage::RelationshipUsageV1::zero(local_account));
        usage.event_count = usage
            .event_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
        usage.event_bytes = usage
            .event_bytes
            .checked_add(bytes)
            .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?;
        let document = document_usage
            .entry((local_account, document_id))
            .or_default();
        document.0 = document
            .0
            .checked_add(1)
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
        document.1 = document
            .1
            .checked_add(bytes)
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    }
    if directory_event_count > MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY
        || directory_event_bytes > MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship directory event quota exceeded",
        ));
    }
    for usage in account_usage.values() {
        if usage.event_count > MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT
            || usage.event_bytes > MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship account event quota exceeded",
            ));
        }
    }
    if document_usage.values().any(|(count, bytes)| {
        *count > MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT
            || *bytes > MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT
    }) {
        return Err(RelationshipStoreError::Corrupt(
            "relationship document event quota exceeded",
        ));
    }

    if events_table.len().map_err(StoreError::from)?
        != index_table.len().map_err(StoreError::from)?
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship lane index count mismatches events",
        ));
    }
    let mut current_lane: Option<(
        AccountId,
        RelationshipLaneSelector,
        BTreeMap<RelationshipEventId, SignedRelationshipEventV1>,
    )> = None;
    let mut lane_count = 0_u64;
    let mut direction_selectors = BTreeMap::<(AccountId, AccountId, AccountId), usize>::new();
    for entry in index_table.iter().map_err(StoreError::from)? {
        let (key, marker) = entry.map_err(StoreError::from)?;
        if !marker.value().is_empty() {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index marker is not empty",
            ));
        }
        let decoded = keys::decode_lane_index_key(key.value())?;
        let event_key = keys::event_key(decoded.0, decoded.3);
        let event = events_table
            .get(event_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(RelationshipStoreError::Corrupt(
                "relationship lane index references a missing event",
            ))?;
        let event = decode_event(decoded.0, decoded.3, event.value())?;
        let body = &event.unsigned.id_body;
        if decoded.1.event_account != body.account_id
            || decoded.1.peer_account != body.peer_account
            || decoded.1.device_id != body.author_device_id
            || decoded.1.device_generation != body.author_device_generation
            || decoded.2 != body.lane_seq
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index selectors mismatch event",
            ));
        }
        let lane_identity = (decoded.0, decoded.1);
        if current_lane
            .as_ref()
            .is_some_and(|(local, selector, _)| (*local, *selector) != lane_identity)
        {
            let (local, selector, events) = current_lane.take().expect("lane exists");
            verify_lane_reduction(local, selector, &events, &reduction_table)?;
            lane_count = lane_count
                .checked_add(1)
                .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
        }
        let lane = current_lane.get_or_insert_with(|| {
            *direction_selectors
                .entry((decoded.0, decoded.1.event_account, decoded.1.peer_account))
                .or_default() += 1;
            (decoded.0, decoded.1, BTreeMap::new())
        });
        if lane.2.insert(decoded.3, event).is_some()
            || lane.2.len() > hub_core::limits::RELATIONSHIP_LANE_EVENTS
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane is conflicting or exceeds event quota",
            ));
        }
    }
    if let Some((local, selector, events)) = current_lane {
        verify_lane_reduction(local, selector, &events, &reduction_table)?;
        lane_count = lane_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
    }
    if reduction_table.len().map_err(StoreError::from)? != lane_count {
        return Err(RelationshipStoreError::Corrupt(
            "relationship reduction count mismatches lanes",
        ));
    }
    if direction_selectors
        .values()
        .any(|count| *count > MAX_RELATIONSHIP_LANE_SELECTORS_PER_DIRECTION)
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship selector count exceeds normal lane capacity",
        ));
    }

    let mut reservations = BTreeMap::new();
    for entry in reservation_table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (local_account, document_id) = keys::decode_reservation_key(key.value())?;
        let reservation = reservation::decode(value.value())?;
        if reservation.local_account != local_account || reservation.document_id != document_id {
            return Err(RelationshipStoreError::Corrupt(
                "relationship reservation key mismatches value",
            ));
        }
        if reservations
            .insert((local_account, document_id), reservation)
            .is_some()
        {
            return Err(RelationshipStoreError::Corrupt(
                "duplicate relationship reservation",
            ));
        }
        let usage = account_usage
            .entry(local_account)
            .or_insert_with(|| v12_usage::RelationshipUsageV1::zero(local_account));
        add_expected_reservation_usage(usage)?;
    }
    let reservation_keys = reservations.keys().copied().collect::<BTreeSet<_>>();
    if account_usage
        .values()
        .any(|usage| u64::from(usage.peer_reservation_count) > MAX_RELATIONSHIP_PEERS_PER_ACCOUNT)
        || u64::try_from(reservation_keys.len()).expect("reservation bound fits u64")
            > MAX_RELATIONSHIP_PEERS_PER_DIRECTORY
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship reservation quota exceeded",
        ));
    }
    let documents = read
        .open_table(schema::DOCUMENTS_V2)
        .map_err(StoreError::from)?;
    let relationship_documents = relationship_document_inventory(&read)?;
    for ((local_account, document_id), document) in &relationship_documents {
        let reservation = reservations.get(&(*local_account, *document_id)).ok_or(
            RelationshipStoreError::Corrupt("relationship document has no peer reservation"),
        )?;
        if reservation.descriptor != document.descriptor.id_body
            || !reservation.is_materialized()
            || document.revision == 0
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship document mismatches materialized reservation",
            ));
        }
        let usage = account_usage
            .entry(*local_account)
            .or_insert_with(|| v12_usage::RelationshipUsageV1::zero(*local_account));
        usage.materialized_document_count = usage
            .materialized_document_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
        usage.saved_document_bytes = usage
            .saved_document_bytes
            .checked_add(
                u64::try_from(document.byte_len)
                    .map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?,
            )
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    }
    for (key, reservation) in &reservations {
        if reservation.is_materialized() != relationship_documents.contains_key(key) {
            return Err(RelationshipStoreError::Corrupt(
                "relationship reservation materialization mismatches document",
            ));
        }
    }
    for local_account in reservation_keys
        .iter()
        .map(|(account, _)| *account)
        .collect::<BTreeSet<_>>()
    {
        if account_v1_document_count(local_account, &documents)?
            > super::repository::MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship account document reserve is unavailable",
            ));
        }
    }

    let mut expected_directory = v12_usage::RelationshipDirectoryUsageV1::default();
    expected_directory.event_count = directory_event_count;
    expected_directory.event_bytes = directory_event_bytes;
    expected_directory.peer_reservation_count =
        u32::try_from(reservation_keys.len()).expect("reservation directory bound fits u32");
    expected_directory.peer_reservation_bytes =
        u64::from(expected_directory.peer_reservation_count)
            .checked_mul(RESERVATION_QUOTA_BYTES)
            .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
    expected_directory.materialized_document_count = u32::try_from(relationship_documents.len())
        .map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?;
    expected_directory.saved_document_bytes =
        relationship_documents
            .values()
            .try_fold(0_u64, |total, document| {
                total
                    .checked_add(
                        u64::try_from(document.byte_len)
                            .map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?,
                    )
                    .ok_or(RelationshipStoreError::DocumentQuotaExceeded)
            })?;
    expected_directory.reserved_lane_quarantine_slots = expected_directory
        .peer_reservation_count
        .checked_mul(64)
        .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
    expected_directory.reserved_selector_quarantine_slots = expected_directory
        .peer_reservation_count
        .checked_mul(2)
        .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
    let publication_documents = super::publication::audit_publications(
        &read,
        &reservations,
        &mut account_usage,
        &mut expected_directory,
    )?;
    let expected_reservations = event_documents
        .union(&publication_documents)
        .copied()
        .collect::<BTreeSet<_>>();
    if reservation_keys != expected_reservations {
        return Err(RelationshipStoreError::Corrupt(
            "relationship reservation set mismatches event/publication documents",
        ));
    }
    super::quarantine::audit_quarantine(
        &read,
        &reservation_keys,
        &mut account_usage,
        &mut expected_directory,
    )?;

    let mut observed_usage = BTreeMap::new();
    for entry in usage_table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().len() != AccountId::BYTE_LEN {
            return Err(RelationshipStoreError::Corrupt(
                "relationship usage key length is invalid",
            ));
        }
        let local_account = AccountId::from_bytes(key.value().try_into().expect("usage account"));
        let usage = v12_usage::decode_relationship_usage(value.value())?;
        if usage.local_account != local_account
            || observed_usage.insert(local_account, usage).is_some()
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship usage key mismatches value",
            ));
        }
    }
    if observed_usage != account_usage {
        return Err(RelationshipStoreError::Corrupt(
            "relationship account usage mismatches rows",
        ));
    }

    let directory_table = read
        .open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)
        .map_err(StoreError::from)?;
    if directory_table.len().map_err(StoreError::from)? != 1 {
        return Err(RelationshipStoreError::Corrupt(
            "relationship directory usage row count is invalid",
        ));
    }
    let persisted_directory = directory_table
        .get(v12_usage::DIRECTORY_USAGE_KEY.as_slice())
        .map_err(StoreError::from)?
        .ok_or(RelationshipStoreError::Corrupt(
            "relationship directory usage is missing",
        ))?;
    let persisted_directory =
        v12_usage::decode_relationship_directory_usage(persisted_directory.value())?;
    if persisted_directory != expected_directory {
        return Err(RelationshipStoreError::Corrupt(
            "relationship directory usage mismatches rows",
        ));
    }
    Ok(())
}

fn verify_lane_reduction<R>(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
    events: &BTreeMap<RelationshipEventId, SignedRelationshipEventV1>,
    reductions: &R,
) -> Result<(), RelationshipStoreError>
where
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    let key = keys::lane_selector_key(local_account, selector);
    let value = reductions
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(RelationshipStoreError::Corrupt(
            "relationship lane is missing its reduction cache",
        ))?;
    let persisted = decode_reduction(value.value())?;
    let expected =
        reduction::reduce(selector, events)?.persisted(local_account, selector, events)?;
    if persisted != expected {
        return Err(RelationshipStoreError::Corrupt(
            "relationship reduction cache mismatches events",
        ));
    }
    Ok(())
}

fn add_expected_reservation_usage(
    usage: &mut v12_usage::RelationshipUsageV1,
) -> Result<(), RelationshipStoreError> {
    usage.peer_reservation_count = usage
        .peer_reservation_count
        .checked_add(1)
        .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
    usage.peer_reservation_bytes = usage
        .peer_reservation_bytes
        .checked_add(RESERVATION_QUOTA_BYTES)
        .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
    usage.reserved_lane_quarantine_slots = usage
        .reserved_lane_quarantine_slots
        .checked_add(64)
        .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
    usage.reserved_selector_quarantine_slots = usage
        .reserved_selector_quarantine_slots
        .checked_add(2)
        .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
    Ok(())
}
