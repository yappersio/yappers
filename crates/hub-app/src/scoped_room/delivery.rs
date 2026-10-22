//! Delivery evidence for the Space double tick (ADR 0055 plan slice M07e1,
//! owner decision 57): which of the local account's own messages a device of
//! another account holds.
//!
//! ## The rule
//!
//! One tick is sent: authored and committed on a device of the local account.
//! Two ticks are delivered: a device of another account holds the message.
//! The local account's own other devices never count, and neither does a
//! mailbox accepting the message; delivered never claims the message was
//! read. Only the local account's messages carry either
//! ([`super::ScopedMessageView::delivery`]).
//!
//! ## Evidence
//!
//! Evidence comes only from authenticated scoped sessions, whose handshake
//! binds the peer's account, device, generation and manifest
//! ([`super::EstablishedScopedSession`]); the device that received it is the
//! only one that uses it and nobody forwards it, so nothing signs it. A
//! session counts it only when its peer is another account
//! ([`SessionDelivery`]), and only for the local account's own writer lanes,
//! checked first so the peer's other lanes and scopes cost nothing:
//!
//! 1. An `OpsAdmitted` frame: the peer admitted, from a push, the operations
//!    of one of the local account's lanes it names. A device sends one to the
//!    session peer that authored what a push on the session newly admitted,
//!    once the admission commit has returned
//!    ([`SessionDelivery::ops_admitted_frames`]); an id this device does not
//!    hold in that lane is ignored, the frame never an error.
//! 2. The peer's `Heads` of one of the local account's lanes: the peer holds
//!    every head it names that this device holds, and its causal past.
//! 3. A heads digest of a topic equal to this device's own: the peer holds
//!    exactly this device's heads of the topic, those of the local account's
//!    lanes in it among them, and their causal past.
//!
//! SP-4: a device sends none of these three to a peer of another account
//! before what it names is on its disk: a relayed admission reaches the disk
//! only with the relayed flusher's next flush, and the frame waits for it in
//! the session's writer queue (`super::writer`). So "delivered" means a
//! device of another account holds the message durably.
//!
//! ## Watermarks
//!
//! A device's operations in one lane form a chain: `author_seq` counts up per
//! (lane, author device, device generation), and admission requires every
//! dependency, so a device holding seq N of a chain holds it from its floor
//! up to N. The store keeps one watermark per chain, the highest seq known
//! delivered together with every seq below it
//! (`hub_store::Store::raise_room_scoped_delivery_watermarks`, never
//! lowered). Evidence for an operation raises its chain to its seq and walks
//! its same-lane causal past, raising the chains of the local account's other
//! devices it meets, down to operations at or below the watermark their chain
//! had when the walk reached it. One piece of evidence looks up at most
//! [`DELIVERY_WALK_LOOKUPS`] operations and leaves the rest of the walk to
//! the session's next one, so nothing here reads a lane's whole history.
//! Every raise that moves a watermark publishes its channel's
//! [`StateInvalidationScope::SpaceChannel`], once per raise.
//!
//! ## Partial history
//!
//! C3-02: a device that joined with a history window holds a chain only from
//! a floor (P-RANGED-HISTORY), always one of the chain's anchors created at
//! or before the window's start -- at least [`MIN_HISTORY_WINDOW`] before the
//! device chose it -- so its newest heads say nothing of what lies below. An
//! anchor that old above a chain's watermark is a floor the peer may hold the
//! chain from ([`super::index::floor_anchors_from`]): evidence for a seq at
//! or above it raises nothing, and the walk goes no further down from it, nor
//! into the causal past it may have been admitted without. The causal past
//! in another chain counts only while that chain has no such anchor above
//! its watermark at all. Evidence naming the positions above a watermark one
//! by one -- an `OpsAdmitted` of what the peer pulled from this device --
//! raises past such an anchor, lowest first, as the watermark meets it.
//!
//! A message read resolves the ticks of a page with
//! [`ScopedDeliveryWatermarks`]: one store read for the chains of the page's
//! own messages, never one per message.

use std::collections::{BTreeMap, BTreeSet, VecDeque, btree_map};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    limits::{ALLOWED_CLOCK_SKEW_MS, ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS},
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::{RoomScopedOperationIdBody, SignedRoomScopedOperation},
    room_scoped_session::{
        RoomScopedAdmittedOpsList, RoomScopedFrame, RoomScopedFrameKind, RoomScopedHeadsDigest,
    },
    wire::WireVersion,
};
use hub_store::{RoomScopedDeliveryChain, RoomScopedHistoryChoice, RoomScopedHistoryWindow, Store};

