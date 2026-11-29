use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use automerge::sync::{Capability, MessageVersion, State};
use hub_core::{
    device_sync::{AutomergeMessageBytes, SyncBudget},
    device_sync::{AutomergeSyncMessage, SyncOpen},
    wire::WireVersion,
};
use hub_store::{
    PeerSyncKey, PeerSyncStateSnapshot, PeerSyncStateUpdate, RelationshipDocumentDescriptor,
};

use super::{
    AuthorizedPeerContext, DocumentOwnerError, DocumentSyncSessionError,
    PersistedRelationshipDocument, RelationshipDocumentRegistry, RelationshipDocumentRegistryError,
    cpu_lane::{CallerCancellation, CommitAdmission, JobControl},
    session::{
        BudgetExceeded, OwnedDocumentContext, SessionBudget, decode_message_exact,
        encode_bounded_message, encode_state_checked, load_peer_state,
    },
};
use crate::{HubApp, RelationshipCloseIntent, RelationshipDeliveryKey, SyncAuthorityStateError};

/// Code review app-sync-dm #9: the session's state owns its app parts, so each turn runs in
/// the document CPU lane as account documents do, never on an async worker.
pub struct RelationshipSyncSession {
    core: Option<RelationshipSyncCore>,
}

struct RelationshipSyncCore {
    app: OwnedDocumentContext,
    context: AuthorizedPeerContext,
    descriptor: RelationshipDocumentDescriptor,
    owner: Arc<Mutex<()>>,
    peer_key: PeerSyncKey,
    peer_state: State,
    peer_state_revision: Option<u64>,
    budget: SessionBudget,
    // Held for the session. A later rebuild may happen after drop; the
    // invalidated account checkpoint keeps delivery closed until then.
    close_intent: Option<RelationshipCloseIntent>,
    /// The document as the last turn left it, reused while the store holds the same revision
    /// and heads, so each turn does not parse the whole history again.
    document: Option<Box<PersistedRelationshipDocument>>,
    /// The running turn's cancellation: a turn the caller abandoned commits nothing.
    worker_control: Option<Arc<JobControl>>,
    #[cfg(test)]
    before_commit: Option<Arc<super::session::WorkerCommitPause>>,
}

impl RelationshipSyncSession {
    pub(crate) fn open(
        app: &HubApp,
        context: AuthorizedPeerContext,
        open: &SyncOpen,
        descriptor: RelationshipDocumentDescriptor,
        local_budget: SyncBudget,
    ) -> Result<Self, RelationshipSyncSessionError> {
        let budget = app
            .validate_relationship_sync_open(&context, open, &descriptor, local_budget)?
            .get();
        let core = RelationshipSyncCore::open(
            OwnedDocumentContext::from_app(app),
            context,
            descriptor,
            budget,
            Instant::now(),
        )?;
        Ok(Self { core: Some(core) })
    }

    /// [`Self::open`] with its document load in the document CPU lane, never on an async
    /// worker, as account documents open.
    pub(crate) async fn open_on_cpu(
        app: &HubApp,
        context: AuthorizedPeerContext,
        open: &SyncOpen,
        descriptor: RelationshipDocumentDescriptor,
        local_budget: SyncBudget,
    ) -> Result<Self, RelationshipSyncSessionError> {
        let budget = app
            .validate_relationship_sync_open(&context, open, &descriptor, local_budget)?
            .get();
        let started = Instant::now();
        let deadline = started + Duration::from_millis(budget.max_session_duration_ms);
        let shared = OwnedDocumentContext::from_app(app);
        let admission = shared
            .cpu_lane()
            .admit(deadline)
            .await
            .map_err(|_| DocumentSyncSessionError::CpuUnavailable)?;
        let core = admission
            .run_until(deadline, move || {
                RelationshipSyncCore::open(shared, context, descriptor, budget, started)
            })
            .await
            .map_err(|_| DocumentSyncSessionError::CpuUnavailable)??;
        Ok(Self { core: Some(core) })
    }

    fn core_mut(&mut self) -> Result<&mut RelationshipSyncCore, RelationshipSyncSessionError> {
        self.core
            .as_mut()
            .ok_or(RelationshipSyncSessionError::SessionTerminated)
    }

    pub fn next_message(
        &mut self,
    ) -> Result<Option<AutomergeSyncMessage>, RelationshipSyncSessionError> {
        self.core_mut()?.next_message()
    }

