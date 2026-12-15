//! Rebuild relationship freeze openings from a backup only when its candidate heads reproduce
//! a root already committed by governance. An original opening still takes precedence in the
//! reducer over one proved by a signed historical restatement. A missing proof leaves the
//! affected lane waiting for evidence.

use super::*;
use hub_core::{
    codec::decode_canonical_body_preserving_unknown,
    ids::{DeviceId, GovernanceOpId, RelationshipEventId, RelationshipFreezeEvidenceId},
    mailbox::request::RequestPlain,
    relationship::{RelationshipContactAccepted, SignedRelationshipEvent},
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    relationship_smt::{
        RelationshipLaneFreezeOpening, RelationshipLaneHead, RelationshipLaneMap,
        derive_relationship_lane_map_key,
    },
    wire::{RelationshipEventKind, SparseMerkleRoot, WireVersion},
};
use std::collections::{HashMap, HashSet};

type Generation = (DeviceId, u32);
type Lane = (AccountId, AccountId, DeviceId, u32, RelationshipEventId);
type CarriedOpenings = HashMap<
    GovernanceOpId,
    Vec<(
        Lane,
        RelationshipFreezeEvidenceId,
        RelationshipLaneFreezeOpening,
    )>,
>;

#[derive(Default)]
pub(super) struct RebuiltFreezeOpenings {
    pub(super) records: BTreeMap<AccountId, Vec<RelationshipDocumentRecord>>,
    pub(super) proved: HashSet<RelationshipFreezeEvidenceId>,
    pub(super) unresolved: HashMap<AccountId, usize>,
    pub(super) lane_counts: HashMap<AccountId, usize>,
}

#[derive(Default)]
struct GenerationLanes {
    own: HashSet<Lane>,
    acceptors: HashSet<Lane>,
}

