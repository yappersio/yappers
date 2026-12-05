//! Pull-only recovery when this member has not yet learned a peer's admission.
use super::{authoring, governance, join::ScopedJoinError, sync};
use crate::HubApp;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, IrohEndpointId, RoomId, RoomOperationId},
    limits::ROOM_SCOPED_SESSION_WANT_OPERATIONS,
    message::MessageType,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind, RoomScopedWantOpsList},
    room_scoped_support::RoomScopedSupportOperation,
    wire::WireVersion,
};
use hub_net::{GenericFrameIoError, ScopedRecvStream, ScopedSendStream};
use hub_room::{AcceptedRoomAccountAuthority, GovernanceInput};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::io::AsyncReadExt;

/// The most new operations one attempt admits; a longer gap takes several attempts.
const MAX_OPS: usize = 256;
const MAX_BYTES: usize = 1024 * 1024;
/// Everything read, held operations included, which count toward no other bound.
const MAX_READ_BYTES: usize = 4 * MAX_BYTES;
/// The most accounts one attempt asks its peer the authority of: authors of the Space
/// governance it pulls that this device never met.
const MAX_AUTHORS: usize = 16;
const DEADLINE: Duration = Duration::from_secs(10);
/// How long past the deadline admitting what an attempt pulled may still take.
const ADMISSION_GRACE: Duration = Duration::from_secs(5);
/// How long a peer has to show Space heads this device lacks before it takes a catch-up slot.
const FIRST_HEADS_DEADLINE: Duration = Duration::from_secs(2);
/// How long a slot is kept, after the first WantOps, for a first verified new operation.
const FIRST_OPS_DEADLINE: Duration = Duration::from_secs(2);
/// How many ancestors of its Space heads this device names with them.
const FRONTIER_ANCESTORS: usize = 64;
const COOLDOWN: Duration = Duration::from_secs(30);
const MAX_PAIRS_PER_ROOM: usize = 1024;
const MAX_PER_ROOM: usize = 4;
/// How many soon-again ends in a row -- `Proven` or `Transient`, with no progress between -- a
/// pair gets before the next is refused: a peer whose genuine operation never becomes admissible
/// cannot hold a slot for good, nor a lasting local fault have every member redial twice a
/// second.
const MAX_SOON_IN_A_ROW: u8 = 3;
/// The most pairs whose last refusal reason is kept for its log ([`CatchUps::note_refusal`]).
const MAX_NOTED_REFUSALS: usize = 1024;

#[derive(Default)]
pub(super) struct CatchUps(Mutex<Book>);
#[derive(Default)]
struct Book {
    rooms: BTreeMap<RoomId, RoomBook>,
    /// The reason each pair was last refused for, until an attempt of its ends otherwise.
    refusals: BTreeMap<(RoomId, AccountId), &'static str>,
}
#[derive(Default)]
struct RoomBook {
    failed: BTreeMap<AccountId, tokio::time::Instant>,
    active: BTreeSet<AccountId>,
    /// Soon-again ends in a row with no progress, by peer, with the last one's time: pruned
    /// like `failed`.
    soon: BTreeMap<AccountId, (u8, tokio::time::Instant)>,
}
impl RoomBook {
    fn is_empty(&self) -> bool {
        self.active.is_empty() && self.failed.is_empty() && self.soon.is_empty()
    }
    fn pairs(&self) -> usize {
        self.failed.len() + self.active.len() + self.soon.len()
    }
    /// Frees one pair's place: the oldest failure, else the oldest soon-again run.
    fn evict_oldest(&mut self) -> bool {
        let failed = self.failed.iter().min_by_key(|(_, at)| **at);
        let soon = self.soon.iter().min_by_key(|(_, (_, at))| *at);
        match (
            failed.map(|(peer, at)| (*peer, *at)),
            soon.map(|(peer, (_, at))| (*peer, *at)),
        ) {
            (Some((peer, _)), _) => self.failed.remove(&peer).is_some(),
            (None, Some((peer, _))) => self.soon.remove(&peer).is_some(),
            (None, None) => false,
        }
    }
}
struct Permit<'a> {
    book: &'a CatchUps,
    room: RoomId,
    peer: AccountId,
    cool_down: bool,
    completed: bool,
    /// Whether the attempt had a kept proof: a likely member, never cooled down.
    proven: bool,
}
impl CatchUps {
    fn begin(&self, room: RoomId, peer: AccountId) -> Result<Permit<'_>, &'static str> {
        let mut book = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = tokio::time::Instant::now();
        // A room whose last entry expired goes with it: unknown rooms never pile up.
        book.rooms.retain(|_, room| {
            room.failed
                .retain(|_, at| now.saturating_duration_since(*at) < COOLDOWN);
            room.soon
                .retain(|_, (_, at)| now.saturating_duration_since(*at) < COOLDOWN);
            !room.is_empty()
        });
        let room_book = book.rooms.entry(room).or_default();
        let refusal = if room_book.failed.contains_key(&peer) {
            Some("pair_cooldown")
        } else if room_book.active.contains(&peer) {
            Some("pair_in_flight")
        } else if room_book.active.len() >= MAX_PER_ROOM {
            Some("room_concurrency")
        } else {
            None
        };
        if let Some(refusal) = refusal {
            return Err(refusal);
        }
        // The cap bounds memory, never a new attempt: the oldest failures go first, then the
        // oldest soon-again runs. Space is reserved for the active attempts too, since
        // cancellation may record a failure.
        while room_book.pairs() >= MAX_PAIRS_PER_ROOM && room_book.evict_oldest() {}
        room_book.active.insert(peer);
        Ok(Permit {
            book: self,
            room,
            peer,
            cool_down: true,
            completed: false,
            proven: false,
        })
    }

