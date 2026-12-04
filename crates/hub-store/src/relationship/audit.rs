use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::decode_canonical_body,
    governance::DeviceRevokedWithLanesPayload,
    ids::{AccountId, DocumentId, RelationshipEventId},
    relationship::SignedRelationshipEvent,
    relationship_publication::RelationshipDocumentRecordKind,
    relationship_smt::RelationshipLaneFreezeOpening,
    wire::GovernanceActionKind,
};
use hub_viewbase::{
    RelationshipDocumentBaseline, RelationshipLaneSelector,
    prepare_relationship_document_publication,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{
    StoreError,
    documents::{account_document_count, relationship_document_inventory},
    repository_usage, schema,
};

use super::{
    RelationshipStoreError,
    codec::{decode_event, decode_reduction},
    keys, reduction,
    repository::{
        MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT, MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY,
        MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT, MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT,
        MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY, MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT,
        MAX_RELATIONSHIP_PEERS_PER_ACCOUNT, MAX_RELATIONSHIP_PEERS_PER_DIRECTORY,
        relationship_document,
    },
    reservation::{self, RESERVATION_QUOTA_BYTES},
};

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    audit_inner(database).map_err(audit_error)
}

#[cfg(any(test, feature = "test-support"))]
impl crate::Store {
    /// The relationship audit now; the deferred startup checks run once per open.
    pub fn audit_relationships_for_tests(&self) -> Result<(), StoreError> {
        audit(&self.database())
    }
}

// Preserve named checks in the health finding that the app logs. Every fallback is static:
// nested document errors may contain untrusted record keys, so never format their values.
pub(super) fn audit_error(error: RelationshipStoreError) -> StoreError {
    StoreError::Corrupt(match error {
        RelationshipStoreError::Store(error) => return error,
        RelationshipStoreError::Corrupt(reason) => reason,
        RelationshipStoreError::Inbox(_) => "relationship audit inbox evidence check failed",
        RelationshipStoreError::Document(_) => "relationship audit document storage check failed",
        RelationshipStoreError::Governance(_) => {
            "relationship audit governance evidence check failed"
        }
        RelationshipStoreError::PairingBootstrap(_) => {
            "relationship audit pairing bootstrap check failed"
        }
        RelationshipStoreError::ViewDocument(_) => {
            "relationship audit Automerge validation check failed"
        }
        RelationshipStoreError::RetiredStorageQuota => {
            "retired relationship storage is full; compaction is not available"
        }
        RelationshipStoreError::SnapshotSizeQuota => {
            "relationship snapshot growth exceeds the encoded admission budget"
        }
        RelationshipStoreError::RetirementCasConflict => {
            "relationship retirement or admission evidence changed"
        }
        RelationshipStoreError::PeerGovernanceUnavailable => {
            "peer-governance evidence could not be committed"
        }
        RelationshipStoreError::EmptyLane => "relationship lane contains no verified events",
        RelationshipStoreError::InvalidVerifiedEvent => {
            "relationship reducer capability contains an invalid event"
        }
        RelationshipStoreError::LocalAccountOutsideSelector => {
            "local account is outside the relationship selector"
        }
        RelationshipStoreError::MissingPeerReservation => {
            "relationship requires an existing peer reservation"
        }
        RelationshipStoreError::PublicationGateOverflow => {
            "relationship publication gate count exhausted"
        }
        RelationshipStoreError::InvalidStagingAuthority => {
            "relationship staging does not match verified lane authority"
        }
        RelationshipStoreError::StagingPacketMismatch => {
            "relationship staging selectors do not match the received packet"
        }
        RelationshipStoreError::PublicationConflict => {
            "relationship publication marker conflicts with persisted packet evidence"
        }
        RelationshipStoreError::PublicationQuotaExceeded => {
            "relationship active publication quota exceeded"
        }
        RelationshipStoreError::StagingQuotaExceeded => "relationship staging quota exceeded",
        RelationshipStoreError::EventPublicationQuotaExceeded => {
            "relationship event publication quota exceeded"
        }
        RelationshipStoreError::InvalidDocumentPublication => {
            "relationship document publication is invalid"
        }
        RelationshipStoreError::SyncedDocumentRejected(check) => check,
        RelationshipStoreError::PublicationCasConflict => {
            "relationship publication candidate changed"
        }
        RelationshipStoreError::PeerHeld => "relationship peer is held",
        RelationshipStoreError::InvalidPageRequest => {
            "relationship publication page request is invalid"
        }
        RelationshipStoreError::StaleLaneReduction => {
            "relationship lane reduction omits or changes persisted evidence"
        }
        RelationshipStoreError::DocumentQuotaExceeded => {
            "relationship document event quota exceeded"
        }
        RelationshipStoreError::EventCountQuotaExceeded => {
            "relationship account or directory event count quota exceeded"
        }
        RelationshipStoreError::EventByteQuotaExceeded => {
            "relationship account or directory event byte quota exceeded"
        }
        RelationshipStoreError::PeerQuotaExceeded => "relationship peer reservation quota exceeded",
        RelationshipStoreError::AccountDocumentReserveUnavailable => {
            "account document reserve for relationships is unavailable"
        }
        RelationshipStoreError::PairingCatalogMismatch => {
            "pairing catalog conflicts with durable relationship reservations"
        }
    })
}