use super::{ScopedMessageDelivery, ScopedRoomError, admission::ScopedNewlyAdmitted, authoring};
use crate::{HubApp, MAX_STATE_INVALIDATION_SCOPES, StateInvalidationScope};

/// How many operations one piece of evidence looks up walking the causal
/// past of what it names (see the module doc's "Watermarks").
const DELIVERY_WALK_LOOKUPS: usize = 64;
/// How many operations a session's unfinished walk holds for its next piece
/// of evidence; one past it is dropped, which only leaves a tick of another
/// of the local account's devices at sent until later evidence names it.
const DELIVERY_WALK_PENDING: usize = 256;
/// The shortest history window a device may hold a Space's chains from (see
/// the module doc's "Partial history").
const MIN_HISTORY_WINDOW: RoomScopedHistoryChoice = RoomScopedHistoryChoice::Last7Days;
/// How many anchors of one chain above its watermark one walk reads; a
/// chain with more raises at most to the last one read.
const DELIVERY_FLOOR_ANCHORS: usize = 32;

/// The chain `body`'s operation belongs to, in the lane `scope_id` names.
fn delivery_chain(
    scope_id: RoomScopeId,
    body: &RoomScopedOperationIdBody,
) -> RoomScopedDeliveryChain {
    RoomScopedDeliveryChain {
        room_id: body.scope.room_id,
        scope_id,
        author_device_id: body.author_device_id,
        author_device_generation: body.author_device_generation,
    }
}

/// Whether `scope` is one of `account_id`'s writer lanes in `room_id`.
fn is_lane_of(scope: &RoomScopeIdBody, room_id: RoomId, account_id: AccountId) -> bool {
    scope.kind == RoomScopeKind::WRITER_LANE
        && scope.room_id == room_id
        && scope.subject_account_id == Some(account_id)
}

/// The delivery watermarks one message read needs: those of the chains the
/// local account's operations among it belong to, read in one store read
/// ([`Self::load`]).
pub(super) struct ScopedDeliveryWatermarks {
    local_account_id: AccountId,
    /// Every lane of the local account's operations the read named, with its
    /// id, so each lane is hashed once.
    lanes: Vec<(RoomScopeIdBody, RoomScopeId)>,
    watermarks: BTreeMap<RoomScopedDeliveryChain, u64>,
}

impl ScopedDeliveryWatermarks {
    /// Reads the watermarks of every chain the local account's operations in
    /// `operations` belong to, in one store read.
    pub(super) fn load<'a>(
        store: &Store,
        local_account_id: AccountId,
        operations: impl IntoIterator<Item = &'a SignedRoomScopedOperation>,
    ) -> Result<Self, ScopedRoomError> {
        let mut lanes: Vec<(RoomScopeIdBody, RoomScopeId)> = Vec::new();
        let mut chains = BTreeSet::new();
        for operation in operations {
            let body = &operation.unsigned.id_body;
            if body.author_account_id != local_account_id {
                continue;
            }
            let scope_id = match lanes.iter().find(|(scope, _)| *scope == body.scope) {
                Some((_, scope_id)) => *scope_id,
                None => {
                    let scope_id = derive_room_scope_id(&body.scope)?;
                    lanes.push((body.scope, scope_id));
                    scope_id
                }
            };
            chains.insert(delivery_chain(scope_id, body));
        }
        let chains: Vec<RoomScopedDeliveryChain> = chains.into_iter().collect();
        let watermarks = store.room_scoped_delivery_watermarks(&chains)?;
        Ok(Self {
            local_account_id,
            lanes,
            watermarks,
        })
    }

    /// `operation`'s ticks: `None` when another account authored it, else
    /// [`ScopedMessageDelivery::Delivered`] when its seq is at or below its
    /// chain's watermark and [`ScopedMessageDelivery::Sent`] otherwise.
    pub(super) fn delivery(
        &self,
        operation: &SignedRoomScopedOperation,
    ) -> Option<ScopedMessageDelivery> {
        let body = &operation.unsigned.id_body;
        if body.author_account_id != self.local_account_id {
            return None;
        }
        let delivered = self
            .lanes
            .iter()
            .find(|(scope, _)| *scope == body.scope)
            .and_then(|(_, scope_id)| self.watermarks.get(&delivery_chain(*scope_id, body)))
            .is_some_and(|watermark| body.author_seq <= *watermark);
        Some(if delivered {
            ScopedMessageDelivery::Delivered
        } else {
            ScopedMessageDelivery::Sent
        })
    }
}