    /// `recovered`, as the pair's run of soon-again ends lets it stand: past
    /// [`MAX_SOON_IN_A_ROW`] with no progress between, a `Proven` or `Transient` end is refused.
    /// Progress or membership ends the run, and so does a refusal, whose cooldown follows.
    fn settle(&self, room: RoomId, peer: AccountId, recovered: Recovered) -> Recovered {
        let mut book = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = tokio::time::Instant::now();
        let room_book = book.rooms.entry(room).or_default();
        let settled = match recovered {
            Recovered::Proven(_) | Recovered::Transient => {
                let fresh = !room_book.soon.contains_key(&peer);
                if fresh {
                    while room_book.pairs() >= MAX_PAIRS_PER_ROOM && room_book.evict_oldest() {}
                }
                let run = room_book.soon.entry(peer).or_insert((0, now));
                if run.0 >= MAX_SOON_IN_A_ROW {
                    room_book.soon.remove(&peer);
                    match recovered {
                        Recovered::Proven(reason) => Recovered::Refused(reason),
                        _ => Recovered::Refused("transient_run"),
                    }
                } else {
                    *run = (run.0 + 1, now);
                    recovered
                }
            }
            Recovered::Member | Recovered::Progress | Recovered::Refused(_) => {
                room_book.soon.remove(&peer);
                recovered
            }
        };
        if room_book.is_empty() {
            book.rooms.remove(&room);
        }
        settled
    }

    /// The reason to log for a pair's attempt that ended `recovered`, once per change: a
    /// refusal for a reason other than the pair's last one. A cooldown's refusal only repeats
    /// the one that started it, and any other end forgets the last.
    pub(super) fn note_refusal(
        &self,
        room: RoomId,
        peer: AccountId,
        recovered: Recovered,
    ) -> Option<&'static str> {
        let mut book = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Recovered::Refused(reason) = recovered else {
            book.refusals.remove(&(room, peer));
            return None;
        };
        if reason == "pair_cooldown" || book.refusals.get(&(room, peer)) == Some(&reason) {
            return None;
        }
        if book.refusals.len() >= MAX_NOTED_REFUSALS {
            book.refusals.clear();
        }
        book.refusals.insert((room, peer), reason);
        Some(reason)
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut book = self.book.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = book.rooms.get_mut(&self.room) {
            room.active.remove(&self.peer);
            if self.cool_down {
                room.failed.insert(self.peer, tokio::time::Instant::now());
            }
            if room.is_empty() {
                book.rooms.remove(&self.room);
            }
        }
        drop(book);
        if !self.completed {
            log_failure(self.room, self.peer, "cancelled");
        }
    }
}

