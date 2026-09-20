//! App-level authoring and in-process admission for the scoped protocol
//! (ADR 0055, plan slices S6 and S10): create a Space and a channel, invite
//! and accept a target, open a device's writer lane, send text and admit
//! already-signed scoped operations from another store without a network
//! session. Every authoring method here signs and admits exactly one new
//! operation locally (through `require_admit` and one
//! `hub_store::Store::commit_room_scoped_admission` call); already-signed,
//! externally sourced operations go through
//! [`ScopedRoomUseCases::import_operations`], which delegates to
//! [`ScopedRoomUseCases::admit_batch`] for the full inbound admission
//! pipeline (integrity, historical signature, direct dependencies, S3
//! authorization, one atomic commit -- see the `admission` module). Nothing
//! this module builds or admits is ever committed without first being
//! admitted.
//!
//! `authoring` holds the pure and store-read helpers every method below is
//! built from (scope/proof construction, per-scope author-chain and
//! causal-parent derivation, channel-membership enumeration); `registry`
//! holds the process-local accepted-authority cache and the bounded pending
//! buffer `admit_batch` retries against; `admission` holds the S10 inbound
//! admission pipeline itself.

mod admission;
mod authoring;
mod join;
#[cfg(test)]
mod join_tests;
mod projection;
#[cfg(test)]
mod projection_tests;
// `pub(crate)`: `HubApp` (crate root) names `registry::ScopedRoomRuntime`
// directly in its own struct definition; see that type's own doc comment.
pub(crate) mod registry;
mod session;
#[cfg(test)]
mod session_tests;
mod sync;
#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod tests;

pub use join::{
    SCOPED_JOIN_FRAME_READ_TIMEOUT, SCOPED_JOIN_FRAME_WRITE_TIMEOUT, ScopedJoinError,
    establish_and_join_scoped_session,
};
pub use projection::{
    MAX_SCOPED_MESSAGE_PAGE_MESSAGES, ScopedChannelSummary, ScopedMessageContent,
    ScopedMessageCursor, ScopedMessagePage, ScopedMessagePageRequest, ScopedMessageView,
    ScopedProjectionError, ScopedSpaceSummary,
};
pub use session::{
    EstablishedScopedSession, SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT,
    SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT, SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT,
    ScopedSessionError, ScopedSessionVisibility, scoped_session_accept, scoped_session_initiate,
};
pub use sync::{
    SCOPED_SYNC_ANTI_ENTROPY_INTERVAL, SCOPED_SYNC_BUSY_RETRY_AFTER_MS,
    SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS, ScopedSyncError, ScopedSyncHandle, spawn_scoped_sync,
};

use std::{
    collections::BTreeMap,
    sync::{Arc, PoisonError},
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::{
        ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody,
        derive_channel_object_commitment_digest, derive_room_scoped_message_id,
    },
    channel_object_grant::{ChannelObjectKeyGrant, ChannelObjectKeyGrantAad},
    channel_publication::{
        ChannelObjectPublication, ChannelPublicationKind, decode_scoped_channel_publication,
    },
    codec::encode_canonical_body,
    ids::{AccountId, IrohEndpointId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    manifest_authority::ManifestAuthorityCommitment,
    room::RoomName,
    room_channel::RoomChannelName,
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_operation::RoomOperationKind,
    room_permissions::RoomHistoryEntitlement,
    room_scope::RoomScopedWriterLaneIdBody,
    room_scoped_control::{
        RoomChannelAccessGrantedAction, RoomChannelCreatedAction, RoomChannelCreatedKind,
        RoomScopedControlAction, RoomScopedGenesisIdBody, RoomSpaceCreatedAction,
        RoomSpaceCreatedKind, RoomTargetInviteAcceptanceAction, RoomTargetInviteAction,
        default_room_target_invite_expiry, derive_room_scoped_room_id,
    },
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    room_scoped_writer::{
        RoomScopedSegmentIdBody, RoomScopedWriterActionKind, RoomScopedWriterOpenedAction,
    },
    room_target_join::{RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest},
    wire::{WireVersion, derive_encryption_key_id},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_room::{AcceptedRoomAccountAuthority, ScopedAuthorization, ScopedRejectReason};
use hub_store::{RoomScopedAdmissionBatch, RoomScopedAdmissionObject};

use crate::HubApp;

const GOVERNANCE_PAGE_SIZE: usize = 512;

/// Result of [`ScopedRoomUseCases::create_space`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSpaceCreated {
    pub room_id: RoomId,
    pub genesis_operation_id: RoomOperationId,
}

/// G15: an out-of-band invite ticket, carrying the complete signed
/// `TARGET_INVITE_CREATED` operation plus a best-effort issuer endpoint
/// hint. See [`ScopedInviteEndpointHint`] for why the hint is minimal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedInviteTicket {
    pub room_id: RoomId,
    pub invite_operation: SignedRoomScopedOperation,
    pub issuer_endpoint_hint: Option<ScopedInviteEndpointHint>,
}

/// The issuing device's stable endpoint identity only. Resolving this to a
/// live `IrohEndpointAddr` (direct addresses, relay hints) is exactly what
/// `account_room_share_link::endpoint_hints` already does for legacy room
/// links, but requires an active account network runtime; this pure,
/// no-network authoring API deliberately does not depend on one. A later
/// slice should either resolve the address before calling `invite` and
/// carry it here, or resolve this id through the network layer at delivery
/// time. Recorded as a decided gap for G15 in the S6 report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedInviteEndpointHint {
    pub iroh_endpoint_id: IrohEndpointId,
}