    pub fn receive_message(
        &mut self,
        incoming: &AutomergeSyncMessage,
    ) -> Result<u32, RelationshipSyncSessionError> {
        self.core_mut()?.receive_message(incoming)
    }

    pub(crate) async fn next_message_on_cpu(
        &mut self,
    ) -> Result<Option<AutomergeSyncMessage>, RelationshipSyncSessionError> {
        self.run_on_cpu(RelationshipSyncCore::next_message).await
    }

    pub(crate) async fn receive_message_on_cpu(
        &mut self,
        incoming: AutomergeSyncMessage,
    ) -> Result<u32, RelationshipSyncSessionError> {
        self.run_on_cpu(move |core| core.receive_message(&incoming))
            .await
    }

    /// Runs one turn in the document CPU lane. A turn the caller abandons keeps the session
    /// terminated: its state stays with the job that may still commit.
    async fn run_on_cpu<R: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut RelationshipSyncCore) -> Result<R, RelationshipSyncSessionError>
        + Send
        + 'static,
    ) -> Result<R, RelationshipSyncSessionError> {
        let core = self.core_mut()?;
        core.budget.ensure_active()?;
        let deadline = core.budget.deadline();
        let lane = core.app.cpu_lane();
        let admission = lane
            .admit(deadline)
            .await
            .map_err(|_| DocumentSyncSessionError::CpuUnavailable)?;
        let mut core = self
            .core
            .take()
            .ok_or(RelationshipSyncSessionError::SessionTerminated)?;
        let control = Arc::new(JobControl::default());
        core.worker_control = Some(Arc::clone(&control));
        // Dropped with an abandoned turn: the job then commits nothing it had not begun.
        let mut cancellation = CallerCancellation::new(control);
        let (core, result) = admission
            .run_until(deadline, move || {
                let result = work(&mut core);
                #[cfg(test)]
                if let Some(pause) = core.before_commit.as_ref() {
                    pause.finish();
                }
                core.worker_control = None;
                (core, result)
            })
            .await
            .map_err(|_| DocumentSyncSessionError::CpuUnavailable)?;
        cancellation.disarm();
        self.core = Some(core);
        result
    }
}

impl RelationshipSyncCore {
    fn open(
        app: OwnedDocumentContext,
        context: AuthorizedPeerContext,
        descriptor: RelationshipDocumentDescriptor,
        budget: SyncBudget,
        started_at: Instant,
    ) -> Result<Self, RelationshipSyncSessionError> {
        let peer_key = PeerSyncKey::new(
            context.account_id(),
            descriptor.document_id,
            context.peer_device_id(),
            context.peer_device_generation(),
        )?;
        let owner = app
            .document_owners()
            .owner(descriptor.account_id(), descriptor.document_id)
            .map_err(RelationshipSyncSessionError::from)?;
        let (document, peer_state, peer_state_revision) = {
            let _guard = owner
                .lock()
                .map_err(|_| RelationshipSyncSessionError::DocumentOwnerUnavailable)?;
            app.revalidate_sync_peer(&context)?;
            let registry = RelationshipDocumentRegistry::new(app.store());
            let (document, stored_state) = registry.load_for_peer(descriptor.clone(), peer_key)?;
            let (state, revision) =
                load_peer_state(stored_state).map_err(RelationshipSyncSessionError::from)?;
            (document, state, revision)
        };
        Ok(Self {
            app,
            context,
            descriptor,
            owner,
            peer_key,
            peer_state,
            peer_state_revision,
            budget: SessionBudget::new(budget, started_at),
            close_intent: None,
            document: Some(Box::new(document)),
            worker_control: None,
            #[cfg(test)]
            before_commit: None,
        })
    }

    /// The turn's stored document and peer state, reusing the document the last turn kept.
    fn load(
        &mut self,
        registry: &RelationshipDocumentRegistry<'_>,
    ) -> Result<PersistedRelationshipDocument, RelationshipSyncSessionError> {
        let (persisted, stored_state) = registry.load_for_peer_reusing(
            self.descriptor.clone(),
            self.peer_key,
            self.document.take().map(|held| *held),
        )?;
        self.ensure_peer_revision(stored_state.as_ref())?;
        Ok(persisted)
    }

