//! A device removal's lane cutoffs, carried to the friends on the other end of those lanes.
//!
//! A removal signs only the root of its lane map into governance; the openings that prove each
//! lane's cutoff are written into this account's own relationship documents
//! (`device_management::relationship_freezes`). A friend that learns the removal from this
//! account's governance freezes every lane of the removed device, and every acceptance of its
//! requests, until it holds those openings -- and refuses this account's packets as no longer
//! an accepted contact meanwhile. So after each removal this account sends every friend whose
//! pair it froze the openings of the frozen lanes, with the lanes' events up to the cutoffs,
//! through the friend-packet outbox: directly, or through the friend's mailbox while it is away.
//!
//! The receiver admits them on their proof alone, through the same verified gate sibling sync
//! uses (`HubApp::adopt_relationship_records`): only openings of a removal in the sender's own
//! root-verified governance, for lanes of this exact pair, that prove their heads against that
//! removal's root. Nothing else is written, and a refused opening changes nothing.
use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    document::RelationshipDocumentIdBody,
    ids::{AccountId, GovernanceOpId, RelationshipEventId},
    relationship::{RelationshipLaneEvents, SignedRelationshipEvent},
    relationship_freeze_evidence::{
        RELATIONSHIP_FREEZE_EVIDENCE_CONTENT_TYPE, RelationshipFreezeEvidence,
    },
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    relationship_smt::{RelationshipLaneFreezeOpening, RelationshipLaneFreezeOpenings},
    wire::{ContentType, PayloadClass, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_viewbase::{
    RelationshipDocument, RelationshipLaneSelector, ValidatedGovernanceClosure,
    validate_complete_governance,
};

use crate::HubApp;

type EvidenceError = Box<dyn std::error::Error + Send + Sync>;

/// Enqueues, for every friend pair `removal` froze a lane of, that lane's openings and events.
/// Returns the deliveries queued; a pair that cannot be read or sent to is logged and skipped.
pub(crate) fn send_removal_cutoffs(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local: AccountId,
    removal: GovernanceOpId,
) -> Vec<hub_store::OutboxDelivery> {
    let evidence = match removal_evidence(app, local, removal) {
        Ok(evidence) => evidence,
        Err(error) => {
            tracing::warn!(%error, "removal cutoffs: this account's relationship documents are unreadable");
            return Vec::new();
        }
    };
    let Ok(content_type) = ContentType::new(RELATIONSHIP_FREEZE_EVIDENCE_CONTENT_TYPE.to_owned())
    else {
        return Vec::new();
    };
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let mut deliveries = Vec::new();
    for (peer, evidence) in evidence {
        let sent = encode_canonical_body(&evidence)
            .map_err(EvidenceError::from)
            .and_then(|payload| {
                let authority = app.current_manifest_authority(local)?;
                Ok(app.friend_packet_authoring().enqueue_with_payload_class(
                    device,
                    authority,
                    peer,
                    content_type.clone(),
                    PayloadClass::INLINE,
                    &payload,
                    now_ms,
                    &mut OsEntropy,
                )?)
            });
        match sent {
            Ok(delivery) => {
                tracing::info!(
                    peer = %crate::latency_trace::Short(peer.as_bytes()),
                    openings = evidence.openings.len(),
                    "removal cutoffs: sent a friend the cutoffs of a lane a device removal froze"
                );
                app.signal_delivery_retry_for_new_work(local, peer);
                deliveries.push(delivery);
            }
            Err(error) => tracing::warn!(
                peer = %crate::latency_trace::Short(peer.as_bytes()),
                %error,
                "removal cutoffs: a friend's lane cutoffs were not queued"
            ),
        }
    }
    deliveries
}

/// Each friend's evidence for the lanes `removal` froze in this account's pair documents: one
/// per lane, with every opening this account holds for that lane and the lane's events up to
/// their heads.
pub(crate) fn removal_evidence(
    app: &HubApp,
    local: AccountId,
    removal: GovernanceOpId,
) -> Result<Vec<(AccountId, RelationshipFreezeEvidence)>, EvidenceError> {
    let (view, _) = app.friend_view(local, crate::SettleWait::Wait)?;
    let peers: BTreeSet<_> = view
        .checkpoint()
        .frontier
        .documents
        .as_slice()
        .iter()
        .filter_map(|document| document.descriptor.relationship.as_ref())
        .filter(|pair| pair.owner_account == local)
        .map(|pair| pair.peer_account)
        .collect();
    let mut evidence = Vec::new();
    for peer in peers {
        let Some(records) = document_records(app, local, peer)? else {
            continue;
        };
        let (events, openings) = decode_lane_records(&records);
        let frozen: BTreeSet<_> = openings
            .iter()
            .filter(|opening| opening.revoke_governance_op_id == removal)
            .map(selector)
            .collect();
        for lane in frozen {
            let mut lane_openings: Vec<_> = openings
                .iter()
                .filter(|opening| selector(opening) == lane)
                .cloned()
                .collect();
            lane_openings.sort_by_key(|opening| opening.revoke_governance_op_id);
            lane_openings.dedup_by_key(|opening| opening.revoke_governance_op_id);
            let mut path = BTreeMap::new();
            for opening in &lane_openings {
                let mut current = Some(opening.lane_head.event_id);
                while let Some(event_id) = current {
                    let Some(event) = events.get(&event_id) else {
                        break;
                    };
                    if path.insert(event_id, event.clone()).is_some() {
                        break;
                    }
                    current = event.unsigned.id_body.previous_event_id;
                }
            }
            let mut lane_events: Vec<_> = path.into_values().collect();
            lane_events
                .sort_by_key(|event| (event.unsigned.id_body.lane_seq, event.unsigned.event_id));
            evidence.push((
                peer,
                RelationshipFreezeEvidence {
                    version: WireVersion::new(),
                    openings: RelationshipLaneFreezeOpenings::new(lane_openings)?,
                    events: RelationshipLaneEvents::new(lane_events)?,
                    ext: Default::default(),
                },
            ));
        }
    }
    Ok(evidence)
}

impl HubApp {
    /// Admits a friend's `evidence` of its own device removals' lane cutoffs into the pair
    /// document with `peer`, through the verified relationship gate. `sender` is the friend's
    /// root-verified current governance the packet carried, merged first when this device does
    /// not hold it yet (a packet admitted from an accepted contact already merged it). Refused
    /// unless this device already holds the pair, every opening names a removal in the friend's
    /// governance, and its lane is one of the pair. Returns whether the document changed.
    pub(crate) fn adopt_relationship_freeze_evidence(
        &self,
        local: AccountId,
        peer: AccountId,
        sender: Option<&ValidatedGovernanceClosure>,
        evidence: &RelationshipFreezeEvidence,
    ) -> Result<bool, EvidenceError> {
        if document_records(self, local, peer)?.is_none() {
            return Err("relationship freeze evidence for a pair this device does not hold".into());
        }
        if let Some(sender) = sender {
            if sender.account_id() != peer {
                return Err("relationship freeze evidence governance of another account".into());
            }
            self.store().peer_governance().merge_verified_closure(
                local,
                peer,
                sender.operations(),
            )?;
            self.store()
                .manifests()
                .put_trusted(sender.validated_manifest())?;
        }
        let snapshot = self
            .store()
            .peer_governance()
            .snapshot(local, peer)?
            .ok_or("relationship freeze evidence before the friend's governance")?;
        let governance = validate_complete_governance(peer, &snapshot.operations)?;
        let removals: BTreeSet<_> = governance
            .reduction()
            .devices
            .iter()
            .flat_map(|device| &device.generations)
            .flat_map(|generation| {
                generation.freezes.iter().chain(
                    generation
                        .restatements
                        .iter()
                        .map(|restatement| &restatement.freeze),
                )
            })
            .map(|freeze| freeze.governance_op_id)
            .collect();
        let pair = pair_body(local, peer);
        let mut records = Vec::new();
        for opening in evidence.openings.as_slice() {
            let head = &opening.lane_head;
            let in_pair = (head.account_id == peer && head.peer_account == local)
                || (head.account_id == local && head.peer_account == peer);
            if !in_pair || !removals.contains(&opening.revoke_governance_op_id) {
                return Err("relationship freeze evidence outside the friend's removals".into());
            }
            records.push(RelationshipDocumentRecord::freeze_opening(&pair, opening)?);
        }
        for event in evidence.events.as_slice() {
            records.push(RelationshipDocumentRecord::relationship_event(event)?);
        }
        let changed = self.adopt_relationship_records(local, peer, &records)?;
        tracing::info!(
            peer = %crate::latency_trace::Short(peer.as_bytes()),
            openings = evidence.openings.len(),
            changed,
            "removal cutoffs: a friend's lane cutoffs for its device removal verified"
        );
        if changed {
            // The friend is accepted again: room sessions with it re-evaluate its authority
            // and re-dial, so a Space it serves is caught up now, not only on the next session.
            self.notify_scoped_peer_standing_changed(peer);
        }
        Ok(changed)
    }
}

/// Decodes `payload` and admits it ([`HubApp::adopt_relationship_freeze_evidence`]).
pub(crate) fn adopt_payload(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    sender: Option<&ValidatedGovernanceClosure>,
    payload: &[u8],
) -> Result<bool, EvidenceError> {
    let evidence = decode_canonical_body::<RelationshipFreezeEvidence>(payload)?;
    app.adopt_relationship_freeze_evidence(local, peer, sender, &evidence)
}

fn pair_body(local: AccountId, peer: AccountId) -> RelationshipDocumentIdBody {
    RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local,
        peer_account: peer,
        generation: 1,
    }
}

