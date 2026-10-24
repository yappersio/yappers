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
const MAX_PAIRS: usize = 1024;
const MAX_PER_ROOM: usize = 4;

#[derive(Default)]
pub(super) struct CatchUps(Mutex<Book>);
#[derive(Default)]
struct Book {
    last: BTreeMap<(RoomId, AccountId), tokio::time::Instant>,
    active: BTreeMap<RoomId, usize>,
}
struct Permit<'a> {
    book: &'a CatchUps,
    room: RoomId,
}
impl CatchUps {
    fn begin(&self, room: RoomId, peer: AccountId) -> Option<Permit<'_>> {
        let mut book = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = tokio::time::Instant::now();
        book.last
            .retain(|_, last| now.saturating_duration_since(*last) < COOLDOWN);
        if book.last.contains_key(&(room, peer))
            || book.last.len() >= MAX_PAIRS
            || book.active.get(&room).copied().unwrap_or(0) >= MAX_PER_ROOM
        {
            return None;
        }
        book.last.insert((room, peer), now);
        *book.active.entry(room).or_default() += 1;
        Some(Permit { book: self, room })
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut book = self.book.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(active) = book.active.get_mut(&self.room) {
            *active -= 1;
            if *active == 0 {
                book.active.remove(&self.room);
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
    let Some(_permit) = app.scoped_room_runtime.join_catch_ups.begin(room, peer) else {
        return false;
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
    matches!(outcome, Ok(Ok(true)))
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
                        && app
                            .store()
                            .room_scoped_durable_operation(space_id, id)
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
                    if app
                        .store()
                        .room_scoped_durable_operation(space_id, id)
                        .map_err(super::ScopedRoomError::from)?
                        .is_some()
                    {
                        continue;
                    }
                    op.validate_integrity()
                        .map_err(|_| ScopedJoinError::Protocol("invalid recovery operation"))?;
                    let input =
                        GovernanceInput::from_operation(Arc::new(op.clone())).map_err(|_| {
                            ScopedJoinError::Protocol("invalid recovery governance header")
                        })?;
                    for (parent, _) in input.references() {
                        if !staged.contains_key(&parent)
                            && app
                                .store()
                                .room_scoped_durable_operation(space_id, parent)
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
            if !preflight(
                app,
                room,
                peer,
                &staged,
                now_ms,
                deadline,
                peer_authority.as_ref(),
            )? || tokio::time::Instant::now() >= deadline
            {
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
            let member = governance::state(app, room)?.is_member(peer);
            if member {
                app.scoped_rooms()
                    .persist_admitted_peer_authority(room, peer)?;
            }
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
    async fn catch_up_book_caps_pairs_room_concurrency_and_cooldown_and_releases_cancelled_work() {
        let book = CatchUps::default();
        let room = RoomId::from_bytes([1; 32]);
        let mut held = Vec::new();
        for n in 1..=4 {
            held.push(book.begin(room, AccountId::from_bytes([n; 32])).unwrap());
        }
        assert!(book.begin(room, AccountId::from_bytes([5; 32])).is_none());
        drop(held.pop());
        assert!(
            book.begin(room, AccountId::from_bytes([4; 32])).is_none(),
            "cancelled work still consumes its pair cooldown"
        );
        drop(book.begin(room, AccountId::from_bytes([5; 32])).unwrap());
        drop(held);
        for n in 0..MAX_PAIRS - 5 {
            let mut id = [9; 32];
            id[..8].copy_from_slice(&(n as u64).to_le_bytes());
            drop(book.begin(room, AccountId::from_bytes(id)).unwrap());
        }
        assert!(book.begin(room, AccountId::from_bytes([6; 32])).is_none());
        assert_eq!(book.0.lock().unwrap().last.len(), MAX_PAIRS);
        tokio::time::advance(COOLDOWN).await;
        drop(book.begin(room, AccountId::from_bytes([1; 32])).unwrap());
        assert_eq!(book.0.lock().unwrap().last.len(), 1);
        assert!(book.0.lock().unwrap().active.is_empty());
    }
}
