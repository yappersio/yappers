//! Root reads use the existing Hub dialer and keep healthy connections after stream failure.
use super::*;
use crate::{
    AuthorityExchangeFrameBudget, AuthorityTransferPermit, AuthorityTransferResources, HubDialer,
    HubProtocol, IrohEndpoint, IrohEndpointAddr, ScopedLink,
    protocols::connection_pool::{ConnectionPool, DialClass, PooledRequest},
};
use hub_core::{
    codec::decode_canonical_body,
    friend_recovery::{
        FriendRecoveryOutcome, FriendRecoveryOutcomeCode, PayloadStatus, RecoveryReadPage,
        RecoveryReadSnapshot,
    },
    ids::IrohEndpointId,
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    time::{Instant, timeout_at},
};

/// Cloneable independent friend-history client, with shared bounded Hub connections.
#[derive(Clone, Debug)]
pub struct FriendRecoveryClient {
    dialer: HubDialer,
    connections: ConnectionPool,
    admission: AuthorityTransferResources,
    pub(super) response_limit: usize,
}
impl Default for FriendRecoveryClient {
    fn default() -> Self {
        Self::new()
    }
}
impl FriendRecoveryClient {
    /// Uses only the existing friend-recovery ALPN and trusted-relay Hub dialer.
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendRecovery),
            connections: ConnectionPool::default(),
            admission: AuthorityTransferResources::default(),
            response_limit: MAX_FRIEND_RECOVERY_BYTES,
        }
    }
    /// Shares existing protocol-keyed reusable connections with the account network owner.
    #[must_use]
    pub fn with_connection_pool(mut self, connections: ConnectionPool) -> Self {
        self.connections = connections;
        self
    }
    /// Releases this client's pooled links before its existing endpoint is torn down.
    pub fn close_from(&self, local: crate::IrohEndpointId) {
        self.connections.close_from(local);
    }
    /// Applies a stricter local response cap, never above the protocol's 64 MiB bound.
    #[must_use]
    pub fn with_response_byte_limit(mut self, limit: usize) -> Self {
        self.response_limit = limit.min(MAX_FRIEND_RECOVERY_BYTES);
        self
    }
    /// Fetches one complete root-verified immutable history. The root proof and request
    /// shape are checked before dialing; no failure exposes a partial installation.
    pub async fn fetch_recovery_closure(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &RecoveryReadRequest,
    ) -> Result<FetchedRecoveryClosure, RecoveryReadError> {
        let local = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        let remote = IrohEndpointId::from_bytes(*destination.id.as_bytes());
        validate(request, local, remote)?;
        let lease = if let Some(lease) =
            self.connections
                .checkout(endpoint.id(), destination.id, HubProtocol::FriendRecovery)
        {
            lease
        } else {
            let _guard = self
                .connections
                .dial_guard(
                    DialClass::Interactive,
                    endpoint.id(),
                    destination.id,
                    HubProtocol::FriendRecovery,
                )
                .await
                .map_err(|_| RecoveryReadError::Unavailable)?;
            if let Some(lease) = self.connections.checkout(
                endpoint.id(),
                destination.id,
                HubProtocol::FriendRecovery,
            ) {
                lease
            } else {
                let connection = Arc::new(
                    self.dialer
                        .connect(endpoint, destination)
                        .await
                        .map_err(|_| RecoveryReadError::Unavailable)?,
                );
                self.connections
                    .insert(endpoint.id(), HubProtocol::FriendRecovery, connection)
            }
        };
        let lease = HealthyRequest(Some(lease));
        let connection = lease
            .0
            .as_ref()
            .ok_or(RecoveryReadError::Unavailable)?
            .connection();
        let admission = connection.begin_authority_transfer();
        self.read_link(
            local,
            Arc::new(crate::protocols::hub_link::HubLink(connection)),
            request,
            admission,
        )
        .await
    }
    /// Same client path over an already authenticated memory/Hub link; intended for
    /// embedding transports and in-process tests, with actual link endpoint checks.
    pub async fn fetch_on_link(
        &self,
        local: IrohEndpointId,
        link: Arc<dyn ScopedLink>,
        request: &RecoveryReadRequest,
    ) -> Result<FetchedRecoveryClosure, RecoveryReadError> {
        validate(request, local, link.remote().endpoint_id())?;
        self.read_link(local, link, request, self.admission.begin_transfer())
            .await
    }
    async fn read_link(
        &self,
        local: IrohEndpointId,
        link: Arc<dyn ScopedLink>,
        request: &RecoveryReadRequest,
        mut admission: AuthorityTransferPermit,
    ) -> Result<FetchedRecoveryClosure, RecoveryReadError> {
        validate(request, local, link.remote().endpoint_id())?;
        let deadline = framing::deadline().map_err(|_| RecoveryReadError::Limit)?;
        let (mut send, mut recv) = timeout_at(deadline.hard_deadline(), link.open_bi_controlled())
            .await
            .map_err(|_| RecoveryReadError::Unavailable)?
            .map_err(|_| RecoveryReadError::Unavailable)?;
        let result = async {
            let mut request_budget = AuthorityExchangeFrameBudget::new(
                FriendRecoveryFrame::MAX_BODY_BYTES + hub_core::frame::FRAME_HEADER_LEN,
            );
            let request_frame = frame(
                FriendRecoveryKind::READ,
                request.unsigned.request_id,
                request,
            )
            .map_err(|_| RecoveryReadError::InvalidHistory)?;
            framing::write(&mut send, &request_frame, deadline, &mut request_budget)
                .await
                .map_err(|_| RecoveryReadError::Unavailable)?;
            timeout_at(deadline.hard_deadline(), send.shutdown())
                .await
                .map_err(|_| RecoveryReadError::Unavailable)?
                .map_err(|_| RecoveryReadError::Unavailable)?;
            let mut budget = AuthorityExchangeFrameBudget::new(self.response_limit);
            let first = framing::read(&mut recv, deadline, &mut budget, Some(&mut admission))
                .await
                .map_err(read_error)?;
            if first.frame.request_id != request.unsigned.request_id {
                return Err(RecoveryReadError::InvalidHistory);
            }
            if first.frame.kind == FriendRecoveryKind::OUTCOME {
                framing::require_end(
                    &mut recv,
                    (Instant::now() + Duration::from_secs(15)).min(deadline.hard_deadline()),
                )
                .await
                .map_err(|_| RecoveryReadError::Incomplete)?;
                match first.payload {
                    PayloadStatus::Unknown(_) => return Err(RecoveryReadError::Unavailable),
                    PayloadStatus::Malformed(_) => return Err(RecoveryReadError::InvalidHistory),
                    PayloadStatus::Known => {}
                }
                let outcome: FriendRecoveryOutcome =
                    decode_canonical_body(first.frame.payload.as_slice()).map_err(|error| {
                        match error {
                            CanonicalWireError::Unknown(_) => RecoveryReadError::Unavailable,
                            _ => RecoveryReadError::InvalidHistory,
                        }
                    })?;
                return Err(if outcome.code == FriendRecoveryOutcomeCode::NOT_FOUND {
                    RecoveryReadError::HistoryNotFound
                } else {
                    RecoveryReadError::Unavailable
                });
            }
            if first.frame.kind != FriendRecoveryKind::SNAPSHOT
                || !matches!(first.payload, PayloadStatus::Known)
            {
                return Err(RecoveryReadError::InvalidHistory);
            }
            let snapshot: RecoveryReadSnapshot =
                decode_canonical_body(first.frame.payload.as_slice())
                    .map_err(|_| RecoveryReadError::InvalidHistory)?;
            if snapshot.request_id != request.unsigned.request_id
                || snapshot.account_id != request.unsigned.account_id
                || snapshot.nonce != request.unsigned.nonce
                || snapshot.claimant_endpoint_id != local
                || snapshot.service_endpoint_id != link.remote().endpoint_id()
            {
                return Err(RecoveryReadError::InvalidHistory);
            }
            if request
                .unsigned
                .expected
                .as_ref()
                .is_some_and(|expected| *expected != snapshot.commitment)
            {
                return Err(RecoveryReadError::SnapshotChanged);
            }
            // Refuse a history this read cannot hold before reading any page of it.
            let declared = u64::from(snapshot.commitment.aggregate_closure_byte_count);
            let limit = self.response_limit.saturating_sub(budget.used_bytes()) as u64;
            if declared > limit {
                tracing::warn!(
                    declared,
                    limit,
                    "friend recovery history is too large to read"
                );
                return Err(RecoveryReadError::HistoryTooLarge { declared, limit });
            }
            let maximum = snapshot.commitment.operation_count;
            let mut reader = super::reader::RecoveryClosureReader::new(snapshot)?;
            let mut complete = false;
            for _ in 0..maximum {
                let received =
                    framing::read(&mut recv, deadline, &mut budget, Some(&mut admission))
                        .await
                        .map_err(read_error)?;
                if received.frame.request_id != request.unsigned.request_id
                    || received.frame.kind != FriendRecoveryKind::PAGE
                    || !matches!(received.payload, PayloadStatus::Known)
                {
                    return Err(RecoveryReadError::InvalidHistory);
                }
                let page: RecoveryReadPage =
                    decode_canonical_body(received.frame.payload.as_slice())
                        .map_err(|_| RecoveryReadError::InvalidHistory)?;
                if page.envelopes.len() > usize::from(request.unsigned.limit) {
                    return Err(RecoveryReadError::Limit);
                }
                complete = page.complete;
                reader.accept(&page)?;
                if complete {
                    break;
                }
            }
            if !complete {
                return Err(RecoveryReadError::Incomplete);
            }
            framing::require_end(
                &mut recv,
                (Instant::now() + Duration::from_secs(15)).min(deadline.hard_deadline()),
            )
            .await
            .map_err(|_| RecoveryReadError::Incomplete)?;
            reader.finish()
        }
        .await;
        if result.is_err() {
            let _ = send.reset(0x100);
            let _ = recv.stop(0x100);
        }
        result
    }
}
fn validate(
    request: &RecoveryReadRequest,
    local: IrohEndpointId,
    remote: IrohEndpointId,
) -> Result<(), RecoveryReadError> {
    hub_crypto::verify_friend_recovery_read(
        request,
        local,
        remote,
        hub_core::time::unix_now_ms_saturating(),
    )
    .map_err(|_| RecoveryReadError::InvalidHistory)?;
    let frame = frame(
        FriendRecoveryKind::READ,
        request.unsigned.request_id,
        request,
    )
    .map_err(|_| RecoveryReadError::InvalidHistory)?;
    encode_canonical_body(&frame).map_err(|_| RecoveryReadError::InvalidHistory)?;
    if request.unsigned.after.is_some() {
        return Err(RecoveryReadError::Incomplete);
    }
    Ok(())
}
fn read_error(error: framing::Error) -> RecoveryReadError {
    match error {
        framing::Error::Limit
        | framing::Error::Frame(crate::frame_io::AuthorityFrameIoError::Resource(_)) => {
            RecoveryReadError::Limit
        }
        framing::Error::Canonical(_)
        | framing::Error::Response
        | framing::Error::Frame(
            crate::frame_io::AuthorityFrameIoError::UnexpectedType
            | crate::frame_io::AuthorityFrameIoError::Frame(_),
        ) => RecoveryReadError::InvalidHistory,
        _ => RecoveryReadError::Incomplete,
    }
}
struct HealthyRequest(Option<PooledRequest>);
impl Drop for HealthyRequest {
    fn drop(&mut self) {
        if let Some(lease) = self.0.take() {
            lease.finish(true);
        }
    }
}
