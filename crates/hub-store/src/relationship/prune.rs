//! ADR 0065 pruning: a relationship document keeps live state, not history.
//!
//! Every holder (this device, its siblings, the peer) runs the same rule over the records it
//! holds, inside the write that commits new records, so pruned history that comes back with a
//! later commit is pruned again in that same write (the admission floor). Kept, per lane: its
//! newest two epochs, the closing event opening the older one, every epoch holding a pinned event
//! (with its own opening closing event), and every epoch that is not settled (forked, gapped, or
//! not yet followed by the next epoch). Pinned: each requester's live request nodes (those no
//! held node of the same requester supersedes, rule 2.1), and for each of them the first
//! acceptance and the first closure (withdrawal, or removal of a pinned acceptance) per author
//! device. Superseded request nodes are pruned. Freeze openings stay.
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

type Lane = (AccountId, DeviceId, u32);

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
    if reservation.is_none_or(|row| row.publication_gate_count != 0 || row.hold.is_some()) {
        return Ok(None);
    }
    let Some(snapshot) = crate::documents::load_relationship_document_in_write(write, &descriptor)?
    else {
        return Ok(None);
    };
    let mut loaded = RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)?;
    let previous_change_count = loaded.metrics().change_count;
    let records = loaded.records()?;
    let plan = plan(&records)?;
    if plan.pruned_events.is_empty() && plan.pruned_nodes.is_empty() {
        return Ok(None);
    }

    // The document with the kept records only: each record is one deterministic change, so
    // equal kept sets give equal heads on every holder. The kept changes were validated when
    // they arrived and are not validated again.
    let is_kept = |record: &RelationshipDocumentRecord| {
        record
            .event_id
            .is_none_or(|id| !plan.pruned_events.contains(&id) && !plan.pruned_nodes.contains(&id))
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
            let selector = RelationshipLaneSelector {
                event_account: body.account_id,
                peer_account: body.peer_account,
                device_id: body.author_device_id,
                device_generation: body.author_device_generation,
            };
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
                    && (
                        body.account_id,
                        body.author_device_id,
                        body.author_device_generation,
                    ) == (
                        selector.event_account,
                        selector.device_id,
                        selector.device_generation,
                    )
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
        write,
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
}

/// What the rule keeps of `records` and what it prunes.
fn plan(records: &[RelationshipDocumentRecord]) -> Result<Plan, RelationshipStoreError> {
    let mut events = BTreeMap::new();
    // (requester, node id) -> the node it supersedes
    let mut nodes =
        BTreeMap::<RelationshipEventId, (AccountId, Option<RelationshipEventId>)>::new();
    let mut freeze_heads = BTreeSet::new();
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
        }
    }

    // Rule 2.1: a node another held node of the same requester names is superseded.
    let superseded: BTreeSet<_> = nodes
        .values()
        .filter_map(|(sender, named)| {
            named.filter(|named| nodes.get(named).is_some_and(|(owner, _)| owner == sender))
        })
        .collect();
    let live: BTreeSet<_> = nodes
        .keys()
        .filter(|node| !superseded.contains(node))
        .copied()
        .collect();

    // Pins: per live node, the first acceptance and the first closure per author device.
    let mut ordered: Vec<_> = events.values().collect();
    ordered.sort_by_key(|event| hub_core::relationship::event_sort_key(event));
    let mut pinned = BTreeSet::new();
    let mut first = BTreeSet::<(RelationshipEventId, u8, AccountId, DeviceId, u32)>::new();
    let mut acceptances = BTreeSet::new();
    for event in &ordered {
        let body = &event.unsigned.id_body;
        let bytes = body.event_body.as_slice();
        let target = if body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED {
            decode_canonical_body::<RelationshipContactAccepted>(bytes)
                .ok()
                .map(|accepted| (accepted.requested_event_id, 0_u8))
        } else if body.event_kind == RelationshipEventKind::REQUEST_WITHDRAWN {
            decode_canonical_body::<RelationshipRequestWithdrawn>(bytes)
                .ok()
                .map(|withdrawn| (withdrawn.requested_event_id, 1_u8))
        } else {
            None
        };
        if let Some((node, class)) = target
            && live.contains(&node)
            && first.insert((
                node,
                class,
                body.account_id,
                body.author_device_id,
                body.author_device_generation,
            ))
        {
            pinned.insert(event.unsigned.event_id);
            if class == 0 {
                acceptances.insert(event.unsigned.event_id);
            }
        }
    }
    for event in &ordered {
        let body = &event.unsigned.id_body;
        if body.event_kind == RelationshipEventKind::CONTACT_REMOVED
            && let Ok(removed) =
                decode_canonical_body::<RelationshipContactRemoved>(body.event_body.as_slice())
            && acceptances.contains(&removed.accepted_event_id)
            && first.insert((
                removed.accepted_event_id,
                2,
                body.account_id,
                body.author_device_id,
                body.author_device_generation,
            ))
        {
            pinned.insert(event.unsigned.event_id);
        }
    }
    pinned.extend(freeze_heads.iter().copied());

    // Per lane and epoch.
    let mut lanes = BTreeMap::<Lane, BTreeMap<u32, Vec<&SignedRelationshipEvent>>>::new();
    for event in events.values() {
        let body = &event.unsigned.id_body;
        lanes
            .entry((
                body.account_id,
                body.author_device_id,
                body.author_device_generation,
            ))
            .or_default()
            .entry(body.lane_epoch())
            .or_default()
            .push(event);
    }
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
    Ok(Plan {
        events,
        pruned_events,
        pruned_nodes: superseded,
    })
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
                ext: RelationshipEventIdExtensions::at(epoch, opened_after),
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
}
