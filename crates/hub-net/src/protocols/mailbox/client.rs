use std::{fmt, sync::Arc};

use hub_core::{
    codec::{WireBody, encode_canonical_body},
    control::MailboxCommand,
    frame::FRAME_HEADER_LEN,
    hub_card::HubCard,
    ids::{IrohEndpointId, MailboxRequestId},
    limits::{
        ARTIFACT_AUTHORITY_SESSION_BYTES, MAILBOX_COMMAND_BODY_BYTES, PACKET_BODY_BYTES,
        RECEIPT_BODY_BYTES,
    },
    mailbox::{
        DecodedMailboxRecord, MAX_MAILBOX_FETCH_ITEMS, MailboxAuthorizedRequest,
        MailboxFetchComplete, MailboxOutcomeResponse, MailboxRecord, MailboxResolveQueryKind,
        MailboxResolveRequest, MailboxResolveResponse, MailboxSubmitRequest,
    },
    manifest::DeviceRouteEnvelope,
    sender_authority::ArtifactAuthorityPagePlan,
    wire::{MailboxItemKind, MailboxOperation, MailboxOutcome, MailboxRecordRole},
};

use super::super::connection_pool::{ConnectionPool, PooledRequest};
use super::{
    FINISH_TIMEOUT, MailboxFetchFrames, MailboxItemFrame, MailboxProtocolRequest,
    MailboxProtocolResponse, ResponseExpectation, UnverifiedMailboxFetchFrame,
    validate_fetch_metadata, validate_response,
};
use crate::{
    AuthorityExchangeDeadline, AuthorityExchangeFrameBudget, AuthorityExchangePolicy,
    AuthorityTransferPermit, FrameIoError, HubBiStream, HubConnectError, HubConnectionEvents,
    HubDialer, HubProtocol, HubStreamError, IrohEndpoint, IrohEndpointAddr, ProtocolLimits,
    read_frame_with_authority_exchange_admission, read_frame_with_authority_exchange_budget,
    write_wire_body,
};

/// A mailbox client. Clones share one connection per local endpoint and
/// mailbox, which every request to that mailbox reuses (polls, submits and
/// receipt returns alike), reconnecting once it closed or idled
/// ([`ConnectionPool`]).
#[derive(Clone, Debug)]
pub struct MailboxClient {
    dialer: HubDialer,
    protocol: HubProtocol,
    fetch_response_byte_limit: usize,
    deadline_policy: AuthorityExchangePolicy,
    connections: ConnectionPool,
}

