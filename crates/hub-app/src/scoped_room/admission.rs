//! Inbound scoped-operation admission (ADR 0055, plan slice S10): the batch
//! pipeline behind [`ScopedRoomUseCases::import_operations`].
//!
//! [`ScopedRoomUseCases::admit_batch`] replaces `import_operations`'s former
//! per-operation, commit-per-round body (S6's temporary shortcut, recorded
//! in that slice's own commit) with one pass that, for every candidate
//! operation:
//!
//! 1. **Integrity** -- [`SignedRoomScopedOperation::validate_integrity`]
//!    recomputes the operation ID from its own body and checks the body's
//!    shape; the operation's own scope must also name this batch's room.
//!    Either failure is a permanent [`ScopedAdmissionRejectReason::Integrity`]
//!    / [`ScopedAdmissionRejectReason::WrongRoom`] rejection.
//! 2. **Historical signature** -- [`hub_room::verify_scoped_support_signature`]
//!    checks the device signature against the author account's accepted
//!    historical authority (see [`ScopedRoomUseCases::register_account_authority`]).
//!    An author whose authority is not registered anywhere yet is
//!    [`ScopedAdmissionPendingReason::UnknownAuthorAuthority`], never a
//!    rejection (owner decision 17 extended to authority, not only direct
//!    dependencies); a registered authority that itself rejects the exact
//!    signature/device/manifest binding is
//!    [`ScopedAdmissionRejectReason::Signature`].
//! 3. **Direct dependencies and S3 authorization** -- every operation that
//!    passed steps 1-2 is folded, together with every durably admitted
//!    operation across the scopes those candidates touch, into exactly one
//!    [`hub_room::reduce_scoped_space`] call. That reducer's own internal
//!    fixed point (admit what it can, retry the rest, and only mark a
//!    `Reject` verdict final once no further admission is possible) is what
//!    lets a batch delivered in an arbitrary or fully reversed dependency
//!    order still admit everything it can in this one call, without this
//!    module re-running its own multi-round loop: calling
//!    `reduce_scoped_space` per candidate against a minimal, growing state
//!    (as a hand-rolled outer loop would have to) would treat an
//!    intermediate `Reject` verdict as final before the rest of the batch
//!    had a chance to supply the missing context, which is exactly the
//!    ordering bug this design avoids. A same-scope previous operation or
//!    causal parent, or a cross-scope reference (a target-invite acceptance,
//!    a channel-access grant's membership reference, a writer scope's
//!    access-grant selector) that resolves to nothing admitted anywhere in
//!    this fold is [`ScopedAdmissionPendingReason::MissingReference`]
//!    (owner decision 17); anything the reducer rejects outright is
//!    [`ScopedAdmissionRejectReason::Authorization`].
//! 4. **One atomic commit** -- every genuinely new admission, the channel
//!    objects whose publication was admitted, and (ADR 0055 owner decision
//!    20, K2b) the detached channel epoch key grants whose own
//!    `CHANNEL_KEY_EPOCH` announcement is admitted (in this same call or
//!    durably already) and whose grantor and target each resolve to a real,
//!    signature-verified device, are committed together in exactly one
//!    [`hub_store::Store::commit_room_scoped_admission`] call. Nothing this
//!    module rejects, and no object or epoch key grant this module cannot
//!    verify, is ever stored.
//!
//! A candidate's companion objects -- whether supplied on this exact call or
//! carried forward from an earlier call's [`registry::PendingScopedOperation`]
//! entry -- are pooled together before step 4 decides what to commit, and an
//! operation that is still pending after this call keeps its own pool entry
//! in the new pending buffer. This matters because a later call that finally
//! resolves a missing reference is typically a targeted "chase"
//! `WantOps`/`OpsPush` naming only that reference (see `super::sync`): it
//! never re-supplies the object a still-pending `MESSAGE` operation needed
//! on the call that first saw it, so without carrying it forward here,
//! admitting that operation later would leave its ciphertext permanently
//! unrecoverable even though the operation itself is durably admitted. An
//! epoch key grant is never part of this per-operation carry-forward: unlike
//! an object, it depends only on its own announcement, never on one
//! particular pending `MESSAGE`, so this module simply re-resolves every
//! epoch key grant a caller supplies against current durable state on every
//! call, and a grant that cannot yet be resolved is dropped for this call
//! rather than buffered (a caller that still needs it delivered supplies it
//! again later).
//!
//! No Automerge/CRDT document is built anywhere on this path (the
//! "quadratic staging" risk this slice's plan calls out): every dependency
//! and authorization decision above is either a direct point lookup or a
//! call into the pure S3 reducer.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::PoisonError,
};

