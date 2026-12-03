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

use crate::{Store, documents::account_document_count, repository_usage, schema};

use super::{
    RelationshipStoreError,
    codec::{decode_event, decode_reduction, encode_event, encode_reduction},
    keys, reduction,
    reservation::{self, RelationshipPeerReservation},
};

/// bound: history-pending:unowned -- L15 after M19: pruning (ADR 0065) bounds friend cycles and
/// requests by live state, but every frozen lane of a removed device generation keeps its
/// newest two epochs and pinned freeze head for life; no lane removes frozen lanes yet.
pub const MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT: u64 = 4_096;
/// bound: history-pending:unowned -- L15 after M19: pruning (ADR 0065) bounds friend cycles and
/// requests by live state, but every frozen lane of a removed device generation keeps its
/// newest two epochs and pinned freeze head for life; no lane removes frozen lanes yet.
pub const MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT: u64 = 4 * 1024 * 1024;
/// Live (non-retired) reservations: the friend slots plus the unanswered-request window, so
/// strangers' pending pairs never take a slot the user's own friends need (never brick). The
/// friend-slot refusal itself reads the view's live friend slots.
///
/// bound: live -- live relationship rows (friend slots plus the strangers' request window); freed
/// when a friend is removed or a request is answered, expires or is forgotten (R1).
pub const MAX_RELATIONSHIP_PEERS_PER_ACCOUNT: u64 = hub_core::limits::MAX_RELATIONSHIP_ROWS as u64;
/// A store holds up to four accounts' full friend lists (multi-account).
///
/// bound: live -- live relationship rows (friend slots plus the strangers' request window); freed
/// when a friend is removed or a request is answered, expires or is forgotten (R1).
pub const MAX_RELATIONSHIP_PEERS_PER_DIRECTORY: u64 = 4 * MAX_RELATIONSHIP_PEERS_PER_ACCOUNT;
/// bound: live -- account documents held now (current core generation, notes, activity); a
/// rotation detaches old core generations (A3/A11).
pub const MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS: usize =
    hub_core::limits::ACCOUNT_DOCUMENTS_BESIDE_RELATIONSHIPS;
/// bound: history-pending:unowned -- L15 after M19: pruning (ADR 0065) bounds friend cycles and
/// requests by live state, but every frozen lane of a removed device generation keeps its
/// newest two epochs and pinned freeze head for life; no lane removes frozen lanes yet.
pub const MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT: u64 =
    MAX_RELATIONSHIP_PEERS_PER_ACCOUNT * MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT;
/// bound: history-pending:unowned -- L15 after M19: pruning (ADR 0065) bounds friend cycles and
/// requests by live state, but every frozen lane of a removed device generation keeps its
/// newest two epochs and pinned freeze head for life; no lane removes frozen lanes yet.
pub const MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY: u64 =
    MAX_RELATIONSHIP_PEERS_PER_DIRECTORY * MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT;
/// bound: history-pending:unowned -- L15 after M19: pruning (ADR 0065) bounds friend cycles and
/// requests by live state, but every frozen lane of a removed device generation keeps its
/// newest two epochs and pinned freeze head for life; no lane removes frozen lanes yet.
pub const MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT: u64 =
    MAX_RELATIONSHIP_PEERS_PER_ACCOUNT * MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT;
