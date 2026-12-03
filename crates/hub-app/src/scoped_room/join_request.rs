//! Local half of approval joins (ADR 0055 plan slice S25b1, owner decision
//! 23; 6e E1): setting a Space's join policy, the pending-request book a
//! link holder's request lands in under `APPROVAL` or through a link that
//! asks for approval, and the invite-holder's approve/deny actions over it.
//! Approving mints an ordinary targeted invite -- through the request's join
//! link while the link still admits, so the join counts as one of its uses
//! and names it -- so admission, expiry, cancellation and the join exchange
//! itself stay exactly an invite's own, never a second code path. Every
//! device holding `invite` sees the book: a stored request and a denial are
//! relayed to the others (`join_request_relay`), and a request another
//! device approved drops from each book as its invite arrives. The session
//! half -- a requester role in the scoped handshake, the wire request frame,
//! and handing a reconnecting requester its approved invite -- is S25b2.

use std::{collections::BTreeMap, sync::PoisonError};

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    limits::ROOM_JOIN_LINK_INVITE_LIFETIME_MS,
    room_join_link::SignedRoomJoinLinkRequest,
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomScopedControlAction, RoomScopedJoinPolicy, RoomSpaceJoinPolicySetAction,
        default_room_target_invite_expiry,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{GovernanceJoinLink, GovernanceState};

use super::{
    ScopedInviteTicket, ScopedRoomError, ScopedRoomUseCases, authoring, governance,
    join_guard::ScopedJoinGuardStatus, join_request_relay,
};
use crate::StateInvalidationScope;

/// Pending request lifetime is independent of any future store pruning/eviction policy.
pub(super) fn request_fresh(requested_at: u64, now: u64) -> bool {
    requested_at <= now.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
        && now.saturating_sub(requested_at) < hub_store::OUTGOING_JOIN_LIFETIME_MS
}

pub(super) fn pending_current(
    state: &GovernanceState,
    request: &hub_store::RoomScopedJoinRequest,
    now: u64,
) -> bool {
    request_fresh(request.requested_at_ms, now)
        && request_fresh(request.signed.statement.requested_at_ms, now)
        && !join_request_relay::resolved(state, request.requester_account_id, now)
        && request
            .link_operation_id
            .is_none_or(|id| link_current(state, id, now))
}

// An invite holder may have a request before it has the link's governance. That
// pending evidence grants nothing; known expired/revoked links must not be replayed.
pub(super) fn link_current(state: &GovernanceState, id: RoomOperationId, now: u64) -> bool {
    state
        .join_link(id)
        .is_none_or(|_| state.join_link_admits(id, now))
}

pub(super) fn denied_link(
    denial: &hub_store::RoomScopedJoinDenial,
    link: Option<RoomOperationId>,
) -> bool {
    denial.link_operation_id == link
}