impl MailboxClient {
    #[must_use]
    pub fn new_friend_recovery() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendRecovery),
            protocol: HubProtocol::FriendRecovery,
            ..Self::new()
        }
    }
    /// Fetch one immutable root-authorized history. This returns authenticated
    /// framing and root signatures; Store/App still validate full folded authority.
    pub async fn fetch_recovery_closure(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &hub_core::mailbox_recovery::RecoveryReadRequest,
    ) -> Result<super::FetchedRecoveryClosure, super::RecoveryReadError> {
        use super::{RecoveryReadError as Error, recovery::RecoveryClosureReader};
        let service = IrohEndpointId::from_bytes(*destination.id.as_bytes());
        let claimant = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        hub_crypto::verify_recovery_read(request, claimant, service)
            .map_err(|_| Error::InvalidHistory)?;
        if request.unsigned.after.is_some() {
            return Err(Error::Incomplete);
        }
        let (connection, mut stream) = self
            .open_stream(endpoint, destination)
            .await
            .map_err(|_| Error::Unavailable)?;
        let deadline =
            AuthorityExchangeDeadline::start(self.deadline_policy).map_err(|_| Error::Limit)?;
        let limits = self.dialer.limits();
        let result = tokio::time::timeout_at(deadline.hard_deadline(), async {
            let record = MailboxRecord::from_selected(
                MailboxRecordRole::REQUEST,
                MailboxOperation::RECOVERY_READ,
                request.unsigned.request_id,
                request,
            )
            .map_err(|_| Error::InvalidHistory)?;
            write_record(&mut stream, &record, limits)
                .await
                .map_err(|_| Error::Unavailable)?;
            stream.finish_request().map_err(|_| Error::Unavailable)?;
            let maximum =
                hub_core::hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES;
            let mut budget = AuthorityExchangeFrameBudget::new(maximum);
            let phase = super::mailbox_phase_deadline(deadline, maximum as u64)
                .map_err(|_| Error::Limit)?;
            let carrier: MailboxCommand =
                read_response_wire_body(&mut stream, deadline, phase, &mut budget)
                    .await
                    .map_err(|_| Error::Incomplete)?;
            let record = carrier.decode_record().map_err(|_| Error::InvalidHistory)?;
            if record.operation != MailboxOperation::RECOVERY_READ
                || record.request_id != request.unsigned.request_id
            {
                return Err(Error::InvalidHistory);
            }
            let snapshot = match record.decode_payload().map_err(|_| Error::InvalidHistory)? {
                DecodedMailboxRecord::RecoveryReadSnapshot(snapshot) => *snapshot,
                DecodedMailboxRecord::RecoveryReadOutcomeResponse(response)
                    if response.outcome == hub_core::wire::MailboxOutcome::NOT_FOUND =>
                {
                    return Err(Error::HistoryNotFound);
                }
                DecodedMailboxRecord::RecoveryReadOutcomeResponse(_) => {
                    return Err(Error::Unavailable);
                }
                _ => return Err(Error::Incomplete),
            };
            if snapshot.request_id != request.unsigned.request_id
                || snapshot.account_id != request.unsigned.account_id
                || snapshot.nonce != request.unsigned.nonce
                || snapshot.service_endpoint_id != service
                || snapshot.claimant_endpoint_id != claimant
            {
                return Err(Error::InvalidHistory);
            }
            if request
                .unsigned
                .expected
                .as_ref()
                .is_some_and(|expected| expected != &snapshot.commitment)
            {
                return Err(Error::SnapshotChanged);
            }
            let max_pages = snapshot.commitment.operation_count as usize;
            let mut reader = RecoveryClosureReader::new(snapshot)?;
            let mut complete = false;
            for _ in 0..max_pages {
                let carrier: MailboxCommand =
                    read_response_wire_body(&mut stream, deadline, phase, &mut budget)
                        .await
                        .map_err(|_| Error::Incomplete)?;
                let record = carrier.decode_record().map_err(|_| Error::InvalidHistory)?;
                if record.operation != MailboxOperation::RECOVERY_READ
                    || record.request_id != request.unsigned.request_id
                {
                    return Err(Error::InvalidHistory);
                }
                let DecodedMailboxRecord::RecoveryReadPage(page) = record
                    .decode_payload()
                    .map_err(|_| Error::InvalidHistory)?
                else {
                    return Err(Error::InvalidHistory);
                };
                if page.envelopes.len() > usize::from(request.unsigned.limit) {
                    return Err(Error::Limit);
                }
                complete = page.complete;
                reader.accept(&page)?;
                if complete {
                    break;
                }
            }
            if !complete {
                return Err(Error::Incomplete);
            }
            stream
                .require_response_end(FINISH_TIMEOUT)
                .await
                .map_err(|_| Error::Incomplete)?;
            reader.finish()
        })
        .await
        .unwrap_or(Err(Error::Unavailable));
        connection.finish(result.is_ok());
        result
    }
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Mailbox),
            protocol: HubProtocol::Mailbox,
            fetch_response_byte_limit: super::MAX_MAILBOX_FETCH_RESPONSE_BYTES,
            deadline_policy: mailbox_deadline_policy(),
            connections: ConnectionPool::default(),
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Mailbox).with_connection_events(connection_events),
            protocol: HubProtocol::Mailbox,
            fetch_response_byte_limit: super::MAX_MAILBOX_FETCH_RESPONSE_BYTES,
            deadline_policy: mailbox_deadline_policy(),
            connections: ConnectionPool::default(),
        }
    }

    /// Shares reusable transport while keeping protocol keys distinct.
    #[must_use]
    pub fn with_connection_pool(mut self, connections: ConnectionPool) -> Self {
        self.connections = connections;
        self
    }

    /// Applies a stricter local cap to one fetch response. It can never exceed
    /// the protocol maximum.
    #[must_use]
    pub fn with_fetch_response_byte_limit(mut self, limit: usize) -> Self {
        self.fetch_response_byte_limit = limit.min(super::MAX_MAILBOX_FETCH_RESPONSE_BYTES);
        self
    }

    #[must_use]
    pub fn with_deadline_policy(mut self, deadline_policy: AuthorityExchangePolicy) -> Self {
        self.deadline_policy = deadline_policy;
        self
    }

    /// Millisecond service UTC, or Unknown while its real NTP synchronization is unavailable.
    pub async fn time(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_id: MailboxRequestId,
    ) -> Result<hub_core::mailbox::MailboxTimeAnswer, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                MailboxProtocolRequest::Time {
                    request_id,
                    request: hub_core::mailbox::MailboxTimeRequest {
                        ext: Default::default(),
                        version: hub_core::wire::WireVersion::new(),
                    },
                },
            )
            .await?;
        let MailboxClientResponse::Protocol(MailboxProtocolResponse::Time { response, .. }) =
            response
        else {
            return Err(MailboxClientError::InvalidResponse);
        };
        Ok(response)
    }
    pub async fn resolve(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_id: MailboxRequestId,
        request: &MailboxResolveRequest,
    ) -> Result<UnverifiedMailboxResolveResult, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                MailboxProtocolRequest::Resolve {
                    request_id,
                    request: request.clone(),
                },
            )
            .await?;
        let MailboxClientResponse::Protocol(MailboxProtocolResponse::Resolve {
            response,
            card,
            route,
            ..
        }) = response
        else {
            return Err(MailboxClientError::InvalidResponse);
        };
        Ok(UnverifiedMailboxResolveResult {
            response,
            card,
            route,
        })
    }

    pub async fn resolver_update(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
        card: &HubCard,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.resolver_update_with_governance(endpoint, destination, request, card, &[])
            .await
    }

    pub async fn resolver_update_with_governance(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
        card: &HubCard,
        pages: &[hub_core::mailbox::MailboxResolverGovernancePage],
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.authorized_with_card(endpoint, destination, request, card, pages)
            .await
    }

    /// Submits `item` to `destination`. Backlog item 7h: when the mailbox answers
    /// `RETRY_LATER` asking work of the submission -- a first-contact delivery while it is
    /// under pressure -- it is submitted once more with that work, bound to this endpoint, the
    /// target inbox and the item, solved off the async runtime; that answer stands.
    pub async fn submit(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_id: MailboxRequestId,
        request: &MailboxSubmitRequest,
        item: &MailboxItemFrame,
        authority: &ArtifactAuthorityPagePlan,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        let response = self
            .submit_once(
                endpoint,
                destination.clone(),
                request_id,
                request,
                item,
                authority,
            )
            .await?;
        let Some(work_bits) = response.ext.work_bits.filter(|_| {
            response.outcome == MailboxOutcome::RETRY_LATER && request.ext.work.is_none()
        }) else {
            return Ok(response);
        };
        let challenge = hub_crypto::mailbox_submit_work_challenge(
            IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
            request.target_inbox_id,
            request.item_id,
        );
        let Ok(Some(work)) = crate::solve_request_work(challenge, work_bits).await else {
            return Ok(response);
        };
        let mut with_work = request.clone();
        with_work.ext.work = Some(work);
        self.submit_once(
            endpoint,
            destination,
            request_id,
            &with_work,
            item,
            authority,
        )
        .await
    }

    async fn submit_once(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_id: MailboxRequestId,
        request: &MailboxSubmitRequest,
        item: &MailboxItemFrame,
        authority: &ArtifactAuthorityPagePlan,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        validate_submit(request, item, authority)?;
        let session_bytes = submit_session_wire_bytes(request_id, request, item, authority)?;
        let limits = self.dialer.limits();
        let (connection, mut stream) = self.open_stream(endpoint, destination).await?;
        let deadline = match AuthorityExchangeDeadline::start(self.deadline_policy) {
            Ok(deadline) => deadline,
            Err(error) => {
                connection.finish(false);
                return Err(FrameIoError::from(error).into());
            }
        };
        let result = match tokio::time::timeout_at(deadline.hard_deadline(), async {
            write_submit_request(&mut stream, request_id, request, item, authority, limits).await?;
            stream.finish_request()?;
            read_outcome_response(
                &mut stream,
                MailboxOperation::SUBMIT,
                request_id,
                deadline,
                session_bytes,
            )
            .await
        })
        .await
        {
            Ok(result) => result,
            Err(_) => Err(MailboxClientError::Timeout),
        };
        connection.finish(result.is_ok());
        result
    }

    pub async fn fetch(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
    ) -> Result<UnverifiedMailboxFetchResult, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                authorized_request(MailboxOperation::FETCH, request)?,
            )
            .await?;
        let MailboxClientResponse::Fetch { items, complete } = response else {
            return Err(MailboxClientError::InvalidResponse);
        };
        Ok(UnverifiedMailboxFetchResult { items, complete })
    }

    pub async fn lease_ack(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.control(endpoint, destination, MailboxOperation::LEASE_ACK, request)
            .await
    }

    pub async fn block(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.control(endpoint, destination, MailboxOperation::BLOCK, request)
            .await
    }

    /// R5: leaves `request`'s sealed push registration with the mailbox, or
    /// takes the device's away. A mailbox without push answers `RETRY_LATER`;
    /// one that does not know the operation fails the request.
    pub async fn wake_sibling(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.control(
            endpoint,
            destination,
            MailboxOperation::WAKE_SIBLING,
            request,
        )
        .await
    }

    pub async fn push_register(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.control(
            endpoint,
            destination,
            MailboxOperation::PUSH_REGISTER,
            request,
        )
        .await
    }

    pub async fn refresh(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
        authority: &ArtifactAuthorityPagePlan,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.mutation(
            endpoint,
            destination,
            MailboxOperation::REFRESH,
            request,
            authority,
        )
        .await
    }

    pub async fn delete(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
        authority: &ArtifactAuthorityPagePlan,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.mutation(
            endpoint,
            destination,
            MailboxOperation::DELETE,
            request,
            authority,
        )
        .await
    }

    async fn authorized_with_card(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
        card: &HubCard,
        pages: &[hub_core::mailbox::MailboxResolverGovernancePage],
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        let operation = MailboxOperation::RESOLVER_UPDATE;
        let response = self
            .execute(
                endpoint,
                destination,
                MailboxProtocolRequest::ResolverUpdate {
                    request_id: request.command.unsigned.request_id,
                    request: Box::new(request.clone()),
                    card: Box::new(card.clone()),
                    pages: pages.to_vec(),
                },
            )
            .await?;
        outcome_from_client_response(response, operation)
    }

    async fn control(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        operation: MailboxOperation,
        request: &MailboxAuthorizedRequest,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                authorized_request(operation, request)?,
            )
            .await?;
        outcome_from_client_response(response, operation)
    }

    async fn mutation(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        operation: MailboxOperation,
        request: &MailboxAuthorizedRequest,
        authority: &ArtifactAuthorityPagePlan,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        if request.command.unsigned.operation != operation {
            return Err(MailboxClientError::InvalidRequest);
        }
        let carrier = super::mutation_authority_carrier(request)
            .map_err(|_| MailboxClientError::InvalidRequest)?;
        let _ =
            super::super::artifact_authority::OutboundArtifactAuthority::new(&carrier, authority)
                .map_err(|_| MailboxClientError::InvalidRequest)?;
        let limits = self.dialer.limits();
        let request_id = request.command.unsigned.request_id;
        let session_bytes = mutation_session_wire_bytes(operation, request, &carrier, authority)?;
        let (connection, mut stream) = self.open_stream(endpoint, destination).await?;
        let deadline = match AuthorityExchangeDeadline::start(self.deadline_policy) {
            Ok(deadline) => deadline,
            Err(error) => {
                connection.finish(false);
                return Err(FrameIoError::from(error).into());
            }
        };
        let result = match tokio::time::timeout_at(deadline.hard_deadline(), async {
            write_mutation_request(&mut stream, operation, request, &carrier, authority, limits)
                .await?;
            stream.finish_request()?;
            read_outcome_response(&mut stream, operation, request_id, deadline, session_bytes).await
        })
        .await
        {
            Ok(result) => result,
            Err(_) => Err(MailboxClientError::Timeout),
        };
        connection.finish(result.is_ok());
        result
    }

    async fn execute(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: MailboxProtocolRequest,
    ) -> Result<MailboxClientResponse, MailboxClientError> {
        validate_client_request(&request)?;
        let request_wire_bytes = request_session_wire_bytes(&request)?;
        let limits = self.dialer.limits();
        let (connection, stream) = self.open_stream(endpoint, destination).await?;
        let mut authority_admission = (request.operation() == MailboxOperation::FETCH)
            .then(|| connection.begin_authority_transfer());
        let deadline = match AuthorityExchangeDeadline::start(self.deadline_policy) {
            Ok(deadline) => deadline,
            Err(error) => {
                connection.finish(false);
                return Err(FrameIoError::from(error).into());
            }
        };
        let result = match tokio::time::timeout_at(
            deadline.hard_deadline(),
            exchange(
                stream,
                &request,
                limits,
                self.fetch_response_byte_limit,
                deadline,
                authority_admission.as_mut(),
                request_wire_bytes,
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(MailboxClientError::Timeout),
        };
        connection.finish(result.is_ok());
        result
    }

    /// A stream to `destination` on the pooled connection, or on a new one
    /// when none is pooled or the pooled one no longer opens streams.
    async fn open_stream(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
    ) -> Result<(PooledRequest, HubBiStream), MailboxClientError> {
        let local = endpoint.id();
        let deadline = self.dialer.limits().post_alpn_accept_timeout;
        tokio::time::timeout(deadline, async {
            if let Some(connection) =
                self.connections
                    .checkout(local, destination.id, self.protocol)
            {
                match connection.open_bi().await {
                    Ok(stream) => return Ok((connection, stream)),
                    Err(_) => connection.finish(false),
                }
            }
            let _dial = self
                .connections
                .dial_guard(local, destination.id, self.protocol)
                .await
                .map_err(HubConnectError::from)?;
            if let Some(connection) =
                self.connections
                    .checkout(local, destination.id, self.protocol)
            {
                match connection.open_bi().await {
                    Ok(stream) => return Ok((connection, stream)),
                    Err(_) => connection.finish(false),
                }
            }
            let connection = Arc::new(self.dialer.connect(endpoint, destination).await?);
            let connection = self.connections.insert(local, self.protocol, connection);
            let stream = connection.open_bi().await?;
            Ok((connection, stream))
        })
        .await
        .map_err(|_| MailboxClientError::Timeout)?
    }
}

