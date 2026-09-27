use hub_core::{
    bounded::LimitError,
    codec::{CanonicalWireError, encode_canonical_body},
    governance::{DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id},
    ids::{AccountId, FriendRequestId, OperationId, RelationshipEventId},
    relationship_policy::{
        ContactBlocked, ContactUnblocked, PrivateOperationParents, PrivateRelationshipParents,
        PrivateRelationshipPolicyBody, PrivateRelationshipPolicyPayload, RequestIgnored,
    },
    wire::{ContactState, DeviceOperationKind, PrivateRelationshipPolicyCode, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle};
use hub_store::{SourceHead, SourceSelector, SourceStoreError, StoreError};

use crate::{
    HubApp, RebuildAccountViewError, RelationshipCloseIntent, RelationshipDeliveryKey,
    sync::{
        AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, PublicationError,
    },
};

const MAX_SOURCE_HEAD_RETRIES: usize = 4;

pub struct FriendPrivateDecisionAuthoring<'app> {
    app: &'app HubApp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendPrivateDecisionKind {
    Ignored,
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendPrivateDecisionWrite {
    Inserted,
    AlreadyApplied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendPrivateDecisionOutcome {
    pub peer_account: AccountId,
    pub operation_id: OperationId,
    pub kind: FriendPrivateDecisionKind,
    pub write: FriendPrivateDecisionWrite,
}

/// What [`FriendPrivateDecisionAuthoring::unblock`] wrote (plan slice S40b):
/// the unblock's own operation, which names the block it lifts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendUnblockOutcome {
    pub peer_account: AccountId,
    pub operation_id: OperationId,
    pub blocked_operation_id: OperationId,
}

#[derive(Clone, Copy)]
struct DecisionContext {
    peer_account: AccountId,
    request_id: FriendRequestId,
    requested_event_id: RelationshipEventId,
    existing_policy: Option<OperationId>,
    state: ContactState,
}

impl<'app> FriendPrivateDecisionAuthoring<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    pub fn ignore(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        request_id: FriendRequestId,
        created_at_ms: u64,
    ) -> Result<FriendPrivateDecisionOutcome, FriendPrivateDecisionError> {
        self.apply(
            device,
            peer_account,
            Some(request_id),
            FriendPrivateDecisionKind::Ignored,
            created_at_ms,
        )
    }

    pub fn block(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        created_at_ms: u64,
    ) -> Result<FriendPrivateDecisionOutcome, FriendPrivateDecisionError> {
        self.apply(
            device,
            peer_account,
            None,
            FriendPrivateDecisionKind::Blocked,
            created_at_ms,
        )
    }

    /// Plan slice S40b: lifts the local account's block of `peer_account`,
    /// durably, as `device`, the way [`Self::block`] wrote it: a signed
    /// private policy naming the block, published into the account core.
    /// Like Discord, unblocking restores no friendship: the block closed every
    /// request it saw (the contact reducer's rule), so the peer then has no
    /// contact here and either side may send a new request. Every surface
    /// reading the blocks hears of it -- Space sessions, the blocked-author
    /// flag, voice, presence and typing -- through the account's state
    /// invalidation. Refused with [`FriendPrivateDecisionError::NotBlocked`]
    /// when the contact is not blocked.
    pub fn unblock(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        created_at_ms: u64,
    ) -> Result<FriendUnblockOutcome, FriendPrivateDecisionError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?;
        if identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
        {
            return Err(FriendPrivateDecisionError::LocalDeviceMismatch);
        }
        let account_id = identity.account_id();
        for _ in 0..MAX_SOURCE_HEAD_RETRIES {
            let checkpoint = self.app.rebuild_account_view(account_id)?;
            let manifest = &checkpoint.snapshot.id_body.manifest;
            validate_device(manifest, device)?;
            let blocked_operation_id = existing_block(&checkpoint, peer_account)?
                .ok_or(FriendPrivateDecisionError::NotBlocked)?;
            let descriptor = AccountDocumentDescriptor::account_core(account_id)?;
            let selector = SourceSelector {
                account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
            };
            let expected_head = self.app.store().local_sources().head(selector)?;
            let payload = PrivateRelationshipPolicyPayload {
                version: WireVersion::new(),
                policy_kind: PrivateRelationshipPolicyCode::UNBLOCK,
                operation_parents: PrivateOperationParents::new(vec![blocked_operation_id])?,
                relationship_parents: PrivateRelationshipParents::new(Vec::new())?,
                body: PrivateRelationshipPolicyBody::new(encode_canonical_body(
                    &ContactUnblocked {
                        version: WireVersion::new(),
                        peer_account,
                        blocked_operation_id,
                    },
                )?)?,
            };
            let operation = sign_policy_operation(
                device,
                manifest.manifest_id,
                &descriptor,
                expected_head,
                &payload,
                created_at_ms,
            )?;
            let local = device.prove_locally_authored(&operation)?;
            match self.app.local_documents().publish_at_governance_frontier(
                &local,
                expected_head,
                manifest.id_body.governance_heads.as_slice(),
                descriptor,
                DocumentActor::new(device.device_id(), device.generation())?,
                DocumentLimits::production(),
            ) {
                Ok(_) => {
                    let checkpoint = self.app.rebuild_account_view(account_id)?;
                    if existing_block(&checkpoint, peer_account)? == Some(blocked_operation_id) {
                        return Err(FriendPrivateDecisionError::OperationRejected);
                    }
                    self.app.notify_account_state_changed(account_id);
                    return Ok(FriendUnblockOutcome {
                        peer_account,
                        operation_id: operation.unsigned.operation_id,
                        blocked_operation_id,
                    });
                }
                Err(PublicationError::Source(SourceStoreError::HeadConflict { .. })) => continue,
                Err(error) => {
                    return Err(FriendPrivateDecisionError::Publication(Box::new(error)));
                }
            }
        }
        Err(FriendPrivateDecisionError::ConcurrentSourceUpdates)
    }

    fn apply(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        request_id: Option<FriendRequestId>,
        kind: FriendPrivateDecisionKind,
        created_at_ms: u64,
    ) -> Result<FriendPrivateDecisionOutcome, FriendPrivateDecisionError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?;
        if identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
        {
            return Err(FriendPrivateDecisionError::LocalDeviceMismatch);
        }
        let account_id = identity.account_id();
        let mut close_intent = None;

        for _ in 0..MAX_SOURCE_HEAD_RETRIES {
            let checkpoint = self.app.rebuild_account_view(account_id)?;
            let manifest = &checkpoint.snapshot.id_body.manifest;
            validate_device(manifest, device)?;
            if kind == FriendPrivateDecisionKind::Blocked
                && let Some(operation_id) = existing_block(&checkpoint, peer_account)?
            {
                return Ok(FriendPrivateDecisionOutcome {
                    peer_account,
                    operation_id,
                    kind,
                    write: FriendPrivateDecisionWrite::AlreadyApplied,
                });
            }
            let context = decision_context(&checkpoint, peer_account, request_id, kind)?;
            if state_matches(context.state, kind) {
                return Ok(FriendPrivateDecisionOutcome {
                    peer_account: context.peer_account,
                    operation_id: context
                        .existing_policy
                        .ok_or(FriendPrivateDecisionError::ExistingPolicyUnavailable)?,
                    kind,
                    write: FriendPrivateDecisionWrite::AlreadyApplied,
                });
            }
            require_transition(context.state, kind)?;
            if kind == FriendPrivateDecisionKind::Blocked && close_intent.is_none() {
                close_intent = Some(begin_block_close(self.app, account_id, peer_account));
            }

            let descriptor = AccountDocumentDescriptor::account_core(account_id)?;
            let selector = SourceSelector {
                account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
            };
            let expected_head = self.app.store().local_sources().head(selector)?;
            let operation = build_operation(
                device,
                manifest.manifest_id,
                &descriptor,
                expected_head,
                context,
                kind,
                created_at_ms,
            )?;
            let local = device.prove_locally_authored(&operation)?;
            match self.app.local_documents().publish_at_governance_frontier(
                &local,
                expected_head,
                manifest.id_body.governance_heads.as_slice(),
                descriptor,
                DocumentActor::new(device.device_id(), device.generation())?,
                DocumentLimits::production(),
            ) {
                Ok(_) => {
                    let checkpoint = self.app.rebuild_account_view(account_id)?;
                    if !decision_is_applied(
                        &checkpoint,
                        peer_account,
                        kind,
                        operation.unsigned.operation_id,
                    ) {
                        return Err(FriendPrivateDecisionError::OperationRejected);
                    }
                    // Plan slice S40: the contact's state changed, and a
                    // block ends every Space session with its devices.
                    self.app.notify_account_state_changed(account_id);
                    return Ok(FriendPrivateDecisionOutcome {
                        peer_account: context.peer_account,
                        operation_id: operation.unsigned.operation_id,
                        kind,
                        write: FriendPrivateDecisionWrite::Inserted,
                    });
                }
                Err(PublicationError::Source(SourceStoreError::HeadConflict { .. })) => continue,
                Err(error) => {
                    return Err(FriendPrivateDecisionError::Publication(Box::new(error)));
                }
            }
        }
        Err(FriendPrivateDecisionError::ConcurrentSourceUpdates)
    }
}

