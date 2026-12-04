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
pub(crate) use publish::{publish_admitted_in_write, publish_in_write, request_source};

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
///
/// bound: stranger -- strangers' requests; a polite refuse, freed when a request is answered or
/// expires.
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

/// Rule 2.1: what a new request of `local` names, from the pair's records this device holds.
/// Its newest live request node -- among its own nodes no held node supersedes, the one with the
/// largest (signed time, node id) -- when that request is still open here, so the new node
/// renews it (one logical request: an acceptance of it this device has not seen yet still
/// counts). When a held closure (withdrawal, or removal of an acceptance) ended that request or
/// a node it renews, the newest such closure instead, so the new node starts a new request.
/// `None` when it holds no node of its own.
///
/// L11: with the target, the incarnation a renewal claims -- the renewed node's own, taken as
/// that node signed it -- and `None` when the new node starts a new request after a closure,
/// so it is the root of a new incarnation.
pub(crate) fn supersession_target(
    records: &[RelationshipDocumentRecord],
    local: AccountId,
) -> Result<RequestChainLink, RelationshipStoreError> {
    use hub_core::{
        codec::decode_canonical_body,
        relationship::{
            RelationshipContactAccepted, RelationshipContactRemoved, RelationshipRequestWithdrawn,
            SignedRelationshipEvent,
        },
        wire::RelationshipEventKind,
    };
    // Own nodes: id -> (signed time, named, incarnation).
    let mut nodes = BTreeMap::<[u8; 32], (u64, Option<[u8; 32]>, [u8; 32])>::new();
    // Acceptance id -> the node it accepts; closure id -> (time, the node or acceptance it ends).
    let mut accepted = BTreeMap::<[u8; 32], [u8; 32]>::new();
    let mut closures = Vec::<((u64, [u8; 32]), [u8; 32], bool)>::new();
    for record in records {
        if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            let (request, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
                hub_core::mailbox::request::RequestPlain,
            >(record.value.as_slice())
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
            if request.sender == local
                && let Some(node) = record.event_id
            {
                nodes.insert(
                    node.into_bytes(),
                    (
                        request.created_at,
                        request.ext.supersedes,
                        hub_core::relationship_publication::relationship_request_incarnation(
                            &request, node,
                        )
                        .into_bytes(),
                    ),
                );
            }
            continue;
        }
        if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            continue;
        }
        let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
        let body = &event.unsigned.id_body;
        let id = event.unsigned.event_id.into_bytes();
        let bytes = body.event_body.as_slice();
        let order = (body.created_at_ms, id);
        if body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED
            && let Ok(selected) = decode_canonical_body::<RelationshipContactAccepted>(bytes)
        {
            accepted.insert(id, selected.requested_event_id.into_bytes());
        } else if body.event_kind == RelationshipEventKind::REQUEST_WITHDRAWN
            && let Ok(selected) = decode_canonical_body::<RelationshipRequestWithdrawn>(bytes)
        {
            closures.push((order, selected.requested_event_id.into_bytes(), false));
        } else if body.event_kind == RelationshipEventKind::CONTACT_REMOVED
            && let Ok(selected) = decode_canonical_body::<RelationshipContactRemoved>(bytes)
        {
            closures.push((order, selected.accepted_event_id.into_bytes(), true));
        }
    }
    // The node each closure ends.
    let ended = |target: [u8; 32], removal: bool| {
        if removal {
            accepted.get(&target).copied()
        } else {
            Some(target)
        }
    };
    let closure_of: BTreeMap<[u8; 32], [u8; 32]> = closures
        .iter()
        .filter_map(|(order, target, removal)| ended(*target, *removal).map(|node| (order.1, node)))
        .collect();
    let mut superseded = BTreeSet::new();
    for (_, named, _) in nodes.values() {
        let Some(named) = named else {
            continue;
        };
        if nodes.contains_key(named) {
            superseded.insert(*named);
        } else if let Some(node) = closure_of.get(named) {
            superseded.insert(*node);
        }
    }
    let Some(newest) = nodes
        .iter()
        .filter(|(node, _)| !superseded.contains(*node))
        .map(|(node, (created, _, _))| (*created, *node))
        .max()
        .map(|(_, node)| node)
    else {
        return Ok(RequestChainLink::default());
    };
    // The newest node's logical request: it and the nodes it renews.
    let mut chain = BTreeSet::from([newest]);
    let mut at = newest;
    while let Some(Some(named)) = nodes.get(&at).map(|(_, named, _)| *named) {
        if !nodes.contains_key(&named) || !chain.insert(named) {
            break;
        }
        at = named;
    }
    let newest_closure = closures
        .iter()
        .filter(|(_, target, removal)| {
            ended(*target, *removal).is_some_and(|node| chain.contains(&node))
        })
        .map(|(order, _, _)| *order)
        .max();
    Ok(match newest_closure {
        Some((_, closure)) => RequestChainLink {
            supersedes: Some(closure),
            incarnation: None,
        },
        None => RequestChainLink {
            supersedes: Some(newest),
            incarnation: nodes.get(&newest).map(|(_, _, incarnation)| *incarnation),
        },
    })
}

/// Rule 2.1 and L11: what a new request node names: the node it renews or the closure it
/// follows (`supersedes`), and on a renewal the incarnation it continues.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestChainLink {
    /// `RequestPlain` extension field 7.
    pub supersedes: Option<[u8; 32]>,
    /// `RequestPlain` extension field 9.
    pub incarnation: Option<[u8; 32]>,
}

