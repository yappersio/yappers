use std::collections::BTreeMap;

use hub_core::{
    bounded::LimitError,
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::{DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id},
    ids::{AccountId, FriendRequestId, OperationId, RelationshipEventId},
    limits::RELATIONSHIP_CAUSAL_PARENTS,
    relationship::SignedRelationshipEvent,
    relationship_policy::{
        ContactBlocked, ContactUnblocked, PrivateOperationParents, PrivateRelationshipParents,
        PrivateRelationshipPolicyBody, PrivateRelationshipPolicyPayload, RelationshipRetired,
        RequestIgnored,
    },
    wire::{
        ContactState, DeviceOperationKind, PrivateRelationshipPolicyCode, RelationshipEventKind,
        WireVersion,
    },
};
use hub_crypto::{CryptoError, DeviceKeyBundle, OsEntropy};
use hub_store::{RelationshipStoreError, SourceHead, SourceSelector, SourceStoreError, StoreError};
use hub_viewbase::RelationshipLaneSelector;

use crate::{
    AcceptFriendRequestError, EndedFriendship, HubApp, LocalHubCardError, RebuildAccountViewError,
    RelationshipCloseIntent, RelationshipDeliveryKey, SettleWait,
    relationship_authoring::standing_friendships,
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

/// What [`FriendPrivateDecisionAuthoring::unblock`] wrote (plan slice S40b).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FriendUnblockOutcome {
    pub peer_account: AccountId,
    /// Every unblock written, as (its operation, the block it lifts), in the
    /// order written: one per block of the pair that stood, since blocks from
    /// two devices can stand at once.
    pub unblocked: Vec<(OperationId, OperationId)>,
}

/// What [`FriendPrivateDecisionAuthoring::block_ending_friendship`] wrote
/// (plan slice S40c): the block, and every friendship it ended.
#[derive(Debug)]
pub struct FriendBlockOutcome {
    pub decision: FriendPrivateDecisionOutcome,
    pub ended: Vec<EndedFriendship>,
}