impl Default for MailboxClient {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct UnverifiedMailboxResolveResult {
    pub response: MailboxResolveResponse,
    pub card: Option<Box<HubCard>>,
    pub route: Option<Box<DeviceRouteEnvelope>>,
}

pub struct UnverifiedMailboxFetchResult {
    pub items: MailboxFetchFrames,
    pub complete: MailboxFetchComplete,
}

impl fmt::Debug for UnverifiedMailboxResolveResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UnverifiedMailboxResolveResult")
            .field("outcome", &self.response.outcome)
            .field("card_present", &self.card.is_some())
            .field("route_present", &self.route.is_some())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for UnverifiedMailboxFetchResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UnverifiedMailboxFetchResult")
            .field("outcome", &self.complete.outcome)
            .field("item_count", &self.complete.item_count)
            .finish_non_exhaustive()
    }
}

async fn exchange(
    mut stream: crate::HubBiStream,
    request: &MailboxProtocolRequest,
    limits: ProtocolLimits,
    fetch_response_byte_limit: usize,
    deadline: AuthorityExchangeDeadline,
    authority_admission: Option<&mut AuthorityTransferPermit>,
    request_wire_bytes: u64,
) -> Result<MailboxClientResponse, MailboxClientError> {
    write_request(&mut stream, request, limits).await?;
    stream.finish_request()?;
    let expectation = ResponseExpectation::from_request(request)
        .map_err(|_| MailboxClientError::InvalidRequest)?;
    let response = read_response(
        &mut stream,
        expectation.clone(),
        fetch_response_byte_limit,
        deadline,
        authority_admission,
        request_wire_bytes,
    )
    .await?;
    let response_deadline = response.phase_deadline();
    tokio::time::timeout_at(
        response_deadline,
        stream.require_response_end(FINISH_TIMEOUT),
    )
    .await
    .map_err(|_| MailboxClientError::InvalidResponse)?
    .map_err(|_| MailboxClientError::InvalidResponse)?;
    let response = response.finalize_after_response_end()?;
    if let MailboxClientResponse::Protocol(response) = &response {
        validate_response(expectation, response)
            .map_err(|_| MailboxClientError::InvalidResponse)?;
    }
    Ok(response)
}

async fn write_request(
    stream: &mut crate::HubBiStream,
    request: &MailboxProtocolRequest,
    limits: ProtocolLimits,
) -> Result<(), MailboxClientError> {
    let (operation, request_id) = (request.operation(), request.request_id());
    let record = match request {
        MailboxProtocolRequest::Time { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request,
        )?,
        MailboxProtocolRequest::RecoveryRead { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request.as_ref(),
        )?,
        MailboxProtocolRequest::Resolve { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request,
        )?,
        MailboxProtocolRequest::ResolverUpdate { request, .. }
        | MailboxProtocolRequest::Authorized { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request.as_ref(),
        )?,
        MailboxProtocolRequest::Submit { .. } => return Err(MailboxClientError::InvalidRequest),
    };
    write_record(stream, &record, limits).await?;
    match request {
        MailboxProtocolRequest::ResolverUpdate { card, pages, .. } => {
            write_wire_body(stream.send_mut(), card.as_ref(), limits.frame_write_timeout).await?;
            for page in pages {
                write_wire_body(stream.send_mut(), page, limits.frame_write_timeout).await?;
            }
        }
        MailboxProtocolRequest::Submit { .. } => return Err(MailboxClientError::InvalidRequest),
        _ => {}
    }
    Ok(())
}

enum PendingMailboxProtocolResponse {
    Ready {
        response: MailboxProtocolResponse,
        phase_deadline: tokio::time::Instant,
    },
    Fetch {
        items: Vec<PendingMailboxFetchFrame>,
        complete: MailboxFetchComplete,
        max_items: u16,
        phase_deadline: tokio::time::Instant,
    },
}

enum MailboxClientResponse {
    Protocol(MailboxProtocolResponse),
    Fetch {
        items: MailboxFetchFrames,
        complete: MailboxFetchComplete,
    },
}

struct PendingMailboxFetchFrame {
    header: hub_core::mailbox::MailboxFetchItem,
    item: MailboxItemFrame,
    authority: super::super::artifact_authority::InboundArtifactAuthority,
}

impl PendingMailboxProtocolResponse {
    fn phase_deadline(&self) -> tokio::time::Instant {
        match self {
            Self::Ready { phase_deadline, .. } | Self::Fetch { phase_deadline, .. } => {
                *phase_deadline
            }
        }
    }

    fn finalize_after_response_end(self) -> Result<MailboxClientResponse, MailboxClientError> {
        match self {
            Self::Ready { response, .. } => Ok(MailboxClientResponse::Protocol(response)),
            Self::Fetch {
                items,
                complete,
                max_items,
                ..
            } => {
                let items = items
                    .into_iter()
                    .map(|item| {
                        Ok(UnverifiedMailboxFetchFrame {
                            header: item.header,
                            item: item.item,
                            authority: item
                                .authority
                                .accept_eof_and_finalize()
                                .map_err(map_response_frame_error)?,
                        })
                    })
                    .collect::<Result<Vec<_>, MailboxClientError>>()?;
                validate_fetch_metadata(
                    items.iter().map(|item| &item.header),
                    &complete,
                    max_items,
                )
                .map_err(|_| MailboxClientError::InvalidResponse)?;
                Ok(MailboxClientResponse::Fetch {
                    items: hub_core::bounded::BoundedVec::new(items)
                        .map_err(|_| MailboxClientError::InvalidResponse)?,
                    complete,
                })
            }
        }
    }
}

