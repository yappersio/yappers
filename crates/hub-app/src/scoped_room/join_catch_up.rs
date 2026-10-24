//! Pull-only recovery when this member has not yet learned a peer's admission.
use super::{authoring, governance, join::ScopedJoinError};
use crate::HubApp;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId, RoomOperationId},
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
    }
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
        Err(_) => return false,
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
    let succeeded = matches!(outcome, Ok(Ok(true)));
    permit.succeeded = succeeded;
    succeeded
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
                    return Ok(false);
                }
                // Count framing too. Take stops the read at the budget boundary even when
                // the peer declares a frame larger than the remaining allowance.
                let mut limited = (&mut *recv).take(remaining as u64);
                let raw =
                    hub_net::read_frame_generic(&mut limited, &[MessageType::RoomScoped], DEADLINE)
                        .await?;
                bytes += remaining - limited.limit() as usize;
                decode_canonical_body::<RoomScopedFrame>(raw.body())?
            }
        };
        if bytes > MAX_BYTES {
            return Ok(false);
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
                        asked.remove(&id); // The member may advertise a partially served closure again.
                    }
                }
            }
            RoomScopedFrameKind::OpsPush { ops, .. } => {
                count = count.saturating_add(ops.as_slice().len());
                if count > MAX_OPS {
                    return Ok(false);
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
                        }
                    }
                    missing.remove(&id);
                    staged.insert(id, op);
                }
                missing.retain(|id| !staged.contains_key(id));
            }
            RoomScopedFrameKind::Close { .. } => return Ok(false),
            _ => {} // Catalogs, objects, keys and every other scope are ignored.
        }
        if missing.len() > MAX_OPS {
            return Ok(false);
        }
        if heads_seen && missing.is_empty() {
            if staged.is_empty() {
                return Ok(false);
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
            if !ready || tokio::time::Instant::now() >= deadline {
                return Ok(false);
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
            return Ok(member);
        }
        let want: Vec<_> = missing.difference(&asked).copied().collect();
        // A bounded WantOps identifies only what this peer itself advertised or supplied.
        for ids in want.chunks(64) {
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
            return Ok(false);
        }
        if inputs.contains_key(&id) {
            continue;
        }
        if inputs.len() >= MAX_OPS {
            return Ok(false);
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
                        return Ok(false);
                    }
                    op
                }
                None => return Ok(false),
            },
        };
        if op.unsigned.id_body.scope != space {
            return Ok(false);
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
    Ok(tokio::time::Instant::now() < deadline
        && result.refused.is_empty()
        && result.capped == 0
        && evaluator
            .verdicts()
            .all(|(_, verdict)| verdict.is_admitted())
        && evaluator.current_state().is_member(peer))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn catch_up_failures_are_bounded_per_room_and_success_has_no_cooldown() {
        let book = CatchUps::default();
        let room = RoomId::from_bytes([1; 32]);
        let other = RoomId::from_bytes([2; 32]);
        let mut held = Vec::new();
        for n in 1..=4 {
            held.push(book.begin(room, AccountId::from_bytes([n; 32])).unwrap());
        }
        assert!(matches!(
            book.begin(room, AccountId::from_bytes([1; 32])),
            Err("pair_in_flight")
        ));
        assert!(matches!(
            book.begin(room, AccountId::from_bytes([5; 32])),
            Err("room_concurrency")
        ));
        drop(held.pop());
        assert!(matches!(
            book.begin(room, AccountId::from_bytes([4; 32])),
            Err("pair_cooldown")
        ));
        drop(book.begin(room, AccountId::from_bytes([5; 32])).unwrap());
        drop(held);
        for _ in 0..2 {
            let mut success = book.begin(room, AccountId::from_bytes([6; 32])).unwrap();
            success.succeeded = true;
        }
        assert_eq!(book.0.lock().unwrap().rooms[&room].failed.len(), 5);
        for n in 0..MAX_PAIRS_PER_ROOM - 5 {
            let mut id = [9; 32];
            id[..8].copy_from_slice(&(n as u64).to_le_bytes());
            drop(book.begin(room, AccountId::from_bytes(id)).unwrap());
        }
        assert!(matches!(
            book.begin(room, AccountId::from_bytes([6; 32])),
            Err("room_pair_cap")
        ));
        assert_eq!(
            book.0.lock().unwrap().rooms[&room].failed.len(),
            MAX_PAIRS_PER_ROOM
        );
        let mut other_success = book.begin(other, AccountId::from_bytes([6; 32])).unwrap();
        other_success.succeeded = true;
        drop(other_success);
        assert!(!book.0.lock().unwrap().rooms.contains_key(&other));
        tokio::time::advance(COOLDOWN - Duration::from_millis(1)).await;
        assert!(book.begin(room, AccountId::from_bytes([1; 32])).is_err());
        tokio::time::advance(Duration::from_millis(1)).await;
        let mut success = book.begin(room, AccountId::from_bytes([1; 32])).unwrap();
        success.succeeded = true;
        drop(success);
        assert!(book.0.lock().unwrap().rooms.is_empty());
    }
}
