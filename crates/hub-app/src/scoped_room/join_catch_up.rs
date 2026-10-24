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
use hub_net::{ScopedRecvStream, ScopedSendStream};
use hub_room::{GovernanceEvaluator, GovernanceInput};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::io::AsyncReadExt;

const MAX_OPS: usize = 256;
const MAX_BYTES: usize = 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(10);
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
    last_failure: Option<tokio::time::Instant>,
    active: BTreeSet<AccountId>,
}
struct Permit<'a> {
    book: &'a CatchUps,
    room: RoomId,
    peer: AccountId,
    succeeded: bool,
    completed: bool,
}
impl CatchUps {
    fn begin(&self, room: RoomId, peer: AccountId) -> Result<Permit<'_>, &'static str> {
        let mut book = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = tokio::time::Instant::now();
        book.rooms.retain(|_, room| {
            !room.active.is_empty()
                || room
                    .last_failure
                    .is_some_and(|at| now.saturating_duration_since(at) < COOLDOWN)
        });
        let room_book = book.rooms.entry(room).or_default();
        room_book
            .failed
            .retain(|_, at| now.saturating_duration_since(*at) < COOLDOWN);
        if room_book.failed.contains_key(&peer) {
            return Err("pair_cooldown");
        }
        if room_book.active.contains(&peer) {
            return Err("pair_in_flight");
        }
        if room_book.active.len() >= MAX_PER_ROOM {
            return Err("room_concurrency");
        }
        // Reserve space for the active attempts too: cancellation may record a failure.
        if room_book.failed.len() + room_book.active.len() >= MAX_PAIRS_PER_ROOM {
            return Err("room_pair_cap");
        }
        room_book.active.insert(peer);
        Ok(Permit {
            book: self,
            room,
            peer,
            succeeded: false,
            completed: false,
        })
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut book = self.book.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = book.rooms.get_mut(&self.room) {
            room.active.remove(&self.peer);
            if !self.succeeded {
                let now = tokio::time::Instant::now();
                room.failed.insert(self.peer, now);
                room.last_failure = Some(now);
            }
            if room.active.is_empty() && room.failed.is_empty() {
                book.rooms.remove(&self.room);
            }
        }
        drop(book);
        if !self.completed && !self.succeeded {
            failed(self.room, self.peer, "cancelled");
        }
    }
}

fn failed(room: RoomId, peer: AccountId, reason: &'static str) -> bool {
    tracing::debug!(?room, ?peer, reason, "scoped governance catch-up failed");
    false
}

pub(super) fn member_opening(frame: &RoomScopedFrame) -> bool {
    !matches!(
        frame.kind,
        RoomScopedFrameKind::JoinLinkRequest { .. }
            | RoomScopedFrameKind::JoinRequest(..)
            | RoomScopedFrameKind::Close { .. }
    )
}

/// Never sends local heads or answers a request: only WantOps, followed by the caller's Close.
pub(super) async fn recover(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    opening: RoomScopedFrame,
    now_ms: u64,
) -> bool {
    #[cfg(test)]
    {
        *app.scoped_room_runtime.catch_up_first.lock().unwrap() = Some(opening.kind.clone());
    }
    let mut permit = match app.scoped_room_runtime.join_catch_ups.begin(room, peer) {
        Ok(permit) => permit,
        Err(reason) => return failed(room, peer, reason),
    };
    let peer_authority = app.scoped_room_runtime.held_unadmitted(room, peer);
    let deadline = tokio::time::Instant::now() + DEADLINE;
    let outcome = tokio::time::timeout_at(
        deadline,
        pull(
            app,
            room,
            peer,
            send,
            recv,
            opening,
            now_ms,
            deadline,
            peer_authority,
        ),
    )
    .await;
    permit.completed = true;
    match outcome {
        Ok(Ok(succeeded)) => {
            permit.succeeded = succeeded;
            succeeded
        }
        Ok(Err(error)) => {
            tracing::debug!(
                ?room,
                ?peer,
                ?error,
                reason = "validation_or_store_error",
                "scoped governance catch-up failed"
            );
            false
        }
        Err(_) => failed(room, peer, "deadline"),
    }
}