async fn read_response(
    stream: &mut crate::HubBiStream,
    expectation: ResponseExpectation,
    fetch_response_byte_limit: usize,
    deadline: AuthorityExchangeDeadline,
    authority_admission: Option<&mut AuthorityTransferPermit>,
    request_wire_bytes: u64,
) -> Result<PendingMailboxProtocolResponse, MailboxClientError> {
    match expectation {
        ResponseExpectation::Time(request_id) => {
            let mut budget =
                AuthorityExchangeFrameBudget::new(FRAME_HEADER_LEN + MAILBOX_COMMAND_BODY_BYTES);
            let phase = response_command_phase_deadline(deadline, request_wire_bytes, &budget)?;
            let record = tokio::time::timeout_at(
                phase,
                read_response_record(stream, deadline, phase, &mut budget),
            )
            .await
            .map_err(|_| MailboxClientError::Timeout)??;
            if record.request_id != request_id || record.operation != MailboxOperation::TIME {
                return Err(MailboxClientError::InvalidResponse);
            }
            let DecodedMailboxRecord::TimeAnswer(response) = record
                .decode_payload()
                .map_err(|_| MailboxClientError::InvalidResponse)?
            else {
                return Err(MailboxClientError::InvalidResponse);
            };
            Ok(PendingMailboxProtocolResponse::Ready {
                response: MailboxProtocolResponse::Time {
                    request_id,
                    response,
                },
                phase_deadline: phase,
            })
        }
        ResponseExpectation::RecoveryRead(_) => Err(MailboxClientError::InvalidRequest),
        ResponseExpectation::Resolve(request_id, request) => {
            let mut frame_budget =
                AuthorityExchangeFrameBudget::new(ARTIFACT_AUTHORITY_SESSION_BYTES);
            let mut phase_deadline =
                response_command_phase_deadline(deadline, request_wire_bytes, &frame_budget)?;
            let record = tokio::time::timeout_at(
                phase_deadline,
                read_response_record(stream, deadline, phase_deadline, &mut frame_budget),
            )
            .await
            .map_err(|_| MailboxClientError::Timeout)??;
            if record.request_id != request_id {
                return Err(MailboxClientError::InvalidResponse);
            }
            let DecodedMailboxRecord::ResolveResponse(response) = record
                .decode_payload()
                .map_err(|_| MailboxClientError::InvalidResponse)?
            else {
                return Err(MailboxClientError::InvalidResponse);
            };
            let card = if response.outcome == hub_core::wire::MailboxOutcome::FOUND {
                phase_deadline = response_body_phase_deadline::<HubCard>(
                    deadline,
                    request_wire_bytes,
                    &frame_budget,
                )?;
                Some(Box::new(
                    tokio::time::timeout_at(
                        phase_deadline,
                        read_response_wire_body(
                            stream,
                            deadline,
                            phase_deadline,
                            &mut frame_budget,
                        ),
                    )
                    .await
                    .map_err(|_| MailboxClientError::Timeout)??,
                ))
            } else {
                None
            };
            let route = if response.outcome == hub_core::wire::MailboxOutcome::FOUND
                && request.query_kind() == MailboxResolveQueryKind::EXACT_DEVICE
            {
                phase_deadline = response_body_phase_deadline::<DeviceRouteEnvelope>(
                    deadline,
                    request_wire_bytes,
                    &frame_budget,
                )?;
                Some(Box::new(
                    tokio::time::timeout_at(
                        phase_deadline,
                        read_response_wire_body(
                            stream,
                            deadline,
                            phase_deadline,
                            &mut frame_budget,
                        ),
                    )
                    .await
                    .map_err(|_| MailboxClientError::Timeout)??,
                ))
            } else {
                None
            };
            phase_deadline = response_eof_deadline(deadline, request_wire_bytes, &frame_budget)?;
            Ok(PendingMailboxProtocolResponse::Ready {
                response: MailboxProtocolResponse::Resolve {
                    request_id,
                    response,
                    card,
                    route,
                },
                phase_deadline,
            })
        }
        ResponseExpectation::Outcome(operation, request_id) => {
            let (record, phase_deadline) = read_single_response_record(
                stream,
                operation,
                request_id,
                deadline,
                request_wire_bytes,
            )
            .await?;
            let DecodedMailboxRecord::OutcomeResponse(response) = record else {
                return Err(MailboxClientError::InvalidResponse);
            };
            Ok(PendingMailboxProtocolResponse::Ready {
                response: MailboxProtocolResponse::Outcome {
                    operation,
                    request_id,
                    response,
                },
                phase_deadline,
            })
        }
        ResponseExpectation::Fetch(request_id, max_items) => {
            let authority_admission =
                authority_admission.ok_or(MailboxClientError::InvalidResponse)?;
            read_fetch_response(
                stream,
                request_id,
                max_items,
                fetch_response_byte_limit,
                deadline,
                request_wire_bytes,
                authority_admission,
            )
            .await
        }
    }
}

/// Reads a response that is one `RESPONSE` record of `operation`, and the
/// deadline its stream must end by.
async fn read_single_response_record(
    stream: &mut crate::HubBiStream,
    operation: MailboxOperation,
    request_id: MailboxRequestId,
    deadline: AuthorityExchangeDeadline,
    request_wire_bytes: u64,
) -> Result<(DecodedMailboxRecord, tokio::time::Instant), MailboxClientError> {
    let mut frame_budget = AuthorityExchangeFrameBudget::new(ARTIFACT_AUTHORITY_SESSION_BYTES);
    let phase_deadline =
        response_command_phase_deadline(deadline, request_wire_bytes, &frame_budget)?;
    let record = tokio::time::timeout_at(
        phase_deadline,
        read_response_record(stream, deadline, phase_deadline, &mut frame_budget),
    )
    .await
    .map_err(|_| MailboxClientError::Timeout)??;
    if record.request_id != request_id || record.operation != operation {
        return Err(MailboxClientError::InvalidResponse);
    }
    let decoded = record
        .decode_payload()
        .map_err(|_| MailboxClientError::InvalidResponse)?;
    let phase_deadline = response_eof_deadline(deadline, request_wire_bytes, &frame_budget)?;
    Ok((decoded, phase_deadline))
}

