//! Grant-zero writes and exact Status share the admitted account's complete wire budget.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, encode_canonical_body},
    mailbox::{
        ops::{FrameKind, MailboxFrame},
        replies::{PutReply, StatusReply},
        requests::{Put, Status},
    },
};
use hub_net::protocols::mailbox::AuthenticatedReader;

impl FetchOpportunity {
    fn reserve_own<Q: CanonicalBody, R: CanonicalBody>(
        &mut self,
        id: [u8; 16],
        kind: FrameKind,
        request: &Q,
    ) -> Result<(), FetchError> {
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let frame = MailboxFrame {
            kind,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(request)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        self.budget.reserve(
            &frame,
            R::MAX_BODY_BYTES + MailboxFrame::MAX_WIRE_OVERHEAD_BYTES,
        )?;
        Ok(())
    }
    /// Sends one already signed own copy; no new deadline or allowance is created.
    pub(crate) async fn put_own(
        &mut self,
        reader: &AuthenticatedReader,
        id: [u8; 16],
        request: &Put,
    ) -> Result<PutReply, FetchError> {
        self.reserve_own::<Put, PutReply>(id, FrameKind::PUT, request)?;
        tokio::time::timeout_at(self.deadline, reader.put(id, request))
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(Into::into)
    }
    /// Resolves exact own identities; absence never acknowledges or deletes history.
    pub(crate) async fn status_own(
        &mut self,
        reader: &AuthenticatedReader,
        id: [u8; 16],
        request: &Status,
    ) -> Result<StatusReply, FetchError> {
        self.reserve_own::<Status, StatusReply>(id, FrameKind::STATUS, request)?;
        tokio::time::timeout_at(self.deadline, reader.status(id, request))
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(Into::into)
    }
}