fn begin_block_close(
    app: &HubApp,
    account_id: AccountId,
    peer_account: AccountId,
) -> RelationshipCloseIntent {
    app.relationship_delivery()
        .begin_close(RelationshipDeliveryKey::new(account_id, peer_account))
}

fn decision_context(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    peer_account: AccountId,
    supplied_request_id: Option<FriendRequestId>,
    kind: FriendPrivateDecisionKind,
) -> Result<DecisionContext, FriendPrivateDecisionError> {
    let contact = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer_account)
        .ok_or(FriendPrivateDecisionError::RelationshipUnavailable)?;
    let request_id = contact
        .request_id
        .ok_or(FriendPrivateDecisionError::RelationshipUnavailable)?;
    let requested = contact
        .requested
        .as_ref()
        .ok_or(FriendPrivateDecisionError::RelationshipUnavailable)?;
    if kind == FriendPrivateDecisionKind::Ignored {
        if supplied_request_id != Some(request_id) {
            return Err(FriendPrivateDecisionError::RelationshipUnavailable);
        }
        if requested.event_account != contact.peer_account {
            return Err(FriendPrivateDecisionError::InboundRequestRequired);
        }
    }
    Ok(DecisionContext {
        peer_account: contact.peer_account,
        request_id,
        requested_event_id: requested.event_id,
        existing_policy: contact.private_policy_operation_id,
        state: contact.state,
    })
}