async fn read_fetch_response(
    stream: &mut crate::HubBiStream,
    request_id: MailboxRequestId,
    max_items: u16,
    fetch_response_byte_limit: usize,
    deadline: AuthorityExchangeDeadline,
    request_wire_bytes: u64,
    authority_admission: &mut AuthorityTransferPermit,
) -> Result<PendingMailboxProtocolResponse, MailboxClientError> {
    let mut items = Vec::new();
    let mut frame_budget =
        AuthorityExchangeFrameBudget::for_mailbox_fetch_response(fetch_response_byte_limit);
    let mut phase_deadline =
        fetch_command_phase_deadline(deadline, request_wire_bytes, &frame_budget)?;
    loop {
        let record = tokio::time::timeout_at(
            phase_deadline,
            read_fetch_record(stream, deadline, phase_deadline, &mut frame_budget),
        )
        .await
        .map_err(|_| MailboxClientError::Timeout)??;
        if record.request_id != request_id || record.operation != MailboxOperation::FETCH {
            return Err(MailboxClientError::InvalidResponse);
        }
        match record
            .decode_payload()
            .map_err(|_| MailboxClientError::InvalidResponse)?
        {
            DecodedMailboxRecord::FetchItem(header) => {
                let leased = items.len();
                if leased >= usize::from(max_items) || leased >= MAX_MAILBOX_FETCH_ITEMS {
                    return Err(MailboxClientError::InvalidResponse);
                }
                let registered_item_bytes = match header.item_kind {
                    MailboxItemKind::PACKET => FRAME_HEADER_LEN + PACKET_BODY_BYTES,
                    MailboxItemKind::RECEIPT => FRAME_HEADER_LEN + RECEIPT_BODY_BYTES,
                    _ => return Err(MailboxClientError::InvalidResponse),
                };
                let item_phase_deadline = fetch_phase_deadline(
                    deadline,
                    request_wire_bytes,
                    u64::try_from(frame_budget.used_bytes())
                        .map_err(|_| MailboxClientError::InvalidResponse)?,
                    u64::try_from(registered_item_bytes)
                        .map_err(|_| MailboxClientError::InvalidResponse)?,
                )?;
                let item = match header.item_kind {
                    MailboxItemKind::PACKET => MailboxItemFrame::Packet(
                        tokio::time::timeout_at(
                            item_phase_deadline,
                            read_fetch_wire_body(
                                stream,
                                deadline,
                                item_phase_deadline,
                                &mut frame_budget,
                            ),
                        )
                        .await
                        .map_err(|_| MailboxClientError::Timeout)??,
                    ),
                    MailboxItemKind::RECEIPT => MailboxItemFrame::Receipt(
                        tokio::time::timeout_at(
                            item_phase_deadline,
                            read_fetch_wire_body(
                                stream,
                                deadline,
                                item_phase_deadline,
                                &mut frame_budget,
                            ),
                        )
                        .await
                        .map_err(|_| MailboxClientError::Timeout)??,
                    ),
                    _ => return Err(MailboxClientError::InvalidResponse),
                };
                super::validate_item_authority(&header.authority, &item)
                    .map_err(|_| MailboxClientError::InvalidResponse)?;
                let allowance =
                    hub_core::sender_authority::proofless_artifact_authority_page_wire_allowance(
                        &header.authority.carrier,
                    )
                    .map_err(|_| MailboxClientError::InvalidResponse)?;
                phase_deadline = fetch_phase_deadline(
                    deadline,
                    request_wire_bytes,
                    u64::try_from(frame_budget.used_bytes())
                        .map_err(|_| MailboxClientError::InvalidResponse)?,
                    allowance,
                )?;
                let authority = tokio::time::timeout_at(
                    phase_deadline,
                    read_fetch_authority_pages(
                        stream,
                        &header.authority.carrier,
                        deadline,
                        phase_deadline,
                        &mut frame_budget,
                        authority_admission,
                    ),
                )
                .await
                .map_err(|_| MailboxClientError::Timeout)??;
                items.push(PendingMailboxFetchFrame {
                    header,
                    item,
                    authority,
                });
                phase_deadline =
                    fetch_command_phase_deadline(deadline, request_wire_bytes, &frame_budget)?;
            }
            DecodedMailboxRecord::FetchComplete(complete) => {
                phase_deadline = fetch_eof_deadline(deadline, request_wire_bytes, &frame_budget)?;
                return Ok(PendingMailboxProtocolResponse::Fetch {
                    items,
                    complete,
                    max_items,
                    phase_deadline,
                });
            }
            _ => return Err(MailboxClientError::InvalidResponse),
        }
    }
}

async fn read_fetch_record(
    stream: &mut crate::HubBiStream,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: tokio::time::Instant,
    budget: &mut AuthorityExchangeFrameBudget,
) -> Result<MailboxRecord, MailboxClientError> {
    let carrier: MailboxCommand =
        read_fetch_wire_body(stream, deadline, phase_deadline, budget).await?;
    carrier
        .decode_record()
        .map_err(|_| MailboxClientError::InvalidResponse)
}

async fn read_fetch_wire_body<T: WireBody>(
    stream: &mut crate::HubBiStream,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: tokio::time::Instant,
    budget: &mut AuthorityExchangeFrameBudget,
) -> Result<T, MailboxClientError> {
    let header_deadline = response_header_deadline(deadline, phase_deadline);
    read_frame_with_authority_exchange_budget(
        stream.recv_mut(),
        &[T::MESSAGE_TYPE],
        header_deadline,
        phase_deadline,
        deadline,
        budget,
    )
    .await
    .map_err(map_response_frame_error)?
    .decode()
    .map_err(map_response_frame_error)
}

async fn read_fetch_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &hub_core::sender_authority::ArtifactAuthorityCarrier,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: tokio::time::Instant,
    budget: &mut AuthorityExchangeFrameBudget,
    authority_admission: &mut AuthorityTransferPermit,
) -> Result<super::super::artifact_authority::InboundArtifactAuthority, MailboxClientError> {
    let mut reader = super::super::artifact_authority::InboundArtifactAuthority::new(authority)
        .map_err(map_response_frame_error)?;
    while !reader.pages_complete() {
        let header_deadline = deadline
            .frame_deadline(
                tokio::time::Instant::now(),
                FRAME_HEADER_LEN as u64,
                ARTIFACT_AUTHORITY_SESSION_BYTES as u64,
                phase_deadline,
            )
            .map_err(FrameIoError::from)?;
        let page = read_frame_with_authority_exchange_admission(
            stream.recv_mut(),
            &[hub_core::message::MessageType::ArtifactAuthority],
            header_deadline,
            phase_deadline,
            deadline,
            budget,
            authority_admission,
        )
        .await
        .map_err(map_response_frame_error)?
        .decode()
        .map_err(map_response_frame_error)?;
        reader
            .accept_page(&page)
            .map_err(map_response_frame_error)?;
    }
    Ok(reader)
}

fn fetch_phase_deadline(
    deadline: AuthorityExchangeDeadline,
    request_wire_bytes: u64,
    admitted_bytes: u64,
    allowance: u64,
) -> Result<tokio::time::Instant, MailboxClientError> {
    let bytes = request_wire_bytes
        .checked_add(admitted_bytes)
        .and_then(|bytes| bytes.checked_add(allowance))
        .ok_or(FrameIoError::from(
            crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
        ))?;
    if bytes > ARTIFACT_AUTHORITY_SESSION_BYTES as u64 {
        return Err(
            FrameIoError::from(crate::ProtocolResourceError::AuthorityExchangeByteLimit).into(),
        );
    }
    deadline
        .cumulative_deadline(bytes, ARTIFACT_AUTHORITY_SESSION_BYTES as u64)
        .map_err(FrameIoError::from)
        .map_err(Into::into)
}

fn fetch_command_phase_deadline(
    deadline: AuthorityExchangeDeadline,
    request_wire_bytes: u64,
    budget: &AuthorityExchangeFrameBudget,
) -> Result<tokio::time::Instant, MailboxClientError> {
    fetch_phase_deadline(
        deadline,
        request_wire_bytes,
        u64::try_from(budget.used_bytes()).map_err(|_| MailboxClientError::InvalidResponse)?,
        u64::try_from(FRAME_HEADER_LEN + MAILBOX_COMMAND_BODY_BYTES)
            .map_err(|_| MailboxClientError::InvalidResponse)?,
    )
}

fn fetch_eof_deadline(
    deadline: AuthorityExchangeDeadline,
    request_wire_bytes: u64,
    budget: &AuthorityExchangeFrameBudget,
) -> Result<tokio::time::Instant, MailboxClientError> {
    fetch_phase_deadline(
        deadline,
        request_wire_bytes,
        u64::try_from(budget.used_bytes()).map_err(|_| MailboxClientError::InvalidResponse)?,
        0,
    )
}

fn response_command_phase_deadline(
    deadline: AuthorityExchangeDeadline,
    request_wire_bytes: u64,
    budget: &AuthorityExchangeFrameBudget,
) -> Result<tokio::time::Instant, MailboxClientError> {
    response_body_phase_deadline::<MailboxCommand>(deadline, request_wire_bytes, budget)
}

