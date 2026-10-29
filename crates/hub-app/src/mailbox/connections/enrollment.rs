//! One root-free roster replay after an explicit missing-slot Auth refusal.
//! This uses the original account opportunity and exact closed local slot source.
use super::*;
use hub_core::mailbox::{error::ErrorCode, ops::FrameKind, replies::ControlState};
use hub_net::protocols::mailbox::MailboxSession;

#[cfg(test)]
mod tests;

impl AccountMailboxConnections {
    pub(super) async fn authenticate_or_enroll(
        &self,
        opportunity: &mut FetchOpportunity,
        session: &MailboxSession,
        prepared: &Arc<PreparedSlot>,
        entropy: &mut impl EntropySource,
    ) -> Result<AuthenticatedReader, FetchError> {
        match self
            .authenticate_slot(opportunity, session, prepared, entropy)
            .await
        {
            Ok(reader) => return Ok(reader),
            Err(FetchError::Client(ClientError::Refused {
                code:
                    ErrorCode::AUTH_FAILED | ErrorCode::NOT_FOUND | ErrorCode::CONTROL_REBUILD_REQUIRED,
                ..
            })) => {}
            Err(error) => return Err(error),
        }
        let mut id = [0; 16];
        entropy.fill(&mut id)?;
        let exporter = *session.binding().exporter();
        let prepared_slot = Arc::clone(prepared);
        let device = Arc::clone(&self.device);
        let request = self
            .blocking(opportunity, move |store| {
                prepared_slot.roster_request(store, &device, &exporter, id, FrameKind::ALLOCATE)
            })
            .await?;
        // Allocate accepts an existing certified allocation's newer signed roster too.
        // It restores missing control without needing a root-online plan decision.
        let reply = opportunity
            .publish_roster(session, id, FrameKind::ALLOCATE, &request)
            .await?;
        match reply.state {
            ControlState::FENCED => return Err(FetchError::ControlFenced),
            ControlState::APPLIED | ControlState::REPLAY => {}
            _ => return Err(FetchError::Client(ClientError::Unsupported)),
        }
        self.authenticate_slot(opportunity, session, prepared, entropy)
            .await
    }

    async fn authenticate_slot(
        &self,
        opportunity: &mut FetchOpportunity,
        session: &MailboxSession,
        prepared: &Arc<PreparedSlot>,
        entropy: &mut impl EntropySource,
    ) -> Result<AuthenticatedReader, FetchError> {
        let mut id = [0; 16];
        entropy.fill(&mut id)?;
        let exporter = *session.binding().exporter();
        let device = Arc::clone(&self.device);
        let prepared = Arc::clone(prepared);
        let auth = self
            .blocking(opportunity, move |store| {
                prepared.authenticate(store, &device, &exporter, id)
            })
            .await?;
        opportunity.authenticate(session, id, &auth).await
    }
}
