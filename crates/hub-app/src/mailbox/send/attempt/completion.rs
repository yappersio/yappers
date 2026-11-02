//! Exact-copy completion uses the current stored generation and preserves late evidence.
use super::*;
use hub_core::mailbox::{error::ErrorReply, storage_types::client_send::ClientSendRow};
impl PreparedContactAttempt {
    /// Commits authenticated positive/negative evidence for the exact attempted
    /// copy, including when an epoch changed or cancellation won during I/O.
    pub fn observe(
        &self,
        store: &hub_store::Store,
        result: ContactObservation,
        observed_at_ms: u64,
    ) -> MailboxResult<ClientSendRow> {
        let evidence = match result {
            ContactObservation::Committed => SendEvidence::StoreCommitted {
                store: self.store,
                observed_at_ms,
            },
            ContactObservation::Gone => SendEvidence::StoreGone {
                store: self.store,
                observed_at_ms,
            },
        };
        store
            .mailbox()
            .apply_copy_evidence(self.key, self.copy, evidence)
    }
    /// Applies an explicit scoped refusal without turning it into Gone or a
    /// social block. A concurrent writer leaves retryable uncertainty intact.
    pub fn refuse(
        &self,
        store: &hub_store::Store,
        error: &ErrorReply,
        now_ms: u64,
        backoff_ms: u64,
    ) -> MailboxResult<super::super::StoreRefusal> {
        let current = store
            .mailbox()
            .load_send(self.key)?
            .ok_or(MailboxError::NotFound)?;
        let refusal = super::super::refuse_copy(
            &current.row,
            self.store,
            self.copy,
            error,
            now_ms,
            backoff_ms,
        )?;
        let row =
            store
                .mailbox()
                .transition_send(self.key, current.row.generation, &refusal.row)?;
        Ok(super::super::StoreRefusal {
            row,
            reconcile: refusal.reconcile,
        })
    }
}