use hub_core::{
    bounded::BoundedVec,
    channel_epoch_key_grant::ChannelEpochKeyGrant,
    channel_key_epoch::derive_channel_key_epoch_id,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{
        AccountId, ChannelKeyEpochId, ChannelObjectCommitmentDigest, RoomChannelId, RoomId,
        RoomOperationId, RoomScopeId,
    },
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, derive_room_scope_id},
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_operation::{RoomScopedOperationShapeError, SignedRoomScopedOperation},
    room_scoped_support::RoomScopedSupportOperation,
    wire::WireVersion,
};
use hub_room::{
    AcceptedRoomAccountAuthority, ScopedAuthorization, ScopedRejectReason,
    ScopedSupportSignatureError,
};
use hub_store::{RoomScopedAdmissionBatch, RoomScopedAdmissionObject};

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, registry};
use crate::{MAX_STATE_INVALIDATION_SCOPES, StateInvalidationScope};

/// Typed reason one batch operation is still pending after
/// [`ScopedRoomUseCases::admit_batch`]. Owner decision 17: evidence that is
/// simply unknown or not yet resolved is always pending, never rejected, so
/// delivery order can never turn a genuinely valid operation into a
/// permanent rejection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedAdmissionPendingReason {
    /// No accepted account authority is registered for this operation's
    /// author account yet (see
    /// [`ScopedRoomUseCases::register_account_authority`]), so its
    /// historical signature cannot be checked.
    UnknownAuthorAuthority { account_id: AccountId },
    /// [`hub_room::authorize_scoped_operation`] reports evidence this
    /// operation needs that is not admitted anywhere in this batch or the
    /// durable store yet: each pair names the scope the missing reference
    /// belongs to and its exact operation ID.
    MissingReference {
        missing: Vec<(RoomScopeIdBody, RoomOperationId)>,
    },
}

/// One operation still pending admission; it remains in the room's bounded
/// pending buffer and is retried on the next [`ScopedRoomUseCases::admit_batch`]
/// call, including one supplying no new operations at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedAdmissionPending {
    pub operation_id: RoomOperationId,
    pub reason: ScopedAdmissionPendingReason,
}

/// A permanent, typed reason one batch operation was rejected. Rejected
/// operations are never stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedAdmissionRejectReason {
    /// The operation's own ID does not recompute from its body, or the
    /// body's shape is invalid.
    Integrity(RoomScopedOperationShapeError),
    /// The operation names a different room than the one being admitted
    /// into.
    WrongRoom,
    /// The device signature does not verify under the author's accepted
    /// historical authority -- a *registered* authority that itself
    /// rejects the exact signature/device/manifest binding, never simply
    /// "not yet known" (that is
    /// [`ScopedAdmissionPendingReason::UnknownAuthorAuthority`]).
    Signature(ScopedSupportSignatureError),
    /// The S3 authorization reducer ([`hub_room::authorize_scoped_operation`])
    /// rejects the operation outright.
    Authorization(ScopedRejectReason),
}

/// One rejected operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedAdmissionRejection {
    pub operation_id: RoomOperationId,
    pub reason: ScopedAdmissionRejectReason,
}

/// Outcome of one [`ScopedRoomUseCases::admit_batch`] call.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ScopedAdmissionReport {
    pub admitted: Vec<RoomOperationId>,
    pub pending: Vec<ScopedAdmissionPending>,
    pub rejected: Vec<ScopedAdmissionRejection>,
}

