//! Current owner Auth hints are checked against the caller's verified grant snapshot.
//! Cancellation leaves admitted blocking work holding the same bounded setup lane.

use super::*;
use hub_store::mailbox::control::{OwnGrantSnapshot, OwnerReconciliation};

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
