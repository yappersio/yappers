use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    document::{RelationshipDocumentIdBody, derive_relationship_document_id},
    ids::{AccountId, DocumentId, RelationshipEventId},
    relationship::SignedRelationshipEvent,
    relationship_store::StoredRelationshipLaneReduction,
    wire::WireVersion,
};
use hub_viewbase::{RelationshipLaneReduction, RelationshipLaneSelector};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, documents::account_document_count, repository_usage, schema};

use super::{
    RelationshipStoreError,
    codec::{decode_event, decode_reduction, encode_event, encode_reduction},
    keys, reduction,
    reservation::{self, RelationshipPeerReservation},
};

pub const MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT: u64 = 4_096;
pub const MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT: u64 = 4 * 1024 * 1024;
pub const MAX_RELATIONSHIP_PEERS_PER_ACCOUNT: u64 = hub_core::limits::MAX_RELATIONSHIP_PEERS as u64;
pub const MAX_RELATIONSHIP_PEERS_PER_DIRECTORY: u64 = 16_384;
pub const MAX_RELATIONSHIP_LANE_SELECTORS_PER_DIRECTION: usize =
    hub_core::limits::RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS - 1;
pub const MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS: usize =
    hub_core::limits::ACCOUNT_DOCUMENTS_BESIDE_RELATIONSHIPS;
pub const MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT: u64 =
    MAX_RELATIONSHIP_PEERS_PER_ACCOUNT * MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT;
pub const MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY: u64 =
    MAX_RELATIONSHIP_PEERS_PER_DIRECTORY * MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT;
pub const MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT: u64 =
    MAX_RELATIONSHIP_PEERS_PER_ACCOUNT * MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT;
pub const MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY: u64 =
    MAX_RELATIONSHIP_PEERS_PER_DIRECTORY * MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipLaneSnapshot {
    pub local_account: AccountId,
    pub selector: RelationshipLaneSelector,
    pub events: Vec<SignedRelationshipEvent>,
    pub reduction: StoredRelationshipLaneReduction,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelationshipUsageSnapshot {
    pub event_count: u64,
    pub event_bytes: u64,
    pub peer_reservation_count: u32,
    pub retired_peer_reservation_count: u32,
    pub retained_peer_reservation_count: u32,
    pub materialized_document_count: u32,
    pub record_count: u64,
    pub saved_document_bytes: u64,
    pub lane_quarantine_count: u32,
    pub selector_quarantine_count: u32,
    pub active_publication_count: u32,
    pub event_publication_count: u64,
    pub staging_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelationshipAppendOutcome {
    pub inserted_events: u16,
    pub created_peer_reservation: bool,
}

pub struct RelationshipRepository<'store> {
    pub(super) store: &'store Store,
}

impl<'store> RelationshipRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn append_verified_lane(
        &self,
        local_account: AccountId,
        verified: &RelationshipLaneReduction,
    ) -> Result<RelationshipAppendOutcome, RelationshipStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let outcome = append_verified_lane_in_write(&write, local_account, verified, None)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    pub fn load_lane(
        &self,
        local_account: AccountId,
        selector: RelationshipLaneSelector,
    ) -> Result<Option<RelationshipLaneSnapshot>, RelationshipStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let index = read
            .open_table(schema::RELATIONSHIP_LANE_INDEX)
            .map_err(StoreError::from)?;
        let events = read
            .open_table(schema::RELATIONSHIP_EVENTS)
            .map_err(StoreError::from)?;
        let reductions = read
            .open_table(schema::RELATIONSHIP_LANE_REDUCTION)
            .map_err(StoreError::from)?;
        let lane = load_lane_from_tables(local_account, selector, &index, &events, &reductions)?;
        Ok(lane.reduction.map(|reduction| RelationshipLaneSnapshot {
            local_account,
            selector,
            events: lane.events.into_values().collect(),
            reduction,
        }))
    }

    pub fn load_event(
        &self,
        local_account: AccountId,
        event_id: RelationshipEventId,
    ) -> Result<Option<SignedRelationshipEvent>, RelationshipStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let events = read
            .open_table(schema::RELATIONSHIP_EVENTS)
            .map_err(StoreError::from)?;
        events
            .get(keys::event_key(local_account, event_id).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_event(local_account, event_id, value.value()))
            .transpose()
    }

    pub fn usage(
        &self,
        local_account: AccountId,
    ) -> Result<RelationshipUsageSnapshot, RelationshipStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let usage = read
            .open_table(schema::RELATIONSHIP_USAGE)
            .map_err(StoreError::from)?
            .get(local_account.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| repository_usage::decode_relationship_usage(value.value()))
            .transpose()?
            .unwrap_or_else(|| repository_usage::RelationshipUsage::zero(local_account));
        if usage.local_account != local_account {
            return Err(RelationshipStoreError::Corrupt(
                "relationship usage key mismatches value",
            ));
        }
        let retired = super::retirement::retired_count_in_read(&read, local_account)?;
        let live = u64::from(usage.peer_reservation_count)
            .checked_sub(retired)
            .ok_or(RelationshipStoreError::Corrupt(
                "retired count exceeds retained reservations",
            ))?;
        Ok(RelationshipUsageSnapshot {
            event_count: usage.event_count,
            event_bytes: usage.event_bytes,
            peer_reservation_count: u32::try_from(live)
                .map_err(|_| RelationshipStoreError::PeerQuotaExceeded)?,
            retired_peer_reservation_count: u32::try_from(retired)
                .map_err(|_| RelationshipStoreError::RetiredStorageQuota)?,
            retained_peer_reservation_count: usage.peer_reservation_count,
            materialized_document_count: usage.materialized_document_count,
            record_count: usage.record_count,
            saved_document_bytes: usage.saved_document_bytes,
            lane_quarantine_count: usage.lane_quarantine_count,
            selector_quarantine_count: usage.selector_quarantine_count,
            active_publication_count: usage.active_publication_count,
            event_publication_count: usage.event_publication_count,
            staging_count: usage.staging_count,
        })
    }
}