fn existing_block(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    peer_account: AccountId,
) -> Result<Option<OperationId>, FriendPrivateDecisionError> {
    let Some(contact) = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer_account)
    else {
        return Ok(None);
    };
    if contact.state != ContactState::BLOCKED {
        return Ok(None);
    }
    contact
        .private_policy_operation_id
        .map(Some)
        .ok_or(FriendPrivateDecisionError::ExistingPolicyUnavailable)
}

fn decision_is_applied(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    peer_account: AccountId,
    kind: FriendPrivateDecisionKind,
    operation_id: OperationId,
) -> bool {
    checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer_account)
        .is_some_and(|contact| {
            state_matches(contact.state, kind)
                && contact.private_policy_operation_id == Some(operation_id)
        })
}

fn state_matches(state: ContactState, kind: FriendPrivateDecisionKind) -> bool {
    match kind {
        FriendPrivateDecisionKind::Ignored => state == ContactState::IGNORED,
        FriendPrivateDecisionKind::Blocked => state == ContactState::BLOCKED,
    }
}

fn require_transition(
    state: ContactState,
    kind: FriendPrivateDecisionKind,
) -> Result<(), FriendPrivateDecisionError> {
    let allowed = match kind {
        FriendPrivateDecisionKind::Ignored => state == ContactState::PENDING,
        FriendPrivateDecisionKind::Blocked => {
            state == ContactState::PENDING
                || state == ContactState::IGNORED
                || state == ContactState::ACCEPTED
        }
    };
    allowed
        .then_some(())
        .ok_or(FriendPrivateDecisionError::InvalidTransition)
}

