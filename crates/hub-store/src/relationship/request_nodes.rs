//! Request-node documents share existing event quotas without creating lane rows.
//! Only verified current request preparation calls the transactional writer (I15).
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use crate::RelationshipDocumentDescriptor;
use hub_core::{
    document::RelationshipDocumentIdBody,
    ids::AccountId,
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    wire::WireVersion,
};
use hub_viewbase::RelationshipDocument;
use redb::{ReadableDatabase, WriteTransaction};
use std::collections::{BTreeMap, BTreeSet};
mod publish;
pub(crate) mod rows;
#[cfg(test)]
pub(crate) use publish::request_source;
pub(crate) use publish::{publish_admitted_in_write, publish_in_write};

/// Local derived counters; not stored or sent as a second consent representation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    /// Nodes in the existing document event budget.
    pub(crate) count: u64,
    /// Exact signed RequestPlain bytes, excluding Automerge framing.
    pub(crate) bytes: u64,
}

/// VB-6: the most open request nodes one peer's own requests may hold in the pair's document.
/// Request nodes are never pruned from the document, so only open ones count: a request the
/// peer withdrew, or whose acceptance a removal ended, no longer does, and an honest long-lived
/// pair never reaches it. Only the peer's inbound requests count -- never this account's own.
pub(crate) const MAX_INBOUND_REQUEST_NODES_PER_PEER: u64 = 256;

/// The request nodes among `records` that `sender` signed and that no withdrawal, or ended
/// acceptance, among `records` closed.
pub(crate) fn open_inbound_count(
    records: &[RelationshipDocumentRecord],
    sender: AccountId,
) -> Result<u64, RelationshipStoreError> {
    use hub_core::{
        codec::decode_canonical_body,
        relationship::{
            RelationshipContactAccepted, RelationshipContactRemoved, RelationshipRequestWithdrawn,
            SignedRelationshipEvent,
        },
        wire::RelationshipEventKind,
    };
    let mut closed = BTreeSet::new();
    let mut acceptances = BTreeMap::new();
    let mut removed = BTreeSet::new();
    for record in records
        .iter()
        .filter(|record| record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT)
    {
        let Ok(event) = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())
        else {
            continue;
        };
        let body = &event.unsigned.id_body;
        let bytes = body.event_body.as_slice();
        if body.event_kind == RelationshipEventKind::REQUEST_WITHDRAWN {
            if let Ok(withdrawn) = decode_canonical_body::<RelationshipRequestWithdrawn>(bytes) {
                closed.insert(withdrawn.requested_event_id);
            }
        } else if body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED {
            if let Ok(accepted) = decode_canonical_body::<RelationshipContactAccepted>(bytes) {
                acceptances.insert(event.unsigned.event_id, accepted.requested_event_id);
            }
        } else if body.event_kind == RelationshipEventKind::CONTACT_REMOVED
            && let Ok(ended) = decode_canonical_body::<RelationshipContactRemoved>(bytes)
        {
            removed.insert(ended.accepted_event_id);
        }
    }
    closed.extend(
        acceptances
            .iter()
            .filter(|(acceptance, _)| removed.contains(*acceptance))
            .map(|(_, requested)| *requested),
    );
    let mut count = 0_u64;
    for record in records
        .iter()
        .filter(|record| record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST)
    {
        if record.event_id.is_some_and(|id| closed.contains(&id)) {
            continue;
        }
        let (request, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
            hub_core::mailbox::request::RequestPlain,
        >(record.value.as_slice())
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        if request.sender == sender {
            count = count
                .checked_add(1)
                .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
        }
    }
    Ok(count)
}

/// Counts request records after the document's canonical identity/pair checks.
pub(crate) fn usage(
    records: &[RelationshipDocumentRecord],
) -> Result<Usage, RelationshipStoreError> {
    let mut result = Usage::default();
    for record in records
        .iter()
        .filter(|record| record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST)
    {
        result.count = result
            .count
            .checked_add(1)
            .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?;
        result.bytes = result
            .bytes
            .checked_add(
                u64::try_from(record.value.as_slice().len())
                    .map_err(|_| RelationshipStoreError::EventByteQuotaExceeded)?,
            )
            .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?;
    }
    Ok(result)
}