pub(super) fn rebuild(
    owner: AccountId,
    governance: Option<&CompleteGovernance>,
    relationships: &[ExportRelationship],
) -> RebuiltFreezeOpenings {
    let mut rebuilt = RebuiltFreezeOpenings::default();
    let mut by_generation = HashMap::new();
    let mut heads = HashMap::new();
    let mut carried = HashMap::new();
    let pairs: HashMap<_, _> = relationships
        .iter()
        .map(|pair| (pair.descriptor.peer_account, pair))
        .collect();
    for (&peer, pair) in &pairs {
        let count = index_pair(
            owner,
            peer,
            pair,
            &mut by_generation,
            &mut heads,
            &mut carried,
        );
        rebuilt.lane_counts.insert(peer, count);
    }
    let Some(governance) = governance else {
        rebuilt.unresolved.extend(
            rebuilt
                .lane_counts
                .iter()
                .map(|(&peer, &lanes)| (peer, lanes.max(1))),
        );
        return rebuilt;
    };

    for device in &governance.reduction().devices {
        for generation in &device.generations {
            let Some(lanes) = by_generation.get(&(device.device_id, generation.device_generation))
            else {
                continue;
            };
            if generation.freezes.is_empty() {
                continue;
            }
            let collect_heads = |lanes: &HashSet<Lane>| {
                lanes
                    .iter()
                    .filter_map(|lane| heads.get(lane).cloned())
                    .collect::<Vec<_>>()
            };
            let own = collect_heads(&lanes.own);
            let mut all = collect_heads(&lanes.acceptors);
            all.extend(own.iter().cloned());
            let mut candidates = Vec::new();
            if !lanes.acceptors.is_empty()
                && all.len() == lanes.own.len() + lanes.acceptors.len()
                && let Ok(map) = RelationshipLaneMap::from_heads(&all)
            {
                candidates.push((true, all, map));
            }
            if own.len() == lanes.own.len()
                && let Ok(map) = RelationshipLaneMap::from_heads(&own)
            {
                candidates.push((false, own, map));
            }

            let mut restatements = HashMap::<_, Vec<_>>::new();
            for restatement in &generation.restatements {
                for &original in &restatement.restates {
                    restatements
                        .entry(original)
                        .or_default()
                        .push(&restatement.freeze);
                }
            }
            let mut missing_own = 0;
            let mut missing_acceptors = 0;
            let mut carried_coverage = HashMap::<Lane, usize>::new();
            let mut reconstructed = HashSet::new();
            let mut verified_openings = HashMap::new();
            for freeze in &generation.freezes {
                let constraints = std::iter::once(freeze).chain(
                    restatements
                        .get(&freeze.governance_op_id)
                        .into_iter()
                        .flatten()
                        .copied(),
                );
                let mut own_covered = lanes.own.is_empty();
                let mut acceptors_covered = lanes.acceptors.is_empty();
                for constraint in constraints.clone() {
                    let Some((includes_acceptors, heads, map)) =
                        candidates.iter().find(|(includes_acceptors, _, map)| {
                            (*includes_acceptors || !own_covered)
                                && map.root() == constraint.relationship_lane_map_root
                        })
                    else {
                        continue;
                    };
                    own_covered = true;
                    acceptors_covered |= *includes_acceptors;
                    let id = constraint.governance_op_id;
                    if reconstructed.insert(id) {
                        let held = verified_openings.entry(id).or_insert_with(|| {
                            proved_lanes(&carried, id, map.root(), &mut rebuilt.proved)
                        });
                        for head in heads {
                            let lane = head_lane(head);
                            if held.contains(&lane) {
                                continue;
                            }
                            let peer = lane_peer(owner, lane);
                            if let Some(record) =
                                opening_record(pairs[&peer], id, map, head.clone())
                            {
                                rebuilt.proved.extend(record.freeze_evidence_id);
                                rebuilt.records.entry(peer).or_default().push(record);
                            } else {
                                *rebuilt.unresolved.entry(peer).or_default() += 1;
                            }
                        }
                    }
                    if own_covered && acceptors_covered {
                        break;
                    }
                }
                missing_own += usize::from(!own_covered);
                missing_acceptors += usize::from(!acceptors_covered);
                if !own_covered || !acceptors_covered {
                    let mut covered = HashSet::new();
                    for constraint in constraints {
                        let id = constraint.governance_op_id;
                        let held = verified_openings.entry(id).or_insert_with(|| {
                            proved_lanes(
                                &carried,
                                id,
                                constraint.relationship_lane_map_root,
                                &mut rebuilt.proved,
                            )
                        });
                        covered.extend(held.iter().copied());
                    }
                    for lane in covered {
                        if (lane.0 == owner && !own_covered)
                            || (lane.0 != owner && !acceptors_covered)
                        {
                            *carried_coverage.entry(lane).or_default() += 1;
                        }
                    }
                }
            }
            for &lane in lanes.own.union(&lanes.acceptors) {
                let required = if lane.0 == owner {
                    missing_own
                } else {
                    missing_acceptors
                };
                let missing = required - carried_coverage.get(&lane).copied().unwrap_or_default();
                if missing > 0 {
                    *rebuilt
                        .unresolved
                        .entry(lane_peer(owner, lane))
                        .or_default() += missing;
                }
            }
        }
    }
    rebuilt
}

fn head_lane(head: &RelationshipLaneHead) -> Lane {
    (
        head.account_id,
        head.peer_account,
        head.device_id,
        head.device_generation,
        head.incarnation,
    )
}

fn lane_peer(owner: AccountId, lane: Lane) -> AccountId {
    if lane.0 == owner { lane.1 } else { lane.0 }
}

fn proved_lanes(
    carried: &CarriedOpenings,
    id: GovernanceOpId,
    root: SparseMerkleRoot,
    proved: &mut HashSet<RelationshipFreezeEvidenceId>,
) -> HashSet<Lane> {
    carried
        .get(&id)
        .into_iter()
        .flatten()
        .filter_map(|(lane, evidence_id, opening)| {
            if !opening.verify_membership_for_root(root).unwrap_or(false) {
                return None;
            }
            proved.insert(*evidence_id);
            Some(*lane)
        })
        .collect()
}

