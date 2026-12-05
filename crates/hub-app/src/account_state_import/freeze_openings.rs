//! A device's removal commits the cutoff of each relationship lane it wrote, and of each peer
//! lane that accepted one of its requests, as the root of a lane map signed into governance
//! (`device_management::relationship_freezes`). The openings that prove each cutoff are written
//! only into the removing device's relationship documents. A device restored after that one is
//! gone holds the removal but none of its openings, so every lane of the removed device would
//! wait for evidence that can no longer arrive, and a backup that device sealed would restore
//! no friend.
//!
//! The openings are a pure function of the committed heads, so they are rebuilt here from the
//! backup's own signed records: the heads the removing device held, derived exactly as it
//! derived them, are kept only when their lane map has the root the account root signed. The
//! lane reducer then checks every rebuilt opening against that root, as it checks any other, so
//! a record signed after the cutoff stays out and nothing is admitted on this module's word.
//!
//! The removing device usually held more than an older backup: lanes other removed devices
//! signed later, a friend's later acceptance. Then no head set of the backup matches. A
//! restatement of the removal already in governance is tried next; without one the removal is
//! returned as unmatched with the heads this backup holds, for the adoption to decide whether
//! to restate it (`HubApp::restate_lost_removal`). A restatement never replaces the removal:
//! a lane that holds the removal's own opening keeps its cutoff.
use super::*;
use hub_core::{
    codec::decode_canonical_body_preserving_unknown,
    ids::{DeviceId, GovernanceOpId, RelationshipEventId},
    mailbox::request::RequestPlain,
    relationship::{RelationshipContactAccepted, SignedRelationshipEvent},
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    relationship_smt::{
        RelationshipLaneFreezeOpening, RelationshipLaneHead, RelationshipLaneMap,
        derive_relationship_lane_map_key,
    },
    wire::{RelationshipEventKind, WireVersion},
};

/// The opening records rebuilt for each peer's relationship document, and the account's
/// removals this backup's records could not match, by whether governance restated them.
#[derive(Default)]
pub(super) struct RebuiltFreezeOpenings {
    pub(super) records: BTreeMap<AccountId, Vec<RelationshipDocumentRecord>>,
    pub(super) unmatched: Vec<UnmatchedRemoval>,
    /// Removals already restated whose restatement this backup does not reproduce either.
    pub(super) unrebuilt_restatements: usize,
}

/// A removal, never restated, whose committed lane heads this backup does not reproduce.
pub(super) struct UnmatchedRemoval {
    pub(super) governance_op_id: GovernanceOpId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    /// The removal's account-core cutoff.
    pub(super) frozen_seq: u64,
    /// The heads of the removed device's lanes and of its requests' acceptance lanes, as this
    /// backup holds them, derived as the removing device derived its own.
    pub(super) heads: Vec<RelationshipLaneHead>,
}

/// The decoded parts of one backed-up relationship document.
struct Pair<'a> {
    relationship: &'a ExportRelationship,
    events: BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    /// Each request node this account sent, by its node id.
    sent_requests: Vec<(RelationshipEventId, RequestPlain)>,
    /// The removals whose openings the backup already carries.
    carried_removals: BTreeSet<GovernanceOpId>,
}

/// Rebuilds the openings of every removal in `governance` (the account's own, complete) that
/// freezes a lane of `relationships` and whose openings the backup does not already carry.
pub(super) fn rebuild(
    owner: AccountId,
    governance: &CompleteGovernance,
    relationships: &[ExportRelationship],
) -> RebuiltFreezeOpenings {
    let pairs: Vec<_> = relationships
        .iter()
        .map(|relationship| decode_pair(owner, relationship))
        .collect();
    let carried: BTreeSet<_> = pairs
        .iter()
        .flat_map(|pair| pair.carried_removals.iter().copied())
        .collect();
    let mut rebuilt = RebuiltFreezeOpenings::default();
    for device in &governance.reduction().devices {
        for generation in &device.generations {
            for freeze in &generation.freezes {
                if carried.contains(&freeze.governance_op_id) {
                    continue;
                }
                let own = own_heads(
                    owner,
                    &pairs,
                    device.device_id,
                    generation.device_generation,
                );
                let acceptors = acceptor_heads(
                    owner,
                    &pairs,
                    device.device_id,
                    generation.device_generation,
                );
                if own.is_empty() && acceptors.is_empty() {
                    continue;
                }
                // The removing device froze a requester's acceptance lane only while that request
                // was still the contact's current one; a request re-sent since replaced it there.
                let with_acceptors: Vec<_> = own.iter().chain(&acceptors).cloned().collect();
                let candidates = if acceptors.is_empty() {
                    vec![with_acceptors]
                } else {
                    vec![with_acceptors, own]
                };
                let restatements: Vec<_> = generation
                    .restatements
                    .iter()
                    .filter(|restatement| restatement.restates.contains(&freeze.governance_op_id))
                    .map(|restatement| &restatement.freeze)
                    .collect();
                let matched = std::iter::once(freeze)
                    .chain(restatements.iter().copied())
                    .filter(|removal| !carried.contains(&removal.governance_op_id))
                    .find_map(|removal| {
                        candidates.iter().find_map(|heads| {
                            let map = RelationshipLaneMap::from_heads(heads).ok()?;
                            (map.root() == removal.relationship_lane_map_root)
                                .then(|| (removal.governance_op_id, heads.clone(), map))
                        })
                    });
                let Some((removal, heads, map)) = matched else {
                    if restatements.is_empty() {
                        rebuilt.unmatched.push(UnmatchedRemoval {
                            governance_op_id: freeze.governance_op_id,
                            device_id: device.device_id,
                            device_generation: generation.device_generation,
                            frozen_seq: freeze.frozen_seq,
                            heads: candidates[0].clone(),
                        });
                    } else if !restatements
                        .iter()
                        .any(|restatement| carried.contains(&restatement.governance_op_id))
                    {
                        rebuilt.unrebuilt_restatements += 1;
                    }
                    continue;
                };
                for head in heads {
                    let peer = if head.account_id == owner {
                        head.peer_account
                    } else {
                        head.account_id
                    };
                    let Some(pair) = pairs
                        .iter()
                        .find(|pair| pair.relationship.descriptor.peer_account == peer)
                    else {
                        continue;
                    };
                    let Some(record) = opening_record(pair, removal, &map, head) else {
                        continue;
                    };
                    rebuilt.records.entry(peer).or_default().push(record);
                }
            }
        }
    }
    rebuilt
}