/// Narrows one [`ScopedAdmissionRejectReason`] down to the S3 reducer's own
/// [`ScopedRejectReason`], for [`super::ScopedImportReport`]'s source-compatible
/// return type. `Integrity` and `Signature` are new admission-pipeline
/// stages `import_operations` never distinguished before S10, so both fold
/// into [`ScopedRejectReason::InvalidPayload`]; a caller that needs the
/// precise reason should call [`ScopedRoomUseCases::admit_batch`] directly.
pub(super) fn legacy_reject_reason(reason: &ScopedAdmissionRejectReason) -> ScopedRejectReason {
    match reason {
        ScopedAdmissionRejectReason::WrongRoom => ScopedRejectReason::WrongRoom,
        ScopedAdmissionRejectReason::Authorization(reason) => *reason,
        ScopedAdmissionRejectReason::Integrity(_) | ScopedAdmissionRejectReason::Signature(_) => {
            ScopedRejectReason::InvalidPayload
        }
    }
}

/// `operation`'s own companion object, if it is a `MESSAGE` naming one
/// present in `carried_objects` -- the pool lookup that lets a still-pending
/// operation keep exactly its own evidence in the new pending buffer, per
/// the module doc. Anything other than a `MESSAGE`, or one whose publication
/// does not decode, simply has none.
fn object_for_operation(
    operation: &SignedRoomScopedOperation,
    carried_objects: &BTreeMap<ChannelObjectCommitmentDigest, RoomScopedAdmissionObject>,
) -> Vec<RoomScopedAdmissionObject> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return Vec::new();
    }
    let Ok(publication) = decode_scoped_channel_publication(operation) else {
        return Vec::new();
    };
    let Ok(digest) = derive_channel_object_commitment_digest(&publication.commitment) else {
        return Vec::new();
    };
    carried_objects.get(&digest).cloned().into_iter().collect()
}

/// Every [`ChannelKeyEpochId`] this room's local state already knows an
/// admitted `CHANNEL_KEY_EPOCH` announcement for: every such announcement
/// durably known across every channel [`super::projection::known_channel_ids`]
/// names for `room_id`, plus every one decoded out of `newly_admitted` itself
/// (which may not be durable yet when this runs, mid-batch, ahead of step
/// 4c's own commit -- see [`ScopedRoomUseCases::admit_batch`]'s step 4b).
/// Scans every locally known channel rather than resolving one exact channel
/// from a grant's own `epoch_id` alone, since a channel epoch key grant's
/// AAD carries only that opaque digest, never the `room_id`/`channel_id`
/// preimage it was derived from.
fn known_channel_epoch_ids(
    store: &hub_store::Store,
    room_id: RoomId,
    newly_admitted: &[SignedRoomScopedOperation],
) -> Result<BTreeSet<ChannelKeyEpochId>, ScopedRoomError> {
    let mut epoch_ids = BTreeSet::new();
    for channel_id in super::projection::known_channel_ids(store, room_id)? {
        let channel_scope = authoring::channel_scope(room_id, channel_id);
        for operation in authoring::fetch_scope_operations(store, channel_scope)? {
            if let Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(action)) =
                decode_room_scoped_control_action(&operation)
            {
                epoch_ids.insert(derive_channel_key_epoch_id(&action.epoch)?);
            }
        }
    }
    for operation in newly_admitted {
        if let Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(action)) =
            decode_room_scoped_control_action(operation)
        {
            epoch_ids.insert(derive_channel_key_epoch_id(&action.epoch)?);
        }
    }
    Ok(epoch_ids)
}

impl ScopedRoomUseCases {
    /// The full S10 inbound admission pipeline, with no known origin
    /// session (see [`Self::admit_batch_from_peer`]'s own doc for why that
    /// matters): every operation this call admits is published as locally
    /// originated (ADR 0055 plan slice S26), so `send_live_admission` never
    /// withholds it from any connected session. [`Self::import_operations`],
    /// the public, source-stable entry point every existing test already
    /// uses, delegates here -- none of those callers has a real peer
    /// session to attribute a batch to in the first place.
    pub(super) fn admit_batch(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        epoch_key_grants: Vec<ChannelEpochKeyGrant>,
    ) -> Result<ScopedAdmissionReport, ScopedRoomError> {
        self.admit_batch_with_origin(room_id, operations, objects, epoch_key_grants, None)
    }