pub(super) fn append_verified_lane_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    verified: &RelationshipLaneReduction,
    admission: Option<&super::admission::CheckedRelationshipGrowthAdmission>,
) -> Result<RelationshipAppendOutcome, RelationshipStoreError> {
    if verified.overflow_witness().is_some() {
        return Err(RelationshipStoreError::LaneOverflowRequiresQuarantine);
    }
    let selector = verified.selector();
    let (descriptor, document_id) = relationship_document(local_account, selector)?;
    super::admission::require_growth_in_write(
        write,
        local_account,
        descriptor.peer_account,
        Some(selector),
        admission,
    )?;
    let provided = prepare_verified_events(selector, verified.verified_events())?;
    let structural = reduction::reduce(selector, &provided.events)?;
    let persisted = structural.persisted(local_account, selector, &provided.events)?;

    let existing = {
        let index = write
            .open_table(schema::RELATIONSHIP_LANE_INDEX)
            .map_err(StoreError::from)?;
        let events = write
            .open_table(schema::RELATIONSHIP_EVENTS)
            .map_err(StoreError::from)?;
        let reductions = write
            .open_table(schema::RELATIONSHIP_LANE_REDUCTION)
            .map_err(StoreError::from)?;
        load_lane_from_tables(local_account, selector, &index, &events, &reductions)?
    };
    for (event_id, event) in &existing.events {
        if provided.events.get(event_id) != Some(event) {
            return Err(RelationshipStoreError::StaleLaneReduction);
        }
    }
    let new_ids = provided
        .events
        .keys()
        .filter(|event_id| !existing.events.contains_key(event_id))
        .copied()
        .collect::<Vec<_>>();
    let new_bytes = new_ids.iter().try_fold(0_u64, |total, event_id| {
        total
            .checked_add(
                u64::try_from(provided.encoded[event_id].len())
                    .map_err(|_| RelationshipStoreError::EventByteQuotaExceeded)?,
            )
            .ok_or(RelationshipStoreError::EventByteQuotaExceeded)
    })?;

    let (document_count, document_bytes) = {
        let index = write
            .open_table(schema::RELATIONSHIP_LANE_INDEX)
            .map_err(StoreError::from)?;
        let events = write
            .open_table(schema::RELATIONSHIP_EVENTS)
            .map_err(StoreError::from)?;
        document_usage(local_account, descriptor.peer_account, &index, &events)?
    };
    enforce_document_quota(document_count, document_bytes, new_ids.len(), new_bytes)?;
    {
        let index = write
            .open_table(schema::RELATIONSHIP_LANE_INDEX)
            .map_err(StoreError::from)?;
        let selectors = direction_selectors(
            local_account,
            selector.event_account,
            selector.peer_account,
            &index,
        )?;
        if !selectors.contains(&selector)
            && selectors.len() >= MAX_RELATIONSHIP_LANE_SELECTORS_PER_DIRECTION
        {
            return Err(RelationshipStoreError::SelectorOverflowRequiresQuarantine);
        }
    }

    let mut account_usage = read_account_usage(write, local_account)?;
    let mut directory_usage = read_directory_usage(write)?;
    let reservation_key = keys::reservation_key(local_account, document_id);
    let created_peer_reservation = {
        let reservations = write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
            .map_err(StoreError::from)?;
        match reservations
            .get(reservation_key.as_slice())
            .map_err(StoreError::from)?
        {
            Some(value) => {
                let reservation = reservation::decode(value.value())?;
                if reservation.local_account != local_account
                    || reservation.document_id != document_id
                    || reservation.descriptor != descriptor
                {
                    return Err(RelationshipStoreError::Corrupt(
                        "relationship peer reservation key mismatches value",
                    ));
                }
                false
            }
            None => true,
        }
    };
    if created_peer_reservation {
        let documents = write
            .open_table(schema::DOCUMENTS)
            .map_err(StoreError::from)?;
        if account_document_count(local_account, &documents)?
            > MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS
        {
            return Err(RelationshipStoreError::AccountDocumentReserveUnavailable);
        }
    }

    apply_usage_delta(
        write,
        &mut account_usage,
        &mut directory_usage,
        u64::try_from(new_ids.len())
            .map_err(|_| RelationshipStoreError::EventCountQuotaExceeded)?,
        new_bytes,
        created_peer_reservation,
    )?;

    {
        let mut events = write
            .open_table(schema::RELATIONSHIP_EVENTS)
            .map_err(StoreError::from)?;
        let mut index = write
            .open_table(schema::RELATIONSHIP_LANE_INDEX)
            .map_err(StoreError::from)?;
        for event_id in &new_ids {
            let event = &provided.events[event_id];
            let event_key = keys::event_key(local_account, *event_id);
            if events
                .get(event_key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship event exists without its lane index",
                ));
            }
            events
                .insert(event_key.as_slice(), provided.encoded[event_id].as_slice())
                .map_err(StoreError::from)?;
            let index_key = keys::lane_index_key(
                local_account,
                selector,
                event.unsigned.id_body.lane_seq,
                *event_id,
            );
            index
                .insert(index_key.as_slice(), &[][..])
                .map_err(StoreError::from)?;
        }
    }
    write
        .open_table(schema::RELATIONSHIP_LANE_REDUCTION)
        .map_err(StoreError::from)?
        .insert(
            keys::lane_selector_key(local_account, selector).as_slice(),
            encode_reduction(&persisted)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    if created_peer_reservation {
        let reservation =
            RelationshipPeerReservation::reserved(local_account, document_id, descriptor);
        write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
            .map_err(StoreError::from)?
            .insert(
                reservation_key.as_slice(),
                reservation::encode(&reservation)?.as_slice(),
            )
            .map_err(StoreError::from)?;
        super::quarantine::ensure_empty_frontier(write, local_account)?;
    }
    persist_usage(write, &account_usage, &directory_usage)?;
    Ok(RelationshipAppendOutcome {
        inserted_events: u16::try_from(new_ids.len()).expect("lane event bound fits u16"),
        created_peer_reservation,
    })
}