fn response_body_phase_deadline<T: WireBody>(
    deadline: AuthorityExchangeDeadline,
    request_wire_bytes: u64,
    budget: &AuthorityExchangeFrameBudget,
) -> Result<tokio::time::Instant, MailboxClientError> {
    let allowance = u64::try_from(FRAME_HEADER_LEN)
        .map_err(|_| {
            FrameIoError::from(crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
        })?
        .checked_add(u64::try_from(T::MAX_BODY_BYTES).map_err(|_| {
            FrameIoError::from(crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
        })?)
        .ok_or(FrameIoError::from(
            crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
        ))?;
    fetch_phase_deadline(
        deadline,
        request_wire_bytes,
        u64::try_from(budget.used_bytes()).map_err(|_| MailboxClientError::InvalidResponse)?,
        allowance,
    )
}

fn response_eof_deadline(
    deadline: AuthorityExchangeDeadline,
    request_wire_bytes: u64,
    budget: &AuthorityExchangeFrameBudget,
) -> Result<tokio::time::Instant, MailboxClientError> {
    fetch_eof_deadline(deadline, request_wire_bytes, budget)
}

async fn write_submit_request(
    stream: &mut crate::HubBiStream,
    request_id: MailboxRequestId,
    request: &MailboxSubmitRequest,
    item: &MailboxItemFrame,
    plan: &ArtifactAuthorityPagePlan,
    limits: ProtocolLimits,
) -> Result<(), MailboxClientError> {
    let mut authority = super::super::artifact_authority::OutboundArtifactAuthority::new(
        &request.authority.carrier,
        plan,
    )?;
    write_record(
        stream,
        &MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            MailboxOperation::SUBMIT,
            request_id,
            request,
        )?,
        limits,
    )
    .await?;
    match item {
        MailboxItemFrame::Packet(packet) => {
            write_wire_body(stream.send_mut(), packet, limits.frame_write_timeout).await?
        }
        MailboxItemFrame::Receipt(receipt) => {
            write_wire_body(stream.send_mut(), receipt, limits.frame_write_timeout).await?
        }
    }
    while let Some(page) = authority.next_page()? {
        write_wire_body(stream.send_mut(), &page, limits.frame_write_timeout).await?;
    }
    Ok(())
}

async fn write_mutation_request(
    stream: &mut crate::HubBiStream,
    operation: MailboxOperation,
    request: &MailboxAuthorizedRequest,
    carrier: &hub_core::sender_authority::ArtifactAuthorityCarrier,
    plan: &ArtifactAuthorityPagePlan,
    limits: ProtocolLimits,
) -> Result<(), MailboxClientError> {
    let mut authority =
        super::super::artifact_authority::OutboundArtifactAuthority::new(carrier, plan)?;
    write_record(
        stream,
        &MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request.command.unsigned.request_id,
            request,
        )?,
        limits,
    )
    .await?;
    while let Some(page) = authority.next_page()? {
        write_wire_body(stream.send_mut(), &page, limits.frame_write_timeout).await?;
    }
    Ok(())
}

async fn read_outcome_response(
    stream: &mut crate::HubBiStream,
    operation: MailboxOperation,
    request_id: MailboxRequestId,
    deadline: AuthorityExchangeDeadline,
    request_wire_bytes: u64,
) -> Result<MailboxOutcomeResponse, MailboxClientError> {
    let response = read_response(
        stream,
        ResponseExpectation::Outcome(operation, request_id),
        0,
        deadline,
        None,
        request_wire_bytes,
    )
    .await?;
    tokio::time::timeout_at(
        response.phase_deadline(),
        stream.require_response_end(FINISH_TIMEOUT),
    )
    .await
    .map_err(|_| MailboxClientError::InvalidResponse)?
    .map_err(|_| MailboxClientError::InvalidResponse)?;
    outcome_from_client_response(response.finalize_after_response_end()?, operation)
}

async fn write_record(
    stream: &mut crate::HubBiStream,
    record: &MailboxRecord,
    limits: ProtocolLimits,
) -> Result<(), MailboxClientError> {
    let carrier = MailboxCommand::from_record(record)?;
    write_wire_body(stream.send_mut(), &carrier, limits.frame_write_timeout).await?;
    Ok(())
}

async fn read_response_record(
    stream: &mut crate::HubBiStream,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: tokio::time::Instant,
    budget: &mut AuthorityExchangeFrameBudget,
) -> Result<MailboxRecord, MailboxClientError> {
    let carrier: MailboxCommand =
        read_response_wire_body(stream, deadline, phase_deadline, budget).await?;
    carrier
        .decode_record()
        .map_err(|_| MailboxClientError::InvalidResponse)
}

async fn read_response_wire_body<T: WireBody>(
    stream: &mut crate::HubBiStream,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: tokio::time::Instant,
    budget: &mut AuthorityExchangeFrameBudget,
) -> Result<T, MailboxClientError> {
    let header_deadline = response_header_deadline(deadline, phase_deadline);
    read_frame_with_authority_exchange_budget(
        stream.recv_mut(),
        &[T::MESSAGE_TYPE],
        header_deadline,
        phase_deadline,
        deadline,
        budget,
    )
    .await
    .map_err(map_response_frame_error)?
    .decode()
    .map_err(map_response_frame_error)
}

fn response_header_deadline(
    deadline: AuthorityExchangeDeadline,
    phase_deadline: tokio::time::Instant,
) -> tokio::time::Instant {
    phase_deadline.min(deadline.hard_deadline())
}

fn map_response_frame_error(error: FrameIoError) -> MailboxClientError {
    match error {
        FrameIoError::ReadHeader(iroh::endpoint::ReadExactError::FinishedEarly(_))
        | FrameIoError::ReadBody(iroh::endpoint::ReadExactError::FinishedEarly(_))
        | FrameIoError::UnexpectedMessageType { .. }
        | FrameIoError::Frame(_)
        | FrameIoError::Canonical(_) => MailboxClientError::InvalidResponse,
        error => MailboxClientError::Frame(error),
    }
}

fn authorized_request(
    operation: MailboxOperation,
    request: &MailboxAuthorizedRequest,
) -> Result<MailboxProtocolRequest, MailboxClientError> {
    if request.command.unsigned.operation != operation {
        return Err(MailboxClientError::InvalidRequest);
    }
    Ok(MailboxProtocolRequest::Authorized {
        request_id: request.command.unsigned.request_id,
        operation,
        request: Box::new(request.clone()),
        authority: None,
    })
}

fn validate_client_request(request: &MailboxProtocolRequest) -> Result<(), MailboxClientError> {
    let expectation = ResponseExpectation::from_request(request)
        .map_err(|_| MailboxClientError::InvalidRequest)?;
    match request {
        MailboxProtocolRequest::ResolverUpdate {
            request,
            card,
            pages,
            ..
        } => {
            let hub_core::mailbox::DecodedMailboxIntent::ResolverUpdate(intent) =
                request.decode_intent()?
            else {
                return Err(MailboxClientError::InvalidRequest);
            };
            let card_bytes = hub_core::codec::encode_canonical_body(card.as_ref())?;
            if intent.hub_card_hash != hub_core::mailbox::derive_mailbox_payload_hash(&card_bytes) {
                return Err(MailboxClientError::InvalidRequest);
            }
            super::validate_resolver_update_pages(request, card, pages)
                .map_err(|_| MailboxClientError::InvalidRequest)?;
        }
        MailboxProtocolRequest::Submit { .. } => return Err(MailboxClientError::InvalidRequest),
        _ => {}
    }
    let _ = expectation;
    Ok(())
}

fn validate_submit(
    request: &MailboxSubmitRequest,
    item: &MailboxItemFrame,
    authority: &ArtifactAuthorityPagePlan,
) -> Result<(), MailboxClientError> {
    request
        .validate_shape()
        .map_err(|_| MailboxClientError::InvalidRequest)?;
    if request.item_kind != item.kind()
        || item
            .item_id()
            .map_err(|_| MailboxClientError::InvalidRequest)?
            != request.item_id
    {
        return Err(MailboxClientError::InvalidRequest);
    }
    super::validate_item_authority(&request.authority, item)
        .map_err(|_| MailboxClientError::InvalidRequest)?;
    let _ = super::super::artifact_authority::OutboundArtifactAuthority::new(
        &request.authority.carrier,
        authority,
    )
    .map_err(|_| MailboxClientError::InvalidRequest)?;
    Ok(())
}