#[allow(clippy::too_many_arguments)]
async fn pull(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    opening: RoomScopedFrame,
    now_ms: u64,
    deadline: tokio::time::Instant,
    peer_authority: Option<Arc<hub_room::AcceptedRoomAccountAuthority>>,
) -> Result<bool, ScopedJoinError> {
    let space = authoring::space_scope(room);
    let space_id = hub_core::room_scope::derive_room_scope_id(&space)?;
    let mut staged = BTreeMap::<RoomOperationId, SignedRoomScopedOperation>::new();
    let mut missing = BTreeSet::new();
    let mut asked = BTreeSet::new();
    let mut heads_seen = false;
    let mut bytes = hub_core::frame::FRAME_HEADER_LEN + encode_canonical_body(&opening)?.len();
    let mut count = 0usize;
    let mut next = Some(opening);
    loop {
        let frame = match next.take() {
            Some(frame) => frame,
            None => {
                let remaining = MAX_BYTES.saturating_sub(bytes);
                if remaining == 0 {
                    return Ok(failed(room, peer, "byte_limit"));
                }
                // Take caps bytes read; the generic reader can still allocate the declared
                // body length, bounded by the protocol's frame maximum.
                let mut limited = (&mut *recv).take(remaining as u64);
                let raw = match hub_net::read_frame_generic(
                    &mut limited,
                    &[MessageType::RoomScoped],
                    DEADLINE,
                )
                .await
                {
                    Ok(raw) => raw,
                    Err(_) if limited.limit() == 0 => return Ok(failed(room, peer, "byte_limit")),
                    Err(error) => return Err(error.into()),
                };
                bytes += remaining - limited.limit() as usize;
                decode_canonical_body::<RoomScopedFrame>(raw.body())?
            }
        };
        if bytes > MAX_BYTES {
            return Ok(failed(room, peer, "byte_limit"));
        }
        match frame.kind {
            RoomScopedFrameKind::Heads { scope, heads, .. } if scope == space => {
                heads_seen = true;
                for id in heads.into_inner() {
                    if !staged.contains_key(&id)
                        && crate::run_store_work(|| {
                            app.store().room_scoped_durable_operation(space_id, id)
                        })
                        .map_err(super::ScopedRoomError::from)?
                        .is_none()
                    {
                        missing.insert(id);
                        if missing.len() > MAX_OPS {
                            return Ok(failed(room, peer, "missing_reference_limit"));
                        }
                        asked.remove(&id); // The member may advertise a partially served closure again.
                    }
                }
            }
            RoomScopedFrameKind::OpsPush { ops, .. } => {
                count = count.saturating_add(ops.as_slice().len());
                if count > MAX_OPS {
                    return Ok(failed(room, peer, "operation_limit"));
                }
                for op in ops.into_inner() {
                    if op.unsigned.id_body.scope != space {
                        continue;
                    }
                    let id = op.unsigned.operation_id;
                    if crate::run_store_work(|| {
                        app.store().room_scoped_durable_operation(space_id, id)
                    })
                    .map_err(super::ScopedRoomError::from)?
                    .is_some()
                    {
                        continue;
                    }
                    let input = crate::run_store_work(|| -> Result<_, ScopedJoinError> {
                        op.validate_integrity()
                            .map_err(|_| ScopedJoinError::Protocol("invalid recovery operation"))?;
                        GovernanceInput::from_operation(Arc::new(op.clone())).map_err(|_| {
                            ScopedJoinError::Protocol("invalid recovery governance header")
                        })
                    })?;
                    for (parent, _) in input.references() {
                        if !staged.contains_key(&parent)
                            && crate::run_store_work(|| {
                                app.store().room_scoped_durable_operation(space_id, parent)
                            })
                            .map_err(super::ScopedRoomError::from)?
                            .is_none()
                        {
                            missing.insert(parent);
                            if missing.len() > MAX_OPS {
                                return Ok(failed(room, peer, "missing_reference_limit"));
                            }
                        }
                    }
                    missing.remove(&id);
                    staged.insert(id, op);
                }
                missing.retain(|id| !staged.contains_key(id));
            }
            RoomScopedFrameKind::Close { .. } => return Ok(failed(room, peer, "peer_closed")),
            _ => {} // Catalogs, objects, keys and every other scope are ignored.
        }
        if missing.len() > MAX_OPS {
            return Ok(failed(room, peer, "missing_reference_limit"));
        }
        if heads_seen && missing.is_empty() {
            if staged.is_empty() {
                return Ok(failed(room, peer, "no_new_operations"));
            }
            // All network input is staged before any admission. A bounded detached evaluator
            // checks the complete causal/support closure, including known local dependencies.
            let ready = crate::run_store_work(|| {
                preflight(
                    app,
                    room,
                    peer,
                    &staged,
                    now_ms,
                    deadline,
                    peer_authority.as_ref(),
                )
            })?;
            if !ready {
                return Ok(false);
            } // Preflight logged its specific refusal.
            if tokio::time::Instant::now() >= deadline {
                return Ok(failed(room, peer, "deadline"));
            }
            crate::run_store_work(|| {
                app.scoped_rooms().admit_catch_up_with_authority(
                    room,
                    peer,
                    staged.into_values().collect(),
                    peer_authority,
                )
            })?;
            let member = crate::run_store_work(|| -> Result<bool, super::ScopedRoomError> {
                let member = governance::state(app, room)?.is_member(peer);
                if member {
                    app.scoped_rooms()
                        .persist_admitted_peer_authority(room, peer)?;
                }
                Ok(member)
            })?;
            return Ok(member || failed(room, peer, "admission_not_member"));
        }
        let want: Vec<_> = missing.difference(&asked).copied().collect();
        // A bounded WantOps identifies only what this peer itself advertised or supplied.
        for ids in want.chunks(ROOM_SCOPED_SESSION_WANT_OPERATIONS) {
            let frame = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::WantOps {
                    operation_ids: RoomScopedWantOpsList::new(ids.to_vec())?,
                },
            };
            let body = encode_canonical_body(&frame)?;
            hub_net::write_frame_generic(send, MessageType::RoomScoped, &body, DEADLINE).await?;
            asked.extend(ids);
        }
    }
}

