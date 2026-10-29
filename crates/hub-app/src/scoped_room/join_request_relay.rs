//! 6e E1 (R-SPACE-3): the approval queue reaches every device that may
//! decide it. A request a requester's link device stores lands on that one
//! device; each device holding `invite` relays the requests it holds to the
//! session peers whose account holds `invite` too (`JoinRequestRelay`, frame
//! 56, on the Space's topic) -- the whole book as their session starts, a
//! page of at most 16 per frame, and each new request or denial as it
//! happens -- and keeps what such a peer relays it
//! (`hub_store::Store::merge_room_scoped_join_request`). A device offline
//! meanwhile catches up at its next session with one: its stale request,
//! offered back to a device that denied it, is answered with that denial
//! (R5-B-01).
//!
//! A relayed request grants nothing: approving it mints an ordinary invite
//! in the Space's governance, which only its target may accept, and which
//! every device sees, so a request it resolves drops from every book that
//! reads it (`join_request::ScopedRoomUseCases::pending_join_requests`). A
//! relayed denial removes a copy no newer than the request denied, so a
//! fresh request from the same account stays. Only a peer holding `invite`
//! is believed, and nothing is forwarded: each device relays its own book.
//!
//! TH-36: a relay carries each request exactly as its requester's device
//! signed it, with the device's root-signed authorization, and a receiver
//! takes an entry -- a request or a denial -- only once that checks out
//! ([`requester_signed`]), so a member holding `invite` can neither add a
//! request its requester never made nor deny one that was never asked. A
//! denial is kept (`hub_store::RoomScopedJoinDenial`): a signed request of the same
//! account and link no later than it is refused, by its signed time alone,
//! however often a member relays it again.

use std::sync::Arc;

use hub_core::{
    ids::{AccountId, RoomId, RoomScopeId},
    limits::ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES,
    room_join_link::SignedRoomJoinLinkRequest,
    room_permissions::RoomPermissions,
    room_scope::derive_room_scope_id,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind, RoomScopedRelayedJoinRequest},
    wire::WireVersion,
};
use hub_room::GovernanceState;
use hub_store::RoomScopedJoinRequest;

use crate::{HubApp, StateInvalidationScope};

use super::{
    ScopedRoomError, authoring, governance, join_request, sync::WriterQueue,
    voice_presence::presence_now_ms,
};

/// `request`, as a relay carries it: its requester's signed request
/// verbatim (TH-36).
pub(super) fn relayed(
    request: &RoomScopedJoinRequest,
    denied: bool,
) -> RoomScopedRelayedJoinRequest {
    relayed_entry((*request.signed).clone(), denied)
}

