//! ADR 0065 pruning: a relationship document keeps live state, not history.
//!
//! Every holder (this device, its siblings, the peer) runs the same rule over the records it
//! holds, inside the write that commits new records, so pruned history that comes back with a
//! later commit is pruned again in that same write (the admission floor). Kept, per lane: its
//! newest two epochs, the closing event opening the older one, every epoch holding a pinned event
//! (with its own opening closing event), and every epoch that is not settled (forked, gapped, or
//! not yet followed by the next epoch). Pinned: for each node of a live request (a node no held
//! node supersedes, rule 2.1, and the nodes it renews), the first acceptance and the first
//! closure (withdrawal, or removal of a pinned acceptance) per author device. A superseded node
//! is pruned once no kept event names it (review MAJOR 2: a pruned and an unpruned holder give
//! every event one verdict); while one does, the nodes renewing it and the closure that ended it
//! stay too. Freeze openings stay.
use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{decode_canonical_body, decode_canonical_body_preserving_unknown},
    ids::{AccountId, DeviceId, RelationshipEventId},
    mailbox::request::RequestPlain,
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipRequestWithdrawn,
        SignedRelationshipEvent,
    },
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    wire::RelationshipEventKind,
};
use hub_viewbase::{RelationshipDocument, RelationshipLaneSelector};
use redb::ReadableTable;

use super::{RelationshipStoreError, keys, reduction, repository, request_nodes};
use crate::{RelationshipDocumentSnapshot, schema};

/// Event account, device, generation and incarnation (L11): one lane.
type Lane = (AccountId, DeviceId, u32, RelationshipEventId);

/// Prunes the pair's settled history in `write`, after its records were committed. Returns the
/// rewritten document when anything was pruned. A pair with a publication in flight or a hold
/// waits for the next commit.
pub(crate) fn prune_pair_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<Option<RelationshipDocumentSnapshot>, RelationshipStoreError> {
    let descriptor = request_nodes::descriptor(local, peer)?;
    let reservation = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(keys::reservation_key(local, descriptor.document_id).as_slice())?
        .map(|value| super::reservation::decode(value.value()))
        .transpose()?;
    let Some(reservation) = reservation else {
        return Ok(None);
    };
    if reservation.publication_gate_count != 0 || reservation.hold.is_some() {
        return Ok(None);
    }
    let Some(snapshot) = crate::documents::load_relationship_document_in_write(write, &descriptor)?
    else {
        return Ok(None);
    };
    let mut loaded = RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)?;
    let previous_change_count = loaded.metrics().change_count;
    let records = loaded.records()?;
    // Review MAJOR 2 (548b534fc): the plan reads the held records alone, so every holder of the
    // same records keeps the same ones; L11: and every record of an incarnation in the account's
    // retired set goes, whatever the plan keeps, so a retired incarnation's records that come
    // back with a later commit go again in the same write.
    let mut plan = plan(&records)?;
    let retired = super::retired_set::peer_set_in_write(write, local, peer)?;
    if !retired.is_empty() {
        for record in &records {
            if !super::retired_set::record_incarnation(record)
                .is_some_and(|incarnation| retired.contains(&incarnation))
            {
                continue;
            }
            if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
                plan.pruned_events.extend(record.event_id);
            } else if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
                plan.pruned_nodes.extend(record.event_id);
            } else {
                plan.pruned_openings.extend(record.freeze_evidence_id);
            }
        }
    }
    if plan.pruned_events.is_empty()
        && plan.pruned_nodes.is_empty()
        && plan.pruned_openings.is_empty()
    {
        return Ok(None);
    }

    // The document with the kept records only: each record is one deterministic change, so
    // equal kept sets give equal heads on every holder. The kept changes were validated when
    // they arrived and are not validated again.
    let is_kept = |record: &RelationshipDocumentRecord| {
        record
            .event_id
            .is_none_or(|id| !plan.pruned_events.contains(&id) && !plan.pruned_nodes.contains(&id))
            && record
                .freeze_evidence_id
                .is_none_or(|id| !plan.pruned_openings.contains(&id))
    };
    let kept: Vec<_> = records
        .iter()
        .filter(|record| is_kept(record))
        .cloned()
        .collect();
    let mut rebuilt = loaded.retain_records(is_kept)?;
    let next_change_count = rebuilt.metrics().change_count;
    let saved = rebuilt.save()?;

    // Lane rows, epoch reductions and the share counters move with the document.
    let mut released_events = 0_u64;
    let mut released_bytes = 0_u64;
    let mut released_by_author = BTreeMap::<AccountId, (u64, u64)>::new();
    let mut touched = BTreeSet::<(RelationshipLaneSelector, u32)>::new();
    {
        let mut events = write.open_table(schema::RELATIONSHIP_EVENTS)?;
        let mut index = write.open_table(schema::RELATIONSHIP_LANE_INDEX)?;
        for (event_id, event) in &plan.events {
            if !plan.pruned_events.contains(event_id) {
                continue;
            }
            let body = &event.unsigned.id_body;
            let selector = RelationshipLaneSelector::of_body(body);
            let key = keys::event_key(local, *event_id);
            let Some(row) = events.remove(key.as_slice())? else {
                continue;
            };
            let bytes = super::codec::stored_event_bytes(row.value())?;
            drop(row);
            index.remove(
                keys::lane_index_key(local, selector, body.lane_epoch(), body.lane_seq, *event_id)
                    .as_slice(),
            )?;
            released_events += 1;
            released_bytes += bytes;
            let author = released_by_author.entry(body.account_id).or_default();
            author.0 += 1;
            author.1 += bytes;
            touched.insert((selector, body.lane_epoch()));
        }
    }
    for (selector, epoch) in touched {
        let remaining: BTreeMap<_, _> = plan
            .events
            .iter()
            .filter(|(event_id, event)| {
                let body = &event.unsigned.id_body;
                !plan.pruned_events.contains(event_id)
                    && body.lane_epoch() == epoch
                    && RelationshipLaneSelector::of_body(body) == selector
            })
            .map(|(event_id, event)| (*event_id, event.clone()))
            .collect();
        let mut reductions = write.open_table(schema::RELATIONSHIP_LANE_REDUCTION)?;
        let key = keys::epoch_lane_key(local, selector, epoch);
        if remaining.is_empty() {
            reductions.remove(key.as_slice())?;
        } else {
            let persisted = reduction::reduce(selector, epoch, &remaining)?
                .persisted(local, selector, &remaining)?;
            reductions.insert(
                key.as_slice(),
                super::codec::encode_reduction(&persisted)?.as_slice(),
            )?;
        }
    }
    for (author, (count, bytes)) in released_by_author {
        super::direction_usage::remove_events(write, local, peer, author, count, bytes)?;
    }

    let previous_nodes = request_nodes::usage(&records)?;
    let next_nodes = request_nodes::usage(&kept)?;
    request_nodes::rows::replace(write, local, peer, &kept)?;
    let document = crate::documents::replace_relationship_document_in_transaction(
        write,
        &descriptor,
        Some(snapshot.revision),
        &saved.heads,
        &saved.bytes,
    )?;
    let mut account = repository::read_account_usage(write, local)?;
    let mut directory = repository::read_directory_usage(write)?;
    repository::release_usage(
        &mut account,
        &mut directory,
        released_events,
        released_bytes,
    )?;
    request_nodes::replace_usage(
        &mut account,
        &mut directory,
        previous_nodes,
        next_nodes,
        false,
    )?;
    super::sync::apply_document_usage(
        &mut account,
        &mut directory,
        previous_change_count,
        next_change_count,
        snapshot.bytes.len(),
        document.bytes.len(),
        false,
    )?;
    repository::persist_peer_usage(write, &account, &directory, peer)?;
    Ok(Some(document))
}

