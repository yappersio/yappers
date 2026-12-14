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
//! One packet bundles a friend's lanes; a lane with more openings than one entry holds travels
//! as several entries, each adopted on its own.
//!
//! The receiver admits each lane on its proof alone: every opening must name a removal in the
//! sender's root-verified governance, sit on a lane of this exact pair, and prove its head
//! against that removal's root, before anything is written; the lane then goes through the same
//! verified gate sibling sync uses (`HubApp::adopt_relationship_records`). A friend this device
//! no longer holds as accepted is admitted that way only while the pair still holds a standing
//! friendship in its signed records, no block, and no ending on this account's own lanes
//! ([`HubApp::freeze_evidence_bypass_allowed`]).
//!
//! Before the restore step removes old devices, every friendship that rests only on a request
//! or acceptance a removed device signed is re-synced first
//! ([`HubApp::resync_friends_before_removal`]): the friend's re-sync acceptance anchors it on
//! this device, and its history brings the removed devices' lanes the friend holds, so the
//! removal's map covers them.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{LazyLock, Mutex, PoisonError},
    time::{Duration, Instant},
};

use hub_core::{
    codec::{
        decode_canonical_body, decode_canonical_body_preserving_unknown, encode_canonical_body,
    },
    document::RelationshipDocumentIdBody,
    ids::{AccountId, DeviceId, GovernanceOpId, RelationshipEventId},
    limits::{
        INLINE_PLAINTEXT_PAYLOAD_BYTES, RELATIONSHIP_FREEZE_OPENING_BYTES,
        RELATIONSHIP_FREEZE_OPENINGS, RELATIONSHIP_LANE_EVENTS, SIGNED_RELATIONSHIP_EVENT_BYTES,
    },
    mailbox::request::RequestPlain,
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipLaneEvents,
        SignedRelationshipEvent,
    },
    relationship_freeze_evidence::{
        RELATIONSHIP_FREEZE_EVIDENCE_CONTENT_TYPE, RELATIONSHIP_FREEZE_EVIDENCE_LANES,
        RelationshipFreezeEvidence, RelationshipFreezeLane,
    },
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    relationship_smt::{RelationshipLaneFreezeOpening, RelationshipLaneFreezeOpenings},
    wire::{ContentType, PayloadClass, RelationshipEventKind, SparseMerkleRoot, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_viewbase::{
    CompleteGovernance, RelationshipDocument, RelationshipLaneSelector, ValidatedGovernanceClosure,
    validate_complete_governance,
};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

type EvidenceError = Box<dyn std::error::Error + Send + Sync>;

/// The pause between two friends' packets of one removal, so thousands of friends never queue
/// at once.
const SEND_PACE: Duration = Duration::from_millis(20);
/// The bytes one packet's lanes may take at most, below the inline payload bound.
const PACKET_LANE_BYTES: usize = INLINE_PLAINTEXT_PAYLOAD_BYTES - 16 * 1024;
/// How often one friend that is not an accepted contact may have removal cutoffs admitted on
/// proof: its retries cannot buy repeated verification work.
const BYPASS_WINDOW: Duration = Duration::from_secs(30);
/// Bounds the per-friend bypass memory; it is pruned of expired entries at this size.
const BYPASS_MEMORY: usize = 4096;

static BYPASSES: LazyLock<Mutex<BTreeMap<(AccountId, AccountId), Instant>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// Forgets the account pairs whose removals are still inside their bypass
/// window; an account switch must not carry one into the next account.
pub(crate) fn forget_process_state() {
    BYPASSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

#[cfg(test)]
pub(crate) fn remember_bypass(local: AccountId, peer: AccountId) {
    BYPASSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert((local, peer), Instant::now());
}

#[cfg(test)]
pub(crate) fn bypass_remembered(local: AccountId, peer: AccountId) -> bool {
    BYPASSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_key(&(local, peer))
}

/// Enqueues the lanes `removal` froze for each of `peers`, the friends whose pair documents its
/// commit wrote openings into: one packet per friend while its lanes fit, paced, until `cancel`.
/// Returns the deliveries queued; a friend that cannot be read or sent to is logged and skipped.
pub(crate) fn send_removal_cutoffs(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local: AccountId,
    removal: GovernanceOpId,
    peers: &[AccountId],
    cancel: &CancellationToken,
) -> Vec<hub_store::OutboxDelivery> {
    let Ok(content_type) = ContentType::new(RELATIONSHIP_FREEZE_EVIDENCE_CONTENT_TYPE.to_owned())
    else {
        return Vec::new();
    };
    let mut deliveries = Vec::new();
    for (index, peer) in peers.iter().copied().enumerate() {
        if cancel.is_cancelled() {
            break;
        }
        if index > 0 {
            std::thread::sleep(SEND_PACE);
        }
        let packets = match peer_evidence(app, local, peer, removal) {
            Ok(packets) => packets,
            Err(error) => {
                tracing::warn!(
                    peer = %crate::latency_trace::Short(peer.as_bytes()),
                    %error,
                    "removal cutoffs: a friend's pair document is unreadable; not sent"
                );
                continue;
            }
        };
        for evidence in packets {
            let lanes = evidence.lanes.len();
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
                        hub_core::time::unix_now_ms_saturating(),
                        &mut OsEntropy,
                    )?)
                });
            match sent {
                Ok(delivery) => {
                    tracing::info!(
                        peer = %crate::latency_trace::Short(peer.as_bytes()),
                        lanes,
                        "removal cutoffs: sent a friend the cutoffs of lanes a device removal froze"
                    );
                    deliveries.push(delivery);
                }
                Err(error) => tracing::warn!(
                    peer = %crate::latency_trace::Short(peer.as_bytes()),
                    %error,
                    "removal cutoffs: a friend's lane cutoffs were not queued"
                ),
            }
        }
        app.signal_delivery_retry_for_new_work(local, peer);
    }
    deliveries
}

