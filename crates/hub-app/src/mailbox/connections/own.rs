//! Own copy proofs use this exact authenticated slot and the account's existing worker lane.
use super::*;
use hub_core::mailbox::{
    copy::Copy,
    ids::CopyId,
    replies::{PutReply, StatusReply},
};

impl SlotConnection {
    /// Rechecks current actor/control and submits one immutable grant-zero copy.
    pub async fn put_own(
        &self,
        opportunity: &mut FetchOpportunity,
        copy: CanonicalBytes<Copy, 278762>,
        entropy: &mut impl EntropySource,
    ) -> Result<PutReply, FetchError> {
        let mut id = [0; 16];
        entropy.fill(&mut id)?;
        let exporter = *self.reader.session().binding().exporter();
        let prepared = Arc::clone(&self.prepared);
        let request = self
            .own_disk(opportunity, move |store, device| {
                prepared.own_put(store, device, &exporter, id, copy)
            })
            .await?;
        opportunity.put_own(&self.reader, id, &request).await
    }
    /// Uses grant zero and the exact copy identity, including an older retained epoch.
    pub async fn status_own(
        &self,
        opportunity: &mut FetchOpportunity,
        copy: CopyId,
        entropy: &mut impl EntropySource,
    ) -> Result<StatusReply, FetchError> {
        let mut id = [0; 16];
        entropy.fill(&mut id)?;
        let exporter = *self.reader.session().binding().exporter();
        let prepared = Arc::clone(&self.prepared);
        let request = self
            .own_disk(opportunity, move |store, device| {
                prepared.own_status(store, device, &exporter, id, &[copy])
            })
            .await?;
        opportunity.status_own(&self.reader, id, &request).await
    }
    pub(super) async fn own_disk<T: Send + 'static>(
        &self,
        opportunity: &FetchOpportunity,
        work: impl FnOnce(&hub_store::Store, &DeviceKeyBundle) -> MailboxResult<T> + Send + 'static,
    ) -> Result<T, FetchError> {
        if opportunity.account() != self.account {
            return Err(FetchError::Identity);
        }
        let permit = tokio::time::timeout_at(
            opportunity.deadline(),
            Arc::clone(&self.setup).acquire_owned(),
        )
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| FetchError::Poisoned)?;
        let lease = opportunity.lease();
        let store = Arc::clone(&self.store);
        let device = Arc::clone(&self.device);
        let job = tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            work(&store, &device)
        });
        tokio::time::timeout_at(opportunity.deadline(), job)
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(|_| FetchError::Poisoned)?
            .map_err(Into::into)
    }
}