/// How a catch-up ended, which decides the caller's BUSY delay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Recovered {
    /// The peer is a member now: it redials into a member session.
    Member,
    /// Not a member yet, but verified Space governance was admitted: the peer redials soon,
    /// with no cooldown recorded, and the next attempt goes on from the new frontier.
    Progress,
    /// A local, transient fault: the peer retries soon, with no cooldown recorded.
    Transient,
    /// The peer proved genuine Space history -- a kept proof -- but the attempt ended short of
    /// its admission for the reason named (its deadline, an author it could not vouch for):
    /// a likely member, which retries soon, with no cooldown recorded.
    Proven(&'static str),
    /// Not a member, or the attempt failed, for the reason named.
    Refused(&'static str),
}

fn log_failure(room: RoomId, peer: AccountId, reason: &'static str) {
    tracing::debug!(?room, ?peer, reason, "scoped governance catch-up failed");
}

fn proven(room: RoomId, peer: AccountId, reason: &'static str) -> Recovered {
    log_failure(room, peer, reason);
    Recovered::Proven(reason)
}

fn refused(room: RoomId, peer: AccountId, reason: &'static str) -> Recovered {
    log_failure(room, peer, reason);
    Recovered::Refused(reason)
}

/// Notes how a catch-up with `peer` ended and the BUSY delay its close names (test builds
/// only).
pub(super) fn note_ended(app: &HubApp, peer: AccountId, recovered: Recovered, retry_after_ms: u32) {
    hooks::ended(app, peer, recovered, retry_after_ms);
}

pub(super) fn member_opening(frame: &RoomScopedFrame) -> bool {
    !matches!(
        frame.kind,
        RoomScopedFrameKind::JoinLinkRequest { .. }
            | RoomScopedFrameKind::JoinRequest(..)
            | RoomScopedFrameKind::Close { .. }
    )
}

/// Never answers a request or sends Space data: only this device's Space-governance head ids,
/// before its first WantOps, then WantOps and requests for the authority of authors it never
/// met, followed by the caller's Close. A catch-up slot is taken only once the peer's Space
/// heads name an operation this device lacks.
///
/// Each attempt admits at most [`MAX_OPS`] new operations: the causally complete part of what
/// it pulled, which the peer sends oldest first. What it admits stays, as from any member.
/// Short of the peer's membership, an attempt that admitted something asks a redial soon.
///
/// With `awaited` `None`, a peer that proves first -- one a known invite-only Space never
/// admitted, say -- this device's heads wait until the peer pushed a Space-governance
/// operation that verifies under an author this device knows: before, it learns nothing of
/// this device's frontier. Nothing such a peer brings a Space this device holds nothing of is
/// admitted. With `awaited` `Some`, the peer brings history with no proof first: the issuer of
/// a fresh join (nothing required), or a member the account's directory hints at for a Space
/// it only lists, whose history must hold one of the required listed memberships -- asked for
/// by id -- or nothing of it is admitted.
///
/// `blind` (owner decision 2026-10-25), for a Space the account's directory hides here: the
/// attempt reads the Space as one this device holds nothing of -- no operation held, no
/// member, invitee or past member -- after the same reads, and admits nothing, so the peer
/// sees what a Space this device never held shows it.
pub(super) async fn recover(
    app: &Arc<HubApp>,
    (room, peer, endpoint): (RoomId, AccountId, IrohEndpointId),
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    opening: RoomScopedFrame,
    awaited: Option<&[RoomOperationId]>,
    blind: bool,
) -> Recovered {
    hooks::opening(app, &opening.kind);
    let mut permit = None;
    let deadline = tokio::time::Instant::now() + DEADLINE;
    let outcome = tokio::time::timeout_at(
        deadline + ADMISSION_GRACE,
        pull(
            app,
            (room, peer, endpoint),
            send,
            recv,
            opening,
            deadline,
            (awaited, blind),
            &mut permit,
        ),
    )
    .await;
    let recovered = match outcome {
        Ok(Ok(recovered)) => recovered,
        Ok(Err(error)) if super::join::transient_join_error(&error) => {
            tracing::debug!(
                ?room,
                ?peer,
                ?error,
                "scoped governance catch-up hit a transient fault"
            );
            Recovered::Transient
        }
        Ok(Err(error)) => {
            tracing::debug!(
                ?room,
                ?peer,
                ?error,
                reason = "validation_or_store_error",
                "scoped governance catch-up failed"
            );
            Recovered::Refused("validation_or_store_error")
        }
        Err(_) if permit.as_ref().is_some_and(|permit| permit.proven) => {
            proven(room, peer, "deadline")
        }
        Err(_) => refused(room, peer, "deadline"),
    };
    let recovered = app
        .scoped_room_runtime
        .join_catch_ups
        .settle(room, peer, recovered);
    if let Some(permit) = permit.as_mut() {
        permit.completed = true;
        permit.cool_down = matches!(recovered, Recovered::Refused(_));
    }
    recovered
}

async fn write(
    app: &HubApp,
    send: &mut ScopedSendStream,
    frame: RoomScopedFrame,
) -> Result<(), ScopedJoinError> {
    let body = encode_canonical_body(&frame)?;
    hub_net::write_frame_generic(send, MessageType::RoomScoped, &body, DEADLINE).await?;
    hooks::sent(app, frame.kind);
    Ok(())
}

/// Test-only observation and fault injection; empty in every other build.
#[cfg(test)]
mod hooks {
    use crate::HubApp;
    use hub_core::room_scoped_session::RoomScopedFrameKind;

    /// The first catch-up's opening: a redial after BUSY opens with another frame.
    pub(super) fn opening(app: &HubApp, kind: &RoomScopedFrameKind) {
        let mut first = app.scoped_room_runtime.catch_up_first.lock().unwrap();
        first.get_or_insert_with(|| kind.clone());
    }
    pub(super) fn sent(app: &HubApp, kind: RoomScopedFrameKind) {
        app.scoped_room_runtime
            .catch_up_sent
            .lock()
            .unwrap()
            .push(kind);
    }
    pub(super) fn ended(
        app: &HubApp,
        peer: hub_core::ids::AccountId,
        recovered: super::Recovered,
        retry_after_ms: u32,
    ) {
        app.scoped_room_runtime
            .catch_up_ended
            .lock()
            .unwrap()
            .push((peer, recovered, retry_after_ms));
    }
    /// Once armed, the next relayed authority finds the reception budget full.
    pub(super) fn reception_full(app: &HubApp) -> bool {
        app.scoped_room_runtime
            .catch_up_reception_full
            .swap(false, std::sync::atomic::Ordering::SeqCst)
    }
    pub(super) fn fault(app: &HubApp) -> Result<(), super::super::ScopedRoomError> {
        let fault = &app.scoped_room_runtime.catch_up_transient;
        if fault.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return Err(super::super::ScopedRoomError::StoreReopened);
        }
        Ok(())
    }
}
#[cfg(not(test))]
mod hooks {
    use crate::HubApp;
    use hub_core::room_scoped_session::RoomScopedFrameKind;