/// Scan a peer's records once. The same acceptor lane can prove requests by several
/// device generations, but its chain and the request signatures only need reading once.
fn index_pair(
    owner: AccountId,
    peer: AccountId,
    pair: &ExportRelationship,
    by_generation: &mut HashMap<Generation, GenerationLanes>,
    heads: &mut HashMap<Lane, RelationshipLaneHead>,
    carried: &mut CarriedOpenings,
) -> usize {
    let mut lanes: HashMap<Lane, Vec<SignedRelationshipEvent>> = HashMap::new();
    let mut requests = HashMap::new();
    let mut openings = Vec::new();
    for record in pair.records.as_slice() {
        let bytes = record.value.as_slice();
        if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            if let Ok(event) = decode_canonical_body::<SignedRelationshipEvent>(bytes) {
                let body = &event.unsigned.id_body;
                if (body.account_id, body.peer_account) == (owner, peer)
                    || (body.account_id, body.peer_account) == (peer, owner)
                {
                    let lane = (
                        body.account_id,
                        body.peer_account,
                        body.author_device_id,
                        body.author_device_generation,
                        body.incarnation(),
                    );
                    lanes.entry(lane).or_default().push(event);
                }
            }
        } else if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            if let (Some(node), Ok((request, _))) = (
                record.event_id,
                decode_canonical_body_preserving_unknown::<RequestPlain>(bytes),
            ) && request.sender == owner
                && request.recipient == peer
                && let Ok(signer) =
                    hub_crypto::mailbox::verify_live_request_signature(&request, peer)
            {
                requests.insert(node, (signer.device_id, signer.device_generation));
            }
        } else if record.record_kind == RelationshipDocumentRecordKind::FREEZE_OPENING
            && let Some(id) = record.freeze_evidence_id
            && let Ok(opening) = decode_canonical_body::<RelationshipLaneFreezeOpening>(bytes)
        {
            openings.push((id, opening));
        }
    }
    let held: HashMap<_, _> = lanes
        .values()
        .flatten()
        .map(|event| (event.unsigned.event_id, event))
        .collect();
    for (id, opening) in openings {
        let head = &opening.lane_head;
        if let Some(event) = held.get(&head.event_id)
            && head.validate_event(event).is_ok()
        {
            carried
                .entry(opening.revoke_governance_op_id)
                .or_default()
                .push((head_lane(head), id, opening));
        }
    }
    for (&lane, events) in &lanes {
        if lane.0 == owner {
            by_generation
                .entry((lane.2, lane.3))
                .or_default()
                .own
                .insert(lane);
        } else {
            for event in events {
                let body = &event.unsigned.id_body;
                if body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED
                    && let Ok(accepted) = decode_canonical_body::<RelationshipContactAccepted>(
                        body.event_body.as_slice(),
                    )
                    && let Some(generation) = requests.get(&accepted.requested_event_id)
                {
                    by_generation
                        .entry(*generation)
                        .or_default()
                        .acceptors
                        .insert(lane);
                }
            }
        }
        if let Some(head) = lane_head(events.iter()) {
            heads.insert(lane, head);
        }
    }
    lanes.len()
}