/// The packets carrying the lanes `removal` froze in this account's pair document with `peer`:
/// each lane with every opening this account holds for it, split into entries of at most
/// [`RELATIONSHIP_FREEZE_OPENINGS`], bundled while they fit. A lane whose events exceed one
/// entry is logged and left out; the other lanes still go.
pub(crate) fn peer_evidence(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    removal: GovernanceOpId,
) -> Result<Vec<RelationshipFreezeEvidence>, EvidenceError> {
    let Some(records) = document_records(app, local, peer)? else {
        return Ok(Vec::new());
    };
    let (events, openings) = decode_lane_records(&records);
    let frozen: BTreeSet<_> = openings
        .iter()
        .filter(|opening| opening.revoke_governance_op_id == removal)
        .map(selector)
        .collect();
    let mut entries = Vec::new();
    for lane in frozen {
        let mut lane_openings: Vec<_> = openings
            .iter()
            .filter(|opening| selector(opening) == lane)
            .cloned()
            .collect();
        lane_openings.sort_by_key(|opening| opening.revoke_governance_op_id);
        lane_openings.dedup_by_key(|opening| opening.revoke_governance_op_id);
        match lane_entries(lane_openings, &events) {
            Ok(lane_entries) => entries.extend(lane_entries),
            Err(error) => tracing::warn!(
                peer = %crate::latency_trace::Short(peer.as_bytes()),
                device = ?lane.device_id,
                %error,
                "removal cutoffs: a frozen lane is too large for one entry; left out"
            ),
        }
    }
    pack(entries)
}