struct Plan {
    events: BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    pruned_events: BTreeSet<RelationshipEventId>,
    pruned_nodes: BTreeSet<RelationshipEventId>,
    pruned_openings: BTreeSet<hub_core::ids::RelationshipFreezeEvidenceId>,
}

/// What the rule keeps of `records` and what it prunes.
///
/// A frozen lane -- one a held freeze opening names, a removed device generation's -- goes
/// whole, its openings included, unless it holds an event something kept needs (a pin, or an
/// event a kept event names) or its account has a kept request node (the reduction restores a
/// removed device's node from its freeze openings): a removed generation writes nothing more,
/// so its lane is history (ADR 0065). An opening whose lane holds no event here goes too,
/// under the same rule. The plan is a function of `records` alone.
fn plan(records: &[RelationshipDocumentRecord]) -> Result<Plan, RelationshipStoreError> {
    let mut events = BTreeMap::new();
    // node id -> (requester, what it names)
    let mut nodes =
        BTreeMap::<RelationshipEventId, (AccountId, Option<RelationshipEventId>)>::new();
    let mut freeze_heads = BTreeSet::new();
    let mut openings = BTreeMap::<Lane, Vec<hub_core::ids::RelationshipFreezeEvidenceId>>::new();
    for record in records {
        if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())
                .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
            events.insert(event.unsigned.event_id, event);
        } else if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            let (request, _) =
                decode_canonical_body_preserving_unknown::<RequestPlain>(record.value.as_slice())
                    .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
            if let Some(node) = record.event_id {
                nodes.insert(
                    node,
                    (
                        request.sender,
                        request.ext.supersedes.map(RelationshipEventId::from_bytes),
                    ),
                );
            }
        } else if let Ok(opening) = decode_canonical_body::<
            hub_core::relationship_smt::RelationshipLaneFreezeOpening,
        >(record.value.as_slice())
        {
            freeze_heads.insert(opening.lane_head.event_id);
            let head = &opening.lane_head;
            openings
                .entry((
                    head.account_id,
                    head.device_id,
                    head.device_generation,
                    head.incarnation,
                ))
                .or_default()
                .extend(record.freeze_evidence_id);
        }
    }
    let references = References::of(&events);

    // Rule 2.1. A node naming a node of the same requester renews it (one logical request); a
    // node naming a closure of the same requester's request starts anew after it, superseding
    // the ended node and every node that one renews.
    let mut renewed_by = BTreeMap::<RelationshipEventId, Vec<RelationshipEventId>>::new();
    let mut renews = BTreeMap::<RelationshipEventId, RelationshipEventId>::new();
    let mut ended_by = Vec::<(RelationshipEventId, RelationshipEventId)>::new();
    for (node, (sender, named)) in &nodes {
        let Some(named) = named else {
            continue;
        };
        if nodes.get(named).is_some_and(|(owner, _)| owner == sender) {
            renewed_by.entry(*named).or_default().push(*node);
            renews.insert(*node, *named);
        } else if let Some(ended) = references.node_of_closure(*named)
            && nodes.get(&ended).is_some_and(|(owner, _)| owner == sender)
        {
            ended_by.push((ended, *named));
        }
    }
    // Review M2: every walk below follows `renews` (each node renews at most one) with a
    // visited set shared by all of its starts, so the rule costs one pass over the nodes, never
    // a chain per node (a stranger's long renewal chain stays linear).
    let walk = |starts: &mut dyn Iterator<Item = RelationshipEventId>,
                visited: &mut BTreeSet<RelationshipEventId>| {
        for start in starts {
            let mut at = Some(start);
            while let Some(node) = at {
                if !visited.insert(node) {
                    break;
                }
                at = renews.get(&node).copied();
            }
        }
    };
    // Superseded nodes: every renewed node, and every node of a request a closure ended (the
    // ended node and the nodes it renews). `ended` holds the latter.
    let mut ended = BTreeSet::new();
    walk(&mut ended_by.iter().map(|(node, _)| *node), &mut ended);
    let superseded: BTreeSet<_> = renewed_by
        .keys()
        .copied()
        .chain(ended.iter().copied())
        .collect();
    let live: BTreeSet<_> = nodes
        .keys()
        .filter(|node| !superseded.contains(node))
        .copied()
        .collect();
    // The nodes of live requests: each live node and the nodes it renews, unless ended.
    let mut live_requests = BTreeSet::new();
    walk(&mut live.iter().copied(), &mut live_requests);
    live_requests.retain(|node| !ended.contains(node));

    // Pins: per node of a live request, the first acceptance and the first closure per author
    // device, and the first removal per author device of a pinned acceptance.
    let mut ordered: Vec<_> = events.values().collect();
    ordered.sort_by_key(|event| hub_core::relationship::event_sort_key(event));
    let mut pinned = BTreeSet::new();
    let mut first = BTreeSet::<(RelationshipEventId, u8, AccountId, DeviceId, u32)>::new();
    let mut acceptances = BTreeSet::new();
    for event in &ordered {
        let body = &event.unsigned.id_body;
        let id = event.unsigned.event_id;
        let target = references
            .accepts
            .get(&id)
            .map(|node| (*node, 0_u8))
            .or_else(|| references.withdraws.get(&id).map(|node| (*node, 1_u8)));
        if let Some((node, class)) = target
            && live_requests.contains(&node)
            && first.insert((
                node,
                class,
                body.account_id,
                body.author_device_id,
                body.author_device_generation,
            ))
        {
            pinned.insert(id);
            if class == 0 {
                acceptances.insert(id);
            }
        }
    }
    for event in &ordered {
        let body = &event.unsigned.id_body;
        if let Some(accepted) = references.removes.get(&event.unsigned.event_id)
            && acceptances.contains(accepted)
            && first.insert((
                *accepted,
                2,
                body.account_id,
                body.author_device_id,
                body.author_device_generation,
            ))
        {
            pinned.insert(event.unsigned.event_id);
        }
    }

    // Review MAJOR 2: a pruned holder and an unpruned one give every event the same verdict. A
    // superseded node stays while a kept event names it (and with it every node renewing it, so
    // it stays renewed, and the closures that ended it, so it stays closed); pinning those
    // closures may keep more events, so this runs to a fixed point (pins only grow).
    // Review MAJOR 2 (548b534fc): every event a kept event names -- a causal parent, or the
    // acceptance a removal ends -- is kept too, and a frozen lane keeps its openings while its
    // account has a kept node; both only grow, so this also runs to a fixed point.
    let lanes = lanes_of(&events);
    let mut kept_senders: BTreeSet<AccountId> = live
        .iter()
        .filter_map(|node| nodes.get(node))
        .map(|(sender, _)| *sender)
        .collect();
    loop {
        let mut pruned_events =
            prune_epochs(&lanes, &pinned.union(&freeze_heads).copied().collect());
        let mut pruned_openings = BTreeSet::new();
        for (lane, evidence) in &openings {
            let members = lanes.get(lane);
            let pinned_here = members.is_some_and(|epochs| {
                epochs
                    .values()
                    .flatten()
                    .any(|event| pinned.contains(&event.unsigned.event_id))
            });
            if pinned_here || kept_senders.contains(&lane.0) {
                continue;
            }
            pruned_openings.extend(evidence.iter().copied());
            pruned_events.extend(
                members
                    .into_iter()
                    .flat_map(BTreeMap::values)
                    .flatten()
                    .map(|event| event.unsigned.event_id),
            );
        }
        let mut kept_nodes = live.clone();
        for (event_id, _) in events.iter().filter(|(id, _)| !pruned_events.contains(id)) {
            // A removal names a node only through an acceptance that stays.
            if references
                .removes
                .get(event_id)
                .is_some_and(|accepted| pruned_events.contains(accepted))
            {
                continue;
            }
            kept_nodes.extend(
                references
                    .node_named_by(*event_id)
                    .filter(|node| nodes.contains_key(node)),
            );
        }
        let mut pending: Vec<_> = kept_nodes.iter().copied().collect();
        while let Some(node) = pending.pop() {
            for renewer in renewed_by.get(&node).into_iter().flatten() {
                if kept_nodes.insert(*renewer) {
                    pending.push(*renewer);
                }
            }
        }
        // A kept node's ending closure stays, with the acceptance a removal ends, so the node
        // is still known ended on the next pass. A closure ended its node and every node that
        // one renews: it stays when any of them is kept (one memoized walk per pass).
        let mut reaches_kept = BTreeMap::<RelationshipEventId, bool>::new();
        let mut closures = BTreeSet::new();
        for (ended_node, closure) in &ended_by {
            let mut path = Vec::new();
            let mut on_path = BTreeSet::new();
            let mut at = Some(*ended_node);
            let found = loop {
                let Some(node) = at else { break false };
                if let Some(known) = reaches_kept.get(&node) {
                    break *known;
                }
                if kept_nodes.contains(&node) {
                    break true;
                }
                if !on_path.insert(node) {
                    break false;
                }
                path.push(node);
                at = renews.get(&node).copied();
            };
            for node in path {
                reaches_kept.insert(node, found);
            }
            if found {
                closures.insert(*closure);
            }
        }
        let closures: BTreeSet<_> = closures
            .into_iter()
            .flat_map(|closure| [Some(closure), references.removes.get(&closure).copied()])
            .flatten()
            .filter(|closure| events.contains_key(closure) && !pinned.contains(closure))
            .collect();
        let depends: BTreeSet<_> = events
            .iter()
            .filter(|(id, _)| !pruned_events.contains(id))
            .flat_map(|(id, event)| {
                event
                    .unsigned
                    .id_body
                    .causal_parents
                    .as_slice()
                    .iter()
                    .copied()
                    .chain(references.removes.get(id).copied())
            })
            .filter(|named| pruned_events.contains(named) && !pinned.contains(named))
            .collect();
        let senders: BTreeSet<_> = kept_nodes
            .iter()
            .filter_map(|node| nodes.get(node))
            .map(|(sender, _)| *sender)
            .filter(|sender| !kept_senders.contains(sender))
            .collect();
        if closures.is_empty() && depends.is_empty() && senders.is_empty() {
            return Ok(Plan {
                pruned_nodes: nodes
                    .keys()
                    .filter(|node| !kept_nodes.contains(node))
                    .copied()
                    .collect(),
                events,
                pruned_events,
                pruned_openings,
            });
        }
        pinned.extend(closures);
        pinned.extend(depends);
        kept_senders.extend(senders);
    }
}