fn audit_inner(database: &redb::Database) -> Result<(), RelationshipStoreError> {
    let read = database.begin_read()?;
    let events_table = read.open_table(schema::RELATIONSHIP_EVENTS)?;
    let request_table = read.open_table(schema::RELATIONSHIP_REQUEST_NODES)?;
    let index_table = read.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
    let reduction_table = read.open_table(schema::RELATIONSHIP_LANE_REDUCTION)?;
    let reservation_table = read.open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?;
    let usage_table = read.open_table(schema::RELATIONSHIP_USAGE)?;
    let mut checkpoint_freezes = CheckpointFreezeIndex::new();

    if events_table
        .len()?
        .checked_add(request_table.len()?)
        .is_none_or(|count| count > MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY)
        || index_table.len()? > MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY
        || reservation_table.len()?
            > MAX_RELATIONSHIP_PEERS_PER_DIRECTORY
                + super::retirement::MAX_RETIRED_RELATIONSHIP_PEERS as u64
        || reduction_table.len()? > MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY
        || usage_table.len()?
            > MAX_RELATIONSHIP_PEERS_PER_DIRECTORY
                + super::retirement::MAX_RETIRED_RELATIONSHIP_PEERS as u64
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship directory row quota exceeded",
        ));
    }

    let mut account_usage = BTreeMap::<AccountId, repository_usage::RelationshipUsage>::new();
    let mut document_usage = BTreeMap::<(AccountId, DocumentId), (u64, u64)>::new();
    let mut document_events = BTreeMap::<
        (AccountId, DocumentId),
        BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    >::new();
    let mut event_documents = BTreeSet::new();
    let mut directory_event_count = 0_u64;
    let mut directory_event_bytes = 0_u64;

    for entry in events_table.iter()? {
        let (key, value) = entry?;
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
        if document_events
            .entry((local_account, document_id))
            .or_default()
            .insert(event_id, event.clone())
            .is_some()
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship document contains a duplicate event row",
            ));
        }
        let index_key = keys::lane_index_key(
            local_account,
            selector,
            body.lane_epoch(),
            body.lane_seq,
            event_id,
        );
        let marker =
            index_table
                .get(index_key.as_slice())?
                .ok_or(RelationshipStoreError::Corrupt(
                    "relationship event is missing its lane index",
                ))?;
        if !marker.value().is_empty() {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index marker is not empty",
            ));
        }
        let bytes = super::codec::stored_event_bytes(value.value())?;
        directory_event_count = directory_event_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
        directory_event_bytes = directory_event_bytes
            .checked_add(bytes)
            .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?;
        let usage = account_usage
            .entry(local_account)
            .or_insert_with(|| repository_usage::RelationshipUsage::zero(local_account));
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

    {
        let directions = read.open_table(schema::RELATIONSHIP_DIRECTION_USAGE)?;
        if super::direction_usage::stored(&directions)?
            != super::direction_usage::expected(&events_table, &request_table)?
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship direction usage mismatches records",
            ));
        }
    }
    if events_table.len()? != index_table.len()? {
        return Err(RelationshipStoreError::Corrupt(
            "relationship lane index count mismatches events",
        ));
    }
    let mut current_lane: Option<(
        AccountId,
        RelationshipLaneSelector,
        u32,
        BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    )> = None;
    let mut lane_count = 0_u64;
    for entry in index_table.iter()? {
        let (key, marker) = entry?;
        if !marker.value().is_empty() {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index marker is not empty",
            ));
        }
        let decoded = keys::decode_lane_index_key(key.value())?;
        let event_key = keys::event_key(decoded.0, decoded.4);
        let event =
            events_table
                .get(event_key.as_slice())?
                .ok_or(RelationshipStoreError::Corrupt(
                    "relationship lane index references a missing event",
                ))?;
        let event = decode_event(decoded.0, decoded.4, event.value())?;
        let body = &event.unsigned.id_body;
        if decoded.1.event_account != body.account_id
            || decoded.1.peer_account != body.peer_account
            || decoded.1.device_id != body.author_device_id
            || decoded.1.device_generation != body.author_device_generation
            || (decoded.2, decoded.3) != body.lane_position()
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane index selectors mismatch event",
            ));
        }
        let lane_identity = (decoded.0, decoded.1, decoded.2);
        if current_lane
            .as_ref()
            .is_some_and(|(local, selector, epoch, _)| (*local, *selector, *epoch) != lane_identity)
        {
            let (local, selector, epoch, events) = current_lane.take().expect("lane exists");
            verify_lane_reduction(local, selector, epoch, &events, &reduction_table)?;
            lane_count = lane_count
                .checked_add(1)
                .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
        }
        let lane =
            current_lane.get_or_insert_with(|| (decoded.0, decoded.1, decoded.2, BTreeMap::new()));
        if lane.3.insert(decoded.4, event).is_some() {
            return Err(RelationshipStoreError::Corrupt(
                "relationship lane contains a duplicate event",
            ));
        }
    }
    if let Some((local, selector, epoch, events)) = current_lane {
        verify_lane_reduction(local, selector, epoch, &events, &reduction_table)?;
        lane_count = lane_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
    }
    if reduction_table.len()? != lane_count {
        return Err(RelationshipStoreError::Corrupt(
            "relationship reduction count mismatches lanes",
        ));
    }

    let mut reservations = BTreeMap::new();
    for entry in reservation_table.iter()? {
        let (key, value) = entry?;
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
            .or_insert_with(|| repository_usage::RelationshipUsage::zero(local_account));
        add_expected_reservation_usage(usage)?;
    }
    let reservation_keys = reservations.keys().copied().collect::<BTreeSet<_>>();
    let mut retired_counts = BTreeMap::<AccountId, u64>::new();
    for ((account, _), reservation) in &reservations {
        if reservation.is_retired() {
            *retired_counts.entry(*account).or_default() += 1;
        }
    }
    let directory_retired: u64 = retired_counts.values().sum();
    for (account, usage) in &account_usage {
        let retired = retired_counts.get(account).copied().unwrap_or(0);
        if retired > super::retirement::MAX_RETIRED_RELATIONSHIP_PEERS as u64
            || super::retirement::retired_count_in_read(&read, *account)? != retired
            || u64::from(usage.peer_reservation_count)
                .checked_sub(retired)
                .is_none_or(|live| live > MAX_RELATIONSHIP_PEERS_PER_ACCOUNT)
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship live/retired counts mismatch",
            ));
        }
    }
    super::retirement::audit_metadata(&read, &reservations, directory_retired)?;
    if directory_retired > super::retirement::MAX_RETIRED_RELATIONSHIP_PEERS as u64
        || (reservation_keys.len() as u64)
            .checked_sub(directory_retired)
            .is_none_or(|live| live > MAX_RELATIONSHIP_PEERS_PER_DIRECTORY)
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship reservation quota exceeded",
        ));
    }
    let documents = read.open_table(schema::DOCUMENTS)?;
    let relationship_documents = relationship_document_inventory(&read)?;
    let mut request_count = 0_u64;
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
        let validated = prepare_relationship_document_publication(
            document.descriptor.id_body.clone(),
            Some(RelationshipDocumentBaseline {
                revision: document.revision,
                heads: &document.heads,
                bytes: &document.bytes,
            }),
            &[],
        )
        .map_err(|_| {
            RelationshipStoreError::Corrupt("relationship Automerge document is invalid")
        })?;
        let metrics = validated.previous_metrics();
        let mut automerge_events = BTreeMap::new();
        for record in validated.records() {
            if record.record_kind == RelationshipDocumentRecordKind::FREEZE_OPENING {
                let opening =
                    decode_canonical_body::<RelationshipLaneFreezeOpening>(record.value.as_slice())
                        .map_err(|_| {
                            RelationshipStoreError::Corrupt(
                                "relationship Automerge freeze record is invalid",
                            )
                        })?;
                validate_freeze_governance(
                    &read,
                    &mut checkpoint_freezes,
                    *local_account,
                    document,
                    &opening,
                )?;
                continue;
            }
            if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
                continue;
            }
            let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())
                .map_err(|_| {
                RelationshipStoreError::Corrupt("relationship Automerge event record is invalid")
            })?;
            if automerge_events
                .insert(event.unsigned.event_id, event)
                .is_some()
            {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship Automerge document duplicates an event",
                ));
            }
        }
        if document_events
            .get(&(*local_account, *document_id))
            .cloned()
            .unwrap_or_default()
            != automerge_events
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship document events mismatch durable event rows",
            ));
        }
        let expected_lane_events = document_usage
            .get(&(*local_account, *document_id))
            .copied()
            .unwrap_or_default();
        let nodes = super::request_nodes::usage(validated.records())?;
        if nodes.count != 0 {
            event_documents.insert((*local_account, *document_id));
        }
        let expected_requests = validated
            .records()
            .iter()
            .filter(|record| record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST)
            .cloned()
            .collect::<Vec<_>>();
        if super::request_nodes::rows::records(
            *local_account,
            document.descriptor.id_body.peer_account,
            &request_table,
        )? != expected_requests
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship document request rows mismatch",
            ));
        }
        request_count = request_count
            .checked_add(nodes.count)
            .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
        let expected_events = (
            expected_lane_events
                .0
                .checked_add(nodes.count)
                .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?,
            expected_lane_events
                .1
                .checked_add(nodes.bytes)
                .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?,
        );
        if (
            u64::try_from(metrics.event_count)
                .map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?,
            u64::try_from(metrics.event_bytes)
                .map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?,
        ) != expected_events
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship document events mismatch durable event rows",
            ));
        }
        let usage = account_usage
            .entry(*local_account)
            .or_insert_with(|| repository_usage::RelationshipUsage::zero(*local_account));
        usage.event_count = usage
            .event_count
            .checked_add(nodes.count)
            .filter(|count| *count <= MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT)
            .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
        usage.event_bytes = usage
            .event_bytes
            .checked_add(nodes.bytes)
            .filter(|bytes| *bytes <= MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT)
            .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?;
        directory_event_count = directory_event_count
            .checked_add(nodes.count)
            .filter(|count| *count <= MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY)
            .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
        directory_event_bytes = directory_event_bytes
            .checked_add(nodes.bytes)
            .filter(|bytes| *bytes <= MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY)
            .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?;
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
        usage.record_count = usage
            .record_count
            .checked_add(
                u64::try_from(metrics.change_count)
                    .map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?,
            )
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    }
    if request_count != request_table.len()? {
        return Err(RelationshipStoreError::Corrupt(
            "orphan relationship request row",
        ));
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
        if account_document_count(local_account, &documents)?
            > super::repository::MAX_ACCOUNT_DOCUMENTS_WITH_RELATIONSHIPS
        {
            return Err(RelationshipStoreError::Corrupt(
                "relationship account document reserve is unavailable",
            ));
        }
    }

    let mut expected_directory = repository_usage::RelationshipDirectoryUsage::default();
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
    expected_directory.record_count = account_usage.values().try_fold(0_u64, |total, usage| {
        total
            .checked_add(usage.record_count)
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)
    })?;
    let publication_documents = super::publication::audit_publications(
        &read,
        &reservations,
        &mut account_usage,
        &mut expected_directory,
    )?;
    let catalog_reservations = crate::pairing_catch_up::relationship_catalog_in_read(&read)
        .map_err(|_| {
            RelationshipStoreError::Corrupt("pairing catalog reservation evidence is invalid")
        })?;
    for (key, descriptor) in &catalog_reservations {
        if reservations
            .get(key)
            .is_some_and(|reservation| reservation.descriptor != *descriptor)
        {
            return Err(RelationshipStoreError::Corrupt(
                "pairing catalog relationship descriptor mismatches reservation",
            ));
        }
    }
    let catalog_documents = catalog_reservations
        .keys()
        .copied()
        .collect::<BTreeSet<_>>();
    // R-SYNC-6: account sync reserves a sibling catalog's relationships before their
    // documents arrive, and a failed or interrupted document sync leaves the reservation
    // unmaterialized. Such a row names no signed evidence yet; its descriptor, quotas and
    // gates are still checked, and a materialized one still needs its document.
    let pending_documents = reservations
        .iter()
        .filter(|(_, reservation)| !reservation.is_materialized())
        .map(|(key, _)| *key)
        .collect::<BTreeSet<_>>();
    let expected_reservations = event_documents
        .union(&publication_documents)
        .copied()
        .collect::<BTreeSet<_>>()
        .union(&catalog_documents)
        .copied()
        .collect::<BTreeSet<_>>()
        .union(&pending_documents)
        .copied()
        .collect::<BTreeSet<_>>();
    if reservation_keys != expected_reservations {
        return Err(RelationshipStoreError::Corrupt(
            "relationship reservation set mismatches event/publication/catalog documents",
        ));
    }

    let mut observed_usage = BTreeMap::new();
    for entry in usage_table.iter()? {
        let (key, value) = entry?;
        if key.value().len() != AccountId::BYTE_LEN {
            return Err(RelationshipStoreError::Corrupt(
                "relationship usage key length is invalid",
            ));
        }
        let local_account = AccountId::from_bytes(key.value().try_into().expect("usage account"));
        let usage = repository_usage::decode_relationship_usage(value.value())?;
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

    let directory_table = read.open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)?;
    if directory_table.len()? != 1 {
        return Err(RelationshipStoreError::Corrupt(
            "relationship directory usage row count is invalid",
        ));
    }
    let persisted_directory = directory_table
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())?
        .ok_or(RelationshipStoreError::Corrupt(
            "relationship directory usage is missing",
        ))?;
    let persisted_directory =
        repository_usage::decode_relationship_directory_usage(persisted_directory.value())?;
    if persisted_directory != expected_directory {
        return Err(RelationshipStoreError::Corrupt(
            "relationship directory usage mismatches rows",
        ));
    }
    Ok(())
}