struct PreparedEvents {
    events: BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    encoded: BTreeMap<RelationshipEventId, Vec<u8>>,
}

fn prepare_verified_events(
    selector: RelationshipLaneSelector,
    events: &[SignedRelationshipEvent],
) -> Result<PreparedEvents, RelationshipStoreError> {
    if events.is_empty() {
        return Err(RelationshipStoreError::EmptyLane);
    }
    if events.len() > hub_core::limits::RELATIONSHIP_LANE_EVENTS {
        return Err(RelationshipStoreError::LaneOverflowRequiresQuarantine);
    }
    let mut by_id = BTreeMap::new();
    let mut encoded = BTreeMap::new();
    for event in events {
        let event_id = event.unsigned.event_id;
        if by_id.insert(event_id, event.clone()).is_some() {
            return Err(RelationshipStoreError::InvalidVerifiedEvent);
        }
        encoded.insert(event_id, encode_event(event)?);
    }
    reduction::reduce(selector, &by_id)?;
    Ok(PreparedEvents {
        events: by_id,
        encoded,
    })
}

struct LoadedLane {
    events: BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    reduction: Option<StoredRelationshipLaneReduction>,
}

fn load_lane_from_tables<I, E, R>(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
    index: &I,
    event_table: &E,
    reduction_table: &R,
) -> Result<LoadedLane, RelationshipStoreError>
where
    I: ReadableTable<&'static [u8], &'static [u8]>,
    E: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    let (start, end) = keys::lane_range(local_account, selector);
    let mut events = BTreeMap::new();
    for entry in index
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, marker) = entry.map_err(StoreError::from)?;
        if !marker.value().is_empty() {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index marker is not empty",
            ));
        }
        let (stored_local, stored_selector, lane_seq, event_id) =
            keys::decode_lane_index_key(key.value())?;
        if stored_local != local_account || stored_selector != selector {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index range contains a wrong selector",
            ));
        }
        let event_key = keys::event_key(local_account, event_id);
        let event = event_table
            .get(event_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(RelationshipStoreError::Corrupt(
                "relationship lane index references a missing event",
            ))?;
        let event = decode_event(local_account, event_id, event.value())?;
        if event.unsigned.id_body.lane_seq != lane_seq
            || events.insert(event_id, event).is_some()
            || events.len() > hub_core::limits::RELATIONSHIP_LANE_EVENTS
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index is conflicting or exceeds quota",
            ));
        }
    }
    let reduction_key = keys::lane_selector_key(local_account, selector);
    let persisted = reduction_table
        .get(reduction_key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_reduction(value.value()))
        .transpose()?;
    match (&events.is_empty(), &persisted) {
        (true, None) => {}
        (false, Some(persisted)) => {
            let expected = reduction::reduce(selector, &events)?.persisted(
                local_account,
                selector,
                &events,
            )?;
            if *persisted != expected {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship lane reduction cache mismatches event set",
                ));
            }
        }
        _ => {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane reduction presence mismatches event set",
            ));
        }
    }
    Ok(LoadedLane {
        events,
        reduction: persisted,
    })
}

