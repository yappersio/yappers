//! Local half of approval joins (ADR 0055 plan slice S25b1, owner decision
//! 23): setting a Space's join policy, the device-local pending-request
//! book a connected non-member's request lands in under `APPROVAL`, and the
//! owner/invite-holder's approve/deny actions over it. Approving reuses
//! [`ScopedRoomUseCases::invite`] as-is -- an approved requester is simply
//! handed an ordinary targeted invite, so admission, expiry, cancellation
//! and the join exchange itself stay exactly [`ScopedRoomUseCases::invite`]'s
//! own, never a second code path. The session half -- a requester role in
//! the scoped handshake, the wire request frame, and handing a reconnecting
//! requester its approved invite -- is S25b2; nothing here opens a network
//! connection or reads [`hub_store::Store::room_scoped_join_request`] on any
//! path but a local device's own.

use std::{collections::BTreeMap, sync::PoisonError};

use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    ids::{AccountId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomScopedControlAction, RoomScopedJoinPolicy, RoomSpaceJoinPolicySetAction,
    },
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::ScopedSpaceState;

use super::{ScopedInviteTicket, ScopedRoomError, ScopedRoomUseCases, authoring, require_admit};
use crate::StateInvalidationScope;

/// Typed errors for this module's use cases. Mirrors
/// `read_marker::ScopedReadMarkerError`'s own shape: `Room` and `Store`
/// cover every failure the wrapped [`ScopedRoomError`]/durable join-request
/// table can already produce on their own (in particular a non-`MANAGE_SPACE`
/// author's [`ScopedRoomUseCases::set_join_policy`] rejection, and the
/// request book's own per-room/store quotas), `Canonical`/`Limit`/`Crypto`
/// cover the same raw operation-construction failures
/// [`ScopedRoomError`] itself wraps for every other hand-authored operation
/// in this crate (needed here because [`ScopedRoomUseCases::set_join_policy`]
/// builds and signs its own operation the same way
/// `ScopedRoomUseCases::rename_category` does), and the four named variants
/// below are the concepts neither wrapped type already has a case for: a
/// pure local-state read has no signed operation for the S3 reducer to
/// reject, so "lacks the invite permission", "policy does not accept
/// requests" and "no such request" cannot arrive through [`require_admit`]
/// the way an authored operation's rejection does; "already a member" is
/// this module's own precondition on recording a request in the first
/// place, checked before policy is even consulted.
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
    /// [`ScopedRoomUseCases::approve_join_request`]'s own refusal when the
    /// join policy is not `OPEN` and `requester_account_id` has no stored
    /// request to approve.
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
    /// or deny it later ([`RoomScopedJoinPolicy::APPROVAL`]).
    Stored,
    /// Nothing was stored: the caller should approve at once
    /// ([`RoomScopedJoinPolicy::OPEN`]), by calling
    /// [`ScopedRoomUseCases::approve_join_request`] itself.
    ApproveNow,
}

/// One pending request as shown to a member holding the invite permission
/// (ADR 0055 plan slice S25b1), returned by
/// [`ScopedRoomUseCases::pending_join_requests`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedJoinRequestSummary {
    pub requester_account_id: AccountId,
    pub display_name: Option<String>,
    pub requested_at_ms: u64,
}