/// Canonical descriptor for either side's local relationship document.
pub(crate) fn descriptor(
    local: AccountId,
    peer: AccountId,
) -> Result<RelationshipDocumentDescriptor, RelationshipStoreError> {
    RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local,
        peer_account: peer,
        generation: 1,
    })
    .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)
}

/// Includes out-of-lane request nodes in the document quota used by lane writes.
pub(crate) fn include_in_write(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
    lanes: (u64, u64),
) -> Result<(u64, u64), RelationshipStoreError> {
    let nodes = usage(&rows::records(
        local,
        peer,
        &write.open_table(crate::schema::RELATIONSHIP_REQUEST_NODES)?,
    )?)?;
    Ok((
        lanes
            .0
            .checked_add(nodes.count)
            .ok_or(RelationshipStoreError::EventCountQuotaExceeded)?,
        lanes
            .1
            .checked_add(nodes.bytes)
            .ok_or(RelationshipStoreError::EventByteQuotaExceeded)?,
    ))
}

/// Adds only newly stored node bytes/counts to the same account/directory quotas.
pub(crate) fn apply_delta(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
    previous: Usage,
    next: Usage,
) -> Result<(), RelationshipStoreError> {
    let count = next
        .count
        .checked_sub(previous.count)
        .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
    let bytes = next
        .bytes
        .checked_sub(previous.bytes)
        .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
    if count == 0 && bytes == 0 {
        return Ok(());
    }
    let mut account = repository::read_account_usage(write, local)?;
    let mut directory = repository::read_directory_usage(write)?;
    repository::apply_usage_delta(write, &mut account, &mut directory, count, bytes, false)?;
    repository::persist_peer_usage(write, &account, &directory, peer)
}

/// Counts current lane rows plus request document values under one writer snapshot.
pub(super) fn document_usage<I, E>(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
    index: &I,
    events: &E,
) -> Result<(u64, u64), RelationshipStoreError>
where
    I: redb::ReadableTable<&'static [u8], &'static [u8]>,
    E: redb::ReadableTable<&'static [u8], &'static [u8]>,
{
    include_in_write(
        write,
        local,
        peer,
        repository::document_usage(local, peer, index, events)?,
    )
}

/// Checks the intent's exact signed node without repairing partial/old state.
pub(crate) fn contains_in_write(
    write: &WriteTransaction,
    local: AccountId,
    request: &hub_core::mailbox::request::RequestPlain,
) -> Result<bool, RelationshipStoreError> {
    let peer = if request.sender == local {
        request.recipient
    } else {
        request.sender
    };
    let descriptor = descriptor(local, peer)?;
    let Some(snapshot) = crate::documents::load_relationship_document_in_write(write, &descriptor)?
    else {
        return Ok(false);
    };
    let mut document = RelationshipDocument::load(descriptor.id_body, &snapshot.bytes)?;
    let expected = RelationshipDocumentRecord::mailbox_request(request)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    Ok(document.records()?.iter().any(|record| record == &expected))
}

impl RelationshipRepository<'_> {
    /// Reads exact R from the durable relationship source, including future
    /// critical bytes as opaque evidence. This grants no consent or capability;
    /// acceptance/preview callers still require the current contact projection.
    pub fn requested_node(
        &self,
        local: AccountId,
        peer: AccountId,
        node: hub_core::ids::RelationshipEventId,
    ) -> Result<
        Option<hub_core::codec::CanonicalBytes<hub_core::mailbox::request::RequestPlain, 3638>>,
        RelationshipStoreError,
    > {
        let read = self.store.database().begin_read()?;
        rows::get(
            local,
            peer,
            node,
            &read.open_table(crate::schema::RELATIONSHIP_REQUEST_NODES)?,
        )
    }
}