pub(super) fn relationship_document(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
) -> Result<(RelationshipDocumentIdBody, DocumentId), RelationshipStoreError> {
    relationship_document_for_pair(local_account, selector.event_account, selector.peer_account)
}

pub(super) fn relationship_document_for_pair(
    local_account: AccountId,
    event_account: AccountId,
    peer_account: AccountId,
) -> Result<(RelationshipDocumentIdBody, DocumentId), RelationshipStoreError> {
    let peer_account = if local_account == event_account {
        peer_account
    } else if local_account == peer_account {
        event_account
    } else {
        return Err(RelationshipStoreError::LocalAccountOutsideSelector);
    };
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local_account,
        peer_account,
        generation: 1,
    };
    let document_id = derive_relationship_document_id(&descriptor)
        .map_err(|_| RelationshipStoreError::LocalAccountOutsideSelector)?;
    Ok((descriptor, document_id))
}

pub(super) fn document_usage<I, E>(
    local_account: AccountId,
    peer_account: AccountId,
    index: &I,
    events: &E,
) -> Result<(u64, u64), RelationshipStoreError>
where
    I: ReadableTable<&'static [u8], &'static [u8]>,
    E: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut ids = BTreeSet::new();
    let mut bytes = 0_u64;
    for (event_account, peer) in [(local_account, peer_account), (peer_account, local_account)] {
        let (start, end) = keys::document_range(local_account, event_account, peer);
        for entry in index
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, marker) = entry.map_err(StoreError::from)?;
            if !marker.value().is_empty() {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship lane index marker is not empty",
                ));
            }
            let (_, _, _, event_id) = keys::decode_lane_index_key(key.value())?;
            if !ids.insert(event_id) {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship document indexes one event more than once",
                ));
            }
            let event_key = keys::event_key(local_account, event_id);
            let value = events
                .get(event_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(RelationshipStoreError::Corrupt(
                    "relationship document index references a missing event",
                ))?;
            bytes = bytes
                .checked_add(u64::try_from(value.value().len()).map_err(|_| {
                    RelationshipStoreError::Corrupt("relationship event byte count overflows")
                })?)
                .ok_or(RelationshipStoreError::Corrupt(
                    "relationship event byte count overflows",
                ))?;
        }
    }
    Ok((
        u64::try_from(ids.len()).expect("bounded relationship event count fits u64"),
        bytes,
    ))
}

