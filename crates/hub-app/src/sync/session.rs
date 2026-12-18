use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::Instant,
};

use automerge::{
    ChangeHash,
    sync::{Capability, ChunkList, Message, MessageVersion, State},
};
use hub_core::{
    device_sync::{AutomergeMessageBytes, SyncBudget},
    device_sync::{AutomergeSyncMessage, SyncOpen},
    limits::{AUTOMERGE_SYNC_MESSAGE_BYTES, DOCUMENT_SYNC_HEADS},
    wire::{DocumentKind, WireVersion},
};
use hub_store::{
    MAX_PEER_SYNC_STATE_BYTES, PeerSyncKey, PeerSyncStateSnapshot, PeerSyncStateUpdate,
};

use super::{
    AccountDocumentDescriptor, AuthorizedPeerContext, DocumentActor, DocumentLimits,
    DocumentOwnerError, DocumentRegistry, DocumentRegistryError,
    cache::CachedUpdate,
    document::DocumentPersist,
    registry::{PeerDocument, canonical_heads},
};
use crate::{HubApp, RelationshipAccountCloseIntent, SyncAuthorityStateError};

mod mailbox;

#[derive(Clone)]
pub(super) struct OwnedDocumentContext {
    store: Arc<hub_store::Store>,
    document_cache: Arc<super::VerifiedDocumentCache>,
    document_owners: Arc<super::DocumentOwners>,
    authority: Arc<
        Mutex<std::collections::BTreeMap<hub_core::ids::AccountId, crate::AccountAuthorityState>>,
    >,
    delivery: crate::RelationshipDeliveryCoordinator,
    cpu_lane: Arc<super::cpu_lane::DocumentCpuLane>,
    own_devices_refresh: Arc<crate::own_devices::OwnDevicesRefreshState>,
}
impl OwnedDocumentContext {
    pub(super) fn from_app(app: &HubApp) -> Self {
        Self {
            store: app.shared_store(),
            document_cache: Arc::clone(&app.document_cache),
            document_owners: Arc::clone(&app.document_owners),
            authority: Arc::clone(&app.account_authority),
            delivery: app.relationship_delivery.clone(),
            cpu_lane: Arc::clone(&app.document_cpu_lane),
            own_devices_refresh: Arc::clone(&app.own_devices_refresh),
        }
    }
    pub(super) fn store(&self) -> &hub_store::Store {
        &self.store
    }
    pub(super) fn cpu_lane(&self) -> Arc<super::cpu_lane::DocumentCpuLane> {
        Arc::clone(&self.cpu_lane)
    }
    pub(super) fn revalidate_sync_peer(
        &self,
        context: &AuthorizedPeerContext,
    ) -> Result<(), SyncAuthorityStateError> {
        self.validated_sync_frontier(context).map(drop)
    }
    pub(super) fn validated_sync_frontier(
        &self,
        context: &AuthorizedPeerContext,
    ) -> Result<hub_store::PeerCommitAuthority, SyncAuthorityStateError> {
        crate::validated_sync_frontier_shared(&self.store, &self.authority, context)
    }
    pub(super) fn relationship_delivery(&self) -> &crate::RelationshipDeliveryCoordinator {
        &self.delivery
    }
    pub(super) fn document_owners(&self) -> &super::DocumentOwners {
        &self.document_owners
    }
}

pub struct DocumentSyncSession {
    core: Option<OwnedDocumentSyncSession>,
    last_progress: DocumentSyncProgress,
}

impl DocumentSyncSession {
    pub(crate) fn open(
        app: &HubApp,
        context: AuthorizedPeerContext,
        open: &SyncOpen,
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
        local_budget: SyncBudget,
    ) -> Result<Self, DocumentSyncSessionError> {
        let budget = app
            .validate_sync_open(&context, open, &descriptor, local_budget)?
            .get();
        let core = OwnedDocumentSyncSession::open(
            OwnedDocumentContext::from_app(app),
            context,
            descriptor,
            actor,
            limits,
            budget,
            Instant::now(),
        )?;
        let last_progress = core.progress();
        Ok(Self {
            core: Some(core),
            last_progress,
        })
    }

    pub(crate) async fn open_on_cpu(
        app: &HubApp,
        context: AuthorizedPeerContext,
        open: &SyncOpen,
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
        local_budget: SyncBudget,
    ) -> Result<Self, DocumentSyncSessionError> {
        let budget = app
            .validate_sync_open(&context, open, &descriptor, local_budget)?
            .get();
        let started = Instant::now();
        let deadline = started + std::time::Duration::from_millis(budget.max_session_duration_ms);
        let shared = OwnedDocumentContext::from_app(app);
        let admission = shared.cpu_lane.admit(deadline).await.map_err(cpu_error)?;
        app.revalidate_sync_peer(&context)?;
        let control = Arc::new(super::cpu_lane::JobControl::default());
        let mut cancellation = super::cpu_lane::CallerCancellation::new(Arc::clone(&control));
        let result = admission
            .run_until(deadline, move || {
                let mut core = OwnedDocumentSyncSession::open(
                    shared, context, descriptor, actor, limits, budget, started,
                )?;
                core.worker_control = Some(control);
                core.revalidate_turn()?;
                core.worker_control = None;
                Ok::<_, DocumentSyncSessionError>(core)
            })
            .await
            .map_err(cpu_error)?;
        let mut core = result?;
        core.revalidate_turn()?;
        cancellation.disarm();
        let last_progress = core.progress();
        Ok(Self {
            core: Some(core),
            last_progress,
        })
    }