/// One session's delivery evidence (see the module doc), living as long as
/// the session: which accounts it binds, the digests it already found equal,
/// and its unfinished walk.
pub(super) struct SessionDelivery {
    room_id: RoomId,
    local_account_id: AccountId,
    peer_account_id: AccountId,
    /// The digest of each topic last found equal to this device's own, so an
    /// idle topic's every later round costs nothing.
    matched_digests: BTreeMap<RoomScopeId, RoomScopedHeadsDigest>,
    /// Operations whose causal past is still to be walked, each with its
    /// lane's id and how the walk came to it ([`Reach`]), at most
    /// [`DELIVERY_WALK_PENDING`].
    walk: VecDeque<(RoomScopeId, RoomOperationId, Reach)>,
    /// What the walk knows of each chain it reached. Cleared once the walk
    /// ends.
    floors: BTreeMap<RoomScopedDeliveryChain, ChainStart>,
}

/// How the walk came to an operation the peer holds (see the module doc's
/// "Partial history").
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// Named by the evidence itself, or the previous operation of one the
    /// peer holds in the same chain: the peer holds the chain from a floor
    /// at or below it.
    Chain,
    /// In the causal past of an operation of another chain: the peer may
    /// hold this chain from any of its floors.
    Parent,
}

/// One chain as the walk first reached it.
struct ChainStart {
    /// Its watermark then: an operation at or below it had its past walked
    /// already.
    watermark: u64,
    /// Its anchors from `watermark + 1` on that a peer may hold it from,
    /// ascending ([`super::index::floor_anchors_from`]).
    floors: Vec<u64>,
    /// The position the anchors read cover up to, `None` when they cover the
    /// whole chain.
    covered: Option<u64>,
}

impl ChainStart {
    /// Whether a peer holding `seq` as `reach` says, and known to hold every
    /// position up to `watermark`, holds every position up to `seq`: no floor
    /// it may hold the chain from lies above `watermark + 1` and at or below
    /// `seq` -- for [`Reach::Parent`], anywhere above `watermark + 1`.
    fn proves(&self, watermark: u64, seq: u64, reach: Reach) -> bool {
        let gap = |floor: &u64| *floor > watermark.saturating_add(1);
        match reach {
            Reach::Chain => {
                self.covered.is_none_or(|covered| seq <= covered)
                    && !self.floors.iter().any(|floor| gap(floor) && *floor <= seq)
            }
            Reach::Parent => self.covered.is_none() && !self.floors.iter().any(gap),
        }
    }
}