fn decode_pair(owner: AccountId, relationship: &ExportRelationship) -> Pair<'_> {
    let mut pair = Pair {
        relationship,
        events: BTreeMap::new(),
        sent_requests: Vec::new(),
        carried_removals: BTreeSet::new(),
    };
    for record in relationship.records.as_slice() {
        let bytes = record.value.as_slice();
        if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            if let Ok(event) = decode_canonical_body::<SignedRelationshipEvent>(bytes) {
                pair.events.insert(event.unsigned.event_id, event);
            }
        } else if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            if let (Some(node), Ok((request, _))) = (
                record.event_id,
                decode_canonical_body_preserving_unknown::<RequestPlain>(bytes),
            ) && request.sender == owner
            {
                pair.sent_requests.push((node, request));
            }
        } else if record.record_kind == RelationshipDocumentRecordKind::FREEZE_OPENING
            && let Ok(opening) = decode_canonical_body::<RelationshipLaneFreezeOpening>(bytes)
        {
            pair.carried_removals
                .insert(opening.revoke_governance_op_id);
        }
    }
    pair
}

/// The head of each lane the device wrote: the account's own lanes signed by it.
fn own_heads(
    owner: AccountId,
    pairs: &[Pair<'_>],
    device_id: DeviceId,
    device_generation: u32,
) -> Vec<RelationshipLaneHead> {
    pairs
        .iter()
        .filter_map(|pair| {
            lane_head(pair.events.values().filter(|event| {
                let body = &event.unsigned.id_body;
                body.account_id == owner
                    && body.author_device_id == device_id
                    && body.author_device_generation == device_generation
            }))
        })
        .collect()
}

/// The head of each peer lane that accepted a request the device signed.
fn acceptor_heads(
    owner: AccountId,
    pairs: &[Pair<'_>],
    device_id: DeviceId,
    device_generation: u32,
) -> Vec<RelationshipLaneHead> {
    let mut heads = Vec::new();
    for pair in pairs {
        let peer = pair.relationship.descriptor.peer_account;
        let requested: BTreeSet<_> = pair
            .sent_requests
            .iter()
            .filter(|(_, request)| {
                hub_crypto::mailbox::verify_live_request_signature(request, request.recipient)
                    .is_ok_and(|signer| {
                        signer.device_id == device_id
                            && signer.device_generation == device_generation
                    })
            })
            .map(|(node, _)| *node)
            .collect();
        let lanes: BTreeSet<_> = pair
            .events
            .values()
            .filter(|event| {
                let body = &event.unsigned.id_body;
                body.account_id == peer
                    && body.peer_account == owner
                    && body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED
                    && decode_canonical_body::<RelationshipContactAccepted>(
                        body.event_body.as_slice(),
                    )
                    .is_ok_and(|accepted| requested.contains(&accepted.requested_event_id))
            })
            .map(|event| {
                let body = &event.unsigned.id_body;
                (body.author_device_id, body.author_device_generation)
            })
            .collect();
        heads.extend(
            lanes
                .into_iter()
                .filter_map(|(lane_device, lane_generation)| {
                    lane_head(pair.events.values().filter(|event| {
                        let body = &event.unsigned.id_body;
                        body.account_id == peer
                            && body.peer_account == owner
                            && body.author_device_id == lane_device
                            && body.author_device_generation == lane_generation
                    }))
                }),
        );
    }
    heads
}

/// The last event of one lane's unforked chain from its start, as the lane reducer accepts
/// it: a fork ends the chain at the last event both branches share. The start is the lane's
/// first event, or (ADR 0065) the earliest closing event whose own predecessor is not held,
/// and the chain follows the lane across its epochs.
fn lane_head<'a>(
    events: impl Iterator<Item = &'a SignedRelationshipEvent>,
) -> Option<RelationshipLaneHead> {
    let events: Vec<_> = events.collect();
    let held: BTreeSet<_> = events.iter().map(|event| event.unsigned.event_id).collect();
    let mut successors = BTreeMap::<Option<RelationshipEventId>, Vec<_>>::new();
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
    let mut starts = successors.get(&None)?.clone();
    starts.sort_by_key(|event| hub_core::relationship::event_sort_key(event));
    let mut head = *starts.first()?;
    if starts.get(1).is_some_and(|other| {
        other.unsigned.id_body.lane_position() == head.unsigned.id_body.lane_position()
    }) {
        return None;
    }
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
        let Some(next_start) = starts.iter().find(|start| {
            start.unsigned.id_body.lane_position() > head.unsigned.id_body.lane_position()
                && successors.contains_key(&Some(start.unsigned.event_id))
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
        head = *next_start;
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

fn opening_record(
    pair: &Pair<'_>,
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
    RelationshipDocumentRecord::freeze_opening(&pair.relationship.descriptor, &opening).ok()
}
