//! Own attempts share exact-copy persistence but never expose a contact writer capability.
use super::*;
use crate::mailbox::{
    connections::SlotConnection,
    fetch::{FetchError, FetchOpportunity},
};

/// Exact grant-zero work prepared before dialing; no own artifact can be resealed here.
pub struct PreparedOwnAttempt(PreparedContactAttempt);
impl PreparedOwnAttempt {
    /// Checks the reducer action and durably records uncertainty before any network I/O.
    pub fn prepare(
        store: &hub_store::Store,
        device: &DeviceKeyBundle,
        key: SendKey,
        work: SendWork,
        facts: SendOpportunity,
        retry_at_ms: u64,
    ) -> MailboxResult<Self> {
        Ok(Self(PreparedContactAttempt::prepare_scoped(
            store,
            device,
            key,
            work,
            facts,
            retry_at_ms,
            true,
        )?))
    }
    /// Stable owned store whose authenticated slot must transmit this exact copy.
    pub const fn store_id(&self) -> StoreId {
        self.0.store
    }
    /// Current or prior epoch copy identity.
    pub const fn copy_id(&self) -> CopyId {
        self.0.copy
    }
    /// Rejects cancellation, changed local authority, revision or database replacement.
    pub fn recheck(&self, store: &hub_store::Store, device: &DeviceKeyBundle) -> MailboxResult<()> {
        self.0.recheck(store, device)
    }
    /// Uses a current authenticated slot, preserving the account's original allowance.
    pub async fn transmit(
        &self,
        slot: &SlotConnection,
        opportunity: &mut FetchOpportunity,
        entropy: &mut impl hub_crypto::EntropySource,
    ) -> Result<ContactObservation, FetchError> {
        use crate::mailbox::fetch::FetchTransport;
        if slot.store_id() != self.0.store {
            return Err(FetchError::Identity);
        }
        if let Some(copy) = &self.0.body {
            let reply = slot.put_own(opportunity, copy.clone(), entropy).await?;
            if reply.state != PutState::COMMITTED {
                return Err(ClientError::Unsupported.into());
            }
            Ok(ContactObservation::Committed)
        } else {
            match slot
                .status_own(opportunity, self.0.copy, entropy)
                .await?
                .states
                .as_slice()
            {
                [StatusState::COMMITTED] => Ok(ContactObservation::Committed),
                [StatusState::GONE] => Ok(ContactObservation::Gone),
                _ => Err(ClientError::UnexpectedReply.into()),
            }
        }
    }
    /// Applies only authenticated evidence for this exact current or prior identity.
    pub fn observe(
        &self,
        store: &hub_store::Store,
        result: ContactObservation,
        now_ms: u64,
    ) -> MailboxResult<hub_core::mailbox::storage_types::client_send::ClientSendRow> {
        self.0.observe(store, result, now_ms)
    }
    /// Applies a scoped owner refusal while preserving late exact-copy evidence.
    pub fn refuse(
        &self,
        store: &hub_store::Store,
        error: &hub_core::mailbox::error::ErrorReply,
        now_ms: u64,
        backoff_ms: u64,
    ) -> MailboxResult<super::super::StoreRefusal> {
        self.0.refuse(store, error, now_ms, backoff_ms)
    }
}
