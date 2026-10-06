use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_core::{
    codec::{WireBody, encode_canonical_body},
    control::MailboxCommand,
    frame::FRAME_HEADER_LEN,
    hub_card::HubCard,
    ids::MailboxRequestId,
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
    space_mailbox::SpaceMailboxObject,
    space_mailbox_wire::{
        SpaceMailboxBodyResponse, SpaceMailboxCancelRequest, SpaceMailboxCancelResponse,
        SpaceMailboxFetchItem, SpaceMailboxSubmitRequest, SpaceMailboxSubmitResponse,
    },
    wire::{MailboxItemKind, MailboxOperation, MailboxRecordRole},
};

use super::{
    FINISH_TIMEOUT, MailboxFetchFrames, MailboxItemFrame, MailboxProtocolRequest,
    MailboxProtocolResponse, MailboxSpaceFetchItems, ResponseExpectation,
    UnverifiedMailboxFetchFrame, validate_fetch_metadata, validate_response,
};
use crate::{
    AuthorityExchangeDeadline, AuthorityExchangeFrameBudget, AuthorityExchangePolicy,
    AuthorityTransferPermit, FrameIoError, HubBiStream, HubConnectError, HubConnection,
    HubConnectionEvents, HubDialer, HubProtocol, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    IrohEndpointId, ProtocolLimits, read_frame_with_authority_exchange_admission,
    read_frame_with_authority_exchange_budget, write_wire_body,
};

/// How long a pooled connection may sit unused and still carry the next
/// request: well inside the server's idle close
/// ([`super::CONNECTION_IDLE_TIMEOUT`]).
pub(super) const MAX_REUSE_IDLE: Duration = Duration::from_secs(15);
/// Pooled connections one client keeps; each holds one of its dialer's
/// connection permits, so the rest stay free for new destinations.
const MAX_POOLED_CONNECTIONS: usize = 8;

/// A mailbox client. Clones share one connection per local endpoint and
/// mailbox, which every request to that mailbox reuses (polls, submits and
/// receipt returns alike), reconnecting once it closed or idled.
#[derive(Clone, Debug)]
pub struct MailboxClient {
    dialer: HubDialer,
    fetch_response_byte_limit: usize,
    deadline_policy: AuthorityExchangePolicy,
    connections: ConnectionPool,
}

impl MailboxClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Mailbox),
            fetch_response_byte_limit: super::MAX_MAILBOX_FETCH_RESPONSE_BYTES,
            deadline_policy: mailbox_deadline_policy(),
            connections: ConnectionPool::default(),
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Mailbox).with_connection_events(connection_events),
            fetch_response_byte_limit: super::MAX_MAILBOX_FETCH_RESPONSE_BYTES,
            deadline_policy: mailbox_deadline_policy(),
            connections: ConnectionPool::default(),
        }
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
                    request: *request,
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

    pub async fn submit(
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
        let deadline =
            AuthorityExchangeDeadline::start(self.deadline_policy).map_err(FrameIoError::from)?;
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
        self.connections
            .settle(endpoint.id(), &connection, result.is_ok());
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
        let MailboxClientResponse::Fetch {
            items,
            space_items,
            complete,
        } = response
        else {
            return Err(MailboxClientError::InvalidResponse);
        };
        Ok(UnverifiedMailboxFetchResult {
            items,
            space_items,
            complete,
        })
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

    /// Submits a signed Space request and the object it names. The response
    /// answers each submission unless the whole request was refused.
    pub async fn space_submit(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_id: MailboxRequestId,
        request: &SpaceMailboxSubmitRequest,
        object: &SpaceMailboxObject,
    ) -> Result<SpaceMailboxSubmitResponse, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                MailboxProtocolRequest::SpaceSubmit {
                    request_id,
                    request: Box::new(request.clone()),
                    object: Box::new(object.clone()),
                },
            )
            .await?;
        let MailboxClientResponse::Protocol(MailboxProtocolResponse::SpaceSubmit {
            response, ..
        }) = response
        else {
            return Err(MailboxClientError::InvalidResponse);
        };
        Ok(response)
    }

    /// Reads one leased Space entry's body with a `SPACE_BODY` device command.
    pub async fn space_body(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
    ) -> Result<SpaceMailboxBodyResponse, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                authorized_request(MailboxOperation::SPACE_BODY, request)?,
            )
            .await?;
        let MailboxClientResponse::Protocol(MailboxProtocolResponse::SpaceBody {
            response, ..
        }) = response
        else {
            return Err(MailboxClientError::InvalidResponse);
        };
        Ok(*response)
    }

    pub async fn space_cancel(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_id: MailboxRequestId,
        request: &SpaceMailboxCancelRequest,
    ) -> Result<SpaceMailboxCancelResponse, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                MailboxProtocolRequest::SpaceCancel {
                    request_id,
                    request: Box::new(request.clone()),
                },
            )
            .await?;
        let MailboxClientResponse::Protocol(MailboxProtocolResponse::SpaceCancel {
            response, ..
        }) = response
        else {
            return Err(MailboxClientError::InvalidResponse);
        };
        Ok(response)
    }

    pub async fn space_intake_registration(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.control(
            endpoint,
            destination,
            MailboxOperation::SPACE_INTAKE_REGISTRATION,
            request,
        )
        .await
    }

    /// Removes a Space intake registration. A mailbox that predates the
    /// operation fails the request.
    pub async fn space_intake_deregistration(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.control(
            endpoint,
            destination,
            MailboxOperation::SPACE_INTAKE_DEREGISTRATION,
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
        let deadline =
            AuthorityExchangeDeadline::start(self.deadline_policy).map_err(FrameIoError::from)?;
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
        self.connections
            .settle(endpoint.id(), &connection, result.is_ok());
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
            .then(|| connection.authority_transfer_resources().begin_transfer());
        let deadline =
            AuthorityExchangeDeadline::start(self.deadline_policy).map_err(FrameIoError::from)?;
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
        self.connections
            .settle(endpoint.id(), &connection, result.is_ok());
        result
    }

    /// A stream to `destination` on the pooled connection, or on a new one
    /// when none is pooled or the pooled one no longer opens streams.
    async fn open_stream(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
    ) -> Result<(Arc<HubConnection>, HubBiStream), MailboxClientError> {
        let local = endpoint.id();
        let deadline = self.dialer.limits().post_alpn_accept_timeout;
        tokio::time::timeout(deadline, async {
            if let Some(connection) = self.connections.reusable(local, destination.id) {
                match connection.open_bi().await {
                    Ok(stream) => return Ok((connection, stream)),
                    Err(_) => self.connections.settle(local, &connection, false),
                }
            }
            let connection = Arc::new(self.dialer.connect(endpoint, destination).await?);
            let stream = connection.open_bi().await?;
            self.connections.insert(local, Arc::clone(&connection));
            Ok((connection, stream))
        })
        .await
        .map_err(|_| MailboxClientError::Timeout)?
    }
}