impl RelationshipRepository<'_> {
    /// Rule 2.1: what a new request of `local` toward `peer` names ([`supersession_target`]).
    pub fn request_chain_link(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<RequestChainLink, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let Some(document) =
            crate::documents::load_relationship_document_in_read(&read, &descriptor(local, peer)?)?
        else {
            return Ok(RequestChainLink::default());
        };
        let records =
            RelationshipDocument::load(descriptor(local, peer)?.id_body, &document.bytes)?
                .records()?;
        supersession_target(&records, local)
    }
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

/// Moves the shared account/directory quotas from the stored node usage to the next one. Nodes
/// only grow, except that a restarted stranger pair replaces its pending request.
pub(crate) fn apply_delta(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
    previous: Usage,
    next: Usage,
) -> Result<(), RelationshipStoreError> {
    if previous == next {
        return Ok(());
    }
    let mut account = repository::read_account_usage(write, local)?;
    let mut directory = repository::read_directory_usage(write)?;
    replace_usage(&mut account, &mut directory, previous, next, false)?;
    repository::persist_peer_usage(write, &account, &directory, peer)
}

/// Releases `previous` node usage and charges `next` against the same quotas.
pub(super) fn replace_usage(
    account: &mut crate::repository_usage::RelationshipUsage,
    directory: &mut crate::repository_usage::RelationshipDirectoryUsage,
    previous: Usage,
    next: Usage,
    new_reservation: bool,
) -> Result<(), RelationshipStoreError> {
    let (count, bytes) = if next.count >= previous.count && next.bytes >= previous.bytes {
        (next.count - previous.count, next.bytes - previous.bytes)
    } else {
        repository::release_usage(account, directory, previous.count, previous.bytes)?;
        (next.count, next.bytes)
    };
    repository::apply_usage_delta(account, directory, count, bytes, new_reservation)
}

/// A stranger's renewal takes effect at most once per this interval after the pending request
/// it would replace was signed. A sooner renewal waits, refused at the window like a full one:
/// the recipient keeps nothing of it and the sender delivers it again later, so the newest
/// consent is never lost and a flood of renewals costs the recipient nothing. Each device judges
/// it by its own clock against the same signed time, and the restart keeps the latest request
/// wherever a sibling admitted it.
pub const MIN_RENEWAL_INTERVAL_MS: u64 = 10 * 60 * 1000;

/// Whether `request` is a renewal of a stranger's pending pair that must wait: it is newer than
/// the pending request, which was signed less than the interval before `now_ms`. Older requests
/// need no check: the restart keeps the pending one and drops them with no row.
pub(crate) fn renewal_waits(
    records: &[RelationshipDocumentRecord],
    descriptor: &RelationshipDocumentIdBody,
    request: &hub_core::mailbox::request::RequestPlain,
    now_ms: u64,
) -> Result<bool, RelationshipStoreError> {
    let Some(latest) =
        hub_viewbase::relationship_document::latest_pending_inbound(records, descriptor)
    else {
        return Ok(false);
    };
    let (pending, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
        hub_core::mailbox::request::RequestPlain,
    >(latest.value.as_slice())
    .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(request)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    let pending_node = latest
        .event_id
        .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
    Ok(request.sender == descriptor.peer_account
        && (request.created_at, node.into_bytes())
            > (pending.created_at, pending_node.into_bytes())
        && now_ms < pending.created_at.saturating_add(MIN_RENEWAL_INTERVAL_MS))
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
    let mut document =
        RelationshipDocument::load_at(descriptor.id_body, &snapshot.heads, &snapshot.bytes)?;
    let expected = RelationshipDocumentRecord::mailbox_request(request)
        .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    Ok(document.records()?.iter().any(|record| record == &expected))
}

impl RelationshipRepository<'_> {
    /// Whether `request`, a renewal of `local`'s pending pair with its sender, must wait for the
    /// renewal interval before it may replace the pending request.
    pub fn renewal_waits(
        &self,
        local: AccountId,
        request: &hub_core::mailbox::request::RequestPlain,
        now_ms: u64,
    ) -> Result<bool, RelationshipStoreError> {
        let descriptor = descriptor(local, request.sender)?;
        let Some(snapshot) = self.store.documents().get_relationship(&descriptor)? else {
            return Ok(false);
        };
        let records = RelationshipDocument::load_at(
            descriptor.id_body.clone(),
            &snapshot.heads,
            &snapshot.bytes,
        )?
        .records()?;
        renewal_waits(&records, &descriptor.id_body, request, now_ms)
    }

    /// L11: the incarnation of `target`, a request node or lane event this device holds of the
    /// pair: what an event naming it claims (CONTACT_ACCEPTED and REQUEST_WITHDRAWN name the
    /// requested node's, CONTACT_REMOVED the acceptance's). `None` when it holds neither.
    pub fn incarnation_of(
        &self,
        local: AccountId,
        peer: AccountId,
        target: hub_core::ids::RelationshipEventId,
    ) -> Result<Option<hub_core::ids::RelationshipEventId>, RelationshipStoreError> {
        if let Some(node) = self.requested_node(local, peer, target)? {
            let (request, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
                hub_core::mailbox::request::RequestPlain,
            >(node.as_bytes())
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
            return Ok(Some(
                hub_core::relationship_publication::relationship_request_incarnation(
                    &request, target,
                ),
            ));
        }
        Ok(self
            .load_event(local, target)?
            .map(|event| event.unsigned.id_body.incarnation()))
    }

    /// Reads exact R from the durable relationship source, including future
    /// critical bytes as opaque evidence. This grants no consent or capability;
    /// acceptance/preview callers still require the current contact projection.
    pub fn requested_node(
        &self,
        local: AccountId,
        peer: AccountId,
        node: hub_core::ids::RelationshipEventId,
    ) -> Result<
        Option<hub_core::codec::CanonicalBytes<hub_core::mailbox::request::RequestPlain, 3672>>,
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