/// Result of [`ScopedRoomUseCases::send_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedMessageSent {
    pub message_id: RoomMessageId,
    pub operation_id: RoomOperationId,
}

/// One rejected operation from [`ScopedRoomUseCases::import_operations`].
/// `reason` narrows [`admission::ScopedAdmissionRejectReason`] down to the
/// S3 reducer's own [`ScopedRejectReason`] (see
/// [`admission::legacy_reject_reason`]); an integrity or signature failure
/// (new in S10) is reported here as [`ScopedRejectReason::InvalidPayload`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedImportRejection {
    pub operation_id: RoomOperationId,
    pub reason: ScopedRejectReason,
}

/// Outcome of one [`ScopedRoomUseCases::import_operations`] call: the
/// original S6 report shape, kept for source compatibility over
/// [`admission::ScopedAdmissionReport`].
/// `pending` names every operation (from this call or an earlier one) still
/// waiting on missing evidence or a not-yet-registered author authority; it
/// remains in the room's bounded pending buffer and is retried by the next
/// call, including a call that supplies no new operations at all.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ScopedImportReport {
    pub admitted: Vec<RoomOperationId>,
    pub rejected: Vec<ScopedImportRejection>,
    pub pending: Vec<RoomOperationId>,
}

#[derive(Debug, thiserror::Error)]
pub enum ScopedRoomError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("local account governance or manifest could not be validated")]
    AccountAuthorityUnavailable,
    #[error("scoped room {room_id:?} genesis has not been admitted locally")]
    SpaceNotFound { room_id: RoomId },
    #[error(
        "no accepted account authority is registered for room {room_id:?} account {account_id:?}"
    )]
    AuthorityUnavailable {
        room_id: RoomId,
        account_id: AccountId,
    },
    #[error(
        "room {room_id:?} channel {channel_id:?} has no channel access grant for account {account_id:?}"
    )]
    NoChannelAccess {
        room_id: RoomId,
        channel_id: RoomChannelId,
        account_id: AccountId,
    },
    #[error("scoped room lock registry is unavailable")]
    RoomLockUnavailable,
    #[error("device author sequence is exhausted for this scope")]
    AuthorSequenceExhausted,
    #[error("channel object key grant sequence is exhausted for this grantor/target device pair")]
    GrantSequenceExhausted,
    #[error("target invite expiry window overflowed")]
    InviteExpiryOverflow,
    #[error("newly authored scoped operation was not admitted: pending on {missing} dependencies")]
    Pending { missing: usize },
    #[error("newly authored scoped operation was rejected: {0}")]
    Rejected(#[from] ScopedRejectReason),
    #[error("import pending buffer for room {room_id:?} would exceed its bound")]
    PendingBufferOverflow { room_id: RoomId },
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    Manifest(#[from] hub_store::ManifestStoreError),
    #[error(transparent)]
    Admission(#[from] hub_store::RoomScopedAdmissionError),
    #[error(transparent)]
    Durable(#[from] hub_store::RoomScopedDurableStoreError),
    #[error(transparent)]
    Governance(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    RoomAccountAuthority(#[from] hub_room::RoomAccountAuthorityError),
    #[error(transparent)]
    ScopedSpace(#[from] hub_room::ScopedSpaceError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    ChannelObjectCrypto(#[from] hub_crypto::channel_object::ChannelObjectCryptoError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Frontier(#[from] hub_core::room_scope_frontier::RoomScopeFrontierError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
}

/// Scoped-room use cases (ADR 0055 plan slice S6). Construct through
/// [`HubApp::scoped_rooms`]; every accumulated registry this struct touches
/// (accepted authorities, the pending-import buffer) lives on `HubApp`
/// itself, so a fresh `ScopedRoomUseCases` value always sees the same
/// process-wide state.
pub struct ScopedRoomUseCases {
    app: Arc<HubApp>,
}

impl ScopedRoomUseCases {
    pub(crate) fn new(app: Arc<HubApp>) -> Self {
        Self { app }
    }

    /// Creates a brand-new Space: `SPACE_CREATED` as this device's first
    /// operation in the Space's own governance scope, with a fresh
    /// entropy-drawn nonce so no other account can claim the derived room
    /// id (G1/owner decision 13). Default member permissions are view plus
    /// send (G5); the owner itself holds every assignable bit
    /// (`ScopedSpaceState::permission_of`), not a mask stored here.
    pub fn create_space(
        &self,
        device: &DeviceKeyBundle,
        name: &str,
        now_ms: u64,
    ) -> Result<ScopedSpaceCreated, ScopedRoomError> {
        let mut entropy = OsEntropy;
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?;
        let account_id = identity.account_id();

        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let genesis = RoomScopedGenesisIdBody {
            version: WireVersion::new(),
            creator_account_id: account_id,
            creator_device_id: device.device_id(),
            creator_device_generation: device.generation(),
            nonce,
        };
        let room_id = derive_room_scoped_room_id(&genesis)?;

        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let manifest_id = local_authority.current_manifest().manifest_id;

        let action = RoomSpaceCreatedAction {
            version: WireVersion::new(),
            kind: RoomSpaceCreatedKind::GENESIS,
            genesis,
            name: RoomName::new(name.to_string())?,
            default_member_permissions: authoring::DEFAULT_MEMBER_PERMISSIONS,
        };
        let control = RoomScopedControlAction::space_created(&action)?;
        let scope = authoring::space_scope(room_id);
        let authority = authoring::space_authority(room_id)?;
        let id_body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq: 1,
            previous_operation_id: None,
            causal_parents: BoundedVec::new(Vec::new())?,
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

        let state = authoring::fetch_state(self.app.store(), room_id, &[scope])?;
        require_admit(&state, &signed)?;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_one(room_id, signed, Vec::new(), Vec::new(), &authorities)?;

        Ok(ScopedSpaceCreated {
            room_id,
            genesis_operation_id: operation_id,
        })
    }

    /// Creates a channel (`CHANNEL_CREATED`), then issues the owner's own
    /// `CHANNEL_ACCESS_GRANTED` self-grant naming the Space genesis as the
    /// owner's membership incarnation (G4). Fails with
    /// `ScopedRejectReason::ChannelCreatePermissionDenied` (surfaced as
    /// [`ScopedRoomError::Rejected`]) if the caller's account does not hold
    /// `manage_channels` in the folded Space state -- in particular, for any
    /// non-owner account under this slice's default permissions.
    pub fn create_channel(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        name: &str,
        now_ms: u64,
    ) -> Result<RoomChannelId, ScopedRoomError> {
        let (channel_id, account_id, genesis_operation_id) = {
            let owner = self.room_owner(room_id)?;
            let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

            let local_authority = self.local_account_authority(room_id)?;
            let account_id = local_authority.account_id();
            let manifest_id = local_authority.current_manifest().manifest_id;
            let store = self.app.store();

            let space_scope = authoring::space_scope(room_id);
            let space_state = authoring::fetch_state(store, room_id, &[space_scope])?;
            let genesis_operation_id = space_state
                .genesis_operation_id()
                .ok_or(ScopedRoomError::SpaceNotFound { room_id })?;

            let mut entropy = OsEntropy;
            let mut nonce = [0_u8; 32];
            entropy.fill(&mut nonce)?;
            let channel_body = RoomChannelIdBody {
                version: WireVersion::new(),
                room_id,
                nonce,
            };
            let channel_id = derive_room_channel_id(&channel_body)?;

            let action = RoomChannelCreatedAction {
                version: WireVersion::new(),
                kind: RoomChannelCreatedKind::GENESIS,
                channel: channel_body,
                name: RoomChannelName::new(name.to_string())?,
            };
            let control = RoomScopedControlAction::channel_created(&action)?;
            let channel_scope = authoring::channel_scope(room_id, channel_id);
            // The channel's founding operation carries no channel proof yet
            // (`decode_room_scoped_control_action` rejects one), so it reuses
            // the same authority shape as a Space-governance action.
            let authority = authoring::space_authority(room_id)?;
            let id_body = RoomScopedOperationIdBody {
                version: WireVersion::new(),
                scope: channel_scope,
                author_account_id: account_id,
                author_device_id: device.device_id(),
                author_device_generation: device.generation(),
                author_manifest_id: manifest_id,
                author_seq: 1,
                previous_operation_id: None,
                causal_parents: BoundedVec::new(Vec::new())?,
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
            require_admit(&space_state, &signed)?;

            let mut authorities = BTreeMap::new();
            authorities.insert((room_id, account_id), local_authority);
            self.commit_one(room_id, signed, Vec::new(), Vec::new(), &authorities)?;

            (channel_id, account_id, genesis_operation_id)
        };

        self.grant_channel_access(
            device,
            room_id,
            channel_id,
            account_id,
            genesis_operation_id,
            now_ms,
        )?;
        Ok(channel_id)
    }

    /// Issues one `CHANNEL_ACCESS_GRANTED` for `subject_account_id`, naming
    /// `subject_membership_operation_id` as their exact Space membership
    /// incarnation (the Space genesis operation for the owner's own
    /// self-grant, or the subject's `TARGET_INVITE_ACCEPTED` operation for
    /// any other member). Callable directly (not only through
    /// `create_channel`'s internal self-grant) so the owner's app can grant
    /// a newly accepted member access after importing their acceptance.
    pub fn grant_channel_access(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        subject_account_id: AccountId,
        subject_membership_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(store, room_id, &[space, channel])?;

        let (author_seq, previous) = authoring::next_author_step(
            store,
            channel,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, channel, previous)?;

        let action = RoomChannelAccessGrantedAction {
            version: WireVersion::new(),
            subject_account_id,
            subject_membership_operation_id,
            history: RoomHistoryEntitlement::ALL_RETAINED,
        };
        let control = RoomScopedControlAction::channel_access_granted(&action)?;
        let authority = authoring::channel_grant_authority(room_id, channel_id)?;
        let id_body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: channel,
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
        self.commit_one(room_id, signed, Vec::new(), Vec::new(), &authorities)?;

        Ok(operation_id)
    }

    /// Issues `TARGET_INVITE_CREATED` for `target_account_id` and returns an
    /// out-of-band ticket carrying it (G15).
    pub fn invite(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        target_account_id: AccountId,
        now_ms: u64,
    ) -> Result<ScopedInviteTicket, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?;
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let state = authoring::fetch_state(store, room_id, &[space])?;
        let (author_seq, previous) = authoring::next_author_step(
            store,
            space,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, space, previous)?;

        let mut entropy = OsEntropy;
        let mut invite_nonce = [0_u8; 32];
        entropy.fill(&mut invite_nonce)?;
        let expires_at_ms = default_room_target_invite_expiry(now_ms)
            .ok_or(ScopedRoomError::InviteExpiryOverflow)?;
        let action = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id,
            invite_nonce,
            expires_at_ms,
        };
        let control = RoomScopedControlAction::target_invite_created(&action)?;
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
        self.commit_one(
            room_id,
            signed.clone(),
            Vec::new(),
            Vec::new(),
            &authorities,
        )?;

        Ok(ScopedInviteTicket {
            room_id,
            invite_operation: signed,
            issuer_endpoint_hint: Some(ScopedInviteEndpointHint {
                iroh_endpoint_id: identity.iroh_endpoint_id(),
            }),
        })
    }

    /// Signs a `SignedRoomTargetJoinRequest` naming `ticket`'s invite. Not
    /// itself admitted anywhere: it travels inline inside the
    /// `TARGET_INVITE_ACCEPTED` operation [`Self::accept_join`] produces
    /// (G3), so every replica can verify the join without a side channel.
    pub fn request_join(
        &self,
        device: &DeviceKeyBundle,
        ticket: &ScopedInviteTicket,
        now_ms: u64,
    ) -> Result<SignedRoomTargetJoinRequest, ScopedRoomError> {
        let local_authority = self.local_account_authority(ticket.room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;

        let mut entropy = OsEntropy;
        let mut request_nonce = [0_u8; 32];
        entropy.fill(&mut request_nonce)?;
        let unsigned = RoomTargetJoinRequestUnsigned {
            version: WireVersion::new(),
            room_id: ticket.room_id,
            invite_operation_id: ticket.invite_operation.unsigned.operation_id,
            requester_account_id: account_id,
            requester_device_id: device.device_id(),
            requester_device_generation: device.generation(),
            requester_manifest_id: manifest_id,
            request_nonce,
            requested_at_ms: now_ms,
        };
        Ok(device.sign_room_target_join_request(unsigned)?)
    }

    /// Produces and admits the invited account's own `TARGET_INVITE_ACCEPTED`
    /// operation, carrying `request` inline (G3). The invitee's store must
    /// already have admitted `ticket.invite_operation` (typically through
    /// [`Self::import_operations`]) or this returns
    /// [`ScopedRoomError::Pending`].
    pub fn accept_join(
        &self,
        device: &DeviceKeyBundle,
        ticket: &ScopedInviteTicket,
        request: SignedRoomTargetJoinRequest,
        now_ms: u64,
    ) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
        let room_id = ticket.room_id;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let state = authoring::fetch_state(store, room_id, &[space])?;
        let (author_seq, previous) = authoring::next_author_step(
            store,
            space,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, space, previous)?;

        let action = RoomTargetInviteAcceptanceAction {
            version: WireVersion::new(),
            invite_operation_id: ticket.invite_operation.unsigned.operation_id,
            target_account_id: account_id,
            request,
        };
        let control = RoomScopedControlAction::target_invite_accepted(&action)?;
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
        self.commit_one(
            room_id,
            signed.clone(),
            Vec::new(),
            Vec::new(),
            &authorities,
        )?;

        Ok(signed)
    }

    /// Builds and signs the invited account's own `TARGET_INVITE_ACCEPTED`
    /// operation from `ticket` and `request` (G3/owner decision 16: the
    /// invited account authors its own acceptance), without reading or
    /// mutating any local scoped-room state and without committing
    /// anything. Unlike [`Self::accept_join`], this never calls
    /// `require_admit`: this is the S11b2 join exchange's own builder for a
    /// first-time joiner, who has no local Space state yet to authorize
    /// against -- this operation's own admission is entirely the issuer's
    /// responsibility (`admit_batch`, over the wire), and this device's own
    /// copy is admitted later, the same way any other catch-up history is,
    /// once the ordinary sync loop delivers it back.
    ///
    /// `author_seq` is fixed at `1` with no predecessor or causal parents:
    /// this is necessarily this device's first operation in the Space's
    /// governance scope (a device with any earlier local history there
    /// would already be a member and would not need to join). The S3
    /// reducer's own admission of a target-invite acceptance
    /// (`hub_room::scoped_space::authorize_target_invite_accepted`) depends
    /// only on the action's explicit `invite_operation_id` field, never on
    /// `causal_parents`, so omitting them here does not weaken admission --
    /// recorded as a decided S11b2 protocol rule in that slice's report.
    pub fn sign_target_invite_acceptance(
        &self,
        device: &DeviceKeyBundle,
        ticket: &ScopedInviteTicket,
        request: SignedRoomTargetJoinRequest,
        now_ms: u64,
    ) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
        let room_id = ticket.room_id;
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;

        let action = RoomTargetInviteAcceptanceAction {
            version: WireVersion::new(),
            invite_operation_id: ticket.invite_operation.unsigned.operation_id,
            target_account_id: account_id,
            request,
        };
        let control = RoomScopedControlAction::target_invite_accepted(&action)?;
        let id_body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: authoring::space_scope(room_id),
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq: 1,
            previous_operation_id: None,
            causal_parents: BoundedVec::new(Vec::new())?,
            authority: authoring::space_authority(room_id)?,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(encode_canonical_body(&control)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        Ok(
            device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: WireVersion::new(),
                operation_id,
                id_body,
            })?,
        )
    }

    /// Re-seals every retained message in `channel_id` that this device can
    /// itself already decrypt to `new_member_account_id`'s own current
    /// devices, so a member who just received a fresh
    /// `CHANNEL_ACCESS_GRANTED` (`new_member_grant_operation_id`, this
    /// channel's exact incarnation of their access) can read the channel's
    /// existing history and not only messages sent from now on (ADR 0055
    /// gap G10: "the channel-access issuer regrants retained history").
    /// Called by the S11b2 join exchange's issuer side right after
    /// [`Self::grant_channel_access`] admits a new member.
    ///
    /// A message this device cannot itself open yet (its own key grant, or
    /// the original grantor's manifest, is not available locally) is
    /// silently skipped rather than failing the whole join -- the new
    /// member simply sees that one message as key-pending, exactly as this
    /// device itself would. This device becomes the new grant's own
    /// `grantor` (it is the one signing the fresh seal), not the message's
    /// original author, matching gap G10's own framing of this as the
    /// *issuer's* responsibility.
    pub fn regrant_channel_history(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        new_member_account_id: AccountId,
        new_member_grant_operation_id: RoomOperationId,
    ) -> Result<(), ScopedRoomError> {
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(store, room_id, &[space, channel])?;

        let new_member_authority = self.resolve_authority(room_id, new_member_account_id)?;
        let new_member_manifest_id = new_member_authority.current_manifest().manifest_id;

        let mut entropy = OsEntropy;
        let mut new_grants = Vec::new();
        for author_account_id in authoring::channel_member_accounts(store, room_id, channel_id)? {
            let Some(grant_id) = state.channel_access_grant(channel_id, author_account_id) else {
                continue;
            };
            let writer = authoring::writer_scope(room_id, channel_id, author_account_id, grant_id);
            for operation in authoring::fetch_scope_operations(store, writer)? {
                if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
                    continue;
                }
                let Ok(publication) = decode_scoped_channel_publication(&operation) else {
                    continue;
                };
                let Ok(object_id) =
                    derive_channel_object_commitment_digest(&publication.commitment)
                else {
                    continue;
                };
                let Some(existing_grant) =
                    store.room_scoped_key_grant(object_id, device.device_id())?
                else {
                    // This device cannot itself decrypt this message yet; it
                    // has nothing to regrant.
                    continue;
                };
                let grantor_aad = existing_grant.unsigned.aad;
                let Ok(grantor_authority) =
                    self.resolve_authority(room_id, grantor_aad.grantor_account_id)
                else {
                    continue;
                };
                let Some(grantor_device) = grantor_authority
                    .current_manifest()
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .find(|entry| {
                        entry.device_id == grantor_aad.grantor_device_id
                            && entry.device_generation == grantor_aad.grantor_device_generation
                    })
                else {
                    continue;
                };
                let Ok(content_key) = hub_crypto::open_channel_object_key_grant(
                    device,
                    grantor_device.signing_public_key,
                    &existing_grant,
                ) else {
                    continue;
                };

                for entry in new_member_authority
                    .current_manifest()
                    .id_body
                    .active_devices
                    .as_slice()
                {
                    let grant_sequence = store
                        .room_scoped_key_grant_sequence(device.device_id(), entry.device_id)?
                        .unwrap_or(0)
                        .checked_add(1)
                        .ok_or(ScopedRoomError::GrantSequenceExhausted)?;
                    let aad = ChannelObjectKeyGrantAad {
                        version: WireVersion::new(),
                        object_commitment_digest: object_id,
                        origin_publication_operation_id: operation.unsigned.operation_id,
                        reference_publication_operation_id: operation.unsigned.operation_id,
                        grantor_account_id: account_id,
                        grantor_device_id: device.device_id(),
                        grantor_device_generation: device.generation(),
                        grantor_manifest_id: manifest_id,
                        target_account_id: new_member_account_id,
                        target_device_id: entry.device_id,
                        target_device_generation: entry.device_generation,
                        target_manifest_id: new_member_manifest_id,
                        target_encryption_key_id: derive_encryption_key_id(
                            &entry.encryption_public_key,
                        ),
                        recipient_access_grant_operation_id: new_member_grant_operation_id,
                        grant_sequence,
                    };
                    let grant = hub_crypto::seal_channel_object_key_grant(
                        device,
                        entry.encryption_public_key,
                        aad,
                        &content_key,
                        &mut entropy,
                    )?;
                    new_grants.push(grant);
                }
            }
        }

        if new_grants.is_empty() {
            return Ok(());
        }
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let batch = RoomScopedAdmissionBatch {
            room_id,
            operations: BoundedVec::new(Vec::new())?,
            objects: BoundedVec::new(Vec::new())?,
            key_grants: BoundedVec::new(new_grants)?,
        };
        self.app.store().commit_room_scoped_admission(
            &batch,
            &BTreeMap::new(),
            authoring::SCOPED_ROOM_WORK_LIMIT,
        )?;
        Ok(())
    }

    /// Opens this device's writer lane for `channel_id`
    /// (`WRITER_LANE_CONTROL` OPENED) under the caller's own current channel
    /// access grant. Idempotent: a lane this device has already opened is
    /// reported as success rather than
    /// `ScopedRejectReason::WriterLaneAlreadyOpened`, matching the "ensure"
    /// naming.
    pub fn ensure_writer_lane(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let context_state = authoring::fetch_state(store, room_id, &[space, channel])?;
        let grant_id = context_state
            .channel_access_grant(channel_id, account_id)
            .ok_or(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            })?;

        let writer = authoring::writer_scope(room_id, channel_id, account_id, grant_id);
        let full_state = authoring::fetch_state(store, room_id, &[space, channel, writer])?;

        let (author_seq, previous) = authoring::next_author_step(
            store,
            writer,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, writer, previous)?;

        let mut entropy = OsEntropy;
        let mut branch_nonce = [0_u8; 32];
        entropy.fill(&mut branch_nonce)?;
        let lane = RoomScopedWriterLaneIdBody {
            version: WireVersion::new(),
            scope: writer,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let segment = RoomScopedSegmentIdBody {
            version: WireVersion::new(),
            writer_lane: lane,
            segment_sequence: 1,
            predecessor_segment_ids: BoundedVec::new(Vec::new())?,
            branch_nonce,
        };
        let action = RoomScopedWriterOpenedAction {
            version: WireVersion::new(),
            kind: RoomScopedWriterActionKind::OPENED,
            next_segment: segment,
        };
        let authority = authoring::writer_authority(room_id, channel_id, grant_id)?;
        let id_body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: writer,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::WRITER_LANE_CONTROL,
            operation_body: BoundedBytes::new(encode_canonical_body(&action)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?;

        match hub_room::authorize_scoped_operation(&full_state, &signed) {
            ScopedAuthorization::Admit => {}
            ScopedAuthorization::Reject(ScopedRejectReason::WriterLaneAlreadyOpened) => {
                return Ok(());
            }
            ScopedAuthorization::Pending { missing } => {
                return Err(ScopedRoomError::Pending {
                    missing: missing.len(),
                });
            }
            ScopedAuthorization::Reject(reason) => return Err(ScopedRoomError::Rejected(reason)),
        }

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_one(room_id, signed, Vec::new(), Vec::new(), &authorities)?;
        Ok(())
    }

    /// Encrypts `text` as one channel object (S2, at most 16 KiB), authors
    /// the `MESSAGE` operation carrying its `MESSAGE_CREATED` publication in
    /// the author's writer lane, and seals the content key to every active
    /// device of every account currently holding channel access (G10). A
    /// member whose accepted account authority is not registered (see
    /// [`Self::register_account_authority`]) makes this call fail rather
    /// than silently omit their devices.
    pub fn send_text(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let context_state = authoring::fetch_state(store, room_id, &[space, channel])?;
        let grant_id = context_state
            .channel_access_grant(channel_id, account_id)
            .ok_or(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            })?;

        let writer = authoring::writer_scope(room_id, channel_id, account_id, grant_id);
        let full_state = authoring::fetch_state(store, room_id, &[space, channel, writer])?;

        let (author_seq, previous) = authoring::next_author_step(
            store,
            writer,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, writer, previous)?;

        let mut entropy = OsEntropy;
        let mut message_nonce = [0_u8; 32];
        entropy.fill(&mut message_nonce)?;
        let mut object_nonce = [0_u8; 32];
        entropy.fill(&mut object_nonce)?;
        let message_id_body = RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id,
            channel_id,
            author_account_id: account_id,
            nonce: message_nonce,
        };
        let message_id = derive_room_scoped_message_id(&message_id_body)?;
        let object_identity = ChannelObjectIdentity {
            version: WireVersion::new(),
            scope: writer,
            kind: ChannelObjectKind::MESSAGE_REVISION,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            object_nonce,
            message: Some(message_id_body),
        };
        let encrypted =
            hub_crypto::encrypt_channel_object(&object_identity, text.as_bytes(), &mut entropy)?;

        let publication = ChannelObjectPublication {
            version: WireVersion::new(),
            kind: ChannelPublicationKind::MESSAGE_CREATED,
            commitment: encrypted.commitment.clone(),
            original_create_operation_id: None,
        };
        let authority = authoring::writer_authority(room_id, channel_id, grant_id)?;
        let id_body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: writer,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::MESSAGE,
            operation_body: BoundedBytes::new(encode_canonical_body(&publication)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?;
        require_admit(&full_state, &signed)?;

        let object_commitment_digest =
            derive_channel_object_commitment_digest(&encrypted.commitment)?;
        let members = authoring::channel_member_accounts(store, room_id, channel_id)?;
        let mut key_grants = Vec::new();
        for member_account_id in members {
            let Some(recipient_access_grant_operation_id) =
                full_state.channel_access_grant(channel_id, member_account_id)
            else {
                continue;
            };
            let member_authority = self.resolve_authority(room_id, member_account_id)?;
            let member_manifest_id = member_authority.current_manifest().manifest_id;
            for entry in member_authority
                .current_manifest()
                .id_body
                .active_devices
                .as_slice()
            {
                // G10: strictly increasing per (grantor device, target
                // device) pair regardless of clock (S10): read the durable
                // high-water this store's own admission commit already
                // maintains (S4's `ROOM_SCOPED_ADMISSION_GRANT_SEQUENCE`)
                // rather than trusting `now_ms` to keep increasing across
                // authoring calls.
                let grant_sequence = store
                    .room_scoped_key_grant_sequence(device.device_id(), entry.device_id)?
                    .unwrap_or(0)
                    .checked_add(1)
                    .ok_or(ScopedRoomError::GrantSequenceExhausted)?;
                let aad = ChannelObjectKeyGrantAad {
                    version: WireVersion::new(),
                    object_commitment_digest,
                    origin_publication_operation_id: operation_id,
                    reference_publication_operation_id: operation_id,
                    grantor_account_id: account_id,
                    grantor_device_id: device.device_id(),
                    grantor_device_generation: device.generation(),
                    grantor_manifest_id: manifest_id,
                    target_account_id: member_account_id,
                    target_device_id: entry.device_id,
                    target_device_generation: entry.device_generation,
                    target_manifest_id: member_manifest_id,
                    target_encryption_key_id: derive_encryption_key_id(
                        &entry.encryption_public_key,
                    ),
                    recipient_access_grant_operation_id,
                    grant_sequence,
                };
                let grant = hub_crypto::seal_channel_object_key_grant(
                    device,
                    entry.encryption_public_key,
                    aad,
                    encrypted.content_key(),
                    &mut entropy,
                )?;
                key_grants.push(grant);
            }
        }

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        let object = RoomScopedAdmissionObject {
            commitment: encrypted.commitment.clone(),
            ciphertext: encrypted.ciphertext.clone(),
        };
        self.commit_one(room_id, signed, vec![object], key_grants, &authorities)?;

        Ok(ScopedMessageSent {
            message_id,
            operation_id,
        })
    }

    /// Registers an accepted account authority (governance closure plus
    /// current manifest) another account has already assembled, so this
    /// store can admit that account's operations and resolve its current
    /// devices for key-grant recipients. Substitutes, for this slice, the
    /// still-deferred G11 authority exchange (S8-S11); see the module and
    /// [`registry`] docs.
    pub fn register_account_authority(&self, authority: AcceptedRoomAccountAuthority) {
        self.app.scoped_room_runtime.register(authority);
    }

    /// This process's own accepted account authority for `room_id`, freshly
    /// assembled from its complete local governance and current manifest.
    /// Exposed so a peer app (in this slice's tests, another `HubApp`
    /// instance) can obtain it and pass it to the peer's own
    /// `register_account_authority`.
    pub fn local_account_authority(
        &self,
        room_id: RoomId,
    ) -> Result<AcceptedRoomAccountAuthority, ScopedRoomError> {
        let store = self.app.store();
        let identity = store
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?;
        let account_id = identity.account_id();
        let repository = store.governance();
        let first = repository.load_page(account_id, None, GOVERNANCE_PAGE_SIZE)?;
        let frontier = first.frontier.clone();
        let mut operations = first.operations;
        let mut cursor = first.next_operation_id;
        while let Some(after) = cursor {
            let page = repository.load_continuation_page(
                account_id,
                after,
                &frontier,
                GOVERNANCE_PAGE_SIZE,
            )?;
            operations.extend(page.operations);
            cursor = page.next_operation_id;
        }
        let governance = hub_viewbase::validate_complete_governance(account_id, &operations)
            .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        let manifest = governance
            .reduction()
            .manifest
            .clone()
            .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        let commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &operations)
                .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        Ok(AcceptedRoomAccountAuthority::new(
            room_id,
            account_id,
            commitment,
            operations,
            Vec::new(),
        )?)
    }

    /// Moves already-signed scoped operations (plus any channel objects and
    /// detached key grants they need) into this store, delegating the full
    /// inbound admission pipeline (ADR 0055 plan slice S10: integrity,
    /// historical signature, direct dependencies, S3 authorization, one
    /// atomic commit) to [`Self::admit_batch`]. `Pending` operations
    /// (missing evidence, or an unregistered author authority) join the
    /// room's bounded pending buffer and are retried on this and every
    /// later call, including one supplying no new operations; `Reject`ed
    /// operations are dropped permanently and reported.
    ///
    /// This method's return type is the original, narrower S6 report shape,
    /// kept for source compatibility: `pending` names only the still-waiting
    /// operation IDs, and every rejection is narrowed to a
    /// [`hub_room::ScopedRejectReason`] (see
    /// [`admission::legacy_reject_reason`]). A caller that needs the exact
    /// pending reason (unknown authority vs. a named missing reference) or
    /// the exact rejection stage (integrity vs. signature vs. S3
    /// authorization) should call [`Self::admit_batch`] directly.
    pub fn import_operations(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        key_grants: Vec<ChannelObjectKeyGrant>,
    ) -> Result<ScopedImportReport, ScopedRoomError> {
        let report = self.admit_batch(room_id, operations, objects, key_grants)?;
        Ok(ScopedImportReport {
            admitted: report.admitted,
            pending: report
                .pending
                .into_iter()
                .map(|pending| pending.operation_id)
                .collect(),
            rejected: report
                .rejected
                .into_iter()
                .map(|rejection| ScopedImportRejection {
                    operation_id: rejection.operation_id,
                    reason: admission::legacy_reject_reason(&rejection.reason),
                })
                .collect(),
        })
    }

    /// Resolves `account_id`'s accepted authority for `room_id`: freshly for
    /// the local account; else durably, from the peer-governance/manifest
    /// stores a completed S11a session handshake persists (see
    /// [`Self::persist_peer_account_authority`]); else, only as a fallback
    /// for tests and any caller that has not gone through a real handshake,
    /// from the process-local registered cache (see
    /// [`Self::register_account_authority`]). A restart never loses a
    /// durably persisted peer authority, because the first two paths read
    /// straight from the durable store; the registry cache is process-local
    /// and does not survive one.
    fn resolve_authority(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<AcceptedRoomAccountAuthority, ScopedRoomError> {
        let local_account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?
            .account_id();
        if account_id == local_account_id {
            return self.local_account_authority(room_id);
        }
        if let Some(authority) =
            self.durable_peer_account_authority(room_id, local_account_id, account_id)?
        {
            return Ok(authority);
        }
        self.app
            .scoped_room_runtime
            .rebuild(room_id, account_id)?
            .ok_or(ScopedRoomError::AuthorityUnavailable {
                room_id,
                account_id,
            })
    }

    /// Reassembles `peer_account_id`'s accepted authority for `room_id` from
    /// the durable peer-governance closure and trusted manifest rows a prior
    /// [`Self::persist_peer_account_authority`] call wrote, the same way
    /// [`Self::local_account_authority`] reassembles the local account's own
    /// authority from durable governance. Returns `Ok(None)` when no durable
    /// peer-governance snapshot exists yet for this pair, so the caller can
    /// fall back to the process-local registry.
    fn durable_peer_account_authority(
        &self,
        room_id: RoomId,
        local_account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<Option<AcceptedRoomAccountAuthority>, ScopedRoomError> {
        let store = self.app.store();
        let Some(snapshot) = store
            .peer_governance()
            .snapshot(local_account_id, peer_account_id)?
        else {
            return Ok(None);
        };
        let governance =
            hub_viewbase::validate_complete_governance(peer_account_id, &snapshot.operations)
                .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        let manifest = governance
            .reduction()
            .manifest
            .clone()
            .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &manifest,
            &snapshot.operations,
        )
        .map_err(|_| ScopedRoomError::AccountAuthorityUnavailable)?;
        let mut historical_manifests = Vec::new();
        let mut cursor = None;
        loop {
            let page = store.manifests().list_trusted_page(
                peer_account_id,
                cursor,
                hub_store::MAX_MANIFEST_PAGE_RECORDS,
            )?;
            for candidate in page.manifests {
                if candidate.manifest_id != manifest.manifest_id {
                    historical_manifests.push(candidate);
                }
            }
            cursor = page.next_manifest_id;
            if cursor.is_none() {
                break;
            }
        }
        Ok(Some(AcceptedRoomAccountAuthority::new(
            room_id,
            peer_account_id,
            commitment,
            snapshot.operations,
            historical_manifests,
        )?))
    }

    /// Persists a peer's validated [`AcceptedRoomAccountAuthority`] (from a
    /// completed S11a session handshake, `session::scoped_session_initiate`/
    /// `scoped_session_accept`) into the same durable stores contact and
    /// friendship code already uses for another account's governance: the
    /// peer-governance closure (`Store::peer_governance`) and every manifest
    /// the accepted authority's own `ManifestCatalog` validated -- current
    /// plus retained historical -- as trusted rows (`Store::manifests`).
    /// [`Self::resolve_authority`] reads this same durable state back, so a
    /// process restart does not lose a previously exchanged peer authority.
    pub(super) fn persist_peer_account_authority(
        &self,
        authority: &AcceptedRoomAccountAuthority,
    ) -> Result<(), ScopedRoomError> {
        let store = self.app.store();
        let local_account_id = store
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?
            .account_id();
        store.peer_governance().merge_verified_closure(
            local_account_id,
            authority.account_id(),
            authority.governance_envelopes(),
        )?;
        let catalog = authority.manifests();
        let manifest_ids = std::iter::once(authority.current_manifest().manifest_id).chain(
            authority
                .historical_manifests()
                .iter()
                .map(|manifest| manifest.manifest_id),
        );
        for manifest_id in manifest_ids {
            let validated = catalog
                .validated_manifest(manifest_id)
                .ok_or(ScopedRoomError::AccountAuthorityUnavailable)?;
            store.manifests().put_trusted(&validated)?;
        }
        Ok(())
    }

    fn room_owner(&self, room_id: RoomId) -> Result<Arc<std::sync::Mutex<()>>, ScopedRoomError> {
        self.app
            .room_owners
            .owner(room_id)
            .map_err(|_| ScopedRoomError::RoomLockUnavailable)
    }

    fn commit_one(
        &self,
        room_id: RoomId,
        operation: SignedRoomScopedOperation,
        objects: Vec<RoomScopedAdmissionObject>,
        key_grants: Vec<ChannelObjectKeyGrant>,
        authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
    ) -> Result<(), ScopedRoomError> {
        let batch = RoomScopedAdmissionBatch {
            room_id,
            operations: BoundedVec::new(vec![operation])?,
            objects: BoundedVec::new(objects)?,
            key_grants: BoundedVec::new(key_grants)?,
        };
        self.app.store().commit_room_scoped_admission(
            &batch,
            authorities,
            authoring::SCOPED_ROOM_WORK_LIMIT,
        )?;
        // ADR 0055 plan slice S11b1: fan the freshly committed operation out
        // to every connected sync session live, so it need not wait for the
        // next anti-entropy tick. `batch` is only ever borrowed above, so its
        // own operation list is still available to publish from here.
        self.app.scoped_room_runtime.publish_live(
            room_id,
            registry::ScopedLiveAdmission {
                operations: batch.operations.as_slice().to_vec(),
            },
        );
        Ok(())
    }
}

fn require_admit(
    state: &hub_room::ScopedSpaceState,
    operation: &SignedRoomScopedOperation,
) -> Result<(), ScopedRoomError> {
    match hub_room::authorize_scoped_operation(state, operation) {
        ScopedAuthorization::Admit => Ok(()),
        ScopedAuthorization::Pending { missing } => Err(ScopedRoomError::Pending {
            missing: missing.len(),
        }),
        ScopedAuthorization::Reject(reason) => Err(ScopedRoomError::Rejected(reason)),
    }
}