fn submit_session_wire_bytes(
    request_id: MailboxRequestId,
    request: &MailboxSubmitRequest,
    item: &MailboxItemFrame,
    authority: &ArtifactAuthorityPagePlan,
) -> Result<u64, MailboxClientError> {
    let record = MailboxRecord::from_selected(
        MailboxRecordRole::REQUEST,
        MailboxOperation::SUBMIT,
        request_id,
        request,
    )?;
    let command = MailboxCommand::from_record(&record)?;
    let item_bytes = match item {
        MailboxItemFrame::Packet(packet) => framed_wire_bytes(packet)?,
        MailboxItemFrame::Receipt(receipt) => framed_wire_bytes(receipt)?,
    };
    let authority_bytes = super::super::artifact_authority::OutboundArtifactAuthority::new(
        &request.authority.carrier,
        authority,
    )?
    .exact_framed_bytes();
    artifact_session_wire_bytes(&[framed_wire_bytes(&command)?, item_bytes, authority_bytes])
}

fn mutation_session_wire_bytes(
    operation: MailboxOperation,
    request: &MailboxAuthorizedRequest,
    carrier: &hub_core::sender_authority::ArtifactAuthorityCarrier,
    authority: &ArtifactAuthorityPagePlan,
) -> Result<u64, MailboxClientError> {
    let record = MailboxRecord::from_selected(
        MailboxRecordRole::REQUEST,
        operation,
        request.command.unsigned.request_id,
        request,
    )?;
    let command = MailboxCommand::from_record(&record)?;
    let authority_bytes =
        super::super::artifact_authority::OutboundArtifactAuthority::new(carrier, authority)?
            .exact_framed_bytes();
    artifact_session_wire_bytes(&[framed_wire_bytes(&command)?, authority_bytes])
}

fn request_session_wire_bytes(request: &MailboxProtocolRequest) -> Result<u64, MailboxClientError> {
    let (operation, request_id) = (request.operation(), request.request_id());
    let record = match request {
        MailboxProtocolRequest::Time { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request,
        )?,
        MailboxProtocolRequest::RecoveryRead { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request.as_ref(),
        )?,
        MailboxProtocolRequest::Resolve { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request,
        )?,
        MailboxProtocolRequest::ResolverUpdate { request, .. }
        | MailboxProtocolRequest::Authorized { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request.as_ref(),
        )?,
        MailboxProtocolRequest::Submit { .. } => return Err(MailboxClientError::InvalidRequest),
    };
    let command_bytes = framed_wire_bytes(&MailboxCommand::from_record(&record)?)?;
    match request {
        MailboxProtocolRequest::ResolverUpdate { card, pages, .. } => {
            let mut parts = Vec::with_capacity(pages.len().saturating_add(2));
            parts.push(command_bytes);
            parts.push(framed_wire_bytes(card.as_ref())?);
            for page in pages {
                parts.push(framed_wire_bytes(page)?);
            }
            artifact_session_wire_bytes(&parts)
        }
        MailboxProtocolRequest::Submit { .. } => Err(MailboxClientError::InvalidRequest),
        _ => artifact_session_wire_bytes(&[command_bytes]),
    }
}