/// bound: history-pending:unowned -- L15 after M19: pruning (ADR 0065) bounds friend cycles and
/// requests by live state, but every frozen lane of a removed device generation keeps its
/// newest two epochs and pinned freeze head for life; no lane removes frozen lanes yet.
pub const MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY: u64 =
    MAX_RELATIONSHIP_PEERS_PER_DIRECTORY * MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipLaneSnapshot {
    pub local_account: AccountId,
    pub selector: RelationshipLaneSelector,
    /// Every held event of the lane, all its epochs.
    pub events: Vec<SignedRelationshipEvent>,
    /// One structural reduction per held lane epoch, by ascending epoch (ADR 0065).
    pub reductions: Vec<StoredRelationshipLaneReduction>,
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

    /// `local_account`'s durable publication gate count for `peer_account`: non-zero while a
    /// relationship publication for the pair is staged and its own view is not published.
    pub fn peer_publication_gate(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<u32, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        reservation::publication_gate_in_read(&read, local_account, peer_account)
    }

    pub fn append_verified_lane(
        &self,
        local_account: AccountId,
        verified: &RelationshipLaneReduction,
    ) -> Result<RelationshipAppendOutcome, RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let outcome = append_verified_lane_in_write(&write, local_account, verified, None)?;
        write.commit()?;
        Ok(outcome)
    }

    pub fn load_lane(
        &self,
        local_account: AccountId,
        selector: RelationshipLaneSelector,
    ) -> Result<Option<RelationshipLaneSnapshot>, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let index = read.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        let events = read.open_table(schema::RELATIONSHIP_EVENTS)?;
        let reductions = read.open_table(schema::RELATIONSHIP_LANE_REDUCTION)?;
        let lane = load_lane_from_tables(local_account, selector, 0, &index, &events, &reductions)?;
        if lane.reductions.is_empty() {
            return Ok(None);
        }
        Ok(Some(RelationshipLaneSnapshot {
            local_account,
            selector,
            events: lane.events.into_values().collect(),
            reductions: lane.reductions.into_values().collect(),
        }))
    }

    /// ADR 0065: the part of a lane its own device needs to write next, bounded whatever the
    /// lane's age: its newest epoch, the epoch before (the next proof's tail) and the closing
    /// event that opened that one. `None` for a lane with nothing stored.
    pub fn load_lane_recent(
        &self,
        local_account: AccountId,
        selector: RelationshipLaneSelector,
    ) -> Result<Option<RelationshipLaneSnapshot>, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let index = read.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        let events = read.open_table(schema::RELATIONSHIP_EVENTS)?;
        let reductions = read.open_table(schema::RELATIONSHIP_LANE_REDUCTION)?;
        let (start, end) = keys::epoch_lane_range(local_account, selector, 0);
        let Some(newest) = reductions
            .range(start.as_slice()..=end.as_slice())?
            .next_back()
            .transpose()?
            .map(|(key, _)| keys::decode_epoch_lane_key(key.value()))
            .transpose()?
            .map(|(_, _, epoch)| epoch)
        else {
            return Ok(None);
        };
        let from_epoch = newest.saturating_sub(2);
        let lane = load_lane_from_tables(
            local_account,
            selector,
            from_epoch,
            &index,
            &events,
            &reductions,
        )?;
        Ok(Some(RelationshipLaneSnapshot {
            local_account,
            selector,
            events: lane
                .events
                .into_values()
                .filter(|event| {
                    let body = &event.unsigned.id_body;
                    newest < 2 || body.lane_epoch() > from_epoch || body.closes_lane_epoch()
                })
                .collect(),
            reductions: lane.reductions.into_values().collect(),
        }))
    }

    pub fn load_event(
        &self,
        local_account: AccountId,
        event_id: RelationshipEventId,
    ) -> Result<Option<SignedRelationshipEvent>, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let events = read.open_table(schema::RELATIONSHIP_EVENTS)?;
        events
            .get(keys::event_key(local_account, event_id).as_slice())?
            .map(|value| decode_event(local_account, event_id, value.value()))
            .transpose()
    }

    /// Test seam: forgets one stored event while its account-view evidence stays, to exercise
    /// a standing acceptance whose event is missing here.
    #[cfg(feature = "test-support")]
    pub fn remove_event_for_test(
        &self,
        local_account: AccountId,
        event_id: RelationshipEventId,
    ) -> Result<(), RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        write
            .open_table(schema::RELATIONSHIP_EVENTS)?
            .remove(keys::event_key(local_account, event_id).as_slice())?;
        let directions = super::direction_usage::expected(
            &write.open_table(schema::RELATIONSHIP_EVENTS)?,
            &write.open_table(schema::RELATIONSHIP_REQUEST_NODES)?,
        )?;
        super::direction_usage::replace_all(&write, &directions)?;
        write.commit()?;
        Ok(())
    }

    pub fn usage(
        &self,
        local_account: AccountId,
    ) -> Result<RelationshipUsageSnapshot, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let usage = read
            .open_table(schema::RELATIONSHIP_USAGE)?
            .get(local_account.as_bytes().as_slice())?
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
    append_verified_lane_in_write_inner(write, local_account, verified, admission, true)
}

