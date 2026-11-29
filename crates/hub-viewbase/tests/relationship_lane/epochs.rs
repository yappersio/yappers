//! ADR 0065: a lane continues past one epoch's 64 events through signed closing events.
use hub_core::relationship::{RelationshipEventIdExtensions, RelationshipLaneClosed};

use super::*;

impl Fixture {
    /// One event of this fixture's lane at `(epoch, sequence)`: a removal, or the epoch's
    /// closing event when `closing`, signed by `signer` (the lane's own device by default).
    #[allow(clippy::too_many_arguments)]
    fn epoch_event_signed_by(
        &self,
        signer: &DeviceKeyBundle,
        manifest_id: ManifestId,
        epoch: u32,
        sequence: u32,
        previous: Option<RelationshipEventId>,
        opened_after: Option<RelationshipEventId>,
        closing: bool,
        marker: u8,
    ) -> SignedRelationshipEvent {
        let mut parents = vec![RelationshipEventId::from_bytes([199; 32])];
        parents.extend(opened_after);
        parents.sort_unstable();
        let (event_kind, event_body) = if closing {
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
            (
                RelationshipEventKind::CONTACT_REMOVED,
                encode_canonical_body(&RelationshipContactRemoved {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    request_id: FriendRequestId::from_bytes([marker; 16]),
                    peer_account: self.peer,
                    accepted_event_id: RelationshipEventId::from_bytes([199; 32]),
                })
                .unwrap(),
            )
        };
        let body = RelationshipEventIdBody {
            ext: RelationshipEventIdExtensions::at(epoch, opened_after),
            version: WireVersion::new(),
            account_id: self.root.account_id(),
            peer_account: self.peer,
            author_device_id: self.device.device_id(),
            author_device_generation: 1,
            author_manifest_id: manifest_id,
            lane_seq: sequence,
            previous_event_id: previous,
            causal_parents: RelationshipCausalParents::new(parents).unwrap(),
            created_at_ms: u64::from(marker),
            event_kind,
            event_body: BoundedBytes::new(event_body).unwrap(),
        };
        let event_id = derive_relationship_event_id(&body).unwrap();
        signer
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id,
                id_body: body,
            })
            .unwrap()
    }

    fn epoch_event(
        &self,
        epoch: u32,
        sequence: u32,
        previous: Option<RelationshipEventId>,
        opened_after: Option<RelationshipEventId>,
        closing: bool,
        marker: u8,
    ) -> SignedRelationshipEvent {
        self.epoch_event_signed_by(
            &self.device,
            self.manifest_id,
            epoch,
            sequence,
            previous,
            opened_after,
            closing,
            marker,
        )
    }

    /// `count` ordinary events as the lane's device writes them: each epoch closes once its
    /// 63rd event is written, so the closing events come on top of `count`.
    fn epoch_chain(&self, count: usize) -> Vec<SignedRelationshipEvent> {
        let mut events: Vec<SignedRelationshipEvent> = Vec::new();
        let mut written = 0;
        while written < count {
            let head = events.last();
            let (epoch, sequence, previous, opened_after) = match head {
                None => (0, 1, None, None),
                Some(head) if head.unsigned.id_body.closes_lane_epoch() => (
                    head.unsigned.id_body.lane_epoch() + 1,
                    1,
                    None,
                    Some(id(head)),
                ),
                Some(head) => (
                    head.unsigned.id_body.lane_epoch(),
                    head.unsigned.id_body.lane_seq + 1,
                    Some(id(head)),
                    None,
                ),
            };
            let closing = sequence == 64;
            events.push(self.epoch_event(
                epoch,
                sequence,
                previous,
                opened_after,
                closing,
                (events.len() % 251) as u8,
            ));
            if !closing {
                written += 1;
            }
        }
        events
    }
}

fn closing_of(events: &[SignedRelationshipEvent], epoch: u32) -> SignedRelationshipEvent {
    events
        .iter()
        .find(|event| {
            event.unsigned.id_body.closes_lane_epoch()
                && event.unsigned.id_body.lane_epoch() == epoch
        })
        .unwrap()
        .clone()
}

fn epoch_events(events: &[SignedRelationshipEvent], epoch: u32) -> Vec<SignedRelationshipEvent> {
    events
        .iter()
        .filter(|event| event.unsigned.id_body.lane_epoch() == epoch)
        .cloned()
        .collect()
}