/// The last event of one lane's unforked chain from its start, as the lane reducer accepts
/// it: a fork ends the chain at the last event both branches share. The start is the lane's
/// first event, or (ADR 0065) the earliest closing event whose own predecessor is not held,
/// and the chain follows the lane across its epochs.
fn lane_head<'a>(
    events: impl Iterator<Item = &'a SignedRelationshipEvent>,
) -> Option<RelationshipLaneHead> {
    let events: Vec<_> = events.collect();
    let held: HashSet<_> = events.iter().map(|event| event.unsigned.event_id).collect();
    let mut successors = HashMap::<Option<RelationshipEventId>, Vec<_>>::new();
    for event in &events {
        let predecessor = event
            .unsigned
            .id_body
            .lane_predecessor()
            .filter(|previous| {
                held.contains(previous) || !event.unsigned.id_body.closes_lane_epoch()
            });
        successors.entry(predecessor).or_default().push(*event);
    }
    let starts = ordered_starts(successors.get(&None)?.clone());
    let mut starts = starts.chunk_by(|left, right| {
        left.unsigned.id_body.lane_position() == right.unsigned.id_body.lane_position()
    });
    let &[mut head] = starts.next()? else {
        return None;
    };
    loop {
        while let Some(&[next]) = successors
            .get(&Some(head.unsigned.event_id))
            .map(Vec::as_slice)
        {
            if !hub_core::relationship::follows(&head.unsigned.id_body, &next.unsigned.id_body) {
                break;
            }
            head = next;
        }
        // A later segment starts at a closing event past this chain's end (the holder lacks
        // the events between); one that does not open its next epoch stays a lone start.
        let Some(next_start) = starts.find_map(|group| {
            if group[0].unsigned.id_body.lane_position() <= head.unsigned.id_body.lane_position() {
                return None;
            }
            group
                .iter()
                .copied()
                .filter(|start| successors.contains_key(&Some(start.unsigned.event_id)))
                .min_by_key(|start| start.unsigned.event_id)
        }) else {
            break;
        };
        // As the lane reducer: the start must lie past the chain's end (the chain holding its
        // own place or the one before it is fork evidence), and a forked chain ends here.
        let (epoch, seq) = next_start.unsigned.id_body.lane_position();
        if head.unsigned.id_body.lane_position() >= (epoch, seq.saturating_sub(1))
            || successors
                .get(&Some(head.unsigned.event_id))
                .is_some_and(|next| next.len() > 1)
        {
            break;
        }
        head = next_start;
    }
    let body = &head.unsigned.id_body;
    Some(RelationshipLaneHead {
        version: WireVersion::new(),
        account_id: body.account_id,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
        peer_account: body.peer_account,
        incarnation: body.incarnation(),
        lane_seq: body.lane_seq,
        event_id: head.unsigned.event_id,
    })
}

/// Orders fixed-width lane positions in eight stable byte passes. Events sharing a
/// position stay together so the chain walk can detect forks and resolve ordering by ID.
fn ordered_starts(mut starts: Vec<&SignedRelationshipEvent>) -> Vec<&SignedRelationshipEvent> {
    if starts.len() < 2 {
        return starts;
    }
    let mut scratch = starts.clone();
    for byte in 0..8 {
        let bucket = |event: &SignedRelationshipEvent| {
            let (epoch, seq) = event.unsigned.id_body.lane_position();
            let position = (u64::from(epoch) << 32) | u64::from(seq);
            usize::from(position.to_le_bytes()[byte])
        };
        let mut offsets = [0; 256];
        for event in &starts {
            offsets[bucket(event)] += 1;
        }
        let mut consumed = 0;
        for offset in &mut offsets {
            let count = *offset;
            *offset = consumed;
            consumed += count;
        }
        for &event in &starts {
            let offset = &mut offsets[bucket(event)];
            scratch[*offset] = event;
            *offset += 1;
        }
        std::mem::swap(&mut starts, &mut scratch);
    }
    starts
}

fn opening_record(
    relationship: &ExportRelationship,
    revoke_governance_op_id: GovernanceOpId,
    map: &RelationshipLaneMap,
    head: RelationshipLaneHead,
) -> Option<RelationshipDocumentRecord> {
    let map_key = derive_relationship_lane_map_key(&head.key_body()).ok()?;
    let opening = RelationshipLaneFreezeOpening {
        version: WireVersion::new(),
        revoke_governance_op_id,
        map_key,
        proof: map.opening(map_key).ok()?,
        lane_head: head,
    };
    RelationshipDocumentRecord::freeze_opening(&relationship.descriptor, &opening).ok()
}