    /// [`Self::admit_batch`], attributed to the peer account whose session
    /// this batch arrived on (ADR 0055 plan slice S26): `super::sync`'s own
    /// inbound `OpsPush` handling and `super::join`'s issuer-side
    /// acceptance admission are the two production callers that know this,
    /// and both call here instead of the plain, origin-less
    /// [`Self::admit_batch`] for exactly that reason -- see
    /// `registry::ScopedLiveAdmission::origin`'s own doc for what the
    /// distinction is for.
    pub(super) fn admit_batch_from_peer(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        epoch_key_grants: Vec<ChannelEpochKeyGrant>,
        origin: AccountId,
    ) -> Result<ScopedAdmissionReport, ScopedRoomError> {
        self.admit_batch_with_origin(room_id, operations, objects, epoch_key_grants, Some(origin))
    }

    /// The full S10 inbound admission pipeline: see the module documentation
    /// for the exact per-operation order and the one atomic commit this
    /// performs. Shared body behind [`Self::admit_batch`] and
    /// [`Self::admit_batch_from_peer`], which differ only in `origin`.
    fn admit_batch_with_origin(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        epoch_key_grants: Vec<ChannelEpochKeyGrant>,
        origin: Option<AccountId>,
    ) -> Result<ScopedAdmissionReport, ScopedRoomError> {
        #[cfg(test)]
        let _admit_batch_timer = super::metrics::Timer::start(super::metrics::Phase::AdmitBatch);
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let store = self.app.store();

        // Pool every candidate operation together with every companion
        // object available for this call -- both what this call was
        // freshly handed and whatever an earlier call already buffered
        // alongside a still-pending operation (see the module doc and
        // `registry::PendingScopedOperation`). Later insertions win on a
        // key collision, but a byte-identical resend is expected to be the
        // only way that happens in practice. `epoch_key_grants` is not part
        // of this per-operation pool (see the module doc): it is resolved
        // fresh against current state in step 4b below instead.
        let existing_pending = self.app.scoped_room_runtime.peek_pending(room_id);
        let mut carried_objects: BTreeMap<
            ChannelObjectCommitmentDigest,
            RoomScopedAdmissionObject,
        > = BTreeMap::new();

        let mut seen = BTreeSet::new();
        let mut candidates = Vec::new();
        for entry in existing_pending {
            for object in entry.objects {
                if let Ok(digest) = derive_channel_object_commitment_digest(&object.commitment) {
                    carried_objects.entry(digest).or_insert(object);
                }
            }
            if seen.insert(entry.operation.unsigned.operation_id) {
                candidates.push(entry.operation);
            }
        }
        for object in objects {
            if let Ok(digest) = derive_channel_object_commitment_digest(&object.commitment) {
                carried_objects.insert(digest, object);
            }
        }
        for operation in operations {
            if seen.insert(operation.unsigned.operation_id) {
                candidates.push(operation);
            }
        }
        if candidates.len() > registry::MAX_PENDING_IMPORT_OPERATIONS {
            return Err(ScopedRoomError::PendingBufferOverflow { room_id });
        }

        let mut report = ScopedAdmissionReport::default();
        let mut pending_operations = Vec::new();
        let mut admitted_ops: BTreeMap<RoomOperationId, SignedRoomScopedOperation> =
            BTreeMap::new();
        let mut newly_admitted = Vec::new();
        let mut resolved_authorities: BTreeMap<AccountId, AcceptedRoomAccountAuthority> =
            BTreeMap::new();
        let mut signature_passed: BTreeMap<RoomOperationId, SignedRoomScopedOperation> =
            BTreeMap::new();

        // Steps 1-2: integrity and historical signature, independent of
        // every other candidate and of batch order.
        for operation in candidates {
            let operation_id = operation.unsigned.operation_id;
            let scope = operation.unsigned.id_body.scope;
            let author_account_id = operation.unsigned.id_body.author_account_id;

            if scope.room_id != room_id {
                report.rejected.push(ScopedAdmissionRejection {
                    operation_id,
                    reason: ScopedAdmissionRejectReason::WrongRoom,
                });
                continue;
            }
            if let Err(shape_error) = operation.validate_integrity() {
                report.rejected.push(ScopedAdmissionRejection {
                    operation_id,
                    reason: ScopedAdmissionRejectReason::Integrity(shape_error),
                });
                continue;
            }

            let scope_id = derive_room_scope_id(&scope)?;
            if store
                .room_scoped_durable_operation(scope_id, operation_id)?
                .is_some()
            {
                // Already durably admitted (an earlier call, or a
                // redundant re-send): report it as admitted again rather
                // than re-running this pipeline against a fold that would
                // already contain it as its own duplicate.
                report.admitted.push(operation_id);
                admitted_ops.insert(operation_id, operation);
                continue;
            }

            if !resolved_authorities.contains_key(&author_account_id) {
                match self.resolve_authority(room_id, author_account_id) {
                    Ok(authority) => {
                        resolved_authorities.insert(author_account_id, authority);
                    }
                    Err(ScopedRoomError::AuthorityUnavailable { .. }) => {
                        report.pending.push(ScopedAdmissionPending {
                            operation_id,
                            reason: ScopedAdmissionPendingReason::UnknownAuthorAuthority {
                                account_id: author_account_id,
                            },
                        });
                        pending_operations.push(operation);
                        continue;
                    }
                    Err(other) => return Err(other),
                }
            }
            let authority = resolved_authorities
                .get(&author_account_id)
                .expect("just resolved or already cached above");

            let record = RoomScopedSupportOperation {
                version: WireVersion::new(),
                scope,
                operation_id,
            };
            #[cfg(test)]
            let _verify_signature_timer =
                super::metrics::Timer::start(super::metrics::Phase::VerifySignature);
            if let Err(signature_error) =
                hub_room::verify_scoped_support_signature(&record, &operation, authority)
            {
                report.rejected.push(ScopedAdmissionRejection {
                    operation_id,
                    reason: ScopedAdmissionRejectReason::Signature(signature_error),
                });
                continue;
            }

            signature_passed.insert(operation_id, operation);
        }

        // Step 3: one reducer call over every scope any surviving candidate
        // touches, folding in that scope's durable operations. See the
        // module documentation for why this must be one call over the
        // whole surviving batch rather than a per-operation, per-round loop.
        if !signature_passed.is_empty() {
            let mut scopes_by_id: BTreeMap<RoomScopeId, RoomScopeIdBody> = BTreeMap::new();
            for operation in signature_passed.values() {
                for scope in authoring::relevant_scopes_for_operation(operation)? {
                    scopes_by_id.insert(derive_room_scope_id(&scope)?, scope);
                }
            }

            let mut combined: BTreeMap<RoomOperationId, SignedRoomScopedOperation> =
                BTreeMap::new();
            for scope in scopes_by_id.into_values() {
                for operation in authoring::fetch_scope_operations(store, scope)? {
                    combined
                        .entry(operation.unsigned.operation_id)
                        .or_insert(operation);
                }
            }
            for operation in signature_passed.values() {
                combined
                    .entry(operation.unsigned.operation_id)
                    .or_insert_with(|| operation.clone());
            }
            let ops_vec: Vec<_> = combined.into_values().collect();
            #[cfg(test)]
            let _reduce_scoped_space_timer =
                super::metrics::Timer::start(super::metrics::Phase::ReduceScopedSpace);
            let state = hub_room::reduce_scoped_space(room_id, &ops_vec)?;

            for (operation_id, operation) in signature_passed {
                if state.is_admitted(operation_id) {
                    report.admitted.push(operation_id);
                    newly_admitted.push(operation.clone());
                    admitted_ops.insert(operation_id, operation);
                } else if let Some(reason) = state.rejection_reason(operation_id) {
                    report.rejected.push(ScopedAdmissionRejection {
                        operation_id,
                        reason: ScopedAdmissionRejectReason::Authorization(*reason),
                    });
                } else {
                    let missing = match hub_room::authorize_scoped_operation(&state, &operation) {
                        ScopedAuthorization::Pending { missing } => missing,
                        // Unreachable given `reduce_scoped_space`'s own
                        // fixed-point invariant (a leftover operation's
                        // final verdict is always `Pending` or `Reject`,
                        // never `Admit`); kept total rather than panicking.
                        ScopedAuthorization::Admit | ScopedAuthorization::Reject(_) => Vec::new(),
                    };
                    report.pending.push(ScopedAdmissionPending {
                        operation_id,
                        reason: ScopedAdmissionPendingReason::MissingReference { missing },
                    });
                    pending_operations.push(operation);
                }
            }
        }

        // Step 4a: which channel objects this batch may store -- exactly
        // those whose commitment is named by an admitted `MESSAGE`
        // operation's publication, whether newly admitted above or already
        // durable.
        let mut admitted_object_digests: BTreeSet<ChannelObjectCommitmentDigest> = BTreeSet::new();
        for operation in admitted_ops.values() {
            if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
                continue;
            }
            let Ok(publication) = decode_scoped_channel_publication(operation) else {
                continue;
            };
            let Ok(digest) = derive_channel_object_commitment_digest(&publication.commitment)
            else {
                continue;
            };
            admitted_object_digests.insert(digest);
        }

