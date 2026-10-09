use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use automerge::{
    ChangeHash,
    sync::{Capability, Message, MessageVersion, State},
};
use hub_core::{
    device_sync::{AutomergeMessageBytes, SyncBudget},
    device_sync::{AutomergeSyncMessage, SyncOpen},
    limits::DOCUMENT_SYNC_HEADS,
    wire::{DocumentKind, WireVersion},
};
use hub_store::{
    MAX_PEER_SYNC_STATE_BYTES, PeerSyncKey, PeerSyncStateSnapshot, PeerSyncStateUpdate,
};

use super::{
    AccountDocumentDescriptor, AuthorizedPeerContext, DocumentActor, DocumentLimits,
    DocumentOwnerError, DocumentRegistry, DocumentRegistryError,
};
use crate::{HubApp, RelationshipAccountCloseIntent, SyncAuthorityStateError};

pub struct DocumentSyncSession<'app> {
    app: &'app HubApp,
    context: AuthorizedPeerContext,
    descriptor: AccountDocumentDescriptor,
    actor: DocumentActor,
    limits: DocumentLimits,
    owner: Arc<Mutex<()>>,
    peer_key: PeerSyncKey,
    peer_state: State,
    peer_state_revision: Option<u64>,
    budget: SyncBudget,
    started_at: Instant,
    transferred_bytes: u64,
    processed_changes: u32,
    schema_rejected_messages: u32,
    terminal: bool,
    // Held for the session. If caller rebuilds after session drop, atomic
    // checkpoint invalidation keeps generic delivery closed in that gap.
    account_close_intent: Option<RelationshipAccountCloseIntent>,
}