    pub(super) fn opening(_: &HubApp, _: &RoomScopedFrameKind) {}
    pub(super) fn sent(_: &HubApp, _: RoomScopedFrameKind) {}
    pub(super) fn reception_full(_: &HubApp) -> bool {
        false
    }
    pub(super) fn ended(_: &HubApp, _: hub_core::ids::AccountId, _: super::Recovered, _: u32) {}
    pub(super) fn fault(_: &HubApp) -> Result<(), super::super::ScopedRoomError> {
        Ok(())
    }
}

/// How an attempt stops: refused outright, or finished with what it pulled admitted.
#[derive(Clone, Copy)]
enum Stop {
    /// The peer sent what no member does, or no heads in time: nothing is admitted.
    Refuse(&'static str),
    /// A bound, a window or the deadline, the peer's end or a complete closure: the causally
    /// complete part pulled, if any, is admitted.
    Finish(&'static str),
}

/// What one attempt pulled. Only operations this device lacks are kept, each verified before
/// it is staged; one whose author this device cannot resolve waits here, unverified and for
/// this attempt only, on the authority asked of the peer, never in the pending buffer.
#[derive(Default)]
struct Pulled {
    /// Verified, with the references each rests on that this device does not hold.
    staged: BTreeMap<RoomOperationId, (SignedRoomScopedOperation, Vec<RoomOperationId>)>,
    /// `staged` in arrival order: the peer sends ancestors first.
    order: Vec<RoomOperationId>,
    missing: BTreeSet<RoomOperationId>,
    asked: BTreeSet<RoomOperationId>,
    /// Unverified, by author, until the author's authority comes.
    waiting: BTreeMap<AccountId, Vec<SignedRoomScopedOperation>>,
    waiting_ids: BTreeSet<RoomOperationId>,
    /// By an author the peer had no authority of: rejected, never asked for again.
    dropped: BTreeSet<RoomOperationId>,
    unavailable: BTreeSet<AccountId>,
    requests: BTreeMap<AccountId, sync::PendingAuthorityRequest>,
    /// Authors whose operations wait here and whose authority is not asked for yet.
    unasked: Vec<AccountId>,
    authors_asked: usize,
    /// For this attempt's resolution only; kept after admission only for a member.
    fetched: BTreeMap<AccountId, Arc<AcceptedRoomAccountAuthority>>,
    /// #210: the held authority of each author an operation of which did not verify under it,
    /// whose current authority is asked of the peer once per attempt and adopted only as an
    /// extension of this one ([`AcceptedRoomAccountAuthority::extended_by`]).
    stale: BTreeMap<AccountId, Arc<AcceptedRoomAccountAuthority>>,
}

type Held<'a> = dyn Fn(RoomOperationId) -> Result<bool, ScopedJoinError> + 'a;

impl Pulled {
    fn known(&self, id: &RoomOperationId) -> bool {
        self.staged.contains_key(id) || self.waiting_ids.contains(id) || self.dropped.contains(id)
    }

    fn new_ops(&self) -> usize {
        self.staged.len() + self.waiting_ids.len()
    }

    /// Rejects what waits on `author`, whose authority this attempt will not have.
    fn give_up(&mut self, author: AccountId) {
        self.unavailable.insert(author);
        for op in self.waiting.remove(&author).unwrap_or_default() {
            let id = op.unsigned.operation_id;
            self.waiting_ids.remove(&id);
            self.dropped.insert(id);
        }
    }

    /// Stages verified `op`: what it rests on and nothing here holds is wanted next.
    fn stage(
        &mut self,
        op: SignedRoomScopedOperation,
        input: &GovernanceInput,
        held: &Held<'_>,
    ) -> Result<Option<Stop>, ScopedJoinError> {
        let id = op.unsigned.operation_id;
        let mut lacking = Vec::new();
        for (parent, _) in input.references() {
            if held(parent)? {
                continue;
            }
            lacking.push(parent);
            if !self.known(&parent) {
                self.missing.insert(parent);
                if self.missing.len() > MAX_OPS {
                    return Ok(Some(Stop::Finish("missing_reference_limit")));
                }
            }
        }
        self.missing.remove(&id);
        self.staged.insert(id, (op, lacking));
        self.order.push(id);
        Ok(None)
    }

    /// The staged operations every reference of which this device holds or the batch itself
    /// carries, oldest first: what an attempt admits.
    fn batch(&self) -> Vec<SignedRoomScopedOperation> {
        let mut complete = BTreeSet::new();
        let mut batch = Vec::new();
        loop {
            let before = complete.len();
            for id in &self.order {
                let (op, lacking) = &self.staged[id];
                if !complete.contains(id) && lacking.iter().all(|parent| complete.contains(parent))
                {
                    complete.insert(*id);
                    batch.push(op.clone());
                }
            }
            if complete.len() == before {
                return batch;
            }
        }
    }
}

/// Whether `op` is signed by a device of `authority` and carries its loss provenance.
fn verifies(
    space: RoomScopeIdBody,
    op: &SignedRoomScopedOperation,
    authority: &AcceptedRoomAccountAuthority,
) -> bool {
    let record = RoomScopedSupportOperation {
        version: WireVersion::new(),
        scope: space,
        operation_id: op.unsigned.operation_id,
    };
    // GOV-03: a removed device's record signed after its removal is staged like any other;
    // admission refuses it unless a verified record of the batch rests on it (ADR 0062 R2), so
    // a device catching up keeps the Space an older holder admitted.
    hub_room::verify_scoped_support_signature(&record, op, authority).is_ok()
}

/// Whether `op` is a target invite, which every ticket carries whole: no proof of history.
fn is_invite(op: &SignedRoomScopedOperation) -> bool {
    matches!(
        decode_room_scoped_control_action(op),
        Ok(DecodedRoomScopedControlAction::TargetInviteCreated(_))
    )
}

fn governance_input(op: &SignedRoomScopedOperation) -> Result<GovernanceInput, ScopedJoinError> {
    GovernanceInput::from_operation(Arc::new(op.clone()))
        .map_err(|_| ScopedJoinError::Protocol("invalid recovery governance header"))
}

#[allow(clippy::too_many_arguments)]
async fn pull<'a>(
    app: &'a Arc<HubApp>,
    (room, peer, endpoint): (RoomId, AccountId, IrohEndpointId),
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    opening: RoomScopedFrame,
    deadline: tokio::time::Instant,
    (awaited, blind): (Option<&[RoomOperationId]>, bool),
    permit: &mut Option<Permit<'a>>,
) -> Result<Recovered, ScopedJoinError> {
    let prove_first = awaited.is_none();
    let required = awaited.unwrap_or_default();
    let space = authoring::space_scope(room);
    let space_id = hub_core::room_scope::derive_room_scope_id(&space)?;
    let store = app.store();
    let held_authority = app.scoped_room_runtime.held_unadmitted(room, peer);
    // Only an operation by an author this Space ever admitted, or invites now, proves the peer
    // holds its history: one it or a throwaway account signed keeps no slot and unlocks no
    // heads. Blind, the Space reads as one with no genesis: nobody joined, is a member or is
    // invited.
    let state = crate::run_store_work(|| governance::state(app, room))?;
    let now_ms = super::session_runtime::current_time_ms().unwrap_or_default();
    let invited = |author: AccountId| state.open_invites_to(author, now_ms).next().is_some();
    // Ever joined, or invited now: enough for a held historical operation to unlock heads.
    let standing = |author: AccountId| !blind && (state.has_joined(author) || invited(author));
    // A current member, or invited now: only that keeps a slot. A removed or banned account
    // still signs operations that verify and are new, and governance rejects them.
    let current = |author: AccountId| !blind && (state.is_member(author) || invited(author));
    let holds_nothing = blind || state.genesis_operation_id().is_none();
    // The one resolver of this catch-up, the handshake's held authority included; it never
    // reads the pending buffer.
    let scoped = app.scoped_rooms().for_catch_up(held_authority.clone());
    let local_account = crate::run_store_work(|| app.scoped_rooms().local_account_id())?;
    // Blind, every id is looked up as in a Space this device does not know, and none is held.
    let held = |id: RoomOperationId| -> Result<bool, ScopedJoinError> {
        let found = store
            .room_scoped_durable_operation(space_id, id)
            .map_err(super::ScopedRoomError::from)?
            .is_some();
        Ok(found && !blind)
    };
    let first_heads_deadline = tokio::time::Instant::now() + FIRST_HEADS_DEADLINE;
    // Set by the first WantOps: a slot is kept past it only once `kept`; its expiry still
    // admits the causally complete part pulled until then.
    let mut first_ops_deadline = None;
    let mut pulled = Pulled::default();
    let mut heads_sent = false;
    // Proof from the peer of genuine Space history: an operation verified under an author with
    // standing here (one the Space admitted, or invites now), never an invite, which tickets
    // carry. One this device holds may unlock the heads of a `prove_first` peer at most; only a
    // new one keeps the slot past the first-operation window.
    let (mut unlocked, mut kept) = (false, false);
    let mut read = hub_core::frame::FRAME_HEADER_LEN + encode_canonical_body(&opening)?.len();
    // What counts toward MAX_BYTES: everything read but the operations this device holds.
    let mut bytes = read;
    let mut next = Some(opening);
    let stop = 'pull: loop {
        let frame = match next.take() {
            Some(frame) => frame,
            None => {
                let remaining = MAX_READ_BYTES.saturating_sub(read);
                if remaining == 0 {
                    break 'pull Stop::Finish("byte_limit");
                }
                // Take caps bytes read; the generic reader can still allocate the declared
                // body length, bounded by the protocol's frame maximum.
                let mut limited = (&mut *recv).take(remaining as u64);
                let reading =
                    hub_net::read_frame_generic(&mut limited, &[MessageType::RoomScoped], DEADLINE);
                // Without a slot, no heads in time refuse; with one, the first-operation window
                // or the deadline ends the attempt, admitting the complete part pulled.
                let (at, late) = match (permit.is_some(), first_ops_deadline) {
                    (false, _) => (first_heads_deadline, Stop::Refuse("no_first_heads")),
                    (true, Some(at)) if !kept => (at, Stop::Finish("no_verified_operation")),
                    _ => (deadline, Stop::Finish("deadline")),
                };
                let result = match tokio::time::timeout_at(at.min(deadline), reading).await {
                    Ok(result) => result,
                    Err(_) => break 'pull late,
                };
                let raw = match result {
                    Ok(raw) => raw,
                    Err(_) if limited.limit() == 0 => break 'pull Stop::Finish("byte_limit"),
                    Err(GenericFrameIoError::Io(error))
                        if error.kind() == std::io::ErrorKind::UnexpectedEof =>
                    {
                        break 'pull Stop::Finish("peer_eof");
                    }
                    Err(error) => return Err(error.into()),
                };
                let len = remaining - limited.limit() as usize;
                read += len;
                bytes += len;
                decode_canonical_body::<RoomScopedFrame>(raw.body())?
            }
        };
        match frame.kind {
            RoomScopedFrameKind::Heads { scope, heads, .. } if scope == space => {
                let lacking = crate::run_store_work(|| -> Result<_, ScopedJoinError> {
                    let (mut lacking, mut new) = (Vec::new(), 0);
                    for id in heads.into_inner() {
                        // A `prove_first` peer is asked for every id it names, held or not, so
                        // its answer shows nothing of what this device holds.
                        if !pulled.known(&id) && (prove_first || !held(id)?) {
                            new += usize::from(!pulled.missing.contains(&id));
                            lacking.push(id);
                            if pulled.missing.len() + new > MAX_OPS {
                                break;
                            }
                        }
                    }
                    // A listed Space's required memberships are asked for by id with the heads.
                    for id in required {
                        if !pulled.known(id)
                            && !pulled.missing.contains(id)
                            && !lacking.contains(id)
                        {
                            lacking.push(*id);
                        }
                    }
                    Ok(lacking)
                })?;
                if permit.is_none() && !lacking.is_empty() {
                    match app.scoped_room_runtime.join_catch_ups.begin(room, peer) {
                        Ok(begun) => *permit = Some(begun),
                        Err(reason) => break 'pull Stop::Refuse(reason),
                    }
                }
                // The member may advertise a partially served closure again.
                for id in lacking {
                    pulled.missing.insert(id);
                    pulled.asked.remove(&id);
                }
            }
            // Pushes count only once a slot is taken: before, they are read past unjudged.
            RoomScopedFrameKind::OpsPush { ops, .. } if permit.is_some() => {
                let (stop, unknown) = crate::run_store_work(|| -> Result<_, ScopedJoinError> {
                    let mut authorities =
                        BTreeMap::<AccountId, Option<Arc<AcceptedRoomAccountAuthority>>>::new();
                    let mut unknown = Vec::new();
                    for op in ops.into_inner() {
                        let id = op.unsigned.operation_id;
                        if op.unsigned.id_body.scope != space {
                            if pulled.missing.contains(&id) {
                                return Ok((
                                    Some(Stop::Refuse("foreign_dependency_scope")),
                                    unknown,
                                ));
                            }
                            continue;
                        }
                        let known = pulled.known(&id);
                        let is_held = !known && held(id)?;
                        if known || is_held {
                            // Only operations this device lacks count toward the bounds.
                            bytes = bytes.saturating_sub(encode_canonical_body(&op)?.len());
                            // A held id a `prove_first` peer was asked for is answered.
                            pulled.missing.remove(&id);
                            let author = op.unsigned.id_body.author_account_id;
                            if prove_first
                                && is_held
                                && !unlocked
                                && standing(author)
                                && !is_invite(&op)
                            {
                                unlocked = scoped
                                    .resolve_authority(room, author)
                                    .is_ok_and(|authority| verifies(space, &op, &authority));
                            }
                            continue;
                        }
                        if pulled.new_ops() >= MAX_OPS {
                            return Ok((Some(Stop::Finish("operation_limit")), unknown));
                        }
                        op.validate_integrity()
                            .map_err(|_| ScopedJoinError::Protocol("invalid recovery operation"))?;
                        let input = governance_input(&op)?;
                        let author = op.unsigned.id_body.author_account_id;
                        if pulled.unavailable.contains(&author) {
                            pulled.missing.remove(&id);
                            pulled.dropped.insert(id);
                            continue;
                        }
                        // Nothing counts as new until its author resolves and its signature
                        // verifies: a catch-up never leaves a forgery waiting on an author.
                        let authority = match authorities.entry(author) {
                            btree_map::Entry::Occupied(entry) => entry.get().clone(),
                            btree_map::Entry::Vacant(entry) => {
                                let resolved = match pulled.fetched.get(&author) {
                                    Some(authority) => Some(Arc::clone(authority)),
                                    None => match scoped.resolve_authority(room, author) {
                                        Ok(authority) => Some(authority),
                                        Err(super::ScopedRoomError::AuthorityUnavailable {
                                            ..
                                        }) => None,
                                        Err(error) => return Err(error.into()),
                                    },
                                };
                                entry.insert(resolved).clone()
                            }
                        };
                        let Some(authority) = authority else {
                            // Its author's authority is asked of the peer; until it comes the
                            // operation waits here.
                            if !pulled.waiting.contains_key(&author)
                                && !pulled.requests.contains_key(&author)
                            {
                                unknown.push(author);
                            }
                            pulled.waiting.entry(author).or_default().push(op);
                            pulled.waiting_ids.insert(id);
                            pulled.missing.remove(&id);
                            continue;
                        };
                        if !verifies(space, &op, &authority) {
                            // #210: an author whose held authority predates a device it added
                            // may have moved on: its current authority is asked of the peer once,
                            // and the operation waits for it. An authority this attempt already
                            // fetched, or the local account's own, is final.
                            if author == local_account || pulled.fetched.contains_key(&author) {
                                return Ok((Some(Stop::Refuse("unverified_operation")), unknown));
                            }
                            if let btree_map::Entry::Vacant(entry) = pulled.stale.entry(author) {
                                entry.insert(Arc::clone(&authority));
                                if !pulled.waiting.contains_key(&author)
                                    && !pulled.requests.contains_key(&author)
                                {
                                    unknown.push(author);
                                }
                            }
                            pulled.waiting.entry(author).or_default().push(op);
                            pulled.waiting_ids.insert(id);
                            pulled.missing.remove(&id);
                            continue;
                        }
                        if current(author) && !is_invite(&op) {
                            (kept, unlocked) = (true, true);
                        }
                        if let Some(stop) = pulled.stage(op, &input, &held)? {
                            return Ok((Some(stop), unknown));
                        }
                    }
                    Ok((None, unknown))
                })?;
                if let Some(stop) = stop {
                    break 'pull stop;
                }
                pulled.unasked.extend(unknown);
            }
            // The member session's relay answers, validated as that session validates them.
            RoomScopedFrameKind::AuthorityResponsePage {
                account_id,
                nonce,
                page,
            } if permit.is_some() => {
                let Some(mut pending) = pulled.requests.remove(&account_id) else {
                    continue;
                };
                if pending.nonce != nonce {
                    pulled.requests.insert(account_id, pending);
                    continue;
                }
                // The answer's first page reserves its declared closure in the app's authority
                // reception budget, as a member session's does; with no room, the author's
                // operations are given up for this attempt.
                if pending.reservation.is_none() {
                    let declared = u64::from(page.commitment.aggregate_closure_byte_count);
                    let reception = app.scoped_room_runtime.authority_reception();
                    let reserved = (!hooks::reception_full(app))
                        .then(|| reception.try_reserve(endpoint, declared))
                        .flatten();
                    match reserved {
                        Some(reservation) => pending.reservation = Some(reservation),
                        None => {
                            pulled.give_up(account_id);
                            continue;
                        }
                    }
                }
                let Ok(assembled) =
                    sync::assemble_relayed_authority(room, account_id, &mut pending, page)
                else {
                    break 'pull Stop::Refuse("unverified_authority");
                };
                let Some(authority) = assembled else {
                    pulled.requests.insert(account_id, pending);
                    continue;
                };
                // #210: a refresh of a held authority is adopted only as its extension: the
                // peer's answer adds root-signed governance of the same account and never
                // takes a removal or a manifest away.
                let authority = match pulled.stale.get(&account_id) {
                    Some(held) => match held.extended_by(&authority) {
                        Ok(extended) => extended,
                        // An answer that does not extend the held authority gives up this
                        // author's operations for the attempt, not the whole pull.
                        Err(_) => {
                            pulled.give_up(account_id);
                            continue;
                        }
                    },
                    None => authority,
                };
                let authority = Arc::new(authority);
                pulled.fetched.insert(account_id, Arc::clone(&authority));
                let waiting = pulled.waiting.remove(&account_id).unwrap_or_default();
                let stop = crate::run_store_work(|| -> Result<_, ScopedJoinError> {
                    for op in waiting {
                        pulled.waiting_ids.remove(&op.unsigned.operation_id);
                        let input = governance_input(&op)?;
                        if !verifies(space, &op, &authority) {
                            return Ok(Some(Stop::Refuse("unverified_operation")));
                        }
                        if let Some(stop) = pulled.stage(op, &input, &held)? {
                            return Ok(Some(stop));
                        }
                    }
                    Ok(None)
                })?;
                if let Some(stop) = stop {
                    break 'pull stop;
                }
            }
            // What the peer cannot vouch for is rejected, and what rests on it is not admitted.
            RoomScopedFrameKind::AuthorityUnavailable { account_id, nonce }
                if pulled
                    .requests
                    .get(&account_id)
                    .is_some_and(|pending| pending.nonce == nonce) =>
            {
                pulled.requests.remove(&account_id);
                pulled.give_up(account_id);
            }
            RoomScopedFrameKind::Close { .. } => break 'pull Stop::Finish("peer_closed"),
            _ => {} // Catalogs, objects, keys and every other scope are ignored.
        }
        // A `prove_first` peer is asked for no authority before it unlocked this device's
        // heads: a request would show it which authors this device lacks.
        if !prove_first || unlocked {
            for account_id in std::mem::take(&mut pulled.unasked) {
                if pulled.authors_asked >= MAX_AUTHORS {
                    break 'pull Stop::Finish("author_limit");
                }
                let nonce = sync::fresh_authority_request_nonce()?;
                let kind = RoomScopedFrameKind::AuthorityRequest { account_id, nonce };
                write(app, send, frame_of(kind)).await?;
                pulled
                    .requests
                    .insert(account_id, sync::PendingAuthorityRequest::new(nonce));
                pulled.authors_asked += 1;
            }
        }
        if kept && let Some(permit) = permit.as_mut() {
            permit.proven = true;
        }
        if bytes > MAX_BYTES {
            break 'pull Stop::Finish("byte_limit");
        }
        if pulled.missing.len() > MAX_OPS {
            break 'pull Stop::Finish("missing_reference_limit");
        }
        if permit.is_none() {
            continue;
        }
        if pulled.missing.is_empty() && pulled.requests.is_empty() {
            break 'pull Stop::Finish("complete");
        }
        if pulled.new_ops() >= MAX_OPS {
            break 'pull Stop::Finish("operation_limit");
        }
        let want: Vec<_> = pulled.missing.difference(&pulled.asked).copied().collect();
        // A peer that must prove first walks from its own heads until it did; then the
        // frontier goes at once.
        let frontier_due = if prove_first {
            unlocked
        } else {
            !want.is_empty()
        };
        if frontier_due && !heads_sent {
            // Op ids of this device's Space-governance frontier and a few of their ancestors,
            // nothing else: the peer's answer stops there instead of walking back to genesis.
            let frames = crate::run_store_work(|| {
                super::sync::frontier_frames(store, space, FRONTIER_ANCESTORS)
            })?;
            for frame in frames {
                write(app, send, frame).await?;
            }
            heads_sent = true;
        }
        // A bounded WantOps identifies only what this peer itself advertised or supplied.
        for ids in want.chunks(ROOM_SCOPED_SESSION_WANT_OPERATIONS) {
            let kind = RoomScopedFrameKind::WantOps {
                operation_ids: RoomScopedWantOpsList::new(ids.to_vec())?,
            };
            write(app, send, frame_of(kind)).await?;
            pulled.asked.extend(ids);
            first_ops_deadline
                .get_or_insert_with(|| tokio::time::Instant::now() + FIRST_OPS_DEADLINE);
        }
    };
    let reason = match stop {
        Stop::Refuse(reason) => return Ok(refused(room, peer, reason)),
        Stop::Finish(reason) => reason,
    };
    // A Space the account's directory only lists takes a history only with a listed
    // membership of the local account in it, verified: a stale or foreign one admits nothing.
    if !required.is_empty() && !required.iter().any(|id| pulled.staged.contains_key(id)) {
        return Ok(refused(room, peer, "listed_membership_missing"));
    }
    let batch = pulled.batch();
    // A Space this device holds nothing of, or reads so blind, takes no history from a peer
    // that proves first: no stranger plants a Space here, and a hidden one learns nothing.
    if batch.is_empty() || (prove_first && holds_nothing) {
        let reason = match reason {
            "complete" if pulled.staged.is_empty() => "no_new_operations",
            // What was staged rests on an author the peer could not vouch for.
            "complete" if batch.is_empty() => "unknown_author",
            "complete" => "holds_nothing",
            other => other,
        };
        if kept {
            return Ok(proven(room, peer, reason));
        }
        return Ok(refused(room, peer, reason));
    }
    let new: BTreeSet<RoomOperationId> = batch.iter().map(|op| op.unsigned.operation_id).collect();
    // All network input is staged and verified first. Admission then judges every operation
    // as one any member sent, and keeps none of them pending.
    let scoped = app.scoped_rooms().for_catch_up(
        held_authority
            .into_iter()
            .chain(pulled.fetched.values().cloned()),
    );
    let report = crate::run_store_work(|| {
        hooks::fault(app)?;
        scoped.admit_catch_up(room, peer, batch)
    })?;
    let member = crate::run_store_work(|| -> Result<bool, super::ScopedRoomError> {
        let state = governance::state(app, room)?;
        let rooms = app.scoped_rooms();
        // A fetched authority stays only for an author this admission left a member.
        for (account, authority) in &pulled.fetched {
            if state.is_member(*account) {
                rooms.persist_peer_account_authority(authority)?;
            }
        }
        let member = state.is_member(peer);
        if member {
            rooms.persist_admitted_peer_authority(room, peer)?;
        }
        Ok(member)
    })?;
    if member {
        return Ok(Recovered::Member);
    }
    let progress = report.admitted.iter().any(|id| new.contains(id));
    tracing::debug!(
        ?room,
        ?peer,
        admitted = report.admitted.len(),
        rejected = report.rejected.len(),
        reason,
        progress,
        "scoped governance catch-up ended short of the peer's admission"
    );
    Ok(if progress {
        Recovered::Progress
    } else if kept {
        Recovered::Proven("admission_not_member")
    } else {
        Recovered::Refused("admission_not_member")
    })
}

fn frame_of(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

#[cfg(test)]
#[path = "join_catch_up_tests.rs"]
mod tests;
