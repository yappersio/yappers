//! Record publication rechecks the exact current slot before each exporter-bound
//! operation. It shares the existing account lease, setup lane and wire deadline.
use super::*;
use hub_core::mailbox::{replies::RecordPutReply, requests::RecordPut};

impl SlotConnection {
    /// Reads an exact candidate or a pinned page on the authenticated owner session.
    pub(crate) async fn owned_record(
        &self,
        opportunity: &mut FetchOpportunity,
        kind: hub_core::mailbox::records::RecordKind,
        record: Option<[u8; 32]>,
        page: u32,
    ) -> Result<hub_core::mailbox::replies::RecordGetReply, FetchError> {
        self.recheck(opportunity).await?;
        let mut id = [0; 16];
        hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut id)?;
        opportunity
            .owned_record(&self.reader, id, kind, record, page)
            .await
    }
    /// Sends one exact committed publication page with this current slot reader.
    /// The repository separately checks the candidate's current ownership before
    /// providing it and before recording any returned publication progress.
    pub(crate) async fn publish_record(
        &self,
        opportunity: &mut FetchOpportunity,
        id: [u8; 16],
        request: &RecordPut,
    ) -> Result<RecordPutReply, FetchError> {
        self.recheck(opportunity).await?;
        if request.head.decode()?.publisher_slot != self.prepared.slot_id() {
            return Err(FetchError::Identity);
        }
        opportunity.publish_record(&self.reader, id, request).await
    }
}
