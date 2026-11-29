use hub_core::{
    account_view::AccountViewCheckpoint,
    bounded::LimitError,
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::{DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id},
    ids::{AccountId, FriendRequestId, OperationId, RelationshipEventId},
    limits::RELATIONSHIP_CAUSAL_PARENTS,
    relationship_policy::{
        ContactBlocked, ContactUnblocked, PrivateOperationParents, PrivateRelationshipParents,
        PrivateRelationshipPolicyBody, PrivateRelationshipPolicyPayload, RelationshipRetired,
        RequestExpired, RequestIgnored,
    },
    view::TrustedRelationshipLaneHead,
    wire::{ContactState, DeviceOperationKind, PrivateRelationshipPolicyCode, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle, OsEntropy};
use hub_store::{RelationshipStoreError, SourceHead, SourceSelector, SourceStoreError, StoreError};
use std::collections::BTreeMap;

use crate::{
    AcceptFriendRequestError, EndedFriendship, HubApp, LocalHubCardError, RebuildAccountViewError,
    RelationshipCloseIntent, RelationshipDeliveryKey, SettleWait,
    account_view_publication::lost_view_publication,
    relationship_authoring::{standing_friendships_for_peers, standing_friendships_in_view},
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
    /// An ignored request taken off the Ignored list (test 0.0.1 #62): an EXPIRE of it, so no
    /// contact remains and the person may send a new request later.
    Removed,
}

/// How long a stranger's request may wait unanswered before it expires (owner 2026-11-22): a
/// month, the lifetime of a group invite sent to a friend, so a person away for a few weeks
/// still finds the requests that came meanwhile, while a window that strangers filled frees
/// itself within one month without the owner's action.
pub const UNANSWERED_REQUEST_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1_000;
/// The most requests one expiry pass ignores; the next pass takes the rest.
pub(crate) const EXPIRY_SWEEP_REQUESTS: usize = 32;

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
            validate_device(&view.checkpoint().snapshot.id_body.manifest, device)?;
            if let Some(operation_id) = view
                .checkpoint()
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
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
        // Test 0.0.1 #62: an ignored request stays on the Ignored list, where it can still be
        // accepted or removed; only Remove (or a full request window) retires the pair.
        Ok(outcome)
    }

    /// Removes the ignored request `request_id` of `peer_account` from the Ignored list (test
    /// 0.0.1 #62): a signed EXPIRE that names the ignore, after which no contact stands and the
    /// person may send a new request.
    pub fn remove_ignored(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        request_id: FriendRequestId,
        created_at_ms: u64,
    ) -> Result<FriendPrivateDecisionOutcome, FriendPrivateDecisionError> {
        let outcome = self.apply(
            device,
            peer_account,
            Some(request_id),
            FriendPrivateDecisionKind::Removed,
            created_at_ms,
            SettleWait::Wait,
        )?;
        self.retire_ended_best_effort(device, peer_account, created_at_ms);
        Ok(outcome)
    }

    /// BKP-03: takes an ignore a restored backup carried, with no request of its own here, off
    /// the Ignored list. Device-local: nothing is signed, and nothing else changes.
    pub fn remove_restored_ignore(
        &self,
        peer_account: AccountId,
    ) -> Result<(), FriendPrivateDecisionError> {
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?
            .account_id();
        self.app
            .store()
            .forget_restored_ignore(account_id, peer_account)?;
        self.app.notify_account_projection_changed(account_id);
        Ok(())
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
        // The block stands from here; none of the later best-effort steps may leave a share
        // row that would still serve the blocked contact.
        self.clear_share_rows(peer_account)?;
        self.retire_peer_ticket(device, peer_account)?;
        self.revoke_peer_grants(device, peer_account);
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
        let decision = self.apply(
            device,
            peer_account,
            None,
            FriendPrivateDecisionKind::Blocked,
            created_at_ms,
            SettleWait::Wait,
        )?;
        // The block stands even when a later removal fails or is retried.
        self.clear_share_rows(peer_account)?;
        // Enqueue captures the ticket's mailbox destinations atomically with each removal.
        // Keep the ticket on any failure so a retry can enqueue the remaining removals.
        let ended = self.end_standing_friendships_current(device, peer_account, created_at_ms)?;
        self.retire_peer_ticket(device, peer_account)?;
        self.revoke_peer_grants(device, peer_account);
        self.retire_ended_best_effort(device, peer_account, created_at_ms);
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
        let ended = self.end_standing_friendships_current(device, peer_account, created_at_ms)?;
        self.retire_peer_ticket(device, peer_account)?;
        self.revoke_peer_grants(device, peer_account);
        if ended.is_empty() {
            return Err(FriendPrivateDecisionError::NotFriends);
        }
        self.retire_ended_best_effort(device, peer_account, created_at_ms);
        self.clear_share_rows(peer_account)?;
        Ok(ended)
    }

    /// #182: a blocked or former contact keeps no share row, first-seen row or decision here.
    fn clear_share_rows(&self, peer_account: AccountId) -> Result<(), FriendPrivateDecisionError> {
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?
            .account_id();
        self.app
            .store()
            .remove_dm_history_share_contact(account_id, peer_account)?;
        Ok(())
    }

    /// MC-3: revokes the contact write grant `peer` holds in each of this account's mailbox
    /// stores, so the ticket a blocked account or a former friend holds stops working there
    /// once the stores reconcile; a later request or acceptance activates it again. A grant
    /// never made is nothing to revoke. Best effort: the decision stands either way, and a
    /// revocation that fails is logged.
    fn revoke_peer_grants(&self, device: &DeviceKeyBundle, peer: AccountId) {
        let Ok(Some(identity)) = self.app.store().local_identity() else {
            return;
        };
        let account = identity.account_id();
        let Ok(providers) = self.app.mailbox_providers() else {
            return;
        };
        let mut revoked = false;
        for store in providers {
            match self.app.store().mailbox().prepare_own_grant(
                device,
                account,
                peer,
                store,
                hub_store::mailbox::control::OwnGrantChange::Revoke,
            ) {
                Ok(_) => revoked = true,
                Err(hub_store::mailbox::MailboxError::NotFound) => {}
                Err(error) => {
                    tracing::warn!(%error, "a contact grant revocation could not be composed");
                }
            }
        }
        if revoked {
            self.app.notify_account_state_changed(account);
            self.app
                .wake_mailbox_receive(account, crate::MailboxPollTrigger::ConfigurationChanged);
        }
    }

    fn retire_peer_ticket(
        &self,
        device: &DeviceKeyBundle,
        peer: AccountId,
    ) -> Result<(), FriendPrivateDecisionError> {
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
        self.app
            .store()
            .mailbox()
            .retire_ticket(identity.account_id(), peer)
            .map_err(|error| FriendPrivateDecisionError::Mailbox(Box::new(error)))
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
        if self.nothing_to_retire(account, peer, wait)? {
            return Ok(None);
        }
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
                Some(contact) if contact.state == ContactState::BLOCKED => {
                    block_names_no_relationship(
                        prepared.evidence.sources(),
                        contact.private_policy_operation_id,
                    )
                }
                Some(_) => false,
            };
            if !eligible {
                return Ok(None);
            }
            let Some(heads) = view.retirement_frontier(peer) else {
                return Ok(None);
            };
            let heads = heads.to_vec();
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
                ext: Default::default(),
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
            let local = &operation;
            let proof = self
                .app
                .store()
                .relationships()
                .prepare_authored_retirement(&prepared.evidence, view, local, peer)?;
            match self.app.local_documents().publish_retirement(
                local,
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

    /// Whether the current per-peer view already shows `peer` has nothing to retire: no
    /// retirement stands, and the pair has no retirement frontier or a contact a retirement
    /// may not end. It reads `peer`'s row and, for a block, the account's own sources -- never
    /// the whole view -- so a block or an ignore that owes no retirement costs no rebuild. Any
    /// other case goes through the whole-view retirement path, which decides alike.
    fn nothing_to_retire(
        &self,
        account: AccountId,
        peer: AccountId,
        wait: SettleWait,
    ) -> Result<bool, FriendPrivateDecisionError> {
        let view = self
            .app
            .settled_peer_read(account, peer, wait, || self.app.current_view(account))?;
        let Some(row) = view.peer(peer) else {
            return Ok(true);
        };
        if row.retired.is_some() {
            return Ok(false);
        }
        if row.retirement_frontier.as_slice().is_empty() {
            return Ok(true);
        }
        Ok(match row.contact.as_ref() {
            None => false,
            Some(contact) if contact.state == ContactState::IGNORED => false,
            Some(contact) if contact.state == ContactState::BLOCKED => {
                let evidence = self
                    .app
                    .store()
                    .account_views()
                    .load_account_evidence_in_read(account)
                    .map_err(|error| {
                        RebuildAccountViewError::Prepare(Box::new(
                            crate::AccountViewPublicationError::Store(error),
                        ))
                    })?;
                !block_names_no_relationship(
                    evidence.sources(),
                    contact.private_policy_operation_id,
                )
            }
            Some(_) => true,
        })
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

    /// The signed creation time of `peer`'s request still waiting here, from its stored record.
    pub(crate) fn unanswered_request_created_at(
        &self,
        account: AccountId,
        peer: AccountId,
    ) -> Result<Option<(FriendRequestId, u64)>, FriendPrivateDecisionError> {
        let view = self
            .app
            .current_view(account)
            .map_err(|error| end_friendship_error(error.into()))?;
        let Some(contact) = view.contact(peer).filter(|contact| {
            contact.state == ContactState::PENDING
                && contact
                    .requested
                    .as_ref()
                    .is_some_and(|request| request.event_account == peer)
        }) else {
            return Ok(None);
        };
        let (Some(request_id), Some(node)) = (contact.request_id, contact.requested.as_ref())
        else {
            return Ok(None);
        };
        let Some(record) =
            self.app
                .store()
                .relationships()
                .requested_node(account, peer, node.event_id)?
        else {
            return Ok(None);
        };
        let request = record
            .decode()
            .map_err(|_| FriendPrivateDecisionError::RelationshipUnavailable)?;
        Ok((request.sender == peer).then_some((request_id, request.created_at)))
    }

    /// Owner 2026-11-22: a stranger's request left unanswered for
    /// [`UNANSWERED_REQUEST_LIFETIME_MS`] expires, oldest arrival first, at most
    /// [`EXPIRY_SWEEP_REQUESTS`] a pass, so the pending window frees itself without anyone's
    /// action. The walk stops at the first request still inside its lifetime: arrival order
    /// follows creation closely enough, and a request that arrived late only expires later.
    /// A stranger's pair (nothing but the peer's own requests) is forgotten whole, so an
    /// expired stranger keeps no live or retired peer slot (R2/NET-10); any other pair is
    /// ignored and retired. Every device reaches the same end at the same signed time.
    /// Returns how many expired.
    pub(crate) fn expire_unanswered_requests(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Result<usize, FriendPrivateDecisionError> {
        let account = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?
            .account_id();
        let mut expired = 0;
        let mut after = None;
        while expired < EXPIRY_SWEEP_REQUESTS {
            let page = self.app.store().relationships().oldest_pending_inbound(
                account,
                after,
                EXPIRY_SWEEP_REQUESTS,
            )?;
            for entry in &page.entries {
                if expired == EXPIRY_SWEEP_REQUESTS {
                    return Ok(expired);
                }
                let peer = entry.peer_account;
                let Some((request, created_at)) =
                    self.unanswered_request_created_at(account, peer)?
                else {
                    continue;
                };
                if now_ms.saturating_sub(created_at) < UNANSWERED_REQUEST_LIFETIME_MS {
                    return Ok(expired);
                }
                if self
                    .app
                    .store()
                    .relationships()
                    .forget_stranger_pair(account, peer)?
                {
                    self.app
                        .account_view_after_write(account)
                        .map_err(|error| end_friendship_error(error.into()))?;
                    self.app.notify_account_state_changed(account);
                    expired += 1;
                    continue;
                }
                self.apply(
                    device,
                    peer,
                    Some(request),
                    FriendPrivateDecisionKind::Ignored,
                    now_ms,
                    SettleWait::Wait,
                )?;
                self.retire_ended_settled(device, peer, now_ms, SettleWait::Wait)?;
                expired += 1;
            }
            match page.next_sequence {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        Ok(expired)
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
            let legacy = self.app.store().relationships().synced_inbound_order(
                account,
                self.app.action_slots.synced_eviction_cursor(account),
                128,
            )?;
            if legacy.evidence_revision != receipt.revision() {
                return Ok(false);
            }
            oldest = legacy.peer_accounts.iter().find_map(|peer| select(*peer));
            self.app
                .action_slots
                .set_synced_eviction_cursor(account, legacy.next_document_id);
        }
        let Some((peer, request)) = oldest else {
            self.app
                .action_slots
                .eviction_cursor(account, page.next_sequence);
            return Ok(false);
        };
        // NET-10: a stranger's pair is forgotten whole, so the replacement costs
        // no retired peer slot.
        if self
            .app
            .store()
            .relationships()
            .forget_stranger_pair(account, peer)?
        {
            budget.spend();
            self.app.action_slots.eviction_cursor(account, None);
            self.app
                .action_slots
                .set_synced_eviction_cursor(account, None);
            self.app
                .account_view_after_write(account)
                .map_err(|error| end_friendship_error(error.into()))?;
            self.app.notify_account_state_changed(account);
            return Ok(true);
        }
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
            .set_synced_eviction_cursor(account, None);
        Ok(self
            .retire_ended_settled(device, peer, now_ms, wait)?
            .is_some())
    }

    /// A full inbound window makes room for the current request by locally dropping the
    /// newest request of the source holding the most pending requests. It never signs an
    /// IGNORE or RETIRE, never drops a source's only request, and never touches `exclude`.
    pub(crate) fn evict_newest_pending_for_incoming(
        &self,
        exclude: AccountId,
    ) -> Result<bool, FriendPrivateDecisionError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?;
        Ok(self
            .app
            .store()
            .relationships()
            .evict_newest_pending_from_hot_source(identity.account_id(), exclude)?
            .is_some())
    }

    fn end_standing_friendships_current(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        created_at_ms: u64,
    ) -> Result<Vec<EndedFriendship>, FriendPrivateDecisionError> {
        // Take the one-ending lock before reading the view: a previous ending must be visible
        // here, or the same friendship is removed twice.
        let _ending = self
            .app
            .friendship_endings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?
            .account_id();
        let (view, _) = self
            .app
            .friend_view(account_id, SettleWait::Wait)
            .map_err(|error| end_friendship_error(error.into()))?;
        self.end_standing_friendships_in_view_locked(
            device,
            peer_account,
            created_at_ms,
            view.checkpoint(),
        )
    }

    fn end_standing_friendships_in_view_locked(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        created_at_ms: u64,
        checkpoint: &AccountViewCheckpoint,
    ) -> Result<Vec<EndedFriendship>, FriendPrivateDecisionError> {
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?
            .account_id();
        let standing = standing_friendships_in_view(self.app, checkpoint, account_id, peer_account)
            .map_err(end_friendship_error)?;
        self.end_standing_friendships_standing(device, peer_account, created_at_ms, standing)
    }

    /// Authors the removals of `standing` for one peer, with no view read of its own.
    fn end_standing_friendships_standing(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        created_at_ms: u64,
        standing: Vec<(RelationshipEventId, FriendRequestId)>,
    ) -> Result<Vec<EndedFriendship>, FriendPrivateDecisionError> {
        if standing.is_empty() {
            return Ok(Vec::new());
        }
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?
            .account_id();
        let local_card = self
            .app
            .prepared_local_hub_card(created_at_ms)?
            .ok_or(FriendPrivateDecisionError::LocalHubCardUnavailable)?;
        let authority = self
            .app
            .current_manifest_authority(account_id)
            .map_err(|error| end_friendship_error(error.into()))?;
        #[cfg(test)]
        crate::friend_test_hooks::here(crate::friend_test_hooks::Here::BetweenReads);
        self.app
            .friend_authoring()
            .end_friendship_standing(
                device,
                authority,
                local_card.card(),
                peer_account,
                created_at_ms,
                standing,
                &mut OsEntropy,
            )
            .map_err(end_friendship_error)
    }

    /// AP-1 over a whole pass (REL-3): one account-view evidence load finds every blocked or
    /// ignored peer's standing friendship, then every removal is authored as one batch. A
    /// removal written earlier in the batch therefore cannot make a later peer's evidence stale.
    pub(crate) fn author_owed_friendships_in_view(
        &self,
        device: &DeviceKeyBundle,
        checkpoint: &AccountViewCheckpoint,
        heads_by_peer: &BTreeMap<AccountId, Vec<TrustedRelationshipLaneHead>>,
        peers: &[AccountId],
        created_at_ms: u64,
    ) -> Result<usize, FriendPrivateDecisionError> {
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?
            .account_id();
        let mut endings = self
            .app
            .friendship_endings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
        let owing: Vec<_> = peers
            .iter()
            .copied()
            .filter(|peer| {
                contacts
                    .binary_search_by_key(peer, |contact| contact.peer_account)
                    .ok()
                    .and_then(|index| contacts.get(index))
                    .is_some_and(|contact| {
                        contact.state == ContactState::BLOCKED
                            || contact.state == ContactState::IGNORED
                    })
            })
            .collect();
        // A block learned from a sibling ends the pair's share handshake here too; the local
        // block path clears it directly and a retired pair does so in the retirement write.
        // One write for the pass, not one per blocked peer that holds no share row.
        self.app
            .store()
            .remove_dm_history_share_contacts(account_id, &owing)?;
        let standing = standing_friendships_for_peers(
            self.app,
            checkpoint,
            account_id,
            &owing,
            heads_by_peer,
            &mut endings,
        )
        .map_err(end_friendship_error)?;
        let mut written = 0;
        for (peer, standing) in standing {
            match self.end_standing_friendships_standing(device, peer, created_at_ms, standing) {
                Ok(ended) => written += ended.len(),
                Err(error) => tracing::warn!(
                    ?peer,
                    %error,
                    "owed friendship removal for one peer failed; the rest of the pass continues"
                ),
            }
        }
        Ok(written)
    }

    /// AP-1: the removal a block or an ignore owes. A block that beat an acceptance it had not
    /// seen -- a sibling accepted the request meanwhile -- leaves that friendship standing in
    /// public, so the peer would show a friend forever. After every applied account view, and
    /// once when the device binds, each blocked or ignored peer that still holds a standing
    /// friendship gets its ordinary removal, exactly as an explicit block sends it. Nothing is
    /// authored when no friendship stands; a removal already written stands in the view, so
    /// none is ever written twice. Returns how many removals it wrote.
    /// [`Self::end_owed_friendships_in_view`] over a view read at call time.
    #[cfg(test)]
    pub(crate) fn end_owed_friendships(
        &self,
        device: &DeviceKeyBundle,
        peer_account: AccountId,
        created_at_ms: u64,
    ) -> Result<usize, FriendPrivateDecisionError> {
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(FriendPrivateDecisionError::AccountNotInitialized)?
            .account_id();
        let (view, _) = self
            .app
            .friend_view(account_id, SettleWait::Wait)
            .map_err(|error| end_friendship_error(error.into()))?;
        let heads = crate::relationship_authoring::relationship_heads_by_peer(
            view.checkpoint(),
            account_id,
        );
        self.author_owed_friendships_in_view(
            device,
            view.checkpoint(),
            &heads,
            &[peer_account],
            created_at_ms,
        )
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
            let view = match self
                .app
                .behind_relationship_publications(account_id, || self.app.current_view(account_id))
            {
                // Lost to another evidence write: the next try rebuilds, as after a moved head.
                Err(error) if lost_view_publication(&error) => continue,
                prepared => prepared?,
            };
            let authoring = self.app.prepare_account_authoring(account_id)?;
            let target = authoring.core_authoring_target()?;
            let manifest = view.manifest();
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
                ext: Default::default(),
                version: WireVersion::new(),
                policy_kind: PrivateRelationshipPolicyCode::UNBLOCK,
                operation_parents: PrivateOperationParents::new(vec![blocked_operation_id])?,
                relationship_parents: PrivateRelationshipParents::new(Vec::new())?,
                body: PrivateRelationshipPolicyBody::new(encode_canonical_body(
                    &ContactUnblocked {
                        ext: Default::default(),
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
            let local = &operation;
            match self.app.local_documents().publish_at_governance_frontier(
                local,
                expected_head,
                manifest.id_body.governance_heads.as_slice(),
                descriptor,
                DocumentActor::new(device.device_id(), device.generation())?,
                DocumentLimits::production(),
            ) {
                Ok(_) => {
                    if self
                        .app
                        .account_block_after_write(account_id, peer_account)?
                        == Some(blocked_operation_id)
                    {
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
            let view = match self
                .app
                .settled_peer_read(account_id, peer_account, wait, || {
                    self.app.current_view(account_id)
                }) {
                // Lost to another evidence write: the next try rebuilds, as after a moved head.
                Err(error) if lost_view_publication(&error) => continue,
                prepared => prepared?,
            };
            let authoring = self.app.prepare_account_authoring(account_id)?;
            let target = authoring.core_authoring_target()?;
            let manifest = view.manifest();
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
            let context = decision_context(&view, peer_account, request_id, kind)?;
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
                FriendPrivateDecisionKind::Ignored | FriendPrivateDecisionKind::Removed => {
                    let (_, requested) = context
                        .request
                        .ok_or(FriendPrivateDecisionError::RelationshipUnavailable)?;
                    vec![requested]
                }
                FriendPrivateDecisionKind::Blocked => pair_request_events(
                    self.app,
                    account_id,
                    peer_account,
                    &view,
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
            let local = &operation;
            match self.app.local_documents().publish_at_governance_frontier(
                local,
                expected_head,
                manifest.id_body.governance_heads.as_slice(),
                descriptor,
                DocumentActor::new(device.device_id(), device.generation())?,
                DocumentLimits::production(),
            ) {
                Ok(_) => {
                    #[cfg(test)]
                    crate::friend_test_hooks::here(
                        crate::friend_test_hooks::Here::AfterDecisionPublish,
                    );
                    // The decision is durable now. A relationship publication
                    // in flight refuses ordinary rebuilds until it publishes
                    // its own view (SW-26: seed 3's decline met an acceptance
                    // being published), so the decision is then read from a
                    // fold of the same evidence; that publication publishes
                    // the view.
                    // A block is read back from the block index, one point read; an ignore
                    // or a removal reads the view.
                    let applied = match kind {
                        FriendPrivateDecisionKind::Ignored => decision_is_ignored(
                            self.app.account_view_after_write(account_id)?.checkpoint(),
                            peer_account,
                            operation.unsigned.operation_id,
                        ),
                        FriendPrivateDecisionKind::Blocked => {
                            self.app
                                .account_block_after_write(account_id, peer_account)?
                                == Some(operation.unsigned.operation_id)
                        }
                        FriendPrivateDecisionKind::Removed => !self
                            .app
                            .account_view_after_write(account_id)?
                            .checkpoint()
                            .snapshot
                            .id_body
                            .contacts
                            .as_slice()
                            .iter()
                            .any(|contact| {
                                contact.peer_account == peer_account
                                    && contact.state == ContactState::IGNORED
                                    && contact.request_id == request_id
                            }),
                    };
                    if !applied {
                        return Err(FriendPrivateDecisionError::OperationRejected);
                    }
                    // The user decided about this peer: the local drop marker from an
                    // earlier fair-window eviction is no longer needed.
                    self.app
                        .store()
                        .relationships()
                        .clear_evicted_inbound(account_id, peer_account)?;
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

/// Whether the account's private policy `policy` is a block that names no relationship
/// event: only such a block -- one taken against an account nothing stood with -- may end the
/// pair with a retirement; a block of a former friend keeps the pair.
fn block_names_no_relationship(
    sources: &[hub_store::AccountViewSourceChainEvidence],
    policy: Option<OperationId>,
) -> bool {
    sources
        .iter()
        .flat_map(|source| &source.operations)
        .filter(|operation| Some(operation.unsigned.operation_id) == policy)
        .any(|operation| {
            decode_canonical_body::<PrivateRelationshipPolicyPayload>(
                operation.unsigned.id_body.payload.as_slice(),
            )
            .is_ok_and(|policy| {
                policy.policy_kind == PrivateRelationshipPolicyCode::BLOCK
                    && policy.relationship_parents.is_empty()
            })
        })
}

/// A block names the winning requested node and authorized requests from both directions.
/// Nodes share the account-view authorizer and are grouped newest-first by their author.
fn pair_request_events(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    view: &hub_store::CurrentAccountView,
    winner: Option<RelationshipEventId>,
) -> Result<Vec<RelationshipEventId>, FriendPrivateDecisionError> {
    let authors = crate::account_view_publication::requested_parents(
        app.store(),
        local_account,
        peer_account,
        view,
    )
    .map_err(crate::RebuildAccountViewError::from)?;
    Ok(block_request_parents(winner, &authors))
}

/// The relationship parents of a block (plan slice S40b), from `winner` and
/// `authors`, each author's requests newest first, in deterministic author order:
/// `winner` first, if any, then round by round the next latest request of
/// every author, up to [`RELATIONSHIP_CAUSAL_PARENTS`], so one author's requests
/// cannot crowd out the latest crossing request of another author.
/// The result is sorted, as a policy's parents are;
/// empty for a pair that never held a request (plan slice S40c).
fn block_request_parents(
    winner: Option<RelationshipEventId>,
    authors: &[Vec<RelationshipEventId>],
) -> Vec<RelationshipEventId> {
    let mut named: Vec<RelationshipEventId> = winner.into_iter().collect();
    let deepest = authors.iter().map(Vec::len).max().unwrap_or(0);
    'rounds: for round in 0..deepest {
        for request in authors.iter().filter_map(|author| author.get(round)) {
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
    view: &hub_store::CurrentAccountView,
    peer_account: AccountId,
    supplied_request_id: Option<FriendRequestId>,
    kind: FriendPrivateDecisionKind,
) -> Result<DecisionContext, FriendPrivateDecisionError> {
    let contact = view.contact(peer_account);
    let requested = contact.and_then(|contact| contact.requested.as_ref());
    let request = contact
        .and_then(|contact| contact.request_id)
        .zip(requested.map(|requested| requested.event_id));
    if matches!(
        kind,
        FriendPrivateDecisionKind::Ignored | FriendPrivateDecisionKind::Removed
    ) {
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
        // A removed request leaves no contact to match; one still shown is not removed.
        FriendPrivateDecisionKind::Removed => false,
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
        FriendPrivateDecisionKind::Removed => state == Some(ContactState::IGNORED),
    };
    allowed
        .then_some(())
        .ok_or(FriendPrivateDecisionError::InvalidTransition)
}

fn validate_device(
    manifest: &hub_core::manifest::DeviceManifest,
    device: &DeviceKeyBundle,
) -> Result<(), FriendPrivateDecisionError> {
    crate::friend_ingress::check_local_device(manifest, device).map_err(|check| match check {
        crate::friend_ingress::LocalDeviceCheck::Inactive => {
            FriendPrivateDecisionError::LocalDeviceInactive
        }
        crate::friend_ingress::LocalDeviceCheck::KeyMismatch => {
            FriendPrivateDecisionError::LocalDeviceMismatch
        }
    })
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
                    ext: Default::default(),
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
                ext: Default::default(),
                version: WireVersion::new(),
                peer_account: context.peer_account,
                request_id: context.request.map(|(request_id, _)| request_id),
            })?,
        ),
        FriendPrivateDecisionKind::Removed => {
            let (request_id, requested_event_id) = context
                .request
                .ok_or(FriendPrivateDecisionError::RelationshipUnavailable)?;
            (
                PrivateRelationshipPolicyCode::EXPIRE,
                encode_canonical_body(&RequestExpired {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    request_id,
                    peer_account: context.peer_account,
                    requested_event_id,
                    ignored_operation_id: context.existing_policy,
                })?,
            )
        }
    };
    // An expiry of an ignored request names the ignore it ends.
    let operation_parents = match kind {
        FriendPrivateDecisionKind::Removed => context.existing_policy.into_iter().collect(),
        _ => Vec::new(),
    };
    let payload = PrivateRelationshipPolicyPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        policy_kind,
        operation_parents: PrivateOperationParents::new(operation_parents)?,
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
        ext: Default::default(),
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
    Mailbox(Box<hub_store::mailbox::MailboxError>),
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
#[path = "friend_private_decision/lifecycle_tests.rs"]
pub(crate) mod lifecycle_tests;

#[cfg(test)]
#[path = "friend_private_decision/block_tests.rs"]
mod block_tests;

#[cfg(test)]
#[path = "friend_private_decision/grant_revocation_tests.rs"]
mod grant_revocation_tests;