    fn ensure_active(&self) -> Result<(), RelationshipSyncSessionError> {
        if self
            .worker_control
            .as_ref()
            .is_some_and(|control| control.cancelled())
        {
            return Err(DocumentSyncSessionError::CpuUnavailable.into());
        }
        Ok(self.budget.ensure_active()?)
    }

    fn admit_commit(&self) -> Result<Option<CommitAdmission>, RelationshipSyncSessionError> {
        self.worker_control
            .as_ref()
            .map(|control| {
                control
                    .admit_commit()
                    .map_err(|_| DocumentSyncSessionError::CpuUnavailable.into())
            })
            .transpose()
    }

    fn next_message(
        &mut self,
    ) -> Result<Option<AutomergeSyncMessage>, RelationshipSyncSessionError> {
        self.ensure_active()?;
        self.budget.ensure_time()?;
        let owner = Arc::clone(&self.owner);
        let _guard = owner
            .lock()
            .map_err(|_| RelationshipSyncSessionError::DocumentOwnerUnavailable)?;
        self.app.revalidate_sync_peer(&self.context)?;
        // Its own handle: the registry borrows the store while the session charges its budget.
        let app = self.app.clone();
        let registry = RelationshipDocumentRegistry::new(app.store());
        let mut persisted = self.load(&registry)?;
        let mut candidate_state = self.peer_state.clone();
        let sent_before = candidate_state.sent_hashes.clone();
        let generated = persisted
            .document_mut()
            .generate_sync_message(&mut candidate_state);
        self.document = Some(Box::new(persisted));
        let Some(message) = generated else {
            self.peer_state = candidate_state;
            return Ok(None);
        };
        if message.version != MessageVersion::V1 {
            return Err(RelationshipSyncSessionError::UnsupportedAutomergeMessageVersion);
        }
        let encoded = encode_bounded_message(
            message,
            &mut candidate_state,
            &sent_before,
            self.budget.message_byte_cap(),
        );
        let sent_changes = candidate_state.sent_hashes.difference(&sent_before).count();
        let next = self.budget.next(encoded.len(), sent_changes)?;
        self.budget.commit(next);
        let message = AutomergeMessageBytes::new(encoded)
            .map_err(|_| RelationshipSyncSessionError::MessageBytesExceeded)?;
        self.peer_state = candidate_state;
        Ok(Some(AutomergeSyncMessage {
            ext: Default::default(),
            version: WireVersion::new(),
            message,
        }))
    }