/// Typed errors for this module's use cases. Mirrors
/// `read_marker::ScopedReadMarkerError`'s own shape: `Room` and `Store`
/// cover every failure the wrapped [`ScopedRoomError`]/durable join-request
/// table can already produce on their own (in particular a non-`MANAGE_SPACE`
/// author's [`ScopedRoomUseCases::set_join_policy`] rejection, and the
/// request book's own per-room/store quotas), `Canonical`/`Limit`/`Crypto`
/// cover the same raw operation-construction failures
/// [`ScopedRoomError`] itself wraps for every other hand-authored operation
/// in this crate (needed here because [`ScopedRoomUseCases::set_join_policy`]
/// encodes its own control action), and the four named variants below are
/// the concepts neither wrapped type already has a case for: a pure
/// local-state read has no signed operation for the room's governance to
/// reject, so "lacks the invite permission", "policy does not accept
/// requests" and "no such request" cannot arrive through
/// `super::governance::sign` the way an authored operation's rejection
/// does; "already a member" is this module's own precondition on recording
/// a request in the first place, checked before policy is even consulted.
#[derive(Debug, thiserror::Error)]
pub enum ScopedJoinRequestError {
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    #[error(transparent)]
    Store(#[from] hub_store::RoomScopedJoinRequestError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    /// [`ScopedRoomUseCases::record_join_request`]'s own refusal when
    /// `requester_account_id` is already an admitted Space member: a member
    /// never needs a join request, approved or otherwise.
    #[error("room {room_id:?} account {account_id:?} is already a member of the Space")]
    AlreadyMember {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// The local account does not hold [`RoomPermissions::INVITE`]:
    /// [`ScopedRoomUseCases::pending_join_requests`]'s and
    /// [`ScopedRoomUseCases::deny_join_request`]'s own pre-check, since
    /// neither authors a signed operation the S3 reducer could reject on
    /// this account's behalf.
    #[error("room {room_id:?} account {account_id:?} lacks the invite permission")]
    InvitePermissionDenied {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// [`ScopedRoomUseCases::record_join_request`]'s own refusal under
    /// [`RoomScopedJoinPolicy::INVITE_ONLY`] (owner decision 23: only a
    /// member who already holds a target invite may join while the policy
    /// reads this way).
    #[error("room {room_id:?} join policy does not accept requests")]
    PolicyDoesNotAcceptRequests { room_id: RoomId },
    /// [`ScopedRoomUseCases::approve_join_request`]'s own refusal when
    /// `requester_account_id` has no stored request to approve.
    #[error("room {room_id:?} has no pending join request from account {account_id:?}")]
    RequestNotFound {
        room_id: RoomId,
        account_id: AccountId,
    },
}

/// Outcome of [`ScopedRoomUseCases::record_join_request`] (ADR 0055 plan
/// slice S25b1, owner decision 23).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedJoinRequestRecorded {
    /// Stored durably; a member holding the invite permission must approve
    /// or deny it later ([`RoomScopedJoinPolicy::APPROVAL`], or a join link
    /// that asks for approval).
    Stored,
    /// Nothing was stored: the caller should admit at once
    /// ([`RoomScopedJoinPolicy::OPEN`] and a link that asks for none), by
    /// calling [`ScopedRoomUseCases::admit_through_link`] itself.
    ApproveNow,
}

/// One pending request as shown to a member holding the invite permission
/// (ADR 0055 plan slice S25b1), returned by
/// [`ScopedRoomUseCases::pending_join_requests`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedJoinRequestSummary {
    pub requester_account_id: AccountId,
    /// 6e E1: the join link the request came through.
    pub link_operation_id: Option<RoomOperationId>,
    pub display_name: Option<String>,
    /// The requester's optional, self-asserted note to whoever decides.
    pub note: Option<String>,
    pub requested_at_ms: u64,
}

impl ScopedRoomUseCases {
    /// Sets the Space's join policy (`SPACE_JOIN_POLICY_SET`, ADR 0055 plan
    /// slice S25b1, owner decision 23), authored exactly like
    /// [`Self::rename_category`]: one signed `SPACE_GOVERNANCE` operation,
    /// signed and judged through `super::governance::sign`. The room's
    /// governance admits the set only from a `MANAGE_SPACE` holder; a caller
    /// without it is refused with
    /// `ScopedRejectReason::SpaceJoinPolicyPermissionDenied`,
    /// surfaced as [`ScopedJoinRequestError::Room`] wrapping
    /// [`ScopedRoomError::Rejected`] -- never pre-checked locally here, the
    /// same deferral [`Self::rename_category`]'s own doc explains for its
    /// own permission bit.
    pub fn set_join_policy(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        policy: RoomScopedJoinPolicy,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedJoinRequestError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;

        let action = RoomSpaceJoinPolicySetAction {
            version: WireVersion::new(),
            policy,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_join_policy_set(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S25b1: a policy change is Space-wide
        // governance, the same one-scope invalidation
        // `Self::rename_category`'s own commit comment already gives every
        // other Space-governance write in this module.
        self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;

        Ok(operation_id)
    }

    /// The Space's current join policy (ADR 0055 plan slice S25b1). Requires
    /// the local account to currently be a Space member, the same standing
    /// [`Self::space_members`] requires of its own caller -- a non-member
    /// has no reason to know whether a Space it cannot see is even open.
    pub fn join_policy(
        &self,
        room_id: RoomId,
    ) -> Result<RoomScopedJoinPolicy, ScopedJoinRequestError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        Ok(state.join_policy())
    }

    /// Records a link holder's join request (ADR 0055 plan slice S25b1,
    /// owner decision 23; 6e E1), once the session issuer checked that the
    /// requester holds the key of `link`, which admits now. Nothing here
    /// itself talks to the network.
    ///
    /// Refuses [`ScopedJoinRequestError::AlreadyMember`] when
    /// `requester_account_id` already holds Space membership, checked before
    /// policy is even read -- a member never needs a join request -- and
    /// [`ScopedRoomError::AccountBanned`] (wrapped in
    /// [`ScopedJoinRequestError::Room`]) while an effective ban holds it
    /// (ADR 0055 plan slice S31b). A deleted Space (ADR 0055 plan slice S41c)
    /// refuses with [`ScopedJoinRequestError::PolicyDoesNotAcceptRequests`],
    /// so its join links answer `POLICY_CLOSED`. Otherwise branches on
    /// [`hub_room::GovernanceState::join_policy`]:
    /// [`RoomScopedJoinPolicy::INVITE_ONLY`] refuses with
    /// [`ScopedJoinRequestError::PolicyDoesNotAcceptRequests`];
    /// [`RoomScopedJoinPolicy::APPROVAL`], or `OPEN` through a link that asks
    /// for approval or while this device's surge mode is on (6e E3,
    /// `join_guard`), stores the request durably (inserting, or refreshing an
    /// existing row for the same requester -- see
    /// [`hub_store::Store::put_signed_room_scoped_join_request`]), relays it to the
    /// other devices holding `invite` (`join_request_relay`), publishes the
    /// Space's state invalidation so an approval list open on this device
    /// reads the book again, and returns [`ScopedJoinRequestRecorded::Stored`];
    /// `OPEN` through a link that asks for none stores nothing and returns
    /// [`ScopedJoinRequestRecorded::ApproveNow`].
    ///
    /// TH-36: `request` is the request as its requester's device signed it,
    /// which the link device checked; it is stored, and relayed, verbatim.
    ///
    /// #35: `pending_since_ms` is when a requester asking again first asked:
    /// a denial of that first request refuses this one too
    /// ([`hub_store::Store::put_signed_room_scoped_join_request_since`]).
    pub(crate) fn record_signed_join_request(
        &self,
        room_id: RoomId,
        request: &SignedRoomJoinLinkRequest,
        link: &GovernanceJoinLink,
        now_ms: u64,
        pending_since_ms: Option<u64>,
    ) -> Result<ScopedJoinRequestRecorded, ScopedJoinRequestError> {
        #[cfg(test)]
        if self
            .app
            .scoped_room_runtime
            .unavailable_join_admissions
            .fetch_update(
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
                |left| left.checked_sub(1),
            )
            .is_ok()
        {
            return Err(ScopedRoomError::ActionAdmissionUnavailable.into());
        }
        if request.statement.room_id != room_id
            || !request_fresh(request.statement.requested_at_ms, now_ms)
            || link.expires_at_ms.is_some_and(|until| now_ms >= until)
        {
            return Err(ScopedJoinRequestError::PolicyDoesNotAcceptRequests { room_id });
        }
        self.record_join_request_with(
            room_id,
            request.statement.requester_account_id,
            link,
            now_ms,
            |store| {
                store.put_signed_room_scoped_join_request_since(room_id, request, pending_since_ms)
            },
        )
    }

    /// [`Self::record_signed_join_request`] for [`test_request`], which a
    /// test of the request book records: stored like any request, and refused
    /// by every device it is relayed to, since no key signed it.
    #[cfg(test)]
    pub(crate) fn record_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
        display_name: Option<&str>,
        note: Option<&str>,
        link: &GovernanceJoinLink,
        now_ms: u64,
    ) -> Result<ScopedJoinRequestRecorded, ScopedJoinRequestError> {
        let request = test_request(
            room_id,
            requester_account_id,
            display_name,
            note,
            link,
            now_ms,
        );
        self.record_signed_join_request(room_id, &request, link, now_ms, None)
    }