        // Sourced from the full carried pool (this call's own objects plus
        // whatever an earlier call buffered alongside a now-admitted
        // pending operation), not only what this exact call was handed --
        // see the module doc.
        let mut objects_to_commit = Vec::new();
        for (digest, object) in &carried_objects {
            if admitted_object_digests.contains(digest) {
                objects_to_commit.push(object.clone());
            }
        }

        // Step 4b (ADR 0055 owner decision 20): which detached channel
        // epoch key grants this batch may store -- the named epoch's own
        // `CHANNEL_KEY_EPOCH` announcement must be known (just admitted
        // above, or already durable across every locally known channel of
        // this room), and both the grantor and target device must resolve
        // to a real, signature-verified entry of a resolvable account
        // authority. Anything that fails any of these checks is silently
        // omitted, not an error for the batch: an epoch key grant is not
        // itself an admitted operation this report tracks, and (unlike a
        // per-message grant before it) is never buffered as pending either
        // -- see the module doc.
        let known_epoch_ids = known_channel_epoch_ids(store, room_id, &newly_admitted)?;
        let mut epoch_key_grants_to_commit = Vec::new();
        for grant in epoch_key_grants {
            if grant.validate_shape().is_err() {
                continue;
            }
            let aad = grant.unsigned.aad;

            if !known_epoch_ids.contains(&aad.epoch_id) {
                continue;
            }

            if !resolved_authorities.contains_key(&aad.grantor_account_id) {
                match self.resolve_authority(room_id, aad.grantor_account_id) {
                    Ok(authority) => {
                        resolved_authorities.insert(aad.grantor_account_id, authority);
                    }
                    Err(ScopedRoomError::AuthorityUnavailable { .. }) => continue,
                    Err(other) => return Err(other),
                }
            }
            // Extract an owned copy of exactly what each check needs (a
            // `Copy` public key, a `bool`) immediately, so no borrow of
            // `resolved_authorities` is ever still live when this loop
            // later mutates it for the other side's lookup.
            let Some(grantor_signing_public_key) = resolved_authorities
                .get(&aad.grantor_account_id)
                .expect("just resolved or already cached above")
                .manifests()
                .active_device(
                    aad.grantor_account_id,
                    aad.grantor_manifest_id,
                    aad.grantor_device_id,
                    aad.grantor_device_generation,
                )
                .map(|entry| entry.signing_public_key)
            else {
                continue;
            };
            if hub_crypto::verify_channel_epoch_key_grant_signature(
                grantor_signing_public_key,
                &grant,
            )
            .is_err()
            {
                continue;
            }

            if !resolved_authorities.contains_key(&aad.target_account_id) {
                match self.resolve_authority(room_id, aad.target_account_id) {
                    Ok(authority) => {
                        resolved_authorities.insert(aad.target_account_id, authority);
                    }
                    Err(ScopedRoomError::AuthorityUnavailable { .. }) => continue,
                    Err(other) => return Err(other),
                }
            }
            let target_device_known = resolved_authorities
                .get(&aad.target_account_id)
                .expect("just resolved or already cached above")
                .manifests()
                .active_device(
                    aad.target_account_id,
                    aad.target_manifest_id,
                    aad.target_device_id,
                    aad.target_device_generation,
                )
                .is_some();
            if !target_device_known {
                continue;
            }

            epoch_key_grants_to_commit.push(grant);
        }