    fn receive_message(
        &mut self,
        incoming: &AutomergeSyncMessage,
    ) -> Result<u32, RelationshipSyncSessionError> {
        self.ensure_active()?;
        self.budget.ensure_time()?;
        self.app.revalidate_sync_peer(&self.context)?;
        let encoded = incoming.message.as_slice();
        self.budget.charge_bytes(encoded.len())?;
        let mut message =
            decode_message_exact(encoded, self.budget.limits.max_session_changes as usize)
                .map_err(RelationshipSyncSessionError::from)?;
        let wire_changes = message.changes.len();
        self.budget.ensure_change_capacity(wire_changes)?;
        let changes = super::change_chunks::decode_changes(
            &mut message,
            hub_viewbase::relationship_document::MAX_RELATIONSHIP_DOCUMENT_BYTES,
            &|| {
                self.budget
                    .ensure_time()
                    .map_err(|_| super::DocumentError::WorkDeadline)
            },
        )
        .map_err(|error| {
            RelationshipSyncSessionError::from(DocumentSyncSessionError::Document(error))
        })?;
        for change in changes {
            self.budget.ensure_time()?;
            hub_viewbase::relationship_document::validate_relationship_document_change(
                &change,
                &self.descriptor.id_body,
            )?;
        }
        #[cfg(test)]
        if let Some(pause) = self.before_commit.as_ref() {
            pause.wait();
        }
        let owner = Arc::clone(&self.owner);
        let _guard = owner
            .lock()
            .map_err(|_| RelationshipSyncSessionError::DocumentOwnerUnavailable)?;
        self.app.revalidate_sync_peer(&self.context)?;
        // Its own handle: the registry borrows the store while the session charges its budget.
        let app = self.app.clone();
        let registry = RelationshipDocumentRegistry::new(app.store());
        let mut persisted = self.load(&registry)?;
        let mut candidate = persisted.document_mut().fork_candidate();
        let mut candidate_state = self.peer_state.clone();
        let received = match candidate.receive_sync_message(&mut candidate_state, message) {
            Ok(received) => received,
            Err(error) => {
                self.budget
                    .charge_changes(wire_changes.max(error.processed_changes))?;
                return Err(RelationshipSyncSessionError::Document(*error.error));
            }
        };
        self.budget
            .charge_changes(wire_changes.max(received.processed_changes))?;
        candidate_state.their_capabilities = Some(vec![Capability::MessageV1]);
        // A turn that brings no changes to a document this device holds none of -- the
        // opener's first turn only names its heads -- leaves nothing to commit. The peer state
        // persists with the document, which a later turn's changes bring.
        if persisted.revision().is_none() && received.processed_changes == 0 {
            self.peer_state = candidate_state;
            self.document = Some(Box::new(persisted));
            return Ok(0);
        }
        let state_bytes =
            encode_state_checked(&candidate_state).map_err(RelationshipSyncSessionError::from)?;
        self.budget.ensure_time()?;
        let expected_authority = self.app.validated_sync_frontier(&self.context)?;
        let close_intent =
            (received.processed_changes != 0 && self.close_intent.is_none()).then(|| {
                begin_relationship_close(
                    &self.app,
                    self.descriptor.account_id(),
                    self.descriptor.id_body.peer_account,
                )
            });
        // A turn its caller abandoned before this point writes nothing; one admitted here
        // finishes its one atomic write.
        let commit_admission = self.admit_commit()?;
        let committed = registry.commit_peer_candidate(
            &mut persisted,
            candidate,
            &expected_authority,
            PeerSyncStateUpdate {
                key: self.peer_key,
                expected_revision: self.peer_state_revision,
                bytes: state_bytes,
            },
        )?;
        drop(commit_admission);
        self.document = Some(Box::new(persisted));
        if let Some(close_intent) = close_intent {
            self.close_intent = Some(close_intent);
        }
        self.peer_state = candidate_state;
        self.peer_state_revision = Some(committed.peer_state.revision);
        u32::try_from(received.processed_changes)
            .map_err(|_| RelationshipSyncSessionError::SessionChangesExceeded)
    }

    fn ensure_peer_revision(
        &self,
        stored: Option<&PeerSyncStateSnapshot>,
    ) -> Result<(), RelationshipSyncSessionError> {
        let actual = stored.map(|state| state.revision);
        if actual != self.peer_state_revision {
            return Err(RelationshipSyncSessionError::PeerStateChanged {
                expected: self.peer_state_revision,
                actual,
            });
        }
        Ok(())
    }
}

fn begin_relationship_close(
    app: &OwnedDocumentContext,
    account_id: hub_core::ids::AccountId,
    peer_account: hub_core::ids::AccountId,
) -> RelationshipCloseIntent {
    app.relationship_delivery()
        .begin_close(RelationshipDeliveryKey::new(account_id, peer_account))
}

#[derive(Debug, thiserror::Error)]
pub enum RelationshipSyncSessionError {
    #[error("document owner is unavailable")]
    DocumentOwnerUnavailable,
    #[error("Automerge V2 compressed-document sync messages are not accepted")]
    UnsupportedAutomergeMessageVersion,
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
    Codec(Box<DocumentSyncSessionError>),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
    #[error(transparent)]
    Registry(Box<RelationshipDocumentRegistryError>),
    #[error(transparent)]
    Document(#[from] hub_viewbase::RelationshipDocumentError),
    #[error(transparent)]
    Store(#[from] hub_store::DocumentStoreError),
}

impl From<BudgetExceeded> for RelationshipSyncSessionError {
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

impl From<DocumentOwnerError> for RelationshipSyncSessionError {
    fn from(_: DocumentOwnerError) -> Self {
        Self::DocumentOwnerUnavailable
    }
}

impl From<DocumentSyncSessionError> for RelationshipSyncSessionError {
    fn from(error: DocumentSyncSessionError) -> Self {
        Self::Codec(Box::new(error))
    }
}

impl From<RelationshipDocumentRegistryError> for RelationshipSyncSessionError {
    fn from(error: RelationshipDocumentRegistryError) -> Self {
        Self::Registry(Box::new(error))
    }
}

#[cfg(test)]
#[path = "relationship_session/lifecycle_tests.rs"]
mod lifecycle_tests;