fn direction_selectors<I>(
    local_account: AccountId,
    event_account: AccountId,
    peer_account: AccountId,
    index: &I,
) -> Result<BTreeSet<RelationshipLaneSelector>, RelationshipStoreError>
where
    I: ReadableTable<&'static [u8], &'static [u8]>,
{
    let (start, end) = keys::document_range(local_account, event_account, peer_account);
    let mut selectors = BTreeSet::new();
    for entry in index
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, marker) = entry.map_err(StoreError::from)?;
        if !marker.value().is_empty() {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index marker is not empty",
            ));
        }
        let (_, selector, _, _) = keys::decode_lane_index_key(key.value())?;
        selectors.insert(selector);
        if selectors.len() > MAX_RELATIONSHIP_LANE_SELECTORS_PER_DIRECTION {
            return Err(RelationshipStoreError::Corrupt(
                "relationship selector count exceeds normal lane capacity",
            ));
        }
    }
    Ok(selectors)
}

fn enforce_document_quota(
    current_count: u64,
    current_bytes: u64,
    new_count: usize,
    new_bytes: u64,
) -> Result<(), RelationshipStoreError> {
    let count = current_count
        .checked_add(
            u64::try_from(new_count).map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?,
        )
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    let bytes = current_bytes
        .checked_add(new_bytes)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    if count > MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT
        || bytes > MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT
    {
        return Err(RelationshipStoreError::DocumentQuotaExceeded);
    }
    Ok(())
}

pub(crate) fn read_account_usage(
    write: &redb::WriteTransaction,
    local_account: AccountId,
) -> Result<repository_usage::RelationshipUsage, RelationshipStoreError> {
    let usage = write
        .open_table(schema::RELATIONSHIP_USAGE)
        .map_err(StoreError::from)?
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| repository_usage::decode_relationship_usage(value.value()))
        .transpose()?
        .unwrap_or_else(|| repository_usage::RelationshipUsage::zero(local_account));
    if usage.local_account != local_account {
        return Err(RelationshipStoreError::Corrupt(
            "relationship usage key mismatches value",
        ));
    }
    Ok(usage)
}

