//! Pull-only recovery when this member has not yet learned a peer's admission.
use super::{authoring, governance, join::ScopedJoinError};
use crate::HubApp;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId, RoomOperationId},
    limits::ROOM_SCOPED_SESSION_WANT_OPERATIONS,
    message::MessageType,
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind, RoomScopedWantOpsList},
    room_scoped_support::RoomScopedSupportOperation,
    wire::WireVersion,
};
use hub_net::{GenericFrameIoError, ScopedRecvStream, ScopedSendStream};
use hub_room::GovernanceInput;
use std::{
    collections::{BTreeMap, BTreeSet, btree_map},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::io::AsyncReadExt;

const MAX_OPS: usize = 256;
const MAX_BYTES: usize = 1024 * 1024;
/// Everything read, held operations included, which count toward no other bound.
const MAX_READ_BYTES: usize = 4 * MAX_BYTES;
const DEADLINE: Duration = Duration::from_secs(10);
/// How long a peer has to show Space heads this device lacks before it takes a catch-up slot.
const FIRST_HEADS_DEADLINE: Duration = Duration::from_secs(2);
/// How long a slot is kept, after the first WantOps, for a first verified new operation.
const FIRST_OPS_DEADLINE: Duration = Duration::from_secs(2);
/// How many ancestors of its Space heads this device names with them.
const FRONTIER_ANCESTORS: usize = 64;
const COOLDOWN: Duration = Duration::from_secs(30);
const MAX_PAIRS_PER_ROOM: usize = 1024;
const MAX_PER_ROOM: usize = 4;

#[derive(Default)]
pub(super) struct CatchUps(Mutex<Book>);
#[derive(Default)]
struct Book {
    rooms: BTreeMap<RoomId, RoomBook>,
}
#[derive(Default)]
struct RoomBook {
    failed: BTreeMap<AccountId, tokio::time::Instant>,
    active: BTreeSet<AccountId>,
}
struct Permit<'a> {
    book: &'a CatchUps,
    room: RoomId,
    peer: AccountId,
    cool_down: bool,
    completed: bool,
}
impl CatchUps {
    fn begin(&self, room: RoomId, peer: AccountId) -> Result<Permit<'_>, &'static str> {
        let mut book = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = tokio::time::Instant::now();
        book.rooms.retain(|_, room| {
            room.failed
                .retain(|_, at| now.saturating_duration_since(*at) < COOLDOWN);
            !room.active.is_empty() || !room.failed.is_empty()
        });
        let room_book = book.rooms.entry(room).or_default();
        if room_book.failed.contains_key(&peer) {
            return Err("pair_cooldown");
        }
        if room_book.active.contains(&peer) {
            return Err("pair_in_flight");
        }
        if room_book.active.len() >= MAX_PER_ROOM {
            return Err("room_concurrency");
        }
        // The cap bounds memory, never a new attempt: the oldest failures go first. Space is
        // reserved for the active attempts too, since cancellation may record a failure.
        while room_book.failed.len() + room_book.active.len() >= MAX_PAIRS_PER_ROOM {
            let Some(oldest) = room_book
                .failed
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(peer, _)| *peer)
            else {
                break;
            };
            room_book.failed.remove(&oldest);
        }
        room_book.active.insert(peer);
        Ok(Permit {
            book: self,
            room,
            peer,
            cool_down: true,
            completed: false,
        })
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
            if room.active.is_empty() && room.failed.is_empty() {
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
    /// A local, transient fault: the peer retries soon, with no cooldown recorded.
    Transient,
    /// Not a member, or the attempt failed.
    Refused,
}

fn log_failure(room: RoomId, peer: AccountId, reason: &'static str) {
    tracing::debug!(?room, ?peer, reason, "scoped governance catch-up failed");
}

fn refused(room: RoomId, peer: AccountId, reason: &'static str) -> Recovered {
    log_failure(room, peer, reason);
    Recovered::Refused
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
/// before its first WantOps, then WantOps, followed by the caller's Close. A catch-up slot is
/// taken only once the peer's Space heads name an operation this device lacks.
pub(super) async fn recover(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    opening: RoomScopedFrame,
) -> Recovered {
    hooks::opening(app, &opening.kind);
    let mut permit = None;
    let deadline = tokio::time::Instant::now() + DEADLINE;
    let outcome = tokio::time::timeout_at(
        deadline,
        pull(app, room, peer, send, recv, opening, deadline, &mut permit),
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
            Recovered::Refused
        }
        Err(_) => refused(room, peer, "deadline"),
    };
    if let Some(permit) = permit.as_mut() {
        permit.completed = true;
        permit.cool_down = recovered == Recovered::Refused;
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
    pub(super) fn fault(_: &HubApp) -> Result<(), super::super::ScopedRoomError> {
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
async fn pull<'a>(
    app: &'a Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    opening: RoomScopedFrame,
    deadline: tokio::time::Instant,
    permit: &mut Option<Permit<'a>>,
) -> Result<Recovered, ScopedJoinError> {
    let space = authoring::space_scope(room);
    let space_id = hub_core::room_scope::derive_room_scope_id(&space)?;
    let store = app.store();
    // The one resolver of this catch-up, the handshake's held authority included; it never
    // reads the pending buffer.
    let scoped = app
        .scoped_rooms()
        .for_catch_up(app.scoped_room_runtime.held_unadmitted(room, peer));
    let held = |id| -> Result<bool, ScopedJoinError> {
        Ok(store
            .room_scoped_durable_operation(space_id, id)
            .map_err(super::ScopedRoomError::from)?
            .is_some())
    };
    let first_heads_deadline = tokio::time::Instant::now() + FIRST_HEADS_DEADLINE;
    // Set by the first WantOps: a slot is kept only once a verified new operation follows.
    let mut first_ops_deadline = None;
    let mut staged = BTreeMap::<RoomOperationId, SignedRoomScopedOperation>::new();
    let mut missing = BTreeSet::new();
    let mut asked = BTreeSet::new();
    let mut heads_sent = false;
    let mut read = hub_core::frame::FRAME_HEADER_LEN + encode_canonical_body(&opening)?.len();
    // What counts toward MAX_BYTES: everything read but the operations this device holds.
    let mut bytes = read;
    let mut next = Some(opening);
    loop {
        let frame = match next.take() {
            Some(frame) => frame,
            None => {
                let remaining = MAX_READ_BYTES.saturating_sub(read);
                if remaining == 0 {
                    return Ok(refused(room, peer, "byte_limit"));
                }
                // Take caps bytes read; the generic reader can still allocate the declared
                // body length, bounded by the protocol's frame maximum.
                let mut limited = (&mut *recv).take(remaining as u64);
                let reading =
                    hub_net::read_frame_generic(&mut limited, &[MessageType::RoomScoped], DEADLINE);
                let gate = if permit.is_none() {
                    Some((first_heads_deadline, "no_first_heads"))
                } else if staged.is_empty() {
                    first_ops_deadline.map(|at| (at, "no_verified_operation"))
                } else {
                    None
                };
                let result = match gate {
                    None => reading.await,
                    Some((at, reason)) => match tokio::time::timeout_at(at, reading).await {
                        Ok(result) => result,
                        Err(_) => return Ok(refused(room, peer, reason)),
                    },
                };
                let raw = match result {
                    Ok(raw) => raw,
                    Err(_) if limited.limit() == 0 => return Ok(refused(room, peer, "byte_limit")),
                    Err(GenericFrameIoError::Io(error))
                        if error.kind() == std::io::ErrorKind::UnexpectedEof =>
                    {
                        return Ok(refused(room, peer, "peer_eof"));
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
                        if !staged.contains_key(&id) && !held(id)? {
                            new += usize::from(!missing.contains(&id));
                            lacking.push(id);
                            if missing.len() + new > MAX_OPS {
                                break;
                            }
                        }
                    }
                    Ok(lacking)
                })?;
                if permit.is_none() && !lacking.is_empty() {
                    match app.scoped_room_runtime.join_catch_ups.begin(room, peer) {
                        Ok(begun) => *permit = Some(begun),
                        Err(reason) => return Ok(refused(room, peer, reason)),
                    }
                }
                for id in lacking {
                    missing.insert(id);
                    asked.remove(&id); // The member may advertise a partially served closure again.
                }
            }
            // Pushes count only once a slot is taken: before, they are read past unjudged.
            RoomScopedFrameKind::OpsPush { ops, .. } if permit.is_some() => {
                let refusal = crate::run_store_work(|| -> Result<_, ScopedJoinError> {
                    let mut authorities = BTreeMap::new();
                    for op in ops.into_inner() {
                        let id = op.unsigned.operation_id;
                        if op.unsigned.id_body.scope != space {
                            if missing.contains(&id) {
                                return Ok(Some("foreign_dependency_scope"));
                            }
                            continue;
                        }
                        if staged.contains_key(&id) || held(id)? {
                            // Only operations this device lacks count toward the bounds.
                            bytes = bytes.saturating_sub(encode_canonical_body(&op)?.len());
                            continue;
                        }
                        if staged.len() >= MAX_OPS {
                            return Ok(Some("operation_limit"));
                        }
                        op.validate_integrity()
                            .map_err(|_| ScopedJoinError::Protocol("invalid recovery operation"))?;
                        let input = GovernanceInput::from_operation(Arc::new(op.clone())).map_err(
                            |_| ScopedJoinError::Protocol("invalid recovery governance header"),
                        )?;
                        // Nothing counts as new until its author resolves and its signature
                        // verifies: a catch-up never leaves a forgery waiting on an author.
                        let author = op.unsigned.id_body.author_account_id;
                        let authority = match authorities.entry(author) {
                            btree_map::Entry::Occupied(entry) => Arc::clone(entry.get()),
                            btree_map::Entry::Vacant(entry) => {
                                match scoped.resolve_authority(room, author) {
                                    Ok(authority) => Arc::clone(entry.insert(authority)),
                                    Err(super::ScopedRoomError::AuthorityUnavailable {
                                        ..
                                    }) => {
                                        return Ok(Some("unknown_author"));
                                    }
                                    Err(error) => return Err(error.into()),
                                }
                            }
                        };
                        let record = RoomScopedSupportOperation {
                            version: WireVersion::new(),
                            scope: space,
                            operation_id: id,
                        };
                        if hub_room::verify_scoped_support_signature(&record, &op, &authority)
                            .is_err()
                            || hub_room::verify_device_loss_provenance(&op, &authority).is_err()
                        {
                            return Ok(Some("unverified_operation"));
                        }
                        for (parent, _) in input.references() {
                            if !staged.contains_key(&parent) && !held(parent)? {
                                missing.insert(parent);
                                if missing.len() > MAX_OPS {
                                    return Ok(Some("missing_reference_limit"));
                                }
                            }
                        }
                        missing.remove(&id);
                        staged.insert(id, op);
                    }
                    Ok(None)
                })?;
                if let Some(reason) = refusal {
                    return Ok(refused(room, peer, reason));
                }
                missing.retain(|id| !staged.contains_key(id));
            }
            RoomScopedFrameKind::Close { .. } => return Ok(refused(room, peer, "peer_closed")),
            _ => {} // Catalogs, objects, keys and every other scope are ignored.
        }
        if bytes > MAX_BYTES {
            return Ok(refused(room, peer, "byte_limit"));
        }
        if missing.len() > MAX_OPS {
            return Ok(refused(room, peer, "missing_reference_limit"));
        }
        if permit.is_none() {
            continue;
        }
        if missing.is_empty() {
            if staged.is_empty() {
                return Ok(refused(room, peer, "no_new_operations"));
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(refused(room, peer, "deadline"));
            }
            // All network input is staged and verified first. Admission then judges every
            // operation as one any member sent, and keeps none of them pending.
            let report = crate::run_store_work(|| {
                hooks::fault(app)?;
                scoped.admit_catch_up(room, peer, staged.into_values().collect())
            })?;
            let member = crate::run_store_work(|| -> Result<bool, super::ScopedRoomError> {
                let member = governance::state(app, room)?.is_member(peer);
                if member {
                    app.scoped_rooms()
                        .persist_admitted_peer_authority(room, peer)?;
                }
                Ok(member)
            })?;
            if member {
                return Ok(Recovered::Member);
            }
            tracing::debug!(
                ?room,
                ?peer,
                admitted = report.admitted.len(),
                rejected = report.rejected.len(),
                reason = "admission_not_member",
                "scoped governance catch-up failed"
            );
            return Ok(Recovered::Refused);
        }
        let want: Vec<_> = missing.difference(&asked).copied().collect();
        if !want.is_empty() && !heads_sent {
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
            let frame = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::WantOps {
                    operation_ids: RoomScopedWantOpsList::new(ids.to_vec())?,
                },
            };
            write(app, send, frame).await?;
            asked.extend(ids);
            first_ops_deadline
                .get_or_insert_with(|| tokio::time::Instant::now() + FIRST_OPS_DEADLINE);
        }
    }
}

#[cfg(test)]
#[path = "join_catch_up_tests.rs"]
mod tests;