#[derive(Clone)]
struct CheckedFreeze {
    device_id: hub_core::ids::DeviceId,
    device_generation: u32,
    relationship_lane_map_root: hub_core::wire::SparseMerkleRoot,
}

/// Every removal the stored governance checkpoints of a local account and a peer state, by
/// removal id: each pair's checkpoints are decoded once per audit, not once per freeze opening.
type CheckpointFreezeIndex = BTreeMap<
    (AccountId, AccountId),
    BTreeMap<hub_core::ids::GovernanceOpId, (AccountId, CheckedFreeze)>,
>;

/// The removal `removal` as a stored governance checkpoint of the local or the peer account
/// states it, once its own operation was pruned below that checkpoint.
fn checkpointed_freeze(
    read: &redb::ReadTransaction,
    index: &mut CheckpointFreezeIndex,
    local_account: AccountId,
    peer_account: AccountId,
    removal: hub_core::ids::GovernanceOpId,
) -> Result<Option<(AccountId, CheckedFreeze)>, RelationshipStoreError> {
    if let std::collections::btree_map::Entry::Vacant(entry) =
        index.entry((local_account, peer_account))
    {
        entry.insert(checkpoint_freezes(read, local_account, peer_account)?);
    }
    Ok(index
        .get(&(local_account, peer_account))
        .and_then(|freezes| freezes.get(&removal))
        .cloned())
}

