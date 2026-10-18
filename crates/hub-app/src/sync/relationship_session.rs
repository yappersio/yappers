use std::{
    sync::{Arc, Mutex},
    time::Instant,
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
    RelationshipDocumentRegistry, RelationshipDocumentRegistryError,
    session::{OwnedDocumentContext, decode_message_exact, encode_state_checked, load_peer_state},
};
use crate::{HubApp, RelationshipCloseIntent, RelationshipDeliveryKey, SyncAuthorityStateError};

/// Code review app-sync-dm #9: the session's state owns its app parts, so each turn runs in
/// the document CPU lane as account documents do, never on an async worker.
pub struct RelationshipSyncSession<'app> {
    core: Option<RelationshipSyncCore>,
    lifetime: std::marker::PhantomData<&'app HubApp>,
}

struct RelationshipSyncCore {
    app: OwnedDocumentContext,
    context: AuthorizedPeerContext,
    descriptor: RelationshipDocumentDescriptor,
    owner: Arc<Mutex<()>>,
    peer_key: PeerSyncKey,
    peer_state: State,
    peer_state_revision: Option<u64>,
    budget: SyncBudget,
    started_at: Instant,
    transferred_bytes: u64,
    processed_changes: u32,
    terminal: bool,
    // Held for the session. A later rebuild may happen after drop; the
    // invalidated account checkpoint keeps delivery closed until then.
    close_intent: Option<RelationshipCloseIntent>,
}

impl<'app> RelationshipSyncSession<'app> {
    pub(crate) fn open(
        app: &'app HubApp,
        context: AuthorizedPeerContext,
        open: &SyncOpen,
        descriptor: RelationshipDocumentDescriptor,
        local_budget: SyncBudget,
    ) -> Result<Self, RelationshipSyncSessionError> {
        let budget = app
            .validate_relationship_sync_open(&context, open, &descriptor, local_budget)?
            .get();
        let peer_key = PeerSyncKey::new(
            context.account_id(),
            descriptor.document_id,
            context.peer_device_id(),
            context.peer_device_generation(),
        )?;
        let owner = app
            .document_owners
            .owner(descriptor.account_id(), descriptor.document_id)
            .map_err(RelationshipSyncSessionError::from)?;
        let (peer_state, peer_state_revision) = {
            let _guard = owner
                .lock()
                .map_err(|_| RelationshipSyncSessionError::DocumentOwnerUnavailable)?;
            app.revalidate_sync_peer(&context)?;
            let registry = RelationshipDocumentRegistry::new(app.store());
            let (_, stored_state) = registry.load_for_peer(descriptor.clone(), peer_key)?;
            load_peer_state(stored_state).map_err(RelationshipSyncSessionError::from)?
        };
        let core = RelationshipSyncCore {
            app: OwnedDocumentContext::from_app(app),
            context,
            descriptor,
            owner,
            peer_key,
            peer_state,
            peer_state_revision,
            budget,
            started_at: Instant::now(),
            transferred_bytes: 0,
            processed_changes: 0,
            terminal: false,
            close_intent: None,
        };
        Ok(Self {
            core: Some(core),
            lifetime: std::marker::PhantomData,
        })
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
        core.ensure_active()?;
        let deadline =
            core.started_at + std::time::Duration::from_millis(core.budget.max_session_duration_ms);
        let lane = core.app.cpu_lane();
        let admission = lane
            .admit(deadline)
            .await
            .map_err(|_| DocumentSyncSessionError::CpuUnavailable)?;
        let mut core = self
            .core
            .take()
            .ok_or(RelationshipSyncSessionError::SessionTerminated)?;
        let (core, result) = admission
            .run_until(deadline, move || {
                let result = work(&mut core);
                (core, result)
            })
            .await
            .map_err(|_| DocumentSyncSessionError::CpuUnavailable)?;
        self.core = Some(core);
        result
    }
}

impl RelationshipSyncCore {
    fn next_message(
        &mut self,
    ) -> Result<Option<AutomergeSyncMessage>, RelationshipSyncSessionError> {
        self.ensure_active()?;
        self.ensure_time_budget()?;
        let owner = Arc::clone(&self.owner);
        let _guard = owner
            .lock()
            .map_err(|_| RelationshipSyncSessionError::DocumentOwnerUnavailable)?;
        self.app.revalidate_sync_peer(&self.context)?;
        // Its own handle: the registry borrows the store while the session charges its budget.
        let app = self.app.clone();
        let registry = RelationshipDocumentRegistry::new(app.store());
        let (mut persisted, stored_state) =
            registry.load_for_peer(self.descriptor.clone(), self.peer_key)?;
        self.ensure_peer_revision(stored_state.as_ref())?;
        let mut candidate_state = self.peer_state.clone();
        let sent_before = candidate_state.sent_hashes.clone();
        let Some(message) = persisted
            .document_mut()
            .generate_sync_message(&mut candidate_state)
        else {
            self.peer_state = candidate_state;
            return Ok(None);
        };
        if message.version != MessageVersion::V1 {
            return Err(RelationshipSyncSessionError::UnsupportedAutomergeMessageVersion);
        }
        let sent_changes = candidate_state.sent_hashes.difference(&sent_before).count();
        let encoded = message.encode();
        self.charge(encoded.len(), sent_changes)?;
        let message = AutomergeMessageBytes::new(encoded)
            .map_err(|_| RelationshipSyncSessionError::MessageBytesExceeded)?;
        self.peer_state = candidate_state;
        Ok(Some(AutomergeSyncMessage {
            version: WireVersion::new(),
            message,
        }))
    }