#[derive(Clone, Copy)]
struct DecisionContext {
    peer_account: AccountId,
    /// The contact's request and its requested event; `None` for a block of
    /// an account no request stands with (plan slice S40c).
    request: Option<(FriendRequestId, RelationshipEventId)>,
    existing_policy: Option<OperationId>,
    /// `None` when the peer has no contact here.
    state: Option<ContactState>,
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
        let (view, _) = self.app.friend_view(account_id, SettleWait::Wait)?;
        if view.retirements().contains_key(&peer_account) {
            let retained = self.app.behind_relationship_publications(account_id, || {
                self.app.prepare_rebuilt_account_view(account_id)
            })?;
            validate_device(
                &retained.checkpoint.checkpoint().snapshot.id_body.manifest,
                device,
            )?;
            if let Some(operation_id) = retained
                .relationships
                .iter()
                .filter(|pair| pair.retired().is_some())
                .filter_map(|pair| pair.contact())
                .find(|contact| {
                    contact.peer_account == peer_account
                        && contact.state == ContactState::IGNORED
                        && contact.request_id == Some(request_id)
                })
                .and_then(|contact| contact.private_policy_operation_id)
            {
                return Ok(FriendPrivateDecisionOutcome {
                    peer_account,
                    operation_id,
                    kind: FriendPrivateDecisionKind::Ignored,
                    write: FriendPrivateDecisionWrite::AlreadyApplied,
                });
            }
        }
        let outcome = self.apply(
            device,
            peer_account,
            Some(request_id),
            FriendPrivateDecisionKind::Ignored,
            created_at_ms,
            SettleWait::Wait,
        )?;
        self.retire_ended_best_effort(device, peer_account, created_at_ms);
        Ok(outcome)
    }

    /// Blocks `peer_account`: a signed private policy published into the
    /// account core, which only this account's devices read. Anyone may be
    /// blocked, as on Discord (plan slice S40c): a friend, a pending or
    /// ignored request, or an account nothing stands with at all -- a Space
    /// member picked from the member list, whose block takes no contact
    /// entry, only a row of the block index (P-NO-CAPS D2), so no count
    /// refuses it. The peer learns nothing of it; to
    /// end a friendship on its side too, block with
    /// [`Self::block_ending_friendship`].
    pub fn block(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        created_at_ms: u64,
    ) -> Result<FriendPrivateDecisionOutcome, FriendPrivateDecisionError> {
        let outcome = self.apply(
            device,
            peer_account,
            None,
            FriendPrivateDecisionKind::Blocked,
            created_at_ms,
            SettleWait::Wait,
        )?;
        self.retire_ended_best_effort(device, peer_account, created_at_ms);
        Ok(outcome)
    }

    /// Plan slice S40c: blocks `peer_account` as [`Self::block`] does and,
    /// as on Discord, ends any friendship between the two for both sides
    /// without telling the peer of the block: every friendship the pair
    /// still holds is removed with an ordinary removal
    /// ([`crate::FriendRequestAuthoring::end_friendship`]) that the peer's
    /// device already understands, so its contact closes and it shows no
    /// friend and no DM, just as after an unfriend. The block is written
    /// first; a removal that then fails leaves it standing, and blocking again
    /// sends what is still owed. Only a friendship needs the device's local
    /// HubCard, the removal's return card; without one it is refused with
    /// [`FriendPrivateDecisionError::LocalHubCardUnavailable`].
    pub fn block_ending_friendship(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        created_at_ms: u64,
    ) -> Result<FriendBlockOutcome, FriendPrivateDecisionError> {
        let decision = self.block(device, peer_account, created_at_ms)?;
        let ended = self.end_standing_friendships(device, peer_account, created_at_ms)?;
        Ok(FriendBlockOutcome { decision, ended })
    }

    /// Removes a friend without blocking it (owner, 2026-09-28: "adding a
    /// friend has no unfriend"), as on Discord: every friendship the pair
    /// still holds ends for both sides with the same ordinary removal a block
    /// sends ([`crate::FriendRequestAuthoring::end_friendship`]), so the
    /// peer's contact closes too, nothing records a block, and either side
    /// may send a new request later. Refused with
    /// [`FriendPrivateDecisionError::NotFriends`] when no friendship stands,
    /// and with [`FriendPrivateDecisionError::LocalHubCardUnavailable`]
    /// without the device's local HubCard, the removal's return card.
    pub fn remove_friend(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        created_at_ms: u64,
    ) -> Result<Vec<EndedFriendship>, FriendPrivateDecisionError> {
        let ended = self.end_standing_friendships(device, peer_account, created_at_ms)?;
        if ended.is_empty() {
            return Err(FriendPrivateDecisionError::NotFriends);
        }
        self.retire_ended_best_effort(device, peer_account, created_at_ms);
        Ok(ended)
    }

    /// CF2-lite keeps every event, source chain and document. A standing
    /// former-friend block is intentionally ineligible; only the reducer and
    /// Store's same-write proof can authorize the derived retired flag.
    pub(crate) fn retire_ended(
        &self,
        device: &DeviceKeyBundle,
        peer: AccountId,
        created_at_ms: u64,
    ) -> Result<Option<OperationId>, FriendPrivateDecisionError> {
        self.retire_ended_settled(device, peer, created_at_ms, SettleWait::Wait)
    }

    fn retire_ended_settled(
        &self,
        device: &DeviceKeyBundle,
        peer: AccountId,
        created_at_ms: u64,
        wait: SettleWait,
    ) -> Result<Option<OperationId>, FriendPrivateDecisionError> {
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
        let account = identity.account_id();
        for _ in 0..MAX_SOURCE_HEAD_RETRIES {
            let prepared = self.app.settled_read(account, wait, || {
                self.app.prepare_rebuilt_account_view(account)
            })?;
            let view = &prepared.checkpoint;
            validate_device(&view.checkpoint().snapshot.id_body.manifest, device)?;
            if let Some(&operation) = view.retirements().get(&peer) {
                let proof = self.app.store().relationships().prepare_retirement(
                    &prepared.evidence,
                    view,
                    peer,
                )?;
                let outcome = self.app.store().relationships().apply_retirement(&proof)?;
                if matches!(
                    outcome,
                    hub_store::RelationshipRetirementOutcome::Applied
                        | hub_store::RelationshipRetirementOutcome::AlreadyRetired
                ) {
                    let current = self
                        .app
                        .network_route_changes
                        .published(account)
                        .map(|(_, receipt)| {
                            self.app
                                .store()
                                .account_views()
                                .receipt_is_current(&receipt)
                        })
                        .transpose()?
                        .unwrap_or(false);
                    if !current {
                        self.app.account_view_after_write(account)?;
                    }
                }
                return Ok(match outcome {
                    hub_store::RelationshipRetirementOutcome::Applied
                    | hub_store::RelationshipRetirementOutcome::AlreadyRetired => Some(operation),
                    hub_store::RelationshipRetirementOutcome::NotRetirable
                    | hub_store::RelationshipRetirementOutcome::NotReserved
                    | hub_store::RelationshipRetirementOutcome::Reactivated
                    | hub_store::RelationshipRetirementOutcome::Unchanged => None,
                });
            }
            let checkpoint = view.checkpoint();
            let contact = checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .find(|contact| contact.peer_account == peer);
            let eligible = match contact {
                None => true,
                Some(contact) if contact.state == ContactState::IGNORED => true,
                Some(contact) if contact.state == ContactState::BLOCKED => prepared
                    .evidence
                    .sources()
                    .iter()
                    .flat_map(|source| &source.operations)
                    .filter(|operation| {
                        Some(operation.unsigned.operation_id) == contact.private_policy_operation_id
                    })
                    .any(|operation| {
                        decode_canonical_body::<PrivateRelationshipPolicyPayload>(
                            operation.unsigned.id_body.payload.as_slice(),
                        )
                        .is_ok_and(|policy| {
                            policy.policy_kind == PrivateRelationshipPolicyCode::BLOCK
                                && policy.relationship_parents.is_empty()
                        })
                    }),
                Some(_) => false,
            };
            if !eligible {
                return Ok(None);
            }
            let mut heads = checkpoint
                .snapshot
                .id_body
                .relationship_heads
                .as_slice()
                .iter()
                .filter(|head| {
                    (head.event_account == account && head.peer_account == peer)
                        || (head.event_account == peer && head.peer_account == account)
                })
                .map(|head| head.event_id)
                .collect::<Vec<_>>();
            heads.sort();
            heads.dedup();
            if heads.is_empty() || heads.len() > 32 {
                return Ok(None);
            }
            let manifest = &checkpoint.snapshot.id_body.manifest;
            let target = prepared.core_authoring_target()?;
            let descriptor = target.descriptor().clone();
            let selector = SourceSelector {
                account_id: account,
                device_id: device.device_id(),
                device_generation: device.generation(),
            };
            let head = self.app.store().local_sources().head(selector)?;
            let payload = PrivateRelationshipPolicyPayload {
                version: WireVersion::new(),
                policy_kind: PrivateRelationshipPolicyCode::RETIRE,
                operation_parents: PrivateOperationParents::new(Vec::new())?,
                relationship_parents: PrivateRelationshipParents::new(heads)?,
                body: PrivateRelationshipPolicyBody::new(encode_canonical_body(
                    &RelationshipRetired {
                        version: WireVersion::new(),
                        peer_account: peer,
                        ext: Default::default(),
                    },
                )?)?,
            };
            let operation = sign_policy_operation(
                device,
                manifest.manifest_id,
                &descriptor,
                head,
                &payload,
                created_at_ms,
            )?;
            let local = device.prove_locally_authored(&operation)?;
            let proof = self
                .app
                .store()
                .relationships()
                .prepare_authored_retirement(&prepared.evidence, view, &local, peer)?;
            match self.app.local_documents().publish_retirement(
                &local,
                head,
                manifest.id_body.governance_heads.as_slice(),
                descriptor,
                DocumentActor::new(device.device_id(), device.generation())?,
                DocumentLimits::production(),
                &proof,
            ) {
                Ok(_) => {
                    // One read after the write both publishes the view and shows the retirement.
                    let rebuilt = self.app.account_view_after_write(account)?;
                    if rebuilt.retirements().get(&peer) != Some(&operation.unsigned.operation_id) {
                        return Err(FriendPrivateDecisionError::OperationRejected);
                    }
                    self.app.notify_peer_account_state_changed(account, peer);
                    return Ok(Some(operation.unsigned.operation_id));
                }
                Err(PublicationError::Source(SourceStoreError::HeadConflict { .. })) => continue,
                Err(error) => return Err(FriendPrivateDecisionError::Publication(Box::new(error))),
            }
        }
        Err(FriendPrivateDecisionError::ConcurrentSourceUpdates)
    }

    pub(crate) fn retire_ended_best_effort(
        &self,
        device: &DeviceKeyBundle,
        peer: AccountId,
        now_ms: u64,
    ) {
        if let Err(error) = self.retire_ended(device, peer, now_ms) {
            tracing::debug!(
                ?error,
                ?peer,
                "relationship retirement deferred; signed history retained"
            );
        }
    }

    /// R4 admits one replacement only after an actual local IGNORE+RETIRE.
    /// Arrival order is Store-owned; remote timestamps never choose a victim.
    pub(crate) fn evict_oldest_pending(
        &self,
        device: &DeviceKeyBundle,
        exclude: AccountId,
        now_ms: u64,
        wait: SettleWait,
    ) -> Result<bool, FriendPrivateDecisionError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?;
        let account = identity.account_id();
        let Some((mut budget, after)) = self.app.action_slots.reserve_eviction(account, now_ms)
        else {
            return Ok(false);
        };
        let (view, receipt) = self.app.friend_view(account, wait)?;
        let page = self
            .app
            .store()
            .relationships()
            .oldest_pending_inbound(account, after, 128)?;
        if page.evidence_revision != receipt.revision() {
            return Ok(false);
        }
        let contacts = view.checkpoint().snapshot.id_body.contacts.as_slice();
        let select = |peer| {
            if peer == exclude {
                return None;
            }
            contacts
                .binary_search_by_key(&peer, |contact| contact.peer_account)
                .ok()
                .map(|index| &contacts[index])
                .filter(|contact| {
                    contact.state == ContactState::PENDING
                        && contact
                            .requested
                            .as_ref()
                            .is_some_and(|request| request.event_account != account)
                })
                .and_then(|contact| contact.request_id.map(|request| (peer, request)))
        };
        let mut oldest = page
            .entries
            .iter()
            .find_map(|entry| select(entry.peer_account));
        if oldest.is_none() && page.next_sequence.is_none() {
            // A request learned only from a sibling's synced relationship
            // document has no local arrival row. The separate page lists
            // such reservations in reservation order; it never fabricates a
            // local arrival time or sequence.
            let legacy = self.app.store().relationships().legacy_inbound_order(
                account,
                self.app.action_slots.legacy_eviction_cursor(account),
                128,
            )?;
            if legacy.evidence_revision != receipt.revision() {
                return Ok(false);
            }
            oldest = legacy.peer_accounts.iter().find_map(|peer| select(*peer));
            self.app
                .action_slots
                .set_legacy_eviction_cursor(account, legacy.next_document_id);
        }
        let Some((peer, request)) = oldest else {
            self.app
                .action_slots
                .eviction_cursor(account, page.next_sequence);
            return Ok(false);
        };
        // A signed IGNORE is a real mutation even if a racing metadata quota
        // later prevents RETIRE; charge it and refuse the replacement honestly.
        self.apply(
            device,
            peer,
            Some(request),
            FriendPrivateDecisionKind::Ignored,
            now_ms,
            wait,
        )?;
        budget.spend();
        self.app.action_slots.eviction_cursor(account, None);
        self.app
            .action_slots
            .set_legacy_eviction_cursor(account, None);
        Ok(self
            .retire_ended_settled(device, peer, now_ms, wait)?
            .is_some())
    }

    /// Ends every friendship the local account still holds with
    /// `peer_account`, for [`Self::block_ending_friendship`] and
    /// [`Self::remove_friend`]; nothing when none stands, which needs no
    /// local HubCard.
    fn end_standing_friendships(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        created_at_ms: u64,
    ) -> Result<Vec<EndedFriendship>, FriendPrivateDecisionError> {
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?
            .account_id();
        // The friendships are read from the current view once any relationship publication in
        // flight settles (`standing_friendships`), here and again in the removal itself.
        if standing_friendships(self.app, account_id, peer_account)
            .map_err(end_friendship_error)?
            .is_empty()
        {
            return Ok(Vec::new());
        }
        let local_card = self
            .app
            .prepared_local_hub_card(created_at_ms)?
            .ok_or(FriendPrivateDecisionError::LocalHubCardUnavailable)?;
        let authority = self
            .app
            .current_manifest_authority(account_id)
            .map_err(|error| end_friendship_error(error.into()))?;
        #[cfg(test)]
        crate::relationship_publication_settlement::run_between_reads_hook();
        self.app
            .friend_authoring()
            .end_friendship(
                device,
                authority,
                local_card.card(),
                peer_account,
                created_at_ms,
                &mut OsEntropy,
            )
            .map_err(end_friendship_error)
    }

    /// Plan slice S40b: lifts the local account's block of `peer_account`,
    /// durably, as `device`, the way [`Self::block`] wrote it: a signed
    /// private policy naming the block, published into the account core --
    /// one per block that stands, since two devices may have blocked the peer
    /// concurrently, so it returns only once the contact is blocked no more.
    /// Like Discord, unblocking restores no friendship: a block closes every
    /// request it names, and it names every request of the pair (the contact
    /// reducer's rule), so the peer then has no contact here and either side
    /// may send a new request. Every surface reading the blocks hears of it
    /// -- Space sessions, the blocked-author flag, voice, presence and typing
    /// -- through the account's state invalidation. Refused with
    /// [`FriendPrivateDecisionError::NotBlocked`] when the contact is not
    /// blocked.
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
        let mut unblocked: Vec<(OperationId, OperationId)> = Vec::new();
        while let Some(lifted) =
            self.lift_winning_block(device, account_id, peer_account, created_at_ms)?
        {
            // Each unblock lifts a block no earlier one did: one that won
            // again would mean the reducer took none of them.
            if unblocked.iter().any(|(_, block)| *block == lifted.1) {
                return Err(FriendPrivateDecisionError::OperationRejected);
            }
            unblocked.push(lifted);
        }
        if unblocked.is_empty() {
            return Err(FriendPrivateDecisionError::NotBlocked);
        }
        self.app
            .notify_peer_account_state_changed(account_id, peer_account);
        Ok(FriendUnblockOutcome {
            peer_account,
            unblocked,
        })
    }

    /// Writes one unblock of the block that wins for `peer_account` now and
    /// returns it with that block; `None` when no block stands. Refused when
    /// the rebuilt view still shows the same block winning.
    fn lift_winning_block(
        &self,
        device: &DeviceKeyBundle,
        account_id: AccountId,
        peer_account: AccountId,
        created_at_ms: u64,
    ) -> Result<Option<(OperationId, OperationId)>, FriendPrivateDecisionError> {
        for _ in 0..MAX_SOURCE_HEAD_RETRIES {
            let prepared = self.app.behind_relationship_publications(account_id, || {
                self.app.rebuild_account_view_preparation(account_id)
            })?;
            let target = prepared.core_authoring_target()?;
            let checkpoint = prepared.checkpoint.checkpoint();
            let manifest = &checkpoint.snapshot.id_body.manifest;
            validate_device(manifest, device)?;
            let Some(blocked_operation_id) = self.app.account_block(account_id, peer_account)?
            else {
                return Ok(None);
            };
            let descriptor = target.descriptor().clone();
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
                    let view = self.app.account_view_after_write(account_id)?;
                    if view.blocks().get(&peer_account) == Some(&blocked_operation_id) {
                        return Err(FriendPrivateDecisionError::OperationRejected);
                    }
                    return Ok(Some((
                        operation.unsigned.operation_id,
                        blocked_operation_id,
                    )));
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
        wait: SettleWait,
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
            let prepared = self.app.settled_read(account_id, wait, || {
                self.app.rebuild_account_view_preparation(account_id)
            })?;
            let target = prepared.core_authoring_target()?;
            let checkpoint = prepared.checkpoint.checkpoint();
            let manifest = &checkpoint.snapshot.id_body.manifest;
            validate_device(manifest, device)?;
            if kind == FriendPrivateDecisionKind::Blocked
                && let Some(operation_id) = self.app.account_block(account_id, peer_account)?
            {
                return Ok(FriendPrivateDecisionOutcome {
                    peer_account,
                    operation_id,
                    kind,
                    write: FriendPrivateDecisionWrite::AlreadyApplied,
                });
            }
            let context = decision_context(&checkpoint, peer_account, request_id, kind)?;
            if context
                .state
                .is_some_and(|state| state_matches(state, kind))
            {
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

            let descriptor = target.descriptor().clone();
            let selector = SourceSelector {
                account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
            };
            let expected_head = self.app.store().local_sources().head(selector)?;
            // Plan slice S40b: a block names every request of the pair, so it
            // closes each one and its unblock restores no friendship.
            let relationship_parents = match kind {
                FriendPrivateDecisionKind::Ignored => {
                    let (_, requested) = context
                        .request
                        .ok_or(FriendPrivateDecisionError::RelationshipUnavailable)?;
                    vec![requested]
                }
                FriendPrivateDecisionKind::Blocked => pair_request_events(
                    self.app,
                    account_id,
                    peer_account,
                    &checkpoint,
                    context.request.map(|(_, requested)| requested),
                )?,
            };
            let operation = build_operation(
                device,
                manifest.manifest_id,
                &descriptor,
                expected_head,
                context,
                kind,
                relationship_parents,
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
                    #[cfg(test)]
                    run_after_decision_publish_hook();
                    // The decision is durable now. A relationship publication
                    // in flight refuses ordinary rebuilds until it publishes
                    // its own view (SW-26: seed 3's decline met an acceptance
                    // being published), so the decision is then read from a
                    // fold of the same evidence; that publication publishes
                    // the view.
                    let view = self.app.account_view_after_write(account_id)?;
                    let applied = match kind {
                        FriendPrivateDecisionKind::Ignored => decision_is_ignored(
                            view.checkpoint(),
                            peer_account,
                            operation.unsigned.operation_id,
                        ),
                        FriendPrivateDecisionKind::Blocked => {
                            view.blocks().get(&peer_account)
                                == Some(&operation.unsigned.operation_id)
                        }
                    };
                    if !applied {
                        return Err(FriendPrivateDecisionError::OperationRejected);
                    }
                    // Plan slice S40: the contact's state changed, and a
                    // block ends every Space session with its devices.
                    self.app
                        .notify_peer_account_state_changed(account_id, peer_account);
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

/// Plan slice S40b: the request events a block of `peer_account` names as
/// its relationship parents, so the contact reducer closes each of them:
/// `winner`, the contact's current request if any, and every `CONTACT_REQUESTED`
/// event on a lane of the pair in either direction, walked from each lane's
/// trusted head back through its predecessors -- crossing requests, and one
/// the peer accepted concurrently, included. Every one is an event this
/// device holds on an accepted chain -- the view's trusted head and its
/// stored predecessors -- so a sibling device can fetch it too. Chosen by
/// [`block_request_parents`].
fn pair_request_events(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    winner: Option<RelationshipEventId>,
) -> Result<Vec<RelationshipEventId>, FriendPrivateDecisionError> {
    let mut lanes: Vec<Vec<RelationshipEventId>> = Vec::new();
    for head in checkpoint.snapshot.id_body.relationship_heads.as_slice() {
        let direction = (head.event_account, head.peer_account);
        if direction != (local_account, peer_account) && direction != (peer_account, local_account)
        {
            continue;
        }
        let selector = RelationshipLaneSelector {
            event_account: head.event_account,
            peer_account: head.peer_account,
            device_id: head.device_id,
            device_generation: head.device_generation,
        };
        let Some(lane) = app
            .store()
            .relationships()
            .load_lane(local_account, selector)?
        else {
            continue;
        };
        let events: BTreeMap<RelationshipEventId, &SignedRelationshipEvent> = lane
            .events
            .iter()
            .map(|event| (event.unsigned.event_id, event))
            .collect();
        let mut requests = Vec::new();
        let mut cursor = Some(head.event_id);
        for _ in 0..events.len() {
            let Some(event) = cursor.and_then(|event_id| events.get(&event_id)) else {
                break;
            };
            if event.unsigned.id_body.event_kind == RelationshipEventKind::CONTACT_REQUESTED {
                requests.push(event.unsigned.event_id);
            }
            cursor = event.unsigned.id_body.previous_event_id;
        }
        lanes.push(requests);
    }
    Ok(block_request_parents(winner, &lanes))
}

/// The relationship parents of a block (plan slice S40b), from `winner` and
/// `lanes`, each lane's requests latest first, in the view's head order:
/// `winner` first, if any, then round by round the next latest request of
/// every lane, up to [`RELATIONSHIP_CAUSAL_PARENTS`] -- so however many
/// requests one lane holds, every lane keeps its latest ones, the crossing
/// request on the other lane included. Sorted, as a policy's parents are;
/// empty for a pair that never held a request (plan slice S40c).
fn block_request_parents(
    winner: Option<RelationshipEventId>,
    lanes: &[Vec<RelationshipEventId>],
) -> Vec<RelationshipEventId> {
    let mut named: Vec<RelationshipEventId> = winner.into_iter().collect();
    let deepest = lanes.iter().map(Vec::len).max().unwrap_or(0);
    'rounds: for round in 0..deepest {
        for request in lanes.iter().filter_map(|lane| lane.get(round)) {
            if named.len() == RELATIONSHIP_CAUSAL_PARENTS {
                break 'rounds;
            }
            if !named.contains(request) {
                named.push(*request);
            }
        }
    }
    named.sort_unstable();
    named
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
        .find(|contact| contact.peer_account == peer_account);
    let requested = contact.and_then(|contact| contact.requested.as_ref());
    let request = contact
        .and_then(|contact| contact.request_id)
        .zip(requested.map(|requested| requested.event_id));
    if kind == FriendPrivateDecisionKind::Ignored {
        let (Some((request_id, _)), Some(requested)) = (request, requested) else {
            return Err(FriendPrivateDecisionError::RelationshipUnavailable);
        };
        if supplied_request_id != Some(request_id) {
            return Err(FriendPrivateDecisionError::RelationshipUnavailable);
        }
        if requested.event_account != peer_account {
            return Err(FriendPrivateDecisionError::InboundRequestRequired);
        }
    }
    Ok(DecisionContext {
        peer_account,
        request,
        existing_policy: contact.and_then(|contact| contact.private_policy_operation_id),
        state: contact.map(|contact| contact.state),
    })
}

/// Whether the view shows `peer_account`'s request ignored by `operation_id`.
fn decision_is_ignored(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    peer_account: AccountId,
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
            contact.state == ContactState::IGNORED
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
    state: Option<ContactState>,
    kind: FriendPrivateDecisionKind,
) -> Result<(), FriendPrivateDecisionError> {
    let allowed = match kind {
        FriendPrivateDecisionKind::Ignored => state == Some(ContactState::PENDING),
        // Plan slice S40c: anyone may be blocked, a contact or not.
        FriendPrivateDecisionKind::Blocked => state != Some(ContactState::BLOCKED),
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
    relationship_parents: Vec<RelationshipEventId>,
    created_at_ms: u64,
) -> Result<hub_core::governance::SignedOp, FriendPrivateDecisionError> {
    let (policy_kind, body) = match kind {
        FriendPrivateDecisionKind::Ignored => {
            let (request_id, requested_event_id) = context
                .request
                .ok_or(FriendPrivateDecisionError::RelationshipUnavailable)?;
            (
                PrivateRelationshipPolicyCode::IGNORE,
                encode_canonical_body(&RequestIgnored {
                    version: WireVersion::new(),
                    request_id,
                    peer_account: context.peer_account,
                    requested_event_id,
                })?,
            )
        }
        FriendPrivateDecisionKind::Blocked => (
            PrivateRelationshipPolicyCode::BLOCK,
            encode_canonical_body(&ContactBlocked {
                version: WireVersion::new(),
                peer_account: context.peer_account,
                request_id: context.request.map(|(request_id, _)| request_id),
            })?,
        ),
    };
    let payload = PrivateRelationshipPolicyPayload {
        version: WireVersion::new(),
        policy_kind,
        operation_parents: PrivateOperationParents::new(Vec::new())?,
        relationship_parents: PrivateRelationshipParents::new(relationship_parents)?,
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
    /// A friend removal for an account that is no friend here.
    #[error("the contact is not a friend")]
    NotFriends,
    /// Plan slice S40c: a block that ends a friendship, on a device that has
    /// no local HubCard for the removal to carry.
    #[error("local HubCard is unavailable; publish hub-key first")]
    LocalHubCardUnavailable,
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
    Relationship(#[from] RelationshipStoreError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    CoreAuthoring(#[from] crate::sync::AccountCoreAuthoringError),
    #[error(transparent)]
    Publication(Box<PublicationError>),
    #[error(transparent)]
    Rebuild(#[from] RebuildAccountViewError),
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    /// Plan slice S40c: the block stands, but a friendship it ends was not
    /// removed.
    #[error(transparent)]
    EndFriendship(Box<AcceptFriendRequestError>),
}

fn end_friendship_error(error: AcceptFriendRequestError) -> FriendPrivateDecisionError {
    FriendPrivateDecisionError::EndFriendship(Box::new(error))
}

#[cfg(test)]
thread_local! {
    static AFTER_DECISION_PUBLISH_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Test-only: runs `hook` once, on this thread, right after the next private
/// decision is durably published and before its view is rebuilt.
#[cfg(test)]
fn set_after_decision_publish_hook(hook: Box<dyn FnOnce()>) {
    AFTER_DECISION_PUBLISH_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
}

#[cfg(test)]
fn run_after_decision_publish_hook() {
    if let Some(hook) = AFTER_DECISION_PUBLISH_HOOK.with(|slot| slot.borrow_mut().take()) {
        hook();
    }
}

#[cfg(test)]
#[path = "friend_private_decision/lifecycle_tests.rs"]
pub(crate) mod lifecycle_tests;

#[cfg(test)]
#[path = "friend_private_decision/block_tests.rs"]
mod block_tests;