    fn record_join_request_with(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
        link: &GovernanceJoinLink,
        now_ms: u64,
        put: impl FnOnce(
            &hub_store::Store,
        ) -> Result<
            hub_store::RoomScopedJoinRequestPut,
            hub_store::RoomScopedJoinRequestError,
        >,
    ) -> Result<ScopedJoinRequestRecorded, ScopedJoinRequestError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let store = self.app.store();
        let state = governance::state(&self.app, room_id)?;
        if state.is_member(requester_account_id) {
            return Err(ScopedJoinRequestError::AlreadyMember {
                room_id,
                account_id: requester_account_id,
            });
        }
        if state.is_banned(requester_account_id) {
            return Err(ScopedRoomError::AccountBanned {
                room_id,
                account_id: requester_account_id,
            }
            .into());
        }
        // ADR 0055 plan slice S41c, owner decision 72: a deleted Space takes
        // no join request, whatever its policy said.
        if state.is_archived() {
            return Err(ScopedJoinRequestError::PolicyDoesNotAcceptRequests { room_id });
        }
        // Moderation pack: a Space in lockdown takes no request either.
        self.refuse_locked_down(&state, room_id)?;
        if store
            .room_scoped_join_denial(room_id, requester_account_id)?
            .is_some_and(|denial| denied_link(&denial, Some(link.operation_id)))
        {
            return Err(hub_store::RoomScopedJoinRequestError::Denied.into());
        }
        self.require_member_capacity(&state)?;
        if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP)
            && state.join_link(link.operation_id).is_none()
        {
            return Err(ScopedJoinRequestError::PolicyDoesNotAcceptRequests { room_id });
        }
        let approval = match state.join_policy() {
            RoomScopedJoinPolicy::INVITE_ONLY
                if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP) =>
            {
                link.requires_approval
            }
            RoomScopedJoinPolicy::APPROVAL => true,
            RoomScopedJoinPolicy::OPEN => {
                link.requires_approval
                    || self
                        .app
                        .scoped_room_runtime
                        .join_guard()
                        .in_surge(room_id, now_ms)
                    // Moderation pack: joins past the Space's join rate wait
                    // for approval, by the members' signed join times.
                    || super::member_moderation::join_rate_exceeded(&state, now_ms)
            }
            _ => return Err(ScopedJoinRequestError::PolicyDoesNotAcceptRequests { room_id }),
        };
        if !approval {
            return Ok(ScopedJoinRequestRecorded::ApproveNow);
        }
        put(store)?;
        if let Some(stored) = store.room_scoped_join_request(room_id, requester_account_id)? {
            let entry = join_request_relay::relayed(&stored, false);
            join_request_relay::relay(&self.app, room_id, vec![entry]);
        }
        // A stored request, new or refreshed, is what an approval list
        // already open on this device shows: the Space scope asks it to read
        // the book again. Best-effort, like every other publish: the request
        // is stored whether or not anyone listens.
        let local_account_id = self.local_account_id()?;
        // #36: the Space list badges the Spaces with requests waiting.
        let _ = self.app.publish_state_invalidation(
            local_account_id,
            [
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::Space { room_id },
            ],
        );
        Ok(ScopedJoinRequestRecorded::Stored)
    }

    /// 6e E1: admits `requester_account_id` through the join link `link` at
    /// once -- an invite minted through the link, which the requester
    /// accepts in this same session, so it lives
    /// [`ROOM_JOIN_LINK_INVITE_LIFETIME_MS`] (R-SPACE-2: an abandoned one
    /// expires soon). An open invite to the requester is handed back
    /// instead of minting another. The room's governance refuses an invite
    /// the link no longer admits, and one this account may not author. A
    /// minted invite counts toward surge mode (6e E3, `join_guard`); the one
    /// that turns it on invalidates the Space, whose settings then show it.
    pub(crate) fn admit_through_link(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        requester_account_id: AccountId,
        link: RoomOperationId,
        now_ms: u64,
    ) -> Result<ScopedInviteTicket, ScopedJoinRequestError> {
        if let Some(ticket) = self.open_invite_ticket(room_id, requester_account_id, now_ms)? {
            return Ok(ticket);
        }
        let expires_at_ms = now_ms
            .checked_add(ROOM_JOIN_LINK_INVITE_LIFETIME_MS)
            .ok_or(ScopedRoomError::InviteExpiryOverflow)?;
        let ticket = self.invite_through(
            device,
            room_id,
            requester_account_id,
            Some(link),
            expires_at_ms,
            now_ms,
        )?;
        let members = governance::state(&self.app, room_id)?.member_count();
        let guard = self.app.scoped_room_runtime.join_guard();
        if guard.note_link_join(room_id, members, now_ms) {
            let local_account_id = self.local_account_id()?;
            let _ = self.app.publish_state_invalidation(
                local_account_id,
                [StateInvalidationScope::Space { room_id }],
            );
        }
        Ok(ticket)
    }

    /// 6e E2 and E3: the work a join through this device's links pays in
    /// `room_id` now, and its surge mode (`join_guard`), for a member
    /// holding `invite`.
    pub fn join_guard_status(
        &self,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<ScopedJoinGuardStatus, ScopedJoinRequestError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        require_invite_permission(&state, room_id, local_account_id)?;
        Ok(self
            .app
            .scoped_room_runtime
            .join_guard()
            .status(room_id, now_ms))
    }

    /// Every pending request in `room_id` (ADR 0055 plan slice S25b1),
    /// oldest first. Requires the local account to currently hold
    /// [`RoomPermissions::INVITE`] -- a member who may not invite has no
    /// standing to see who is asking to join either. A request another
    /// device resolved -- its requester now a member, banned, or holding an
    /// open invite -- is omitted without changing the book.
    pub fn pending_join_requests(
        &self,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<Vec<ScopedJoinRequestSummary>, ScopedJoinRequestError> {
        let local_account_id = self.local_account_id()?;
        let store = self.app.store();
        let state = governance::state(&self.app, room_id)?;
        require_invite_permission(&state, room_id, local_account_id)?;
        let mut pending = Vec::new();
        for request in store.room_scoped_join_requests(room_id)? {
            if !pending_current(&state, &request, now_ms) {
                continue;
            }
            pending.push(ScopedJoinRequestSummary {
                requester_account_id: request.requester_account_id,
                link_operation_id: request.link_operation_id,
                display_name: request.display_name,
                note: request.note,
                requested_at_ms: request.requested_at_ms,
            });
        }
        Ok(pending)
    }

    /// US-08: the new requests `room_id`'s full book refused on this device
    /// (each requester was told to retry later), for a member holding
    /// [`RoomPermissions::INVITE`] -- the standing
    /// [`Self::pending_join_requests`] requires.
    pub fn join_request_refusals(
        &self,
        room_id: RoomId,
    ) -> Result<hub_store::RoomScopedJoinRefusals, ScopedJoinRequestError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        require_invite_permission(&state, room_id, local_account_id)?;
        Ok(self.app.store().room_scoped_join_refusals(room_id)?)
    }

    /// Approves `requester_account_id`'s pending request (ADR 0055 plan
    /// slice S25b1, owner decision 23; 6e E1): hands back an open invite to
    /// the requester when one exists -- a second member approving at once
    /// mints nothing more -- else authors an invite through the request's
    /// join link while the link admits, so the join counts as one of its
    /// uses and names it, and a plain invite otherwise: the approval is this
    /// member's own decision. Either needs [`RoomPermissions::INVITE`]
    /// through the room's governance, so this method adds no redundant local
    /// permission pre-check. Removes the stored request and returns the
    /// ticket. A missing request is refused with
    /// [`ScopedJoinRequestError::RequestNotFound`] before anything is
    /// authored.
    pub fn approve_join_request(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        requester_account_id: AccountId,
        now_ms: u64,
    ) -> Result<ScopedInviteTicket, ScopedJoinRequestError> {
        let store = self.app.store();
        let state = governance::state(&self.app, room_id)?;
        require_invite_permission(&state, room_id, self.local_account_id()?)?;
        self.require_new_member_capacity(&state, requester_account_id)?;
        let Some(request) = store.room_scoped_join_request(room_id, requester_account_id)? else {
            return Err(ScopedJoinRequestError::RequestNotFound {
                room_id,
                account_id: requester_account_id,
            });
        };
        if !request_fresh(request.requested_at_ms, now_ms)
            || !request_fresh(request.signed.statement.requested_at_ms, now_ms)
        {
            return Err(ScopedJoinRequestError::RequestNotFound {
                room_id,
                account_id: requester_account_id,
            });
        }
        let ticket = match self.open_invite_ticket(room_id, requester_account_id, now_ms)? {
            Some(ticket) => ticket,
            None => {
                if request
                    .link_operation_id
                    .is_some_and(|id| !link_current(&state, id, now_ms))
                {
                    return Err(ScopedJoinRequestError::RequestNotFound {
                        room_id,
                        account_id: requester_account_id,
                    });
                }
                let link = request
                    .link_operation_id
                    .filter(|link| state.join_link_admits(*link, now_ms));
                let expires_at_ms = default_room_target_invite_expiry(now_ms)
                    .ok_or(ScopedRoomError::InviteExpiryOverflow)?;
                self.invite_through(
                    device,
                    room_id,
                    requester_account_id,
                    link,
                    expires_at_ms,
                    now_ms,
                )?
            }
        };
        store.remove_room_scoped_join_request(room_id, requester_account_id)?;
        let _ = self.app.publish_state_invalidation(
            self.local_account_id()?,
            [
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::Space { room_id },
            ],
        );
        Ok(ticket)
    }

    /// Denies (removes) `requester_account_id`'s pending request (ADR 0055
    /// plan slice S25b1) and relays the denial to the other devices holding
    /// `invite` (6e E1), which drop their copy unless it is newer. Requires
    /// the local account to hold [`RoomPermissions::INVITE`], the same
    /// standing [`Self::pending_join_requests`] requires. Returns `false`
    /// (never an error) when there was no such request -- denying an
    /// already-resolved or never-made request is idempotent, not a caller
    /// mistake worth failing on.
    pub fn deny_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
    ) -> Result<bool, ScopedJoinRequestError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let local_account_id = self.local_account_id()?;
        let store = self.app.store();
        let state = governance::state(&self.app, room_id)?;
        require_invite_permission(&state, room_id, local_account_id)?;
        let Some(request) = store.room_scoped_join_request(room_id, requester_account_id)? else {
            return Ok(false);
        };
        // TH-36: the book keeps the denial, so the same request relayed
        // again stays denied.
        let removed = store.deny_room_scoped_join_request(
            room_id,
            requester_account_id,
            request.link_operation_id,
            request.requested_at_ms,
        )?;
        let entry = join_request_relay::relayed(&request, true);
        join_request_relay::relay(&self.app, room_id, vec![entry]);
        let _ = self.app.publish_state_invalidation(
            local_account_id,
            [
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::Space { room_id },
            ],
        );
        Ok(removed)
    }

    /// #36: how many join requests wait in each Space whose requests the
    /// local account decides, Spaces with none left out: one read of each
    /// Space's bounded book (`MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM`), no
    /// write, whatever the Spaces' sizes.
    pub fn pending_join_request_counts(
        &self,
        now_ms: u64,
    ) -> Result<Vec<(RoomId, usize)>, ScopedJoinRequestError> {
        let local_account_id = self.local_account_id()?;
        let store = self.app.store();
        let mut counts = Vec::new();
        for room_id in store
            .room_scoped_known_rooms()
            .map_err(ScopedRoomError::from)?
        {
            let Ok(state) = governance::state(&self.app, room_id) else {
                continue;
            };
            if require_invite_permission(&state, room_id, local_account_id).is_err() {
                continue;
            }
            let waiting = store
                .room_scoped_join_requests(room_id)?
                .iter()
                .filter(|request| pending_current(&state, request, now_ms))
                .count();
            if waiting > 0 {
                counts.push((room_id, waiting));
            }
        }
        Ok(counts)
    }

    /// The open invite to `requester_account_id` this device holds, as a
    /// ticket: the lowest by id of those it may join through now.
    fn open_invite_ticket(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
        now_ms: u64,
    ) -> Result<Option<ScopedInviteTicket>, ScopedJoinRequestError> {
        let invite = super::session::active_invite_operation(
            &self.app,
            room_id,
            requester_account_id,
            now_ms,
        )?;
        Ok(invite.map(|invite_operation| ScopedInviteTicket {
            room_id,
            invite_operation,
            issuer_endpoint_hint: None,
        }))
    }
}