impl ScopedRoomUseCases {
    /// Sets the Space's join policy (`SPACE_JOIN_POLICY_SET`, ADR 0055 plan
    /// slice S25b1, owner decision 23), authored exactly like
    /// [`Self::rename_category`]: one signed `SPACE_GOVERNANCE` operation,
    /// admitted through [`require_admit`]. The S3 reducer
    /// (`hub_room::scoped_space::authorize_space_join_policy_set`) admits
    /// the set only from a `MANAGE_SPACE` holder; a caller without it is
    /// refused with `ScopedRejectReason::SpaceJoinPolicyPermissionDenied`,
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
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space])?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let (author_seq, previous) = authoring::next_author_step(
            store,
            space,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, space, previous)?;

        let action = RoomSpaceJoinPolicySetAction {
            version: WireVersion::new(),
            policy,
        };
        let control = RoomScopedControlAction::space_join_policy_set(&action)?;
        let authority = authoring::space_authority(room_id)?;
        let id_body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: space,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(encode_canonical_body(&control)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?;
        require_admit(&state, &signed)?;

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
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        Ok(state.join_policy())
    }

    /// Records a connected non-member's join request (ADR 0055 plan slice
    /// S25b1, owner decision 23). S25b2's session issuer calls this once it
    /// has admitted a peer as a requester under the room's current policy;
    /// nothing here itself talks to the network.
    ///
    /// Refuses [`ScopedJoinRequestError::AlreadyMember`] when
    /// `requester_account_id` already holds Space membership, checked before
    /// policy is even read -- a member never needs a join request -- and
    /// [`ScopedRoomError::AccountBanned`] (wrapped in
    /// [`ScopedJoinRequestError::Room`]) while an effective ban holds it
    /// (ADR 0055 plan slice S31b): a banned account's request is never
    /// stored or approved, whatever the policy. A deleted Space (ADR 0055
    /// plan slice S41c) refuses with
    /// [`ScopedJoinRequestError::PolicyDoesNotAcceptRequests`], so its join
    /// links answer `POLICY_CLOSED`. Otherwise branches on
    /// [`hub_room::ScopedSpaceState::join_policy`]:
    /// [`RoomScopedJoinPolicy::INVITE_ONLY`] refuses with
    /// [`ScopedJoinRequestError::PolicyDoesNotAcceptRequests`];
    /// [`RoomScopedJoinPolicy::APPROVAL`] stores the request durably
    /// (inserting, or refreshing an existing row for the same requester --
    /// see [`hub_store::Store::put_room_scoped_join_request`]) and returns
    /// [`ScopedJoinRequestRecorded::Stored`]; [`RoomScopedJoinPolicy::OPEN`]
    /// stores nothing and returns [`ScopedJoinRequestRecorded::ApproveNow`],
    /// so the caller immediately calls [`Self::approve_join_request`]
    /// instead.
    pub(crate) fn record_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
        display_name: Option<&str>,
        now_ms: u64,
    ) -> Result<ScopedJoinRequestRecorded, ScopedJoinRequestError> {
        let store = self.app.store();
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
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
        match state.join_policy() {
            RoomScopedJoinPolicy::INVITE_ONLY => {
                Err(ScopedJoinRequestError::PolicyDoesNotAcceptRequests { room_id })
            }
            RoomScopedJoinPolicy::APPROVAL => {
                store.put_room_scoped_join_request(
                    room_id,
                    requester_account_id,
                    display_name,
                    now_ms,
                )?;
                Ok(ScopedJoinRequestRecorded::Stored)
            }
            RoomScopedJoinPolicy::OPEN => Ok(ScopedJoinRequestRecorded::ApproveNow),
            _ => unreachable!("closed join policy"),
        }
    }

    /// Every pending request in `room_id` (ADR 0055 plan slice S25b1),
    /// oldest first. Requires the local account to currently hold
    /// [`RoomPermissions::INVITE`] -- a member who may not invite has no
    /// standing to see who is asking to join either.
    pub fn pending_join_requests(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedJoinRequestSummary>, ScopedJoinRequestError> {
        let local_account_id = self.local_account_id()?;
        let store = self.app.store();
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
        require_invite_permission(&state, room_id, local_account_id)?;
        let requests = store.room_scoped_join_requests(room_id)?;
        Ok(requests
            .into_iter()
            .map(|request| ScopedJoinRequestSummary {
                requester_account_id: request.requester_account_id,
                display_name: request.display_name,
                requested_at_ms: request.requested_at_ms,
            })
            .collect())
    }

    /// Approves `requester_account_id`'s pending request (ADR 0055 plan
    /// slice S25b1, owner decision 23): authors an ordinary targeted invite
    /// for it with [`Self::invite`] -- which itself requires
    /// [`RoomPermissions::INVITE`] through the S3 reducer, so this method
    /// adds no redundant local permission pre-check -- then removes the
    /// stored request, if any, and returns the resulting ticket. Under
    /// [`RoomScopedJoinPolicy::OPEN`] no stored request is required or
    /// consulted; under any other policy (in practice, only
    /// [`RoomScopedJoinPolicy::APPROVAL`] ever stores one) a missing
    /// request is refused with [`ScopedJoinRequestError::RequestNotFound`]
    /// before anything is authored.
    pub fn approve_join_request(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        requester_account_id: AccountId,
        now_ms: u64,
    ) -> Result<ScopedInviteTicket, ScopedJoinRequestError> {
        let store = self.app.store();
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
        if state.join_policy() != RoomScopedJoinPolicy::OPEN {
            let existing = store.room_scoped_join_request(room_id, requester_account_id)?;
            if existing.is_none() {
                return Err(ScopedJoinRequestError::RequestNotFound {
                    room_id,
                    account_id: requester_account_id,
                });
            }
        }
        let ticket = self.invite(device, room_id, requester_account_id, now_ms)?;
        store.remove_room_scoped_join_request(room_id, requester_account_id)?;
        Ok(ticket)
    }

    /// Denies (removes) `requester_account_id`'s pending request (ADR 0055
    /// plan slice S25b1). Requires the local account to hold
    /// [`RoomPermissions::INVITE`], the same standing
    /// [`Self::pending_join_requests`] requires. Returns `false` (never an
    /// error) when there was no such request -- denying an already-resolved
    /// or never-made request is idempotent, not a caller mistake worth
    /// failing on.
    pub fn deny_join_request(
        &self,
        room_id: RoomId,
        requester_account_id: AccountId,
    ) -> Result<bool, ScopedJoinRequestError> {
        let local_account_id = self.local_account_id()?;
        let store = self.app.store();
        let space_scope = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
        require_invite_permission(&state, room_id, local_account_id)?;
        Ok(store.remove_room_scoped_join_request(room_id, requester_account_id)?)
    }
}

fn require_invite_permission(
    state: &ScopedSpaceState,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<(), ScopedJoinRequestError> {
    match state.permission_of(account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::INVITE) => Ok(()),
        _ => Err(ScopedJoinRequestError::InvitePermissionDenied {
            room_id,
            account_id,
        }),
    }
}