fn relayed_entry(request: SignedRoomJoinLinkRequest, denied: bool) -> RoomScopedRelayedJoinRequest {
    RoomScopedRelayedJoinRequest { request, denied }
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

/// Sends `entries` of `room_id` on the live sessions with `peer` alone.
fn send_to(
    app: &HubApp,
    room_id: RoomId,
    peer: AccountId,
    entries: Vec<RoomScopedRelayedJoinRequest>,
) {
    let Ok(frames) = relay_frames(room_id, entries) else {
        return;
    };
    for (_, queue) in app
        .scoped_room_runtime
        .viewing()
        .session_queues(room_id)
        .into_iter()
        .filter(|(account, _)| *account == peer)
    {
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
    let Some(now) = presence_now_ms() else {
        return;
    };
    let entries = requests
        .iter()
        .filter(|request| join_request::pending_current(&state, request, now))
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
/// nothing unless `topic` is the Space's and both accounts hold `invite`,
/// and of the entries only those of this Space its requesters signed
/// (TH-36), and of those no request a held denial covers. An entry that
/// would change nothing here is passed over before any signature is
/// checked.
pub(super) fn received(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    topic: RoomScopeId,
    entries: Vec<RoomScopedRelayedJoinRequest>,
) {
    crate::run_store_work(|| {
        let denials = receive_stored(app, room_id, peer, topic, entries);
        if !denials.is_empty() {
            send_to(app, room_id, peer, denials);
        }
    });
}

/// [`received`]'s work. Returns the denials to send `peer` back: those of
/// the requests it offered that this device denied (R5-B-01).
pub(super) fn receive_stored(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    topic: RoomScopeId,
    entries: Vec<RoomScopedRelayedJoinRequest>,
) -> Vec<RoomScopedRelayedJoinRequest> {
    let mut denials = Vec::new();
    let Ok(owner) = app.scoped_rooms().room_owner(room_id) else {
        return denials;
    };
    let _guard = owner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if space_topic(room_id).ok() != Some(topic) {
        return denials;
    }
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return denials;
    };
    let Ok(state) = governance::state(app, room_id) else {
        return denials;
    };
    if !holds_invite(&state, local) || !holds_invite(&state, peer) {
        return denials;
    }
    let Some(now_ms) = presence_now_ms() else {
        return denials;
    };
    let store = app.store();
    let mut changed = false;
    for entry in entries {
        let request = &entry.request;
        let requester = request.statement.requester_account_id;
        let requested_at_ms = request.statement.requested_at_ms;
        if request.statement.room_id != room_id
            || (!entry.denied
                && (!join_request::request_fresh(requested_at_ms, now_ms)
                    || !join_request::link_current(
                        &state,
                        request.statement.link_operation_id,
                        now_ms,
                    )))
            || requested_at_ms > now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
        {
            continue;
        }
        let link = Some(request.statement.link_operation_id);
        let book = store
            .room_scoped_join_request(room_id, requester)
            .and_then(|held| Ok((held, store.room_scoped_join_denial(room_id, requester)?)));
        let (held, denial) = match book {
            Ok(book) => book,
            Err(error) => {
                tracing::debug!(?error, "scoped join requests: the book did not read");
                continue;
            }
        };
        let covered = denial.is_some_and(|denial| join_request::denied_link(&denial, link));
        // R5-B-01: a peer still offering a request this device denied
        // missed the denial (it was offline when it went out, and a book
        // holds no request to relay a denial from): it gets that denial
        // back on the very request it sent.
        if !entry.denied && denial.is_some_and(|denial| denial.covers(link, requested_at_ms)) {
            denials.push(relayed_entry(request.clone(), true));
            continue;
        }
        if entry.denied
            && held
                .as_ref()
                .is_some_and(|held| held.link_operation_id != link)
        {
            continue;
        }
        let changes = if entry.denied {
            held.as_ref()
                .is_some_and(|held| held.link_operation_id == link)
                || !covered
        } else {
            !resolved(&state, requester, now_ms)
                && held
                    .as_ref()
                    .is_none_or(|held| held.requested_at_ms < requested_at_ms)
                && !covered
        };
        if !changes {
            continue;
        }
        if !requester_signed(app, room_id, request) {
            tracing::debug!(
                ?requester,
                "scoped join requests: a relayed entry its requester did not sign was refused"
            );
            continue;
        }
        let outcome = if entry.denied {
            // The peer denied this link, not just one client-selected timestamp. Extend
            // the local high-water mark over a newer same-link row atomically in the store.
            let through = held
                .as_ref()
                .filter(|held| held.link_operation_id == link)
                .map_or(requested_at_ms, |held| {
                    held.requested_at_ms.max(requested_at_ms)
                });
            store.deny_room_scoped_join_request(room_id, requester, link, through)
        } else {
            store.merge_room_scoped_join_request(room_id, request)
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
        let _ = app.publish_state_invalidation(
            local,
            [
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::Space { room_id },
            ],
        );
    }
    denials
}

/// TH-36: whether `request` is its requester's own: signed by a device its
/// account's root authorized (`hub_crypto::verify_join_link_request`), and,
/// when this device holds that account's authority, by a device still active
/// in its current manifest under the same key.
fn requester_signed(
    app: &Arc<HubApp>,
    room_id: RoomId,
    request: &SignedRoomJoinLinkRequest,
) -> bool {
    let Ok(device) = hub_crypto::verify_join_link_request(request) else {
        return false;
    };
    let requester = request.statement.requester_account_id;
    match app.scoped_rooms().resolve_authority(room_id, requester) {
        Ok(authority) => authority
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|active| {
                active.device_id == device.device_id
                    && active.device_generation == device.device_generation
                    && active.signing_public_key == device.signing_public_key
            }),
        Err(ScopedRoomError::AuthorityUnavailable { .. }) => true,
        Err(_) => false,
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
    entries.sort_by_key(RoomScopedRelayedJoinRequest::requester_account_id);
    entries.dedup_by_key(|entry| entry.requester_account_id());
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