pub(crate) fn read_directory_usage(
    write: &redb::WriteTransaction,
) -> Result<repository_usage::RelationshipDirectoryUsage, RelationshipStoreError> {
    let table = write
        .open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)
        .map_err(StoreError::from)?;
    let value = table
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())
        .map_err(StoreError::from)?
        .ok_or(RelationshipStoreError::Corrupt(
            "relationship directory usage is missing",
        ))?;
    Ok(repository_usage::decode_relationship_directory_usage(
        value.value(),
    )?)
}

pub(super) fn apply_usage_delta(
    write: &redb::WriteTransaction,
    account: &mut repository_usage::RelationshipUsage,
    directory: &mut repository_usage::RelationshipDirectoryUsage,
    event_count: u64,
    event_bytes: u64,
    new_reservation: bool,
) -> Result<(), RelationshipStoreError> {
    account.event_count = account
        .event_count
        .checked_add(event_count)
        .filter(|count| *count <= MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT)
        .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
    directory.event_count = directory
        .event_count
        .checked_add(event_count)
        .filter(|count| *count <= MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY)
        .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
    account.event_bytes = account
        .event_bytes
        .checked_add(event_bytes)
        .filter(|bytes| *bytes <= MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT)
        .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?;
    directory.event_bytes = directory
        .event_bytes
        .checked_add(event_bytes)
        .filter(|bytes| *bytes <= MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY)
        .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?;
    if new_reservation {
        let (retired, directory_retired) =
            super::retirement::retired_counts_in_write(write, account.local_account)?;
        if u64::from(account.peer_reservation_count)
            .checked_sub(retired)
            .ok_or(RelationshipStoreError::Corrupt(
                "retired count exceeds retained reservations",
            ))?
            >= MAX_RELATIONSHIP_PEERS_PER_ACCOUNT
            || u64::from(directory.peer_reservation_count)
                .checked_sub(directory_retired)
                .ok_or(RelationshipStoreError::Corrupt(
                    "directory retired count exceeds retained reservations",
                ))?
                >= MAX_RELATIONSHIP_PEERS_PER_DIRECTORY
        {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
        account.peer_reservation_count = account
            .peer_reservation_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
        directory.peer_reservation_count = directory
            .peer_reservation_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
        account.peer_reservation_bytes = account
            .peer_reservation_bytes
            .checked_add(reservation::RESERVATION_QUOTA_BYTES)
            .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
        directory.peer_reservation_bytes = directory
            .peer_reservation_bytes
            .checked_add(reservation::RESERVATION_QUOTA_BYTES)
            .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
        account.reserved_lane_quarantine_slots = account
            .reserved_lane_quarantine_slots
            .checked_add(64)
            .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
        directory.reserved_lane_quarantine_slots = directory
            .reserved_lane_quarantine_slots
            .checked_add(64)
            .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
        account.reserved_selector_quarantine_slots = account
            .reserved_selector_quarantine_slots
            .checked_add(2)
            .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
        directory.reserved_selector_quarantine_slots = directory
            .reserved_selector_quarantine_slots
            .checked_add(2)
            .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
    }
    Ok(())
}

/// Writes the account and directory usage. Every relationship write persists the usage in its
/// transaction, so this is also where the account's view learns its evidence changed: the
/// reservations, publications, staging and quarantine it reads move together with the usage.
pub(crate) fn persist_usage(
    write: &redb::WriteTransaction,
    account: &repository_usage::RelationshipUsage,
    directory: &repository_usage::RelationshipDirectoryUsage,
) -> Result<(), RelationshipStoreError> {
    crate::account_evidence::touch_in_write(write, account.local_account)?;
    write
        .open_table(schema::RELATIONSHIP_USAGE)
        .map_err(StoreError::from)?
        .insert(
            account.local_account.as_bytes().as_slice(),
            repository_usage::encode_relationship_usage(account)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    write
        .open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)
        .map_err(StoreError::from)?
        .insert(
            repository_usage::DIRECTORY_USAGE_KEY.as_slice(),
            repository_usage::encode_relationship_directory_usage(directory)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    Ok(())
}

pub(crate) fn durable_write(
    write: &mut redb::WriteTransaction,
) -> Result<(), RelationshipStoreError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}