/// Test-support fixture building: the same verified append without the growth-rate gate, so a
/// store can hold thousands of real signed relationship records without one growth proof each.
#[cfg(any(test, feature = "test-support"))]
pub(super) fn append_verified_lane_in_write_for_fixture(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    verified: &RelationshipLaneReduction,
) -> Result<RelationshipAppendOutcome, RelationshipStoreError> {
    append_verified_lane_in_write_inner(write, local_account, verified, None, false)
}

fn append_verified_lane_in_write_inner(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    verified: &RelationshipLaneReduction,
    admission: Option<&super::admission::CheckedRelationshipGrowthAdmission>,
    enforce_growth: bool,
) -> Result<RelationshipAppendOutcome, RelationshipStoreError> {
    let selector = verified.selector();
    let (descriptor, document_id) = relationship_document(local_account, selector)?;
    if enforce_growth {
        super::admission::require_growth_in_write(
            write,
            local_account,
            descriptor.peer_account,
            Some(selector),
            admission,
        )?;
    }
    let provided = prepare_verified_events(selector, verified.verified_events())?;

    let existing = {
        let index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        let events = write.open_table(schema::RELATIONSHIP_EVENTS)?;
        let reductions = write.open_table(schema::RELATIONSHIP_LANE_REDUCTION)?;
        // Only the epochs the carrier holds: the rest of the lane stays as stored, unread.
        let from_epoch = provided
            .events
            .values()
            .map(|event| event.unsigned.id_body.lane_epoch())
            .min()
            .unwrap_or(0);
        load_lane_from_tables(
            local_account,
            selector,
            from_epoch,
            &index,
            &events,
            &reductions,
        )?
    };
    // ADR 0065: the stored unit is one lane epoch. The carrier's newest epoch must hold every
    // event of that epoch held here, as a lane carrier always did. An older epoch in it is only
    // the anchor (the closing event that epoch's successor names), which joins what is held of
    // its epoch: a holder that missed the end of an epoch still keeps the closing event.
    let provided_epochs = by_epoch(&provided.events);
    let existing_epochs = by_epoch(&existing.events);
    let top = provided_epochs.keys().next_back().copied();
    let mut persisted = Vec::new();
    let mut new_ids = Vec::new();
    for (epoch, events) in &provided_epochs {
        let held = existing_epochs.get(epoch);
        for (event_id, event) in events {
            if existing
                .events
                .get(event_id)
                .is_some_and(|existing| existing != *event)
            {
                return Err(RelationshipStoreError::StaleLaneReduction);
            }
        }
        let added: Vec<_> = events
            .keys()
            .filter(|event_id| !existing.events.contains_key(event_id))
            .copied()
            .copied()
            .collect();
        if Some(*epoch) == top
            && held.is_some_and(|held| held.keys().any(|event_id| !events.contains_key(event_id)))
        {
            return Err(RelationshipStoreError::StaleLaneReduction);
        }
        if added.is_empty() {
            continue;
        }
        let epoch_events: BTreeMap<_, _> = held
            .into_iter()
            .flatten()
            .chain(events.iter())
            .map(|(event_id, event)| (**event_id, (*event).clone()))
            .collect();
        persisted.push((
            *epoch,
            reduction::reduce(selector, *epoch, &epoch_events)?.persisted(
                local_account,
                selector,
                &epoch_events,
            )?,
        ));
        new_ids.extend(added);
    }
    let new_bytes = new_ids.iter().try_fold(0_u64, |total, event_id| {
        total
            .checked_add(super::codec::stored_event_bytes(
                &provided.encoded[event_id],
            )?)
            .ok_or(RelationshipStoreError::EventByteQuotaExceeded)
    })?;

    super::direction_usage::add_events(
        write,
        local_account,
        descriptor.peer_account,
        selector.event_account,
        new_ids.len() as u64,
        new_bytes,
    )?;

    let mut account_usage = read_account_usage(write, local_account)?;
    let mut directory_usage = read_directory_usage(write)?;
    let reservation_key = keys::reservation_key(local_account, document_id);
    let created_peer_reservation = {
        let reservations = write.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
        match reservations.get(reservation_key.as_slice())? {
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
        let documents = write.open_table(schema::DOCUMENTS)?;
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
        let mut events = write.open_table(schema::RELATIONSHIP_EVENTS)?;
        let mut index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        for event_id in &new_ids {
            let event = &provided.events[event_id];
            let event_key = keys::event_key(local_account, *event_id);
            if events.get(event_key.as_slice())?.is_some() {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship event exists without its lane index",
                ));
            }
            events.insert(event_key.as_slice(), provided.encoded[event_id].as_slice())?;
            let index_key = keys::lane_index_key(
                local_account,
                selector,
                event.unsigned.id_body.lane_epoch(),
                event.unsigned.id_body.lane_seq,
                *event_id,
            );
            index.insert(index_key.as_slice(), &[][..])?;
        }
    }
    {
        let mut reductions = write.open_table(schema::RELATIONSHIP_LANE_REDUCTION)?;
        for (epoch, persisted) in &persisted {
            reductions.insert(
                keys::epoch_lane_key(local_account, selector, *epoch).as_slice(),
                encode_reduction(persisted)?.as_slice(),
            )?;
        }
    }
    if !new_ids.is_empty() && selector.event_account == local_account {
        // Never brick: this account's own lane event (an accept, a decline, a removal) answers
        // the pair's pending request, so its arrival row leaves the window in the same write;
        // a window full of answered pairs' rows would refuse every new request. A stranger's
        // own events never take its request out of the window: expiry and eviction must still
        // reach it while it is open.
        super::retirement::remove_inbound_order_in_write(
            write,
            local_account,
            descriptor.peer_account,
        )?;
    }
    if created_peer_reservation {
        let reservation =
            RelationshipPeerReservation::reserved(local_account, document_id, descriptor.clone());
        write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .insert(
                reservation_key.as_slice(),
                reservation::encode(&reservation)?.as_slice(),
            )?;
    }
    persist_peer_usage(
        write,
        &account_usage,
        &directory_usage,
        descriptor.peer_account,
    )?;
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
    let mut by_id = BTreeMap::new();
    let mut encoded = BTreeMap::new();
    for event in events {
        let event_id = event.unsigned.event_id;
        if by_id.insert(event_id, event.clone()).is_some() {
            return Err(RelationshipStoreError::InvalidVerifiedEvent);
        }
        encoded.insert(event_id, encode_event(event)?);
    }
    for (epoch, events) in by_epoch(&by_id) {
        let events: BTreeMap<_, _> = events
            .into_iter()
            .map(|(event_id, event)| (*event_id, event.clone()))
            .collect();
        reduction::reduce(selector, epoch, &events)?;
    }
    Ok(PreparedEvents {
        events: by_id,
        encoded,
    })
}