/// What each held decision names: the node an acceptance or withdrawal names, the acceptance a
/// removal ends.
struct References {
    accepts: BTreeMap<RelationshipEventId, RelationshipEventId>,
    withdraws: BTreeMap<RelationshipEventId, RelationshipEventId>,
    removes: BTreeMap<RelationshipEventId, RelationshipEventId>,
}

impl References {
    fn of(events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>) -> Self {
        let mut references = Self {
            accepts: BTreeMap::new(),
            withdraws: BTreeMap::new(),
            removes: BTreeMap::new(),
        };
        for (id, event) in events {
            let body = &event.unsigned.id_body;
            let bytes = body.event_body.as_slice();
            if body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED
                && let Ok(accepted) = decode_canonical_body::<RelationshipContactAccepted>(bytes)
            {
                references.accepts.insert(*id, accepted.requested_event_id);
            } else if body.event_kind == RelationshipEventKind::REQUEST_WITHDRAWN
                && let Ok(withdrawn) = decode_canonical_body::<RelationshipRequestWithdrawn>(bytes)
            {
                references
                    .withdraws
                    .insert(*id, withdrawn.requested_event_id);
            } else if body.event_kind == RelationshipEventKind::CONTACT_REMOVED
                && let Ok(removed) = decode_canonical_body::<RelationshipContactRemoved>(bytes)
            {
                references.removes.insert(*id, removed.accepted_event_id);
            }
        }
        references
    }

    /// The node a closure (withdrawal, or removal of a held acceptance) ended.
    fn node_of_closure(&self, closure: RelationshipEventId) -> Option<RelationshipEventId> {
        self.withdraws.get(&closure).copied().or_else(|| {
            self.removes
                .get(&closure)
                .and_then(|accepted| self.accepts.get(accepted))
                .copied()
        })
    }

    /// The node `event` names, directly or through the acceptance it removes.
    fn node_named_by(&self, event: RelationshipEventId) -> Option<RelationshipEventId> {
        self.accepts
            .get(&event)
            .copied()
            .or_else(|| self.node_of_closure(event))
    }
}