fn require_invite_permission(
    state: &GovernanceState,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<(), ScopedJoinRequestError> {
    if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP)
        && state.owner_account_id() != Some(account_id)
        && !state.is_admin(account_id)
    {
        return Err(ScopedJoinRequestError::InvitePermissionDenied {
            room_id,
            account_id,
        });
    }
    match state.permission_of(account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::INVITE) => Ok(()),
        _ => Err(ScopedJoinRequestError::InvitePermissionDenied {
            room_id,
            account_id,
        }),
    }
}

/// A request of `requester_account_id` through `link`, shaped as its
/// requester's device would sign it but signed by no key: what a test of
/// the request book records.
#[cfg(test)]
pub(super) fn test_request(
    room_id: RoomId,
    requester_account_id: AccountId,
    display_name: Option<&str>,
    note: Option<&str>,
    link: &GovernanceJoinLink,
    requested_at_ms: u64,
) -> SignedRoomJoinLinkRequest {
    use hub_core::{
        bounded::{BoundedBytes, BoundedString, BoundedVec},
        codec::encode_canonical_body,
        governance::{
            DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceSigner,
            GovernanceUnsigned,
        },
        ids::{DeviceId, GovernanceOpId, IrohEndpointId},
        room_join_link::RoomJoinLinkRequestStatement,
        wire::{Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, X25519PublicKey},
    };
    let display_name = display_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| BoundedString::new(name.to_owned()).unwrap());
    let note = note
        .map(str::trim)
        .filter(|note| !note.is_empty())
        .map(|note| BoundedString::new(note.to_owned()).unwrap());
    let device_id = DeviceId::from_bytes([0x71; 32]);
    let payload = encode_canonical_body(&DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id,
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes([0x72; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([0x73; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([0x74; 32]),
    })
    .unwrap();
    SignedRoomJoinLinkRequest {
        statement: RoomJoinLinkRequestStatement {
            version: WireVersion::new(),
            room_id,
            requester_account_id,
            device_id,
            device_generation: 1,
            link_operation_id: link.operation_id,
            requested_at_ms,
            display_name,
            note,
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([0x76; 64]),
        device_authorization: GovernanceEnvelope {
            signer: GovernanceSigner::Root,
            unsigned: GovernanceUnsigned {
                version: WireVersion::new(),
                governance_op_id: GovernanceOpId::from_bytes([0x77; 32]),
                id_body: GovernanceOpIdBody {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: requester_account_id,
                    parents: BoundedVec::new(Vec::new()).unwrap(),
                    logical_height: 1,
                    action_kind: GovernanceActionKind::AUTHORIZE,
                    action_schema_version: 1,
                    action_payload: BoundedBytes::new(payload).unwrap(),
                },
            },
            signature: Ed25519Signature::from_bytes([0x78; 64]),
        },
        device_activation: None,
    }
}

/// A join link of no room's record, asking for no approval: what a test of
/// the request book records a request through.
#[cfg(test)]
pub(super) fn test_link() -> GovernanceJoinLink {
    GovernanceJoinLink {
        operation_id: RoomOperationId::from_bytes([0x6e; 32]),
        creator_account_id: AccountId::from_bytes([0x6f; 32]),
        link_key: hub_core::wire::Ed25519PublicKey::from_bytes([0x70; 32]),
        created_at_ms: 0,
        expires_at_ms: None,
        max_uses: None,
        requires_approval: false,
        mirror_role: None,
        generation: 0,
        seen_generation: 0,
    }
}