fn preflight(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
    staged: &BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    now_ms: u64,
    deadline: tokio::time::Instant,
    peer_authority: Option<&Arc<hub_room::AcceptedRoomAccountAuthority>>,
) -> Result<bool, ScopedJoinError> {
    let space = authoring::space_scope(room);
    let scope = hub_core::room_scope::derive_room_scope_id(&space)?;
    let mut inputs = BTreeMap::new();
    let mut walk: Vec<_> = staged.keys().copied().collect();
    let mut local_bytes = 0usize;
    while let Some(id) = walk.pop() {
        if tokio::time::Instant::now() >= deadline {
            return Ok(failed(room, peer, "deadline"));
        }
        if inputs.contains_key(&id) {
            continue;
        }
        if inputs.len() >= MAX_OPS {
            return Ok(failed(room, peer, "preflight_operation_limit"));
        }
        let op = match staged.get(&id) {
            Some(op) => op.clone(),
            None => match app
                .store()
                .room_scoped_durable_operation(scope, id)
                .map_err(super::ScopedRoomError::from)?
            {
                Some(op) => {
                    local_bytes += encode_canonical_body(&op)?.len();
                    if local_bytes > MAX_BYTES {
                        return Ok(failed(room, peer, "preflight_byte_limit"));
                    }
                    op
                }
                None => return Ok(failed(room, peer, "missing_local_reference")),
            },
        };
        if op.unsigned.id_body.scope != space {
            return Ok(failed(room, peer, "foreign_dependency_scope"));
        }
        let author = op.unsigned.id_body.author_account_id;
        let authority = match app.scoped_rooms().resolve_authority(room, author) {
            Ok(authority) => authority,
            Err(super::ScopedRoomError::AuthorityUnavailable { .. }) => {
                match peer_authority.filter(|authority| {
                    (authority.room_id(), authority.account_id()) == (room, author)
                }) {
                    Some(authority) => Arc::clone(authority),
                    None => {
                        return Err(super::ScopedRoomError::AuthorityUnavailable {
                            room_id: room,
                            account_id: author,
                        }
                        .into());
                    }
                }
            }
            Err(error) => return Err(error.into()),
        };
        let record = RoomScopedSupportOperation {
            version: WireVersion::new(),
            scope: space,
            operation_id: id,
        };
        hub_room::verify_scoped_support_signature(&record, &op, &authority)
            .map_err(super::ScopedRoomError::from)?;
        hub_room::verify_device_loss_provenance(&op, &authority)
            .map_err(super::ScopedRoomError::from)?;
        let input = GovernanceInput::from_operation(Arc::new(op))
            .map_err(|_| ScopedJoinError::Protocol("invalid recovery governance header"))?;
        walk.extend(input.references().into_iter().map(|(id, _)| id));
        inputs.insert(id, input);
    }
    let mut evaluator = GovernanceEvaluator::new(room, now_ms);
    let result = evaluator.insert(inputs.into_values().collect());
    if tokio::time::Instant::now() >= deadline {
        return Ok(failed(room, peer, "deadline"));
    }
    if !result.refused.is_empty() || result.capped != 0 {
        tracing::debug!(?room, ?peer, refused = ?result.refused, capped = result.capped,
            reason = "preflight_governance_refused", "scoped governance catch-up failed");
        return Ok(false);
    }
    if let Some((operation, verdict)) = evaluator
        .verdicts()
        .find(|(_, verdict)| !verdict.is_admitted())
    {
        tracing::debug!(
            ?room,
            ?peer,
            ?operation,
            ?verdict,
            reason = "preflight_governance_invalid",
            "scoped governance catch-up failed"
        );
        return Ok(false);
    }
    Ok(evaluator.current_state().is_member(peer) || failed(room, peer, "preflight_not_member"))
}

#[cfg(test)]
#[path = "join_catch_up_tests.rs"]
mod tests;