/// The removals the stored checkpoints of `local_account` and `peer_account` state; the
/// local account's checkpoints first, so its statement of a removal wins.
fn checkpoint_freezes(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<
    BTreeMap<hub_core::ids::GovernanceOpId, (AccountId, CheckedFreeze)>,
    RelationshipStoreError,
> {
    let local = crate::governance::snapshot_in_read(read, local_account)
        .map_err(|_| RelationshipStoreError::Corrupt("local freeze governance is invalid"))?
        .operations;
    let peer = crate::peer_governance::pair_snapshot_in_read(read, local_account, peer_account)
        .map_err(|_| RelationshipStoreError::Corrupt("peer freeze governance is invalid"))?
        .map(|snapshot| snapshot.operations)
        .unwrap_or_default();
    let mut freezes = BTreeMap::new();
    for envelope in local.iter().chain(peer.iter()) {
        let body = &envelope.unsigned.id_body;
        if body.action_kind != GovernanceActionKind::CHECKPOINT {
            continue;
        }
        let Ok(payload) = decode_canonical_body::<hub_core::governance::GovernanceCheckpointPayload>(
            body.action_payload.as_slice(),
        ) else {
            continue;
        };
        for device in payload.devices.as_slice() {
            for (index, generation) in device.generations.as_slice().iter().enumerate() {
                let device_generation = u32::try_from(index + 1).map_err(|_| {
                    RelationshipStoreError::Corrupt("checkpoint generation overflows")
                })?;
                for freeze in generation
                    .freezes
                    .as_slice()
                    .iter()
                    .chain(generation.restatements.as_slice().iter().map(|r| &r.freeze))
                {
                    freezes.entry(freeze.governance_op_id).or_insert_with(|| {
                        (
                            body.account_id,
                            CheckedFreeze {
                                device_id: device.device_id,
                                device_generation,
                                relationship_lane_map_root: freeze.relationship_lane_map_root,
                            },
                        )
                    });
                }
            }
        }
    }
    Ok(freezes)
}

fn validate_freeze_governance(
    read: &redb::ReadTransaction,
    checkpoint_freezes: &mut CheckpointFreezeIndex,
    local_account: AccountId,
    document: &crate::documents::RelationshipDocumentAuditSummary,
    opening: &RelationshipLaneFreezeOpening,
) -> Result<(), RelationshipStoreError> {
    let event_account = opening.lane_head.account_id;
    let peer_account = document.descriptor.id_body.peer_account;
    if event_account != local_account && event_account != peer_account {
        return Err(RelationshipStoreError::Corrupt(
            "relationship freeze account is outside document pair",
        ));
    }
    let local = crate::governance::get_operation_in_read(
        read,
        local_account,
        opening.revoke_governance_op_id,
    )
    .map_err(|_| RelationshipStoreError::Corrupt("local freeze governance is invalid"))?;
    let envelope = if let Some(local) = local {
        Some(local)
    } else {
        crate::peer_governance::get_in_read(
            read,
            local_account,
            peer_account,
            opening.revoke_governance_op_id,
        )
        .map_err(|_| RelationshipStoreError::Corrupt("peer freeze governance is invalid"))?
    };
    let (issuer, payload) = match envelope {
        Some(envelope) => {
            if envelope.unsigned.id_body.action_kind != GovernanceActionKind::REVOKE_WITH_LANES {
                return Err(RelationshipStoreError::Corrupt(
                    "relationship freeze governance action has no lane map",
                ));
            }
            let payload = decode_canonical_body::<DeviceRevokedWithLanesPayload>(
                envelope.unsigned.id_body.action_payload.as_slice(),
            )
            .map_err(|_| {
                RelationshipStoreError::Corrupt("relationship freeze payload is invalid")
            })?;
            (
                envelope.unsigned.id_body.account_id,
                CheckedFreeze {
                    device_id: payload.device_id,
                    device_generation: payload.device_generation,
                    relationship_lane_map_root: payload.relationship_lane_map_root,
                },
            )
        }
        // A pruned removal: the base governance checkpoint states it.
        None => checkpointed_freeze(
            read,
            checkpoint_freezes,
            local_account,
            peer_account,
            opening.revoke_governance_op_id,
        )?
        .ok_or(RelationshipStoreError::Corrupt(
            "relationship freeze governance operation is missing",
        ))?,
    };
    let own = issuer == opening.lane_head.account_id;
    if (own
        && (payload.device_id != opening.lane_head.device_id
            || payload.device_generation != opening.lane_head.device_generation))
        || (!own && issuer != opening.lane_head.peer_account)
        || !opening
            .verify_membership_for_root(payload.relationship_lane_map_root)
            .map_err(|_| RelationshipStoreError::Corrupt("relationship freeze proof is invalid"))?
    {
        return Err(RelationshipStoreError::Corrupt(
            "relationship freeze proof mismatches governance root",
        ));
    }
    Ok(())
}

fn verify_lane_reduction<R>(
    local_account: AccountId,
    selector: RelationshipLaneSelector,
    epoch: u32,
    events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    reductions: &R,
) -> Result<(), RelationshipStoreError>
where
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    let key = keys::epoch_lane_key(local_account, selector, epoch);
    let value = reductions
        .get(key.as_slice())?
        .ok_or(RelationshipStoreError::Corrupt(
            "relationship lane is missing its reduction cache",
        ))?;
    let persisted = decode_reduction(value.value())?;
    let expected =
        reduction::reduce(selector, epoch, events)?.persisted(local_account, selector, events)?;
    if persisted != expected {
        return Err(RelationshipStoreError::Corrupt(
            "relationship reduction cache mismatches events",
        ));
    }
    Ok(())
}