/// `openings` of one lane as entries of at most [`RELATIONSHIP_FREEZE_OPENINGS`], each with the
/// lane's events on its openings' paths. ADR 0065: a path covers its head's lane epoch and
/// stops at the previous epoch's closing event, which anchors it; openings whose heads sit in
/// different epochs go in different entries.
fn lane_entries(
    mut openings: Vec<RelationshipLaneFreezeOpening>,
    events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> Result<Vec<RelationshipFreezeLane>, EvidenceError> {
    let head_epoch = |opening: &RelationshipLaneFreezeOpening| {
        events
            .get(&opening.lane_head.event_id)
            .map_or(0, |event| event.unsigned.id_body.lane_epoch())
    };
    openings.sort_by_key(|opening| (head_epoch(opening), opening.revoke_governance_op_id));
    let mut chunks: Vec<Vec<RelationshipLaneFreezeOpening>> = Vec::new();
    for opening in openings {
        match chunks.last_mut() {
            Some(chunk)
                if chunk.len() < RELATIONSHIP_FREEZE_OPENINGS
                    && head_epoch(&chunk[0]) == head_epoch(&opening) =>
            {
                chunk.push(opening);
            }
            _ => chunks.push(vec![opening]),
        }
    }
    chunks
        .into_iter()
        .map(|mut chunk| {
            chunk.sort_by_key(|opening| opening.revoke_governance_op_id);
            let mut path = BTreeMap::new();
            for opening in &chunk {
                let mut current = Some(opening.lane_head.event_id);
                while let Some(event_id) = current {
                    let Some(event) = events.get(&event_id) else {
                        break;
                    };
                    // One entry holds at most a lane epoch: a full epoch's path leaves its
                    // anchor out, which a holder of the epoch before links without.
                    if path.len() == RELATIONSHIP_LANE_EVENTS && !path.contains_key(&event_id) {
                        break;
                    }
                    if path.insert(event_id, event.clone()).is_some() {
                        break;
                    }
                    let body = &event.unsigned.id_body;
                    current = if body.closes_lane_epoch() && body.lane_epoch() < head_epoch(opening)
                    {
                        None
                    } else {
                        body.lane_predecessor()
                    };
                }
            }
            let mut lane_events: Vec<_> = path.into_values().collect();
            lane_events.sort_by_key(hub_core::relationship::event_sort_key);
            Ok(RelationshipFreezeLane {
                openings: RelationshipLaneFreezeOpenings::new(chunk)?,
                events: RelationshipLaneEvents::new(lane_events)?,
            })
        })
        .collect()
}

/// `entries` bundled into packets: at most [`RELATIONSHIP_FREEZE_EVIDENCE_LANES`] entries and
/// [`PACKET_LANE_BYTES`] of their bound sizes each.
fn pack(
    entries: Vec<RelationshipFreezeLane>,
) -> Result<Vec<RelationshipFreezeEvidence>, EvidenceError> {
    let bound = |entry: &RelationshipFreezeLane| {
        entry.events.len() * SIGNED_RELATIONSHIP_EVENT_BYTES
            + entry.openings.len() * RELATIONSHIP_FREEZE_OPENING_BYTES
    };
    let mut packets = Vec::new();
    let mut lanes: Vec<RelationshipFreezeLane> = Vec::new();
    let mut bytes = 0;
    for entry in entries {
        let size = bound(&entry);
        if !lanes.is_empty()
            && (lanes.len() == RELATIONSHIP_FREEZE_EVIDENCE_LANES
                || bytes + size > PACKET_LANE_BYTES)
        {
            packets.push(evidence(std::mem::take(&mut lanes))?);
            bytes = 0;
        }
        bytes += size;
        lanes.push(entry);
    }
    if !lanes.is_empty() {
        packets.push(evidence(lanes)?);
    }
    Ok(packets)
}

fn evidence(
    lanes: Vec<RelationshipFreezeLane>,
) -> Result<RelationshipFreezeEvidence, EvidenceError> {
    Ok(RelationshipFreezeEvidence {
        version: WireVersion::new(),
        lanes: hub_core::bounded::BoundedVec::new(lanes)?,
        ext: Default::default(),
    })
}

impl HubApp {
    /// Whether removal cutoffs from `peer`, which this device does not hold as an accepted
    /// contact, may be admitted on their proof alone: `peer` is not blocked, the pair document
    /// still holds a standing friendship in its signed records (an acceptance no removal names),
    /// no lane of this account ends at a removal or withdrawal, and `peer` was not admitted this
    /// way within [`BYPASS_WINDOW`]. Reads the pair document only; decrypts and reduces nothing.
    pub(crate) fn freeze_evidence_bypass_allowed(&self, local: AccountId, peer: AccountId) -> bool {
        let standing = (|| -> Result<bool, EvidenceError> {
            if self.store().account_block(local, peer)?.is_some() {
                return Ok(false);
            }
            let Some(records) = document_records(self, local, peer)? else {
                return Ok(false);
            };
            let (events, _) = decode_lane_records(&records);
            Ok(standing_friendship(local, &events))
        })()
        .unwrap_or(false);
        if !standing {
            return false;
        }
        let now = Instant::now();
        let mut bypasses = BYPASSES.lock().unwrap_or_else(PoisonError::into_inner);
        if bypasses
            .get(&(local, peer))
            .is_some_and(|at| now.duration_since(*at) < BYPASS_WINDOW)
        {
            return false;
        }
        if bypasses.len() >= BYPASS_MEMORY {
            bypasses.retain(|_, at| now.duration_since(*at) < BYPASS_WINDOW);
        }
        if bypasses.len() >= BYPASS_MEMORY {
            return false;
        }
        bypasses.insert((local, peer), now);
        true
    }

    /// Admits a friend's `evidence` of its own device removals' lane cutoffs into the pair
    /// document with `peer`, one lane at a time. Every opening of a lane must name a removal in
    /// the friend's governance -- `sender`, the root-verified current governance the packet
    /// carried, or else the one this device stores -- sit on a lane of this pair, and prove its
    /// head against that removal's root, before anything is written. Only then is `sender`
    /// merged, and each verified lane goes through the verified relationship gate. Refused for a
    /// pair this device does not hold. Returns how many lanes changed the document.
    pub(crate) fn adopt_relationship_freeze_evidence(
        &self,
        local: AccountId,
        peer: AccountId,
        sender: Option<&ValidatedGovernanceClosure>,
        evidence: &RelationshipFreezeEvidence,
    ) -> Result<usize, EvidenceError> {
        let Some(records) = document_records(self, local, peer)? else {
            return Err("relationship freeze evidence for a pair this device does not hold".into());
        };
        let (document_events, _) = decode_lane_records(&records);
        let stored;
        let governance = match sender {
            Some(sender) if sender.account_id() != peer => {
                return Err("relationship freeze evidence governance of another account".into());
            }
            Some(sender) => sender.complete_governance(),
            None => {
                let snapshot = self
                    .store()
                    .peer_governance()
                    .snapshot(local, peer)?
                    .ok_or("relationship freeze evidence before the friend's governance")?;
                stored = validate_complete_governance(peer, &snapshot.operations)?;
                &stored
            }
        };
        let roots = removal_roots(governance);
        let verified: Vec<_> = evidence
            .lanes
            .as_slice()
            .iter()
            .filter(|lane| {
                let proven = verify_lane(local, peer, &roots, lane, &document_events);
                if let Err(error) = &proven {
                    tracing::info!(
                        peer = %crate::latency_trace::Short(peer.as_bytes()),
                        %error,
                        "removal cutoffs: a lane of a friend's cutoffs was refused"
                    );
                }
                proven.is_ok()
            })
            .collect();
        if verified.is_empty() {
            return Err("no lane of the friend's cutoffs proves its head".into());
        }
        if let Some(sender) = sender {
            self.store().peer_governance().merge_verified_closure(
                local,
                peer,
                sender.operations(),
            )?;
            self.store()
                .manifests()
                .put_trusted(sender.validated_manifest())?;
        }
        let pair = pair_body(local, peer);
        let mut changed = 0;
        for lane in verified {
            let adopted = lane_records(&pair, lane)
                .and_then(|records| self.adopt_relationship_records(local, peer, &records));
            match adopted {
                Ok(true) => changed += 1,
                Ok(false) => {}
                Err(error) => tracing::info!(
                    peer = %crate::latency_trace::Short(peer.as_bytes()),
                    %error,
                    "removal cutoffs: a lane of a friend's cutoffs was refused"
                ),
            }
        }
        tracing::info!(
            peer = %crate::latency_trace::Short(peer.as_bytes()),
            lanes = evidence.lanes.len(),
            changed,
            "removal cutoffs: a friend's lane cutoffs for its device removal verified"
        );
        if changed > 0 {
            // The friend is accepted again: room sessions with it re-evaluate its authority
            // and re-dial, so a Space it serves is caught up now.
            self.notify_scoped_peer_standing_changed(peer);
        }
        Ok(changed)
    }

    /// The friends whose every standing friendship with this account rests on a request or an
    /// acceptance one of `removed` signed: the peer's acceptance of such a device's request, or
    /// such a device's acceptance of the peer's request. Read from this account's pair
    /// documents.
    pub fn friends_resting_on_devices(
        &self,
        local: AccountId,
        removed: &[(DeviceId, u32)],
    ) -> Result<Vec<AccountId>, EvidenceError> {
        let (view, _) = self.friend_view(local, crate::SettleWait::Wait)?;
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
        let removed: BTreeSet<_> = removed.iter().copied().collect();
        let mut resting = Vec::new();
        for peer in peers {
            let Some(records) = document_records(self, local, peer)? else {
                continue;
            };
            let anchors = friendship_anchors(local, peer, &records);
            if !anchors.is_empty()
                && anchors
                    .iter()
                    .all(|anchor| anchor.is_none_or(|device| removed.contains(&device)))
            {
                resting.push(peer);
            }
        }
        Ok(resting)
    }

    /// The friendships to re-sync before `removed` go ([`Self::friends_resting_on_devices`]).
    /// Only a device restored from the recovery words can lack lanes its friends hold: a
    /// paired sibling synced them all, and the removal's own cutoffs reach the friends.
    pub fn friends_to_resync_before_removal(
        &self,
        local: AccountId,
        removed: &[(DeviceId, u32)],
    ) -> Vec<AccountId> {
        let restored = self
            .store()
            .local_identity()
            .ok()
            .flatten()
            .is_some_and(|identity| identity.kind() == hub_store::LocalIdentityKind::Restored);
        if !restored {
            return Vec::new();
        }
        self.friends_resting_on_devices(local, removed)
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "devices: friendships unreadable before removal");
                Vec::new()
            })
    }

    /// Before `removed` go: re-syncs `waiting`, the friendships that rest only on them
    /// ([`Self::friends_to_resync_before_removal`]), and waits up to `wait` for the friends'
    /// re-sync acceptances, which anchor them on this device. Returns the friends still resting
    /// on a removed device when the wait ends. #180: the embedder runs this in the background,
    /// never while the person waits.
    pub async fn resync_friends_before_removal(
        &self,
        local: AccountId,
        removed: &[(DeviceId, u32)],
        mut waiting: Vec<AccountId>,
        wait: Duration,
    ) -> Vec<AccountId> {
        if waiting.is_empty() {
            return waiting;
        }
        tracing::info!(
            friends = waiting.len(),
            "devices: re-syncing friendships that rest on a device about to be removed"
        );
        for peer in &waiting {
            self.schedule_backup_friend_resync_now(local, *peer);
        }
        let deadline = tokio::time::Instant::now() + wait;
        while !waiting.is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(1)).await;
            // 0.0.3 review S7: an unreadable check is unknown, not "nothing rests there any
            // more": the friends still waiting stay waiting until a read says otherwise.
            match crate::run_store_work(|| self.friends_resting_on_devices(local, removed)) {
                Ok(resting) => waiting = resting,
                Err(error) => {
                    tracing::warn!(%error, "devices: friendships unreadable before removal");
                }
            }
        }
        if !waiting.is_empty() {
            tracing::info!(
                friends = waiting.len(),
                "devices: some friendships still rest on a removed device; removing anyway"
            );
        }
        waiting
    }
}

