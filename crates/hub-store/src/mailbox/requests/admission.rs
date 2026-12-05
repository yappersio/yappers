//! Verified local R enters the shared document only under fresh projection and
//! sender-authority fences. Handling and document publication commit together (I15).
use super::*;
use crate::{PreparedRelationshipGrowthAdmission, PublishedAccountViewReceipt};
use hub_core::{
    mailbox::{request::RequestPlain, storage_types::client_ticket::ClientControlSemanticRow},
    wire::{ContactState, Ed25519PublicKey},
};
use hub_viewbase::{ValidatedAccountViewCheckpoint, ValidatedGovernanceClosure};
mod authority;
mod window;
pub use window::MAX_PENDING_INBOUND_REQUESTS;
#[cfg(test)]
pub(super) mod tests;

/// Prepared incoming node; it grants neither acceptance nor a received ticket.
pub struct PreparedIncomingRequest {
    event: ClientControlSemanticRow,
    request: RequestPlain,
    generation: u64,
    semantic: [u8; 32],
    authority: [u8; 32],
    growth: PreparedRelationshipGrowthAdmission,
    governance: crate::PreparedPeerGovernanceDelta,
}

/// Local document admission outcome, never remote delivery/acceptance evidence.
pub enum IncomingRequestCommit {
    /// Exact requested node and sender governance now participate in DeviceSync.
    Published(crate::RelationshipDocumentSnapshot),
    /// Current local block refused this request; only its local handled bit changed.
    Blocked,
}

impl MailboxRepository<'_> {
    /// Prepares one previously verified semantic event against a fresh published
    /// account projection and the complete retained latest sender authority.
    /// A full inbound window leaves the event unhandled for a later opportunity.
    pub fn prepare_incoming_request(
        &self,
        event: &ClientControlSemanticRow,
        receipt: &PublishedAccountViewReceipt,
        checkpoint: &ValidatedAccountViewCheckpoint,
        now_ms: u64,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<PreparedIncomingRequest> {
        let generation = self.store.database_generation();
        if event.kind != ClientControlKind::REQUEST
            || event.handled
            || event.not_after <= now_ms
            || checkpoint.checkpoint().account_id != event.account
        {
            return Err(MailboxError::StateChanged);
        }
        let semantic =
            super::semantic::snapshot_event(self, event)?.ok_or(MailboxError::NotFound)?;
        let read = self.store.database().begin_read()?;
        let actual = read
            .open_table(schema::MAILBOX_CONTROL)?
            .get(super::semantic::key(event).as_slice())?
            .map(|value| decode_canonical_body::<ClientControlSemanticRow>(value.value()))
            .transpose()?
            .ok_or(MailboxError::NotFound)?;
        if actual != *event {
            return Err(MailboxError::StateChanged);
        }
        let request = decode_canonical_body::<RequestPlain>(event.body.as_slice())?;
        if request.recipient != event.account
            || request.sender != event.peer
            || request.request_id != event.logical
            || event.identity != control_identity(event.kind, event.body.as_slice())
        {
            return Err(MailboxError::Integrity("incoming request identity"));
        }
        let current = self
            .load_control_authority(event.account, event.peer)?
            .ok_or(MailboxError::PendingAuthority)?;
        hub_crypto::mailbox::verify_request_for_current_manifest(
            &request,
            event.account,
            current
                .manifest()
                .map_err(|_| MailboxError::PendingAuthority)?,
            pins,
        )?;
        let growth = self
            .store
            .relationships()
            .prepare_inbound_growth_admission_for_current(receipt, checkpoint, event.peer)?;
        if !window::has_room(
            checkpoint,
            event.peer,
            hub_core::ids::FriendRequestId::from_bytes(request.request_id),
        ) {
            return Err(MailboxError::Capacity(
                super::super::MailboxPool::RequestWindow,
            ));
        }
        if self
            .store
            .relationships()
            .renewal_waits(event.account, &request, now_ms)?
        {
            return Err(MailboxError::Capacity(super::super::MailboxPool::Control));
        }
        let closure =
            ValidatedGovernanceClosure::validate(event.peer, current.operations().to_vec())
                .map_err(|_| MailboxError::PendingAuthority)?;
        let initial = self
            .store
            .peer_governance()
            .prepare_relationship_merge_validated(event.account, event.peer, &closure)
            .map_err(|_| crate::RelationshipStoreError::PeerGovernanceUnavailable)?;
        authority::validate_node(self, &request, initial.proposed_governance())?;
        // Trusting a newly reconstructed anchor changes the manifest-store CAS guards.
        let governance = self
            .store
            .peer_governance()
            .prepare_relationship_merge_validated(
                event.account,
                event.peer,
                initial.proposed_governance(),
            )
            .map_err(|_| crate::RelationshipStoreError::PeerGovernanceUnavailable)?;
        drop(initial);
        if generation != self.store.database_generation() {
            return Err(MailboxError::StateChanged);
        }
        Ok(PreparedIncomingRequest {
            event: actual,
            request,
            generation,
            semantic,
            authority: current.fingerprint(),
            growth,
            governance,
        })
    }

    /// Rechecks exact semantic/authority/projection evidence and local block in
    /// the writer. The document and handled marker are never committed separately.
    pub fn commit_incoming_request(
        &self,
        prepared: PreparedIncomingRequest,
    ) -> MailboxResult<IncomingRequestCommit> {
        let database = self.store.database();
        if database.generation() != prepared.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        let row = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(super::semantic::key(&prepared.event).as_slice())?
            .map(|value| *blake3::hash(value.value()).as_bytes());
        if row != Some(prepared.semantic) {
            return Err(MailboxError::StateChanged);
        }
        super::super::control::check_control_authority_in_write(
            &tx,
            prepared.event.account,
            prepared.event.peer,
            Some(prepared.authority),
        )?;
        // L11: a request node of a retired incarnation is dropped and acknowledged as a blocked
        // peer's is.
        let result = if crate::account_blocks::is_blocked_in_write(
            &tx,
            prepared.event.account,
            prepared.event.peer,
        )? || crate::relationship::retired_set::request_is_retired_in_write(
            &tx,
            prepared.event.account,
            &prepared.request,
        )? {
            IncomingRequestCommit::Blocked
        } else {
            let document = crate::relationship::request_nodes::publish_admitted_in_write(
                &tx,
                prepared.event.account,
                &prepared.request,
                &prepared.growth,
            )?;
            crate::peer_governance::prepared_delta::apply_prepared_in_write(
                &tx,
                &prepared.governance,
            )
            .map_err(|_| crate::RelationshipStoreError::PeerGovernanceUnavailable)?;
            IncomingRequestCommit::Published(document)
        };
        super::semantic::mark_handled_in_write(&tx, &prepared.event)?;
        tx.commit()?;
        Ok(result)
    }
}