    pub const fn progress(&self) -> DocumentSyncProgress {
        self.last_progress
    }
    fn core_mut(&mut self) -> Result<&mut OwnedDocumentSyncSession, DocumentSyncSessionError> {
        self.core
            .as_mut()
            .ok_or(DocumentSyncSessionError::SessionTerminated)
    }
    pub fn next_message(
        &mut self,
    ) -> Result<Option<AutomergeSyncMessage>, DocumentSyncSessionError> {
        let result = self.core_mut()?.next_message();
        self.last_progress = self.core.as_ref().unwrap().progress();
        result
    }
    pub fn receive_message(
        &mut self,
        incoming: &AutomergeSyncMessage,
    ) -> Result<DocumentSyncReceive, DocumentSyncSessionError> {
        let result = self.core_mut()?.receive_message(incoming);
        self.last_progress = self.core.as_ref().unwrap().progress();
        result
    }
    pub async fn next_message_on_cpu(
        &mut self,
    ) -> Result<Option<AutomergeSyncMessage>, DocumentSyncSessionError> {
        self.run_on_cpu(|core| core.next_message()).await
    }
    pub async fn receive_message_on_cpu(
        &mut self,
        incoming: AutomergeSyncMessage,
    ) -> Result<DocumentSyncReceive, DocumentSyncSessionError> {
        self.run_on_cpu(move |core| core.receive_message(&incoming))
            .await
    }
    async fn run_on_cpu<R: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut OwnedDocumentSyncSession) -> Result<R, DocumentSyncSessionError>
        + Send
        + 'static,
    ) -> Result<R, DocumentSyncSessionError> {
        self.core_mut()?.revalidate_turn()?;
        let core = self.core.as_ref().unwrap();
        let deadline = core.budget.deadline();
        let lane = Arc::clone(&core.app.cpu_lane);
        let admission = lane.admit(deadline).await.map_err(cpu_error)?;
        self.core_mut()?.revalidate_turn()?;
        // No history/state clone or snapshot allocation occurred before admission.
        let mut core = self.core.take().unwrap();
        self.last_progress = core.progress();
        let control = Arc::new(super::cpu_lane::JobControl::default());
        core.worker_control = Some(Arc::clone(&control));
        let mut cancellation = super::cpu_lane::CallerCancellation::new(control);
        let (core, result) = admission
            .run_until(deadline, move || {
                let result = work(&mut core);
                #[cfg(test)]
                if let Some(pause) = core.before_owner.as_ref() {
                    pause.finish();
                }
                core.worker_control = None;
                (core, result)
            })
            .await
            .map_err(cpu_error)?;
        self.last_progress = core.progress();
        self.core = Some(core);
        cancellation.disarm();
        // Sending/returning results also sees the fresh shared authority, not a
        // schema-cache or worker-start grant. Durable writes already had their CAS.
        match result {
            Ok(value) => {
                self.core_mut()?.revalidate_turn()?;
                Ok(value)
            }
            Err(error) => Err(error),
        }
    }
}

fn cpu_error(_: super::cpu_lane::CpuLaneError) -> DocumentSyncSessionError {
    DocumentSyncSessionError::CpuUnavailable
}

struct OwnedDocumentSyncSession {
    app: OwnedDocumentContext,
    context: AuthorizedPeerContext,
    descriptor: AccountDocumentDescriptor,
    actor: DocumentActor,
    limits: DocumentLimits,
    owner: Arc<Mutex<()>>,
    peer_key: PeerSyncKey,
    peer_state: State,
    peer_state_revision: Option<u64>,
    budget: SessionBudget,
    schema_rejected_messages: u32,
    // Held for the session. If caller rebuilds after session drop, atomic
    // checkpoint invalidation keeps generic delivery closed in that gap.
    account_close_intent: Option<RelationshipAccountCloseIntent>,
    worker_control: Option<Arc<super::cpu_lane::JobControl>>,
    mailbox: Option<mailbox::MailboxExchange>,
    #[cfg(test)]
    before_owner: Option<Arc<WorkerCommitPause>>,
}

impl OwnedDocumentSyncSession {
    pub(super) fn revalidate_turn(&mut self) -> Result<(), DocumentSyncSessionError> {
        self.ensure_active()?;
        self.budget.ensure_time()?;
        self.app.revalidate_sync_peer(&self.context)?;
        Ok(())
    }
    pub(crate) fn open(
        app: OwnedDocumentContext,
        context: AuthorizedPeerContext,
        descriptor: AccountDocumentDescriptor,
        actor: DocumentActor,
        limits: DocumentLimits,
        budget: SyncBudget,
        started_at: Instant,
    ) -> Result<Self, DocumentSyncSessionError> {
        let peer_key = PeerSyncKey::new(
            context.account_id(),
            descriptor.document_id,
            context.peer_device_id(),
            context.peer_device_generation(),
        )?;
        let owner = app
            .document_owners
            .owner(descriptor.account_id, descriptor.document_id)
            .map_err(DocumentSyncSessionError::from)?;
        let (peer_state, peer_state_revision) = {
            let _guard = owner
                .lock()
                .map_err(|_| DocumentSyncSessionError::DocumentOwnerUnavailable)?;
            app.revalidate_sync_peer(&context)?;
            let registry = DocumentRegistry::cached(app.store(), &app.document_cache);
            let stored_state = registry.with_peer_document(
                &descriptor,
                &actor,
                limits,
                peer_key,
                None,
                |peer| (peer.peer_state, CachedUpdate::Unchanged),
            )?;
            load_peer_state(stored_state)?
        };
        Ok(Self {
            app,
            context,
            descriptor,
            actor,
            limits,
            owner,
            peer_key,
            peer_state,
            peer_state_revision,
            budget: SessionBudget::new(budget, started_at),
            schema_rejected_messages: 0,
            account_close_intent: None,
            worker_control: None,
            mailbox: None,
            #[cfg(test)]
            before_owner: None,
        })
    }