/// Decodes `payload` and admits it ([`HubApp::adopt_relationship_freeze_evidence`]).
pub(crate) fn adopt_payload(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    sender: Option<&ValidatedGovernanceClosure>,
    payload: &[u8],
) -> Result<usize, EvidenceError> {
    let evidence = decode_canonical_body::<RelationshipFreezeEvidence>(payload)?;
    app.adopt_relationship_freeze_evidence(local, peer, sender, &evidence)
}

/// Every removal and restatement in `governance`, with its relationship lane map root.
fn removal_roots(governance: &CompleteGovernance) -> BTreeMap<GovernanceOpId, SparseMerkleRoot> {
    governance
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
        .map(|freeze| (freeze.governance_op_id, freeze.relationship_lane_map_root))
        .collect()
}

/// Every opening of `lane` names one of `roots`, sits on a lane of the pair, and proves a head
/// event that the lane or the stored pair document holds.
fn verify_lane(
    local: AccountId,
    peer: AccountId,
    roots: &BTreeMap<GovernanceOpId, SparseMerkleRoot>,
    lane: &RelationshipFreezeLane,
    document_events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> Result<(), EvidenceError> {
    lane.validate_shape()
        .map_err(|_| "relationship freeze evidence lane has an invalid shape")?;
    for opening in lane.openings.as_slice() {
        let head = &opening.lane_head;
        let in_pair = (head.account_id == peer && head.peer_account == local)
            || (head.account_id == local && head.peer_account == peer);
        let root = roots
            .get(&opening.revoke_governance_op_id)
            .filter(|_| in_pair)
            .ok_or("relationship freeze evidence outside the friend's removals")?;
        let head_event = lane
            .events
            .as_slice()
            .iter()
            .find(|event| event.unsigned.event_id == head.event_id)
            .or_else(|| document_events.get(&head.event_id))
            .ok_or("relationship freeze evidence names a head event nobody sent")?;
        if head.validate_event(head_event).is_err()
            || !opening.verify_membership_for_root(*root).unwrap_or(false)
        {
            return Err("relationship freeze evidence does not prove its head".into());
        }
    }
    Ok(())
}

fn lane_records(
    pair: &RelationshipDocumentIdBody,
    lane: &RelationshipFreezeLane,
) -> Result<Vec<RelationshipDocumentRecord>, EvidenceError> {
    let mut records = Vec::new();
    for opening in lane.openings.as_slice() {
        records.push(RelationshipDocumentRecord::freeze_opening(pair, opening)?);
    }
    for event in lane.events.as_slice() {
        records.push(RelationshipDocumentRecord::relationship_event(event)?);
    }
    Ok(records)
}

/// Whether this account's pair document with `peer` holds a signed removal and no friendship
/// left standing: the explicit ending a former friend's held backup copy goes on (RS-6). A
/// pair in a device removal's freeze window still holds its acceptance, so it is not an ending.
pub(crate) fn pair_ended_by_removal(app: &HubApp, local: AccountId, peer: AccountId) -> bool {
    let Ok(Some(records)) = document_records(app, local, peer) else {
        return false;
    };
    let (events, _) = decode_lane_records(&records);
    let removed = events.values().any(|event| {
        event.unsigned.id_body.event_kind == RelationshipEventKind::CONTACT_REMOVED
            && decode_canonical_body::<RelationshipContactRemoved>(
                event.unsigned.id_body.event_body.as_slice(),
            )
            .is_ok()
    });
    removed && !standing_friendship(local, &events)
}

/// Whether `events` hold an acceptance no removal names, and no lane of `local` ends at a
/// removal or a withdrawal.
fn standing_friendship(
    local: AccountId,
    events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> bool {
    let mut accepted = BTreeSet::new();
    let mut removed = BTreeSet::new();
    let mut own_heads = BTreeMap::new();
    for event in events.values() {
        let body = &event.unsigned.id_body;
        if body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED {
            accepted.insert(event.unsigned.event_id);
        } else if body.event_kind == RelationshipEventKind::CONTACT_REMOVED
            && let Ok(removal) =
                decode_canonical_body::<RelationshipContactRemoved>(body.event_body.as_slice())
        {
            removed.insert(removal.accepted_event_id);
        }
        if body.account_id == local {
            let lane = (body.author_device_id, body.author_device_generation);
            let head = own_heads.entry(lane).or_insert(event);
            if body.lane_position() > head.unsigned.id_body.lane_position() {
                *head = event;
            }
        }
    }
    let ended = own_heads.values().any(|head| {
        let kind = head.unsigned.id_body.event_kind;
        kind == RelationshipEventKind::CONTACT_REMOVED
            || kind == RelationshipEventKind::REQUEST_WITHDRAWN
    });
    !ended && accepted.iter().any(|id| !removed.contains(id))
}

/// The signing device each standing friendship of the pair rests on: for the peer's
/// acceptance, the device that signed the request it accepts (`None` when this document does
/// not hold that request); for this account's acceptance, its author.
fn friendship_anchors(
    local: AccountId,
    peer: AccountId,
    records: &[RelationshipDocumentRecord],
) -> Vec<Option<(DeviceId, u32)>> {
    let (events, _) = decode_lane_records(records);
    let requests: BTreeMap<_, _> = records
        .iter()
        .filter(|record| record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST)
        .filter_map(|record| {
            let node = record.event_id?;
            let (request, _) =
                decode_canonical_body_preserving_unknown::<RequestPlain>(record.value.as_slice())
                    .ok()?;
            let signer = (request.sender == local)
                .then(|| hub_crypto::mailbox::verify_live_request_signature(&request, peer).ok())
                .flatten()?;
            Some((node, (signer.device_id, signer.device_generation)))
        })
        .collect();
    let removed: BTreeSet<_> = events
        .values()
        .filter(|event| event.unsigned.id_body.event_kind == RelationshipEventKind::CONTACT_REMOVED)
        .filter_map(|event| {
            decode_canonical_body::<RelationshipContactRemoved>(
                event.unsigned.id_body.event_body.as_slice(),
            )
            .ok()
        })
        .map(|removal| removal.accepted_event_id)
        .collect();
    events
        .values()
        .filter(|event| {
            event.unsigned.id_body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED
                && !removed.contains(&event.unsigned.event_id)
        })
        .map(|event| {
            let body = &event.unsigned.id_body;
            if body.account_id == local {
                return Some((body.author_device_id, body.author_device_generation));
            }
            decode_canonical_body::<RelationshipContactAccepted>(body.event_body.as_slice())
                .ok()
                .and_then(|accepted| requests.get(&accepted.requested_event_id).copied())
        })
        .collect()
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
        RelationshipDocument::load_at(body, &stored.heads, &stored.bytes)?.records()?,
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
    RelationshipLaneSelector::of_head(head)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::relationship_smt::{
        RelationshipLaneHead, RelationshipLaneMap, derive_relationship_lane_map_key,
    };

    /// A friend acceptance lane four removals froze travels as two entries, three and one, in
    /// one packet that decodes back whole.
    #[test]
    fn a_lane_with_more_openings_than_an_entry_holds_is_split_and_bundled() {
        let head = RelationshipLaneHead {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
            incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            peer_account: AccountId::from_bytes([3; 32]),
            lane_seq: 1,
            event_id: RelationshipEventId::from_bytes([4; 32]),
        };
        let map = RelationshipLaneMap::from_heads(std::slice::from_ref(&head)).unwrap();
        let map_key = derive_relationship_lane_map_key(&head.key_body()).unwrap();
        let openings: Vec<_> = (1..=4)
            .map(|marker| RelationshipLaneFreezeOpening {
                version: WireVersion::new(),
                revoke_governance_op_id: GovernanceOpId::from_bytes([marker; 32]),
                map_key,
                lane_head: head.clone(),
                proof: map.opening(map_key).unwrap(),
            })
            .collect();
        let entries = lane_entries(openings, &BTreeMap::new()).unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.openings.len())
                .collect::<Vec<_>>(),
            vec![3, 1]
        );
        let packets = pack(entries).unwrap();
        assert_eq!(packets.len(), 1);
        let bytes = encode_canonical_body(&packets[0]).unwrap();
        let decoded = decode_canonical_body::<RelationshipFreezeEvidence>(&bytes).unwrap();
        assert_eq!(decoded, packets[0]);
    }
}