        // Step 4c: exactly one atomic commit for everything this call
        // admits.
        if !newly_admitted.is_empty()
            || !objects_to_commit.is_empty()
            || !epoch_key_grants_to_commit.is_empty()
        {
            let authorities_for_commit = resolved_authorities
                .into_iter()
                .map(|(account_id, authority)| ((room_id, account_id), authority))
                .collect::<BTreeMap<_, _>>();
            let batch = RoomScopedAdmissionBatch {
                room_id,
                operations: BoundedVec::new(newly_admitted)?,
                objects: BoundedVec::new(objects_to_commit)?,
                key_grants: BoundedVec::new(Vec::new())?,
                epoch_key_grants: BoundedVec::new(epoch_key_grants_to_commit)?,
            };
            // B1a: timed narrowly around the commit call alone -- dropped
            // explicitly right after it, rather than left to fall out at
            // this `if` block's own end, so the live-push and invalidation
            // calls below (genuinely separate costs) never count against
            // `AdmissionCommit`.
            #[cfg(test)]
            let _admission_commit_timer =
                super::metrics::Timer::start(super::metrics::Phase::AdmissionCommit);
            store.commit_room_scoped_admission(
                &batch,
                &authorities_for_commit,
                authoring::SCOPED_ROOM_WORK_LIMIT,
            )?;
            #[cfg(test)]
            drop(_admission_commit_timer);
            // ADR 0055 plan slice S11b1: live-push exactly the operations
            // this call newly admitted (never an idempotent re-admission
            // already reported above, and never a rejection) to every
            // connected sync session for this room.
            self.app.scoped_room_runtime.publish_live(
                room_id,
                registry::ScopedLiveAdmission {
                    operations: batch.operations.as_slice().to_vec(),
                    origin,
                },
            );
            // ADR 0055 plan slice S18: this is the *only* path that can
            // wake a reader for an operation admitted from a peer -- see
            // this module's own top doc and `scoped_room::mod`'s
            // `commit_one`, which does the same for a *local* write.
            // `batch.operations` (read back the same way `publish_live`
            // just did above) is exactly this call's own newly admitted
            // operations, never a re-reported duplicate or a rejection, so
            // a batch that turns out to be entirely duplicates or entirely
            // rejected publishes nothing (see the callee's own doc).
            self.publish_admission_invalidations(room_id, batch.operations.as_slice());
        }