/// Test 1 (lane level): two hundred events of one device toward one peer all count, in any
/// input order, and the head is the newest; a carrier of the newest epoch alone, starting at
/// the previous epoch's closing event, accepts the same newest events.
#[test]
fn a_lane_continues_through_epochs_in_any_order() {
    let fixture = Fixture::new();
    let events = fixture.epoch_chain(200);
    assert_eq!(events.last().unwrap().unsigned.id_body.lane_epoch(), 3);
    let forward = fixture.reduce(&events, &[], &fixture.governance);
    let mut reversed = events.clone();
    reversed.reverse();
    let backward = fixture.reduce(&reversed, &[], &fixture.governance);
    assert_eq!(forward, backward);
    assert!(!forward.overflowed());
    assert_eq!(forward.accepted().len(), events.len());
    assert!(forward.rejected().is_empty() && forward.buffered().is_empty());
    assert_eq!(forward.accepted_head(), Some(id(events.last().unwrap())));

    let mut carrier = vec![closing_of(&events, 2)];
    carrier.extend(epoch_events(&events, 3));
    let truncated = fixture.reduce(&carrier, &[], &fixture.governance);
    assert_eq!(truncated.accepted().len(), carrier.len());
    assert_eq!(truncated.accepted_head(), forward.accepted_head());
}

/// Test 2: a holder of the previous epoch that lacks its closing event holds the next epoch
/// back, naming the closing event it waits for; once that arrives, the epoch counts.
#[test]
fn a_missing_closing_event_holds_the_next_epoch_until_fetched() {
    let fixture = Fixture::new();
    let events = fixture.epoch_chain(80);
    let closing = closing_of(&events, 0);
    let without: Vec<_> = events
        .iter()
        .filter(|event| id(event) != id(&closing))
        .cloned()
        .collect();
    let waiting = fixture.reduce(&without, &[], &fixture.governance);
    assert_eq!(waiting.accepted().len(), 63);
    let first_of_next = epoch_events(&events, 1).remove(0);
    assert!(waiting.buffered().iter().any(|item| {
        item.event_id == id(&first_of_next)
            && item.reason
                == RelationshipLaneBufferReason::MissingPredecessor {
                    predecessor: id(&closing),
                }
    }));
    let fetched = fixture.reduce(&events, &[], &fixture.governance);
    assert_eq!(fetched.accepted().len(), events.len());
}

/// Test 3: a later epoch's first event that names no closing event is refused, a closing event
/// with an event after it in its epoch ends the lane there, and a closing event signed by any
/// key but the lane device's own is refused with all that follows it.
#[test]
fn only_a_lanes_own_closing_at_the_end_of_its_epoch_opens_the_next() {
    let fixture = Fixture::new();
    let events = fixture.epoch_chain(63);
    let head = events.last().unwrap().clone();

    // The next epoch's first event without the closing parent is not canonical.
    let mut unnamed = fixture.epoch_event(1, 1, None, Some(id(&head)), false, 1);
    unnamed.unsigned.id_body.ext = RelationshipEventIdExtensions::at(1, None);
    let mut input = events.clone();
    input.push(unnamed.clone());
    let refused = fixture.reduce(&input, &[], &fixture.governance);
    assert!(refused.rejected().iter().any(|item| {
        item.event_id == id(&unnamed)
            && item.reason == RelationshipLaneRejectionReason::InvalidCanonicalEvent
    }));

    // A closing event early in its epoch is the last of it: nothing follows it there.
    let early_close = fixture.epoch_event(0, 2, Some(id(&events[0])), None, true, 2);
    let after_close = fixture.epoch_event(0, 3, Some(id(&early_close)), None, false, 3);
    let reduced = fixture.reduce(
        &[events[0].clone(), early_close.clone(), after_close.clone()],
        &[],
        &fixture.governance,
    );
    assert_eq!(
        accepted_ids(&reduced),
        vec![id(&events[0]), id(&early_close)]
    );
    assert!(reduced.rejected().iter().any(|item| {
        item.event_id == id(&after_close)
            && matches!(
                item.reason,
                RelationshipLaneRejectionReason::InvalidPredecessor { .. }
            )
    }));

    // Only the lane's own device closes it: another key's closing event, and the epoch begun
    // at it, never count.
    let mut forged = fixture.epoch_event(0, 64, Some(id(&head)), None, true, 4);
    forged.device_signature = tamper(forged.device_signature);
    let next = fixture.epoch_event(1, 1, None, Some(id(&forged)), false, 5);
    let mut input = events.clone();
    input.extend([forged.clone(), next.clone()]);
    let reduced = fixture.reduce(&input, &[], &fixture.governance);
    assert_eq!(reduced.accepted().len(), events.len());
    assert!(reduced.rejected().iter().any(|item| {
        item.event_id == id(&forged)
            && item.reason == RelationshipLaneRejectionReason::InvalidSignature
    }));
    assert!(
        reduced
            .rejected()
            .iter()
            .any(|item| item.event_id == id(&next))
    );
}