impl<'app> DocumentSyncSession<'app> {
    pub(super) fn revalidate_turn(&mut self) -> Result<(), DocumentSyncSessionError> {
        self.ensure_active()?;
        self.ensure_time_budget()?;
        self.app.revalidate_sync_peer(&self.context)?;
        Ok(())
    }
    pub(crate) fn open(
        app: &'app HubApp,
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
            let stored_state = if let Some(state) =
                registry.peer_state_from_cache(&descriptor, &actor, limits, peer_key)?
            {
                state
            } else {
                registry
                    .load_for_peer(descriptor.clone(), actor.clone(), limits, peer_key)?
                    .1
            };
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
            budget,
            started_at: Instant::now(),
            transferred_bytes: 0,
            processed_changes: 0,
            schema_rejected_messages: 0,
            terminal: false,
            account_close_intent: None,
        })
    }

    #[must_use]
    pub const fn progress(&self) -> DocumentSyncProgress {
        DocumentSyncProgress {
            transferred_bytes: self.transferred_bytes,
            processed_changes: self.processed_changes,
            schema_rejected_messages: self.schema_rejected_messages,
        }
    }

    pub fn next_message(
        &mut self,
    ) -> Result<Option<AutomergeSyncMessage>, DocumentSyncSessionError> {
        self.ensure_active()?;
        self.ensure_time_budget()?;
        let owner = Arc::clone(&self.owner);
        let _guard = owner
            .lock()
            .map_err(|_| DocumentSyncSessionError::DocumentOwnerUnavailable)?;
        self.app.revalidate_sync_peer(&self.context)?;
        let registry = DocumentRegistry::cached(self.app.store(), &self.app.document_cache);
        let mut candidate_state = self.peer_state.clone();
        let sent_before = candidate_state.sent_hashes.clone();
        let message = if let Some((message, stored_state)) = registry.generate_from_cache(
            &self.descriptor,
            &self.actor,
            self.limits,
            self.peer_key,
            &mut candidate_state,
        )? {
            self.ensure_peer_revision(stored_state.as_ref())?;
            message
        } else {
            let (mut persisted, stored_state) = registry.load_for_peer(
                self.descriptor.clone(),
                self.actor.clone(),
                self.limits,
                self.peer_key,
            )?;
            self.ensure_peer_revision(stored_state.as_ref())?;
            persisted
                .document_mut()
                .generate_sync_message(&mut candidate_state)
        };
        let Some(message) = message else {
            self.peer_state = candidate_state;
            return Ok(None);
        };
        if message.version != MessageVersion::V1 {
            return Err(DocumentSyncSessionError::UnsupportedAutomergeMessageVersion);
        }
        let sent_changes = candidate_state.sent_hashes.difference(&sent_before).count();
        let encoded = message.encode();
        let (next_bytes, next_changes) = self.next_accounting(encoded.len(), sent_changes)?;
        self.ensure_time_budget()?;
        let message = AutomergeMessageBytes::new(encoded)
            .map_err(|_| DocumentSyncSessionError::MessageBytesExceeded)?;
        self.peer_state = candidate_state;
        self.transferred_bytes = next_bytes;
        self.processed_changes = next_changes;
        Ok(Some(AutomergeSyncMessage {
            version: WireVersion::new(),
            message,
        }))
    }

    pub fn receive_message(
        &mut self,
        incoming: &AutomergeSyncMessage,
    ) -> Result<DocumentSyncReceive, DocumentSyncSessionError> {
        // Preparation runs outside the owner lock. Another peer of the same
        // document may commit in that interval without changing this peer's
        // sync state. Reapply the same input to the fresh durable document,
        // charging and revalidating every attempt; never retry a peer-state
        // or authority conflict.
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
        self.ensure_time_budget()?;
        self.app.revalidate_sync_peer(&self.context)?;
        let encoded = incoming.message.as_slice();
        self.charge_incoming_bytes(encoded.len())?;
        let message = decode_message_exact(encoded, self.budget.max_session_changes as usize)?;
        let wire_changes = message.changes.len();
        self.ensure_incoming_change_capacity(wire_changes)?;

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
            self.ensure_time_budget()?;
            return Ok(PreparedDocumentReceive::StateOnly {
                summary,
                metrics,
                state: state_only,
                bytes,
            });
        }
        let (mut persisted, stored_state) = registry.load_for_peer(
            self.descriptor.clone(),
            self.actor.clone(),
            self.limits,
            self.peer_key,
        )?;
        self.ensure_peer_revision(stored_state.as_ref())?;
        let mut candidate = persisted.document_mut().fork_candidate();
        let mut candidate_state = self.peer_state.clone();
        let received = match candidate.receive_sync_message(
            &mut candidate_state,
            message,
            persisted.revision().is_some() && self.app.document_cache.enabled(),
        ) {
            Ok(received) => received,
            Err(error) => {
                self.app
                    .document_cache
                    .candidate_validation_work(error.validation_work);
                self.schema_rejected_messages = self.schema_rejected_messages.saturating_add(1);
                self.charge_incoming_changes(wire_changes.max(error.processed_changes))?;
                return Err(DocumentSyncSessionError::Document(*error.error));
            }
        };
        let applied_changes = received.processed_changes;
        self.app
            .document_cache
            .candidate_validation_work(received.validation_work);
        self.app
            .document_cache
            .candidate_work(received.full_extracted_changes, received.serialized_bytes);
        self.charge_incoming_changes(wire_changes.max(applied_changes))?;
        candidate_state.their_capabilities = Some(vec![Capability::MessageV1]);
        let state_bytes = encode_state_checked(&candidate_state)?;
        self.ensure_time_budget()?;
        Ok(PreparedDocumentReceive::Candidate {
            persisted,
            candidate,
            received,
            state: candidate_state,
            state_bytes,
        })
    }

    pub(super) fn commit_receive(
        &mut self,
        prepared: PreparedDocumentReceive,
    ) -> Result<DocumentSyncReceive, DocumentSyncSessionError> {
        let owner = Arc::clone(&self.owner);
        let _guard = owner
            .lock()
            .map_err(|_| DocumentSyncSessionError::DocumentOwnerUnavailable)?;
        self.revalidate_turn()?;
        let registry = DocumentRegistry::cached(self.app.store(), &self.app.document_cache);
        let expected_authority = self.app.validated_sync_frontier(&self.context)?;
        let PreparedDocumentReceive::Candidate {
            mut persisted,
            candidate,
            received,
            state: candidate_state,
            state_bytes,
        } = prepared
        else {
            let PreparedDocumentReceive::StateOnly {
                summary,
                metrics,
                state,
                bytes,
            } = prepared
            else {
                unreachable!()
            };
            let committed = registry.commit_cached_peer_state(
                &summary,
                &expected_authority,
                &PeerSyncStateUpdate {
                    key: self.peer_key,
                    expected_revision: self.peer_state_revision,
                    bytes,
                },
            )?;
            self.peer_state = state;
            self.peer_state_revision = Some(committed.revision);
            return Ok(DocumentSyncReceive {
                applied_changes: 0,
                document_revision: summary.revision,
                heads: summary.heads,
                metrics,
            });
        };
        let applied_changes = received.processed_changes;
        let document_changed = received.document_changed;
        let peer_update = PeerSyncStateUpdate {
            key: self.peer_key,
            expected_revision: self.peer_state_revision,
            bytes: state_bytes,
        };
        let close_intent = (document_changed
            && self.descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE
            && self.account_close_intent.is_none())
        .then(|| begin_account_core_close(&self.app, self.descriptor.account_id));
        let committed_state = if !document_changed && persisted.revision().is_some() {
            registry.commit_peer_state_only(&mut persisted, &expected_authority, peer_update)?
        } else {
            registry.commit_peer_candidate(
                &mut persisted,
                candidate,
                received.bytes,
                &expected_authority,
                peer_update,
            )?
        };
        if let Some(close_intent) = close_intent {
            self.account_close_intent = Some(close_intent);
        }
        self.peer_state = candidate_state;
        self.peer_state_revision = Some(committed_state.revision);
        let heads = persisted
            .document_mut()
            .heads()
            .into_iter()
            .map(|head| head.0)
            .collect();
        Ok(DocumentSyncReceive {
            applied_changes: u32::try_from(applied_changes)
                .map_err(|_| DocumentSyncSessionError::SessionChangesExceeded)?,
            document_revision: persisted
                .revision()
                .expect("successful peer commit installs a revision"),
            heads,
            metrics: received.metrics,
        })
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

    fn next_accounting(
        &mut self,
        bytes: usize,
        changes: usize,
    ) -> Result<(u64, u32), DocumentSyncSessionError> {
        let result = (|| {
            if bytes > self.budget.max_message_bytes as usize {
                return Err(DocumentSyncSessionError::MessageBytesExceeded);
            }
            let bytes =
                u64::try_from(bytes).map_err(|_| DocumentSyncSessionError::SessionBytesExceeded)?;
            let next_bytes = self
                .transferred_bytes
                .checked_add(bytes)
                .filter(|total| *total <= self.budget.max_session_bytes)
                .ok_or(DocumentSyncSessionError::SessionBytesExceeded)?;
            let changes = u32::try_from(changes)
                .map_err(|_| DocumentSyncSessionError::SessionChangesExceeded)?;
            let next_changes = self
                .processed_changes
                .checked_add(changes)
                .filter(|total| *total <= self.budget.max_session_changes)
                .ok_or(DocumentSyncSessionError::SessionChangesExceeded)?;
            Ok((next_bytes, next_changes))
        })();
        if result.is_err() {
            self.terminal = true;
        }
        result
    }

    fn charge_incoming_bytes(&mut self, bytes: usize) -> Result<(), DocumentSyncSessionError> {
        if bytes > self.budget.max_message_bytes as usize {
            self.terminal = true;
            self.transferred_bytes = self.budget.max_session_bytes;
            return Err(DocumentSyncSessionError::MessageBytesExceeded);
        }
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        let Some(next) = self.transferred_bytes.checked_add(bytes) else {
            self.terminal = true;
            self.transferred_bytes = self.budget.max_session_bytes;
            return Err(DocumentSyncSessionError::SessionBytesExceeded);
        };
        if next > self.budget.max_session_bytes {
            self.terminal = true;
            self.transferred_bytes = self.budget.max_session_bytes;
            return Err(DocumentSyncSessionError::SessionBytesExceeded);
        }
        self.transferred_bytes = next;
        Ok(())
    }

    fn charge_incoming_changes(&mut self, changes: usize) -> Result<(), DocumentSyncSessionError> {
        let changes = u32::try_from(changes).unwrap_or(u32::MAX);
        let Some(next) = self.processed_changes.checked_add(changes) else {
            self.terminal = true;
            self.processed_changes = self.budget.max_session_changes;
            return Err(DocumentSyncSessionError::SessionChangesExceeded);
        };
        if next > self.budget.max_session_changes {
            self.terminal = true;
            self.processed_changes = self.budget.max_session_changes;
            return Err(DocumentSyncSessionError::SessionChangesExceeded);
        }
        self.processed_changes = next;
        Ok(())
    }

    fn ensure_incoming_change_capacity(
        &mut self,
        minimum_changes: usize,
    ) -> Result<(), DocumentSyncSessionError> {
        let remaining = self
            .budget
            .max_session_changes
            .saturating_sub(self.processed_changes) as usize;
        if minimum_changes > remaining {
            self.terminal = true;
            self.processed_changes = self.budget.max_session_changes;
            return Err(DocumentSyncSessionError::SessionChangesExceeded);
        }
        Ok(())
    }

    fn ensure_active(&self) -> Result<(), DocumentSyncSessionError> {
        if self.terminal {
            return Err(DocumentSyncSessionError::SessionTerminated);
        }
        Ok(())
    }

    fn ensure_time_budget(&self) -> Result<(), DocumentSyncSessionError> {
        let elapsed_ms = u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        if elapsed_ms > self.budget.max_session_duration_ms {
            return Err(DocumentSyncSessionError::SessionExpired);
        }
        Ok(())
    }
}

fn begin_account_core_close(
    app: &HubApp,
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
    }
    if message.clone().encode() != bytes {
        return Err(DocumentSyncSessionError::InvalidAutomergeMessage);
    }
    Ok(message)
}

fn validate_hashes(hashes: &[ChangeHash], limit: usize) -> Result<(), DocumentSyncSessionError> {
    if hashes.len() > limit || hashes.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(DocumentSyncSessionError::MessageMetadataExceeded);
    }
    Ok(())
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
        state: State,
        bytes: Vec<u8>,
    },
    Candidate {
        persisted: super::PersistedSignedOpDocument,
        candidate: super::SignedOpDocument,
        received: super::document::CandidateReceive,
        state: State,
        state_bytes: Vec<u8>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum DocumentSyncSessionError {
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
}

#[cfg(test)]
#[path = "session/lifecycle_tests.rs"]
mod lifecycle_tests;
