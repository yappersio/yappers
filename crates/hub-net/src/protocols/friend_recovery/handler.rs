//! Per-stream proof-before-lookup serving; failed streams reset without closing their link.
use super::*;
use crate::{
    AuthorityExchangeFrameBudget, AuthorityTransferPermit, AuthorityTransferResources,
    HubConnection, HubProtocolHandler, ProtocolAcceptError, ScopedControlledRecvStream,
    ScopedControlledSendStream, ScopedLink,
};
use hub_core::{
    codec::{decode_canonical_body, encode_wire_frame},
    friend_recovery::{FriendRecoveryOutcome, FriendRecoveryOutcomeCode as Outcome, PayloadStatus},
    ids::IrohEndpointId,
};
use n0_future::{FuturesUnordered, StreamExt};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    time::{Instant, timeout},
};

/// Independent friend-history handler using existing Hub connection/stream resources.
#[derive(Debug)]
pub struct FriendRecoveryHandler<S> {
    service: Arc<S>,
    admission: AuthorityTransferResources,
}
impl<S: FriendRecoveryService> FriendRecoveryHandler<S> {
    /// Shares the existing lookup owner; no root key, endpoint or custody store is created.
    pub fn new(service: S) -> Self {
        Self {
            service: Arc::new(service),
            admission: AuthorityTransferResources::default(),
        }
    }
    /// Serves an already authenticated memory/Hub transport through the same framing path.
    pub async fn accept_link(
        &self,
        local: IrohEndpointId,
        link: Arc<dyn ScopedLink>,
    ) -> Result<(), ProtocolAcceptError> {
        self.accept_inner(local, link, None).await
    }
    async fn accept_inner(
        &self,
        local: IrohEndpointId,
        link: Arc<dyn ScopedLink>,
        connection: Option<Arc<HubConnection>>,
    ) -> Result<(), ProtocolAcceptError> {
        let claimant = link.remote().endpoint_id();
        let mut streams = FuturesUnordered::new();
        loop {
            if streams.len() >= 4 {
                streams.next().await;
                continue;
            }
            let stream = if streams.is_empty() {
                match timeout(Duration::from_secs(30), link.accept_bi_controlled()).await {
                    Ok(Ok(stream)) => Some(stream),
                    Ok(Err(crate::ScopedLinkError::StreamRefused)) => continue,
                    _ => return Ok(()),
                }
            } else {
                tokio::select! {
                    stream = link.accept_bi_controlled() => match stream {
                        Ok(stream) => Some(stream),
                        Err(crate::ScopedLinkError::StreamRefused) => continue,
                        Err(_) => return Ok(()),
                    },
                    _ = streams.next() => None,
                }
            };
            if let Some(stream) = stream {
                let admission = connection.as_ref().map_or_else(
                    || self.admission.begin_transfer(),
                    |connection| connection.begin_authority_transfer(),
                );
                streams.push(self.serve(local, claimant, stream, admission));
            }
        }
    }
    async fn serve(
        &self,
        local: IrohEndpointId,
        claimant: IrohEndpointId,
        (mut send, mut recv): (ScopedControlledSendStream, ScopedControlledRecvStream),
        mut admission: AuthorityTransferPermit,
    ) {
        let result = self
            .exchange(local, claimant, &mut send, &mut recv, &mut admission)
            .await;
        if result.is_err() {
            let _ = send.reset(0x100);
            let _ = recv.stop(0x100);
        }
    }
    async fn exchange(
        &self,
        local: IrohEndpointId,
        claimant: IrohEndpointId,
        send: &mut ScopedControlledSendStream,
        recv: &mut ScopedControlledRecvStream,
        admission: &mut AuthorityTransferPermit,
    ) -> Result<(), framing::Error> {
        let deadline = framing::deadline()?;
        let mut request_budget = AuthorityExchangeFrameBudget::new(
            FriendRecoveryFrame::MAX_BODY_BYTES + hub_core::frame::FRAME_HEADER_LEN,
        );
        let decoded = framing::read(recv, deadline, &mut request_budget, Some(admission)).await?;
        if decoded.frame.kind.is_reply() {
            return Err(framing::Error::Response);
        }
        framing::require_end(
            recv,
            (Instant::now() + Duration::from_secs(15)).min(deadline.hard_deadline()),
        )
        .await?;
        let mut budget = AuthorityExchangeFrameBudget::new(MAX_FRIEND_RECOVERY_BYTES);
        if let Some(reply) = decoded.unsupported_reply()? {
            framing::write(send, &reply, deadline, &mut budget).await?;
        } else if decoded.frame.kind == FriendRecoveryKind::READ
            && matches!(decoded.payload, PayloadStatus::Malformed(_))
        {
            outcome(
                send,
                decoded.frame.request_id,
                Outcome::REJECTED,
                deadline,
                &mut budget,
            )
            .await?;
        } else {
            if !matches!(decoded.payload, PayloadStatus::Known)
                || decoded.frame.kind != FriendRecoveryKind::READ
            {
                return Err(framing::Error::Response);
            }
            let request: RecoveryReadRequest =
                decode_canonical_body(decoded.frame.payload.as_slice())?;
            let id = decoded.frame.request_id;
            if request.unsigned.request_id != id
                || request.unsigned.after.is_some()
                || request.unsigned.account_id == self.service.local_account()
                || hub_crypto::verify_friend_recovery_read(
                    &request,
                    claimant,
                    local,
                    hub_core::time::unix_now_ms_saturating(),
                )
                .is_err()
            {
                outcome(send, id, Outcome::REJECTED, deadline, &mut budget).await?;
            } else {
                let expected = request.unsigned.expected.clone();
                let unsigned = request.unsigned.clone();
                match tokio::time::timeout_at(
                    deadline.hard_deadline(),
                    self.service.read(VerifiedFriendRecoveryRead(request)),
                )
                .await
                .map_err(|_| framing::Error::Timeout)?
                {
                    Ok(FriendRecoveryResponse::NotFound) => {
                        outcome(send, id, Outcome::NOT_FOUND, deadline, &mut budget).await?
                    }
                    Err(FriendRecoveryServiceError::Busy) => {
                        outcome(send, id, Outcome::RETRY_LATER, deadline, &mut budget).await?
                    }
                    Err(FriendRecoveryServiceError::InvalidResponse) => {
                        return Err(framing::Error::Response);
                    }
                    Ok(FriendRecoveryResponse::History {
                        snapshot,
                        mut pages,
                    }) => {
                        if snapshot.request_id != id
                            || snapshot.account_id != unsigned.account_id
                            || snapshot.nonce != unsigned.nonce
                            || snapshot.service_endpoint_id != local
                            || snapshot.claimant_endpoint_id != claimant
                        {
                            return Err(framing::Error::Response);
                        }
                        if expected
                            .as_ref()
                            .is_some_and(|value| *value != snapshot.commitment)
                        {
                            outcome(send, id, Outcome::NOT_FOUND, deadline, &mut budget).await?;
                        } else {
                            let first = frame(FriendRecoveryKind::SNAPSHOT, id, snapshot.as_ref())?;
                            let fits = (encode_wire_frame(&first)?.len() as u64)
                                .checked_add(pages.wire_bytes())
                                .is_some_and(|bytes| bytes <= MAX_FRIEND_RECOVERY_BYTES as u64);
                            if !fits {
                                // The snapshot alone tells the reader the history's size, so it
                                // refuses at once instead of after a long transfer.
                                framing::write(send, &first, deadline, &mut budget).await?;
                                tokio::time::timeout_at(deadline.hard_deadline(), send.shutdown())
                                    .await
                                    .map_err(|_| framing::Error::Timeout)??;
                                return Err(framing::Error::Limit);
                            }
                            let mut served = super::pages::ServedRecoveryPages::new(
                                &snapshot,
                                pages.wire_bytes(),
                            );
                            framing::write(send, &first, deadline, &mut budget).await?;
                            while let Some(page) =
                                pages.next_page().map_err(|_| framing::Error::Response)?
                            {
                                if page.envelopes.len() > usize::from(unsigned.limit) {
                                    return Err(framing::Error::Limit);
                                }
                                served
                                    .accept(
                                        &page,
                                        super::pages::page_wire_bytes(&page)
                                            .map_err(|_| framing::Error::Response)?,
                                    )
                                    .map_err(|_| framing::Error::Response)?;
                                framing::write(
                                    send,
                                    &frame(FriendRecoveryKind::PAGE, id, &page)?,
                                    deadline,
                                    &mut budget,
                                )
                                .await?;
                            }
                            served.finish().map_err(|_| framing::Error::Response)?;
                        }
                    }
                }
            }
        }
        tokio::time::timeout_at(deadline.hard_deadline(), send.shutdown())
            .await
            .map_err(|_| framing::Error::Timeout)??;
        Ok(())
    }
}

async fn outcome(
    send: &mut ScopedControlledSendStream,
    id: [u8; 16],
    code: Outcome,
    deadline: crate::AuthorityExchangeDeadline,
    budget: &mut AuthorityExchangeFrameBudget,
) -> Result<(), framing::Error> {
    framing::write(
        send,
        &frame(
            FriendRecoveryKind::OUTCOME,
            id,
            &FriendRecoveryOutcome {
                code,
                unsupported_kind: FriendRecoveryKind::NONE,
                ext: Default::default(),
            },
        )?,
        deadline,
        budget,
    )
    .await
}
impl<S: FriendRecoveryService> HubProtocolHandler for FriendRecoveryHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let local = IrohEndpointId::from_bytes(*connection.local_id().as_bytes());
        let connection = Arc::new(connection);
        let link = Arc::new(crate::protocols::hub_link::HubLink(Arc::clone(&connection)));
        self.accept_inner(local, link, Some(connection)).await
    }
}
