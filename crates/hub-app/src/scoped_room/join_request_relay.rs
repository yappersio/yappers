//! 6e E1 (R-SPACE-3): the approval queue reaches every device that may
//! decide it. A request a requester's link device stores lands on that one
//! device; each device holding `invite` relays the requests it holds to the
//! session peers whose account holds `invite` too (`JoinRequestRelay`, frame
//! 56, on the Space's topic) -- the whole book as their session starts, a
//! page of at most 16 per frame, and each new request or denial as it
//! happens -- and keeps what such a peer relays it
//! (`hub_store::Store::merge_room_scoped_join_request`). A device offline
//! meanwhile catches up at its next session with one.
//!
//! A relayed request grants nothing: approving it mints an ordinary invite
//! in the Space's governance, which only its target may accept, and which
//! every device sees, so a request it resolves drops from every book that
//! reads it (`join_request::ScopedRoomUseCases::pending_join_requests`). A
//! relayed denial removes a copy no newer than the request denied, so a
//! fresh request from the same account stays. Only a peer holding `invite`
//! is believed, and nothing is forwarded: each device relays its own book.

use std::sync::Arc;

use hub_core::{
    bounded::BoundedString,
    ids::{AccountId, RoomId, RoomScopeId},
    limits::ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES,
    room_permissions::RoomPermissions,
    room_scope::derive_room_scope_id,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind, RoomScopedRelayedJoinRequest},
    wire::WireVersion,
};
use hub_room::GovernanceState;
use hub_store::RoomScopedJoinRequest;

use crate::{HubApp, StateInvalidationScope};

use super::{authoring, governance, sync::WriterQueue, voice_presence::presence_now_ms};

/// `request`, as a relay carries it.
pub(super) fn relayed(
    request: &RoomScopedJoinRequest,
    denied: bool,
) -> RoomScopedRelayedJoinRequest {
    RoomScopedRelayedJoinRequest {
        requester_account_id: request.requester_account_id,
        requested_at_ms: request.requested_at_ms,
        link_operation_id: request.link_operation_id,
        display_name: request
            .display_name
            .clone()
            .and_then(|name| BoundedString::new(name).ok()),
        note: request
            .note
            .clone()
            .and_then(|note| BoundedString::new(note).ok()),
        denied,
    }
}

/// Relays `entries` of `room_id` to every live session whose peer holds
/// `invite` (see the module doc). Best effort: a peer that misses it reads
/// this device's book at its next session.
pub(super) fn relay(app: &HubApp, room_id: RoomId, entries: Vec<RoomScopedRelayedJoinRequest>) {
    let Ok(state) = governance::state(app, room_id) else {
        return;
    };
    let Ok(frames) = relay_frames(room_id, entries) else {
        return;
    };
    if frames.is_empty() {
        return;
    }
    for (peer, queue) in app.scoped_room_runtime.viewing().session_queues(room_id) {
        if !holds_invite(&state, peer) {
            continue;
        }
        for frame in &frames {
            if let Err(error) = queue.enqueue_required(frame.clone()) {
                tracing::debug!(?error, "scoped join requests: a relay did not encode");
            }
        }
    }
}

/// A session with `peer` in `room_id` started: when both accounts hold
/// `invite`, this device's whole book goes out on `queue`.
pub(super) fn session_started(app: &HubApp, room_id: RoomId, peer: AccountId, queue: &WriterQueue) {
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let Ok(state) = governance::state(app, room_id) else {
        return;
    };
    if !holds_invite(&state, local) || !holds_invite(&state, peer) {
        return;
    }
    let Ok(requests) = app.store().room_scoped_join_requests(room_id) else {
        return;
    };
    let entries = requests
        .iter()
        .map(|request| relayed(request, false))
        .collect();
    let Ok(frames) = relay_frames(room_id, entries) else {
        return;
    };
    for frame in frames {
        if let Err(error) = queue.enqueue_required(frame) {
            tracing::debug!(?error, "scoped join requests: a relay did not encode");
        }
    }
}

/// Takes the peer's `JoinRequestRelay` of `topic` (see the module doc):
/// nothing unless `topic` is the Space's and both accounts hold `invite`.
pub(super) fn received(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    topic: RoomScopeId,
    entries: Vec<RoomScopedRelayedJoinRequest>,
) {
    if space_topic(room_id).ok() != Some(topic) {
        return;
    }
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let Ok(state) = governance::state(app, room_id) else {
        return;
    };
    if !holds_invite(&state, local) || !holds_invite(&state, peer) {
        return;
    }
    let Some(now_ms) = presence_now_ms() else {
        return;
    };
    let store = app.store();
    let mut changed = false;
    for entry in entries {
        let requester = entry.requester_account_id;
        let outcome = if entry.denied {
            store.remove_room_scoped_join_request_through(room_id, requester, entry.requested_at_ms)
        } else if resolved(&state, requester, now_ms) {
            continue;
        } else {
            store.merge_room_scoped_join_request(
                room_id,
                &RoomScopedJoinRequest {
                    requester_account_id: requester,
                    requested_at_ms: entry.requested_at_ms,
                    link_operation_id: entry.link_operation_id,
                    display_name: entry.display_name.map(BoundedString::into_inner),
                    note: entry.note.map(BoundedString::into_inner),
                },
            )
        };
        match outcome {
            Ok(written) => changed |= written,
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "scoped join requests: a relayed request was not kept"
                );
            }
        }
    }
    if changed {
        let _ = app.publish_state_invalidation(local, [StateInvalidationScope::Space { room_id }]);
    }
}

/// Whether a request from `requester` needs no decision any more: it is a
/// member, banned, or holds an open invite -- an approval another device
/// made.
pub(super) fn resolved(state: &GovernanceState, requester: AccountId, now_ms: u64) -> bool {
    state.is_member(requester)
        || state.is_banned(requester)
        || state.open_invites_to(requester, now_ms).next().is_some()
}

fn holds_invite(state: &GovernanceState, account: AccountId) -> bool {
    state
        .permission_of(account)
        .is_some_and(|permissions| permissions.contains(RoomPermissions::INVITE))
}

fn space_topic(room_id: RoomId) -> Result<RoomScopeId, hub_core::codec::CanonicalWireError> {
    derive_room_scope_id(&authoring::space_scope(room_id))
}

/// `entries` as relay frames, ascending by account and at most
/// [`ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES`] each.
fn relay_frames(
    room_id: RoomId,
    mut entries: Vec<RoomScopedRelayedJoinRequest>,
) -> Result<Vec<RoomScopedFrame>, hub_core::codec::CanonicalWireError> {
    let topic = space_topic(room_id)?;
    entries.sort_by_key(|entry| entry.requester_account_id);
    entries.dedup_by_key(|entry| entry.requester_account_id);
    let mut frames = Vec::new();
    for page in entries.chunks(ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES) {
        let Ok(entries) = hub_core::bounded::BoundedVec::new(page.to_vec()) else {
            continue;
        };
        frames.push(RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::JoinRequestRelay {
                topic,
                entries,
                ext: Default::default(),
            },
        });
    }
    Ok(frames)
}