/// `events` grouped by lane epoch (ADR 0065).
pub(super) fn by_epoch(
    events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> BTreeMap<u32, BTreeMap<&RelationshipEventId, &SignedRelationshipEvent>> {
    let mut epochs = BTreeMap::<u32, BTreeMap<_, _>>::new();
    for (event_id, event) in events {
        epochs
            .entry(event.unsigned.id_body.lane_epoch())
            .or_default()
            .insert(event_id, event);
    }
    epochs
}

struct LoadedLane {
    events: BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    reductions: BTreeMap<u32, StoredRelationshipLaneReduction>,
}

fn load_lane_from_tables<I, E, R>(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
    from_epoch: u32,
    index: &I,
    event_table: &E,
    reduction_table: &R,
) -> Result<LoadedLane, RelationshipStoreError>
where
    I: ReadableTable<&'static [u8], &'static [u8]>,
    E: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    let (start, end) = keys::lane_range(local_account, selector, from_epoch);
    let mut events = BTreeMap::new();
    let mut epochs = BTreeMap::<u32, BTreeMap<RelationshipEventId, SignedRelationshipEvent>>::new();
    for entry in index.range(start.as_slice()..=end.as_slice())? {
        let (key, marker) = entry?;
        if !marker.value().is_empty() {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index marker is not empty",
            ));
        }
        let (stored_local, stored_selector, lane_epoch, lane_seq, event_id) =
            keys::decode_lane_index_key(key.value())?;
        if stored_local != local_account || stored_selector != selector {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index range contains a wrong selector",
            ));
        }
        let event_key = keys::event_key(local_account, event_id);
        let event =
            event_table
                .get(event_key.as_slice())?
                .ok_or(RelationshipStoreError::Corrupt(
                    "relationship lane index references a missing event",
                ))?;
        let event = decode_event(local_account, event_id, event.value())?;
        let epoch = epochs.entry(lane_epoch).or_default();
        if event.unsigned.id_body.lane_position() != (lane_epoch, lane_seq)
            || epoch.insert(event_id, event.clone()).is_some()
            || epoch.len() > hub_core::limits::RELATIONSHIP_LANE_EVENTS
            || events.insert(event_id, event).is_some()
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index is conflicting or exceeds quota",
            ));
        }
    }
    let (start, end) = keys::epoch_lane_range(local_account, selector, from_epoch);
    let mut reductions = BTreeMap::new();
    for entry in reduction_table.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
        let (stored_local, stored_selector, epoch) = keys::decode_epoch_lane_key(key.value())?;
        let Some(epoch_events) = epochs.get(&epoch) else {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane reduction presence mismatches event set",
            ));
        };
        let persisted = decode_reduction(value.value())?;
        let expected = reduction::reduce(selector, epoch, epoch_events)?.persisted(
            local_account,
            selector,
            epoch_events,
        )?;
        if stored_local != local_account || stored_selector != selector || persisted != expected {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane reduction cache mismatches event set",
            ));
        }
        reductions.insert(epoch, persisted);
    }
    if reductions.len() != epochs.len() {
        return Err(RelationshipStoreError::Corrupt(
            "relationship lane reduction presence mismatches event set",
        ));
    }
    Ok(LoadedLane { events, reductions })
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
        for entry in index.range(start.as_slice()..=end.as_slice())? {
            let (key, marker) = entry?;
            if !marker.value().is_empty() {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship lane index marker is not empty",
                ));
            }
            let (_, _, _, _, event_id) = keys::decode_lane_index_key(key.value())?;
            if !ids.insert(event_id) {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship document indexes one event more than once",
                ));
            }
            let event_key = keys::event_key(local_account, event_id);
            let value =
                events
                    .get(event_key.as_slice())?
                    .ok_or(RelationshipStoreError::Corrupt(
                        "relationship document index references a missing event",
                    ))?;
            bytes = bytes
                .checked_add(super::codec::stored_event_bytes(value.value())?)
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