fn validate_device(
    manifest: &hub_core::manifest::DeviceManifest,
    device: &DeviceKeyBundle,
) -> Result<(), FriendPrivateDecisionError> {
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == device.device_id() && entry.device_generation == device.generation()
        })
        .ok_or(FriendPrivateDecisionError::LocalDeviceInactive)?;
    if entry.signing_public_key != device.signing_key().public_key()
        || entry.encryption_public_key != device.encryption_key().public_key()
    {
        return Err(FriendPrivateDecisionError::LocalDeviceMismatch);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_operation(
    device: &DeviceKeyBundle,
    manifest_id: hub_core::ids::ManifestId,
    descriptor: &AccountDocumentDescriptor,
    expected_head: Option<SourceHead>,
    context: DecisionContext,
    kind: FriendPrivateDecisionKind,
    created_at_ms: u64,
) -> Result<hub_core::governance::SignedOp, FriendPrivateDecisionError> {
    let (policy_kind, body) = match kind {
        FriendPrivateDecisionKind::Ignored => (
            PrivateRelationshipPolicyCode::IGNORE,
            encode_canonical_body(&RequestIgnored {
                version: WireVersion::new(),
                request_id: context.request_id,
                peer_account: context.peer_account,
                requested_event_id: context.requested_event_id,
            })?,
        ),
        FriendPrivateDecisionKind::Blocked => (
            PrivateRelationshipPolicyCode::BLOCK,
            encode_canonical_body(&ContactBlocked {
                version: WireVersion::new(),
                peer_account: context.peer_account,
                request_id: Some(context.request_id),
            })?,
        ),
    };
    let payload = PrivateRelationshipPolicyPayload {
        version: WireVersion::new(),
        policy_kind,
        operation_parents: PrivateOperationParents::new(Vec::new())?,
        relationship_parents: PrivateRelationshipParents::new(vec![context.requested_event_id])?,
        body: PrivateRelationshipPolicyBody::new(body)?,
    };
    sign_policy_operation(
        device,
        manifest_id,
        descriptor,
        expected_head,
        &payload,
        created_at_ms,
    )
}

/// `payload` signed as `device`'s next operation on its local account-core
/// source after `expected_head`, under `manifest_id`.
fn sign_policy_operation(
    device: &DeviceKeyBundle,
    manifest_id: hub_core::ids::ManifestId,
    descriptor: &AccountDocumentDescriptor,
    expected_head: Option<SourceHead>,
    payload: &PrivateRelationshipPolicyPayload,
    created_at_ms: u64,
) -> Result<hub_core::governance::SignedOp, FriendPrivateDecisionError> {
    let source_seq = expected_head.map_or(1, |head| head.source_seq.checked_add(1).unwrap_or(0));
    if source_seq == 0 {
        return Err(FriendPrivateDecisionError::SourceSequenceExhausted);
    }
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq,
        previous_operation_id: expected_head.map(|head| head.operation_id),
        created_at_ms,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(payload)?)?,
    };
    Ok(device.sign_operation(SignedOpUnsigned {
        version: WireVersion::new(),
        operation_id: derive_operation_id(&id_body)?,
        id_body,
    })?)
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPrivateDecisionError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("unlocked local device does not match the durable identity")]
    LocalDeviceMismatch,
    #[error("local device is not active in the current manifest")]
    LocalDeviceInactive,
    #[error("friend relationship is unavailable")]
    RelationshipUnavailable,
    #[error("friend decision requires an inbound request")]
    InboundRequestRequired,
    #[error("friend decision cannot follow the current contact state")]
    InvalidTransition,
    /// Plan slice S40b: an unblock of a contact that is not blocked.
    #[error("the contact is not blocked")]
    NotBlocked,
    #[error("existing private relationship policy is unavailable")]
    ExistingPolicyUnavailable,
    #[error("local source sequence is exhausted")]
    SourceSequenceExhausted,
    #[error("signed private relationship decision was not accepted")]
    OperationRejected,
    #[error("local source changed too often while publishing the decision")]
    ConcurrentSourceUpdates,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Source(#[from] SourceStoreError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Publication(Box<PublicationError>),
    #[error(transparent)]
    Rebuild(#[from] RebuildAccountViewError),
}

#[cfg(test)]
#[path = "friend_private_decision/lifecycle_tests.rs"]
pub(crate) mod lifecycle_tests;