    #[must_use]
    pub const fn progress(&self) -> DocumentSyncProgress {
        DocumentSyncProgress {
            transferred_bytes: self.budget.transferred_bytes,
            processed_changes: self.budget.processed_changes,
            schema_rejected_messages: self.schema_rejected_messages,
        }
    }

    pub fn next_message(
        &mut self,
    ) -> Result<Option<AutomergeSyncMessage>, DocumentSyncSessionError> {
        self.ensure_active()?;
        self.budget.ensure_time()?;
        let owner = Arc::clone(&self.owner);
        let _guard = owner
            .lock()
            .map_err(|_| DocumentSyncSessionError::DocumentOwnerUnavailable)?;
        self.app.revalidate_sync_peer(&self.context)?;
        let registry = DocumentRegistry::cached(self.app.store(), &self.app.document_cache);
        let mut candidate_state = self.peer_state.clone();
        let sent_before = candidate_state.sent_hashes.clone();
        let message = registry.with_peer_document(
            &self.descriptor,
            &self.actor,
            self.limits,
            self.peer_key,
            None,
            |peer| {
                let message = self
                    .ensure_peer_revision(peer.peer_state.as_ref())
                    .map(|()| peer.document.generate_sync_message(&mut candidate_state));
                (message, CachedUpdate::Unchanged)
            },
        )??;
        let Some(message) = message else {
            self.peer_state = candidate_state;
            return Ok(None);
        };
        if message.version != MessageVersion::V1 {
            return Err(DocumentSyncSessionError::UnsupportedAutomergeMessageVersion);
        }
        let encoded = encode_bounded_message(
            message,
            &mut candidate_state,
            &sent_before,
            self.budget.message_byte_cap(),
        );
        let sent_changes = candidate_state.sent_hashes.difference(&sent_before).count();
        let next = self.budget.next(encoded.len(), sent_changes)?;
        self.budget.ensure_time()?;
        let message = AutomergeMessageBytes::new(encoded)
            .map_err(|_| DocumentSyncSessionError::MessageBytesExceeded)?;
        self.peer_state = candidate_state;
        self.budget.commit(next);
        Ok(Some(AutomergeSyncMessage {
            ext: Default::default(),
            version: WireVersion::new(),
            message,
        }))
    }

    pub fn receive_message(
        &mut self,
        incoming: &AutomergeSyncMessage,
    ) -> Result<DocumentSyncReceive, DocumentSyncSessionError> {
        // Preparation runs outside the owner lock; document changes apply in
        // place under it. Another writer may commit in between without
        // changing this peer's sync state. Reapply the same input to the fresh
        // durable document, charging and revalidating every attempt; never
        // retry a peer-state or authority conflict.
        const MAX_RECEIVE_ATTEMPTS: usize = 4;
        for attempt in 0..MAX_RECEIVE_ATTEMPTS {
            let prepared = self.prepare_receive(incoming)?;
            match self.commit_receive(prepared) {
                Err(DocumentSyncSessionError::Registry(DocumentRegistryError::Store(
                    hub_store::DocumentStoreError::DocumentConflict { .. },
                )))
                | Err(DocumentSyncSessionError::Store(
                    hub_store::DocumentStoreError::DocumentConflict { .. },
                )) if attempt + 1 < MAX_RECEIVE_ATTEMPTS => continue,
                result => return result,
            }
        }
        unreachable!("the final receive attempt returns its result")
    }

    pub(super) fn prepare_receive(
        &mut self,
        incoming: &AutomergeSyncMessage,
    ) -> Result<PreparedDocumentReceive, DocumentSyncSessionError> {
        self.ensure_active()?;
        self.budget.ensure_time()?;
        self.app.revalidate_sync_peer(&self.context)?;
        let encoded = incoming.message.as_slice();
        self.budget.charge_bytes(encoded.len())?;
        let message =
            decode_message_exact(encoded, self.budget.limits.max_session_changes as usize)?;
        let wire_changes = message.changes.len();
        self.budget.ensure_change_capacity(wire_changes)?;

        self.app.revalidate_sync_peer(&self.context)?;
        let registry = DocumentRegistry::cached(self.app.store(), &self.app.document_cache);
        let mut state_only = self.peer_state.clone();
        if let Some((summary, stored_state, metrics)) = registry.receive_state_only_from_cache(
            &self.descriptor,
            &self.actor,
            self.limits,
            self.peer_key,
            &mut state_only,
            &message,
        )? {
            self.ensure_peer_revision(stored_state.as_ref())?;
            state_only.their_capabilities = Some(vec![Capability::MessageV1]);
            let bytes = encode_state_checked(&state_only)?;
            self.budget.ensure_time()?;
            return Ok(PreparedDocumentReceive::StateOnly {
                summary,
                metrics,
                state: Box::new(state_only),
                bytes,
            });
        }
        let preloaded =
            registry.preload(&self.descriptor, &self.actor, self.limits, self.peer_key)?;
        self.budget.ensure_time()?;
        Ok(PreparedDocumentReceive::Changes {
            message,
            wire_changes,
            preloaded: preloaded.map(Box::new),
        })
    }

