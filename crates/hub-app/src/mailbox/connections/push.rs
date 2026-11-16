//! Slot-scoped R5 operations reuse the exact existing connection and account budget.
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    ids::IrohEndpointId,
    mailbox::{
        copy::Wake,
        ids::SlotId,
        replies::{GrantBatchReply, PushWakeReply},
        requests::{GrantBatch, PushSet, SiblingWake},
    },
};

impl SlotConnection {
    /// Actual pinned TLS service endpoint used by the retained R5 HPKE audience.
    pub(crate) fn endpoint(&self) -> IrohEndpointId {
        IrohEndpointId::from_bytes(*self.reader.session().binding().remote_endpoint())
    }
    /// Sets/removes only this authenticated slot's opaque provider registration.
    pub(crate) async fn set_push(
        &self,
        opportunity: &mut FetchOpportunity,
        id: [u8; 16],
        decision_version: u64,
        registration: Option<BoundedBytes<{ hub_core::push::SEALED_PUSH_REGISTRATION_BODY_BYTES }>>,
    ) -> Result<PushWakeReply, FetchError> {
        self.recheck(opportunity).await?;
        opportunity
            .set_push(
                &self.reader,
                id,
                &PushSet {
                    decision_version,
                    registration,
                    ext: Default::default(),
                },
            )
            .await
    }
    /// Publishes exact grant decisions under this authenticated slot's own budget.
    pub(crate) async fn set_grants(
        &self,
        opportunity: &mut FetchOpportunity,
        id: [u8; 16],
        grants: GrantBatch,
    ) -> Result<GrantBatchReply, FetchError> {
        self.recheck(opportunity).await?;
        opportunity.publish_grants(&self.reader, id, &grants).await
    }

    /// Requests a content-free hint for exact root-approved sibling slots only.
    pub(crate) async fn wake_siblings(
        &self,
        opportunity: &mut FetchOpportunity,
        id: [u8; 16],
        slots: &[SlotId],
    ) -> Result<PushWakeReply, FetchError> {
        self.recheck(opportunity).await?;
        if slots.contains(&self.prepared.slot_id()) {
            return Err(FetchError::Identity);
        }
        let request = SiblingWake {
            slots: BoundedVec::new(slots.to_vec()).map_err(|_| FetchError::Identity)?,
            wake: Wake::MESSAGE,
            ext: Default::default(),
        };
        opportunity.wake_siblings(&self.reader, id, &request).await
    }
}