pub(crate) fn read_account_usage(
    write: &redb::WriteTransaction,
    local_account: AccountId,
) -> Result<repository_usage::RelationshipUsage, RelationshipStoreError> {
    let usage = write
        .open_table(schema::RELATIONSHIP_USAGE)?
        .get(local_account.as_bytes().as_slice())?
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
    let table = write.open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)?;
    let value = table
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())?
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
    }
    Ok(())
}

/// Gives back the event count and bytes of records a restarted stranger-pair document dropped.
pub(super) fn release_usage(
    account: &mut repository_usage::RelationshipUsage,
    directory: &mut repository_usage::RelationshipDirectoryUsage,
    event_count: u64,
    event_bytes: u64,
) -> Result<(), RelationshipStoreError> {
    let corrupt = || RelationshipStoreError::Corrupt("released relationship usage exceeds usage");
    account.event_count = account
        .event_count
        .checked_sub(event_count)
        .ok_or_else(corrupt)?;
    directory.event_count = directory
        .event_count
        .checked_sub(event_count)
        .ok_or_else(corrupt)?;
    account.event_bytes = account
        .event_bytes
        .checked_sub(event_bytes)
        .ok_or_else(corrupt)?;
    directory.event_bytes = directory
        .event_bytes
        .checked_sub(event_bytes)
        .ok_or_else(corrupt)?;
    Ok(())
}