    pub(super) fn commit_receive(
        &mut self,
        prepared: PreparedDocumentReceive,
    ) -> Result<DocumentSyncReceive, DocumentSyncSessionError> {
        #[cfg(test)]
        if let Some(pause) = self.before_owner.as_ref() {
            pause.wait();
        }
        let owner = Arc::clone(&self.owner);
        let _guard = owner
            .lock()
            .map_err(|_| DocumentSyncSessionError::DocumentOwnerUnavailable)?;
        self.revalidate_turn()?;
        // Owned handles keep the registry borrow apart from this session's
        // own accounting while the owner-locked document is updated in place.
        let app = self.app.clone();
        let registry = DocumentRegistry::cached(app.store(), &app.document_cache);
        let expected_authority = self.app.validated_sync_frontier(&self.context)?;
        let (message, wire_changes, preloaded) = match prepared {
            PreparedDocumentReceive::StateOnly {
                summary,
                metrics,
                state,
                bytes,
            } => {
                let _commit_admission = self.admit_commit()?;
                let committed = registry.commit_cached_peer_state(
                    &summary,
                    &expected_authority,
                    &PeerSyncStateUpdate {
                        key: self.peer_key,
                        expected_revision: self.peer_state_revision,
                        bytes,
                    },
                )?;
                self.peer_state = *state;
                self.peer_state_revision = Some(committed.revision);
                return Ok(DocumentSyncReceive {
                    applied_changes: 0,
                    document_revision: summary.revision,
                    heads: summary.heads,
                    metrics,
                });
            }
            PreparedDocumentReceive::Changes {
                message,
                wire_changes,
                preloaded,
            } => (message, wire_changes, preloaded.map(|document| *document)),
        };
        let descriptor = self.descriptor.clone();
        let actor = self.actor.clone();
        registry.with_peer_document(
            &descriptor,
            &actor,
            self.limits,
            self.peer_key,
            preloaded,
            |peer| {
                self.receive_in_place(&registry, peer, message, wire_changes, &expected_authority)
            },
        )?
    }

