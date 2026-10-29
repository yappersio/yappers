//! Foreground digest preparation is separate from fixed-size wake-time observation.
//! Cancellation leaves admitted blocking work holding the same bounded setup lane.

use super::*;
use hub_core::mailbox::ids::StoreId;
use hub_store::mailbox::control::{OwnGrantSnapshot, OwnerReconciliation};

impl AccountMailboxConnections {
    /// Prepares a local exact grant snapshot during explicit startup/foreground work.
    /// This full bounded ledger scan never belongs inside a phone fetch opportunity.
    /// At most two admitted local setup jobs can run, including detached work.
    pub async fn prepare_foreground_grants(
        &self,
        service: StoreId,
        activation: Option<CanonicalBytes<GovernanceEnvelope, 2048>>,
    ) -> Result<Arc<OwnGrantSnapshot>, FetchError> {
        let pin = self.catalog.pin(service).ok_or(FetchError::Identity)?;
        let permit = Arc::clone(&self.setup)
            .try_acquire_owned()
            .map_err(|_| FetchError::Busy)?;
        let store = Arc::clone(&self.store);
        let device = Arc::clone(&self.device);
        let account = self.account;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let prepared = store.mailbox().prepare_slot(
                account,
                &device,
                service,
                pin.service_key(),
                activation,
            )?;
            prepared.own_grant_snapshot(&store, &device).map(Arc::new)
        })
        .await
        .map_err(|_| FetchError::Poisoned)?
        .map_err(Into::into)
    }
}

impl SlotConnection {
    /// Records this exact reader's Auth hints against a foreground-prepared digest.
    /// Only point reads run here. Source changes remain typed and cannot mark
    /// the store ready; a later foreground pass prepares the replacement digest.
    pub async fn observe_auth(
        &self,
        opportunity: &FetchOpportunity,
        snapshot: Arc<OwnGrantSnapshot>,
    ) -> Result<OwnerReconciliation, FetchError> {
        if opportunity.account() != self.account {
            return Err(FetchError::Identity);
        }
        let deadline = opportunity.deadline();
        let permit = tokio::time::timeout_at(deadline, Arc::clone(&self.setup).acquire_owned())
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(|_| FetchError::Poisoned)?;
        let lease = opportunity.lease();
        let store = Arc::clone(&self.store);
        let device = Arc::clone(&self.device);
        let prepared = Arc::clone(&self.prepared);
        let reply = self.reader.authentication_reply().clone();
        let job = tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            prepared.observe_auth(&store, &device, &snapshot, &reply)
        });
        tokio::time::timeout_at(deadline, job)
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(|_| FetchError::Poisoned)?
            .map_err(Into::into)
    }
}