/// The connections one client and its clones reuse, by local endpoint and
/// mailbox.
#[derive(Clone, Debug, Default)]
struct ConnectionPool(Arc<Mutex<HashMap<(IrohEndpointId, IrohEndpointId), PooledConnection>>>);

#[derive(Debug)]
struct PooledConnection {
    connection: Arc<HubConnection>,
    last_used: tokio::time::Instant,
}

impl ConnectionPool {
    fn lock(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<(IrohEndpointId, IrohEndpointId), PooledConnection>>
    {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// The pooled connection to `destination` when it is open and idled less
    /// than [`MAX_REUSE_IDLE`]; drops every connection that is not.
    fn reusable(
        &self,
        local: IrohEndpointId,
        destination: IrohEndpointId,
    ) -> Option<Arc<HubConnection>> {
        let now = tokio::time::Instant::now();
        let mut pooled = self.lock();
        pooled.retain(|_, entry| {
            !entry.connection.is_closed()
                && now.saturating_duration_since(entry.last_used) < MAX_REUSE_IDLE
        });
        let entry = pooled.get_mut(&(local, destination))?;
        entry.last_used = now;
        Some(Arc::clone(&entry.connection))
    }

    /// Pools a new connection, dropping the least recently used one past
    /// [`MAX_POOLED_CONNECTIONS`].
    fn insert(&self, local: IrohEndpointId, connection: Arc<HubConnection>) {
        let mut pooled = self.lock();
        let key = (local, connection.remote_id());
        if !pooled.contains_key(&key) && pooled.len() >= MAX_POOLED_CONNECTIONS {
            let oldest = pooled
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| *key);
            if let Some(oldest) = oldest {
                pooled.remove(&oldest);
            }
        }
        pooled.insert(
            key,
            PooledConnection {
                connection,
                last_used: tokio::time::Instant::now(),
            },
        );
    }

    /// Ends one request on `connection`: after a failure the connection leaves
    /// the pool, and closes once its other requests end.
    fn settle(&self, local: IrohEndpointId, connection: &Arc<HubConnection>, succeeded: bool) {
        let mut pooled = self.lock();
        let key = (local, connection.remote_id());
        if succeeded {
            if let Some(entry) = pooled.get_mut(&key) {
                entry.last_used = tokio::time::Instant::now();
            }
        } else if pooled
            .get(&key)
            .is_some_and(|entry| Arc::ptr_eq(&entry.connection, connection))
        {
            pooled.remove(&key);
        }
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
    /// Leased Space entries beside the direct items; each carries its header
    /// part, never the body.
    pub space_items: MailboxSpaceFetchItems,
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
        expectation,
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
        MailboxProtocolRequest::SpaceSubmit { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request.as_ref(),
        )?,
        MailboxProtocolRequest::SpaceCancel { request, .. } => MailboxRecord::from_selected(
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
        MailboxProtocolRequest::SpaceSubmit { object, .. } => {
            write_record(
                stream,
                &MailboxRecord::from_selected(
                    MailboxRecordRole::ITEM,
                    operation,
                    request_id,
                    object.as_ref(),
                )?,
                limits,
            )
            .await?;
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
        space_items: Vec<SpaceMailboxFetchItem>,
        complete: MailboxFetchComplete,
        max_items: u16,
        phase_deadline: tokio::time::Instant,
    },
}

enum MailboxClientResponse {
    Protocol(MailboxProtocolResponse),
    Fetch {
        items: MailboxFetchFrames,
        space_items: MailboxSpaceFetchItems,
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
                space_items,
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
                    &space_items,
                    &complete,
                    max_items,
                )
                .map_err(|_| MailboxClientError::InvalidResponse)?;
                Ok(MailboxClientResponse::Fetch {
                    items: hub_core::bounded::BoundedVec::new(items)
                        .map_err(|_| MailboxClientError::InvalidResponse)?,
                    space_items: hub_core::bounded::BoundedVec::new(space_items)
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
        ResponseExpectation::SpaceSubmit(request_id, _) => {
            let (record, phase_deadline) = read_single_response_record(
                stream,
                MailboxOperation::SPACE_SUBMIT,
                request_id,
                deadline,
                request_wire_bytes,
            )
            .await?;
            let DecodedMailboxRecord::SpaceSubmitResponse(response) = record else {
                return Err(MailboxClientError::InvalidResponse);
            };
            Ok(PendingMailboxProtocolResponse::Ready {
                response: MailboxProtocolResponse::SpaceSubmit {
                    request_id,
                    response,
                },
                phase_deadline,
            })
        }
        ResponseExpectation::SpaceBody(request_id) => {
            let (record, phase_deadline) = read_single_response_record(
                stream,
                MailboxOperation::SPACE_BODY,
                request_id,
                deadline,
                request_wire_bytes,
            )
            .await?;
            let DecodedMailboxRecord::SpaceBodyResponse(response) = record else {
                return Err(MailboxClientError::InvalidResponse);
            };
            Ok(PendingMailboxProtocolResponse::Ready {
                response: MailboxProtocolResponse::SpaceBody {
                    request_id,
                    response,
                },
                phase_deadline,
            })
        }
        ResponseExpectation::SpaceCancel(request_id) => {
            let (record, phase_deadline) = read_single_response_record(
                stream,
                MailboxOperation::SPACE_CANCEL,
                request_id,
                deadline,
                request_wire_bytes,
            )
            .await?;
            let DecodedMailboxRecord::SpaceCancelResponse(response) = record else {
                return Err(MailboxClientError::InvalidResponse);
            };
            Ok(PendingMailboxProtocolResponse::Ready {
                response: MailboxProtocolResponse::SpaceCancel {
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
    let mut space_items = Vec::new();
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
                let leased = items.len() + space_items.len();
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
            DecodedMailboxRecord::SpaceFetchItem(item) => {
                let leased = items.len() + space_items.len();
                if leased >= usize::from(max_items) || leased >= MAX_MAILBOX_FETCH_ITEMS {
                    return Err(MailboxClientError::InvalidResponse);
                }
                space_items.push(*item);
                phase_deadline =
                    fetch_command_phase_deadline(deadline, request_wire_bytes, &frame_budget)?;
            }
            DecodedMailboxRecord::FetchComplete(complete) => {
                phase_deadline = fetch_eof_deadline(deadline, request_wire_bytes, &frame_budget)?;
                return Ok(PendingMailboxProtocolResponse::Fetch {
                    items,
                    space_items,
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
        MailboxProtocolRequest::SpaceSubmit {
            request, object, ..
        } => {
            request
                .validate_shape()
                .map_err(|_| MailboxClientError::InvalidRequest)?;
            request
                .unsigned
                .validate_object(object)
                .map_err(|_| MailboxClientError::InvalidRequest)?;
        }
        MailboxProtocolRequest::SpaceCancel { request, .. } => {
            request
                .validate_shape()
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
        MailboxProtocolRequest::SpaceSubmit { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request.as_ref(),
        )?,
        MailboxProtocolRequest::SpaceCancel { request, .. } => MailboxRecord::from_selected(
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
        MailboxProtocolRequest::SpaceSubmit { object, .. } => {
            let object_record = MailboxRecord::from_selected(
                MailboxRecordRole::ITEM,
                operation,
                request_id,
                object.as_ref(),
            )?;
            artifact_session_wire_bytes(&[
                command_bytes,
                framed_wire_bytes(&MailboxCommand::from_record(&object_record)?)?,
            ])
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