    /// Applies, validates and commits one message on the owner-locked document.
    /// A failure after the document was touched discards it: neither the store
    /// nor the cache ever sees an unvalidated or uncommitted document.
    fn receive_in_place(
        &mut self,
        registry: &DocumentRegistry<'_>,
        peer: PeerDocument<'_>,
        message: Message,
        wire_changes: usize,
        expected_authority: &hub_store::PeerCommitAuthority,
    ) -> (
        Result<DocumentSyncReceive, DocumentSyncSessionError>,
        CachedUpdate,
    ) {
        if let Err(error) = self.ensure_peer_revision(peer.peer_state.as_ref()) {
            return (Err(error), CachedUpdate::Unchanged);
        }
        let mut candidate_state = self.peer_state.clone();
        let received = match peer.document.receive_sync_message_checked(
            &mut candidate_state,
            message,
            peer.summary.map(|summary| summary.byte_len),
            peer.summary.is_some() && self.app.document_cache.enabled(),
            || {
                self.ensure_active()
                    .map_err(|_| super::DocumentError::WorkDeadline)?;
                if Instant::now() >= self.budget.deadline() {
                    return Err(super::DocumentError::WorkDeadline);
                }
                Ok(())
            },
        ) {
            Ok(received) => received,
            Err(error) => {
                self.app
                    .document_cache
                    .candidate_validation_work(error.validation_work);
                self.schema_rejected_messages = self.schema_rejected_messages.saturating_add(1);
                let result = self
                    .budget
                    .charge_changes(wire_changes.max(error.processed_changes))
                    .map_err(DocumentSyncSessionError::from)
                    .and(Err(DocumentSyncSessionError::Document(*error.error)));
                return (result, CachedUpdate::Discard);
            }
        };
        self.app
            .document_cache
            .candidate_validation_work(received.validation_work);
        self.app.document_cache.candidate_work(
            received.full_extracted_changes,
            received.serialized_bytes,
            matches!(received.persist, Some(DocumentPersist::Replace(_))),
        );
        let result = self.commit_in_place(
            registry,
            peer.document,
            peer.summary,
            received,
            wire_changes,
            candidate_state,
            expected_authority,
        );
        match result {
            Ok((receive, update)) => (Ok(receive), update),
            Err(error) => (Err(error), CachedUpdate::Discard),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_in_place(
        &mut self,
        registry: &DocumentRegistry<'_>,
        document: &mut super::SignedOpDocument,
        summary: Option<&hub_store::DocumentSummary>,
        received: super::document::CandidateReceive,
        wire_changes: usize,
        mut candidate_state: State,
        expected_authority: &hub_store::PeerCommitAuthority,
    ) -> Result<(DocumentSyncReceive, CachedUpdate), DocumentSyncSessionError> {
        let applied_changes = received.processed_changes;
        self.budget
            .charge_changes(wire_changes.max(applied_changes))?;
        candidate_state.their_capabilities = Some(vec![Capability::MessageV1]);
        let state_bytes = encode_state_checked(&candidate_state)?;
        self.budget.ensure_time()?;
        let _commit_admission = self.admit_commit()?;
        #[cfg(test)]
        run_commit_admitted_hook(&self.app);
        let peer_update = PeerSyncStateUpdate {
            key: self.peer_key,
            expected_revision: self.peer_state_revision,
            bytes: state_bytes,
        };
        let close_intent = (received.document_changed
            && self.descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE
            && self.account_close_intent.is_none())
        .then(|| begin_account_core_close(&self.app, self.descriptor.account_id));
        let (summary, committed_state, update) = match received.persist {
            None => {
                let summary = summary.ok_or(DocumentRegistryError::CommitNeedsPersistedDocument)?;
                let committed =
                    registry.commit_cached_peer_state(summary, expected_authority, &peer_update)?;
                (summary.clone(), committed, CachedUpdate::Unchanged)
            }
            Some(persist) => {
                let (summary, committed) = registry.commit_peer_receive(
                    document,
                    summary,
                    persist,
                    expected_authority,
                    &peer_update,
                )?;
                let update = CachedUpdate::Committed(summary.clone());
                (summary, committed, update)
            }
        };
        if applied_changes > 0 && self.descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE
        {
            self.app
                .own_devices_refresh
                .note_changed(self.descriptor.account_id);
        }
        if let Some(close_intent) = close_intent {
            self.account_close_intent = Some(close_intent);
        }
        self.peer_state = candidate_state;
        self.peer_state_revision = Some(committed_state.revision);
        let receive = DocumentSyncReceive {
            applied_changes: u32::try_from(applied_changes)
                .map_err(|_| DocumentSyncSessionError::SessionChangesExceeded)?,
            document_revision: summary.revision,
            heads: canonical_heads(document.heads()),
            metrics: received.metrics,
        };
        Ok((receive, update))
    }

    fn admit_commit(
        &self,
    ) -> Result<Option<super::cpu_lane::CommitAdmission>, DocumentSyncSessionError> {
        self.worker_control
            .as_ref()
            .map(|control| control.admit_commit().map_err(cpu_error))
            .transpose()
    }

    fn ensure_peer_revision(
        &self,
        stored: Option<&PeerSyncStateSnapshot>,
    ) -> Result<(), DocumentSyncSessionError> {
        let actual = stored.map(|state| state.revision);
        if actual != self.peer_state_revision {
            return Err(DocumentSyncSessionError::PeerStateChanged {
                expected: self.peer_state_revision,
                actual,
            });
        }
        Ok(())
    }

    fn ensure_active(&self) -> Result<(), DocumentSyncSessionError> {
        if self
            .worker_control
            .as_ref()
            .is_some_and(|control| control.cancelled())
        {
            return Err(DocumentSyncSessionError::CpuUnavailable);
        }
        Ok(self.budget.ensure_active()?)
    }
}

/// One sync session's negotiated budget and what it used so far, shared by the account and
/// relationship sessions (code review app-sync-dm #16). A violation leaves the session terminal
/// with the exceeded total at its limit.
pub(super) struct SessionBudget {
    pub(super) limits: SyncBudget,
    started_at: Instant,
    pub(super) transferred_bytes: u64,
    pub(super) processed_changes: u32,
    terminal: bool,
}

/// Which part of a [`SessionBudget`] a session ran out of.
#[derive(Debug)]
pub(super) enum BudgetExceeded {
    MessageBytes,
    SessionBytes,
    SessionChanges,
    Expired,
    Terminated,
}

impl SessionBudget {
    pub(super) const fn new(limits: SyncBudget, started_at: Instant) -> Self {
        Self {
            limits,
            started_at,
            transferred_bytes: 0,
            processed_changes: 0,
            terminal: false,
        }
    }

    /// The largest encoded message this session may send: the negotiated budget, never above
    /// the wire bound.
    pub(super) fn message_byte_cap(&self) -> usize {
        (self.limits.max_message_bytes as usize).min(AUTOMERGE_SYNC_MESSAGE_BYTES)
    }

    pub(super) fn deadline(&self) -> Instant {
        self.started_at + std::time::Duration::from_millis(self.limits.max_session_duration_ms)
    }

    pub(super) const fn ensure_active(&self) -> Result<(), BudgetExceeded> {
        if self.terminal {
            return Err(BudgetExceeded::Terminated);
        }
        Ok(())
    }

    pub(super) fn ensure_time(&self) -> Result<(), BudgetExceeded> {
        let elapsed_ms = u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        if elapsed_ms > self.limits.max_session_duration_ms {
            return Err(BudgetExceeded::Expired);
        }
        Ok(())
    }

    /// The totals after sending `bytes` and `changes`, charged only by [`Self::commit`].
    pub(super) fn next(
        &mut self,
        bytes: usize,
        changes: usize,
    ) -> Result<(u64, u32), BudgetExceeded> {
        let next = (|| {
            if bytes > self.limits.max_message_bytes as usize {
                return Err(BudgetExceeded::MessageBytes);
            }
            let next_bytes = u64::try_from(bytes)
                .ok()
                .and_then(|bytes| self.transferred_bytes.checked_add(bytes))
                .filter(|total| *total <= self.limits.max_session_bytes)
                .ok_or(BudgetExceeded::SessionBytes)?;
            let next_changes = u32::try_from(changes)
                .ok()
                .and_then(|changes| self.processed_changes.checked_add(changes))
                .filter(|total| *total <= self.limits.max_session_changes)
                .ok_or(BudgetExceeded::SessionChanges)?;
            Ok((next_bytes, next_changes))
        })();
        self.terminal |= next.is_err();
        next
    }

    pub(super) const fn commit(&mut self, (bytes, changes): (u64, u32)) {
        self.transferred_bytes = bytes;
        self.processed_changes = changes;
    }

    pub(super) fn charge_bytes(&mut self, bytes: usize) -> Result<(), BudgetExceeded> {
        let next = u64::try_from(bytes)
            .ok()
            .and_then(|bytes| self.transferred_bytes.checked_add(bytes))
            .filter(|total| *total <= self.limits.max_session_bytes);
        match next {
            Some(next) if bytes <= self.limits.max_message_bytes as usize => {
                self.transferred_bytes = next;
                Ok(())
            }
            _ => {
                self.terminal = true;
                self.transferred_bytes = self.limits.max_session_bytes;
                Err(if bytes > self.limits.max_message_bytes as usize {
                    BudgetExceeded::MessageBytes
                } else {
                    BudgetExceeded::SessionBytes
                })
            }
        }
    }

    pub(super) fn charge_changes(&mut self, changes: usize) -> Result<(), BudgetExceeded> {
        let next = u32::try_from(changes)
            .ok()
            .and_then(|changes| self.processed_changes.checked_add(changes))
            .filter(|total| *total <= self.limits.max_session_changes);
        let Some(next) = next else {
            self.terminal = true;
            self.processed_changes = self.limits.max_session_changes;
            return Err(BudgetExceeded::SessionChanges);
        };
        self.processed_changes = next;
        Ok(())
    }

    pub(super) fn ensure_change_capacity(&mut self, changes: usize) -> Result<(), BudgetExceeded> {
        let remaining = self
            .limits
            .max_session_changes
            .saturating_sub(self.processed_changes) as usize;
        if changes > remaining {
            self.terminal = true;
            self.processed_changes = self.limits.max_session_changes;
            return Err(BudgetExceeded::SessionChanges);
        }
        Ok(())
    }
}

impl From<BudgetExceeded> for DocumentSyncSessionError {
    fn from(exceeded: BudgetExceeded) -> Self {
        match exceeded {
            BudgetExceeded::MessageBytes => Self::MessageBytesExceeded,
            BudgetExceeded::SessionBytes => Self::SessionBytesExceeded,
            BudgetExceeded::SessionChanges => Self::SessionChangesExceeded,
            BudgetExceeded::Expired => Self::SessionExpired,
            BudgetExceeded::Terminated => Self::SessionTerminated,
        }
    }
}

fn begin_account_core_close(
    app: &OwnedDocumentContext,
    account_id: hub_core::ids::AccountId,
) -> RelationshipAccountCloseIntent {
    app.relationship_delivery()
        .begin_close_for_local(account_id)
}

pub(super) fn load_peer_state(
    stored: Option<PeerSyncStateSnapshot>,
) -> Result<(State, Option<u64>), DocumentSyncSessionError> {
    match stored {
        Some(stored) => Ok((decode_state_exact(&stored.bytes)?, Some(stored.revision))),
        None => Ok((State::new(), None)),
    }
}

pub(super) fn decode_state_exact(bytes: &[u8]) -> Result<State, DocumentSyncSessionError> {
    if bytes.len() > MAX_PEER_SYNC_STATE_BYTES {
        return Err(DocumentSyncSessionError::InvalidPersistedPeerState);
    }
    let state =
        State::decode(bytes).map_err(|_| DocumentSyncSessionError::InvalidPersistedPeerState)?;
    validate_hashes(&state.shared_heads, DOCUMENT_SYNC_HEADS)
        .map_err(|_| DocumentSyncSessionError::InvalidPersistedPeerState)?;
    if state.encode() != bytes {
        return Err(DocumentSyncSessionError::InvalidPersistedPeerState);
    }
    Ok(state)
}

pub(super) fn encode_state_checked(state: &State) -> Result<Vec<u8>, DocumentSyncSessionError> {
    validate_hashes(&state.shared_heads, DOCUMENT_SYNC_HEADS)
        .map_err(|_| DocumentSyncSessionError::InvalidPersistedPeerState)?;
    let encoded = state.encode();
    if encoded.len() > MAX_PEER_SYNC_STATE_BYTES {
        return Err(DocumentSyncSessionError::InvalidPersistedPeerState);
    }
    Ok(encoded)
}

pub(super) fn decode_message_exact(
    bytes: &[u8],
    hash_limit: usize,
) -> Result<Message, DocumentSyncSessionError> {
    if bytes.len() > AUTOMERGE_SYNC_MESSAGE_BYTES {
        return Err(DocumentSyncSessionError::MessageMetadataExceeded);
    }
    let message =
        Message::decode(bytes).map_err(|_| DocumentSyncSessionError::InvalidAutomergeMessage)?;
    if message.version != MessageVersion::V1 {
        return Err(DocumentSyncSessionError::UnsupportedAutomergeMessageVersion);
    }
    validate_hashes(&message.heads, hash_limit)?;
    validate_hashes(&message.need, hash_limit)?;
    if message.have.len() > hash_limit {
        return Err(DocumentSyncSessionError::MessageMetadataExceeded);
    }
    for have in &message.have {
        validate_hashes(&have.last_sync, hash_limit)?;
        validate_bloom(&have.bloom.to_bytes())?;
    }
    if message.clone().encode() != bytes {
        return Err(DocumentSyncSessionError::InvalidAutomergeMessage);
    }
    Ok(message)
}

/// Automerge 0.10 generates ten bits per entry and seven probes. Empty filters
/// have no encoding. Bound capacity as well: upstream probe arithmetic uses u32.
fn validate_bloom(mut bytes: &[u8]) -> Result<(), DocumentSyncSessionError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let invalid = || DocumentSyncSessionError::MessageMetadataExceeded;
    let mut parameter = || -> Option<u32> {
        let mut value = 0_u32;
        for shift in (0..35).step_by(7) {
            let (&byte, rest) = bytes.split_first()?;
            bytes = rest;
            if shift == 28 && byte > 15 {
                return None;
            }
            value |= u32::from(byte & 127) << shift;
            if byte & 128 == 0 {
                return Some(value);
            }
        }
        None
    };
    let entries = parameter().ok_or_else(invalid)?;
    let bits_per_entry = parameter().ok_or_else(invalid)?;
    let probes = parameter().ok_or_else(invalid)?;
    let bits = entries.checked_mul(bits_per_entry).ok_or_else(invalid)?;
    let capacity = bits.checked_add(7).ok_or_else(invalid)? / 8;
    if entries == 0
        || bits_per_entry != 10
        || probes != 7
        || capacity as usize > AUTOMERGE_SYNC_MESSAGE_BYTES
        || bytes.len() != capacity as usize
    {
        return Err(invalid());
    }
    Ok(())
}

/// Encodes a generated V1 `message`, keeping only as many of its changes as fit `max_bytes`.
///
/// A backlog larger than one wire message then arrives over several rounds: the kept changes
/// are a dependency-closed prefix in causal order, `state` records only those as sent, and the
/// peer's next message asks for the rest. A message that fits, or whose first change alone
/// cannot fit, is encoded unchanged so the session budget rejects only the latter.
pub(super) fn encode_bounded_message(
    mut message: Message,
    state: &mut State,
    sent_before: &BTreeSet<ChangeHash>,
    max_bytes: usize,
) -> Vec<u8> {
    let chunk_bytes = |chunk: &[u8]| leb128_len(chunk.len()) + chunk.len();
    let changes = std::mem::replace(&mut message.changes, ChunkList::empty());
    let chunks = changes.iter().collect::<Vec<_>>();
    // The empty envelope already holds a one-byte change count.
    let envelope_bytes = message.clone().encode().len() - 1;
    let full_bytes = envelope_bytes
        + leb128_len(chunks.len())
        + chunks.iter().map(|chunk| chunk_bytes(chunk)).sum::<usize>();
    let ordered = (full_bytes > max_bytes)
        .then(|| causal_order(&chunks))
        .flatten();
    let Some(ordered) = ordered else {
        drop(chunks);
        message.changes = changes;
        return message.encode();
    };
    let mut kept = Vec::new();
    let mut kept_bytes = envelope_bytes;
    for (position, hash) in ordered {
        let next = kept_bytes + chunk_bytes(chunks[position]);
        if next + leb128_len(kept.len() + 1) > max_bytes {
            break;
        }
        kept_bytes = next;
        kept.push((position, hash));
    }
    if kept.is_empty() {
        drop(chunks);
        message.changes = changes;
        return message.encode();
    }
    state.sent_hashes.clone_from(sent_before);
    state.sent_hashes.extend(kept.iter().map(|(_, hash)| *hash));
    message.changes = ChunkList::from(
        kept.iter()
            .map(|(position, _)| chunks[*position].to_vec())
            .collect::<Vec<_>>(),
    );
    message.encode()
}

/// The chunks' positions and change hashes in a causal order that keeps their original order
/// where it can, or `None` if a chunk does not parse.
fn causal_order(chunks: &[&[u8]]) -> Option<Vec<(usize, ChangeHash)>> {
    let changes = chunks
        .iter()
        .map(|chunk| automerge::Change::from_bytes(chunk.to_vec()).ok())
        .collect::<Option<Vec<_>>>()?;
    let positions = changes
        .iter()
        .enumerate()
        .map(|(position, change)| (change.hash(), position))
        .collect::<HashMap<_, _>>();
    let mut waiting = vec![0_usize; changes.len()];
    let mut dependents = vec![Vec::new(); changes.len()];
    for (position, change) in changes.iter().enumerate() {
        for dependency in change.deps() {
            if let Some(&parent) = positions.get(dependency) {
                waiting[position] += 1;
                dependents[parent].push(position);
            }
        }
    }
    let mut ready = waiting
        .iter()
        .enumerate()
        .filter(|(_, count)| **count == 0)
        .map(|(position, _)| position)
        .collect::<BTreeSet<_>>();
    let mut order = Vec::with_capacity(changes.len());
    while let Some(position) = ready.pop_first() {
        order.push((position, changes[position].hash()));
        for &dependent in &dependents[position] {
            waiting[dependent] -= 1;
            if waiting[dependent] == 0 {
                ready.insert(dependent);
            }
        }
    }
    Some(order)
}

/// The LEB128 length of `value`, as Automerge frames counts and chunk lengths.
const fn leb128_len(value: usize) -> usize {
    let bits = usize::BITS - (value | 1).leading_zeros();
    bits.div_ceil(7) as usize
}

fn validate_hashes(hashes: &[ChangeHash], limit: usize) -> Result<(), DocumentSyncSessionError> {
    if hashes.len() > limit || hashes.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(DocumentSyncSessionError::MessageMetadataExceeded);
    }
    Ok(())
}