/// Two closing events of one epoch are a fork: the epoch stops at what they share and no
/// later epoch counts, the same as one continuous lane.
#[test]
fn forked_closing_events_end_the_lane_at_their_common_prefix() {
    let fixture = Fixture::new();
    // Two closing events at sequence 63 keep the epoch within its 64 events (65 would be an
    // overflowing lane, denied whole).
    let events = fixture.epoch_chain(62);
    let head = events.last().unwrap().clone();
    let left = fixture.epoch_event(0, 63, Some(id(&head)), None, true, 6);
    let right = fixture.epoch_event(0, 63, Some(id(&head)), None, true, 7);
    let next = fixture.epoch_event(1, 1, None, Some(id(&left)), false, 8);
    let mut input = events.clone();
    input.extend([left, right, next.clone()]);
    let reduced = fixture.reduce(&input, &[], &fixture.governance);
    assert!(!reduced.overflowed());
    assert_eq!(reduced.accepted().len(), events.len());
    assert_eq!(reduced.accepted_head(), Some(id(&head)));
    assert!(
        reduced
            .rejected()
            .iter()
            .any(|item| item.event_id == id(&next))
    );
}

/// A manifest change strands no lane: an event under a new manifest cannot extend the epoch
/// begun under the old one, but the device closes the epoch under the old manifest and the next
/// epoch starts under the new one.
#[test]
fn a_manifest_change_continues_in_a_new_epoch() {
    let fixture = Fixture::new();
    let second = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[41; 32], [42; 32], [43; 32]],
            index: 0,
        },
    )
    .unwrap();
    let add = fixture
        .root
        .authorize_device(
            &second,
            IrohEndpointId::from_bytes([44; 32]),
            refs([governance_id(&fixture.authorize)]),
            1,
        )
        .unwrap();
    let operations = [fixture.authorize.clone(), add];
    let governance = validate_complete_governance(fixture.root.account_id(), &operations).unwrap();
    let manifest = governance.reduction().manifest.clone().unwrap();
    assert_ne!(manifest.manifest_id, fixture.manifest_id);
    let mut fixture = fixture;
    fixture
        .catalog
        .validate_and_insert(&manifest, &operations)
        .unwrap();

    let first = fixture.epoch_event(0, 1, None, None, false, 1);
    let stuck = fixture.epoch_event_signed_by(
        &fixture.device,
        manifest.manifest_id,
        0,
        2,
        Some(id(&first)),
        None,
        false,
        2,
    );
    let reduced = fixture.reduce(&[first.clone(), stuck.clone()], &[], &governance);
    assert!(reduced.rejected().iter().any(|item| {
        item.event_id == id(&stuck)
            && item.reason == RelationshipLaneRejectionReason::ChangedAuthorizationAnchor
    }));

    let closing = fixture.epoch_event(0, 2, Some(id(&first)), None, true, 3);
    let renewed = fixture.epoch_event_signed_by(
        &fixture.device,
        manifest.manifest_id,
        1,
        1,
        None,
        Some(id(&closing)),
        false,
        4,
    );
    let reduced = fixture.reduce(&[first, closing, renewed.clone()], &[], &governance);
    assert_eq!(reduced.accepted().len(), 3);
    assert_eq!(reduced.accepted_head(), Some(id(&renewed)));
}

/// ADR 0065: holding the previous epoch's closing event is enough to follow the next epoch. A
/// holder that missed the end of an epoch (its last decisions never arrived) keeps the part it
/// holds and follows the next epoch from the closing event, instead of waiting forever for
/// events no later proof carries.
#[test]
fn a_holder_missing_the_end_of_an_epoch_follows_the_next_from_its_closing_event() {
    let fixture = Fixture::new();
    let events = fixture.epoch_chain(80);
    let closing = closing_of(&events, 0);
    let held: Vec<_> = events
        .iter()
        .filter(|event| {
            let (epoch, seq) = event.unsigned.id_body.lane_position();
            epoch == 1 || seq <= 40 || id(event) == id(&closing)
        })
        .cloned()
        .collect();
    let reduced = fixture.reduce(&held, &[], &fixture.governance);
    assert_eq!(reduced.accepted().len(), held.len());
    assert_eq!(reduced.accepted_head(), Some(id(events.last().unwrap())));

    // A second closing event of that epoch with an epoch begun at it is fork evidence:
    // nothing counts after the part both histories share.
    let other = fixture.epoch_event(
        0,
        64,
        Some(RelationshipEventId::from_bytes([5; 32])),
        None,
        true,
        9,
    );
    let other_next = fixture.epoch_event(1, 1, None, Some(id(&other)), false, 10);
    let mut forked = held.clone();
    forked.extend([other, other_next]);
    let reduced = fixture.reduce(&forked, &[], &fixture.governance);
    assert_eq!(reduced.accepted().len(), 40);
}