/// Gives back one forgotten peer reservation (R1/R2: a stranger's unanswered pair), with its
/// materialized document when it had one.
pub(super) fn release_reservation(
    account: &mut repository_usage::RelationshipUsage,
    directory: &mut repository_usage::RelationshipDirectoryUsage,
    materialized: bool,
) -> Result<(), RelationshipStoreError> {
    let corrupt = || RelationshipStoreError::Corrupt("released reservation exceeds usage");
    account.peer_reservation_count = account
        .peer_reservation_count
        .checked_sub(1)
        .ok_or_else(corrupt)?;
    directory.peer_reservation_count = directory
        .peer_reservation_count
        .checked_sub(1)
        .ok_or_else(corrupt)?;
    account.peer_reservation_bytes = account
        .peer_reservation_bytes
        .checked_sub(reservation::RESERVATION_QUOTA_BYTES)
        .ok_or_else(corrupt)?;
    directory.peer_reservation_bytes = directory
        .peer_reservation_bytes
        .checked_sub(reservation::RESERVATION_QUOTA_BYTES)
        .ok_or_else(corrupt)?;
    if materialized {
        account.materialized_document_count = account
            .materialized_document_count
            .checked_sub(1)
            .ok_or_else(corrupt)?;
        directory.materialized_document_count = directory
            .materialized_document_count
            .checked_sub(1)
            .ok_or_else(corrupt)?;
    }
    Ok(())
}

/// Writes the account and directory usage. The caller names the view touch the write makes:
/// [`persist_peer_usage`] for one pair's evidence, [`persist_account_usage`] for the account's
/// own. The reservations, publications and staging the view reads move together with the usage.
pub(crate) fn persist_usage(
    write: &redb::WriteTransaction,
    account: &repository_usage::RelationshipUsage,
    directory: &repository_usage::RelationshipDirectoryUsage,
) -> Result<(), RelationshipStoreError> {
    write.open_table(schema::RELATIONSHIP_USAGE)?.insert(
        account.local_account.as_bytes().as_slice(),
        repository_usage::encode_relationship_usage(account)?.as_slice(),
    )?;
    write
        .open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)?
        .insert(
            repository_usage::DIRECTORY_USAGE_KEY.as_slice(),
            repository_usage::encode_relationship_directory_usage(directory)?.as_slice(),
        )?;
    Ok(())
}

/// [`persist_usage`] for one relationship peer's evidence (P-2).
pub(crate) fn persist_peer_usage(
    write: &redb::WriteTransaction,
    account: &repository_usage::RelationshipUsage,
    directory: &repository_usage::RelationshipDirectoryUsage,
    peer_account: AccountId,
) -> Result<(), RelationshipStoreError> {
    persist_usage(write, account, directory)?;
    crate::account_evidence::touch_peer_in_write(write, account.local_account, peer_account)?;
    Ok(())
}

/// [`persist_usage`] for the account's own evidence (P-2).
pub(crate) fn persist_account_usage(
    write: &redb::WriteTransaction,
    account: &repository_usage::RelationshipUsage,
    directory: &repository_usage::RelationshipDirectoryUsage,
) -> Result<(), RelationshipStoreError> {
    persist_usage(write, account, directory)?;
    crate::account_evidence::touch_account_in_write(write, account.local_account)?;
    Ok(())
}