    fn receive_message(
        &mut self,
        incoming: &AutomergeSyncMessage,
    ) -> Result<u32, RelationshipSyncSessionError> {
        self.ensure_active()?;
        self.ensure_time_budget()?;
        self.app.revalidate_sync_peer(&self.context)?;
        let encoded = incoming.message.as_slice();
        self.charge_bytes(encoded.len())?;
        let message = decode_message_exact(encoded, self.budget.max_session_changes as usize)
            .map_err(RelationshipSyncSessionError::from)?;
        let wire_changes = message.changes.len();
        self.ensure_change_capacity(wire_changes)?;
        let owner = Arc::clone(&self.owner);
        let _guard = owner
            .lock()
            .map_err(|_| RelationshipSyncSessionError::DocumentOwnerUnavailable)?;
        self.app.revalidate_sync_peer(&self.context)?;
        // Its own handle: the registry borrows the store while the session charges its budget.
        let app = self.app.clone();
        let registry = RelationshipDocumentRegistry::new(app.store());
        let (mut persisted, stored_state) =
            registry.load_for_peer(self.descriptor.clone(), self.peer_key)?;
        self.ensure_peer_revision(stored_state.as_ref())?;
        let mut candidate = persisted.document_mut().fork_candidate();
        let mut candidate_state = self.peer_state.clone();
        let received = match candidate.receive_sync_message(&mut candidate_state, message) {
            Ok(received) => received,
            Err(error) => {
                self.charge_changes(wire_changes.max(error.processed_changes))?;
                return Err(RelationshipSyncSessionError::Document(*error.error));
            }
        };
        self.charge_changes(wire_changes.max(received.processed_changes))?;
        candidate_state.their_capabilities = Some(vec![Capability::MessageV1]);
        // A turn that brings no changes to a document this device holds none of -- the
        // opener's first turn only names its heads -- leaves nothing to commit. The peer state
        // persists with the document, which a later turn's changes bring.
        if persisted.revision().is_none() && received.processed_changes == 0 {
            self.peer_state = candidate_state;
            return Ok(0);
        }
        let state_bytes =
            encode_state_checked(&candidate_state).map_err(RelationshipSyncSessionError::from)?;
        self.ensure_time_budget()?;
        let expected_authority = self.app.validated_sync_frontier(&self.context)?;
        let close_intent =
            (received.processed_changes != 0 && self.close_intent.is_none()).then(|| {
                begin_relationship_close(
                    &self.app,
                    self.descriptor.account_id(),
                    self.descriptor.id_body.peer_account,
                )
            });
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

    fn charge(&mut self, bytes: usize, changes: usize) -> Result<(), RelationshipSyncSessionError> {
        self.charge_bytes(bytes)?;
        self.charge_changes(changes)
    }

    fn charge_bytes(&mut self, bytes: usize) -> Result<(), RelationshipSyncSessionError> {
        if bytes > self.budget.max_message_bytes as usize {
            self.terminal = true;
            return Err(RelationshipSyncSessionError::MessageBytesExceeded);
        }
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        self.transferred_bytes = self
            .transferred_bytes
            .checked_add(bytes)
            .filter(|total| *total <= self.budget.max_session_bytes)
            .ok_or_else(|| {
                self.terminal = true;
                RelationshipSyncSessionError::SessionBytesExceeded
            })?;
        Ok(())
    }

    fn charge_changes(&mut self, changes: usize) -> Result<(), RelationshipSyncSessionError> {
        let changes = u32::try_from(changes).unwrap_or(u32::MAX);
        self.processed_changes = self
            .processed_changes
            .checked_add(changes)
            .filter(|total| *total <= self.budget.max_session_changes)
            .ok_or_else(|| {
                self.terminal = true;
                RelationshipSyncSessionError::SessionChangesExceeded
            })?;
        Ok(())
    }

    fn ensure_change_capacity(
        &mut self,
        changes: usize,
    ) -> Result<(), RelationshipSyncSessionError> {
        if changes
            > self
                .budget
                .max_session_changes
                .saturating_sub(self.processed_changes) as usize
        {
            self.terminal = true;
            return Err(RelationshipSyncSessionError::SessionChangesExceeded);
        }
        Ok(())
    }

    fn ensure_active(&self) -> Result<(), RelationshipSyncSessionError> {
        if self.terminal {
            Err(RelationshipSyncSessionError::SessionTerminated)
        } else {
            Ok(())
        }
    }

    fn ensure_time_budget(&self) -> Result<(), RelationshipSyncSessionError> {
        let elapsed = u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        if elapsed > self.budget.max_session_duration_ms {
            Err(RelationshipSyncSessionError::SessionExpired)
        } else {
            Ok(())
        }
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