/// The records of this account's pair document with `peer`, when it holds one.
fn document_records(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
) -> Result<Option<Vec<RelationshipDocumentRecord>>, EvidenceError> {
    let body = pair_body(local, peer);
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(body.clone())?;
    let Some(stored) = app.store().documents().get_relationship(&descriptor)? else {
        return Ok(None);
    };
    Ok(Some(
        RelationshipDocument::load(body, &stored.bytes)?.records()?,
    ))
}

fn decode_lane_records(
    records: &[RelationshipDocumentRecord],
) -> (
    BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    Vec<RelationshipLaneFreezeOpening>,
) {
    let mut events = BTreeMap::new();
    let mut openings = Vec::new();
    for record in records {
        let bytes = record.value.as_slice();
        if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            if let Ok(event) = decode_canonical_body::<SignedRelationshipEvent>(bytes) {
                events.insert(event.unsigned.event_id, event);
            }
        } else if record.record_kind == RelationshipDocumentRecordKind::FREEZE_OPENING
            && let Ok(opening) = decode_canonical_body::<RelationshipLaneFreezeOpening>(bytes)
        {
            openings.push(opening);
        }
    }
    (events, openings)
}

fn selector(opening: &RelationshipLaneFreezeOpening) -> RelationshipLaneSelector {
    let head = &opening.lane_head;
    RelationshipLaneSelector {
        event_account: head.account_id,
        peer_account: head.peer_account,
        device_id: head.device_id,
        device_generation: head.device_generation,
    }
}