#[cfg(test)]
type CommitAdmittedHook = Box<dyn FnOnce() + Send + 'static>;
#[cfg(test)]
static COMMIT_ADMITTED_HOOKS: std::sync::OnceLock<
    Mutex<std::collections::BTreeMap<usize, CommitAdmittedHook>>,
> = std::sync::OnceLock::new();

/// Test-only: runs `hook` inside the document-sync worker after a write commit is admitted,
/// before the write proceeds.
#[cfg(test)]
pub(crate) fn set_commit_admitted_hook_for_app(
    app: &HubApp,
    hook: impl FnOnce() + Send + 'static,
) {
    let key = app.store() as *const hub_store::Store as usize;
    COMMIT_ADMITTED_HOOKS
        .get_or_init(|| Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("commit admitted test hook lock")
        .insert(key, Box::new(hook));
}

#[cfg(test)]
fn run_commit_admitted_hook(app: &OwnedDocumentContext) {
    let key = app.store() as *const hub_store::Store as usize;
    let hook = COMMIT_ADMITTED_HOOKS
        .get_or_init(|| Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("commit admitted test hook lock")
        .remove(&key);
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(test)]
pub(super) struct WorkerCommitPause {
    pub(super) entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    pub(super) proceed: Mutex<std::sync::mpsc::Receiver<()>>,
    pub(super) finished: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}
#[cfg(test)]
impl WorkerCommitPause {
    pub(super) fn wait(&self) {
        if let Some(signal) = self.entered.lock().unwrap().take() {
            let _ = signal.send(());
            self.proceed
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
        }
    }
    pub(super) fn finish(&self) {
        if let Some(signal) = self.finished.lock().unwrap().take() {
            let _ = signal.send(());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentSyncProgress {
    pub transferred_bytes: u64,
    pub processed_changes: u32,
    pub schema_rejected_messages: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSyncReceive {
    pub applied_changes: u32,
    pub document_revision: u64,
    pub heads: Vec<[u8; 32]>,
    pub metrics: super::DocumentMetrics,
}

pub(super) enum PreparedDocumentReceive {
    StateOnly {
        summary: hub_store::DocumentSummary,
        metrics: super::DocumentMetrics,
        state: Box<State>,
        bytes: Vec<u8>,
    },
    /// Decoded document changes, applied only under the owner lock to the
    /// cached document or to one preloaded outside it at the current summary.
    Changes {
        message: Message,
        wire_changes: usize,
        preloaded: Option<Box<super::registry::PreloadedDocument>>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum DocumentSyncSessionError {
    #[error(transparent)]
    Mailbox(Box<hub_store::mailbox::MailboxError>),
    #[error("account document CPU work is temporarily unavailable")]
    CpuUnavailable,
    #[error("document owner is unavailable")]
    DocumentOwnerUnavailable,
    #[error("persisted peer sync state is invalid or noncanonical")]
    InvalidPersistedPeerState,
    #[error("Automerge sync message is invalid or noncanonical")]
    InvalidAutomergeMessage,
    #[error("Automerge V2 compressed-document sync messages are not accepted")]
    UnsupportedAutomergeMessageVersion,
    #[error("Automerge sync message metadata exceeds the session change budget")]
    MessageMetadataExceeded,
    #[error("Automerge sync message exceeds the negotiated message-byte budget")]
    MessageBytesExceeded,
    #[error("sync session exceeds the negotiated transferred-byte budget")]
    SessionBytesExceeded,
    #[error("sync session exceeds the negotiated change budget")]
    SessionChangesExceeded,
    #[error("sync session exceeds the negotiated duration budget")]
    SessionExpired,
    #[error("sync session is terminal after a budget violation")]
    SessionTerminated,
    #[error("peer sync state changed concurrently: expected {expected:?}, actual {actual:?}")]
    PeerStateChanged {
        expected: Option<u64>,
        actual: Option<u64>,
    },
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
    #[error(transparent)]
    Registry(#[from] DocumentRegistryError),
    #[error(transparent)]
    Document(#[from] super::DocumentError),
    #[error(transparent)]
    Store(#[from] hub_store::DocumentStoreError),
}

impl From<hub_store::mailbox::MailboxError> for DocumentSyncSessionError {
    fn from(error: hub_store::mailbox::MailboxError) -> Self {
        Self::Mailbox(Box::new(error))
    }
}

impl From<DocumentOwnerError> for DocumentSyncSessionError {
    fn from(_: DocumentOwnerError) -> Self {
        Self::DocumentOwnerUnavailable
    }
}

#[cfg(test)]
mod tests {
    use automerge::{AutoCommit, ROOT, sync::SyncDoc, transaction::Transactable};

    use super::*;

    fn message() -> Vec<u8> {
        let mut document = AutoCommit::new();
        document.put(ROOT, "key", "value").unwrap();
        document
            .sync()
            .generate_sync_message(&mut State::new())
            .unwrap()
            .encode()
    }

    #[test]
    fn state_decode_rejects_trailing_and_unsorted_heads() {
        let mut trailing = State::new().encode();
        trailing.push(0);
        assert!(matches!(
            decode_state_exact(&trailing),
            Err(DocumentSyncSessionError::InvalidPersistedPeerState)
        ));

        let mut encoded = vec![0x43, 2];
        encoded.extend_from_slice(&[2; 32]);
        encoded.extend_from_slice(&[1; 32]);
        assert!(matches!(
            decode_state_exact(&encoded),
            Err(DocumentSyncSessionError::InvalidPersistedPeerState)
        ));
    }

    #[test]
    fn message_decode_is_exact_and_v1_only() {
        let encoded = message();
        decode_message_exact(&encoded, 64).unwrap();

        let mut trailing = encoded.clone();
        trailing.push(0);
        assert!(matches!(
            decode_message_exact(&trailing, 64),
            Err(DocumentSyncSessionError::InvalidAutomergeMessage)
        ));

        let mut v2 = Message::decode(&encoded).unwrap();
        v2.version = MessageVersion::V2;
        assert!(matches!(
            decode_message_exact(&v2.encode(), 64),
            Err(DocumentSyncSessionError::UnsupportedAutomergeMessageVersion)
        ));
    }

    #[test]
    fn message_bloom_parameters_are_bounded_before_receive_and_generate() {
        use automerge::sync::BloomFilter;

        let encoded = message();
        let normal = decode_message_exact(&encoded, 64).unwrap();
        let mut receiver = AutoCommit::new();
        receiver.put(ROOT, "local", "change").unwrap();
        let mut state = State::new();
        receiver
            .sync()
            .receive_sync_message(&mut state, normal)
            .unwrap();
        receiver.sync().generate_sync_message(&mut state);

        for filter in [vec![1, 0, 7], vec![1, 10, 255, 255, 255, 255, 15, 0, 0]] {
            let mut malformed = Message::decode(&encoded).unwrap();
            malformed.have[0].bloom = BloomFilter::try_from(filter.as_slice()).unwrap();
            assert!(decode_message_exact(&malformed.encode(), 64).is_err());
        }
        let oversized = BloomFilter::from_hashes(
            vec![ChangeHash([1; 32]); AUTOMERGE_SYNC_MESSAGE_BYTES].iter(),
        );
        let mut malformed = Message::decode(&encoded).unwrap();
        malformed.have[0].bloom = oversized;
        assert!(decode_message_exact(&malformed.encode(), 64).is_err());
        assert!(validate_bloom(&[1, 10, 7, 0]).is_err());
        assert!(validate_bloom(&[255, 255, 255, 255, 15, 10, 7]).is_err());
    }
}

#[cfg(test)]
#[path = "session/lifecycle_tests.rs"]
mod lifecycle_tests;

#[cfg(test)]
#[path = "session/worker_tests.rs"]
mod worker_tests;