impl SessionDelivery {
    pub(super) fn new(
        room_id: RoomId,
        local_account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Self {
        Self {
            room_id,
            local_account_id,
            peer_account_id,
            matched_digests: BTreeMap::new(),
            walk: VecDeque::new(),
            floors: BTreeMap::new(),
        }
    }

    /// Whether this session's evidence counts at all: its peer is another
    /// account.
    fn counts(&self) -> bool {
        self.peer_account_id != self.local_account_id
    }

    /// Whether the peer showing it holds operations of `scope` is evidence:
    /// `scope` is one of the local account's writer lanes, and the peer is
    /// another account.
    pub(super) fn counts_lane(&self, scope: &RoomScopeIdBody) -> bool {
        self.counts() && is_lane_of(scope, self.room_id, self.local_account_id)
    }

    /// Evidence 1: the peer admitted the operations `operation_ids` names in
    /// the lane `scope`. Only operations of a lane of the local account this
    /// device holds count; every other id is ignored.
    pub(super) fn ops_admitted(
        &mut self,
        app: &HubApp,
        scope: RoomScopeIdBody,
        operation_ids: &[RoomOperationId],
    ) -> Result<(), ScopedRoomError> {
        if !self.counts_lane(&scope) {
            return Ok(());
        }
        let scope_id = derive_room_scope_id(&scope)?;
        let store = app.store();
        let mut held = Vec::new();
        for operation_id in operation_ids {
            if let Some(operation) = store.room_scoped_durable_operation(scope_id, *operation_id)? {
                held.push(operation);
            }
        }
        self.held_by_peer(app, held)
    }

    /// Whether an equal heads digest of `topic` would be new evidence: the
    /// peer is another account and this session has not found `digest`
    /// equal for the topic already.
    pub(super) fn awaits_digest(&self, topic: RoomScopeId, digest: RoomScopedHeadsDigest) -> bool {
        self.counts() && self.matched_digests.get(&topic) != Some(&digest)
    }

    /// Evidence 3: the peer's digest of `topic`, whose scopes this device
    /// knows are `scopes`, equals this device's own `digest`, so the peer
    /// holds every head of the local account's lanes among them.
    pub(super) fn digest_matched(
        &mut self,
        app: &HubApp,
        topic: RoomScopeId,
        digest: RoomScopedHeadsDigest,
        scopes: &[RoomScopeIdBody],
    ) -> Result<(), ScopedRoomError> {
        let store = app.store();
        let mut held = Vec::new();
        for scope in scopes.iter().filter(|scope| self.counts_lane(scope)) {
            let scope_id = derive_room_scope_id(scope)?;
            let generation_id = authoring::genesis_generation_id(scope_id)?;
            for head in store.room_scoped_heads(scope_id, generation_id)? {
                if let Some(operation) = store.room_scoped_durable_operation(scope_id, head)? {
                    held.push(operation);
                }
            }
        }
        self.held_by_peer(app, held)?;
        self.matched_digests.insert(topic, digest);
        Ok(())
    }

    /// The peer holds `held`, operations this device holds (evidence 2 hands
    /// the heads it found directly): raises their chains and walks their
    /// past, then goes on with what an earlier walk left, all within
    /// [`DELIVERY_WALK_LOOKUPS`] lookups (see the module doc). Anything not a
    /// local account's operation in one of its lanes is skipped.
    pub(super) fn held_by_peer(
        &mut self,
        app: &HubApp,
        mut held: Vec<SignedRoomScopedOperation>,
    ) -> Result<(), ScopedRoomError> {
        if !self.counts() {
            return Ok(());
        }
        let store = app.store();
        // The latest window start any device may have chosen, with its clock
        // up to the allowed skew ahead of this one's.
        let old_by_ms = RoomScopedHistoryWindow::at(
            MIN_HISTORY_WINDOW,
            hub_core::time::unix_now_ms_saturating().saturating_add(ALLOWED_CLOCK_SKEW_MS),
        )
        .since_ms;
        // Lowest first, so positions named one by one each meet the
        // watermark the one below them raised.
        held.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
        let mut raises = BTreeMap::new();
        let mut visited = BTreeSet::new();
        for operation in held {
            self.visit(
                store,
                operation,
                Reach::Chain,
                old_by_ms,
                &mut raises,
                &mut visited,
            )?;
        }
        let mut lookups = 0;
        while lookups < DELIVERY_WALK_LOOKUPS {
            let Some((scope_id, operation_id, reach)) = self.walk.pop_front() else {
                break;
            };
            if visited.contains(&operation_id) {
                continue;
            }
            lookups += 1;
            if let Some(operation) = store.room_scoped_durable_operation(scope_id, operation_id)? {
                self.visit(
                    store,
                    operation,
                    reach,
                    old_by_ms,
                    &mut raises,
                    &mut visited,
                )?;
            }
        }
        if self.walk.is_empty() {
            self.floors.clear();
        }
        self.raise(app, &raises)
    }

    /// Records `operation`, which the peer holds as `reach` says, in
    /// `raises` unless its chain's watermark covers it or the peer may hold
    /// the chain from a floor leaving positions below it out, and queues its
    /// causal past for the walk unless it may be such a floor itself (see the
    /// module doc's "Partial history"; an anchor created at or before
    /// `old_by_ms` may).
    fn visit(
        &mut self,
        store: &Store,
        operation: SignedRoomScopedOperation,
        reach: Reach,
        old_by_ms: u64,
        raises: &mut BTreeMap<RoomScopedDeliveryChain, (u64, Option<RoomChannelId>)>,
        visited: &mut BTreeSet<RoomOperationId>,
    ) -> Result<(), ScopedRoomError> {
        let body = &operation.unsigned.id_body;
        if !visited.insert(operation.unsigned.operation_id)
            || body.author_account_id != self.local_account_id
            || !is_lane_of(&body.scope, self.room_id, self.local_account_id)
        {
            return Ok(());
        }
        let scope_id = derive_room_scope_id(&body.scope)?;
        let chain = delivery_chain(scope_id, body);
        let start = match self.floors.entry(chain) {
            btree_map::Entry::Occupied(entry) => entry.into_mut(),
            btree_map::Entry::Vacant(entry) => {
                let watermark = store
                    .room_scoped_delivery_watermarks(&[chain])?
                    .get(&chain)
                    .copied()
                    .unwrap_or(0);
                let (floors, covered) = super::index::floor_anchors_from(
                    store,
                    scope_id,
                    body.author_device_id,
                    body.author_device_generation,
                    watermark.saturating_add(1),
                    old_by_ms,
                    DELIVERY_FLOOR_ANCHORS,
                )?;
                entry.insert(ChainStart {
                    watermark,
                    floors,
                    covered,
                })
            }
        };
        let seq = body.author_seq;
        if seq <= start.watermark {
            return Ok(());
        }
        let watermark = raises
            .get(&chain)
            .map_or(start.watermark, |(raised, _)| start.watermark.max(*raised));
        if start.proves(watermark, seq, reach) {
            let raise = raises.entry(chain).or_insert((0, body.scope.channel_id));
            raise.0 = raise.0.max(seq);
        }
        if start.floors.contains(&seq) {
            return Ok(());
        }
        let previous = body.previous_operation_id.map(|previous| (previous, reach));
        let parents = body
            .causal_parents
            .as_slice()
            .iter()
            .map(|parent| (*parent, Reach::Parent));
        for (parent, reach) in previous.into_iter().chain(parents) {
            if self.walk.len() < DELIVERY_WALK_PENDING && !visited.contains(&parent) {
                self.walk.push_back((scope_id, parent, reach));
            }
        }
        Ok(())
    }

    /// Raises every chain in `raises` in one store write and publishes the
    /// channels whose watermark moved, once.
    fn raise(
        &self,
        app: &HubApp,
        raises: &BTreeMap<RoomScopedDeliveryChain, (u64, Option<RoomChannelId>)>,
    ) -> Result<(), ScopedRoomError> {
        if raises.is_empty() {
            return Ok(());
        }
        let batch: Vec<(RoomScopedDeliveryChain, u64)> = raises
            .iter()
            .map(|(chain, (seq, _))| (*chain, *seq))
            .collect();
        let rose = app.store().raise_room_scoped_delivery_watermarks(&batch)?;
        let scopes: Vec<StateInvalidationScope> = rose
            .iter()
            .filter_map(|chain| raises.get(chain).and_then(|(_, channel_id)| *channel_id))
            .collect::<BTreeSet<RoomChannelId>>()
            .into_iter()
            .map(|channel_id| StateInvalidationScope::SpaceChannel {
                room_id: self.room_id,
                channel_id,
            })
            .collect();
        tracing::info!(
            target: "hub_latency",
            room = %crate::latency_trace::Short(self.room_id.as_bytes()),
            chains = rose.len(),
            channels = scopes.len(),
            "delivery.raise"
        );
        // Best-effort, like every other invalidation publish: the raise has
        // landed, and a reader not woken sees it on its next read.
        for chunk in scopes.chunks(MAX_STATE_INVALIDATION_SCOPES) {
            let _ = app.publish_state_invalidation(self.local_account_id, chunk.iter().copied());
        }
        Ok(())
    }

    /// The `OpsAdmitted` frames acknowledging, to this session's peer, what
    /// an admission of a push on the session newly admitted (`admitted`): the
    /// operations the peer authored in its own writer lanes, one frame per
    /// lane and 64 ids, ascending. None when the peer is the local account
    /// itself.
    pub(super) fn ops_admitted_frames(
        &self,
        admitted: &[ScopedNewlyAdmitted],
    ) -> Result<Vec<RoomScopedFrame>, ScopedRoomError> {
        let mut lanes: Vec<(RoomScopeIdBody, Vec<RoomOperationId>)> = Vec::new();
        if self.counts() {
            for operation in admitted {
                if operation.author_account_id != self.peer_account_id
                    || !is_lane_of(&operation.scope, self.room_id, self.peer_account_id)
                {
                    continue;
                }
                match lanes
                    .iter_mut()
                    .find(|(scope, _)| *scope == operation.scope)
                {
                    Some((_, ids)) => ids.push(operation.operation_id),
                    None => lanes.push((operation.scope, vec![operation.operation_id])),
                }
            }
        }
        let mut frames = Vec::new();
        for (scope, mut ids) in lanes {
            ids.sort_unstable();
            ids.dedup();
            for chunk in ids.chunks(ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS) {
                frames.push(RoomScopedFrame {
                    version: WireVersion::new(),
                    kind: RoomScopedFrameKind::OpsAdmitted {
                        scope,
                        operation_ids: RoomScopedAdmittedOpsList::new(chunk.to_vec())?,
                    },
                });
            }
        }
        Ok(frames)
    }
}