        // Bundle each still-pending operation with its own companion
        // object (looked up from the full carried pool, never only this
        // call's own freshly supplied ones) before buffering it, exactly
        // the fix this module doc describes.
        let mut pending_entries = Vec::with_capacity(pending_operations.len());
        for operation in pending_operations {
            let pending_objects = object_for_operation(&operation, &carried_objects);
            pending_entries.push(registry::PendingScopedOperation {
                operation,
                objects: pending_objects,
            });
        }
        self.app
            .scoped_room_runtime
            .set_pending(room_id, pending_entries);

        Ok(report)
    }

    /// ADR 0055 plan slice S18: publishes the bounded, de-duplicated
    /// `StateInvalidationScope` set that [`Self::admit_batch`]'s own atomic
    /// commit -- just landed, immediately above this call -- actually
    /// changed. `newly_admitted` must be exactly that call's own genuinely
    /// new admissions (never a re-reported duplicate, never a rejection);
    /// an empty slice returns without publishing anything, so a batch that
    /// turns out to be entirely duplicates or entirely rejected stays
    /// silent.
    ///
    /// Every operation in one call shares a single `room_id` (step 1 above
    /// rejects anything naming another one), so `Space { room_id }` is
    /// included once, unconditionally. Each operation additionally names a
    /// channel through its own `scope.channel_id` exactly when it was
    /// written into a `CHANNEL_AUTHORITY` or `WRITER_LANE` scope
    /// (`authoring::channel_scope`/`writer_scope` both set it;
    /// `authoring::space_scope` never does), so reading it straight off the
    /// operation is enough -- no need for
    /// `authoring::relevant_scopes_for_operation`, whose wider,
    /// proof-derived scopes would also name a genesis scope a candidate
    /// only *depended on* for admission, not one this commit changed. This
    /// deliberately never adds `StateInvalidationScope::SpaceList`:
    /// admitting someone else's operation cannot add or remove a room from
    /// *this* local account's own Space list (the room must already be
    /// locally known for admission to reach this far), unlike this
    /// account's own `create_space`/`accept_join` in `mod.rs`. It also
    /// never adds `StateInvalidationScope::SpaceAuthority`: that scope
    /// doubles as the *legacy* room path's own authority-revision counter
    /// (see `StateInvalidationPublisher::publish`'s own
    /// `room_authority_generations` bump), which this protocol has no
    /// business advancing.
    ///
    /// Bounded and de-duplicated the same way the legacy room path already
    /// bounds a many-channel recovery event
    /// (`HubApp::publish_room_recovery_invalidations` in `lib.rs`): channel
    /// ids collapse through a `BTreeSet` first, so a catch-up admitting a
    /// hundred messages into one busy channel still names that channel
    /// once, then the deduplicated set is chunked to
    /// `MAX_STATE_INVALIDATION_SCOPES - 1` entries per publish (the one
    /// remaining slot in every chunk is the room-wide scope above). A batch
    /// that legitimately touches more channels than one event can hold
    /// therefore still publishes only a handful of events -- never the
    /// one-event-per-operation a naive per-operation publish would
    /// produce, and never a `TooManyScopes` publisher error.
    fn publish_admission_invalidations(
        &self,
        room_id: RoomId,
        newly_admitted: &[SignedRoomScopedOperation],
    ) {
        if newly_admitted.is_empty() {
            return;
        }
        // Best-effort, matching `commit_one`'s own S18 publish and every
        // other `publish_state_invalidation` caller in this crate: the
        // commit this call reports on has already landed, so a local
        // identity this device cannot resolve here (unreachable in
        // practice -- admission already needed one to resolve authorities
        // against) must never turn a successful admission into a failed
        // one.
        let Ok(local_account_id) = self.local_account_id() else {
            return;
        };
        let mut channel_ids: BTreeSet<RoomChannelId> = BTreeSet::new();
        for operation in newly_admitted {
            if let Some(channel_id) = operation.unsigned.id_body.scope.channel_id {
                channel_ids.insert(channel_id);
            }
        }
        if channel_ids.is_empty() {
            let scopes = [StateInvalidationScope::Space { room_id }];
            let _ = self
                .app
                .publish_state_invalidation(local_account_id, scopes);
            return;
        }
        const CHANNELS_PER_EVENT: usize = MAX_STATE_INVALIDATION_SCOPES - 1;
        let channel_ids: Vec<RoomChannelId> = channel_ids.into_iter().collect();
        for chunk in channel_ids.chunks(CHANNELS_PER_EVENT) {
            let mut scopes = vec![StateInvalidationScope::Space { room_id }];
            scopes.extend(chunk.iter().copied().map(|channel_id| {
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                }
            }));
            let _ = self
                .app
                .publish_state_invalidation(local_account_id, scopes);
        }
    }
}