fn framed_wire_bytes<T: hub_core::codec::CanonicalBody>(
    value: &T,
) -> Result<u64, MailboxClientError> {
    let body = encode_canonical_body(value)?;
    let bytes = FRAME_HEADER_LEN
        .checked_add(body.len())
        .ok_or(FrameIoError::from(
            crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
        ))?;
    Ok(u64::try_from(bytes).map_err(|_| {
        FrameIoError::from(crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
    })?)
}

fn artifact_session_wire_bytes(parts: &[u64]) -> Result<u64, MailboxClientError> {
    let total = parts.iter().try_fold(0_u64, |total, bytes| {
        total.checked_add(*bytes).ok_or(FrameIoError::from(
            crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
        ))
    })?;
    if total > ARTIFACT_AUTHORITY_SESSION_BYTES as u64 {
        return Err(
            FrameIoError::from(crate::ProtocolResourceError::AuthorityExchangeByteLimit).into(),
        );
    }
    Ok(total)
}

fn mailbox_deadline_policy() -> AuthorityExchangePolicy {
    crate::resources::artifact_authority_exchange_policy()
}

fn outcome_from_response(
    response: MailboxProtocolResponse,
    expected_operation: MailboxOperation,
) -> Result<MailboxOutcomeResponse, MailboxClientError> {
    let MailboxProtocolResponse::Outcome {
        operation,
        response,
        ..
    } = response
    else {
        return Err(MailboxClientError::InvalidResponse);
    };
    if operation != expected_operation {
        return Err(MailboxClientError::InvalidResponse);
    }
    Ok(response)
}

fn outcome_from_client_response(
    response: MailboxClientResponse,
    expected_operation: MailboxOperation,
) -> Result<MailboxOutcomeResponse, MailboxClientError> {
    let MailboxClientResponse::Protocol(response) = response else {
        return Err(MailboxClientError::InvalidResponse);
    };
    outcome_from_response(response, expected_operation)
}

#[derive(Debug, thiserror::Error)]
pub enum MailboxClientError {
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Mailbox(#[from] hub_core::mailbox::MailboxError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error("mailbox client request is inconsistent")]
    InvalidRequest,
    #[error("mailbox response sequence or selectors are invalid")]
    InvalidResponse,
    #[error("mailbox exchange deadline elapsed")]
    Timeout,
}

#[cfg(test)]
mod deadline_tests {
    use std::time::Duration;

    use super::response_header_deadline;
    use crate::{
        AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND, AuthorityExchangeDeadline,
        AuthorityExchangePolicy,
    };

    #[test]
    fn response_header_deadline_never_exceeds_fixed_phase_or_hard_cap() {
        let started = tokio::time::Instant::now();
        let policy = AuthorityExchangePolicy::new(
            AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND,
            Duration::from_secs(1),
            Duration::from_secs(4),
            Duration::from_secs(5),
        )
        .unwrap();
        let exchange = AuthorityExchangeDeadline::from_start(started, policy).unwrap();
        let phase_before_hard = started + Duration::from_secs(3);
        assert_eq!(
            response_header_deadline(exchange, phase_before_hard),
            phase_before_hard
        );
        let phase_after_hard = started + Duration::from_secs(6);
        assert_eq!(
            response_header_deadline(exchange, phase_after_hard),
            exchange.hard_deadline()
        );
    }
}

#[cfg(test)]
mod pool_cancellation_tests {
    use super::*;
    use crate::{EndpointConfig, EndpointMode, HubProtocolHandler, HubRouterBuilder};
    use hub_core::wire::{FriendSubmissionSecret, MailboxOutcome, WireVersion};
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    #[derive(Clone, Debug)]
    struct RetainingPeer {
        accepted: Arc<AtomicUsize>,
        requests: tokio::sync::mpsc::UnboundedSender<u8>,
        completed: tokio::sync::mpsc::UnboundedSender<u8>,
        release: Arc<tokio::sync::Notify>,
        protocol: HubProtocol,
    }
    impl HubProtocolHandler for RetainingPeer {
        async fn accept(
            &self,
            connection: crate::HubConnection,
        ) -> Result<(), iroh::protocol::AcceptError> {
            self.accepted.fetch_add(1, Ordering::AcqRel);
            let mut tasks = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    incoming = connection.accept_bi() => {
                        let Ok(mut stream) = incoming else {
                            break;
                        };
                        let requests = self.requests.clone();
                        let completed = self.completed.clone();
                        let release = Arc::clone(&self.release);
                        let protocol = self.protocol;
                        tasks.spawn(async move {
                            if protocol == HubProtocol::FriendPacket {
                                let mut byte = [0];
                                let _ = stream.recv_mut().read_exact(&mut byte).await;
                                let _ = stream.finish_response(Duration::from_secs(2)).await;
                                return;
                            }
                            let Ok(command) = crate::read_wire_body::<MailboxCommand>(
                                stream.recv_mut(),
                                Duration::from_secs(2),
                            )
                            .await
                            else {
                                return;
                            };
                            let Ok(record) = command.decode_record() else {
                                return;
                            };
                            if stream
                                .require_request_end(Duration::from_secs(2))
                                .await
                                .is_err()
                            {
                                return;
                            }
                            let marker = record.request_id.as_bytes()[0];
                            let notified = release.notified();
                            tokio::pin!(notified);
                            notified.as_mut().enable();
                            let _ = requests.send(marker);
                            if marker == 20 || marker == 10 {
                                notified.await;
                            }
                            let response = MailboxResolveResponse { ext: Default::default(),
                                version: WireVersion::new(),
                                outcome: MailboxOutcome::NOT_FOUND,
                                manifest_proof: None,
                            };
                            let Ok(record) = MailboxRecord::from_selected(
                                MailboxRecordRole::RESPONSE,
                                MailboxOperation::RESOLVE,
                                record.request_id,
                                &response,
                            ) else {
                                return;
                            };
                            let Ok(carrier) = MailboxCommand::from_record(&record) else {
                                return;
                            };
                            let _ = crate::write_wire_body(
                                stream.send_mut(),
                                &carrier,
                                Duration::from_secs(2),
                            )
                            .await;
                            let _ = stream.finish_response(Duration::from_secs(2)).await;
                            drop(stream);
                            let _ = completed.send(marker);
                            // A reset stream never closes this connection: unlike the
                            // standard handler this peer deliberately keeps serving.
                        });
                    }
                    _ = tasks.join_next(), if !tasks.is_empty() => {},
                }
            }
            tasks.abort_all();
            while tasks.join_next().await.is_some() {}
            Ok(())
        }
    }

    fn request(marker: u8) -> (MailboxRequestId, MailboxResolveRequest) {
        (
            MailboxRequestId::from_bytes([marker; 16]),
            MailboxResolveRequest::any_current(FriendSubmissionSecret::from_bytes([7; 16])),
        )
    }

    #[tokio::test]
    async fn pooled_cancellation_single_flight_replacement_and_protocol_isolation_use_real_connections()
     {
        let server = EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[111; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let endpoint = EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[112; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let friend_accepted = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(tokio::sync::Notify::new());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (completed_tx, mut completed_rx) = tokio::sync::mpsc::unbounded_channel();
        let router = HubRouterBuilder::new(server)
            .accept_handler(
                HubProtocol::Mailbox,
                RetainingPeer {
                    accepted: Arc::clone(&accepted),
                    requests: tx.clone(),
                    completed: completed_tx.clone(),
                    release: Arc::clone(&release),
                    protocol: HubProtocol::Mailbox,
                },
            )
            .unwrap()
            .accept_handler(
                HubProtocol::FriendPacket,
                RetainingPeer {
                    accepted: Arc::clone(&friend_accepted),
                    requests: tx.clone(),
                    completed: completed_tx.clone(),
                    release: Arc::clone(&release),
                    protocol: HubProtocol::FriendPacket,
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let pool = ConnectionPool::with_max_idle(Duration::from_secs(1));
        let client = MailboxClient::new().with_connection_pool(pool.clone());
        let destination = router.endpoint().addr();
        let barrier = Arc::new(tokio::sync::Barrier::new(5));
        let mut requests = Vec::new();
        for _ in 0..4 {
            let client = client.clone();
            let endpoint = endpoint.clone();
            let destination = destination.clone();
            let barrier = Arc::clone(&barrier);
            requests.push(tokio::spawn(async move {
                barrier.wait().await;
                let (id, body) = request(10);
                client.resolve(&endpoint, destination, id, &body).await
            }));
        }
        barrier.wait().await;
        for _ in 0..4 {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .unwrap(),
                Some(10)
            );
        }
        assert_eq!(
            accepted.load(Ordering::Acquire),
            1,
            "empty-pool requests dialed duplicate connections"
        );
        release.notify_waiters();
        for task in requests {
            assert!(task.await.unwrap().is_ok());
        }
        // Client response receipt precedes the server's FIN acknowledgement
        // and stream-permit release. Start cancellation on the retained
        // connection only after all four first-phase server streams ended.
        for _ in 0..4 {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), completed_rx.recv())
                    .await
                    .unwrap(),
                Some(10)
            );
        }
        assert_eq!(pool.len(), 1);

        // Two cancelled requests on one retained connection. The first removes
        // it; the second must not remove the successfully registered replacement.
        let mut cancelled = Vec::new();
        for _ in 0..2 {
            let client = client.clone();
            let endpoint = endpoint.clone();
            let destination = destination.clone();
            cancelled.push(tokio::spawn(async move {
                let (id, body) = request(20);
                client.resolve(&endpoint, destination, id, &body).await
            }));
        }
        for _ in 0..2 {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .unwrap(),
                Some(20)
            );
        }
        let first = cancelled.remove(0);
        first.abort();
        assert!(matches!(first.await, Err(error) if error.is_cancelled()));
        assert!(
            pool.is_empty(),
            "cancelled exchange retained in-flight accounting"
        );
        let (id, body) = request(1);
        assert!(
            client
                .resolve(&endpoint, destination.clone(), id, &body)
                .await
                .is_ok()
        );
        assert_eq!(pool.len(), 1);
        let second = cancelled.remove(0);
        second.abort();
        assert!(matches!(second.await, Err(error) if error.is_cancelled()));
        assert_eq!(
            pool.len(),
            1,
            "old connection lease removed a newer pool entry"
        );
        release.notify_waiters();
        // Drain the successful replacement's observation.
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap(),
            Some(1)
        );

        assert!(
            pool.checkout(endpoint.id(), destination.id, HubProtocol::FriendPacket)
                .is_none()
        );
        let connection = Arc::new(
            HubDialer::new(HubProtocol::FriendPacket)
                .connect(&endpoint, destination.clone())
                .await
                .unwrap(),
        );
        let lease = pool.insert(endpoint.id(), HubProtocol::FriendPacket, connection);
        let mut stream = lease.open_bi().await.unwrap();
        stream.send_mut().write_all(&[1]).await.unwrap();
        stream.finish_request().unwrap();
        stream
            .require_response_end(Duration::from_secs(2))
            .await
            .unwrap();
        lease.finish(true);
        assert_eq!(friend_accepted.load(Ordering::Acquire), 1);
        assert_eq!(pool.len(), 2, "shared pool lost ALPN isolation");
        tokio::time::timeout(Duration::from_secs(5), async {
            while !pool.is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();

        // Park the real TLS incoming before accept. Cancelling the dial leader
        // must release its key so an existing waiter can connect once served.
        // Not 113: the relay trust tests install a policy for that id, which any bind resets.
        let parked = EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[231; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        parked.set_alpns(vec![HubProtocol::Mailbox.alpn().to_vec()]);
        let parked_addr = parked.addr();
        let leader = {
            let client = client.clone();
            let endpoint = endpoint.clone();
            let destination = parked_addr.clone();
            tokio::spawn(async move {
                let (id, body) = request(1);
                client.resolve(&endpoint, destination, id, &body).await
            })
        };
        let incoming = tokio::time::timeout(Duration::from_secs(5), parked.accept())
            .await
            .unwrap()
            .unwrap();
        assert!(!leader.is_finished());
        let waiter = {
            let client = client.clone();
            let endpoint = endpoint.clone();
            let destination = parked_addr;
            tokio::spawn(async move {
                let (id, body) = request(1);
                client.resolve(&endpoint, destination, id, &body).await
            })
        };
        tokio::task::yield_now().await;
        leader.abort();
        assert!(matches!(leader.await, Err(error) if error.is_cancelled()));
        drop(incoming);
        let final_router = HubRouterBuilder::new(parked)
            .accept_handler(
                HubProtocol::Mailbox,
                RetainingPeer {
                    accepted: Arc::clone(&accepted),
                    requests: tx,
                    completed: completed_tx,
                    release,
                    protocol: HubProtocol::Mailbox,
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(5), waiter)
                .await
                .unwrap()
                .unwrap()
                .is_ok()
        );
        assert_eq!(pool.len(), 1);
        endpoint.close().await;
        final_router.shutdown().await.unwrap();
        router.shutdown().await.unwrap();
    }
}