fn add_expected_reservation_usage(
    usage: &mut repository_usage::RelationshipUsage,
) -> Result<(), RelationshipStoreError> {
    usage.peer_reservation_count = usage
        .peer_reservation_count
        .checked_add(1)
        .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
    usage.peer_reservation_bytes = usage
        .peer_reservation_bytes
        .checked_add(RESERVATION_QUOTA_BYTES)
        .ok_or(RelationshipStoreError::PeerQuotaExceeded)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{Store, StoreError, schema};
    use redb::ReadableTable;

    #[test]
    fn pending_capacity_does_not_allow_a_missing_materialized_document() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let account = hub_core::ids::AccountId::from_bytes([41; 32]);
        let descriptor = hub_core::document::RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: account,
            peer_account: hub_core::ids::AccountId::from_bytes([42; 32]),
            generation: 1,
        };
        let document = hub_core::document::derive_relationship_document_id(&descriptor).unwrap();
        store
            .relationships()
            .reserve_sibling_catalog(
                account,
                &[hub_core::device_catalog::CatalogEntry {
                    version: hub_core::wire::WireVersion::new(),
                    document_id: document,
                    descriptor: hub_core::document::SyncDocumentDescriptor::relationship(
                        descriptor,
                    ),
                    heads: hub_core::device_sync::SyncHeads::new(Vec::new()).unwrap(),
                }],
            )
            .unwrap();
        let database = store.database();
        super::audit(&database).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut table = write
                .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
                .unwrap();
            let key = super::keys::reservation_key(account, document);
            let mut reservation =
                super::reservation::decode(table.get(key.as_slice()).unwrap().unwrap().value())
                    .unwrap();
            reservation.materialize().unwrap();
            table
                .insert(
                    key.as_slice(),
                    super::reservation::encode(&reservation).unwrap().as_slice(),
                )
                .unwrap();
        }
        write.commit().unwrap();
        assert!(matches!(
            super::audit(&database),
            Err(StoreError::Corrupt(
                "relationship reservation materialization mismatches document"
            ))
        ));
    }

    #[test]
    fn audit_diagnostic_never_formats_untrusted_document_keys() {
        let error = super::audit_error(super::RelationshipStoreError::ViewDocument(
            hub_viewbase::RelationshipDocumentError::MalformedKey {
                key: "private-untrusted-record-key".to_owned(),
            },
        ));
        assert!(matches!(
            error,
            StoreError::Corrupt("relationship audit Automerge validation check failed")
        ));
    }

    #[test]
    fn audit_names_the_failed_lane_index_count_check() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let database = store.database();
        let write = database.begin_write().unwrap();
        {
            let mut index = write.open_table(schema::RELATIONSHIP_LANE_INDEX).unwrap();
            index.insert([0_u8; 1].as_slice(), [].as_slice()).unwrap();
        }
        write.commit().unwrap();
        assert!(matches!(
            super::audit(&database),
            Err(StoreError::Corrupt(
                "relationship lane index count mismatches events"
            ))
        ));
    }

    #[test]
    fn audit_names_the_failed_directory_usage_check() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let database = store.database();
        let write = database.begin_write().unwrap();
        {
            let mut usage = write
                .open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)
                .unwrap();
            usage
                .remove(crate::repository_usage::DIRECTORY_USAGE_KEY.as_slice())
                .unwrap();
        }
        write.commit().unwrap();
        assert!(matches!(
            super::audit(&database),
            Err(StoreError::Corrupt(
                "relationship directory usage row count is invalid"
            ))
        ));
    }
}