fn lanes_of(
    events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> BTreeMap<Lane, BTreeMap<u32, Vec<&SignedRelationshipEvent>>> {
    let mut lanes = BTreeMap::<Lane, BTreeMap<u32, Vec<&SignedRelationshipEvent>>>::new();
    for event in events.values() {
        let body = &event.unsigned.id_body;
        lanes
            .entry((
                body.account_id,
                body.author_device_id,
                body.author_device_generation,
                body.incarnation(),
            ))
            .or_default()
            .entry(body.lane_epoch())
            .or_default()
            .push(event);
    }
    lanes
}

/// Per lane: keeps its newest two epochs, every epoch holding a pinned event and every
/// unsettled epoch, with the closing event opening each kept epoch; prunes the rest.
fn prune_epochs(
    lanes: &BTreeMap<Lane, BTreeMap<u32, Vec<&SignedRelationshipEvent>>>,
    pinned: &BTreeSet<RelationshipEventId>,
) -> BTreeSet<RelationshipEventId> {
    let mut pruned_events = BTreeSet::new();
    for epochs in lanes.values() {
        let Some(newest) = epochs.keys().next_back().copied() else {
            continue;
        };
        let mut kept = BTreeSet::new();
        for (epoch, members) in epochs {
            let pins = members
                .iter()
                .any(|event| pinned.contains(&event.unsigned.event_id));
            if epoch.saturating_add(1) >= newest || pins || !settled(*epoch, members, epochs) {
                kept.insert(*epoch);
            }
        }
        for (epoch, members) in epochs {
            if kept.contains(epoch) {
                continue;
            }
            // The closing event of an epoch below a kept one opens that one: it stays.
            let anchors_kept = kept.contains(&(epoch + 1));
            for event in members {
                if anchors_kept && event.unsigned.id_body.closes_lane_epoch() {
                    continue;
                }
                pruned_events.insert(event.unsigned.event_id);
            }
        }
    }
    pruned_events
}

/// An epoch is settled when its events form one unbroken chain from its first event to its
/// closing event, and the next epoch's first event follows that closing event.
fn settled(
    epoch: u32,
    members: &[&SignedRelationshipEvent],
    epochs: &BTreeMap<u32, Vec<&SignedRelationshipEvent>>,
) -> bool {
    let closings: Vec<_> = members
        .iter()
        .filter(|event| event.unsigned.id_body.closes_lane_epoch())
        .collect();
    let [closing] = closings.as_slice() else {
        return false;
    };
    let follows = |closing: &SignedRelationshipEvent| {
        epochs.get(&(epoch + 1)).is_some_and(|next| {
            next.iter().any(|event| {
                event.unsigned.id_body.lane_seq == 1
                    && event.unsigned.id_body.lane_predecessor() == Some(closing.unsigned.event_id)
            })
        })
    };
    // An epoch an earlier pass left as just its closing event (the anchor of the next one).
    if members.len() == 1 {
        return follows(closing);
    }
    let positions: BTreeSet<_> = members
        .iter()
        .map(|event| event.unsigned.id_body.lane_seq)
        .collect();
    if positions.len() != members.len()
        || positions.first() != Some(&1)
        || positions.last() != Some(&closing.unsigned.id_body.lane_seq)
        || positions.len() as u32 != closing.unsigned.id_body.lane_seq
    {
        return false;
    }
    follows(closing)
}

// Declared outside the inline `tests` module so the path is relative to this file's
// directory: inside it the base is `prune/tests/`, a directory that does not exist, which
// Linux refuses to walk through with `..`.
#[cfg(test)]
#[path = "../../../hub-core/tests/support/mailbox_request.rs"]
#[allow(dead_code, clippy::duplicate_mod)]
mod canonical_request;

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedBytes,
        codec::encode_canonical_body,
        governance::GovernanceRefs,
        ids::{AccountId, FriendRequestId, IrohEndpointId, RelationshipEventId},
        relationship::{
            RelationshipCausalParents, RelationshipContactRemoved, RelationshipEventIdBody,
            RelationshipEventIdExtensions, RelationshipEventUnsigned, RelationshipLaneClosed,
            SignedRelationshipEvent, derive_relationship_event_id,
        },
        relationship_publication::RelationshipDocumentRecord,
        wire::{RelationshipEventKind, WireVersion},
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
    use hub_viewbase::{
        CompleteGovernance, ManifestCatalog, RelationshipLaneInput, RelationshipLaneSelector,
        reduce_relationship_lane, validate_complete_governance,
    };

    use crate::Store;

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    /// One account writing its lane toward one peer through the store's authored publication,
    /// as the app does: from the lane's recent epochs, closing each epoch at its 63rd event.
    struct Author {
        _directory: tempfile::TempDir,
        store: Store,
        device: DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        governance: CompleteGovernance,
        catalog: ManifestCatalog,
        manifest: hub_core::ids::ManifestId,
        written: u64,
    }

    impl Author {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(Some(directory.path())).unwrap();
            let root = AccountMnemonic::import(
                "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            )
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
            let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(11)).unwrap();
            let authorization = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([21; 32]),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            store.governance().append(&authorization, &[]).unwrap();
            let governance = validate_complete_governance(
                root.account_id(),
                std::slice::from_ref(&authorization),
            )
            .unwrap();
            let manifest = governance.reduction().manifest.clone().unwrap();
            let mut catalog = ManifestCatalog::new();
            catalog
                .validate_and_insert(&manifest, std::slice::from_ref(&authorization))
                .unwrap();
            Self {
                _directory: directory,
                store,
                account: root.account_id(),
                peer: AccountId::from_bytes([91; 32]),
                device,
                governance,
                catalog,
                manifest: manifest.manifest_id,
                written: 0,
            }
        }

        fn selector(&self) -> RelationshipLaneSelector {
            RelationshipLaneSelector {
                event_account: self.account,
                peer_account: self.peer,
                device_id: self.device.device_id(),
                device_generation: self.device.generation(),
                incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            }
        }

        fn sign(
            &self,
            epoch: u32,
            lane_seq: u32,
            previous: Option<RelationshipEventId>,
            opened_after: Option<RelationshipEventId>,
            closing: bool,
        ) -> SignedRelationshipEvent {
            let mut parents = vec![RelationshipEventId::from_bytes([199; 32])];
            parents.extend(opened_after);
            parents.sort_unstable();
            let (event_kind, body) = if closing {
                (
                    RelationshipEventKind::LANE_CLOSED,
                    encode_canonical_body(&RelationshipLaneClosed {
                        version: WireVersion::new(),
                        peer_account: self.peer,
                        ext: Default::default(),
                    })
                    .unwrap(),
                )
            } else {
                let mut request = [0_u8; 16];
                request[..8].copy_from_slice(&self.written.to_be_bytes());
                (
                    RelationshipEventKind::CONTACT_REMOVED,
                    encode_canonical_body(&RelationshipContactRemoved {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        request_id: FriendRequestId::from_bytes(request),
                        peer_account: self.peer,
                        accepted_event_id: RelationshipEventId::from_bytes([199; 32]),
                    })
                    .unwrap(),
                )
            };
            let id_body = RelationshipEventIdBody {
                ext: RelationshipEventIdExtensions::at(
                    hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                    epoch,
                    opened_after,
                ),
                version: WireVersion::new(),
                account_id: self.account,
                peer_account: self.peer,
                author_device_id: self.device.device_id(),
                author_device_generation: self.device.generation(),
                author_manifest_id: self.manifest,
                lane_seq,
                previous_event_id: previous,
                causal_parents: RelationshipCausalParents::new(parents).unwrap(),
                created_at_ms: self.written + 1,
                event_kind,
                event_body: BoundedBytes::new(body).unwrap(),
            };
            self.device
                .sign_relationship_event(RelationshipEventUnsigned {
                    version: WireVersion::new(),
                    event_id: derive_relationship_event_id(&id_body).unwrap(),
                    id_body,
                })
                .unwrap()
        }

        /// Writes one ordinary event (and the closing event before it when its epoch is full).
        fn write(&mut self) -> SignedRelationshipEvent {
            let mut lane = self
                .store
                .relationships()
                .load_lane_recent(self.account, self.selector())
                .unwrap()
                .map_or_else(Vec::new, |lane| lane.events);
            let head = lane
                .iter()
                .max_by_key(|event| hub_core::relationship::event_sort_key(event))
                .cloned();
            let mut records = Vec::new();
            let after = match head {
                Some(head) if head.unsigned.id_body.lane_seq == 63 => {
                    let body = &head.unsigned.id_body;
                    let closing = self.sign(
                        body.lane_epoch(),
                        64,
                        Some(head.unsigned.event_id),
                        None,
                        true,
                    );
                    records.push(RelationshipDocumentRecord::relationship_event(&closing).unwrap());
                    lane.push(closing.clone());
                    Some(closing)
                }
                other => other,
            };
            let event = match &after {
                None => self.sign(0, 1, None, None, false),
                Some(head) if head.unsigned.id_body.closes_lane_epoch() => self.sign(
                    head.unsigned.id_body.lane_epoch() + 1,
                    1,
                    None,
                    Some(head.unsigned.event_id),
                    false,
                ),
                Some(head) => self.sign(
                    head.unsigned.id_body.lane_epoch(),
                    head.unsigned.id_body.lane_seq + 1,
                    Some(head.unsigned.event_id),
                    None,
                    false,
                ),
            };
            records.push(RelationshipDocumentRecord::relationship_event(&event).unwrap());
            lane.push(event.clone());
            let reduction = reduce_relationship_lane(RelationshipLaneInput {
                selector: self.selector(),
                governance: &self.governance,
                events: &lane,
                freeze_openings: &[],
                manifests: &self.catalog,
            })
            .unwrap();
            self.store
                .relationships()
                .publish_authored_relationship(
                    self.account,
                    event.unsigned.event_id,
                    &reduction,
                    &records,
                )
                .unwrap();
            self.written += 1;
            event
        }
    }

    /// Pruning, test 1: ten thousand own events toward one peer. Nothing is refused, the pair's
    /// stored events and document stay bounded however long the history, the share counters
    /// stay exact (the store audit recomputes them), and the pruned lane still accepts its
    /// newest event (the oracle: a holder of the whole history accepts the same head).
    #[test]
    #[ignore = "ten thousand signed events; run with --ignored"]
    fn ten_thousand_own_events_with_one_peer_stay_bounded() {
        own_events_stay_bounded(10_000);
    }

    #[test]
    fn a_thousand_own_events_with_one_peer_stay_bounded() {
        own_events_stay_bounded(1_000);
    }

    fn own_events_stay_bounded(count: u64) {
        let mut author = Author::new();
        let mut newest;
        let mut largest_document = 0;
        for written in 0..count {
            newest = Some(author.write());
            if written % 100 == 99 {
                let usage = author.store.relationships().usage(author.account).unwrap();
                assert!(
                    usage.event_count <= 3 * 64 + 2,
                    "events stay bounded: {} after {written}",
                    usage.event_count
                );
                let descriptor =
                    super::request_nodes::descriptor(author.account, author.peer).unwrap();
                let document = author
                    .store
                    .documents()
                    .get_relationship(&descriptor)
                    .unwrap()
                    .unwrap();
                largest_document = largest_document.max(document.bytes.len());
                let lane = author
                    .store
                    .relationships()
                    .load_lane(author.account, author.selector())
                    .unwrap()
                    .unwrap();
                let reduced = reduce_relationship_lane(RelationshipLaneInput {
                    selector: author.selector(),
                    governance: &author.governance,
                    events: &lane.events,
                    freeze_openings: &[],
                    manifests: &author.catalog,
                })
                .unwrap();
                assert_eq!(
                    reduced.accepted_head(),
                    newest.as_ref().map(|event| event.unsigned.event_id)
                );
                assert!(reduced.rejected().is_empty() && reduced.buffered().is_empty());
            }
        }
        assert!(
            largest_document < 256 * 1024,
            "document bytes: {largest_document}"
        );
        author.store.audit_relationships_for_tests().unwrap();
    }

    /// A full chain of `count` ordinary events (closing events on top), as records.
    fn chain(author: &mut Author, count: u64) -> Vec<SignedRelationshipEvent> {
        let mut events: Vec<SignedRelationshipEvent> = Vec::new();
        while author.written < count {
            let next = match events.last() {
                None => author.sign(0, 1, None, None, false),
                Some(head) if head.unsigned.id_body.lane_seq == 63 => {
                    let body = &head.unsigned.id_body;
                    author.sign(
                        body.lane_epoch(),
                        64,
                        Some(head.unsigned.event_id),
                        None,
                        true,
                    )
                }
                Some(head) if head.unsigned.id_body.closes_lane_epoch() => author.sign(
                    head.unsigned.id_body.lane_epoch() + 1,
                    1,
                    None,
                    Some(head.unsigned.event_id),
                    false,
                ),
                Some(head) => author.sign(
                    head.unsigned.id_body.lane_epoch(),
                    head.unsigned.id_body.lane_seq + 1,
                    Some(head.unsigned.event_id),
                    None,
                    false,
                ),
            };
            if !next.unsigned.id_body.closes_lane_epoch() {
                author.written += 1;
            }
            events.push(next);
        }
        events
    }

    fn records(events: &[SignedRelationshipEvent]) -> Vec<RelationshipDocumentRecord> {
        events
            .iter()
            .map(|event| RelationshipDocumentRecord::relationship_event(event).unwrap())
            .collect()
    }

    /// The rule keeps the newest two epochs and the closing event opening the older one, and
    /// prunes the settled rest.
    #[test]
    fn settled_epochs_below_the_newest_two_are_pruned_keeping_the_anchor() {
        let mut author = Author::new();
        let events = chain(&mut author, 300);
        let newest = events.last().unwrap().unsigned.id_body.lane_epoch();
        let plan = super::plan(&records(&events)).unwrap();
        for event in &events {
            let body = &event.unsigned.id_body;
            let kept = body.lane_epoch() + 1 >= newest
                || (body.lane_epoch() + 2 == newest && body.closes_lane_epoch());
            assert_eq!(
                !plan.pruned_events.contains(&event.unsigned.event_id),
                kept,
                "{:?}",
                body.lane_position()
            );
        }
    }

    /// Fork evidence is never pruned: a forked epoch is not settled, so it stays whole, and
    /// with it the closing event before it.
    #[test]
    fn a_forked_epoch_is_never_pruned() {
        let mut author = Author::new();
        let mut events = chain(&mut author, 300);
        let fork_at = events
            .iter()
            .find(|event| event.unsigned.id_body.lane_position() == (1, 10))
            .unwrap()
            .clone();
        let body = &fork_at.unsigned.id_body;
        author.written += 1;
        let fork = author.sign(1, 11, Some(fork_at.unsigned.event_id), None, false);
        let _ = body;
        events.push(fork.clone());
        let plan = super::plan(&records(&events)).unwrap();
        for event in &events {
            if event.unsigned.id_body.lane_epoch() == 1 {
                assert!(!plan.pruned_events.contains(&event.unsigned.event_id));
            }
        }
        assert!(!plan.pruned_events.contains(&fork.unsigned.event_id));
    }

    use super::canonical_request as canonical;

    /// A request node record of `sender` with id `marker`, naming `supersedes`.
    fn node(
        sender: AccountId,
        recipient: AccountId,
        marker: u8,
        supersedes: Option<RelationshipEventId>,
    ) -> (RelationshipEventId, RelationshipDocumentRecord) {
        let mut plain = canonical::request(
            sender,
            recipient,
            hub_core::ids::ManifestId::from_bytes([3; 32]),
        );
        plain.request_id = [marker; 16];
        plain.created_at = u64::from(marker);
        plain.ext.supersedes = supersedes.map(RelationshipEventId::into_bytes);
        let id = RelationshipEventId::from_bytes([marker; 32]);
        let record = RelationshipDocumentRecord {
            version: WireVersion::new(),
            record_kind:
                hub_core::relationship_publication::RelationshipDocumentRecordKind::MAILBOX_REQUEST,
            event_id: Some(id),
            freeze_evidence_id: None,
            value: hub_core::relationship_publication::RelationshipDocumentRecordBytes::new(
                encode_canonical_body(&plain).unwrap(),
            )
            .unwrap(),
        };
        (id, record)
    }

    /// An acceptance (or, with `withdraw`, a withdrawal) by `author` of `requested`, at the
    /// given lane position.
    fn acceptance(
        author: &Author,
        requested: RelationshipEventId,
        lane_seq: u32,
        previous: Option<RelationshipEventId>,
        withdraw: bool,
    ) -> SignedRelationshipEvent {
        let (epoch, opened_after) = (0, None);
        let (event_kind, body) = if withdraw {
            (
                RelationshipEventKind::REQUEST_WITHDRAWN,
                encode_canonical_body(&hub_core::relationship::RelationshipRequestWithdrawn {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    request_id: FriendRequestId::from_bytes([1; 16]),
                    peer_account: author.peer,
                    requested_event_id: requested,
                })
                .unwrap(),
            )
        } else {
            (
                RelationshipEventKind::CONTACT_ACCEPTED,
                encode_canonical_body(&hub_core::relationship::RelationshipContactAccepted {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    request_id: FriendRequestId::from_bytes([1; 16]),
                    peer_account: author.peer,
                    requested_event_id: requested,
                })
                .unwrap(),
            )
        };
        let mut parents = vec![requested];
        parents.extend(opened_after);
        parents.sort_unstable();
        let id_body = RelationshipEventIdBody {
            ext: RelationshipEventIdExtensions::at(
                hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                epoch,
                opened_after,
            ),
            version: WireVersion::new(),
            account_id: author.account,
            peer_account: author.peer,
            author_device_id: author.device.device_id(),
            author_device_generation: author.device.generation(),
            author_manifest_id: author.manifest,
            lane_seq,
            previous_event_id: previous,
            causal_parents: RelationshipCausalParents::new(parents).unwrap(),
            created_at_ms: 1,
            event_kind,
            event_body: BoundedBytes::new(body).unwrap(),
        };
        author
            .device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }

    /// Review MAJOR 2: a node a new request superseded (naming the withdrawal that ended it)
    /// stays while an acceptance in a kept epoch names it, and so does that withdrawal, so a
    /// pruned holder gives the acceptance the verdict an unpruned one does (refused as closed,
    /// never waiting on a missing node). Once the acceptance's epoch is pruned, both go.
    #[test]
    fn a_superseded_node_a_kept_event_names_stays_until_that_event_goes() {
        let mut author = Author::new();
        let (first, first_record) = node(author.peer, author.account, 201, None);
        let accepting = acceptance(&author, first, 1, None, false);
        let withdrawal = acceptance(&author, first, 2, Some(accepting.unsigned.event_id), true);
        let (second, second_record) = node(
            author.peer,
            author.account,
            202,
            Some(withdrawal.unsigned.event_id),
        );
        let mut held = vec![accepting.clone(), withdrawal.clone()];
        author.written = 2;
        held.extend(chain_after(&mut author, &withdrawal, 40));
        let with_nodes = |held: &[SignedRelationshipEvent]| {
            let mut records = records(held);
            records.extend([first_record.clone(), second_record.clone()]);
            records
        };
        let plan = super::plan(&with_nodes(&held)).unwrap();
        assert!(!plan.pruned_events.contains(&accepting.unsigned.event_id));
        assert!(!plan.pruned_events.contains(&withdrawal.unsigned.event_id));
        assert!(!plan.pruned_nodes.contains(&first) && !plan.pruned_nodes.contains(&second));
        // Three more epochs: the acceptance's epoch goes, and with it the node only it named
        // and the withdrawal only that node needed.
        let last = held.last().unwrap().clone();
        held.extend(chain_after(&mut author, &last, 300));
        let plan = super::plan(&with_nodes(&held)).unwrap();
        assert!(plan.pruned_events.contains(&accepting.unsigned.event_id));
        assert!(plan.pruned_events.contains(&withdrawal.unsigned.event_id));
        assert!(plan.pruned_nodes.contains(&first));
        assert!(!plan.pruned_nodes.contains(&second));
    }

    /// Review MAJOR 1 (pruning side): an acceptance of a renewed node of a live request is
    /// pinned like one of the live node itself, so a friendship a lagging sibling's renewal
    /// left standing is never pruned away.
    #[test]
    fn an_acceptance_of_a_live_requests_renewed_node_is_pinned() {
        let mut author = Author::new();
        let (first, first_record) = node(author.peer, author.account, 201, None);
        let (renewal, renewal_record) = node(author.peer, author.account, 202, Some(first));
        let accepting = acceptance(&author, first, 1, None, false);
        let mut held = vec![accepting.clone()];
        author.written = 1;
        held.extend(chain_after(&mut author, &accepting, 300));
        let mut records = records(&held);
        records.extend([first_record, renewal_record]);
        let plan = super::plan(&records).unwrap();
        assert!(!plan.pruned_events.contains(&accepting.unsigned.event_id));
        assert!(!plan.pruned_nodes.contains(&first) && !plan.pruned_nodes.contains(&renewal));
    }

    /// The lane after `head`, `count` more ordinary events (closing events on top).
    fn chain_after(
        author: &mut Author,
        head: &SignedRelationshipEvent,
        count: u64,
    ) -> Vec<SignedRelationshipEvent> {
        let mut events: Vec<SignedRelationshipEvent> = Vec::new();
        let target = author.written + count;
        while author.written < target {
            let last = events.last().unwrap_or(head);
            let body = &last.unsigned.id_body;
            let next = if body.lane_seq == 63 {
                author.sign(
                    body.lane_epoch(),
                    64,
                    Some(last.unsigned.event_id),
                    None,
                    true,
                )
            } else if body.closes_lane_epoch() {
                author.sign(
                    body.lane_epoch() + 1,
                    1,
                    None,
                    Some(last.unsigned.event_id),
                    false,
                )
            } else {
                author.sign(
                    body.lane_epoch(),
                    body.lane_seq + 1,
                    Some(last.unsigned.event_id),
                    None,
                    false,
                )
            };
            if !next.unsigned.id_body.closes_lane_epoch() {
                author.written += 1;
            }
            events.push(next);
        }
        events
    }

    /// The first event of `device`'s lane toward the author's peer, with a freeze opening of
    /// it as its head (a removal of that generation).
    fn frozen_lane(
        author: &Author,
        device: &DeviceKeyBundle,
    ) -> (SignedRelationshipEvent, RelationshipDocumentRecord) {
        let body = encode_canonical_body(&RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([2; 16]),
            peer_account: author.peer,
            accepted_event_id: RelationshipEventId::from_bytes([199; 32]),
        })
        .unwrap();
        let id_body = RelationshipEventIdBody {
            ext: RelationshipEventIdExtensions::at(
                hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                0,
                None,
            ),
            version: WireVersion::new(),
            account_id: author.account,
            peer_account: author.peer,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: author.manifest,
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(vec![RelationshipEventId::from_bytes(
                [199; 32],
            )])
            .unwrap(),
            created_at_ms: 1,
            event_kind: RelationshipEventKind::CONTACT_REMOVED,
            event_body: BoundedBytes::new(body).unwrap(),
        };
        let event = device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap();
        let head = hub_core::relationship_smt::RelationshipLaneHead {
            version: WireVersion::new(),
            account_id: author.account,
            device_id: device.device_id(),
            device_generation: device.generation(),
            incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            peer_account: author.peer,
            lane_seq: 1,
            event_id: event.unsigned.event_id,
        };
        let map = hub_core::relationship_smt::RelationshipLaneMap::from_heads(
            std::slice::from_ref(&head),
        )
        .unwrap();
        let key =
            hub_core::relationship_smt::derive_relationship_lane_map_key(&head.key_body()).unwrap();
        let opening = hub_core::relationship_smt::RelationshipLaneFreezeOpening {
            version: WireVersion::new(),
            revoke_governance_op_id: hub_core::ids::GovernanceOpId::from_bytes([7; 32]),
            map_key: key,
            proof: map.opening(key).unwrap(),
            lane_head: head,
        };
        let descriptor = super::request_nodes::descriptor(author.account, author.peer).unwrap();
        (
            event,
            RelationshipDocumentRecord::freeze_opening(&descriptor.id_body, &opening).unwrap(),
        )
    }

    /// M19 L2/L15/L10 (never brick): frozen lanes of removed device generations never pile up
    /// in a pair. Past twice the old candidate-lane bound (512) of removed generations, each
    /// frozen lane goes whole with its opening and the live lane keeps its window.
    #[test]
    fn frozen_lanes_of_removed_generations_are_pruned_whole() {
        let mut author = Author::new();
        let live = chain(&mut author, 200);
        let mut records = records(&live);
        let mut frozen = Vec::new();
        let mut entropy = PatternEntropy(91);
        for generation in 0..1_100_u32 {
            let device = DeviceKeyBundle::generate(generation + 2, &mut entropy).unwrap();
            let (event, opening) = frozen_lane(&author, &device);
            records.push(RelationshipDocumentRecord::relationship_event(&event).unwrap());
            records.push(opening);
            frozen.push(event.unsigned.event_id);
        }
        let plan = super::plan(&records).unwrap();
        assert!(frozen.iter().all(|id| plan.pruned_events.contains(id)));
        assert_eq!(plan.pruned_openings.len(), 1_100);
        let newest = live.last().unwrap();
        assert!(!plan.pruned_events.contains(&newest.unsigned.event_id));
        let kept_live = live
            .iter()
            .filter(|event| !plan.pruned_events.contains(&event.unsigned.event_id))
            .count();
        assert!(kept_live <= 2 * 64 + 1, "{kept_live}");
    }

    /// A frozen lane holding an event a live request pins (the removed device accepted the
    /// live request) stays, as an unfrozen one would.
    #[test]
    fn a_frozen_lane_a_live_request_pins_stays() {
        let author = Author::new();
        let device = DeviceKeyBundle::generate(5, &mut PatternEntropy(61)).unwrap();
        let (first, first_record) = node(author.peer, author.account, 201, None);
        let removed = Author {
            device,
            ..Author::new()
        };
        let accepting = acceptance(&removed, first, 1, None, false);
        let head = hub_core::relationship_smt::RelationshipLaneHead {
            version: WireVersion::new(),
            account_id: removed.account,
            device_id: removed.device.device_id(),
            device_generation: removed.device.generation(),
            incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            peer_account: removed.peer,
            lane_seq: 1,
            event_id: accepting.unsigned.event_id,
        };
        let map = hub_core::relationship_smt::RelationshipLaneMap::from_heads(
            std::slice::from_ref(&head),
        )
        .unwrap();
        let key =
            hub_core::relationship_smt::derive_relationship_lane_map_key(&head.key_body()).unwrap();
        let opening = hub_core::relationship_smt::RelationshipLaneFreezeOpening {
            version: WireVersion::new(),
            revoke_governance_op_id: hub_core::ids::GovernanceOpId::from_bytes([7; 32]),
            map_key: key,
            proof: map.opening(key).unwrap(),
            lane_head: head,
        };
        let descriptor = super::request_nodes::descriptor(author.account, author.peer).unwrap();
        let records = vec![
            RelationshipDocumentRecord::relationship_event(&accepting).unwrap(),
            RelationshipDocumentRecord::freeze_opening(&descriptor.id_body, &opening).unwrap(),
            first_record,
        ];
        let plan = super::plan(&records).unwrap();
        assert!(plan.pruned_events.is_empty() && plan.pruned_openings.is_empty());
    }

    /// The freeze opening of `event`'s lane at `event` (a removal of its device generation).
    fn opening_at(event: &SignedRelationshipEvent) -> RelationshipDocumentRecord {
        let body = &event.unsigned.id_body;
        let head = hub_core::relationship_smt::RelationshipLaneHead {
            version: WireVersion::new(),
            account_id: body.account_id,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
            incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            peer_account: body.peer_account,
            lane_seq: body.lane_seq,
            event_id: event.unsigned.event_id,
        };
        let map = hub_core::relationship_smt::RelationshipLaneMap::from_heads(
            std::slice::from_ref(&head),
        )
        .unwrap();
        let key =
            hub_core::relationship_smt::derive_relationship_lane_map_key(&head.key_body()).unwrap();
        let opening = hub_core::relationship_smt::RelationshipLaneFreezeOpening {
            version: WireVersion::new(),
            revoke_governance_op_id: hub_core::ids::GovernanceOpId::from_bytes([7; 32]),
            map_key: key,
            proof: map.opening(key).unwrap(),
            lane_head: head,
        };
        let descriptor =
            super::request_nodes::descriptor(body.account_id, body.peer_account).unwrap();
        RelationshipDocumentRecord::freeze_opening(&descriptor.id_body, &opening).unwrap()
    }

    /// A removal by `author` of `accepted` at lane sequence one.
    fn removal(author: &Author, accepted: RelationshipEventId) -> SignedRelationshipEvent {
        let body = encode_canonical_body(&RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([1; 16]),
            peer_account: author.peer,
            accepted_event_id: accepted,
        })
        .unwrap();
        let id_body = RelationshipEventIdBody {
            ext: RelationshipEventIdExtensions::at(
                hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                0,
                None,
            ),
            version: WireVersion::new(),
            account_id: author.account,
            peer_account: author.peer,
            author_device_id: author.device.device_id(),
            author_device_generation: author.device.generation(),
            author_manifest_id: author.manifest,
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(vec![accepted]).unwrap(),
            created_at_ms: 1,
            event_kind: RelationshipEventKind::CONTACT_REMOVED,
            event_body: BoundedBytes::new(body).unwrap(),
        };
        author
            .device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }

    /// Every event a kept event names (a held causal parent, or the acceptance a removal ends)
    /// is kept: a pruned holder judges every kept event as an unpruned one does.
    fn assert_closed(plan: &super::Plan) {
        for (id, event) in &plan.events {
            if plan.pruned_events.contains(id) {
                continue;
            }
            for parent in event.unsigned.id_body.causal_parents.as_slice() {
                assert!(
                    !plan.pruned_events.contains(parent),
                    "a kept event names a pruned one"
                );
            }
        }
    }

    /// Review MAJOR 2 (548b534fc): the acceptance a kept removal ends stays even in a frozen
    /// lane of a removed generation, with the lane's opening, though no live request pins it:
    /// the plan reads the records alone, so a retired holder and an unretired one keep the same
    /// records and give every event the same status.
    #[test]
    fn a_frozen_lanes_event_a_kept_removal_names_stays_with_its_opening() {
        let author = Author::new();
        let removed = Author {
            device: DeviceKeyBundle::generate(5, &mut PatternEntropy(63)).unwrap(),
            ..Author::new()
        };
        let (ended, ended_record) = node(author.peer, author.account, 201, None);
        let accepting = acceptance(&removed, ended, 1, None, false);
        let removing = removal(&author, accepting.unsigned.event_id);
        let (renewed, renewed_record) = node(
            author.peer,
            author.account,
            202,
            Some(removing.unsigned.event_id),
        );
        let records = vec![
            RelationshipDocumentRecord::relationship_event(&accepting).unwrap(),
            opening_at(&accepting),
            RelationshipDocumentRecord::relationship_event(&removing).unwrap(),
            ended_record,
            renewed_record,
        ];
        let plan = super::plan(&records).unwrap();
        assert!(!plan.pruned_events.contains(&removing.unsigned.event_id));
        assert!(!plan.pruned_events.contains(&accepting.unsigned.event_id));
        assert!(plan.pruned_openings.is_empty());
        assert!(!plan.pruned_nodes.contains(&ended) && !plan.pruned_nodes.contains(&renewed));
        assert_closed(&plan);
    }

    /// Review MAJOR 2: a frozen lane's openings stay while its account has a kept request node,
    /// since the pair reduction restores a removed device's node from them (`history::restore`):
    /// every holder sees the same openings.
    #[test]
    fn a_frozen_lanes_openings_stay_while_its_account_has_a_kept_node() {
        let author = Author::new();
        let removed = DeviceKeyBundle::generate(6, &mut PatternEntropy(64)).unwrap();
        let (event, opening) = frozen_lane(&author, &removed);
        let (_, own_node) = node(author.account, author.peer, 203, None);
        let records = vec![
            RelationshipDocumentRecord::relationship_event(&event).unwrap(),
            opening,
            own_node,
        ];
        let plan = super::plan(&records).unwrap();
        assert!(plan.pruned_openings.is_empty());
        assert!(!plan.pruned_events.contains(&event.unsigned.event_id));
        // Without the node the lane goes whole, opening included.
        let plan = super::plan(&records[..2]).unwrap();
        assert_eq!(plan.pruned_openings.len(), 1);
        assert!(plan.pruned_events.contains(&event.unsigned.event_id));
    }

    /// Review M2: a stranger's share of the document in request nodes (2,048: a renewal chain of
    /// 1,024 and 1,024 concurrent nodes renewing its newest) is planned in one pass over the
    /// nodes; the old walk of the whole chain per live node took about 10^9 steps here.
    #[test]
    fn a_long_renewal_chain_is_planned_in_one_pass() {
        let author = Author::new();
        let mut records = Vec::new();
        let mut previous: Option<RelationshipEventId> = None;
        let mut tip: Option<RelationshipEventId> = None;
        let mut leaves = Vec::new();
        for index in 0_u32..2_048 {
            let mut plain = canonical::request(
                author.peer,
                author.account,
                hub_core::ids::ManifestId::from_bytes([3; 32]),
            );
            plain.request_id[..4].copy_from_slice(&index.to_be_bytes());
            plain.created_at = u64::from(index) + 1;
            if index < 1_025 {
                plain.ext.supersedes = previous.map(RelationshipEventId::into_bytes);
            } else {
                plain.ext.supersedes = Some(tip.unwrap().into_bytes());
            }
            let mut id = [0_u8; 32];
            id[..4].copy_from_slice(&(index + 1).to_be_bytes());
            let id = RelationshipEventId::from_bytes(id);
            records.push(RelationshipDocumentRecord {
                version: WireVersion::new(),
                record_kind:
                    hub_core::relationship_publication::RelationshipDocumentRecordKind::MAILBOX_REQUEST,
                event_id: Some(id),
                freeze_evidence_id: None,
                value: hub_core::relationship_publication::RelationshipDocumentRecordBytes::new(
                    encode_canonical_body(&plain).unwrap(),
                )
                .unwrap(),
            });
            if index < 1_024 {
                previous = Some(id);
                tip = Some(id);
            } else {
                leaves.push(id);
            }
        }
        let started = std::time::Instant::now();
        let plan = super::plan(&records).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        // The concurrent nodes are live; nothing names the chain they renew, so it goes.
        assert!(leaves.iter().all(|leaf| !plan.pruned_nodes.contains(leaf)));
        assert!(plan.pruned_nodes.contains(&tip.unwrap()));
    }
}
